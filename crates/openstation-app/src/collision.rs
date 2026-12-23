//! Tool collision check along a simulated trajectory: at every sample,
//! does the tool's body — the straight segment from the flange to just
//! short of the TCP — pass through a part, fixture or obstacle?
//!
//! The body is a line, not the tool's real shape, and the robot's links
//! are not checked: this finds a torch or a spindle plunging into a part,
//! not every possible contact. The tip's last `tip_clearance_mm` is left
//! out, as the TCP itself works on (or just above) the part. Both are
//! OpenStation's choices, said in the panel.

use crate::robot::RobotInstance;
use glam::DVec3;
use kine::fk;
use station_model::scene::{ObjectKind, Pose, Station};
use viewport::camera::Ray;
use viewport::pick::ray_mesh;
use virtual_controller::exec::TrajSample;

/// One collision found.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolHit {
    /// Virtual time of the sample, s.
    pub t: f64,
    /// The object the tool passes through.
    pub object: String,
    /// Where (world, mm).
    pub point: DVec3,
}

/// What the check found.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CollisionReport {
    /// Samples checked.
    pub samples: usize,
    /// The first hit of each stretch of hits (a new stretch starts after a
    /// clear sample), at most 50.
    pub hits: Vec<ToolHit>,
}

/// Check the tool along `trajectory` (every `stride`-th sample, and the
/// last). Without a tool, the flange's last 50 mm stand for one.
#[must_use]
pub fn tool_collisions(
    station: &Station,
    robot: &RobotInstance,
    trajectory: &[TrajSample],
    tip_clearance_mm: f64,
) -> CollisionReport {
    let base = station.world_pose(robot.base).unwrap_or(Pose::IDENTITY);
    let tool = robot.tframe();
    // Tool0: a short stub out of the flange face.
    let tip = if robot.tool.is_some() {
        tool.translation
    } else {
        DVec3::new(0.0, 0.0, 50.0)
    };
    let length = (tip.length() - tip_clearance_mm.max(0.0)).max(0.0);
    let mut report = CollisionReport::default();
    if length <= 1e-6 || trajectory.is_empty() {
        return report;
    }
    let parts: Vec<_> = station
        .objects()
        .iter()
        .filter(|o| {
            o.display.visible
                && matches!(
                    o.kind,
                    ObjectKind::Part | ObjectKind::Fixture | ObjectKind::Obstacle
                )
        })
        .filter_map(|o| {
            let mesh = station.mesh(o.mesh?)?;
            let world = station.world_pose(o.id)?;
            Some((o.name.clone(), mesh, world.inverse()))
        })
        .collect();
    let stride = (trajectory.len() / 2000).max(1);
    let mut in_hit = false;
    let picks = trajectory.iter().step_by(stride).chain(
        trajectory
            .last()
            .filter(|_| !(trajectory.len() - 1).is_multiple_of(stride)),
    );
    for s in picks {
        report.samples += 1;
        let flange = base.compose(fk::flange_pose(&robot.model, &s.joints));
        let from = flange.translation;
        let to = flange.transform_point(tip);
        let dir = (to - from).normalize_or_zero();
        let mut hit: Option<ToolHit> = None;
        for (name, mesh, inv) in &parts {
            let ray = Ray {
                origin: inv.transform_point(from),
                dir: inv.rotation * dir,
            };
            if let Some(h) = ray_mesh(ray, mesh)
                && h.t <= length
            {
                hit = Some(ToolHit {
                    t: s.t,
                    object: name.clone(),
                    point: from + dir * h.t,
                });
                break;
            }
        }
        match hit {
            Some(h) if !in_hit => {
                in_hit = true;
                if report.hits.len() < 50 {
                    report.hits.push(h);
                }
            }
            Some(_) => {}
            None => in_hit = false,
        }
    }
    report
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::robot::ToolDef;
    use crate::state::AppState;
    use station_model::mesh::Mesh;

    #[test]
    fn a_tool_through_a_part_is_found_and_a_clear_run_is_clear() {
        let mut state = AppState::demo();
        let tool = ToolDef::default();
        let AppState { robot, station, .. } = &mut state;
        let robot = robot.as_mut().unwrap();
        robot.set_tool(station, Some(tool)).unwrap();
        // The demo program runs over the plate: the tool works on its top.
        let sim = crate::program::simulate(
            &state.station,
            state.robot.as_ref().unwrap(),
            &state.program,
        )
        .unwrap();
        assert!(sim.report.error.is_none());
        let clear = tool_collisions(
            &state.station,
            state.robot.as_ref().unwrap(),
            &sim.report.trajectory,
            5.0,
        );
        assert!(clear.samples > 10);
        assert!(clear.hits.is_empty(), "{:?}", clear.hits);
        // A block where the tool's body passes at the end of the run.
        let robot = state.robot.as_ref().unwrap();
        let last = sim.report.trajectory.last().unwrap().joints;
        let flange = state
            .station
            .world_pose(robot.base)
            .unwrap()
            .compose(fk::flange_pose(&robot.model, &last));
        let mid = flange.transform_point(DVec3::new(0.0, 0.0, 150.0));
        let mesh = state.station.add_mesh(Mesh::cuboid(
            glam::Vec3::splat(-20.0),
            glam::Vec3::splat(20.0),
        ));
        state
            .station
            .add_object(
                "Clamp",
                ObjectKind::Obstacle,
                Pose::from_translation(mid),
                Some(mesh),
            )
            .unwrap();
        let hit = tool_collisions(
            &state.station,
            state.robot.as_ref().unwrap(),
            &sim.report.trajectory,
            5.0,
        );
        assert_eq!(hit.hits.len(), 1, "{:?}", hit.hits);
        assert_eq!(hit.hits[0].object, "Clamp");
        // Where the tool first enters the 40 mm block: on its surface.
        let d = (hit.hits[0].point - mid).abs();
        assert!(d.max_element() <= 20.0 + 1e-6, "{d:?}");
    }
}
