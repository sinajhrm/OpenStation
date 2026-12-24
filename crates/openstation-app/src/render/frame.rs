//! The station's part of a frame of the 3D view: parts, the robot and its
//! tool, targets, the program's paths, work objects, the overlays the view
//! settings turn on, and the camera's constants. The window starts every
//! frame from it and adds its own extras (the Move window's see-through
//! copies, the robot under the pointer, traces, measurements, an opened
//! backup's lines); a picture taken without the window
//! ([`super::offscreen`]) draws exactly this, so the two cannot drift
//! apart. For the full story: docs/decisions.md, package M8-2a11.

use super::geometry::{self, LineVertex};
use super::plan::{self, EdgeLook, ObjectDraw};
use super::{DrawItem, EdgeStyle, Globals, SceneFrame};
use crate::look::{Pen, Role};
use crate::program::MoveKind;
use crate::state::AppState;
use crate::transform::Subject;
use glam::{DVec2, DVec3};
use station_model::scene::{DisplayMode, MeshId, ObjectId, ObjectKind, Pose, Rgba, TargetId};
use viewport::camera::Camera;

/// What the view shows besides the station itself: the window's View menu
/// switches, what has the focus and what is under the pointer, the bodies
/// in contact, and which meshes the renderer already holds.
#[derive(Debug, Clone, PartialEq)]
pub struct StationView {
    /// The floor grid.
    pub grid: bool,
    /// Work objects' triads.
    pub frames: bool,
    /// Station targets.
    pub targets: bool,
    /// The station program's paths.
    pub paths: bool,
    /// The robot's wrist-reach envelope.
    pub reach_envelope: bool,
    /// The station target that has the focus (drawn as selected).
    pub focus_target: Option<TargetId>,
    /// The object under the pointer.
    pub hover_object: Option<ObjectId>,
    /// The station target under the pointer.
    pub hover_target: Option<TargetId>,
    /// Bodies in contact: their objects and where they touch (world, mm).
    pub contacts: Vec<([Option<ObjectId>; 2], DVec3)>,
    /// Meshes with an index below this are held by the renderer already
    /// (none of them is handed over again).
    pub sent_meshes: usize,
}

impl Default for StationView {
    /// As a window that has just opened shows the station: grid, frames,
    /// targets and paths on, the reach envelope off, nothing under the
    /// pointer, no contact, every mesh to hand over.
    fn default() -> Self {
        Self {
            grid: true,
            frames: true,
            targets: true,
            paths: true,
            reach_envelope: false,
            focus_target: None,
            hover_object: None,
            hover_target: None,
            contacts: Vec::new(),
            sent_meshes: 0,
        }
    }
}

/// How many mesh slots the station's objects use (the highest mesh index
/// plus one).
#[must_use]
pub fn mesh_count(state: &AppState) -> usize {
    state
        .station
        .objects()
        .iter()
        .filter_map(|o| o.mesh)
        .map(|m| m.0 + 1)
        .max()
        .unwrap_or(0)
}

/// An sRGB colour as the renderer's linear colour.
#[must_use]
pub fn linear(c: [u8; 4]) -> [f32; 4] {
    let [r, g, b] = plan::linear_from_srgb([c[0], c[1], c[2]]);
    [r, g, b, f32::from(c[3]) / 255.0]
}

/// A cross of three lines through `p`, `half` mm each way (the same cross
/// the opened backup's targets get).
fn push_cross(out: &mut Vec<LineVertex>, p: DVec3, half: f64, color: [u8; 4], pen: Pen) {
    for axis in [DVec3::X, DVec3::Y, DVec3::Z] {
        geometry::push_segment(
            out,
            (p - axis * half).as_vec3(),
            (p + axis * half).as_vec3(),
            color,
            pen,
        );
    }
}

/// Everything the station shows from `camera` in a view of `viewport_px`
/// (width, height in pixels), sorted for drawing. `frame_no` is 0 and
/// `reset_meshes` false: the window sets its own.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn station_frame(
    state: &AppState,
    camera: &Camera,
    view: &StationView,
    viewport_px: DVec2,
) -> SceneFrame {
    let aspect = viewport_px.x / viewport_px.y;
    let eye = camera.eye();
    let globals = Globals {
        view_proj: camera.view_projection(aspect).as_mat4().to_cols_array_2d(),
        eye: [eye.x as f32, eye.y as f32, eye.z as f32, 0.0],
        light: {
            let l = DVec3::new(0.35, 0.25, 1.0).normalize();
            [l.x as f32, l.y as f32, l.z as f32, 0.0]
        },
        misc: [3.0, viewport_px.x as f32, viewport_px.y as f32, 1.0],
        halo: crate::look::halo_color(),
        pens: crate::look::gpu_pens(),
    };

    let mut lines: Vec<LineVertex> = if view.grid {
        geometry::grid_lines(10, 500.0, 2)
    } else {
        Vec::new()
    };
    // How parts' edges are drawn: the pens' widths and colours.
    let edge_w = crate::look::width(Pen::Edge);
    let sel_w = crate::look::width(Pen::Selected);
    let hover_w = crate::look::width(Pen::Hover);
    let edge_role = crate::look::color(Role::Edge);
    let sel_lin = linear(crate::look::color(Role::Selected));
    let hover_lin = linear(crate::look::color(Role::Hover));
    let mut items = Vec::new();
    let preview = state.transform_preview();
    // Bodies in contact (the collision check during playback, the live
    // highlight): a handful at most.
    let contacts = &view.contacts;

    for obj in state.station.objects() {
        let selected = state.selected == Some(obj.id) || state.selection.objects.contains(&obj.id);
        let in_contact = contacts.iter().any(|(ids, _)| ids.contains(&Some(obj.id)));
        // Under the pointer (the selection is not also "hovered").
        let hover = !selected && view.hover_object == Some(obj.id);
        // Edges: the selection outlined bold (a CAD part's real edges, or a
        // small mesh's), the part under the pointer outlined, the edge
        // display modes as the Edge pen says.
        let outlined = obj
            .mesh
            .and_then(|m| state.station.mesh(m))
            .is_some_and(plan::outlined);
        // What this object draws, from the station as it is this frame
        // (hidden, its own or the global display mode, its opacity).
        let draw = plan::object_draw(&state.station, obj.id, selected, hover, outlined);
        if draw == ObjectDraw::Hidden {
            continue;
        }
        let Some(world) = state.station.world_pose(obj.id) else {
            continue;
        };
        if obj.kind == ObjectKind::WorkObject && view.frames {
            let pen = if selected { Pen::Selected } else { Pen::Frame };
            geometry::push_triad(&mut lines, world, 150.0, pen);
        }
        let Some(mesh_id) = obj.mesh else { continue };
        let (mode, opacity) = match draw {
            ObjectDraw::Hidden | ObjectDraw::NoGeometry => continue,
            ObjectDraw::BoundingBox { .. } => {
                if let Some(mesh) = state.station.mesh(mesh_id)
                    && let Some(bounds) = mesh.bounds()
                {
                    let Rgba([r, g, b, _]) = obj.display.color;
                    let color = if selected {
                        crate::look::color(Role::Selected)
                    } else {
                        [(r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8, 255]
                    };
                    let pen = if selected {
                        Pen::Selected
                    } else {
                        Pen::Envelope
                    };
                    geometry::push_aabb(&mut lines, bounds, world, color, pen);
                }
                continue;
            }
            ObjectDraw::Mesh { mode, opacity, .. } => (mode, opacity),
        };
        let Rgba([r, g, b, _]) = obj.display.color;
        // In contact: toward the collision colour first, then the selected
        // and hover tints over it.
        let [r, g, b] = if in_contact {
            crate::look::collision_tint([r, g, b])
        } else {
            [r, g, b]
        };
        // Selected: toward orange; under the pointer: toward light blue.
        let tint = |c: f32, toward: f32, hot: f32| {
            if selected {
                c * 0.55 + toward * 0.45
            } else if hover {
                c * 0.7 + hot * 0.3
            } else {
                c
            }
        };
        let color = [
            tint(r, 1.0, 0.55),
            tint(g, 0.55, 0.8),
            tint(b, 0.1, 1.0),
            opacity,
        ];
        // A scale drag in progress shows the part stretched about its own
        // origin; the mesh is only rebuilt on release.
        let mut affine = world.to_affine();
        if let Some(p) = &preview
            && p.subject == Subject::Object(obj.id)
            && p.scale != DVec3::ONE
        {
            affine *= glam::DAffine3::from_scale(p.scale);
        }
        let own = if edge_role[3] > 0 {
            linear(edge_role)
        } else if mode == DisplayMode::Wireframe {
            [color[0], color[1], color[2], 1.0]
        } else {
            [color[0] * 0.25, color[1] * 0.25, color[2] * 0.25, 1.0]
        };
        let edges = plan::edge_look(mode, selected, hover, outlined).map(|look| match look {
            EdgeLook::Selected => EdgeStyle {
                color: sel_lin,
                width: sel_w * 0.75,
                halo: true,
            },
            EdgeLook::Hovered => EdgeStyle {
                color: hover_lin,
                width: hover_w * 0.6,
                halo: false,
            },
            EdgeLook::Own => EdgeStyle {
                color: own,
                width: edge_w,
                halo: false,
            },
        });
        items.push(DrawItem {
            mesh: mesh_id.0,
            model: glam::DMat4::from(affine).as_mat4().to_cols_array_2d(),
            color,
            mode,
            depth: (world.translation - eye).length(),
            edges,
        });
    }

    // A cross where each pair in contact touches.
    for (_, point) in contacts {
        push_cross(
            &mut lines,
            *point,
            30.0,
            crate::look::color(Role::Collision),
            Pen::Selected,
        );
    }

    // Station targets; focused or multi-selected ones stand out.
    if view.targets {
        for target in state.station.targets() {
            if let Some(pose) = state.station.target_world_pose(target.id) {
                if view.focus_target == Some(target.id)
                    || state.selection.targets.contains(&target.id)
                {
                    geometry::push_triad(&mut lines, pose, 110.0, Pen::Selected);
                    push_cross(
                        &mut lines,
                        pose.translation,
                        25.0,
                        crate::look::color(Role::Selected),
                        Pen::Selected,
                    );
                } else if view.hover_target == Some(target.id) {
                    geometry::push_triad(&mut lines, pose, 85.0, Pen::Hover);
                    push_cross(
                        &mut lines,
                        pose.translation,
                        20.0,
                        crate::look::color(Role::Hover),
                        Pen::Hover,
                    );
                } else {
                    geometry::push_triad(&mut lines, pose, 60.0, Pen::Target);
                }
            }
        }
    }
    // The station program's path as programmed (an imported cell draws its
    // own).
    if state.cell.is_none() && view.paths {
        push_program_path(state, &mut lines);
    }

    // Optional verified wrist-reach envelope of the robot (computed
    // directly from the robot model's verified OffsetWristParams).
    if view.reach_envelope
        && let Some(robot) = &state.robot
    {
        push_reach_envelope(state, robot, &mut lines);
    }

    // Flange triad: where the robot's mounting flange is right now.
    if let Some(robot) = &state.robot
        && let Some(flange) = robot.flange_world(&state.station)
    {
        geometry::push_triad(&mut lines, flange, 120.0, Pen::Frame);
    }

    // Hand the renderer the meshes it does not hold yet, as shared handles
    // (no vertex is copied here, and no edge list is built: the renderer
    // builds a mesh's edges when it first draws them).
    let new_meshes = (view.sent_meshes..mesh_count(state))
        .filter_map(|id| state.station.mesh_arc(MeshId(id)).map(|m| (id, m)))
        .collect();

    let mut frame = SceneFrame {
        globals,
        items,
        lines,
        new_meshes,
        reset_meshes: false,
        frame_no: 0,
    };
    frame.sort();
    frame
}

/// The station program's path as programmed, from the robot's flange to
/// each row's target: MoveJ grey, MoveL cyan, MoveC violet along the arc
/// the executor runs (yellow when selected). Uses the exact polylines that
/// 3D click- and box-picking test against.
fn push_program_path(state: &AppState, out: &mut Vec<LineVertex>) {
    for mv in crate::selection::station_move_polylines(state) {
        let selected = state.selection.path_moves.contains(&(mv.path, mv.row))
            || state.selection.paths.contains(&mv.path);
        let (color, pen) = if selected {
            (crate::look::color(Role::Selected), Pen::Selected)
        } else {
            let role = match mv.kind {
                MoveKind::Joint => Role::Joint,
                MoveKind::Linear => Role::Linear,
                MoveKind::Circular { .. } => Role::Circular,
            };
            (crate::look::color(role), Pen::Path)
        };
        for w in mv.points.windows(2) {
            if let [a, b] = w {
                geometry::push_segment(out, a.as_vec3(), b.as_vec3(), color, pen);
            }
        }
    }
}

/// Draw the robot's verified maximum wrist reach envelope as three subtle
/// wireframe circles (horizontal at shoulder height, vertical XZ, vertical YZ),
/// computed directly from `OffsetWristParams` (no invented dimensions).
fn push_reach_envelope(
    state: &AppState,
    robot: &crate::robot::RobotInstance,
    out: &mut Vec<LineVertex>,
) {
    let kine::model::Family::OffsetSphericalWrist(p) = robot.model.family else {
        return;
    };
    let base = state
        .station
        .world_pose(robot.base)
        .unwrap_or(Pose::IDENTITY);
    let reach = p.a1 + p.a2 + p.l2();
    let centre = DVec3::new(0.0, 0.0, p.d1);
    const SEGMENTS: u32 = 72;
    let [r, g, b, _] = crate::look::color(Role::Envelope);
    let color = [r, g, b, 160];
    let ring = |out: &mut Vec<LineVertex>, u: DVec3, v: DVec3| {
        for k in 0..SEGMENTS {
            let a0 = std::f64::consts::TAU * f64::from(k) / f64::from(SEGMENTS);
            let a1 = std::f64::consts::TAU * f64::from(k + 1) / f64::from(SEGMENTS);
            let p0 = base.transform_point(centre + (u * a0.cos() + v * a0.sin()) * reach);
            let p1 = base.transform_point(centre + (u * a1.cos() + v * a1.sin()) * reach);
            geometry::push_segment(out, p0.as_vec3(), p1.as_vec3(), color, Pen::Envelope);
        }
    };
    ring(out, DVec3::X, DVec3::Y);
    ring(out, DVec3::X, DVec3::Z);
    ring(out, DVec3::Y, DVec3::Z);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::api::{self, Call, Ctx};
    use crate::hook::AppAutomation;

    const SIZE: DVec2 = DVec2::new(1280.0, 800.0);

    /// The commands of the station the test draws: `station.new
    /// table=true`, a target on the table and a path to it.
    const STATION: [&str; 4] = [
        "station.new table=true",
        "target.create name=T1 at=1500,0,800",
        "path.new name=P1",
        "path.add path=P1 target=T1",
    ];

    fn station() -> AppAutomation {
        let mut app = AppAutomation::default();
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        for line in STATION {
            api::run(&mut ctx, &Call::parse(line).unwrap()).unwrap();
        }
        app
    }

    fn with_pen(frame: &SceneFrame, pen: Pen) -> usize {
        let pen = u32::from(pen as u8);
        frame.lines.iter().filter(|v| v.pen == pen).count()
    }

    /// The objects the station shows with a mesh (each is one draw item).
    fn shown_with_mesh(state: &AppState) -> Vec<usize> {
        state
            .station
            .objects()
            .iter()
            .filter(|o| o.display.visible)
            .filter_map(|o| o.mesh.map(|m| m.0))
            .collect()
    }

    #[test]
    fn station_frame_draws_every_visible_thing() {
        // GIVEN the station `station.new table=true` builds, a target on
        // the table and a path to it.
        let mut app = station();
        let state = &app.state;
        let robot_links = state.station.objects().len();
        assert!(robot_links >= 8, "a table and a robot of 7 bodies at least");
        // WHEN the station's part of a frame is built.
        let frame = station_frame(state, &state.camera, &StationView::default(), SIZE);
        // THEN one draw item per visible object with a mesh (the table and
        // the robot's links), each mesh handed over once …
        let mut drawn: Vec<usize> = frame.items.iter().map(|i| i.mesh).collect();
        let mut shown = shown_with_mesh(state);
        drawn.sort_unstable();
        shown.sort_unstable();
        assert_eq!(drawn, shown);
        assert!(drawn.len() >= 8, "{drawn:?}");
        let handed: Vec<usize> = frame.new_meshes.iter().map(|(id, _)| *id).collect();
        assert_eq!(handed.len(), mesh_count(state), "{handed:?}");
        // … the grid first, the target's triad (three lines), the path to
        // the target and the flange's triad.
        let grid = geometry::grid_lines(10, 500.0, 2);
        assert_eq!(frame.lines[..grid.len()], grid[..]);
        assert_eq!(with_pen(&frame, Pen::Target), 6);
        assert!(with_pen(&frame, Pen::Path) >= 2);
        assert!(with_pen(&frame, Pen::Frame) >= 6);
        // The view's switches leave them out.
        let bare = StationView {
            grid: false,
            targets: false,
            paths: false,
            ..StationView::default()
        };
        let off = station_frame(state, &state.camera, &bare, SIZE);
        assert_eq!(with_pen(&off, Pen::Target), 0);
        assert_eq!(with_pen(&off, Pen::Path), 0);
        assert_eq!(
            off.lines.len() + grid.len() + 6,
            frame.lines.len() - with_pen(&frame, Pen::Path)
        );
        // Meshes the renderer holds are not handed over again.
        let held = StationView {
            sent_meshes: mesh_count(state),
            ..StationView::default()
        };
        assert!(
            station_frame(state, &state.camera, &held, SIZE)
                .new_meshes
                .is_empty()
        );

        // A hidden part draws nothing.
        let table = state.object_by_name("Table").unwrap();
        let table_mesh = state.station.object(table).unwrap().mesh.unwrap().0;
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        api::run(
            &mut ctx,
            &Call::parse("display.set objects=Table visible=false").unwrap(),
        )
        .unwrap();
        let state = &app.state;
        let hidden = station_frame(state, &state.camera, &StationView::default(), SIZE);
        assert_eq!(hidden.items.len(), frame.items.len() - 1);
        assert!(hidden.items.iter().all(|i| i.mesh != table_mesh));
    }

    #[test]
    fn the_window_starts_its_frame_from_the_station_frame() {
        use crate::ui::{Startup, testkit::Headless};
        // GIVEN the same station in the window (no frame drawn yet: nothing
        // under the pointer, no Move window, no trace).
        let mut h = Headless::new(Startup::default());
        for line in STATION {
            h.run(line).unwrap();
        }
        // WHEN the window builds what its 3D view draws.
        let window = h.scene_frame();
        // THEN it is the station's part, nothing more.
        let state = &h.app.automation.state;
        let mine = station_frame(state, &state.camera, &StationView::default(), SIZE);
        assert_eq!(window.globals, mine.globals);
        assert_eq!(window.items, mine.items);
        assert_eq!(window.lines, mine.lines);
        let ids = |f: &SceneFrame| f.new_meshes.iter().map(|(id, _)| *id).collect::<Vec<_>>();
        assert_eq!(ids(&window), ids(&mine));
    }
}
