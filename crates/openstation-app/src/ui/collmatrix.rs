//! The collision check in the window, beside its card (`simview`): the
//! collision matrix editor, the contact highlight in the 3D view (tint, a
//! cross at the contact, a label naming both bodies) and the live
//! highlight while the robot is jogged and a run plays.
//!
//! Every change the editor makes is `collision.matrix` through the engine
//! (one undo step per click, shown in the Command line), the same for a
//! station and an opened backup. A frame's share of the highlight costs in
//! proportion to the contacts shown (and the run's events up to the time
//! shown), never to the meshes: the live check runs on a worker thread on
//! a kept scene ([`crate::collision::LiveCheck`]). For the full story:
//! docs/decisions.md, package M3-b4b.

use super::OpenStationApp;
use super::shell::fill;
use crate::api::Call;
use crate::collision::{self, LiveCheck};
use crate::i18n::{WorkText as W, tw};
use crate::look::Role;
use crate::program::Simulation;
use eframe::egui;
use glam::{DVec2, DVec3};
use kine::collide::{BodyKey, Matrix, OffReason};
use station_model::mesh::Mesh;
use station_model::scene::{MeshId, ObjectId};
use std::sync::Arc;
use std::time::Duration;

/// Two bodies in contact that the 3D view shows now.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Contact {
    /// Their station objects (the stub that stands for a missing tool in
    /// an opened backup has none: nothing of it is tinted, the cross and
    /// label still show).
    pub ids: [Option<ObjectId>; 2],
    /// Where (world, mm).
    pub point: DVec3,
    /// The first body's name.
    pub a: String,
    /// The second body's name.
    pub b: String,
}

/// One body of the matrix editor.
#[derive(Debug, Clone)]
struct Body {
    key: BodyKey,
    /// As the editor shows it: Base, Link 1 … Link 6, Tool (its name), a
    /// part's name.
    label: String,
    /// How `collision.matrix` names it: the object's name when that names
    /// it alone, else `id:<n>`; the stub (an opened backup's robot without
    /// a tool) `tool`. A station's robot without a tool has no tool row.
    entry: String,
}

/// What the editor shows, made when the station changes (not each frame).
#[derive(Debug, Clone)]
struct MatrixView {
    bodies: Vec<Body>,
    default: Matrix,
    /// Parts the check leaves out (hidden, carried by the arm, no shape).
    left_out: Vec<String>,
}

/// What the editor's view was made from: the undo history's generation,
/// the station's first mesh (kept alive in the cache, so its address names
/// this station), the object count, the robot, its tool and what stands
/// for the tool (a station's robot without one has no tool row, an opened
/// backup's has the stub's).
type Stamp = (
    u64,
    usize,
    usize,
    Option<u64>,
    Option<u64>,
    Option<collision::ToolBody>,
);

fn stamp(state: &crate::state::AppState) -> Stamp {
    let robot = state.robot.as_ref();
    (
        state.journal.generation(),
        state
            .station
            .mesh_arc(MeshId(0))
            .map_or(0, |m| Arc::as_ptr(&m).addr()),
        state.station.objects().len(),
        robot.map(|r| r.base.0),
        robot.and_then(|r| r.tool_object).map(|t| t.0),
        collision::tool_body(state),
    )
}

/// The collision check's window state.
#[derive(Debug, Default)]
pub(super) struct CollisionUi {
    /// The matrix editor is open.
    pub matrix_open: bool,
    /// The editor's view, what it was made from and the station's first
    /// mesh then (`None` inside: no robot).
    view: Option<(Stamp, Option<Arc<Mesh>>, Option<MatrixView>)>,
    /// Where the editor drew each pair's box this frame (tests click them).
    pub cells: Vec<((BodyKey, BodyKey), egui::Rect)>,
    /// The live highlight.
    pub live: LiveCheck,
    /// A check of the station's last run waits for the check running now.
    pub auto_pending: bool,
    /// The check of an AI client's station run, waiting likewise.
    pub waiting: Option<super::simview::WaitingCheck>,
    /// The contacts shown this frame.
    pub contacts: Vec<Contact>,
    /// The verification scene: show the first contact once the check ends.
    pub demo_seek: bool,
}

/// The body's label in the editor.
fn label_of(key: BodyKey, name: &str) -> String {
    match key {
        BodyKey::Link(0) => tw(W::CollMatrixBase).to_owned(),
        BodyKey::Link(k) => fill(tw(W::CollMatrixLink), &[&k]),
        BodyKey::Tool => fill(tw(W::CollMatrixTool), &[&name]),
        BodyKey::Object(_) => name.to_owned(),
    }
}

/// Why a pair is or is not checked, in the editor's words.
fn reason_text(on: bool, why: Option<OffReason>) -> &'static str {
    match (on, why) {
        (true, _) | (false, None) => tw(W::CollMatrixOn),
        (false, Some(OffReason::Adjacent)) => tw(W::CollMatrixOffAdjacent),
        (false, Some(OffReason::TouchAtHome)) => tw(W::CollMatrixOffHome),
        (false, Some(OffReason::User)) => tw(W::CollMatrixOffUser),
    }
}

/// The `collision.matrix` call that turns every pair of body `i` with the
/// others off while any of them is checked, else on. `None` when the body
/// pairs with nothing the check can look at.
fn toggle_body(bodies: &[Body], current: &Matrix, i: usize) -> Option<Call> {
    let me = bodies.get(i)?;
    let others: Vec<&Body> = bodies
        .iter()
        .filter(|b| !collision::never_checked(me.key, b.key))
        .collect();
    if others.is_empty() {
        return None;
    }
    let any_on = others.iter().any(|b| current.enabled(me.key, b.key));
    let list: Vec<&str> = others.iter().map(|b| b.entry.as_str()).collect();
    Some(
        Call::new("collision.matrix")
            .with("a", &me.entry)
            .with("b", list.join(","))
            .with("on", if any_on { "false" } else { "true" }),
    )
}

impl OpenStationApp {
    /// Once per frame: an automatic check waiting for the running one, and
    /// the live highlight (a few comparisons; the check itself runs on its
    /// worker).
    pub(super) fn collision_tick(&mut self, ctx: &egui::Context) {
        let _t = crate::perf::span("collision");
        self.start_waiting_check();
        if self.coll.auto_pending && !self.tasks.running(tw(W::CollisionTask)) {
            self.coll.auto_pending = false;
            self.start_auto_check();
        }
        let on = self.settings.collision_live();
        if self.coll.live.poll(&self.automation.state, on) {
            ctx.request_repaint();
        }
        if self.coll.live.busy() {
            // Until the answer is in.
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    /// The contacts to show now: those of the shown run's check at the
    /// playback time, and the live highlight's.
    fn active_contacts(&self) -> Vec<Contact> {
        let mut out: Vec<Contact> = Vec::new();
        let mut push = |c: Contact| {
            if !out.iter().any(|x| x.a == c.a && x.b == c.b) {
                out.push(c);
            }
        };
        if let (Some(sim), Some(report)) = (&self.automation.last_sim, &self.automation.collisions)
            && (report.run.is_none() || report.run == Some(sim.run_id()))
        {
            let end = sim
                .report
                .trajectory
                .last()
                .map_or(sim.report.cycle_time_s, |s| s.t);
            for e in collision::active_at(&report.events, self.automation.playback.t, end) {
                push(Contact {
                    ids: [e.a_id, e.b_id],
                    point: e.point,
                    a: e.a.clone(),
                    b: e.b.clone(),
                });
            }
        }
        if self.settings.collision_live() {
            for h in self.coll.live.hits() {
                push(Contact {
                    ids: [h.a_id, h.b_id],
                    point: h.point,
                    a: h.a.clone(),
                    b: h.b.clone(),
                });
            }
        }
        out
    }

    /// The contacts of this frame: the frame tints their bodies and marks
    /// the contact points. Before the frame is built.
    pub(super) fn collision_contacts(&mut self) {
        let _t = crate::perf::span("collision");
        self.coll.contacts = self.active_contacts();
    }

    /// The labels of this frame's contacts, beside the contact (or in the
    /// view's corner when the contact is out of sight): the highlight is
    /// never colour alone. They need no renderer. With one they are painted
    /// after the scene: what is painted before it lies under the 3D picture
    /// and is never seen (a window test without a renderer cannot tell;
    /// `the_labels_are_painted_over_the_scene` reads the order instead).
    pub(super) fn collision_labels(&self, ui: &egui::Ui, rect: egui::Rect, vp: DVec2) {
        let _t = crate::perf::span("collision");
        if self.coll.contacts.is_empty() {
            return;
        }
        let painter = ui.painter_at(rect);
        let [r, g, b, _] = crate::look::color(Role::Collision);
        let back = egui::Color32::from_rgb(r, g, b);
        let mut corner = 0.0_f32;
        for c in &self.coll.contacts {
            let text = fill(tw(W::CollisionLabel), &[&c.a, &c.b]);
            #[allow(clippy::cast_possible_truncation, reason = "screen points")]
            let beside = self
                .automation
                .state
                .camera
                .project(c.point, vp)
                .map(|p| rect.min + egui::vec2(p.x as f32 + 14.0, p.y as f32 - 24.0))
                .filter(|p| rect.shrink(4.0).contains(*p));
            let at = beside.unwrap_or_else(|| {
                let p = rect.min + egui::vec2(12.0, 44.0 + corner);
                corner += 22.0;
                p
            });
            let galley = painter.layout_no_wrap(
                text,
                egui::FontId::proportional(13.0),
                egui::Color32::WHITE,
            );
            let frame = egui::Rect::from_min_size(at, galley.size()).expand(4.0);
            painter.rect_filled(frame, 4.0, back);
            painter.galley(at, galley, egui::Color32::WHITE);
        }
    }

    /// Open the collision matrix editor (Simulation ▸ Collision matrix,
    /// the collision card).
    pub(super) fn open_collision_matrix(&mut self) {
        self.coll.matrix_open = true;
    }

    /// Make the editor's view again when the station changed.
    fn refresh_matrix_view(&mut self) {
        let state = &self.automation.state;
        let now = stamp(state);
        if self.coll.view.as_ref().is_some_and(|(s, ..)| *s == now) {
            return;
        }
        let view = collision::default_matrix(state).ok().map(|default| {
            let mut bodies = Vec::new();
            let mut left_out = Vec::new();
            for b in collision::bodies(state) {
                if b.unchecked.is_some() {
                    left_out.push(b.name);
                    continue;
                }
                let entry = match b.object {
                    Some(id) => crate::api::object_entry(state, id),
                    None => "tool".to_owned(),
                };
                bodies.push(Body {
                    key: b.key,
                    label: label_of(b.key, &b.name),
                    entry,
                });
            }
            MatrixView {
                bodies,
                default,
                left_out,
            }
        });
        self.coll.view = Some((now, state.station.mesh_arc(MeshId(0)), view));
    }

    /// The collision matrix editor: a lower-triangular grid of the robot's
    /// base, links and tool and every part the check holds. A box is a
    /// pair (ticked: checked; its tooltip says why not); a name turns all
    /// of that body's pairs on or off; Reset to defaults. Every click is
    /// `collision.matrix` through the engine, one undo step.
    pub(super) fn collision_matrix_window(&mut self, ctx: &egui::Context) {
        self.coll.cells.clear();
        if !self.coll.matrix_open {
            return;
        }
        let _t = crate::perf::span("collision.matrix");
        self.refresh_matrix_view();
        let mut current = self
            .coll
            .view
            .as_ref()
            .and_then(|(.., v)| v.as_ref())
            .map(|v| v.default.clone())
            .unwrap_or_default();
        for &(a, b, on) in &self.automation.state.collision.overrides {
            current.set(a, b, on);
        }
        let mut open = true;
        let mut call: Option<Call> = None;
        let super::collmatrix::CollisionUi { view, cells, .. } = &mut self.coll;
        let view = view.as_ref().and_then(|(.., v)| v.as_ref());
        egui::Window::new(tw(W::BtnCollisionMatrix))
            .id(egui::Id::unique("collision_matrix"))
            .open(&mut open)
            .resizable(true)
            .default_size([620.0, 460.0])
            .show(ctx, |ui| {
                let Some(view) = view else {
                    ui.label(tw(W::CollMatrixNoRobot));
                    return;
                };
                ui.label(egui::RichText::new(tw(W::CollMatrixHint)).small().weak());
                let bodies = &view.bodies;
                egui::ScrollArea::both()
                    .max_height(ui.available_height() - 64.0)
                    .show(ui, |ui| {
                        egui::Grid::new("collision_matrix_grid")
                            .spacing([6.0, 3.0])
                            .show(ui, |ui| {
                                // Column numbers: every body but the last is a
                                // column of the lower triangle.
                                ui.label("");
                                for (j, b) in bodies
                                    .iter()
                                    .enumerate()
                                    .take(bodies.len().saturating_sub(1))
                                {
                                    let tip = fill(tw(W::CollMatrixRowTip), &[&b.label]);
                                    if ui
                                        .small_button(format!("{}", j + 1))
                                        .on_hover_text(tip)
                                        .clicked()
                                    {
                                        call = toggle_body(bodies, &current, j);
                                    }
                                }
                                ui.end_row();
                                for (i, row) in bodies.iter().enumerate() {
                                    let tip = fill(tw(W::CollMatrixRowTip), &[&row.label]);
                                    if ui
                                        .button(format!("{}. {}", i + 1, row.label))
                                        .on_hover_text(tip)
                                        .clicked()
                                    {
                                        call = toggle_body(bodies, &current, i);
                                    }
                                    for col in bodies.iter().take(i) {
                                        let (a, b) = (row.key, col.key);
                                        if collision::never_checked(a, b) {
                                            ui.label(egui::RichText::new("-").weak())
                                                .on_hover_text(tw(W::CollMatrixNever));
                                            continue;
                                        }
                                        let was = current.enabled(a, b);
                                        let mut on = was;
                                        let resp = ui
                                            .checkbox(&mut on, "")
                                            .on_hover_text(reason_text(was, current.reason(a, b)));
                                        cells.push(((a, b), resp.rect));
                                        if on != was {
                                            call = Some(
                                                Call::new("collision.matrix")
                                                    .with("a", &row.entry)
                                                    .with("b", &col.entry)
                                                    .with("on", if on { "true" } else { "false" }),
                                            );
                                        }
                                    }
                                    ui.end_row();
                                }
                            });
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .button(tw(W::CollMatrixReset))
                        .on_hover_text(tw(W::CollMatrixResetTip))
                        .clicked()
                    {
                        call = Some(Call::new("collision.matrix").with("reset", "true"));
                    }
                });
                if !view.left_out.is_empty() {
                    ui.label(
                        egui::RichText::new(fill(
                            tw(W::CollMatrixLeftOut),
                            &[&view.left_out.join(", ")],
                        ))
                        .small()
                        .weak(),
                    );
                }
            });
        if !open {
            self.coll.matrix_open = false;
        }
        if let Some(c) = call {
            let _ = self.run_call(&c);
        }
    }

    /// Where the editor drew the box of the pair `a`, `b` (either order)
    /// in the last frame.
    pub(super) fn collision_matrix_cell(&self, a: BodyKey, b: BodyKey) -> Option<egui::Pos2> {
        self.coll
            .cells
            .iter()
            .find(|((x, y), _)| (*x == a && *y == b) || (*x == b && *y == a))
            .map(|(_, r)| r.center())
    }

    /// The last run's check shows its first contact (the verification
    /// scene `--demo-menu collisions`): playback paused in the middle of it.
    pub(super) fn show_first_contact(&mut self) {
        let end = self
            .automation
            .last_sim
            .as_ref()
            .map_or(0.0, |s: &Simulation| s.report.cycle_time_s);
        let Some(t) = self.automation.collisions.as_ref().and_then(|r| {
            r.events.iter().find(|e| e.contact).map(|e| {
                let from = e.t_contact.unwrap_or(e.t);
                (from + e.t_exit.unwrap_or(end).max(from)) * 0.5
            })
        }) else {
            return;
        };
        self.automation.playback.playing = false;
        self.automation.playback.t = t;
        self.apply_playback();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::api::{self, Ctx};
    use crate::hook::AppAutomation;
    use crate::state::AppState;
    use crate::ui::objmenu::{MenuAct, collision_call};

    fn body(key: BodyKey, entry: &str) -> Body {
        Body {
            key,
            label: entry.to_owned(),
            entry: entry.to_owned(),
        }
    }

    /// The labels of the bodies in contact are painted after the 3D
    /// scene's paint callback. Painted before it they lie under the 3D
    /// picture and are never seen, and a window test without a renderer
    /// cannot tell: there the 3D view stops before the scene (it was so
    /// once: the first screenshot of the scene showed the tint and no
    /// label). So this reads the order in the source of the 3D view.
    #[test]
    fn the_labels_are_painted_over_the_scene() {
        let ui = include_str!("../ui.rs");
        let scene = ui
            .find("new_paint_callback(")
            .expect("the scene's paint callback");
        let gathered = ui
            .find("self.collision_contacts();")
            .expect("the contacts are gathered");
        let labels: Vec<usize> = ui
            .match_indices("self.collision_labels(ui, rect, vp);")
            .map(|(at, _)| at)
            .collect();
        // The contacts are gathered before the frame is built (it tints
        // their bodies); the labels are painted once where there is no
        // renderer, and once over the scene.
        assert!(gathered < scene, "{gathered} before {scene}");
        assert_eq!(labels.len(), 2, "{labels:?}");
        assert!(
            labels[0] < scene && scene < labels[1],
            "{labels:?} around the scene at {scene}"
        );
    }

    #[test]
    fn a_name_turns_its_pairs_off_while_any_is_checked_else_on() {
        let bodies = [
            body(BodyKey::Link(0), "base"),
            body(BodyKey::Link(3), "link3"),
            body(BodyKey::Link(4), "link4"),
            body(BodyKey::Tool, "tool"),
            body(BodyKey::Object(9), "Table"),
        ];
        let mut m = Matrix::new();
        // Link 3 with link 4 off (neighbours): the others are on.
        m.set(BodyKey::Link(3), BodyKey::Link(4), false);
        let call = toggle_body(&bodies, &m, 1).unwrap();
        assert_eq!(
            call.to_text(),
            "collision.matrix a=link3 b=base,link4,tool,Table on=false"
        );
        // Every pair of link 3 off: the name turns them on.
        for other in [BodyKey::Link(0), BodyKey::Tool, BodyKey::Object(9)] {
            m.set(BodyKey::Link(3), other, false);
        }
        assert!(
            toggle_body(&bodies, &m, 1)
                .unwrap()
                .to_text()
                .ends_with("on=true")
        );
        // A part pairs with the robot's bodies but the base and other parts.
        let part = toggle_body(&bodies, &m, 4).unwrap();
        assert_eq!(
            part.get("b"),
            Some("link3,link4,tool"),
            "{}",
            part.to_text()
        );
        assert!(toggle_body(&bodies, &m, 9).is_none());
    }

    #[test]
    fn right_click_on_several_bodies_sets_every_pair_among_them_in_one_step() {
        let mut app = AppAutomation::new(AppState::demo());
        let link3 = app.state.robot.as_ref().unwrap().links[2];
        let table = app.state.object_by_name("Table").unwrap();
        let plate = app.state.object_by_name("Plate").unwrap();
        let ids = [link3, table, plate];
        app.state.selection.objects = ids.to_vec();
        // The trees' menu names the selection (here all of it: `@sel`).
        let list = api::object_list(&app.state, &ids);
        let MenuAct::Call(off) = collision_call(&list, false) else {
            panic!("not a command");
        };
        let undo = app.state.journal.undo_len();
        let run = |app: &mut AppAutomation, call: &Call| {
            api::run(
                &mut Ctx {
                    app,
                    settings: None,
                },
                call,
            )
            .unwrap()
        };
        let out = run(&mut app, &off);
        // Link 3 with each part; the two parts are never checked.
        assert_eq!(
            out.message,
            "2 pairs turned off (1 left out: never checked)"
        );
        assert_eq!(app.state.journal.undo_len(), undo + 1);
        assert_eq!(
            app.state.collision.overrides,
            [
                (BodyKey::Link(3), BodyKey::Object(table.0), false),
                (BodyKey::Link(3), BodyKey::Object(plate.0), false),
            ]
        );
        let MenuAct::Call(on) = collision_call(&list, true) else {
            panic!("not a command");
        };
        run(&mut app, &on);
        assert!(app.state.collision.overrides.is_empty());
        assert_eq!(app.state.journal.undo_len(), undo + 2);
    }
}
