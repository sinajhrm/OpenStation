//! The viewport's interaction layer: the transform gizmo (hover, drag,
//! drawing) over the focused thing, the drag readout, and the axis triad in
//! the corner. The math is `viewport::gizmo`'s and the edits are
//! `crate::transform`'s; this module only turns the pointer into calls and
//! the gizmo into strokes.

use super::{Focus, OpenStationApp};
use crate::i18n::{EditText as E, te};
use crate::transform::{Subject, change_text};
use eframe::egui;
use glam::{DVec2, DVec3};
use viewport::camera::ViewPreset;
use viewport::gizmo::{CENTRE_PX, Gizmo, Handle, Layout, Mode};

const AXIS_COLORS: [egui::Color32; 3] = [
    egui::Color32::from_rgb(232, 72, 72),
    egui::Color32::from_rgb(96, 204, 92),
    egui::Color32::from_rgb(72, 136, 244),
];
const HOT: egui::Color32 = egui::Color32::from_rgb(255, 214, 64);
const VIEW_RING: egui::Color32 = egui::Color32::from_rgb(200, 204, 212);

fn pos(rect: egui::Rect, p: DVec2) -> egui::Pos2 {
    egui::pos2(rect.min.x + p.x as f32, rect.min.y + p.y as f32)
}

fn px(rect: egui::Rect, p: egui::Pos2) -> DVec2 {
    DVec2::new(f64::from(p.x - rect.min.x), f64::from(p.y - rect.min.y))
}

/// A scripted mouse drag on the gizmo (`--demo-drag`, dev): real pointer
/// events fed through eframe's input hook, so a smoke screenshot shows the
/// whole path working — hover, grab a handle, drag, release, undo entry.
#[derive(Debug, Clone, Default)]
pub(super) struct DemoDrag {
    /// Pointer positions (absolute points): press at the first, release at
    /// the last.
    path: Vec<egui::Pos2>,
    /// Events sent so far.
    step: usize,
    /// The release has been sent (or there was no gizmo to drag).
    pub(super) done: bool,
}

impl OpenStationApp {
    /// Feed the next event of the scripted drag, one per frame.
    pub(super) fn demo_drag_events(&mut self, raw: &mut egui::RawInput) {
        let Some(d) = self.demo_drag.as_ref() else {
            return;
        };
        if d.done || self.frames < 3 {
            return;
        }
        if d.path.is_empty() {
            let path = self.plan_demo_drag();
            let Some(d) = self.demo_drag.as_mut() else {
                return;
            };
            match path {
                Some(p) => d.path = p,
                None => d.done = true,
            }
            return;
        }
        let Some(d) = self.demo_drag.as_mut() else {
            return;
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let last = d.path.len() - 1;
        let event = match d.step {
            0 => egui::Event::PointerMoved(d.path[0]),
            1 => button(d.path[0], true),
            s if s - 1 <= last => egui::Event::PointerMoved(d.path[s - 1]),
            _ => {
                d.done = true;
                button(d.path[last], false)
            }
        };
        raw.events.push(event);
        d.step += 1;
    }

    /// Where the scripted drag goes: along the X arrow (Move), outward
    /// from the X box (Scale), or along the Z ring (Rotate).
    fn plan_demo_drag(&self) -> Option<Vec<egui::Pos2>> {
        const STEPS: u32 = 12;
        let rect = self.viewport_rect;
        let size = DVec2::new(f64::from(rect.width()), f64::from(rect.height()));
        let (g, l) = self.shown_gizmo(size)?;
        let c = l.centre;
        let (start, travel) = match g.mode {
            Mode::Move => {
                let tip = l.tips[0]?;
                (c + (tip - c) * 0.85, (tip - c).normalize() * 120.0)
            }
            Mode::Scale => {
                let tip = l.tips[0]?;
                (tip, (tip - c).normalize() * 60.0)
            }
            Mode::Rotate => {
                // The front point of the Z ring lowest on screen, dragged
                // along the ring.
                let ring = &l.rings[2];
                let n = ring.len();
                let i = (0..n)
                    .filter(|&i| ring[i].front)
                    .max_by(|&a, &b| ring[a].px.y.total_cmp(&ring[b].px.y))?;
                let along = ring[(i + 1) % n].px - ring[(i + n - 1) % n].px;
                (ring[i].px, along.normalize() * 120.0)
            }
        };
        g.hit(&l, start)?;
        Some(
            (0..=STEPS)
                .map(|k| pos(rect, start + travel * (f64::from(k) / f64::from(STEPS))))
                .collect(),
        )
    }

    /// What the gizmo grabs: the focused thing.
    pub(super) fn gizmo_subject(&self) -> Option<Subject> {
        match self.focus {
            Focus::Object(id) => Some(Subject::Object(id)),
            Focus::Target(id) => Some(Subject::Target(id)),
            Focus::Cell => self.cell_ui.gizmo_subject(),
            Focus::None | Focus::Multi => None,
        }
    }

    /// The gizmo shown now, with its layout.
    fn shown_gizmo(&self, size: DVec2) -> Option<(Gizmo, Layout)> {
        let state = &self.automation.state;
        let mode = self.tool.gizmo_mode()?;
        let g = if let Some(p) = state.transform_preview() {
            // The drag's gizmo, following its subject.
            let mut g = state.gizmo_for(p.subject, mode, self.space)?;
            g.origin = p.world.translation;
            g
        } else {
            state.gizmo_for(self.gizmo_subject()?, mode, self.space)?
        };
        let layout = g.layout(&state.camera, size)?;
        Some((g, layout))
    }

    /// Pointer input for the gizmo. True when it took the pointer this
    /// frame (the camera and the click-pick leave it alone then).
    pub(super) fn gizmo_input(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        rect: egui::Rect,
        size: DVec2,
    ) -> bool {
        let (ctrl, down) = ui.input(|i| (i.modifiers.command, i.pointer.primary_down()));
        // Ctrl inverts the snap setting.
        let steps = (self.snap_on != ctrl).then_some(self.steps);
        if self.automation.state.transforming() {
            if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
                self.automation
                    .state
                    .drag_transform(px(rect, p), size, steps);
            }
            if !down {
                let result = self.automation.state.finish_transform();
                self.status = match result {
                    Ok(Some(s)) => s,
                    Ok(None) => te(E::StatusNoChange).to_owned(),
                    Err(e) => e,
                };
                self.after_change();
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            return true;
        }
        // After Esc cancelled a drag, the held button does nothing until
        // it is released.
        if self.swallow_drag {
            if down {
                return true;
            }
            self.swallow_drag = false;
        }
        self.hover_handle = None;
        let Some((g, layout)) = self.shown_gizmo(size) else {
            return false;
        };
        if let Some(h) = response.hover_pos() {
            self.hover_handle = g.hit(&layout, px(rect, h));
        }
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            && let Some(handle) = g.hit(&layout, px(rect, origin))
            && let Some(subject) = self.gizmo_subject()
            && let Some(mode) = self.tool.gizmo_mode()
        {
            let state = &mut self.automation.state;
            if state.begin_transform(subject, mode, self.space, handle, px(rect, origin), size) {
                if let Some(now) = response.interact_pointer_pos() {
                    state.drag_transform(px(rect, now), size, steps);
                }
                self.automation.playback.playing = false;
                return true;
            }
        }
        if self.hover_handle.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            // A click on a handle is not a pick.
            if response.clicked() {
                return true;
            }
        }
        false
    }

    /// Draw the gizmo and, during a drag, what it has done so far.
    pub(super) fn draw_gizmo(&self, ui: &egui::Ui, rect: egui::Rect, size: DVec2) {
        let Some((g, l)) = self.shown_gizmo(size) else {
            return;
        };
        let painter = ui.painter_at(rect);
        let active = self.automation.state.transform_handle();
        let hot =
            |h: Handle| active == Some(h) || (active.is_none() && self.hover_handle == Some(h));
        let dim = |h: Handle| active.is_some() && active != Some(h);
        let color = |h: Handle, base: egui::Color32| {
            if hot(h) {
                HOT
            } else if dim(h) {
                base.gamma_multiply(0.35)
            } else {
                base
            }
        };
        let c = pos(rect, l.centre);
        match g.mode {
            Mode::Move | Mode::Scale => {
                if g.mode == Mode::Move {
                    for (k, quad) in l.planes.iter().enumerate() {
                        let Some(q) = quad else { continue };
                        let h = Handle::Plane(k);
                        let col = color(h, AXIS_COLORS[k]);
                        let pts: Vec<egui::Pos2> = q.iter().map(|p| pos(rect, *p)).collect();
                        painter.add(egui::Shape::convex_polygon(
                            pts,
                            col.gamma_multiply(if hot(h) { 0.55 } else { 0.28 }),
                            egui::Stroke::new(1.0, col),
                        ));
                    }
                }
                for (i, tip) in l.tips.iter().enumerate() {
                    let Some(tip) = tip else { continue };
                    let h = Handle::Axis(i);
                    let col = color(h, AXIS_COLORS[i]);
                    let t = pos(rect, *tip);
                    painter.line_segment([c, t], egui::Stroke::new(3.0, col));
                    let dir = (t - c).normalized();
                    if g.mode == Mode::Move {
                        // Arrowhead.
                        let side = egui::vec2(-dir.y, dir.x);
                        let head = [t + dir * 12.0, t - side * 6.0, t + side * 6.0];
                        painter.add(egui::Shape::convex_polygon(
                            head.to_vec(),
                            col,
                            egui::Stroke::NONE,
                        ));
                    } else {
                        painter.rect_filled(
                            egui::Rect::from_center_size(t, egui::vec2(10.0, 10.0)),
                            egui::CornerRadius::same(1),
                            col,
                        );
                    }
                }
                let centre_handle = if g.mode == Mode::Move {
                    Handle::View
                } else {
                    Handle::Uniform
                };
                let col = color(centre_handle, egui::Color32::from_rgb(235, 235, 240));
                if g.mode == Mode::Move {
                    painter.circle_stroke(c, CENTRE_PX as f32 * 0.8, egui::Stroke::new(2.0, col));
                } else {
                    painter.rect_filled(
                        egui::Rect::from_center_size(c, egui::vec2(12.0, 12.0)),
                        egui::CornerRadius::same(2),
                        col,
                    );
                }
            }
            Mode::Rotate => {
                let col = color(Handle::ViewRing, VIEW_RING);
                painter.circle_stroke(c, l.view_ring_px as f32, egui::Stroke::new(1.5, col));
                // Back halves first, then the front halves over them.
                for front in [false, true] {
                    for (k, ring) in l.rings.iter().enumerate() {
                        let h = Handle::Ring(k);
                        let col = color(h, AXIS_COLORS[k]);
                        let n = ring.len();
                        for s in 0..n {
                            let (a, b) = (ring[s], ring[(s + 1) % n]);
                            if (a.front && b.front) != front {
                                continue;
                            }
                            let stroke = if front {
                                egui::Stroke::new(if hot(h) { 3.5 } else { 2.5 }, col)
                            } else {
                                egui::Stroke::new(1.2, col.gamma_multiply(0.35))
                            };
                            painter.line_segment([pos(rect, a.px), pos(rect, b.px)], stroke);
                        }
                    }
                }
            }
        }
        // The readout next to the pointer.
        if let Some(change) = self
            .automation
            .state
            .transform_preview()
            .and_then(|p| p.change)
            && let Some(p) = ui.input(|i| i.pointer.latest_pos())
        {
            let galley = painter.layout_no_wrap(
                change_text(change),
                egui::FontId::monospace(13.0),
                egui::Color32::WHITE,
            );
            let at = p + egui::vec2(18.0, 14.0);
            let bg = egui::Rect::from_min_size(
                at - egui::vec2(6.0, 3.0),
                galley.size() + egui::vec2(12.0, 6.0),
            );
            painter.rect_filled(
                bg,
                egui::CornerRadius::same(4),
                egui::Color32::from_black_alpha(190),
            );
            painter.galley(at, galley, egui::Color32::WHITE);
        }
    }

    /// The world axes in the bottom-left corner, as the camera sees them.
    /// Clicking a letter looks along that axis (X: front, Y: right, Z:
    /// top).
    pub(super) fn axis_triad(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        const LEN: f32 = 34.0;
        let centre = egui::pos2(rect.min.x + 54.0, rect.max.y - 54.0);
        let cam = &self.automation.state.camera;
        let (right, up, back) = (cam.right(), cam.up(), cam.back());
        let mut axes: Vec<(usize, DVec3)> = vec![(0, DVec3::X), (1, DVec3::Y), (2, DVec3::Z)];
        // Farthest first, so the nearest is drawn on top.
        axes.sort_by(|a, b| a.1.dot(back).total_cmp(&b.1.dot(back)));
        let painter = ui.painter_at(rect);
        painter.circle_filled(centre, LEN + 12.0, egui::Color32::from_black_alpha(90));
        let mut clicked = None;
        for (i, a) in axes {
            let d = egui::vec2(a.dot(right) as f32, -(a.dot(up) as f32));
            let tip = centre + d * LEN;
            painter.line_segment([centre, tip], egui::Stroke::new(2.5, AXIS_COLORS[i]));
            let label_at = centre + d * (LEN + 9.0);
            let r = egui::Rect::from_center_size(label_at, egui::vec2(16.0, 16.0));
            let resp = ui.interact(
                r,
                ui.scope_id().with(("axis_triad", i)),
                egui::Sense::click(),
            );
            let col = if resp.hovered() { HOT } else { AXIS_COLORS[i] };
            painter.circle_filled(label_at, 8.0, egui::Color32::from_black_alpha(160));
            painter.text(
                label_at,
                egui::Align2::CENTER_CENTER,
                ["X", "Y", "Z"][i],
                egui::FontId::proportional(12.0),
                col,
            );
            if resp.on_hover_text(te(E::TriadHint)).clicked() {
                clicked = Some([ViewPreset::Front, ViewPreset::Right, ViewPreset::Top][i]);
            }
        }
        if let Some(v) = clicked {
            self.automation.state.camera.set_preset(v);
        }
    }
}
