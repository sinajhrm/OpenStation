//! The Rename window (F2 with several selected, Edit ▸ Rename…, every
//! right-click menu's Rename… and Rename targets…): one name, or many from
//! a template — a counter (`{n}`, `{n:3}`), the name now (`{name}`, its
//! digits `{num}`), the path (`{path}`), the work object (`{wobj}`), text
//! before and after, find and replace — and the targets of the paths named
//! with them, numbered again in each path. A preview shows every old and
//! new name with what is wrong before anything changes; Rename runs the
//! engine's `rename` command (one undo step; a backup: one edit, one
//! build), so the window and the Command line do the same.

use super::shell::fill;
use super::{Focus, OpenStationApp};
use crate::api::Call;
use crate::i18n::{WorkText as W, tw};
use crate::rename::{Plan, TOKENS};
use crate::selection::SelKey;
use eframe::egui;
use std::collections::HashSet;
use std::sync::Arc;

/// The window's state.
#[derive(Debug, Clone)]
pub(super) struct RenameAsk {
    /// What is renamed: names and move references (`Path:3`), in order.
    pub refs: Vec<String>,
    /// How many things they name, and how many of them are paths.
    pub count: usize,
    pub paths: usize,
    /// The first names, to say what it is.
    pub first: Vec<String>,
    /// Rename the things themselves (off: only their targets).
    pub items_too: bool,
    pub template: String,
    pub prefix: String,
    pub suffix: String,
    pub find: String,
    pub replace: String,
    pub match_case: bool,
    pub start: i64,
    pub step: i64,
    pub digits: usize,
    /// Rename the paths' targets too.
    pub targets_too: bool,
    pub t_template: String,
    pub t_start: i64,
    pub t_step: i64,
    pub t_digits: usize,
    pub each: bool,
    /// The name field still has to take the keyboard.
    pub focus: bool,
    /// The last preview: what it was for, and the plan.
    cache: Option<(String, u64, Result<Plan, String>)>,
    /// The names in use (gathered once per state of the program).
    taken: Option<(u64, Arc<HashSet<String>>)>,
}

impl RenameAsk {
    fn new(refs: Vec<String>, count: usize, paths: usize, first: Vec<String>) -> Self {
        Self {
            refs,
            count,
            paths,
            first,
            items_too: true,
            template: "{name}".to_owned(),
            prefix: String::new(),
            suffix: String::new(),
            find: String::new(),
            replace: String::new(),
            match_case: false,
            start: 1,
            step: 1,
            digits: 0,
            targets_too: false,
            t_template: "{path}_{n}".to_owned(),
            t_start: 10,
            t_step: 10,
            t_digits: 0,
            each: true,
            focus: true,
            cache: None,
            taken: None,
        }
    }

    /// The engine command this window runs.
    pub(super) fn call(&self) -> Call {
        let mut c = Call::new("rename").with("name", self.refs.join(","));
        if self.items_too {
            c = c.with("template", &self.template);
            for (k, v) in [
                ("prefix", &self.prefix),
                ("suffix", &self.suffix),
                ("find", &self.find),
            ] {
                if !v.is_empty() {
                    c = c.with(k, v);
                }
            }
            if !self.find.is_empty() {
                c = c.with("replace", &self.replace);
                if self.match_case {
                    c = c.with("case", true);
                }
            }
            if counts(&self.template) {
                c = c.with("start", self.start).with("step", self.step);
                if self.digits > 0 {
                    c = c.with("digits", self.digits);
                }
            }
        }
        if self.targets_too && self.paths > 0 {
            c = c
                .with("targets", &self.t_template)
                .with("tstart", self.t_start)
                .with("tstep", self.t_step);
            if self.t_digits > 0 {
                c = c.with("tdigits", self.t_digits);
            }
            if !self.each {
                c = c.with("each", false);
            }
        }
        c
    }
}

/// A template with a counter.
fn counts(template: &str) -> bool {
    crate::rename::Pattern::numbered(template, 1, 1).counts()
}

/// Ready-made templates: (template, start, step).
const PRESETS: [(&str, i64, i64); 6] = [
    ("{name}", 1, 1),
    ("{path}_{n}", 10, 10),
    ("Target_{n}", 10, 10),
    ("p{num}", 1, 1),
    ("p{n}", 10, 10),
    ("Path_{n:2}", 1, 1),
];

impl OpenStationApp {
    /// Ask how to rename what `refs` name (names, `Path:3` moves).
    pub(super) fn ask_rename(&mut self, refs: Vec<String>) {
        let state = &self.automation.state;
        let list = refs.join(",");
        let items = match crate::api::rename_items(state, &list) {
            Ok(items) => items,
            Err(e) => {
                self.status = e.message;
                return;
            }
        };
        if items.is_empty() {
            self.status = tw(W::RenamePickOne).to_owned();
            return;
        }
        let paths = items
            .iter()
            .filter(|r| {
                matches!(r.thing, crate::rename::Thing::Path(_))
                    || matches!(&r.thing, crate::rename::Thing::Backup(k, _) if k == "routine")
            })
            .count();
        let first: Vec<String> = items.iter().take(4).map(|r| r.name.clone()).collect();
        let mut ask = RenameAsk::new(refs, items.len(), paths, first);
        if let [one] = items.as_slice() {
            // One thing: its name to type over.
            ask.template.clone_from(&one.name);
        }
        self.rename_ask = Some(ask);
    }

    /// Ask how to rename the targets of these paths (or routines).
    pub(super) fn ask_rename_targets(&mut self, paths: Vec<String>) {
        self.ask_rename(paths);
        if let Some(ask) = self.rename_ask.as_mut() {
            ask.items_too = false;
            ask.template = "{name}".to_owned();
            ask.targets_too = ask.paths > 0;
        }
    }

    /// Rename everything selected (F2 with several, or with one whose row
    /// is not on screen), numbered in the order the trees show them.
    pub(super) fn ask_rename_selection(&mut self) {
        let state = &self.automation.state;
        if let (Some(f), Some(cell)) = (self.cell_ui.picked_frame(), state.cell.as_ref())
            && state.selection.is_empty()
            && let Some(frame) = cell.build.frames.get(f)
        {
            let name = frame.name.clone();
            self.ask_rename(vec![name]);
            return;
        }
        let mut keys = state.selection.keys();
        if keys.is_empty()
            && let Focus::Target(id) = self.focus
        {
            keys.push(SelKey::Target(id));
        }
        // The trees' order (what is not shown goes last).
        let order = &self.tree_rows_prev;
        keys.sort_by_key(|k| order.iter().position(|r| r == k).unwrap_or(usize::MAX));
        let refs: Vec<String> = keys.iter().filter_map(|k| key_ref(state, *k)).collect();
        if refs.is_empty() {
            self.status = tw(W::RenamePickOne).to_owned();
            return;
        }
        self.ask_rename(refs);
    }

    /// F2 (and Edit ▸ Rename…).
    pub(super) fn ask_rename_focus(&mut self) {
        let ctx = self.egui.clone();
        self.rename_key(&ctx);
    }

    /// The window, while open.
    #[allow(clippy::too_many_lines)]
    pub(super) fn rename_window(&mut self, ctx: &egui::Context) {
        let Some(mut ask) = self.rename_ask.take() else {
            return;
        };
        // The preview, again only when something it depends on changed.
        let state = &self.automation.state;
        let revision = state.journal.undo_len() as u64
            ^ state
                .cell
                .as_ref()
                .map_or(0, |c| c.revision().rotate_left(17));
        let taken = match &ask.taken {
            Some((r, t)) if *r == revision => Arc::clone(t),
            _ => {
                let t = Arc::new(state.names_taken());
                ask.taken = Some((revision, Arc::clone(&t)));
                t
            }
        };
        let call = ask.call();
        let text = call.to_text();
        let fresh = ask
            .cache
            .as_ref()
            .is_some_and(|(t, r, _)| *t == text && *r == revision);
        if !fresh {
            let plan =
                crate::api::rename_preview(state, &call, Some(&taken)).map_err(|e| e.message);
            ask.cache = Some((text, revision, plan));
        }
        let plan = ask.cache.as_ref().map(|(_, _, p)| p.clone());
        let (changed, problems) = match &plan {
            Some(Ok(p)) => (p.changed(), p.problems()),
            _ => (0, 0),
        };
        let ready = changed > 0 && problems == 0;

        let mut open = true;
        let mut go = false;
        let mut cancel = false;
        let title = if ask.count == 1 {
            fill(
                tw(W::RenameTitle),
                &[&ask.first.first().map_or("", String::as_str)],
            )
        } else {
            fill(tw(W::RenameManyTitle), &[&ask.count])
        };
        egui::Window::new(title)
            .id(egui::Id::unique("rename_window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(520.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                // What is renamed (the title names one thing).
                if ask.count > 1 {
                    let mut what = ask.first.join(", ");
                    if ask.count > ask.first.len() {
                        what.push_str(&fill(
                            tw(W::RenameAndMore),
                            &[&(ask.count - ask.first.len())],
                        ));
                    }
                    ui.label(egui::RichText::new(what).small().weak());
                }
                if ask.paths > 0 {
                    ui.checkbox(
                        &mut ask.items_too,
                        match (ask.count, ask.count == ask.paths) {
                            (1, _) => tw(W::RenamePathItself).to_owned(),
                            (_, true) => fill(tw(W::RenamePathsThemselves), &[&ask.paths]),
                            _ => fill(tw(W::RenameThemselves), &[&ask.count]),
                        },
                    );
                }
                ui.add_enabled_ui(ask.items_too, |ui| {
                    super::kit::card(ui, tw(W::RenameNewNames), |ui| {
                        let field = name_row(ui, "rename_template", &mut ask.template, true);
                        if ask.focus {
                            field.request_focus();
                            ask.focus = false;
                        }
                        if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            go = true;
                        }
                        if counts(&ask.template) {
                            counter_row(
                                ui,
                                "rename_n",
                                &mut ask.start,
                                &mut ask.step,
                                &mut ask.digits,
                            );
                        }
                        ui.horizontal(|ui| {
                            ui.label(tw(W::RenamePrefix));
                            ui.add(egui::TextEdit::singleline(&mut ask.prefix).desired_width(90.0));
                            ui.label(tw(W::RenameSuffix));
                            ui.add(egui::TextEdit::singleline(&mut ask.suffix).desired_width(90.0));
                        });
                        ui.horizontal(|ui| {
                            ui.label(tw(W::RenameFind));
                            ui.add(egui::TextEdit::singleline(&mut ask.find).desired_width(90.0));
                            ui.label(tw(W::RenameReplace));
                            ui.add(
                                egui::TextEdit::singleline(&mut ask.replace).desired_width(90.0),
                            );
                            ui.checkbox(&mut ask.match_case, tw(W::RenameMatchCase));
                        });
                    });
                });
                if ask.paths > 0 {
                    ui.add_space(2.0);
                    ui.checkbox(
                        &mut ask.targets_too,
                        if ask.paths == 1 {
                            tw(W::RenameItsTargets).to_owned()
                        } else {
                            fill(tw(W::RenameTargetsToo), &[&ask.paths])
                        },
                    )
                    .on_hover_text(tw(W::RenameTargetsTip));
                    if ask.targets_too {
                        super::kit::card(ui, tw(W::RenameTheirTargets), |ui| {
                            let f = name_row(ui, "rename_t_template", &mut ask.t_template, false);
                            if f.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                go = true;
                            }
                            if counts(&ask.t_template) {
                                counter_row(
                                    ui,
                                    "rename_t",
                                    &mut ask.t_start,
                                    &mut ask.t_step,
                                    &mut ask.t_digits,
                                );
                            }
                            ui.checkbox(&mut ask.each, tw(W::RenameEach));
                        });
                    }
                }
                ui.add_space(4.0);
                // Preview.
                match &plan {
                    Some(Ok(p)) => preview(ui, p),
                    Some(Err(e)) => {
                        ui.colored_label(ui.visuals().error_fg_color, e);
                    }
                    None => {}
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let label = if changed > 1 {
                        fill(tw(W::RenameGoMany), &[&changed])
                    } else {
                        tw(W::RenameGo).to_owned()
                    };
                    if super::kit::primary(ui, &label, ready).clicked() {
                        go = true;
                    }
                    if ui.button(tw(W::DupCancel)).clicked() {
                        cancel = true;
                    }
                    ui.label(egui::RichText::new(tw(W::RenameHint)).small().weak());
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancel = true;
        }
        if go && ready {
            self.rename_go(&ask);
        } else if open && !cancel {
            self.rename_ask = Some(ask);
        }
    }

    /// What the Rename window's Rename button does: its `rename` command.
    pub(super) fn rename_go(&mut self, ask: &RenameAsk) {
        self.run_calls(vec![ask.call()]);
        self.after_change();
    }
}

/// The name template's field with its token and preset menus.
fn name_row(ui: &mut egui::Ui, id: &str, text: &mut String, presets: bool) -> egui::Response {
    ui.horizontal(|ui| {
        ui.label(tw(W::RenameTemplate));
        let field = ui.add(
            egui::TextEdit::singleline(text)
                .id(egui::Id::unique(id))
                .desired_width(200.0)
                .font(egui::TextStyle::Monospace),
        );
        field.clone().on_hover_text(tw(W::RenameTokensTip));
        ui.menu_button(tw(W::RenameTokens), |ui| {
            for t in TOKENS {
                if ui
                    .button(egui::RichText::new(t).monospace())
                    .on_hover_text(token_help(t))
                    .clicked()
                {
                    text.push_str(t);
                    ui.close();
                }
            }
        });
        if presets {
            ui.menu_button(tw(W::RenamePresets), |ui| {
                for (p, _, _) in PRESETS {
                    if ui.button(egui::RichText::new(p).monospace()).clicked() {
                        *text = p.to_owned();
                        ui.close();
                    }
                }
            });
        }
        field
    })
    .inner
}

fn token_help(t: &str) -> &'static str {
    match t {
        "{name}" => tw(W::RenameTokName),
        "{num}" => tw(W::RenameTokNum),
        "{n}" => tw(W::RenameTokN),
        "{n:3}" => tw(W::RenameTokN3),
        "{path}" => tw(W::RenameTokPath),
        _ => tw(W::RenameTokWobj),
    }
}

/// From, by and digits of a counter.
fn counter_row(ui: &mut egui::Ui, id: &str, start: &mut i64, step: &mut i64, digits: &mut usize) {
    ui.push_id(id, |ui| {
        ui.horizontal(|ui| {
            ui.label(tw(W::RenameFrom));
            ui.add(super::kit::num(start).speed(1.0));
            ui.label(tw(W::RenameBy));
            ui.add(super::kit::num(step).speed(1.0));
            ui.label(tw(W::RenameDigits));
            ui.add(super::kit::num(digits).range(0..=6));
        });
    });
}

/// Every old and new name, what is wrong, and the count: a compact
/// table (now · new · why), as tall as the window has room for.
fn preview(ui: &mut egui::Ui, p: &Plan) {
    const ROW_H: f32 = 19.0;
    let weak = ui.visuals().weak_text_color();
    let bad = ui.visuals().error_fg_color;
    let strong = ui.visuals().strong_text_color();
    let text = ui.visuals().text_color();
    let mono = egui::FontId::monospace(12.5);
    let small = egui::FontId::proportional(11.5);
    // Columns: the name now, the new name, a note or the problem.
    let cols = |rect: egui::Rect| {
        let w = rect.width();
        (rect.left(), rect.left() + w * 0.36, rect.left() + w * 0.70)
    };
    let cell = |painter: &egui::Painter,
                x: f32,
                right: f32,
                y: f32,
                s: &str,
                font: egui::FontId,
                color: egui::Color32| {
        let mut job = egui::text::LayoutJob::simple_singleline(s.to_owned(), font, color);
        job.wrap.max_width = (right - x - 6.0).max(10.0);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let g = painter.layout_job(job);
        painter.galley(egui::pos2(x, y - g.size().y * 0.5), g, color);
    };
    // Headings.
    let (head, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), ROW_H),
        egui::Sense::hover(),
    );
    let (c0, c1, c2) = cols(head);
    let painter = ui.painter();
    cell(
        painter,
        c0,
        c1,
        head.center().y,
        tw(W::RenameColNow),
        small.clone(),
        weak,
    );
    cell(
        painter,
        c1,
        c2,
        head.center().y,
        tw(W::RenameColNew),
        small.clone(),
        weak,
    );
    // As tall as the window has room for (the summary and buttons below).
    let room = (ui.available_height() - 64.0).clamp(ROW_H * 4.0, 300.0);
    egui::ScrollArea::vertical()
        .id_salt("rename_preview")
        .max_height(room)
        .auto_shrink([false, true])
        .show_rows(ui, ROW_H, p.rows.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (k, r) in p
                .rows
                .get(range.clone())
                .unwrap_or_default()
                .iter()
                .enumerate()
            {
                let (rect, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), ROW_H),
                    egui::Sense::hover(),
                );
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let painter = ui.painter();
                if (range.start + k) % 2 == 1 {
                    painter.rect_filled(rect, 2.0, ui.visuals().faint_bg_color);
                }
                let (c0, c1, c2) = cols(rect);
                let y = rect.center().y;
                let same = r.new == r.old;
                let indent = if r.sub { 14.0 } else { 4.0 };
                cell(
                    painter,
                    c0 + indent,
                    c1,
                    y,
                    &r.old,
                    mono.clone(),
                    if same { weak } else { text },
                );
                // An arrow between the names.
                painter.arrow(
                    egui::pos2(c1 - 18.0, y),
                    egui::vec2(11.0, 0.0),
                    egui::Stroke::new(1.2, weak),
                );
                let new_color = if r.problem.is_some() {
                    bad
                } else if same {
                    weak
                } else {
                    strong
                };
                cell(painter, c1, c2, y, &r.new, mono.clone(), new_color);
                let (why, color) = match (&r.problem, &r.note) {
                    (Some(p), _) => (p.as_str(), bad),
                    (None, Some(n)) => (n.as_str(), weak),
                    (None, None) => ("", weak),
                };
                if !why.is_empty() {
                    cell(painter, c2, rect.right(), y, why, small.clone(), color);
                }
            }
        });
    let summary = fill(
        tw(W::RenameSummary),
        &[&p.changed(), &p.unchanged(), &p.problems()],
    );
    ui.label(
        egui::RichText::new(summary)
            .small()
            .color(if p.problems() > 0 { bad } else { weak }),
    );
}

/// What the engine calls a selected thing (`Path:3` for a move).
fn key_ref(state: &crate::state::AppState, key: SelKey) -> Option<String> {
    match key {
        SelKey::Path(i) => state.program.paths.get(i).map(|p| p.name.clone()),
        SelKey::Move(i, k) => state
            .program
            .paths
            .get(i)
            .map(|p| format!("{}:{}", p.name, k + 1)),
        SelKey::Target(id) => state
            .station
            .targets()
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.name.clone()),
        SelKey::Object(id) => state.station.object(id).map(|o| o.name.clone()),
        SelKey::CellRoutine(r) => state
            .cell
            .as_ref()
            .and_then(|c| c.build.routines.get(r).map(|x| x.name.clone())),
        SelKey::CellTarget(t) => state
            .cell
            .as_ref()
            .and_then(|c| c.build.targets.get(t).map(|x| x.name.clone())),
        SelKey::CellMove(m) => {
            let cell = state.cell.as_ref()?;
            let mv = cell.build.moves.get(m)?;
            let r = cell.build.routines.get(mv.routine)?;
            Some(format!("{}:{}", r.name, m.checked_sub(r.moves.start)? + 1))
        }
    }
}
