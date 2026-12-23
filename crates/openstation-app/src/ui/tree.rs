//! Shared professional tree view primitives used by the Paths & targets and
//! Station browsers:
//! - Full-width 22 px rows with hover/selection highlights and accent bar
//! - Crisp painted vector node icons (Program, Path, Call, MoveJ/L/C, Instr,
//!   WorkObject RGB triad, Target crosshair, Module, Robot, Part)
//! - Right-aligned muted count / path-length badges
//! - Disclosure triangles omitted cleanly when a node has no children
//! - Subtle vertical hierarchy guide lines for expanded children
//! - Compact search + Expand all / Collapse all toolbar

use eframe::egui;

/// Command issued by the tree toolbar (`+` / `−` buttons) for one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum ExpandCmd {
    #[default]
    None,
    ExpandAll,
    CollapseAll,
}

/// Crisp painted vector icon shown beside a tree node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NodeIcon {
    None,
    Program,
    Path,
    Call,
    MoveJ,
    MoveL,
    MoveC,
    Instr,
    WorkObject,
    Target(egui::Color32),
    Module,
    Robot,
    Part,
}

/// Width reserved for the disclosure triangle column so leaves align cleanly
/// with siblings that have children.
pub(super) const TWISTY_W: f32 = 14.0;
/// Consistent height for every tree row.
pub(super) const ROW_H: f32 = 22.0;

/// Result of rendering a single tree node header row.
pub(super) struct TreeNodeOut {
    /// Interaction response of the row (for click, double-click, context menu,
    /// drag & drop).
    pub response: egui::Response,
    /// Whether the node's children should be rendered (always `false` when
    /// `has_children` is `false`).
    pub is_open: bool,
}

/// Paint a crisp disclosure triangle (pointing right when collapsed, down when
/// expanded) centered inside `rect`.
pub(super) fn paint_triangle(
    painter: &egui::Painter,
    rect: egui::Rect,
    open: bool,
    color: egui::Color32,
) {
    let c = rect.center();
    let r = 3.6_f32;
    let pts = if open {
        vec![
            egui::pos2(c.x - r, c.y - r * 0.55),
            egui::pos2(c.x + r, c.y - r * 0.55),
            egui::pos2(c.x, c.y + r * 0.85),
        ]
    } else {
        vec![
            egui::pos2(c.x - r * 0.55, c.y - r),
            egui::pos2(c.x + r * 0.85, c.y),
            egui::pos2(c.x - r * 0.55, c.y + r),
        ]
    };
    painter.add(egui::Shape::convex_polygon(pts, color, egui::Stroke::NONE));
}

/// Paint a crisp 14×14 vector node icon centered inside `rect`.
pub(super) fn paint_node_icon(
    painter: &egui::Painter,
    rect: egui::Rect,
    icon: NodeIcon,
    accent: egui::Color32,
    muted: egui::Color32,
) {
    let c = rect.center();
    match icon {
        NodeIcon::None => {}
        NodeIcon::Program => {
            let box_r = egui::Rect::from_center_size(c, egui::vec2(12.0, 12.0));
            painter.rect_filled(box_r, 3.0, accent.gamma_multiply(0.24));
            painter.rect_stroke(
                box_r,
                3.0,
                egui::Stroke::new(1.0, accent),
                egui::StrokeKind::Inside,
            );
            let pts = vec![
                egui::pos2(c.x - 2.0, c.y - 3.2),
                egui::pos2(c.x + 3.4, c.y),
                egui::pos2(c.x - 2.0, c.y + 3.2),
            ];
            painter.add(egui::Shape::convex_polygon(pts, accent, egui::Stroke::NONE));
        }
        NodeIcon::Path => {
            let p0 = egui::pos2(c.x - 4.5, c.y + 3.5);
            let p1 = egui::pos2(c.x - 1.0, c.y - 3.0);
            let p2 = egui::pos2(c.x + 4.5, c.y + 1.0);
            let col = egui::Color32::from_rgb(80, 195, 235);
            painter.line_segment([p0, p1], egui::Stroke::new(1.4, col));
            painter.line_segment([p1, p2], egui::Stroke::new(1.4, col));
            for p in [p0, p1, p2] {
                painter.circle_filled(p, 1.8, col);
            }
        }
        NodeIcon::Call => {
            let a = egui::pos2(c.x - 4.0, c.y - 4.0);
            let b = egui::pos2(c.x - 4.0, c.y + 1.5);
            let d = egui::pos2(c.x + 3.5, c.y + 1.5);
            painter.line_segment([a, b], egui::Stroke::new(1.3, accent));
            painter.line_segment([b, d], egui::Stroke::new(1.3, accent));
            let tip = vec![
                egui::pos2(d.x + 1.5, d.y),
                egui::pos2(d.x - 2.5, d.y - 2.6),
                egui::pos2(d.x - 2.5, d.y + 2.6),
            ];
            painter.add(egui::Shape::convex_polygon(tip, accent, egui::Stroke::NONE));
        }
        NodeIcon::MoveJ | NodeIcon::MoveL | NodeIcon::MoveC => {
            let (letter, col) = match icon {
                NodeIcon::MoveJ => ("J", egui::Color32::from_rgb(95, 165, 250)),
                NodeIcon::MoveL => ("L", egui::Color32::from_rgb(70, 210, 190)),
                _ => ("C", egui::Color32::from_rgb(200, 130, 245)),
            };
            let pill = egui::Rect::from_center_size(c, egui::vec2(13.0, 13.0));
            painter.rect_filled(pill, 3.0, col.gamma_multiply(0.22));
            painter.rect_stroke(
                pill,
                3.0,
                egui::Stroke::new(0.8, col.gamma_multiply(0.75)),
                egui::StrokeKind::Inside,
            );
            painter.text(
                c,
                egui::Align2::CENTER_CENTER,
                letter,
                egui::FontId::monospace(9.5),
                col,
            );
        }
        NodeIcon::Instr => {
            let col = egui::Color32::from_rgb(245, 185, 75);
            let p0 = egui::pos2(c.x - 3.0, c.y - 3.5);
            let p1 = egui::pos2(c.x + 1.5, c.y);
            let p2 = egui::pos2(c.x - 3.0, c.y + 3.5);
            painter.line_segment([p0, p1], egui::Stroke::new(1.6, col));
            painter.line_segment([p1, p2], egui::Stroke::new(1.6, col));
            painter.line_segment(
                [
                    egui::pos2(c.x + 2.0, c.y + 3.5),
                    egui::pos2(c.x + 5.0, c.y + 3.5),
                ],
                egui::Stroke::new(1.4, col),
            );
        }
        NodeIcon::WorkObject => {
            let o = egui::pos2(c.x - 2.0, c.y + 2.5);
            painter.line_segment(
                [o, egui::pos2(o.x + 6.5, o.y)],
                egui::Stroke::new(1.5, egui::Color32::from_rgb(235, 90, 90)),
            );
            painter.line_segment(
                [o, egui::pos2(o.x - 3.0, o.y + 3.2)],
                egui::Stroke::new(1.5, egui::Color32::from_rgb(95, 210, 115)),
            );
            painter.line_segment(
                [o, egui::pos2(o.x, o.y - 6.5)],
                egui::Stroke::new(1.5, egui::Color32::from_rgb(90, 165, 245)),
            );
        }
        NodeIcon::Target(col) => {
            painter.circle_stroke(c, 4.2, egui::Stroke::new(1.2, col));
            painter.circle_filled(c, 1.8, col);
        }
        NodeIcon::Module => {
            let r = egui::Rect::from_center_size(c, egui::vec2(10.0, 12.0));
            painter.rect_stroke(
                r,
                1.5,
                egui::Stroke::new(1.1, muted),
                egui::StrokeKind::Inside,
            );
            painter.line_segment(
                [
                    egui::pos2(r.left() + 2.5, c.y - 2.0),
                    egui::pos2(r.right() - 2.5, c.y - 2.0),
                ],
                egui::Stroke::new(1.0, muted),
            );
            painter.line_segment(
                [
                    egui::pos2(r.left() + 2.5, c.y + 1.5),
                    egui::pos2(r.right() - 2.5, c.y + 1.5),
                ],
                egui::Stroke::new(1.0, muted),
            );
        }
        NodeIcon::Robot => {
            let col = egui::Color32::from_rgb(240, 165, 70);
            let base = egui::pos2(c.x - 2.5, c.y + 4.5);
            let elbow = egui::pos2(c.x - 1.5, c.y - 2.5);
            let tip = egui::pos2(c.x + 4.5, c.y - 1.0);
            painter.line_segment([base, elbow], egui::Stroke::new(2.0, col));
            painter.line_segment([elbow, tip], egui::Stroke::new(1.6, col));
            painter.circle_filled(elbow, 1.8, col);
        }
        NodeIcon::Part => {
            let col = egui::Color32::from_rgb(150, 175, 210);
            let r = egui::Rect::from_center_size(c, egui::vec2(10.5, 9.5));
            painter.rect_filled(r, 2.0, col.gamma_multiply(0.18));
            painter.rect_stroke(
                r,
                2.0,
                egui::Stroke::new(1.1, col),
                egui::StrokeKind::Inside,
            );
        }
    }
}

/// Draw a clean, full-width 22 px tree node row with optional disclosure
/// triangle (omitted when `!has_children`), painted vector icon, truncating
/// label, and right-aligned muted metadata badge.
#[allow(clippy::too_many_arguments)]
pub(super) fn tree_node_icon(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    icon: NodeIcon,
    label: impl Into<egui::WidgetText>,
    badge: Option<&str>,
    has_children: bool,
    default_open: bool,
    selected: bool,
    expand_cmd: ExpandCmd,
) -> TreeNodeOut {
    let id = ui.make_persistent_id(&id_salt);
    let mut is_open = false;

    if has_children {
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            id,
            default_open,
        );
        match expand_cmd {
            ExpandCmd::ExpandAll => state.set_open(true),
            ExpandCmd::CollapseAll => state.set_open(false),
            ExpandCmd::None => {}
        }
        is_open = state.is_open();
        state.store(ui.ctx());
    }

    let visible_w = (ui.clip_rect().right() - ui.cursor().left() - 6.0).max(80.0);
    let row_w = ui.available_width().min(visible_w).max(80.0);
    // Clicks and drags on the one row widget: a drag-only widget laid over
    // it would take every click (egui gives a click under a drag-only
    // widget to nobody).
    let (row_rect, row_resp) =
        ui.allocate_exact_size(egui::vec2(row_w, ROW_H), egui::Sense::click_and_drag());

    let tri_rect = egui::Rect::from_min_size(row_rect.min, egui::vec2(TWISTY_W, ROW_H));
    // Open or close: a click on the triangle or the icon beside it, or a
    // double-click anywhere on the row (a single click on the name
    // selects).
    let toggled = has_children
        && ((row_resp.clicked()
            && row_resp
                .interact_pointer_pos()
                .is_some_and(|p| p.x <= tri_rect.right() + 20.0))
            || row_resp.double_clicked());

    let accent = ui.visuals().selection.bg_fill;
    let muted = ui.visuals().weak_text_color();

    if ui.is_rect_visible(row_rect) {
        let painter = ui.painter();
        if selected {
            painter.rect_filled(row_rect, 4.0, accent.gamma_multiply(0.24));
            let bar = egui::Rect::from_min_size(
                egui::pos2(row_rect.left(), row_rect.top() + 3.0),
                egui::vec2(2.5, ROW_H - 6.0),
            );
            painter.rect_filled(bar, 1.5, accent);
        } else if row_resp.hovered() {
            painter.rect_filled(row_rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
        }

        if has_children {
            let tri_col = if row_resp.hovered() || selected {
                ui.visuals().strong_text_color()
            } else {
                muted
            };
            paint_triangle(painter, tri_rect, is_open, tri_col);
        }

        let mut x = row_rect.left() + TWISTY_W + 2.0;
        if icon != NodeIcon::None {
            let icon_rect = egui::Rect::from_min_size(
                egui::pos2(x, row_rect.top() + (ROW_H - 14.0) * 0.5),
                egui::vec2(14.0, 14.0),
            );
            paint_node_icon(painter, icon_rect, icon, accent, muted);
            x += 18.0;
        }

        let mut right_limit = row_rect.right() - 6.0;
        if let Some(b) = badge
            && !b.is_empty()
        {
            let bgalley =
                painter.layout_no_wrap(b.to_owned(), egui::FontId::proportional(10.5), muted);
            let bw = bgalley.size().x;
            let bx = (right_limit - bw).max(x + 24.0);
            if bx + bw <= row_rect.right() {
                painter.galley(
                    egui::pos2(bx, row_rect.center().y - bgalley.size().y * 0.5),
                    bgalley,
                    muted,
                );
                right_limit = bx - 6.0;
            }
        }

        let text_max_w = (right_limit - x).max(16.0);
        let wt: egui::WidgetText = label.into();
        let mut job = std::sync::Arc::unwrap_or_clone(wt.into_layout_job(
            ui.style(),
            egui::FontSelection::Default,
            egui::Align::Center,
        ));
        job.wrap.max_width = text_max_w;
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let galley = painter.layout_job(job);
        let text_col = if selected {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().text_color()
        };
        painter.galley(
            egui::pos2(x, row_rect.center().y - galley.size().y * 0.5),
            galley,
            text_col,
        );
    }

    if has_children && toggled {
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            id,
            default_open,
        );
        state.toggle(ui);
        is_open = state.is_open();
        state.store(ui.ctx());
    }

    TreeNodeOut {
        response: row_resp,
        is_open,
    }
}

/// Draw a full-width leaf row (move, instruction, target, module) with no
/// disclosure triangle, painted vector icon, truncating label, and optional
/// right-aligned muted badge.
pub(super) fn tree_leaf(
    ui: &mut egui::Ui,
    icon: NodeIcon,
    label: impl Into<egui::WidgetText>,
    badge: Option<&str>,
    selected: bool,
) -> egui::Response {
    let visible_w = (ui.clip_rect().right() - ui.cursor().left() - 6.0).max(80.0);
    let row_w = ui.available_width().min(visible_w).max(80.0);
    let (row_rect, row_resp) =
        ui.allocate_exact_size(egui::vec2(row_w, ROW_H), egui::Sense::click_and_drag());
    let accent = ui.visuals().selection.bg_fill;
    let muted = ui.visuals().weak_text_color();

    if ui.is_rect_visible(row_rect) {
        let painter = ui.painter();
        if selected {
            painter.rect_filled(row_rect, 4.0, accent.gamma_multiply(0.24));
            let bar = egui::Rect::from_min_size(
                egui::pos2(row_rect.left(), row_rect.top() + 3.0),
                egui::vec2(2.5, ROW_H - 6.0),
            );
            painter.rect_filled(bar, 1.5, accent);
        } else if row_resp.hovered() {
            painter.rect_filled(row_rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
        }

        let mut x = row_rect.left() + 6.0;
        if icon != NodeIcon::None {
            let icon_rect = egui::Rect::from_min_size(
                egui::pos2(x, row_rect.top() + (ROW_H - 14.0) * 0.5),
                egui::vec2(14.0, 14.0),
            );
            paint_node_icon(painter, icon_rect, icon, accent, muted);
            x += 18.0;
        }

        let mut right_limit = row_rect.right() - 6.0;
        if let Some(b) = badge
            && !b.is_empty()
        {
            let bgalley =
                painter.layout_no_wrap(b.to_owned(), egui::FontId::proportional(10.0), muted);
            let bw = bgalley.size().x;
            let bx = (right_limit - bw).max(x + 24.0);
            if bx + bw <= row_rect.right() {
                painter.galley(
                    egui::pos2(bx, row_rect.center().y - bgalley.size().y * 0.5),
                    bgalley,
                    muted,
                );
                right_limit = bx - 6.0;
            }
        }

        let text_max_w = (right_limit - x).max(16.0);
        let wt: egui::WidgetText = label.into();
        let mut job = std::sync::Arc::unwrap_or_clone(wt.into_layout_job(
            ui.style(),
            egui::FontSelection::Default,
            egui::Align::Center,
        ));
        job.wrap.max_width = text_max_w;
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let galley = painter.layout_job(job);
        let text_col = if selected {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().text_color()
        };
        painter.galley(
            egui::pos2(x, row_rect.center().y - galley.size().y * 0.5),
            galley,
            text_col,
        );
    }

    row_resp
}

/// Indent child rows by 14 px and draw a clean subtle vertical guide line
/// connecting the parent node to its children.
pub(super) fn tree_children(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let guide_x = ui.cursor().left() + TWISTY_W * 0.5;
    let top_y = ui.cursor().top();
    let child_w = (ui.available_width() - 14.0).max(60.0);
    ui.push_id(id_salt, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(14.0);
            ui.vertical(|ui| {
                ui.set_width(child_w);
                ui.set_max_width(child_w);
                ui.spacing_mut().item_spacing.y = 1.0;
                add_contents(ui);
            });
        });
    });
    let bottom_y = ui.cursor().top() - 3.0;
    if bottom_y > top_y + 2.0 {
        let guide_col = ui
            .visuals()
            .widgets
            .noninteractive
            .bg_stroke
            .color
            .gamma_multiply(0.55);
        ui.painter().line_segment(
            [egui::pos2(guide_x, top_y), egui::pos2(guide_x, bottom_y)],
            egui::Stroke::new(1.0, guide_col),
        );
    }
}

/// Draw a crisp collapsible section header bar (e.g. `PROGRAM`, `PATHS`,
/// `TARGETS`, `MODULES`), omitting the disclosure triangle when empty.
pub(super) fn section_header(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    title: &str,
    has_children: bool,
    default_open: bool,
    expand_cmd: ExpandCmd,
) -> bool {
    ui.add_space(5.0);
    let id = ui.make_persistent_id(&id_salt);
    let mut is_open = false;
    if has_children {
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            id,
            default_open,
        );
        match expand_cmd {
            ExpandCmd::ExpandAll => state.set_open(true),
            ExpandCmd::CollapseAll => state.set_open(false),
            ExpandCmd::None => {}
        }
        is_open = state.is_open();
        state.store(ui.ctx());
    }

    let visible_w = (ui.clip_rect().right() - ui.cursor().left() - 6.0).max(80.0);
    let row_w = ui.available_width().min(visible_w).max(80.0);
    let h = 22.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(row_w, h), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let bg = if resp.hovered() && has_children {
            ui.visuals().widgets.hovered.weak_bg_fill
        } else {
            ui.visuals().faint_bg_color
        };
        painter.rect_filled(rect, 4.0, bg);
        if has_children {
            let tri_rect = egui::Rect::from_min_size(rect.min, egui::vec2(TWISTY_W, h));
            let col = if resp.hovered() {
                ui.visuals().strong_text_color()
            } else {
                ui.visuals().weak_text_color()
            };
            paint_triangle(painter, tri_rect, is_open, col);
        }
        let x = rect.left() + TWISTY_W + 2.0;
        let galley = painter.layout_no_wrap(
            title.to_uppercase(),
            egui::FontId::proportional(10.5),
            ui.visuals().weak_text_color(),
        );
        painter.galley(
            egui::pos2(x, rect.center().y - galley.size().y * 0.5),
            galley,
            ui.visuals().strong_text_color().gamma_multiply(0.85),
        );
    }
    if has_children && resp.clicked() {
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            id,
            default_open,
        );
        state.toggle(ui);
        is_open = state.is_open();
        state.store(ui.ctx());
    }
    ui.add_space(1.0);
    is_open
}

/// Compact search + Expand all / Collapse all toolbar for browser trees, with
/// optional `?` hover tip.
pub(super) fn tree_toolbar_with_help(
    ui: &mut egui::Ui,
    filter: &mut String,
    hint: &str,
    expand_tip: &str,
    collapse_tip: &str,
    help_tip: Option<&str>,
) -> ExpandCmd {
    let mut cmd = ExpandCmd::None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let help_w = if help_tip.is_some() { 26.0 } else { 0.0 };
        let clear_w = if filter.is_empty() { 0.0 } else { 24.0 };
        let btn_space = 64.0 + help_w + clear_w;
        let w = (ui.available_width() - btn_space).max(56.0);
        ui.add(
            egui::TextEdit::singleline(filter)
                .hint_text(hint)
                .desired_width(w),
        );
        if !filter.is_empty() && ui.small_button("×").clicked() {
            filter.clear();
        }
        if ui.small_button("+").on_hover_text(expand_tip).clicked() {
            cmd = ExpandCmd::ExpandAll;
        }
        if ui.small_button("−").on_hover_text(collapse_tip).clicked() {
            cmd = ExpandCmd::CollapseAll;
        }
        if let Some(tip) = help_tip {
            ui.small_button("?").on_hover_text(tip);
        }
    });
    ui.add_space(2.0);
    cmd
}

/// Compact search + Expand all / Collapse all toolbar for browser trees.
pub(super) fn tree_toolbar(
    ui: &mut egui::Ui,
    filter: &mut String,
    hint: &str,
    expand_tip: &str,
    collapse_tip: &str,
) -> ExpandCmd {
    tree_toolbar_with_help(ui, filter, hint, expand_tip, collapse_tip, None)
}
