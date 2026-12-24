//! The Browser (the station's robot, parts, work objects and targets as a
//! tree) and the Properties inspector for a station object or target:
//! placement, size and scale, display, and the actions on it.

use super::shell::fill;
use super::{Focus, OpenStationApp};
use crate::i18n::{EditText as E, Text, te, tr};
use crate::selection::SelKey;
use eframe::egui;
use glam::{DQuat, DVec3, EulerRot};
use station_model::scene::{DisplayMode, ObjectId, ObjectKind, Pose, Rgba, TargetId};

/// Unit presets for a part read in the wrong unit: (factor, label key).
const SCALE_PRESETS: [(f64, E); 4] = [
    (25.4, E::ScaleInch),
    (1000.0, E::ScaleMetre),
    (10.0, E::ScaleCm),
    (0.001, E::ScaleToMetre),
];

fn kind_label(kind: ObjectKind) -> &'static str {
    te(match kind {
        ObjectKind::Robot => E::KindRobot,
        ObjectKind::RobotLink => E::KindLink,
        ObjectKind::Tool => E::KindTool,
        ObjectKind::WorkObject => E::KindWorkObject,
        ObjectKind::Fixture => E::KindFixture,
        ObjectKind::Obstacle => E::KindObstacle,
        ObjectKind::Part => E::KindPart,
    })
}

impl OpenStationApp {
    /// Focus something: the gizmo's subject and the Properties tab's.
    pub(super) fn set_focus(&mut self, focus: Focus) {
        self.focus = focus;
        // A pick in the tree is made again by the tree after this.
        self.work.tree_pick = None;
        self.automation.state.selected = match focus {
            Focus::Object(id) => Some(id),
            _ => None,
        };
        match focus {
            Focus::Object(id) => self.automation.state.selection.set_single_object(id),
            Focus::Target(id) => self.automation.state.selection.set_single_target(id),
            Focus::None => self.automation.state.selection.clear(),
            Focus::Cell | Focus::Multi => {}
        }
        if let Focus::Target(id) = focus {
            self.jog_target = Some(id);
        }
        // A station thing and a backup thing are never focused together.
        if matches!(focus, Focus::Object(_) | Focus::Target(_)) {
            self.cell_ui.clear_selection();
            self.last_cell_pick = (None, None);
        }
    }

    /// The station's tree (left panel).
    #[allow(clippy::too_many_lines)]
    pub(super) fn station_browser(&mut self, ui: &mut egui::Ui) {
        use crate::i18n::{WorkText as W, tw};
        let expand_cmd = super::tree::tree_toolbar(
            ui,
            &mut self.station_filter,
            tw(W::TreeStationSearchHint),
            tw(W::TreeExpandAll),
            tw(W::TreeCollapseAll),
        );
        ui.separator();
        let needle = self.station_filter.trim().to_ascii_lowercase();
        let mut focus: Option<Focus> = None;
        let mut extend: Option<(SelKey, egui::Modifiers)> = None;
        let mut fit: Option<ObjectId> = None;
        let mut menu: Option<super::objmenu::MenuAct> = None;
        // A row's Visible box ticked or cleared: (the object, shown).
        let mut show: Option<(ObjectId, bool)> = None;
        let path_sel = self.work.selected_path;
        let mut rows: Vec<SelKey> = Vec::new();
        let state = &self.automation.state;
        let groups: [(E, &[ObjectKind]); 3] = [
            (E::GroupRobot, &[ObjectKind::Robot, ObjectKind::Tool]),
            (
                E::GroupParts,
                &[ObjectKind::Part, ObjectKind::Fixture, ObjectKind::Obstacle],
            ),
            (E::GroupFrames, &[ObjectKind::WorkObject]),
        ];
        if state.station.objects().is_empty() {
            ui.label(tr(Text::NoObjects));
        }
        for (title, kinds) in groups {
            let ids: Vec<ObjectId> = state
                .station
                .objects()
                .iter()
                .filter(|o| {
                    kinds.contains(&o.kind)
                        && (needle.is_empty() || o.name.to_ascii_lowercase().contains(&needle))
                })
                .map(|o| o.id)
                .collect();
            if ids.is_empty() && !needle.is_empty() {
                continue;
            }
            let head = fill(te(title), &[&ids.len()]);
            let open = super::tree::section_header(
                ui,
                ("browser", te(title)),
                &head,
                !ids.is_empty(),
                true,
                expand_cmd,
            );
            if open {
                super::tree::tree_children(ui, ("browser_body", te(title)), |ui| {
                    for id in ids {
                        let Some((kind, name)) =
                            state.station.object(id).map(|o| (o.kind, o.name.clone()))
                        else {
                            continue;
                        };
                        let selected = self.focus == Focus::Object(id)
                            || state.selection.objects.contains(&id);
                        let icon = match kind {
                            ObjectKind::Robot | ObjectKind::RobotLink | ObjectKind::Tool => {
                                super::tree::NodeIcon::Robot
                            }
                            ObjectKind::WorkObject => super::tree::NodeIcon::WorkObject,
                            ObjectKind::Part | ObjectKind::Fixture | ObjectKind::Obstacle => {
                                super::tree::NodeIcon::Part
                            }
                        };
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            if let Some(shown) = state.station.object(id).map(|o| o.display.visible)
                            {
                                let mut now = shown;
                                if ui
                                    .checkbox(&mut now, "")
                                    .on_hover_text(tr(Text::Visible))
                                    .changed()
                                {
                                    show = Some((id, now));
                                }
                            }
                            let resp = super::tree::tree_leaf(
                                ui,
                                icon,
                                &name,
                                Some(kind_label(kind)),
                                selected,
                            );
                            rows.push(SelKey::Object(id));
                            if matches!(
                                kind,
                                ObjectKind::Part
                                    | ObjectKind::Fixture
                                    | ObjectKind::Obstacle
                                    | ObjectKind::WorkObject
                            ) {
                                super::inline_rename::row(
                                    ui,
                                    &resp,
                                    super::inline_rename::RowKey::Sel(SelKey::Object(id)),
                                    super::inline_rename::LEAF_TEXT_X,
                                );
                            }
                            if resp.clicked() {
                                let m = ui.input(|i| i.modifiers);
                                if super::treesel::extends(m) {
                                    extend = Some((SelKey::Object(id), m));
                                } else {
                                    focus = Some(Focus::Object(id));
                                }
                            }
                            if resp.double_clicked() {
                                fit = Some(id);
                            }
                            resp.context_menu(|ui| {
                                // Everything this kind of thing can do
                                // (`objmenu`), on the selection when it is in it.
                                let sel_o = &state.selection.objects;
                                let scope: Vec<ObjectId> = if sel_o.len() > 1 && sel_o.contains(&id)
                                {
                                    sel_o.clone()
                                } else {
                                    vec![id]
                                };
                                let keys: Vec<SelKey> =
                                    scope.iter().map(|&o| SelKey::Object(o)).collect();
                                let names: Vec<String> = scope
                                    .iter()
                                    .filter_map(|&o| {
                                        state.station.object(o).map(|x| x.name.clone())
                                    })
                                    .collect();
                                // Several bodies: the collision entries act on
                                // every pair among them.
                                let bodies = (scope.len() > 1)
                                    .then(|| crate::api::object_list(state, &scope));
                                let chosen = match kind {
                                    ObjectKind::Part
                                    | ObjectKind::Fixture
                                    | ObjectKind::Obstacle => super::objmenu::part_menu(
                                        ui,
                                        &keys,
                                        &names,
                                        id,
                                        bodies.as_deref(),
                                    ),
                                    ObjectKind::WorkObject => super::objmenu::wobj_menu(
                                        ui,
                                        Some(SelKey::Object(id)),
                                        Some(id),
                                        &name,
                                    ),
                                    _ => {
                                        if ui.button(tr(Text::FitSelected)).clicked() {
                                            fit = Some(id);
                                        }
                                        bodies.as_deref().and_then(|list| {
                                            ui.separator();
                                            super::objmenu::collision_entries(ui, list)
                                        })
                                    }
                                };
                                if chosen.is_some() {
                                    menu = chosen;
                                }
                            });
                        });
                    }
                });
            }
        }
        let targets: Vec<(TargetId, String)> = state
            .station
            .targets()
            .iter()
            .filter(|t| needle.is_empty() || t.name.to_ascii_lowercase().contains(&needle))
            .map(|t| (t.id, t.name.clone()))
            .collect();
        if !targets.is_empty() || needle.is_empty() {
            let head = fill(te(E::GroupTargets), &[&targets.len()]);
            let open = super::tree::section_header(
                ui,
                "browser_targets",
                &head,
                !targets.is_empty(),
                true,
                expand_cmd,
            );
            if open {
                super::tree::tree_children(ui, "browser_targets_body", |ui| {
                    for (id, name) in targets {
                        let selected = self.focus == Focus::Target(id)
                            || state.selection.targets.contains(&id);
                        let resp = super::tree::tree_leaf(
                            ui,
                            super::tree::NodeIcon::Target(egui::Color32::from_rgb(90, 200, 145)),
                            &name,
                            None,
                            selected,
                        );
                        rows.push(SelKey::Target(id));
                        super::inline_rename::row(
                            ui,
                            &resp,
                            super::inline_rename::RowKey::Sel(SelKey::Target(id)),
                            super::inline_rename::LEAF_TEXT_X,
                        );
                        if resp.clicked() {
                            let m = ui.input(|i| i.modifiers);
                            if super::treesel::extends(m) {
                                extend = Some((SelKey::Target(id), m));
                            } else {
                                focus = Some(Focus::Target(id));
                            }
                        }
                        resp.context_menu(|ui| {
                            let sel_t = &state.selection.targets;
                            let scope: Vec<TargetId> = if sel_t.len() > 1 && sel_t.contains(&id) {
                                sel_t.clone()
                            } else {
                                vec![id]
                            };
                            let spec = super::objmenu::TargetMenu {
                                names: scope
                                    .iter()
                                    .filter_map(|t| {
                                        state
                                            .station
                                            .targets()
                                            .iter()
                                            .find(|x| x.id == *t)
                                            .map(|x| x.name.clone())
                                    })
                                    .collect(),
                                keys: scope.iter().map(|&t| SelKey::Target(t)).collect(),
                                key: SelKey::Target(id),
                                add_to: state.program.paths.get(path_sel).map(|p| p.name.clone()),
                                used: state.rows_using(id).unwrap_or(0),
                                backup: false,
                            };
                            if let Some(m) = super::objmenu::target_menu(ui, &spec) {
                                if matches!(m, super::objmenu::MenuAct::Window(_)) {
                                    focus = Some(Focus::Target(id));
                                }
                                menu = Some(m);
                            }
                        });
                    }
                });
            }
        }
        self.tree_rows_drawn(rows);
        if let Some((key, m)) = extend {
            self.tree_select(key, m);
        }
        if let Some(f) = focus {
            self.set_focus(f);
            match f {
                Focus::Object(id) => self.tree_plain(SelKey::Object(id)),
                Focus::Target(id) => self.tree_plain(SelKey::Target(id)),
                _ => {}
            }
            if let Some(s) = self.gizmo_subject() {
                let name = self.automation.state.subject_name(s);
                self.status = tr(Text::StatusSelected).replace("{}", &name);
            }
        }
        if let Some(id) = fit {
            self.set_focus(Focus::Object(id));
            self.fit_selection = true;
        }
        if let Some(m) = menu {
            self.run_menu(m);
        }
        // Shown or hidden through the engine (one undo step), for every
        // selected part when the row is one of them.
        if let Some((id, shown)) = show {
            let subjects = self.display_subjects(id);
            self.set_display_call(&subjects, "visible", shown);
        }
    }

    /// The Properties tab without a backup, or for a station object with
    /// one.
    pub(super) fn station_properties(&mut self, ui: &mut egui::Ui) {
        match self.focus {
            Focus::Object(id) if self.automation.state.station.object(id).is_some() => {
                self.object_properties(ui, id);
            }
            Focus::Target(id)
                if self
                    .automation
                    .state
                    .station
                    .target_world_pose(id)
                    .is_some() =>
            {
                self.target_properties(ui, id);
            }
            Focus::Multi => self.multi_selection_properties(ui),
            _ => {
                ui.label(te(E::PropertiesHint));
                ui.add_space(6.0);
                ui.weak(tr(Text::StatusDropHint));
            }
        }
    }

    /// A station object: placement, size and scale, display, actions.
    #[allow(clippy::too_many_lines)]
    fn object_properties(&mut self, ui: &mut egui::Ui, id: ObjectId) {
        let state = &mut self.automation.state;
        let Some(obj) = state.station.object(id) else {
            return;
        };
        let (name, kind, mesh, parent) = (obj.name.clone(), obj.kind, obj.mesh, obj.parent);
        let placeable = !matches!(
            kind,
            ObjectKind::Robot | ObjectKind::RobotLink | ObjectKind::Tool
        );
        let mut rename = false;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(kind_label(kind)).small().weak());
            ui.label(egui::RichText::new(&name).strong().size(16.0));
            if placeable {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    rename = ui
                        .small_button(crate::i18n::tw(crate::i18n::WorkText::RenameMenu))
                        .clicked();
                });
            }
        });
        if rename {
            self.ask_rename(vec![name.clone()]);
            return;
        }
        // The perf orbit's empty-scene floor leaves out the size row's scan
        // of every vertex (`ui::perfrun`).
        let blank = self.perf_blank;
        let state = &mut self.automation.state;
        if !placeable {
            ui.label(
                egui::RichText::new(fill(te(E::RefuseRobot), &[&name]))
                    .small()
                    .weak(),
            );
        }
        // The robot and its links: which robot of the catalog, and that its
        // shape is an approximation.
        if matches!(kind, ObjectKind::Robot | ObjectKind::RobotLink)
            && let Some(robot) = state.robot.as_ref()
        {
            ui.label(crate::modeling::robot_label(robot.description));
            ui.label(
                egui::RichText::new(crate::i18n::tw(crate::i18n::WorkText::RobotShapeApprox))
                    .small()
                    .weak(),
            );
        }
        let mut scale_by: Option<DVec3> = None;
        egui::Grid::new(("props_card", id.0))
            .num_columns(2)
            .spacing([10.0, 5.0])
            .show(ui, |ui| {
                // Placement: position and Z-Y-X rotation, live, one undo
                // step per field gesture.
                if placeable && let Some(pose) = state.station.object(id).map(|o| o.local_pose) {
                    let mut t = pose.translation.to_array();
                    let (z, y, x) = pose.rotation.to_euler(EulerRot::ZYX);
                    let mut r = [z.to_degrees(), y.to_degrees(), x.to_degrees()];
                    let mut changed = false;
                    ui.label(egui::RichText::new(te(E::SectionPlacement)).small().weak())
                        .on_hover_text(if parent.is_some() {
                            te(E::PlacementInParent)
                        } else {
                            ""
                        });
                    ui.horizontal(|ui| {
                        for (v, axis) in t.iter_mut().zip(["X", "Y", "Z"]) {
                            ui.label(egui::RichText::new(axis).small().weak());
                            changed |= ui
                                .add(crate::ui::kit::num(v).speed(1.0).max_decimals(3))
                                .changed();
                        }
                    });
                    ui.end_row();
                    ui.label("");
                    ui.horizontal(|ui| {
                        for (v, axis) in r.iter_mut().zip(["Rz", "Ry", "Rx"]) {
                            ui.label(egui::RichText::new(axis).small().weak());
                            changed |= ui
                                .add(
                                    crate::ui::kit::num(v)
                                        .speed(0.5)
                                        .max_decimals(3)
                                        .suffix("°"),
                                )
                                .changed();
                        }
                    });
                    ui.end_row();
                    if changed {
                        let rotation = DQuat::from_euler(
                            EulerRot::ZYX,
                            r[0].to_radians(),
                            r[1].to_radians(),
                            r[2].to_radians(),
                        );
                        let new = Pose {
                            translation: DVec3::from_array(t),
                            rotation,
                        };
                        state.set_object_pose_merged(id, new, id.0);
                    }
                }
                // Size and scale (geometry only).
                if let Some(mesh_id) = mesh {
                    if !blank && let Some(b) = state.station.mesh(mesh_id).and_then(|m| m.bounds())
                    {
                        let s = b.size();
                        ui.label(egui::RichText::new(te(E::SectionSize)).small().weak());
                        let circles = state.station.circles(mesh_id).len();
                        let size = format!("{:.1} × {:.1} × {:.1} mm", s.x, s.y, s.z);
                        let shown = ui.label(size);
                        if circles > 0 {
                            shown.on_hover_text(tr(Text::ExactCad).replacen(
                                "{}",
                                &circles.to_string(),
                                1,
                            ));
                        }
                        ui.end_row();
                    }
                    ui.label(egui::RichText::new(te(E::ScaleBy)).small().weak())
                        .on_hover_text(te(E::ScaleGizmoHint));
                    ui.horizontal(|ui| {
                        ui.add(
                            crate::ui::kit::num(&mut self.scale_factor)
                                .range(0.001..=1000.0)
                                .speed(0.01)
                                .max_decimals(4)
                                .prefix("× "),
                        );
                        if ui
                            .add_enabled(
                                (self.scale_factor - 1.0).abs() > 1e-12,
                                egui::Button::new(te(E::Apply)).small(),
                            )
                            .clicked()
                        {
                            scale_by = Some(DVec3::splat(self.scale_factor));
                        }
                        ui.menu_button(crate::i18n::tw(crate::i18n::WorkText::PropUnits), |ui| {
                            for (f, key) in SCALE_PRESETS {
                                if ui
                                    .button(te(key))
                                    .on_hover_text(fill(te(E::ScalePresetHint), &[&f]))
                                    .clicked()
                                {
                                    scale_by = Some(DVec3::splat(f));
                                    ui.close();
                                }
                            }
                        });
                    });
                    ui.end_row();
                }
            });
        // With a backup open: put the part on one of its work objects.
        let frames: Vec<String> = state.cell.as_ref().map_or_else(Vec::new, |c| {
            c.build.frames.iter().map(|f| f.name.clone()).collect()
        });
        if placeable && !frames.is_empty() {
            let mut chosen = None;
            egui::ComboBox::from_id_salt(("align_wobj", id.0))
                .selected_text(tr(Text::AlignToWobj))
                .show_ui(ui, |ui| {
                    for (i, n) in frames.iter().enumerate() {
                        if ui.selectable_label(false, n).clicked() {
                            chosen = Some(i);
                        }
                    }
                })
                .response
                .on_hover_text(tr(Text::AlignToWobjHint));
            if let Some(i) = chosen {
                state.align_object_to_frame(id, i);
            }
        }
        if let Some(f) = scale_by {
            self.status = match state.scale_object(id, f) {
                Ok(note) => format!(
                    "{} {}.{note}",
                    fill(te(E::JournalScale), &[&name]),
                    crate::transform::change_text(viewport::gizmo::Change::Scale(f))
                ),
                Err(e) => e,
            };
            self.scale_factor = 1.0;
        }
        // Display: for this part, or for every selected part when it is one
        // of them. The mode and Visible run through the engine
        // (`display.set`); the opacity and the colour are dragged and
        // become one `display.set` when the drag ends (`displayview`).
        // Where the parts differ the control shows it ("(mixed)", a
        // half-ticked box) and every choice is sent, so it reaches the
        // parts that do not have it yet.
        let subjects = self.display_subjects(id);
        let shown = self.automation.state.station.object(id).map(|o| o.display);
        let shared = self.shared_display(&subjects);
        let mut set: Option<(&str, String)> = None;
        let mut drag: Option<crate::display::DisplayEdit> = None;
        // Where the Opacity slider's track is (for the scripted pointer,
        // which also keeps the section open).
        let mut opacity_track: Option<egui::Rect> = None;
        let scripted = self
            .demo_pointer
            .as_ref()
            .is_some_and(super::context::DemoPointer::drags_opacity);
        egui::CollapsingHeader::new(te(E::SectionDisplay))
            .id_salt("props_display")
            .default_open(false)
            .open(scripted.then_some(true))
            .show(ui, |ui| {
                let Some(d) = shown else {
                    return;
                };
                egui::ComboBox::from_id_salt(("mode", id.0))
                    .selected_text(shared.mode.map_or(
                        crate::i18n::tw(crate::i18n::WorkText::Mixed),
                        Self::mode_label,
                    ))
                    .show_ui(ui, |ui| {
                        for m in DisplayMode::ALL {
                            if ui
                                .selectable_label(shared.mode == Some(m), Self::mode_label(m))
                                .clicked()
                                && shared.mode_pick_changes(m)
                            {
                                set = Some(("mode", crate::archive::mode_name(m).to_owned()));
                            }
                        }
                    });
                let (mut visible, mixed) = shared.visible_box();
                if ui
                    .add(egui::Checkbox::new(&mut visible, tr(Text::Visible)).indeterminate(mixed))
                    .clicked()
                {
                    set = Some(("visible", visible.to_string()));
                }
                let mut opacity = d.opacity();
                ui.horizontal(|ui| {
                    ui.label(tr(Text::Opacity));
                    let track = ui.spacing().slider_width;
                    let resp = ui.add(crate::ui::kit::slider(&mut opacity, 0.0..=1.0));
                    if resp.changed() {
                        drag = Some(crate::display::DisplayEdit::Opacity(opacity));
                    }
                    // The track is the slider's left part; its value box
                    // follows it.
                    let mut rect = resp.rect;
                    rect.set_width(track.min(rect.width()));
                    opacity_track = Some(rect);
                });
                let Rgba([r, g, b, a]) = d.color;
                let mut rgb = [r, g, b];
                ui.horizontal(|ui| {
                    ui.label(tr(Text::Color));
                    if ui.color_edit_button_rgb(&mut rgb).changed() {
                        drag = Some(crate::display::DisplayEdit::Color(Rgba([
                            rgb[0], rgb[1], rgb[2], a,
                        ])));
                    }
                });
            });
        if let Some((key, value)) = set {
            self.set_display_call(&subjects, key, value);
        }
        if let Some(change) = drag {
            self.drag_display(&subjects, change);
        }
        if let Some(track) = opacity_track {
            let at = |u: f32| {
                let p = egui::pos2(track.left() + track.width() * u, track.center().y);
                egui::Rect::from_center_size(p, egui::Vec2::splat(2.0))
            };
            self.marks
                .insert(super::context::MARK_OPACITY_FROM, at(0.8));
            self.marks.insert(super::context::MARK_OPACITY_TO, at(0.3));
        }

        ui.separator();
        if placeable {
            self.move_card(ui);
        }
        let mut delete = false;
        ui.horizontal(|ui| {
            if ui.button(tr(Text::FitSelected)).clicked() {
                self.fit_selection = true;
            }
            if placeable && ui.button(te(E::MenuDelete)).clicked() {
                delete = true;
            }
        });
        if delete {
            self.run_command(ui.ctx(), super::shell::Command::Delete);
        }
    }

    /// A station target: its world pose (fields and nudges), the robot to
    /// it, delete.
    fn target_properties(&mut self, ui: &mut egui::Ui, target: TargetId) {
        let state = &self.automation.state;
        let Some(t) = state.station.targets().iter().find(|t| t.id == target) else {
            return;
        };
        let name = t.name.clone();
        let frame = t
            .frame
            .and_then(|f| state.station.object(f))
            .map_or_else(|| te(E::WorldFrame).to_owned(), |o| o.name.clone());
        let rows = state.rows_using(target).unwrap_or(0);
        let mut rename = false;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(te(E::KindTarget)).small().weak());
            ui.label(egui::RichText::new(&name).strong().size(16.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                rename = ui
                    .small_button(crate::i18n::tw(crate::i18n::WorkText::RenameMenu))
                    .clicked();
            });
        });
        if rename {
            self.ask_rename(vec![name.clone()]);
            return;
        }
        ui.label(egui::RichText::new(fill(te(E::TargetFrameLine), &[&frame, &rows])).small());
        // Its pose and every way to move it: the Move window.
        self.move_card(ui);
        ui.separator();
        let mut delete = false;
        ui.horizontal(|ui| {
            if ui.button(tr(Text::JogMoveToTarget)).clicked() {
                self.status = match self.automation.state.move_robot_to_target(target) {
                    Ok(sol) => {
                        let c = sol.conf;
                        tr(Text::StatusRobotMoved)
                            .replacen("{}", &name, 1)
                            .replacen("{}", &c.cf1.to_string(), 1)
                            .replacen("{}", &c.cf4.to_string(), 1)
                            .replacen("{}", &c.cf6.to_string(), 1)
                            .replacen("{}", &c.cfx.to_string(), 1)
                    }
                    Err(e) => tr(Text::StatusRobotMoveFailed)
                        .replacen("{}", &name, 1)
                        .replacen("{}", &e.to_string(), 1),
                };
            }
            if ui
                .button(crate::i18n::tw(crate::i18n::WorkText::MenuDeleteTargetAsk))
                .on_hover_text(crate::i18n::tw(crate::i18n::WorkText::MenuDeleteTargetTip))
                .clicked()
            {
                delete = true;
            }
        });
        if delete {
            self.run_command(ui.ctx(), super::shell::Command::Delete);
        }
    }
}
