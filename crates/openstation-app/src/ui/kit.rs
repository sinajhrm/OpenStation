//! A few building blocks for a consistent, modern look: cards that group
//! a panel's sections, segmented tab bars, a primary (accent) button and
//! legend swatches. Colours come from the active theme.

use eframe::egui;

/// A titled card: a rounded, lightly filled frame around a section.
pub(super) fn card<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let v = ui.visuals();
    let fill = v.faint_bg_color;
    let stroke = egui::Stroke::new(1.0, v.widgets.noninteractive.bg_stroke.color);
    let out = egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !title.is_empty() {
                ui.label(
                    egui::RichText::new(title.to_uppercase())
                        .small()
                        .strong()
                        .color(ui.visuals().weak_text_color()),
                );
                ui.add_space(2.0);
            }
            add(ui)
        })
        .inner;
    ui.add_space(6.0);
    out
}

/// A segmented tab bar: the options side by side in one rounded strip,
/// the current one filled with the accent. Always one row: when the panel
/// is too narrow for every label, the strip is shared out evenly and
/// labels are shortened (the full name shows on hover). Returns true when
/// it changed.
pub(super) fn segmented<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    current: &mut T,
    options: &[(T, &str)],
) -> bool {
    let before = *current;
    let v = ui.visuals().clone();
    egui::Frame::new()
        .fill(v.extreme_bg_color)
        .corner_radius(egui::CornerRadius::same(7))
        .inner_margin(egui::Margin::same(2))
        .show(ui, |ui| {
            let gap = 2.0;
            let normal = egui::TextStyle::Button.resolve(ui.style());
            let smaller = egui::FontId::proportional((normal.size - 1.5).max(10.0));
            let widths_with = |font: &egui::FontId, pad: f32| -> Vec<f32> {
                options
                    .iter()
                    .map(|(_, label)| {
                        ui.painter()
                            .layout_no_wrap((*label).to_owned(), font.clone(), v.text_color())
                            .size()
                            .x
                            + pad
                    })
                    .collect()
            };
            #[allow(clippy::cast_precision_loss)]
            let gaps = gap * options.len().saturating_sub(1) as f32;
            let avail = ui.available_width() - gaps;
            // The usual size when every label fits, else a size smaller
            // with less padding, else shared out evenly (shortened).
            let mut font = normal.clone();
            let mut natural = widths_with(&normal, ui.spacing().button_padding.x * 2.0);
            if natural.iter().sum::<f32>() > avail {
                font = smaller.clone();
                natural = widths_with(&smaller, 10.0);
            }
            let total: f32 = natural.iter().sum();
            #[allow(clippy::cast_precision_loss)]
            let widths: Vec<f32> = if total <= avail {
                let extra = (avail - total) / options.len().max(1) as f32;
                natural.iter().map(|w| w + extra).collect()
            } else {
                let even = (avail / options.len().max(1) as f32).max(28.0);
                vec![even; options.len()]
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.spacing_mut().button_padding.x = 4.0;
                for ((value, label), w) in options.iter().zip(widths) {
                    let on = *current == *value;
                    let text = if on {
                        egui::RichText::new(*label)
                            .font(font.clone())
                            .color(v.strong_text_color())
                    } else {
                        egui::RichText::new(*label).font(font.clone())
                    };
                    let b = egui::Button::new(text)
                        .truncate()
                        .fill(if on {
                            v.selection.bg_fill
                        } else {
                            egui::Color32::TRANSPARENT
                        })
                        .stroke(egui::Stroke::NONE)
                        .corner_radius(egui::CornerRadius::same(5));
                    if ui.add_sized([w, 24.0], b).on_hover_text(*label).clicked() {
                        *current = *value;
                    }
                }
            });
        });
    *current != before
}

/// A button filled with the accent: the one action a panel is about.
pub(super) fn primary(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    let v = ui.visuals();
    let fill = v.selection.bg_fill;
    let color = v.strong_text_color();
    ui.add_enabled(
        enabled,
        egui::Button::new(egui::RichText::new(text).strong().color(color))
            .fill(fill)
            .corner_radius(egui::CornerRadius::same(6)),
    )
}

/// A number field (drag it, or type a value or arithmetic such as
/// `100+25`, `(400-12)/2`, `sqrt(2)*50`: [`crate::calc`]). Every number
/// field of the app is one of these.
pub(crate) fn num<Num: egui::emath::Numeric>(value: &mut Num) -> egui::DragValue<'_> {
    egui::DragValue::new(value).custom_parser(crate::calc::eval)
}

/// A slider whose typed value takes arithmetic too.
pub(crate) fn slider<Num: egui::emath::Numeric>(
    value: &mut Num,
    range: std::ops::RangeInclusive<Num>,
) -> egui::Slider<'_> {
    egui::Slider::new(value, range).custom_parser(crate::calc::eval)
}

/// A small coloured swatch and its label (map legends).
pub(super) fn legend(ui: &mut egui::Ui, color: egui::Color32, text: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(3), color);
    ui.label(egui::RichText::new(text).small());
}
