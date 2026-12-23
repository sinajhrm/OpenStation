//! The Program a plate window (Home ▸ Plate, Ctrl+Shift+K, a part's
//! right-click menu): choose a process template, then click the face of a
//! plate in the 3D view — OpenStation finds its outline and holes,
//! measures its thickness and makes the whole program with the template
//! (holes first, leads on the scrap side, speeds per section and by
//! thickness, I/O at the hook points, configurations from the reach
//! check). The click stays armed: the next plate is the next click.
//! The template editor below sets every one of those, and Apply to its
//! paths gives the paths a template made its changed speeds.

use super::OpenStationApp;
use super::edges::{direction_label, hook_label, lead_label};
use super::kit;
use super::shell::fill;
use crate::edgepath::{Direction, EdgeInstruction, HookPoint};
use crate::i18n::{Text, WorkText as W, tr, tw};
use crate::process::{AlignX, CutRow, ProcessTemplate, TargetAlign};
use crate::program;
use eframe::egui;
use glam::{DVec2, DVec3};
use station_model::scene::ObjectKind;
use station_model::toolpath::{LeadKind, Role};

/// The window's state.
#[derive(Debug, Clone, Default)]
pub(super) struct PlateUi {
    /// The template used (index into the library).
    pub template: usize,
    /// The next 3D click programs the face it lands on.
    pub picking: bool,
    /// The path's name (empty: the next free one).
    pub name: String,
    /// What the last click made.
    pub last: Option<String>,
    /// What a click at the pointer would program (while picking).
    pub hover: Option<PlateHover>,
    /// Align the targets (optional).
    pub align_on: bool,
    /// How they are aligned.
    pub align: TargetAlign,
}

/// The tool's X choices offered, in order.
const X_CHOICES: [AlignX; 8] = [
    AlignX::Template,
    AlignX::AlongPath,
    AlignX::Direction(DVec3::X),
    AlignX::Direction(DVec3::NEG_X),
    AlignX::Direction(DVec3::Y),
    AlignX::Direction(DVec3::NEG_Y),
    AlignX::TowardRobot,
    AlignX::AwayFromRobot,
];

fn x_label(x: AlignX) -> &'static str {
    tw(match x {
        AlignX::Template => W::PlateXTemplate,
        AlignX::AlongPath => W::PlateXPath,
        AlignX::Direction(d) if d.x > 0.5 => W::PlateXPosX,
        AlignX::Direction(d) if d.x < -0.5 => W::PlateXNegX,
        AlignX::Direction(d) if d.y > 0.5 => W::PlateXPosY,
        AlignX::Direction(_) => W::PlateXNegY,
        AlignX::TowardRobot => W::PlateXRobot,
        AlignX::AwayFromRobot => W::PlateXAway,
    })
}

/// The engine's word for a choice of the tool's X.
fn x_word(x: AlignX) -> &'static str {
    match x {
        AlignX::Template => "template",
        AlignX::AlongPath => "path",
        AlignX::Direction(d) if d.x > 0.5 => "+x",
        AlignX::Direction(d) if d.x < -0.5 => "-x",
        AlignX::Direction(d) if d.y > 0.5 => "+y",
        AlignX::Direction(_) => "-y",
        AlignX::TowardRobot => "robot",
        AlignX::AwayFromRobot => "away",
    }
}

/// The face under the pointer while a plate is awaited: its loops and
/// thickness, before the click.
#[derive(Debug, Clone)]
pub(super) struct PlateHover {
    /// The part and the face's plane (normal ‰, offset 0.1 mm).
    key: (station_model::scene::ObjectId, [i64; 4]),
    /// Each loop as world points (closed), the outer one's index, the
    /// thickness (mm); or why a click there would not work.
    found: Result<(Vec<Vec<DVec3>>, usize, f64), String>,
}

fn role_label(r: Role) -> &'static str {
    tw(match r {
        Role::Approach => W::SectionApproach,
        Role::LeadIn => W::LeadIn,
        Role::Process => W::SectionProcess,
        Role::LeadOut => W::LeadOut,
        Role::Depart => W::SectionDepart,
    })
}

/// A speed or zone chosen from the predefined list, or typed (a name of
/// the program's own).
fn data_combo(ui: &mut egui::Ui, salt: (&str, usize), value: &mut String, list: &[&str]) {
    egui::ComboBox::from_id_salt(salt)
        .selected_text(value.as_str())
        .width(78.0)
        .show_ui(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    for s in list {
                        ui.selectable_value(value, (*s).to_owned(), *s);
                    }
                });
        });
}

impl OpenStationApp {
    /// Open Program a plate, its click armed.
    pub(super) fn open_plate(&mut self) {
        let ui = self.plate.get_or_insert_with(PlateUi::default);
        ui.picking = true;
        self.status = tw(W::PlatePickHint).to_owned();
    }

    /// A 3D click while a plate's face is awaited: program it. True when
    /// it took the click.
    pub(super) fn plate_click(&mut self, pixel: DVec2, vp: DVec2) -> bool {
        if !self.plate.as_ref().is_some_and(|p| p.picking) {
            return false;
        }
        self.program_plate_at(pixel, vp);
        true
    }

    /// Program the plate face at `pixel` with the window's template (the
    /// window opens if closed, its click not armed): a click while picking,
    /// or a part's right-click menu.
    pub(super) fn program_plate_at(&mut self, pixel: DVec2, vp: DVec2) {
        let p = self.plate.get_or_insert_with(PlateUi::default);
        let (index, name) = (p.template, p.name.trim().to_owned());
        if self.process_lib.templates.is_empty() {
            self.process_lib
                .templates
                .push(ProcessTemplate::plasma_example());
        }
        let state = &mut self.automation.state;
        let Some(hit) = state.hit_at(pixel, vp) else {
            self.status = tr(Text::StatusNoSurface).to_owned();
            return;
        };
        let is_part = state
            .station
            .object(hit.object)
            .is_some_and(|o| matches!(o.kind, ObjectKind::Part | ObjectKind::Fixture));
        if !is_part {
            self.status = tw(W::PlateNotPart).to_owned();
            return;
        }
        let Some(t) = self.process_lib.templates.get(index).cloned() else {
            self.status = tw(W::PlateNoTemplate).to_owned();
            return;
        };
        // Through the engine (shown in the Command line), with the
        // window's library and alignment.
        let part = state
            .station
            .object(hit.object)
            .map(|o| o.name.clone())
            .unwrap_or_default();
        let v = |x: DVec3| format!("{},{},{}", x.x, x.y, x.z);
        let mut call = crate::api::Call::new("plate.program")
            .with("part", part)
            .with("point", v(hit.point))
            .with("normal", v(hit.normal))
            .with("template", &t.name);
        if !name.is_empty() {
            call = call.with("name", &name);
        }
        if let Some(p) = self.plate.as_ref().filter(|p| p.align_on) {
            call = call
                .with("x", x_word(p.align.x))
                .with("lead", p.align.lead_deg)
                .with("side", p.align.side_deg)
                .with("spin", p.align.spin_deg);
        }
        self.automation
            .templates
            .clone_from(&self.process_lib.templates);
        let line = match self.run_call(&call) {
            Ok(out) => {
                if let Some(i) = out
                    .rows
                    .first()
                    .and_then(|n| self.automation.state.program.path_index(n))
                {
                    self.work.selected_path = i;
                }
                self.after_change();
                out.message
            }
            Err(e) => e.message,
        };
        self.status.clone_from(&line);
        if let Some(p) = self.plate.as_mut() {
            p.last = Some(line);
        }
    }

    /// While a plate is awaited: find the outline and holes of the face
    /// under the pointer (once per face), for the preview.
    pub(super) fn plate_hover(&mut self, over: Option<DVec2>, vp: DVec2) {
        let Some(p) = self.plate.as_mut().filter(|p| p.picking) else {
            return;
        };
        let state = &mut self.automation.state;
        let hit = over.and_then(|px| state.hit_at(px, vp)).filter(|h| {
            state
                .station
                .object(h.object)
                .is_some_and(|o| matches!(o.kind, ObjectKind::Part | ObjectKind::Fixture))
        });
        let Some(hit) = hit else {
            p.hover = None;
            return;
        };
        let n = hit.normal.normalize_or_zero();
        let q = |v: f64, s: f64| (v * s).round() as i64;
        let key = (
            hit.object,
            [
                q(n.x, 1000.0),
                q(n.y, 1000.0),
                q(n.z, 1000.0),
                q(hit.point.dot(n), 10.0),
            ],
        );
        if p.hover.as_ref().is_some_and(|h| h.key == key) {
            return;
        }
        let found = state
            .plate_features(hit.object, hit.point, hit.normal)
            .map(|f| {
                let loops: Vec<Vec<DVec3>> = f
                    .loops
                    .iter()
                    .map(|l| {
                        l.iter()
                            .flat_map(|pick| {
                                let world = state.station.world_pose(pick.object);
                                let mesh = state.station.object(pick.object).and_then(|o| o.mesh);
                                let pts = mesh
                                    .and_then(|m| state.edge_curves().get(&m.0))
                                    .and_then(|c| c.curves.get(pick.curve))
                                    .map_or_else(Vec::new, |c| {
                                        let mut v = c.points.clone();
                                        if c.closed
                                            && let Some(first) = v.first().copied()
                                        {
                                            v.push(first);
                                        }
                                        v
                                    });
                                pts.into_iter()
                                    .filter_map(move |p| world.map(|w| w.transform_point(p)))
                            })
                            .collect()
                    })
                    .collect();
                (loops, f.outer, f.thickness_mm)
            });
        p.hover = Some(PlateHover { key, found });
    }

    /// The preview: the face's outline (accent) and holes (numbered in the
    /// order they are cut), and what a click makes.
    pub(super) fn plate_overlay(&self, ui: &egui::Ui, rect: egui::Rect, vp: DVec2) {
        let Some(h) = self
            .plate
            .as_ref()
            .filter(|p| p.picking)
            .and_then(|p| p.hover.as_ref())
        else {
            return;
        };
        let camera = &self.automation.state.camera;
        let painter = ui.painter_at(rect);
        let to_screen = |w: DVec3| super::snapview::screen(camera, vp, rect, w);
        let pointer = ui.ctx().pointer_hover_pos();
        let label_at = pointer.map(|p| p + egui::vec2(16.0, 18.0));
        match &h.found {
            Ok((loops, outer, thickness)) => {
                let accent = ui.visuals().selection.bg_fill;
                let hole = egui::Color32::from_rgb(70, 200, 255);
                let holes_first = self
                    .plate
                    .as_ref()
                    .and_then(|p| self.process_lib.templates.get(p.template))
                    .is_none_or(|t| t.holes_first);
                let mut k = 0;
                for (i, l) in loops.iter().enumerate() {
                    let pts: Vec<egui::Pos2> = l.iter().filter_map(|p| to_screen(*p)).collect();
                    if pts.len() < 2 {
                        continue;
                    }
                    let is_outer = i == *outer;
                    let color = if is_outer { accent } else { hole };
                    painter.add(egui::Shape::line(
                        pts.clone(),
                        egui::Stroke::new(if is_outer { 3.0 } else { 2.2 }, color),
                    ));
                    if !is_outer {
                        k += 1;
                        let order = if holes_first { k } else { k + 1 };
                        if let Some(c) = l.first().and_then(|p| to_screen(*p)) {
                            painter.text(
                                c,
                                egui::Align2::CENTER_BOTTOM,
                                order.to_string(),
                                egui::FontId::proportional(12.0),
                                ui.visuals().strong_text_color(),
                            );
                        }
                    }
                }
                if let Some(at) = label_at {
                    let text = fill(
                        tw(W::PlateHoverLine),
                        &[&loops.len().saturating_sub(1), &format!("{thickness:.1}")],
                    );
                    painter.text(
                        at,
                        egui::Align2::LEFT_TOP,
                        text,
                        egui::FontId::proportional(13.0),
                        ui.visuals().strong_text_color(),
                    );
                }
            }
            Err(e) => {
                if let Some(at) = label_at {
                    painter.text(
                        at,
                        egui::Align2::LEFT_TOP,
                        e,
                        egui::FontId::proportional(12.0),
                        ui.visuals().warn_fg_color,
                    );
                }
            }
        }
    }

    /// The window, while open.
    #[allow(clippy::too_many_lines)]
    pub(super) fn plate_window(&mut self, ctx: &egui::Context) {
        let Some(mut p) = self.plate.take() else {
            return;
        };
        let mut open = true;
        let mut save = false;
        let mut reapply = false;
        let lib = &mut self.process_lib;
        if lib.templates.is_empty() {
            lib.templates.push(ProcessTemplate::plasma_example());
        }
        p.template = p.template.min(lib.templates.len() - 1);
        egui::Window::new(tw(W::PlateTitle))
            .open(&mut open)
            .collapsible(true)
            .resizable(true)
            .default_width(470.0)
            .default_height((ctx.content_rect().height() - 220.0).clamp(260.0, 720.0))
            .default_pos(ctx.content_rect().right_top() + egui::vec2(-500.0, 170.0))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(tw(W::PlateHint)).small().weak());
                        ui.horizontal(|ui| {
                            ui.label(tw(W::PlateTemplate));
                            let shown = lib.templates[p.template].name.clone();
                            egui::ComboBox::from_id_salt("plate_template")
                                .selected_text(shown)
                                .width(220.0)
                                .show_ui(ui, |ui| {
                                    for (i, t) in lib.templates.iter().enumerate() {
                                        ui.selectable_value(&mut p.template, i, &t.name);
                                    }
                                });
                            if ui.small_button(tw(W::PlateNew)).clicked() {
                                let mut t = ProcessTemplate::trace_example();
                                t.name = fill(tw(W::PlateNewName), &[&(lib.templates.len() + 1)]);
                                lib.templates.push(t);
                                p.template = lib.templates.len() - 1;
                            }
                            if ui.small_button(tw(W::PlateDuplicate)).clicked() {
                                let mut t = lib.templates[p.template].clone();
                                t.name = fill(tw(W::PlateCopyName), &[&t.name]);
                                lib.templates.push(t);
                                p.template = lib.templates.len() - 1;
                            }
                            if ui
                                .add_enabled(
                                    lib.templates.len() > 1,
                                    egui::Button::new(tw(W::PlateDelete)).small(),
                                )
                                .clicked()
                            {
                                lib.templates.remove(p.template);
                                p.template = p.template.saturating_sub(1);
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            let label = if p.picking {
                                tw(W::PlatePicking)
                            } else {
                                tw(W::PlatePick)
                            };
                            if kit::primary(ui, label, true).clicked() {
                                p.picking = !p.picking;
                            }
                            ui.label(tw(W::PlateName));
                            ui.add(
                                egui::TextEdit::singleline(&mut p.name)
                                    .hint_text(tw(W::NameAutoFree))
                                    .desired_width(110.0),
                            );
                        });
                        if p.picking {
                            ui.colored_label(ui.visuals().warn_fg_color, tw(W::PlatePickHint));
                        }
                        if let Some(last) = &p.last {
                            ui.label(egui::RichText::new(last).small());
                        }
                        ui.separator();
                        ui.checkbox(&mut p.align_on, tw(W::PlateAlignOn))
                            .on_hover_text(tw(W::PlateAlignTip));
                        if p.align_on {
                            egui::Grid::new("plate_align")
                                .num_columns(2)
                                .spacing([8.0, 4.0])
                                .show(ui, |ui| {
                                    ui.label(tw(W::PlateAlignX));
                                    egui::ComboBox::from_id_salt("plate_align_x")
                                        .selected_text(x_label(p.align.x))
                                        .width(200.0)
                                        .show_ui(ui, |ui| {
                                            for x in X_CHOICES {
                                                ui.selectable_value(&mut p.align.x, x, x_label(x));
                                            }
                                        });
                                    ui.end_row();
                                    for (label, v, max) in [
                                        (tw(W::PlateAlignLead), &mut p.align.lead_deg, 60.0),
                                        (tw(W::PlateAlignSide), &mut p.align.side_deg, 60.0),
                                        (tw(W::PlateAlignSpin), &mut p.align.spin_deg, 180.0),
                                    ] {
                                        ui.label(label);
                                        ui.add(
                                            crate::ui::kit::num(v)
                                                .range(-max..=max)
                                                .speed(0.5)
                                                .suffix("°"),
                                        );
                                        ui.end_row();
                                    }
                                });
                            ui.label(egui::RichText::new(tw(W::PlateAlignNote)).small().weak());
                        }
                        ui.separator();
                        let t = &mut lib.templates[p.template];
                        egui::CollapsingHeader::new(tw(W::PlateEdit))
                            .id_salt("plate_edit")
                            .default_open(true)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(tw(W::NewStationName));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut t.name)
                                            .desired_width(240.0),
                                    );
                                });
                                ui.label(egui::RichText::new(tw(W::PlateSections)).strong());
                                egui::Grid::new("plate_sections")
                                    .num_columns(3)
                                    .spacing([8.0, 4.0])
                                    .show(ui, |ui| {
                                        for (k, r) in [
                                            Role::Approach,
                                            Role::LeadIn,
                                            Role::Process,
                                            Role::LeadOut,
                                            Role::Depart,
                                        ]
                                        .into_iter()
                                        .enumerate()
                                        {
                                            ui.label(role_label(r));
                                            let sec = t.roles.of_mut(r);
                                            data_combo(
                                                ui,
                                                ("plate_speed", k),
                                                &mut sec.speed,
                                                &program::SPEEDS,
                                            );
                                            data_combo(
                                                ui,
                                                ("plate_zone", k),
                                                &mut sec.zone,
                                                &program::ZONES,
                                            );
                                            ui.end_row();
                                        }
                                    });
                                if !t.cut_table.is_empty() {
                                    ui.label(
                                        egui::RichText::new(tw(W::PlateCutOverrides))
                                            .small()
                                            .weak(),
                                    );
                                }
                                ui.add_space(4.0);
                                ui.label(egui::RichText::new(tw(W::SectionLeads)).strong());
                                for (label, lead, salt) in [
                                    (tw(W::LeadIn), &mut t.toolpath.lead_in, "plate_lead_in"),
                                    (tw(W::LeadOut), &mut t.toolpath.lead_out, "plate_lead_out"),
                                ] {
                                    ui.horizontal(|ui| {
                                        ui.label(label);
                                        egui::ComboBox::from_id_salt(salt)
                                            .selected_text(lead_label(lead.kind))
                                            .show_ui(ui, |ui| {
                                                for k in
                                                    [LeadKind::None, LeadKind::Line, LeadKind::Arc]
                                                {
                                                    ui.selectable_value(
                                                        &mut lead.kind,
                                                        k,
                                                        lead_label(k),
                                                    );
                                                }
                                            });
                                        ui.add(
                                            crate::ui::kit::num(&mut lead.size)
                                                .range(0.0..=500.0)
                                                .speed(0.2)
                                                .suffix(" mm"),
                                        );
                                    });
                                }
                                ui.horizontal_wrapped(|ui| {
                                    for (label, v) in [
                                        (tw(W::PlateOverlap), &mut t.toolpath.overlap_mm),
                                        (tw(W::PlateApproach), &mut t.toolpath.approach_mm),
                                        (tw(W::PlateDepart), &mut t.toolpath.depart_mm),
                                    ] {
                                        ui.label(label);
                                        ui.add(
                                            crate::ui::kit::num(v)
                                                .range(0.0..=2000.0)
                                                .speed(0.5)
                                                .suffix(" mm"),
                                        );
                                    }
                                });
                                ui.horizontal_wrapped(|ui| {
                                    for (label, d, salt) in [
                                        (tw(W::PlateOuter), &mut t.outer, "plate_outer"),
                                        (tw(W::PlateHoles), &mut t.holes, "plate_holes"),
                                    ] {
                                        ui.label(label);
                                        egui::ComboBox::from_id_salt(salt)
                                            .selected_text(direction_label(*d))
                                            .show_ui(ui, |ui| {
                                                for x in [Direction::Cw, Direction::Ccw] {
                                                    ui.selectable_value(d, x, direction_label(x));
                                                }
                                            });
                                    }
                                    ui.checkbox(&mut t.holes_first, tw(W::PlateHolesFirst))
                                        .on_hover_text(tw(W::PlateHolesFirstTip));
                                });
                                ui.add_space(4.0);
                                ui.label(egui::RichText::new(tw(W::PlateInstructions)).strong());
                                let mut remove: Option<usize> = None;
                                for (k, ins) in t.instructions.iter_mut().enumerate() {
                                    ui.horizontal(|ui| {
                                        egui::ComboBox::from_id_salt(("plate_hook", k))
                                            .selected_text(hook_label(ins.hook))
                                            .width(120.0)
                                            .show_ui(ui, |ui| {
                                                for h in HookPoint::ALL {
                                                    ui.selectable_value(
                                                        &mut ins.hook,
                                                        h,
                                                        hook_label(h),
                                                    );
                                                }
                                            });
                                        ui.add(
                                            egui::TextEdit::singleline(&mut ins.statement)
                                                .font(egui::TextStyle::Monospace)
                                                .desired_width(200.0),
                                        );
                                        if ui.small_button("x").clicked() {
                                            remove = Some(k);
                                        }
                                    });
                                }
                                if let Some(k) = remove {
                                    t.instructions.remove(k);
                                }
                                if ui.small_button(tw(W::PlateAddInstruction)).clicked() {
                                    t.instructions.push(EdgeInstruction {
                                        hook: HookPoint::BeforeLeadIn,
                                        statement: String::new(),
                                    });
                                }
                                ui.add_space(4.0);
                                ui.label(egui::RichText::new(tw(W::PlateCutTable)).strong());
                                ui.label(
                                    egui::RichText::new(tw(W::PlateCutTableHint)).small().weak(),
                                );
                                let mut remove: Option<usize> = None;
                                egui::Grid::new("plate_cut_table")
                                    .num_columns(3)
                                    .spacing([8.0, 4.0])
                                    .show(ui, |ui| {
                                        for (k, row) in t.cut_table.iter_mut().enumerate() {
                                            ui.add(
                                                crate::ui::kit::num(&mut row.up_to_mm)
                                                    .range(0.1..=500.0)
                                                    .speed(0.1)
                                                    .prefix(tw(W::PlateUpTo))
                                                    .suffix(" mm"),
                                            );
                                            ui.add(
                                                crate::ui::kit::num(&mut row.speed_mm_s)
                                                    .range(0.1..=2000.0)
                                                    .speed(0.5)
                                                    .suffix(" mm/s"),
                                            );
                                            if ui.small_button("x").clicked() {
                                                remove = Some(k);
                                            }
                                            ui.end_row();
                                        }
                                    });
                                if let Some(k) = remove {
                                    t.cut_table.remove(k);
                                }
                                if ui.small_button(tw(W::PlateAddRow)).clicked() {
                                    let up = t.cut_table.last().map_or(3.0, |r| r.up_to_mm * 2.0);
                                    let v = t
                                        .cut_table
                                        .last()
                                        .map_or(50.0, |r| (r.speed_mm_s * 0.6).max(1.0));
                                    t.cut_table.push(CutRow {
                                        up_to_mm: up,
                                        speed_mm_s: v,
                                    });
                                }
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    if ui.button(tw(W::PlateSave)).clicked() {
                                        save = true;
                                    }
                                    if ui
                                        .button(tw(W::PlateReapply))
                                        .on_hover_text(tw(W::PlateReapplyTip))
                                        .clicked()
                                    {
                                        reapply = true;
                                    }
                                });
                            });
                    });
            });
        if save {
            self.status = match self.process_lib.save() {
                Ok(()) => tw(W::PlateSaved).to_owned(),
                Err(e) => e,
            };
        }
        if reapply && let Some(t) = self.process_lib.templates.get(p.template).cloned() {
            let n = self.automation.state.reapply_template(&t);
            self.status = fill(tw(W::StatusReapplied), &[&n, &t.name]);
            self.after_change();
        }
        if open {
            self.plate = Some(p);
        }
    }
}
