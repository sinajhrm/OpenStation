//! How lines look in the 3D view: the View tab's Lines group (weights as
//! line samples, colour sets as swatches, the outline, lines behind
//! solids) and Preferences ▸ 3D lines (every pen's width and what shows of
//! it behind solids, every colour). Changes go through `view.lines`, so
//! they show in the Command line; while a slider or colour is dragged the
//! 3D view follows at once and the change is kept when the button is let go.

use super::OpenStationApp;
use super::icons::Icon;
use crate::api::Call;
use crate::i18n::{WorkText as W, tw};
use crate::look::{self, Hidden, Pen, Role, Scheme, Strokes, Weight};
use eframe::egui;

/// The pens "lines behind solids" switches (the program's own lines).
pub(super) const BEHIND_PENS: [Pen; 6] = [
    Pen::Path,
    Pen::Target,
    Pen::Frame,
    Pen::Trace,
    Pen::Tool,
    Pen::Marks,
];

/// A pen's name.
pub(super) fn pen_label(p: Pen) -> &'static str {
    tw(match p {
        Pen::Grid => W::PenGrid,
        Pen::Axis => W::PenAxis,
        Pen::Frame => W::PenFrame,
        Pen::Target => W::PenTarget,
        Pen::Path => W::PenPath,
        Pen::Selected => W::PenSelected,
        Pen::Hover => W::PenHover,
        Pen::Preview => W::PenPreview,
        Pen::Trace => W::PenTrace,
        Pen::Measure => W::PenMeasure,
        Pen::Envelope => W::PenEnvelope,
        Pen::Marks => W::PenMarks,
        Pen::Tool => W::PenTool,
        Pen::Edge => W::PenEdge,
    })
}

/// A colour role's name.
pub(super) fn role_label(r: Role) -> &'static str {
    tw(match r {
        Role::GridMinor => W::RoleGridMinor,
        Role::GridMajor => W::RoleGridMajor,
        Role::AxisX => W::RoleAxisX,
        Role::AxisY => W::RoleAxisY,
        Role::AxisZ => W::RoleAxisZ,
        Role::Joint => W::RoleJoint,
        Role::Linear => W::RoleLinear,
        Role::Circular => W::RoleCircular,
        Role::Selected => W::PenSelected,
        Role::Hover => W::PenHover,
        Role::Target => W::PenTarget,
        Role::Preview => W::PenPreview,
        Role::TraceDone => W::PenTrace,
        Role::TraceAhead => W::RoleTraceAhead,
        Role::Measure => W::PenMeasure,
        Role::Envelope => W::PenEnvelope,
        Role::Tool => W::PenTool,
        Role::Edge => W::PenEdge,
        Role::Collision => W::RoleCollision,
    })
}

/// A weight's name.
pub(super) fn weight_label(w: Weight) -> &'static str {
    tw(match w {
        Weight::Thin => W::WeightThin,
        Weight::Normal => W::WeightNormal,
        Weight::Bold => W::WeightBold,
        Weight::Heavy => W::WeightHeavy,
    })
}

/// A colour set's name.
pub(super) fn scheme_label(s: Scheme) -> &'static str {
    tw(match s {
        Scheme::Auto => W::SchemeAuto,
        Scheme::Standard => W::SchemeStandard,
        Scheme::Vivid => W::SchemeVivid,
        Scheme::ColourBlind => W::SchemeColourBlind,
        Scheme::Print => W::SchemePrint,
    })
}

fn hidden_label(h: Hidden) -> &'static str {
    tw(match h {
        Hidden::Hide => W::HiddenHide,
        Hidden::Dim => W::HiddenDim,
        Hidden::Show => W::HiddenShow,
    })
}

fn c32(c: [u8; 4]) -> egui::Color32 {
    egui::Color32::from_rgb(c[0], c[1], c[2])
}

/// A colour set's swatches: MoveJ, MoveL, MoveC, targets, the selection.
fn swatches(ui: &mut egui::Ui, scheme: Scheme, light: bool) {
    let scheme = match scheme {
        Scheme::Auto if light => Scheme::Print,
        Scheme::Auto => Scheme::Standard,
        s => s,
    };
    for role in [
        Role::Joint,
        Role::Linear,
        Role::Circular,
        Role::Target,
        Role::Selected,
    ] {
        let (r, _) = ui.allocate_exact_size(egui::vec2(9.0, 13.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(r, 2.0, c32(look::scheme_color(scheme, role)));
    }
}

/// A tile showing a line of this weight; true when clicked.
fn weight_tile(ui: &mut egui::Ui, w: Weight, on: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(40.0, 22.0), egui::Sense::click());
    let v = ui.visuals().clone();
    let painter = ui.painter_at(rect);
    if on {
        painter.rect_filled(rect, 5.0, v.selection.bg_fill.gamma_multiply(0.55));
    } else if resp.hovered() {
        painter.rect_filled(rect, 5.0, v.widgets.hovered.weak_bg_fill);
    }
    let width = 2.4 * w.factor();
    let y = rect.center().y;
    painter.line_segment(
        [
            egui::pos2(rect.left() + 7.0, y),
            egui::pos2(rect.right() - 7.0, y),
        ],
        egui::Stroke::new(width, v.text_color()),
    );
    resp.on_hover_text(weight_label(w)).clicked()
}

/// What the Lines group asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum LinesAct {
    Weight(Weight),
    Scheme(Scheme),
    Halo(bool),
    /// Lines behind solids: dimmed (true) or hidden.
    Behind(bool),
    Prefs,
}

impl OpenStationApp {
    /// View ▸ Lines: weights, colours, outline, lines behind solids.
    pub(super) fn lines_group(&self, ui: &mut egui::Ui) -> Option<LinesAct> {
        let s = self.settings.strokes();
        let light = self.settings.theme() == crate::settings::Theme::Light;
        let mut act = None;
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(2.0, 1.0);
            for pair in Weight::ALL.chunks(2) {
                ui.horizontal(|ui| {
                    for w in pair {
                        if weight_tile(ui, *w, s.weight == *w) {
                            act = Some(LinesAct::Weight(*w));
                        }
                    }
                });
            }
            if ui
                .small_button(tw(W::LinesMore))
                .on_hover_text(tw(W::LinesMoreTip))
                .clicked()
            {
                act = Some(LinesAct::Prefs);
            }
        });
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            egui::ComboBox::from_id_salt("ribbon_line_scheme")
                .width(110.0)
                .selected_text(scheme_label(s.scheme))
                .show_ui(ui, |ui| {
                    for sc in Scheme::ALL {
                        ui.horizontal(|ui| {
                            swatches(ui, sc, light);
                            if ui
                                .selectable_label(s.scheme == sc, scheme_label(sc))
                                .clicked()
                            {
                                act = Some(LinesAct::Scheme(sc));
                            }
                        });
                    }
                })
                .response
                .on_hover_text(tw(W::LinesSchemeTip));
            if super::ribbon::small(
                ui,
                Icon::Theme,
                tw(W::LinesHalo),
                tw(W::LinesHaloTip),
                true,
                s.halo,
            ) {
                act = Some(LinesAct::Halo(!s.halo));
            }
            let behind = s.hidden(Pen::Path) != Hidden::Hide;
            if super::ribbon::small(
                ui,
                Icon::Path,
                tw(W::LinesBehind),
                tw(W::LinesBehindTip),
                true,
                behind,
            ) {
                act = Some(LinesAct::Behind(!behind));
            }
        });
        act
    }

    /// Do what the Lines group asked.
    pub(super) fn lines_act(&mut self, act: LinesAct) {
        let call = match act {
            LinesAct::Weight(w) => Call::new("view.lines").with("weight", w.id()),
            LinesAct::Scheme(s) => Call::new("view.lines").with("scheme", s.id()),
            LinesAct::Halo(on) => Call::new("view.lines").with("halo", on),
            LinesAct::Behind(on) => {
                let pens: Vec<&str> = BEHIND_PENS.iter().map(|p| p.id()).collect();
                Call::new("view.lines")
                    .with("pen", pens.join(","))
                    .with("hidden", if on { "default" } else { "hide" })
            }
            LinesAct::Prefs => {
                self.open_prefs(super::prefs::PrefsPage::View);
                return;
            }
        };
        let _ = self.run_call(&call);
    }

    /// The strokes the 3D view draws with: the settings', or the draft
    /// while a slider or colour is being dragged.
    pub(super) fn strokes_now(&self) -> &Strokes {
        self.lines_draft
            .as_ref()
            .unwrap_or_else(|| self.settings.strokes())
    }

    /// Preferences ▸ 3D lines.
    #[allow(clippy::too_many_lines)]
    pub(super) fn lines_prefs(&mut self, ui: &mut egui::Ui) {
        let light = self.settings.theme() == crate::settings::Theme::Light;
        let mut s = self.strokes_now().clone();
        let mut calls: Vec<Call> = Vec::new();
        ui.strong(tw(W::LinesPrefTitle));
        ui.label(egui::RichText::new(tw(W::LinesPrefHint)).small().weak());
        ui.horizontal(|ui| {
            ui.label(tw(W::LinesWeight));
            for w in Weight::ALL {
                if ui.radio(s.weight == w, weight_label(w)).clicked() && s.weight != w {
                    calls.push(Call::new("view.lines").with("weight", w.id()));
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tw(W::LinesScheme));
            egui::ComboBox::from_id_salt("pref_line_scheme")
                .width(150.0)
                .selected_text(scheme_label(s.scheme))
                .show_ui(ui, |ui| {
                    for sc in Scheme::ALL {
                        ui.horizontal(|ui| {
                            swatches(ui, sc, light);
                            if ui
                                .selectable_label(s.scheme == sc, scheme_label(sc))
                                .clicked()
                            {
                                calls.push(Call::new("view.lines").with("scheme", sc.id()));
                            }
                        });
                    }
                });
        });
        let mut halo = s.halo;
        if ui
            .checkbox(&mut halo, tw(W::LinesHalo))
            .on_hover_text(tw(W::LinesHaloTip))
            .changed()
        {
            calls.push(Call::new("view.lines").with("halo", halo));
        }
        ui.add_space(4.0);
        egui::CollapsingHeader::new(tw(W::LinesPens))
            .id_salt("pref_pens")
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("pref_pens_grid")
                    .num_columns(3)
                    .striped(true)
                    .spacing([8.0, 3.0])
                    .show(ui, |ui| {
                        for p in Pen::ALL {
                            ui.label(pen_label(p));
                            let mut w = s.base_width(p);
                            ui.add(
                                super::kit::slider(
                                    &mut w,
                                    look::WIDTH_RANGE.0..=look::WIDTH_RANGE.1,
                                )
                                .step_by(0.1)
                                .max_decimals(1)
                                .suffix(" pt"),
                            );
                            if (w - s.base_width(p)).abs() > 1e-4 {
                                s.set_width(p, Some(w));
                            }
                            let mut h = s.hidden(p);
                            egui::ComboBox::from_id_salt(("pref_hidden", p.id()))
                                .width(80.0)
                                .selected_text(hidden_label(h))
                                .show_ui(ui, |ui| {
                                    for o in Hidden::ALL {
                                        ui.selectable_value(&mut h, o, hidden_label(o));
                                    }
                                })
                                .response
                                .on_hover_text(tw(W::LinesHiddenTip));
                            if h != s.hidden(p) {
                                calls.push(
                                    Call::new("view.lines")
                                        .with("pen", p.id())
                                        .with("hidden", h.id()),
                                );
                            }
                            ui.end_row();
                        }
                    });
            });
        egui::CollapsingHeader::new(tw(W::LinesColours))
            .id_salt("pref_colours")
            .default_open(false)
            .show(ui, |ui| {
                egui::Grid::new("pref_colours_grid")
                    .num_columns(3)
                    .striped(true)
                    .spacing([8.0, 3.0])
                    .show(ui, |ui| {
                        for r in Role::ALL {
                            ui.label(role_label(r));
                            let c = s.color(r, light);
                            let mut rgb = [c[0], c[1], c[2]];
                            if r == Role::Edge && c[3] == 0 {
                                // A darker shade of each part: no one colour.
                                ui.label(egui::RichText::new(tw(W::LinesEdgeAuto)).small().weak());
                            }
                            if egui::color_picker::color_edit_button_srgb(ui, &mut rgb).changed() {
                                s.set_color(r, Some(rgb));
                            }
                            let mine = self
                                .settings
                                .strokes()
                                .colors
                                .get(role_slot(r))
                                .copied()
                                .flatten()
                                .is_some();
                            if mine
                                && ui
                                    .small_button(tw(W::LinesColourReset))
                                    .on_hover_text(tw(W::LinesColourResetTip))
                                    .clicked()
                            {
                                calls.push(
                                    Call::new("view.lines")
                                        .with("role", r.id())
                                        .with("color", "default"),
                                );
                            }
                            ui.end_row();
                        }
                    });
            });
        if ui.button(tw(W::LinesResetAll)).clicked() {
            calls.push(Call::new("view.lines").with("reset", "all"));
        }
        // A slider or colour moved: the 3D view follows the draft; it is
        // kept once the button is let go.
        let dragging = ui.input(|i| i.pointer.any_down());
        if s != *self.settings.strokes() {
            if dragging {
                self.lines_draft = Some(s);
            } else {
                calls.extend(draft_calls(self.settings.strokes(), &s));
                self.lines_draft = None;
            }
        } else if !dragging {
            self.lines_draft = None;
        }
        if !calls.is_empty() {
            self.lines_draft = None;
            self.run_calls(calls);
        }
    }
}

/// The `view.lines` commands that turn `from` into `to` (widths and
/// colours; the rest are clicks of their own).
fn draft_calls(from: &Strokes, to: &Strokes) -> Vec<Call> {
    let mut out = Vec::new();
    for p in Pen::ALL {
        let (a, b) = (from.base_width(p), to.base_width(p));
        if (a - b).abs() > 1e-4 {
            out.push(
                Call::new("view.lines")
                    .with("pen", p.id())
                    .with("width", format!("{b:.1}")),
            );
        }
    }
    for r in Role::ALL {
        let (a, b) = (from.color(r, false), to.color(r, false));
        if a != b
            && let Some(c) = to.colors.get(role_slot(r)).copied().flatten()
        {
            out.push(
                Call::new("view.lines")
                    .with("role", r.id())
                    .with("color", look::hex(c).trim_start_matches('#').to_owned()),
            );
        }
    }
    out
}

fn role_slot(r: Role) -> usize {
    r as usize
}
