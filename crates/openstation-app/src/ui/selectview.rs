//! 3D box (marquee) selection, the top-of-viewport Selection Mode bar,
//! synchronization between [`SelectionSet`] and single-item UI focus, and the
//! multi-selection Properties panel.

use super::clip::TreePick;
use super::shell::{Command, fill};
use super::{Focus, OpenStationApp, Tool};
use crate::i18n::{EditText as E, Text, WorkText as W, te, tr, tw};
use crate::selection::{self, CellPickOpts, SelectionFilter, SelectionSet};
use eframe::egui;
use glam::DVec2;

/// How a marquee box updates the existing selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MarqueeMode {
    /// Replace the selection with what is in the box.
    Replace,
    /// Add what is in the box (Shift).
    Add,
    /// Remove what is in the box (Alt).
    Remove,
}

/// An active marquee drag in viewport-local pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct MarqueeDrag {
    /// Where the primary button went down (relative to `rect.min`).
    pub(super) start: DVec2,
    /// Current pointer position (relative to `rect.min`).
    pub(super) current: DVec2,
    /// Replace / add / remove.
    pub(super) mode: MarqueeMode,
}

/// Window selection (left-to-right): solid accent blue.
const WINDOW_STROKE: egui::Color32 = egui::Color32::from_rgb(72, 160, 255);
const WINDOW_FILL: egui::Color32 = egui::Color32::from_rgba_premultiplied(36, 80, 128, 48);

/// Crossing selection (right-to-left): dashed teal-green.
const CROSS_STROKE: egui::Color32 = egui::Color32::from_rgb(64, 215, 145);
const CROSS_FILL: egui::Color32 = egui::Color32::from_rgba_premultiplied(32, 108, 72, 42);

/// Minimum drag travel (px) before a drag counts as a box rather than a click.
const MIN_BOX_PX: f64 = 4.0;

/// Human-readable label of a selection filter.
pub(super) fn filter_label(f: SelectionFilter) -> &'static str {
    tw(match f {
        SelectionFilter::All => W::SelectModeAll,
        SelectionFilter::Shapes => W::SelectModeShapes,
        SelectionFilter::Targets => W::SelectModeTargets,
        SelectionFilter::Paths => W::SelectModePaths,
    })
}

/// Tooltip of a selection filter.
pub(super) fn filter_tip(f: SelectionFilter) -> &'static str {
    tw(match f {
        SelectionFilter::All => W::SelectModeAllTip,
        SelectionFilter::Shapes => W::SelectModeShapesTip,
        SelectionFilter::Targets => W::SelectModeTargetsTip,
        SelectionFilter::Paths => W::SelectModePathsTip,
    })
}

impl OpenStationApp {
    /// Current visibility options of an opened backup for picking/box-select.
    pub(super) fn cell_pick_opts(&self) -> CellPickOpts {
        CellPickOpts {
            show_all: self.cell_ui.shows_all_paths(),
            show_targets: self.cell_ui.shows_targets(),
            routine: self.cell_ui.selected_routine_index(),
        }
    }

    /// Handle pointer input for marquee (drag-box) selection. Returns `true`
    /// while a marquee drag owns the pointer (so orbit/pan and click-picking
    /// leave it alone).
    pub(super) fn marquee_input(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        rect: egui::Rect,
        vp: DVec2,
    ) -> bool {
        let (down, mods, latest, origin) = ui.input(|i| {
            (
                i.pointer.primary_down(),
                i.modifiers,
                i.pointer.latest_pos(),
                i.pointer.press_origin(),
            )
        });
        let to_local = |p: egui::Pos2| {
            DVec2::new(
                f64::from((p.x - rect.min.x).clamp(0.0, rect.width())),
                f64::from((p.y - rect.min.y).clamp(0.0, rect.height())),
            )
        };
        let mode_from = |m: egui::Modifiers| {
            if m.alt {
                MarqueeMode::Remove
            } else if m.shift {
                MarqueeMode::Add
            } else {
                MarqueeMode::Replace
            }
        };

        if let Some(mut drag) = self.marquee {
            if let Some(p) = latest {
                drag.current = to_local(p);
            }
            drag.mode = mode_from(mods);
            if !down {
                self.marquee = None;
                self.finish_marquee(drag, vp);
                return true;
            }
            self.marquee = Some(drag);
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            return true;
        }

        // Start a marquee drag when:
        // - Tool::BoxSelect with left-drag, OR
        // - Tool::Select with Ctrl+left-drag.
        let allowed = !self.picking_point()
            && self.tool != Tool::Edges
            && !self.automation.state.transforming()
            && self.hover_handle.is_none();
        let wants_box = self.tool == Tool::BoxSelect
            || (self.tool == Tool::Select
                && super::navigation::box_on_left(self.settings.nav(), mods));
        if allowed
            && wants_box
            && response.drag_started_by(egui::PointerButton::Primary)
            && let Some(orig) = origin
            && rect.contains(orig)
        {
            let start = to_local(orig);
            let current = latest.map_or(start, to_local);
            self.marquee = Some(MarqueeDrag {
                start,
                current,
                mode: mode_from(mods),
            });
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            return true;
        }

        if self.tool == Tool::BoxSelect && response.hovered() && !response.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        false
    }

    /// Commit a finished marquee box drag into `state.selection` and sync UI
    /// focus, trees and status.
    fn finish_marquee(&mut self, drag: MarqueeDrag, vp: DVec2) {
        if drag.start.distance(drag.current) < MIN_BOX_PX {
            return;
        }
        let filter = self.automation.state.selection_filter;
        let opts = self.cell_pick_opts();
        let found = selection::box_select(
            &self.automation.state,
            drag.start,
            drag.current,
            vp,
            filter,
            opts,
        );
        match drag.mode {
            MarqueeMode::Replace => self.automation.state.selection = found,
            MarqueeMode::Add => self.automation.state.selection.merge(&found),
            MarqueeMode::Remove => self.automation.state.selection.subtract(&found),
        }
        self.apply_selection_sync();
        let summary = self.automation.state.selection.summary();
        if summary.is_empty() {
            let kind = tw(if drag.current.x < drag.start.x {
                W::SelectBoxCrossing
            } else {
                W::SelectBoxWindow
            });
            self.status = fill(tw(W::StatusBoxNothing), &[&kind]);
        } else {
            self.status = fill(tw(W::StatusSelectedMulti), &[&summary]);
        }
    }

    /// Draw the live marquee rectangle and hit-count preview over the 3D view.
    pub(super) fn marquee_overlay(&self, ui: &egui::Ui, rect: egui::Rect, vp: DVec2) {
        let Some(drag) = self.marquee else { return };
        let a = rect.min + egui::vec2(drag.start.x as f32, drag.start.y as f32);
        let b = rect.min + egui::vec2(drag.current.x as f32, drag.current.y as f32);
        let box_rect = egui::Rect::from_two_pos(a, b);
        let crossing = drag.current.x < drag.start.x;
        let painter = ui.painter_at(rect);

        if crossing {
            painter.rect_filled(box_rect, 1.0, CROSS_FILL);
            let stroke = egui::Stroke::new(1.5, CROSS_STROKE);
            let pts = [
                box_rect.left_top(),
                box_rect.right_top(),
                box_rect.right_bottom(),
                box_rect.left_bottom(),
                box_rect.left_top(),
            ];
            for w in pts.windows(2) {
                if let [p0, p1] = w {
                    painter.extend(egui::Shape::dashed_line(&[*p0, *p1], stroke, 6.0, 4.0));
                }
            }
        } else {
            painter.rect_filled(box_rect, 1.0, WINDOW_FILL);
            painter.rect_stroke(
                box_rect,
                1.0,
                egui::Stroke::new(1.5, WINDOW_STROKE),
                egui::StrokeKind::Middle,
            );
        }

        if drag.start.distance(drag.current) < MIN_BOX_PX {
            return;
        }
        let preview = selection::box_select(
            &self.automation.state,
            drag.start,
            drag.current,
            vp,
            self.automation.state.selection_filter,
            self.cell_pick_opts(),
        );
        let kind = tw(if crossing {
            W::SelectBoxCrossing
        } else {
            W::SelectBoxWindow
        });
        let prefix = match drag.mode {
            MarqueeMode::Replace => "",
            MarqueeMode::Add => "+ ",
            MarqueeMode::Remove => "− ",
        };
        let count = if preview.is_empty() {
            "0".to_owned()
        } else {
            preview.summary()
        };
        let label = format!("{prefix}{kind} · {count}");
        let galley = painter.layout_no_wrap(
            label,
            egui::FontId::proportional(12.5),
            egui::Color32::WHITE,
        );
        let pos = egui::pos2(
            (b.x + 10.0).min(rect.max.x - galley.size().x - 16.0),
            (b.y + 10.0).min(rect.max.y - galley.size().y - 16.0),
        );
        let bg = egui::Rect::from_min_size(
            pos - egui::vec2(6.0, 3.0),
            galley.size() + egui::vec2(12.0, 6.0),
        );
        painter.rect_filled(
            bg,
            egui::CornerRadius::same(4),
            egui::Color32::from_black_alpha(190),
        );
        painter.galley(pos, galley, egui::Color32::WHITE);
    }

    /// Floating bar at the top of the 3D view: choose what clicking & dragging
    /// selects (All / 3D shapes / Targets / Paths) and toggle Box select.
    /// Hidden while a point-picking snap bar is showing.
    pub(super) fn selection_bar(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        if self.picking_point() || self.tool == Tool::Edges {
            return;
        }
        let now = self.automation.state.selection_filter;
        let box_on = self.tool == Tool::BoxSelect;
        let sel_summary = self.automation.state.selection.summary();
        let mut chosen: Option<SelectionFilter> = None;
        let mut toggle_box = false;
        let mut clear = false;
        // In the windows' layer: an open window covers the bar.
        egui::Area::new(egui::Id::unique("selection_bar"))
            .order(egui::Order::Middle)
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(egui::pos2(rect.center().x, rect.min.y + 10.0))
            .constrain_to(rect)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .fill(ui.visuals().window_fill.gamma_multiply(0.92))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(10, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(tw(W::SelectModeLabel)).strong());
                            for f in SelectionFilter::ALL {
                                if ui
                                    .add(egui::Button::selectable(now == f, filter_label(f)))
                                    .on_hover_text(filter_tip(f))
                                    .clicked()
                                {
                                    chosen = Some(f);
                                }
                            }
                            ui.separator();
                            if ui
                                .add(egui::Button::selectable(box_on, tw(W::ToolBoxSelect)))
                                .on_hover_text(tw(W::SelectBoxBtnTip))
                                .clicked()
                            {
                                toggle_box = true;
                            }
                            if !sel_summary.is_empty() {
                                ui.separator();
                                ui.label(egui::RichText::new(&sel_summary).small().strong());
                                if ui
                                    .small_button("×")
                                    .on_hover_text(tw(W::SelectClearTip))
                                    .clicked()
                                {
                                    clear = true;
                                }
                            }
                        });
                    });
            });
        if let Some(f) = chosen {
            self.automation.state.selection_filter = f;
            self.hover = None;
            self.hover_at = None;
            self.status = fill(tw(W::StatusSelectFilter), &[&filter_label(f)]);
        }
        if toggle_box {
            self.set_tool(if box_on {
                Tool::Select
            } else {
                Tool::BoxSelect
            });
        }
        if clear {
            self.clear_all_selection();
            self.status = tr(Text::StatusNothingSelected).to_owned();
        }
    }

    /// Clear single focus, multi-selection, tree pick and backup selection.
    pub(super) fn clear_all_selection(&mut self) {
        self.automation.state.selection.clear();
        self.automation.state.selected = None;
        self.focus = Focus::None;
        self.work.tree_pick = None;
        self.work.selected_row = None;
        self.cell_ui.clear_selection();
        self.last_cell_pick = (None, None);
    }

    /// Synchronize `focus`, `state.selected`, `work.tree_pick` and `cell_ui`
    /// with `state.selection`.
    pub(super) fn apply_selection_sync(&mut self) {
        let sel = self.automation.state.selection.clone();
        if sel.is_empty() {
            self.clear_all_selection();
            return;
        }
        if !sel.is_multi() {
            if let Some(&id) = sel.objects.first() {
                self.focus = Focus::Object(id);
                self.automation.state.selected = Some(id);
                self.work.tree_pick = None;
                self.cell_ui.clear_selection();
                self.last_cell_pick = (None, None);
                return;
            }
            if let Some(&id) = sel.targets.first() {
                self.focus = Focus::Target(id);
                self.jog_target = Some(id);
                self.automation.state.selected = None;
                self.work.tree_pick = None;
                self.cell_ui.clear_selection();
                self.last_cell_pick = (None, None);
                return;
            }
            if let Some(&(pi, ri)) = sel.path_moves.first() {
                self.focus = Focus::Multi;
                self.automation.state.selected = None;
                self.work.selected_path = pi;
                self.work.selected_row = Some(ri);
                if let Some(pos) = step_pos_of_row(&self.automation.state, pi, ri) {
                    self.work.tree_pick = Some(TreePick::Steps {
                        path: pi,
                        positions: vec![pos],
                    });
                }
                self.cell_ui.clear_selection();
                self.last_cell_pick = (None, None);
                return;
            }
            if let Some(&ti) = sel.cell_targets.first() {
                if let Some(cell) = self.automation.state.cell.as_ref() {
                    self.cell_ui.select_target_index(&cell.build, ti);
                }
                self.focus = Focus::Cell;
                self.automation.state.selected = None;
                self.last_cell_pick = self.cell_ui.pick_key();
                return;
            }
            if let Some(&mi) = sel.cell_moves.first() {
                if let Some(cell) = self.automation.state.cell.as_ref() {
                    self.cell_ui.select_move(&cell.build, mi);
                }
                self.focus = Focus::Cell;
                self.automation.state.selected = None;
                self.last_cell_pick = self.cell_ui.pick_key();
                return;
            }
            // One path: its own Properties (the editor opens on it too).
            if let Some(&p) = sel.paths.first() {
                self.focus = Focus::Multi;
                self.automation.state.selected = None;
                self.work.selected_path = p;
                self.work.tree_pick = Some(TreePick::Path(p));
                self.cell_ui.clear_selection();
                self.last_cell_pick = (None, None);
                return;
            }
            if let Some(&r) = sel.cell_routines.first() {
                if let Some(cell) = self.automation.state.cell.as_ref() {
                    self.cell_ui.select_routine(&cell.build, r);
                }
                self.focus = Focus::Multi;
                self.automation.state.selected = None;
                self.last_cell_pick = self.cell_ui.pick_key();
                return;
            }
        }

        // Multiple items selected.
        self.focus = Focus::Multi;
        self.automation.state.selected = sel.objects.first().copied();
        if !sel.cell_moves.is_empty()
            && let Some(cell) = self.automation.state.cell.as_ref()
            && let Some(&first) = sel.cell_moves.first()
        {
            self.cell_ui.select_move(&cell.build, first);
            for &m in sel.cell_moves.iter().skip(1) {
                self.cell_ui.toggle_move(&cell.build, m);
            }
            self.last_cell_pick = self.cell_ui.pick_key();
        } else if !sel.cell_targets.is_empty()
            && let Some(cell) = self.automation.state.cell.as_ref()
            && let Some(&first) = sel.cell_targets.first()
        {
            self.cell_ui.select_target_index(&cell.build, first);
            self.last_cell_pick = self.cell_ui.pick_key();
        } else if let Some(cell) = self.automation.state.cell.as_ref()
            && let Some(&first) = sel.cell_routines.first()
        {
            self.cell_ui.select_routine(&cell.build, first);
            self.last_cell_pick = self.cell_ui.pick_key();
        } else {
            self.cell_ui.clear_selection();
            self.last_cell_pick = (None, None);
        }

        // Sync station path moves into tree_pick when all belong to one path.
        if sel.path_moves.is_empty()
            && let Some(&p) = sel.paths.first()
        {
            self.work.selected_path = p;
            self.work.tree_pick = None;
        } else if !sel.path_moves.is_empty() {
            let p0 = sel.path_moves[0].0;
            if sel.path_moves.iter().all(|(p, _)| *p == p0) {
                let positions: Vec<usize> = sel
                    .path_moves
                    .iter()
                    .filter_map(|&(pi, ri)| step_pos_of_row(&self.automation.state, pi, ri))
                    .collect();
                if !positions.is_empty() {
                    self.work.selected_path = p0;
                    self.work.selected_row = sel.path_moves.first().map(|(_, r)| *r);
                    self.work.tree_pick = Some(TreePick::Steps {
                        path: p0,
                        positions,
                    });
                }
            } else {
                self.work.tree_pick = None;
            }
        } else {
            self.work.tree_pick = None;
        }
    }

    /// Properties panel when multiple items (or station path move(s)) are
    /// selected: summary, names, bulk move offset, fit, copy, hide, delete.
    #[allow(clippy::too_many_lines)]
    pub(super) fn multi_selection_properties(&mut self, ui: &mut egui::Ui) {
        let sel = self.automation.state.selection.clone();
        if sel.is_empty() {
            ui.label(te(E::PropertiesHint));
            return;
        }
        ui.heading(fill(tw(W::MultiSelTitle), &[&sel.summary()]));
        ui.label(egui::RichText::new(tw(W::MultiSelHint)).small().weak());
        ui.add_space(4.0);

        // Quick actions row.
        let mut run: Option<Command> = None;
        let mut clear = false;
        let mut rename = false;
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr(Text::FitSelected)).clicked() {
                run = Some(Command::FitSelected);
            }
            if self.can_copy() && ui.button(tw(W::MenuCopy)).clicked() {
                run = Some(Command::Copy);
            }
            // Every selected name at once (a template, a counter, …).
            if ui
                .button(fill(tw(W::RenameMenuMany), &[&sel.len()]))
                .on_hover_text(tw(W::RenameSelTip))
                .clicked()
            {
                rename = true;
            }
            if !sel.objects.is_empty() && ui.button(te(E::CtxHide)).clicked() {
                run = Some(Command::Hide);
            }
            if ui.button(te(E::MenuDelete)).clicked() {
                run = Some(Command::Delete);
            }
            if ui.button(tw(W::MultiSelClear)).clicked() {
                clear = true;
            }
        });
        if rename {
            self.ask_rename_selection();
        }

        // Move, turn, place, align, tool axis: the Move window, with a
        // preview in 3D before anything changes.
        if !self.move_items().is_empty() {
            ui.separator();
            self.move_card(ui);
        }

        // Create a path from the selected station targets.
        if !sel.targets.is_empty() && self.automation.state.cell.is_none() {
            let mut make_path = false;
            ui.horizontal_wrapped(|ui| {
                if ui.button(tw(W::BtnCreatePathFromTargets)).clicked() {
                    make_path = true;
                }
                ui.checkbox(&mut self.multi_nearest_path, tw(W::CreatePathNearest));
            });
            if make_path
                && let Some((idx, name)) = self
                    .automation
                    .state
                    .create_path_from_targets(&sel.targets, self.multi_nearest_path)
            {
                let count = self
                    .automation
                    .state
                    .program
                    .paths
                    .get(idx)
                    .map_or(0, |p| p.rows.len());
                self.work.selected_path = idx;
                self.work.tree_pick = Some(TreePick::Path(idx));
                self.status = fill(tw(W::StatusPathFromTargets), &[&name, &count]);
                self.after_change();
            }
        }

        // Targets: turned about their own axes, a configuration for all.
        if !sel.targets.is_empty() || !sel.cell_targets.is_empty() {
            ui.separator();
            self.multi_targets_section(ui, &sel);
        }

        // Paths and routines: called from main, reverse, simulate, delete.
        if !sel.paths.is_empty() || !sel.cell_routines.is_empty() {
            ui.separator();
            self.multi_paths_section(ui, &sel);
        }

        // Speed, zone and MoveJ/MoveL of every selected move, and of every
        // move of the selected paths.
        let station_moves = sel.station_moves(&self.automation.state);
        let backup_moves = sel.backup_moves(&self.automation.state);
        if !station_moves.is_empty() || !backup_moves.is_empty() {
            ui.separator();
            self.multi_moves_section(ui, &station_moves, &backup_moves);
        }

        // Bulk display mode for multiple selected 3D shapes.
        if sel.objects.len() > 1 {
            ui.separator();
            ui.strong(tw(W::BulkDisplayTitle));
            let mut set_mode: Option<station_model::scene::DisplayMode> = None;
            ui.horizontal_wrapped(|ui| {
                for m in station_model::scene::DisplayMode::ALL {
                    if ui.small_button(Self::mode_label(m)).clicked() {
                        set_mode = Some(m);
                    }
                }
            });
            if let Some(mode) = set_mode {
                for &id in &sel.objects {
                    if let Some(o) = self.automation.state.station.object_mut(id) {
                        o.display.mode = mode;
                    }
                }
            }
        }

        // Compact preview list of selected items.
        ui.separator();
        const MAX_SHOWN: usize = 30;
        let state = &self.automation.state;
        let mut lines: Vec<String> = Vec::new();
        for &id in &sel.objects {
            if let Some(o) = state.station.object(id) {
                lines.push(format!("Shape: {}", o.name));
            }
        }
        for &id in &sel.targets {
            if let Some(t) = state.station.targets().iter().find(|t| t.id == id) {
                lines.push(format!("Target: {}", t.name));
            }
        }
        for &(pi, ri) in &sel.path_moves {
            if let Some(path) = state.program.paths.get(pi)
                && let Some(row) = path.rows.get(ri)
            {
                let tname = state
                    .station
                    .targets()
                    .iter()
                    .find(|t| t.id == row.target)
                    .map_or("?", |t| t.name.as_str());
                lines.push(format!("Path {}: #{} {}", path.name, ri + 1, tname));
            }
        }
        if let Some(cell) = state.cell.as_ref() {
            for &ti in &sel.cell_targets {
                if let Some(t) = cell.build.targets.get(ti) {
                    lines.push(format!("Target: {}", t.name));
                }
            }
            for &mi in &sel.cell_moves {
                if let Some(m) = cell.build.moves.get(mi) {
                    let rname = cell
                        .build
                        .routines
                        .get(m.routine)
                        .map_or("?", |r| r.name.as_str());
                    lines.push(format!("Path {rname}: {}", m.target_label));
                }
            }
        }
        egui::ScrollArea::vertical()
            .id_salt("multi_sel_list")
            .max_height(240.0)
            .show(ui, |ui| {
                for line in lines.iter().take(MAX_SHOWN) {
                    ui.label(egui::RichText::new(line).monospace().small());
                }
                if lines.len() > MAX_SHOWN {
                    ui.weak(format!("… and {} more", lines.len() - MAX_SHOWN));
                }
            });

        if let Some(c) = run {
            self.run_command(ui.ctx(), c);
        }
        if clear {
            self.clear_all_selection();
            self.status = tr(Text::StatusNothingSelected).to_owned();
        }
    }

    /// Several targets: turned about their own tool axes, moved along tool
    /// Z, and (a backup's) one configuration for all — what they share
    /// shown, "(mixed)" where they differ. Each change is one command.
    fn multi_targets_section(&mut self, ui: &mut egui::Ui, sel: &SelectionSet) {
        let state = &self.automation.state;
        let mut names: Vec<String> = sel
            .targets
            .iter()
            .filter_map(|t| {
                state
                    .station
                    .targets()
                    .iter()
                    .find(|x| x.id == *t)
                    .map(|x| x.name.clone())
            })
            .collect();
        // A backup's: their configurations, most common first.
        let mut confs: Vec<([i64; 4], usize)> = Vec::new();
        if let Some(cell) = state.cell.as_ref() {
            for &t in &sel.cell_targets {
                if let Some(ct) = cell.build.targets.get(t) {
                    names.push(ct.name.clone());
                    #[allow(
                        clippy::cast_possible_truncation,
                        reason = "robconf values are small integers"
                    )]
                    let c = ct.robconf.map(|v| v.round() as i64);
                    match confs.iter_mut().find(|(x, _)| *x == c) {
                        Some((_, n)) => *n += 1,
                        None => confs.push((c, 1)),
                    }
                }
            }
        }
        confs.sort_by_key(|e| std::cmp::Reverse(e.1));
        let list = names.join(",");
        ui.strong(fill(tw(W::BulkTargetsTitle), &[&names.len()]));
        let mut call: Option<crate::api::Call> = None;
        ui.horizontal_wrapped(|ui| {
            if ui.button(tw(W::BtnFlipZ)).clicked() {
                call = Some(crate::api::Call::new("target.flip").with("targets", &list));
            }
            for d in [90, -90, 180] {
                if ui
                    .button(fill(tw(W::BulkSpin), &[&format!("{d:+}")]))
                    .on_hover_text(tw(W::BtnSpinZTip))
                    .clicked()
                {
                    call = Some(
                        crate::api::Call::new("target.spin")
                            .with("targets", &list)
                            .with("deg", d),
                    );
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tw(W::MenuAlongToolZ));
            for mm in [-10, -1, 1, 10] {
                if ui.small_button(format!("{mm:+} mm")).clicked() {
                    call = Some(
                        crate::api::Call::new("target.standoff")
                            .with("targets", &list)
                            .with("mm", mm),
                    );
                }
            }
        });
        if !confs.is_empty() {
            let shown = match confs.as_slice() {
                [(c, _)] => format!("[{}, {}, {}, {}]", c[0], c[1], c[2], c[3]),
                _ => tw(W::Mixed).to_owned(),
            };
            let tip = confs
                .iter()
                .map(|(c, n)| format!("[{}, {}, {}, {}] ×{n}", c[0], c[1], c[2], c[3]))
                .collect::<Vec<_>>()
                .join(", ");
            // The fields start at the most common configuration of these
            // targets (again when the selection changes).
            if self
                .multi_conf
                .as_ref()
                .is_none_or(|(k, _)| *k != sel.cell_targets)
            {
                self.multi_conf = confs.first().map(|(c, _)| (sel.cell_targets.clone(), *c));
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(tw(W::BulkConf)).on_hover_text(&tip);
                ui.label(egui::RichText::new(&shown).monospace())
                    .on_hover_text(&tip);
            });
            if let Some((_, c)) = self.multi_conf.as_mut() {
                ui.horizontal(|ui| {
                    for (v, label) in c.iter_mut().zip(["cf1", "cf4", "cf6", "cfx"]) {
                        ui.label(egui::RichText::new(label).small());
                        ui.add(super::kit::num(v).range(-8..=8));
                    }
                    if ui
                        .button(tw(W::BulkConfApply))
                        .on_hover_text(tw(W::BulkConfApplyTip))
                        .clicked()
                    {
                        call = Some(
                            crate::api::Call::new("target.conf")
                                .with("targets", &list)
                                .with("conf", format!("{},{},{},{}", c[0], c[1], c[2], c[3])),
                        );
                    }
                });
            }
        }
        if let Some(c) = call {
            let _ = self.run_call_maybe_background(&c);
            self.after_change();
        }
    }

    /// Several paths (or backup routines): which they are, called from
    /// main, reverse, simulate, move, delete.
    #[allow(clippy::too_many_lines)]
    fn multi_paths_section(&mut self, ui: &mut egui::Ui, sel: &SelectionSet) {
        let state = &self.automation.state;
        let mut names: Vec<String> = sel
            .paths
            .iter()
            .filter_map(|p| state.program.paths.get(*p).map(|x| x.name.clone()))
            .collect();
        if let Some(cell) = state.cell.as_ref() {
            names.extend(
                sel.cell_routines
                    .iter()
                    .filter_map(|r| cell.build.routines.get(*r).map(|x| x.name.clone())),
            );
        }
        let n = names.len();
        ui.strong(fill(tw(W::MultiPathsTitle), &[&n]));
        ui.label(egui::RichText::new(names.join(", ")).small().monospace());
        let in_main = sel
            .paths
            .iter()
            .filter(|p| state.program.paths.get(**p).is_some_and(|x| x.in_main))
            .count();
        let mut set_main: Option<bool> = None;
        let mut reverse = false;
        let mut simulate = false;
        let mut delete = false;
        let mut move_win = false;
        let mut duplicate = false;
        let mut repeat = false;
        if !sel.paths.is_empty() {
            let mut all = in_main == sel.paths.len();
            let mixed = in_main > 0 && !all;
            if ui
                .add(egui::Checkbox::new(&mut all, tw(W::CalledFromMain)).indeterminate(mixed))
                .on_hover_text(fill(tw(W::MultiMainTip), &[&in_main, &sel.paths.len()]))
                .clicked()
            {
                set_main = Some(all);
            }
        }
        ui.horizontal_wrapped(|ui| {
            if super::kit::primary(ui, tw(W::MoveWinOpen), true)
                .on_hover_text(tw(W::MoveWinOpenTip))
                .clicked()
            {
                move_win = true;
            }
            if ui.button(tw(W::MultiReverseEach)).clicked() {
                reverse = true;
            }
            if ui
                .add_enabled(n == 1, egui::Button::new(tw(W::SimulatePath)))
                .on_disabled_hover_text(tw(W::MultiSimulateOne))
                .clicked()
            {
                simulate = true;
            }
            if ui.button(tw(W::MenuDuplicatePath)).clicked() {
                duplicate = true;
            }
            if ui
                .add_enabled(n == 1, egui::Button::new(tw(W::PatternMenu)))
                .clicked()
            {
                repeat = true;
            }
            if ui.button(tw(W::MultiDeletePaths)).clicked() {
                delete = true;
            }
        });
        if move_win {
            self.open_move_window();
        }
        // Through the engine: one command each (shown in the Command line).
        let list = names.join(",");
        let mut calls: Vec<crate::api::Call> = Vec::new();
        if let Some(on) = set_main {
            calls.push(
                crate::api::Call::new("path.main")
                    .with("paths", &list)
                    .with("on", on),
            );
        }
        if reverse {
            calls.push(crate::api::Call::new("path.reverse").with("paths", &list));
        }
        if delete {
            calls.push(crate::api::Call::new("path.delete").with("paths", &list));
            self.clear_all_selection();
            self.work.selected_path = 0;
        }
        if !calls.is_empty() {
            self.run_calls(calls);
            self.after_change();
        }
        if duplicate {
            self.dup_ask = Some(names.clone());
        }
        if repeat {
            let index = sel.paths.first().or(sel.cell_routines.first()).copied();
            self.open_pattern_for(index);
        }
        if simulate {
            if let Some(&p) = sel.paths.first() {
                self.run_path_simulation(p);
            } else if let Some(&r) = sel.cell_routines.first() {
                self.apply_path_op(super::cell::PathOp::Simulate(r));
            }
        }
    }

    /// Speed, zone and type of many moves at once: each list shows the
    /// value they share (or that they differ), and choosing one applies it
    /// to all of them at once (one undo step each side).
    #[allow(clippy::too_many_lines)]
    fn multi_moves_section(
        &mut self,
        ui: &mut egui::Ui,
        station: &[(usize, usize)],
        backup: &[usize],
    ) {
        use crate::program::MoveKind;
        let state = &self.automation.state;
        // What they use now: (value, count), most used first.
        let mut speeds: Vec<(String, usize)> = Vec::new();
        let mut zones: Vec<(String, usize)> = Vec::new();
        let mut kinds: Vec<(&'static str, usize)> = Vec::new();
        fn count<T: PartialEq>(list: &mut Vec<(T, usize)>, v: T) {
            match list.iter_mut().find(|(x, _)| *x == v) {
                Some((_, n)) => *n += 1,
                None => list.push((v, 1)),
            }
        }
        for &(p, r) in station {
            if let Some(row) = state.program.paths.get(p).and_then(|x| x.rows.get(r)) {
                count(&mut speeds, row.speed.clone());
                count(&mut zones, row.zone.clone());
                count(
                    &mut kinds,
                    match row.kind {
                        MoveKind::Joint => "MoveJ",
                        MoveKind::Linear => "MoveL",
                        MoveKind::Circular { .. } => "MoveC",
                    },
                );
            }
        }
        let mut own_speeds: Vec<String> = state.program.speeds.keys().cloned().collect();
        let mut own_zones: Vec<String> = Vec::new();
        if let Some(cell) = state.cell.as_ref() {
            own_speeds.extend(cell.declared_data_names("speeddata"));
            own_zones.extend(cell.declared_data_names("zonedata"));
            for &m in backup {
                if let Some(mv) = cell.build.moves.get(m) {
                    count(&mut speeds, mv.speed.clone());
                    count(&mut zones, mv.zone.clone());
                    count(
                        &mut kinds,
                        match mv.kind {
                            program_ir::ir::MotionKind::Joint => "MoveJ",
                            program_ir::ir::MotionKind::JointAbsolute => "MoveAbsJ",
                            program_ir::ir::MotionKind::Linear => "MoveL",
                            program_ir::ir::MotionKind::Circular => "MoveC",
                        },
                    );
                }
            }
        }
        // The most used value first.
        for list in [&mut speeds, &mut zones] {
            list.sort_by_key(|e| std::cmp::Reverse(e.1));
        }
        kinds.sort_by_key(|e| std::cmp::Reverse(e.1));
        let n = station.len() + backup.len();
        ui.strong(fill(tw(W::BulkMovesTitleN), &[&n]));
        let shown = |list: &[(String, usize)]| match list {
            [(v, _)] => v.clone(),
            _ => tw(W::Mixed).to_owned(),
        };
        let now = |list: &[(String, usize)]| {
            list.iter()
                .map(|(v, k)| format!("{v} ×{k}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let (speed_now, zone_now) = (shown(&speeds), shown(&zones));
        let (speed_tip, zone_tip) = (now(&speeds), now(&zones));
        let kind_tip = kinds
            .iter()
            .map(|(v, k)| format!("{v} ×{k}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut set_speed: Option<String> = None;
        let mut set_zone: Option<String> = None;
        let mut set_kind: Option<MoveKind> = None;
        egui::Grid::new("multi_moves_grid")
            .num_columns(2)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                ui.label(tw(W::BulkSpeed));
                egui::ComboBox::from_id_salt("multi_mv_speed")
                    .selected_text(&speed_now)
                    .width(120.0)
                    .show_ui(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(300.0)
                            .show(ui, |ui| {
                                for s in own_speeds
                                    .iter()
                                    .map(String::as_str)
                                    .chain(crate::program::SPEEDS)
                                {
                                    if ui.selectable_label(speed_now == s, s).clicked() {
                                        set_speed = Some(s.to_owned());
                                    }
                                }
                            });
                    })
                    .response
                    .on_hover_text(&speed_tip);
                ui.end_row();
                ui.label(tw(W::BulkZone));
                egui::ComboBox::from_id_salt("multi_mv_zone")
                    .selected_text(&zone_now)
                    .width(120.0)
                    .show_ui(ui, |ui| {
                        for z in own_zones
                            .iter()
                            .map(String::as_str)
                            .chain(crate::program::ZONES)
                        {
                            if ui.selectable_label(zone_now == z, z).clicked() {
                                set_zone = Some(z.to_owned());
                            }
                        }
                    })
                    .response
                    .on_hover_text(&zone_tip);
                ui.end_row();
                ui.label(tw(W::BulkKind));
                ui.horizontal(|ui| {
                    let only = |w: &str| kinds.len() == 1 && kinds[0].0 == w;
                    for (kind, word) in [(MoveKind::Joint, "MoveJ"), (MoveKind::Linear, "MoveL")] {
                        if ui
                            .add(egui::Button::selectable(only(word), word))
                            .on_hover_text(&kind_tip)
                            .clicked()
                        {
                            set_kind = Some(kind);
                        }
                    }
                });
                ui.end_row();
            });
        ui.label(egui::RichText::new(tw(W::BulkMovesHint)).small().weak());
        if set_speed.is_none() && set_zone.is_none() && set_kind.is_none() {
            return;
        }
        // One command of the engine for all of them (shown in the Command
        // line; a backup's in the background when it is large).
        let state = &self.automation.state;
        let mut refs: Vec<String> = station
            .iter()
            .filter(|(p, r)| {
                // A MoveC keeps its circle point: only MoveJ and MoveL turn.
                set_kind.is_none()
                    || state
                        .program
                        .paths
                        .get(*p)
                        .and_then(|x| x.rows.get(*r))
                        .is_some_and(|row| !matches!(row.kind, MoveKind::Circular { .. }))
            })
            .filter_map(|&(p, r)| {
                state
                    .program
                    .paths
                    .get(p)
                    .map(|x| format!("{}:{}", x.name, r + 1))
            })
            .collect();
        if let Some(cell) = state.cell.as_ref() {
            refs.extend(backup.iter().filter_map(|&m| {
                let r = cell.build.routines.get(cell.build.moves.get(m)?.routine)?;
                Some(format!("{}:{}", r.name, m.checked_sub(r.moves.start)? + 1))
            }));
        }
        if refs.is_empty() {
            return;
        }
        let call = crate::api::Call::new("moves.set")
            .with("moves", refs.join(","))
            .with_opt("speed", set_speed)
            .with_opt("zone", set_zone)
            .with_opt(
                "kind",
                set_kind.map(|k| {
                    if matches!(k, MoveKind::Joint) {
                        "j"
                    } else {
                        "l"
                    }
                }),
            );
        let _ = self.run_call_maybe_background(&call);
        self.after_change();
    }
}

/// Find the position of move row `row_idx` inside `path.order()`.
fn step_pos_of_row(
    state: &crate::state::AppState,
    path_idx: usize,
    row_idx: usize,
) -> Option<usize> {
    let path = state.program.paths.get(path_idx)?;
    path.order()
        .iter()
        .position(|s| matches!(s, crate::program::StepRef::Move(k) if *k == row_idx))
}
