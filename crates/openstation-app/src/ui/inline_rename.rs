//! Renaming in place in the trees, the way file lists do it (Windows
//! Explorer: a click on the name of the one selected row, then a moment
//! with no second click, opens the name for typing):
//! - a slow second click on a selected row's name, or F2, turns the name
//!   into a field with all of it selected;
//! - Enter or a click elsewhere renames (through the engine's `rename`,
//!   one undo step), Esc leaves it as it was;
//! - Tab renames and goes on to the next row of the same kind (Shift+Tab:
//!   the one before), so a path's moves or a work object's targets are
//!   renamed one after another without the mouse;
//! - what is wrong with the name (not a RAPID name, taken, a RAPID word)
//!   shows under the field while typing, and Enter waits for a good one.
//!
//! A double-click (open, fit) never starts it: the slow click waits the
//! double-click time and any other press in between cancels it.
//!
//! The trees call [`row`] after drawing each renamable row; the window
//! runs [`OpenStationApp::inline_rename_tick`] at the start of each frame,
//! before the keyboard shortcuts.

use super::OpenStationApp;
use crate::api::Call;
use crate::i18n::{WorkText as W, tw};
use crate::rename::{Item, Rules, Thing, name_problem};
use crate::selection::SelKey;
use eframe::egui;
use std::collections::HashSet;
use std::sync::Arc;

/// A tree row that can be renamed in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum RowKey {
    /// A selectable row (a path, move, target, object, a backup's
    /// routine, move or target).
    Sel(SelKey),
    /// A backup's work object row (by its index in the frames).
    CellFrame(usize),
}

impl RowKey {
    /// Rows of one kind: Tab goes from one to the next.
    fn class(self) -> u8 {
        match self {
            Self::Sel(SelKey::Path(_) | SelKey::CellRoutine(_)) => 0,
            Self::Sel(SelKey::Move(..) | SelKey::CellMove(_)) => 1,
            Self::Sel(SelKey::Target(_) | SelKey::CellTarget(_)) => 2,
            Self::Sel(SelKey::Object(_)) | Self::CellFrame(_) => 3,
        }
    }
}

/// Where the name starts on a node row (after the triangle and the icon).
pub(super) const NODE_TEXT_X: f32 = super::tree::TWISTY_W + 2.0 + 18.0;
/// Where the name starts on a leaf row (after the icon).
pub(super) const LEAF_TEXT_X: f32 = 6.0 + 18.0;

/// A click that becomes a rename unless another press follows soon.
#[derive(Debug, Clone)]
struct Pending {
    key: RowKey,
    row: egui::Id,
    at: f64,
}

/// A name being typed.
#[derive(Debug, Clone)]
struct Edit {
    key: RowKey,
    /// The row it is drawn on (the first one drawn when it came from F2
    /// or Tab).
    row: Option<egui::Id>,
    old: String,
    text: String,
    rules: Rules,
    taken: Arc<HashSet<String>>,
    problem: Option<String>,
    /// The field still has to take the keyboard and select everything.
    focus: bool,
    /// Frames it was not drawn (its row scrolled away or folded).
    missed: u8,
    drawn: bool,
    /// The field had the keyboard last frame.
    had: bool,
}

/// What the field asked for.
#[derive(Debug, Clone)]
enum Event {
    /// Rename `old` to `new`; then go on to the next row (`Some(false)`)
    /// or the one before (`Some(true)`).
    Commit {
        key: RowKey,
        old: String,
        new: String,
        next: Option<bool>,
    },
    /// Go on without renaming (the name did not change or cannot be).
    Next { key: RowKey, back: bool },
    /// Done, nothing renamed.
    Close,
}

/// The shared state (egui's frame data: the trees draw deep inside other
/// borrows of the window).
#[derive(Debug, Clone, Default)]
struct Inline {
    /// The rows that stand for the one selected thing.
    sole: Vec<RowKey>,
    pending: Option<Pending>,
    edit: Option<Edit>,
    events: Vec<Event>,
    /// Renamable rows drawn this frame and the last, in order.
    rows: Vec<RowKey>,
    rows_prev: Vec<RowKey>,
}

fn state_id() -> egui::Id {
    egui::Id::unique("openstation_inline_rename")
}

fn with<R>(ctx: &egui::Context, f: impl FnOnce(&mut Inline) -> R) -> R {
    ctx.data_mut(|d| f(d.get_temp_mut_or_default::<Inline>(state_id())))
}

/// After a tree drew a renamable row: the field over its name while it is
/// being renamed, or a slow click on its name noted. `text_x`: where its
/// name starts ([`NODE_TEXT_X`], [`LEAF_TEXT_X`]).
pub(super) fn row(ui: &mut egui::Ui, resp: &egui::Response, key: RowKey, text_x: f32) {
    let ctx = ui.ctx().clone();
    let (sole, edit) = with(&ctx, |s| {
        if !s.rows.contains(&key) {
            s.rows.push(key);
        }
        let mine = s
            .edit
            .as_ref()
            .is_some_and(|e| e.key == key && e.row.is_none_or(|r| r == resp.id) && !e.drawn);
        (
            s.sole.contains(&key),
            if mine { s.edit.take() } else { None },
        )
    });
    if let Some(mut e) = edit {
        e.row = Some(resp.id);
        e.drawn = true;
        e.missed = 0;
        let event = field(ui, resp, text_x, &mut e);
        with(&ctx, |s| {
            match event {
                Some(ev) => s.events.push(ev),
                None => s.edit = Some(e),
            }
            s.pending = None;
        });
        return;
    }
    if !sole || !resp.clicked() || resp.double_clicked() || resp.triple_clicked() {
        return;
    }
    let plain = ui.input(|i| i.modifiers.is_none());
    let on_name = resp
        .interact_pointer_pos()
        .is_some_and(|p| p.x >= resp.rect.left() + text_x - 2.0);
    if plain && on_name {
        let at = ui.input(|i| i.time);
        with(&ctx, |s| {
            s.pending = Some(Pending {
                key,
                row: resp.id,
                at,
            });
        });
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(delay(&ctx) + 0.02));
    }
}

/// How long a slow click waits: the double-click time.
fn delay(ctx: &egui::Context) -> f64 {
    ctx.options(|o| o.input_options.max_double_click_delay)
        .max(0.25)
}

/// The field over the row's name. Returns what it asks for when it is
/// done.
fn field(ui: &mut egui::Ui, resp: &egui::Response, text_x: f32, e: &mut Edit) -> Option<Event> {
    let rect = egui::Rect::from_min_max(
        egui::pos2(resp.rect.left() + text_x - 3.0, resp.rect.top() + 1.0),
        egui::pos2(resp.rect.right() - 3.0, resp.rect.bottom() - 1.0),
    );
    let id = resp.id.with("inline_rename_field");
    let visuals = ui.visuals().clone();
    ui.painter()
        .rect_filled(rect, 3.0, visuals.extreme_bg_color);
    // A child over the label: the tree's own layout does not move.
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    // The margin goes in the frame (`TextEdit::margin` is not used once a
    // frame is given): the typed text starts where the label's did.
    let out = egui::TextEdit::singleline(&mut e.text)
        .id(id)
        .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(3, 1)))
        .desired_width(rect.width() - 6.0)
        .lock_focus(true)
        .show(&mut child);
    let color = if e.problem.is_some() {
        visuals.error_fg_color
    } else {
        visuals.selection.stroke.color
    };
    ui.painter().rect_stroke(
        rect,
        3.0,
        egui::Stroke::new(1.5, color),
        egui::StrokeKind::Inside,
    );
    let field = &out.response;
    // Focus by the field's id (a response's own focus also needs the OS
    // window to have the keyboard: the field must not end when it does
    // not).
    let has = ui.memory(|m| m.has_focus(id));
    let lost = e.had && !has;
    e.had = has;
    if e.focus {
        e.focus = false;
        ui.memory_mut(|m| m.request_focus(id));
        field.scroll_to_me(None);
        let mut st = out.state.clone();
        st.cursor
            .set_char_range(Some(egui::text::CCursorRange::select_all_str(&e.text)));
        st.store(ui.ctx(), id);
        return None;
    }
    if field.changed() {
        e.problem = problem(e);
    }
    if let Some(p) = &e.problem {
        tip(ui.ctx(), id, rect, p);
    }
    let (enter, tab, back) = ui.input(|i| {
        (
            i.key_pressed(egui::Key::Enter),
            i.key_pressed(egui::Key::Tab),
            i.modifiers.shift,
        )
    });
    if tab && (has || lost) {
        ui.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, egui::Key::Tab);
            i.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab);
        });
        return finish(e, Some(back));
    }
    if lost {
        if enter {
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            if e.problem.is_some() {
                // Enter waits for a good name.
                e.focus = true;
                return None;
            }
            return finish(e, None);
        }
        // A click elsewhere: renamed when the name is good, else left as
        // it was.
        return finish(e, None);
    }
    None
}

/// Done typing: rename when the name changed, then go on (`next`).
fn finish(e: &Edit, next: Option<bool>) -> Option<Event> {
    let new = e.text.trim().to_owned();
    if new == e.old || e.problem.is_some() {
        return Some(match next {
            Some(back) => Event::Next { key: e.key, back },
            None => Event::Close,
        });
    }
    Some(Event::Commit {
        key: e.key,
        old: e.old.clone(),
        new,
        next,
    })
}

fn problem(e: &Edit) -> Option<String> {
    name_problem(&e.text, &e.old, e.rules, |n| e.taken.contains(n))
}

/// The problem under the field, above everything else.
fn tip(ctx: &egui::Context, id: egui::Id, rect: egui::Rect, text: &str) {
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, id.with("tip")));
    let galley = painter.layout(
        text.to_owned(),
        egui::FontId::proportional(12.0),
        egui::Color32::WHITE,
        rect.width().max(220.0),
    );
    let at = egui::pos2(rect.left(), rect.bottom() + 3.0);
    let bg = egui::Rect::from_min_size(at, galley.size() + egui::vec2(10.0, 6.0));
    painter.rect_filled(bg, 4.0, egui::Color32::from_rgb(178, 46, 46));
    painter.galley(at + egui::vec2(5.0, 3.0), galley, egui::Color32::WHITE);
}

impl OpenStationApp {
    /// The rows that stand for the one thing selected (a slow click on one
    /// of them renames it).
    fn sole_rows(&self) -> Vec<RowKey> {
        let state = &self.automation.state;
        if let Some(f) = self.cell_ui.picked_frame()
            && state.selection.is_empty()
        {
            return vec![RowKey::CellFrame(f)];
        }
        let keys = state.selection.keys();
        // Many rows are never one thing (a move and its target at most).
        if keys.len() > 16 {
            return Vec::new();
        }
        let Some(first) = keys.first() else {
            return Vec::new();
        };
        let Some(thing) = state.rename_item(*first).map(|i| i.thing) else {
            return Vec::new();
        };
        let same = keys
            .iter()
            .all(|k| state.rename_item(*k).is_some_and(|i| i.thing == thing));
        if same {
            keys.into_iter().map(RowKey::Sel).collect()
        } else {
            Vec::new()
        }
    }

    /// Each frame, before the keyboard shortcuts: what the fields asked
    /// for last frame, a slow click whose time came, Esc.
    pub(super) fn inline_rename_tick(&mut self, ctx: &egui::Context) {
        let sole = self.sole_rows();
        let now = ctx.input(|i| i.time);
        let pressed = ctx.input(|i| i.pointer.any_pressed());
        let dragging = ctx.dragged_id().is_some();
        let wait = delay(ctx);
        let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let (events, start, lost, cancelled) = with(ctx, |s| {
            s.rows_prev = std::mem::take(&mut s.rows);
            let mut start = None;
            if let Some(p) = s.pending.clone() {
                if pressed || dragging || !sole.contains(&p.key) || s.edit.is_some() {
                    s.pending = None;
                } else if now - p.at >= wait {
                    s.pending = None;
                    start = Some((p.key, p.row));
                }
            }
            s.sole = sole;
            let mut lost = None;
            let mut cancelled = false;
            if let Some(e) = s.edit.as_mut() {
                if escape {
                    s.edit = None;
                    cancelled = true;
                } else if !e.drawn {
                    e.missed = e.missed.saturating_add(1);
                    if e.missed > 2 {
                        // Its row scrolled away or folded: left as it was.
                        lost = s.edit.take().map(|e| e.old);
                    }
                } else {
                    e.drawn = false;
                }
            }
            (std::mem::take(&mut s.events), start, lost, cancelled)
        });
        if cancelled {
            // Esc ends the typing only (not the selection, not a tool).
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            ctx.request_repaint();
        }
        if lost.is_some() {
            ctx.request_repaint();
        }
        for ev in events {
            self.inline_event(ctx, ev);
        }
        if let Some((key, row)) = start {
            self.start_inline(ctx, key, Some(row));
        }
        if with(ctx, |s| s.pending.is_some() || s.edit.is_some()) {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
    }

    /// Open `key`'s name for typing. False (and why in the status bar)
    /// when it cannot be renamed.
    fn start_inline(&mut self, ctx: &egui::Context, key: RowKey, row: Option<egui::Id>) -> bool {
        let state = &self.automation.state;
        let item: Option<Item> = match key {
            RowKey::Sel(k) => state.rename_item(k),
            RowKey::CellFrame(f) => state.rename_frame_item(f),
        };
        let Some(item) = item else {
            self.status = tw(W::RenameMoveNoTarget).to_owned();
            return false;
        };
        if let Thing::Backup(kind, name) = &item.thing
            && kind == "routine"
            && name.eq_ignore_ascii_case("main")
        {
            self.status = tw(W::RenameMainStays).to_owned();
            return false;
        }
        let rules = state.rename_rules(&item.thing);
        let taken = Arc::new(state.names_taken());
        let edit = Edit {
            key,
            row,
            text: item.name.clone(),
            old: item.name,
            rules,
            taken,
            problem: None,
            focus: true,
            missed: 0,
            drawn: false,
            had: false,
        };
        with(ctx, |s| {
            s.pending = None;
            s.edit = Some(edit);
        });
        self.status = tw(W::RenameInlineHint).to_owned();
        ctx.request_repaint();
        true
    }

    fn inline_event(&mut self, ctx: &egui::Context, ev: Event) {
        let (key, next) = match ev {
            Event::Commit {
                key,
                old,
                new,
                next,
            } => {
                if new != old {
                    self.run_calls(vec![
                        Call::new("rename").with("name", &old).with("to", &new),
                    ]);
                    self.after_change();
                }
                (key, next)
            }
            Event::Next { key, back } => (key, Some(back)),
            Event::Close => {
                ctx.request_repaint();
                return;
            }
        };
        ctx.request_repaint();
        let Some(back) = next else {
            return;
        };
        // The next row of the same kind, as the tree drew them.
        let rows = with(ctx, |s| s.rows_prev.clone());
        let Some(at) = rows.iter().position(|r| *r == key) else {
            return;
        };
        let class = key.class();
        let found = if back {
            rows[..at]
                .iter()
                .rev()
                .find(|r| r.class() == class)
                .copied()
        } else {
            rows[at + 1..].iter().find(|r| r.class() == class).copied()
        };
        let Some(to) = found else {
            return;
        };
        self.pick_row(to);
        if self.start_inline(ctx, to, None) {
            with(ctx, |s| s.sole = vec![to]);
        }
    }

    /// Select a row as a plain click on it does.
    fn pick_row(&mut self, key: RowKey) {
        match key {
            RowKey::Sel(SelKey::Path(i)) => {
                self.work.selected_path = i;
                self.tree_plain(SelKey::Path(i));
                self.apply_selection_sync();
            }
            RowKey::Sel(SelKey::Move(i, k)) => {
                let target = self
                    .automation
                    .state
                    .program
                    .paths
                    .get(i)
                    .and_then(|p| p.rows.get(k))
                    .map(|r| r.target);
                self.work.selected_path = i;
                if let Some(t) = target {
                    self.set_focus(super::Focus::Target(t));
                }
                self.tree_plain(SelKey::Move(i, k));
            }
            RowKey::Sel(SelKey::Target(id)) => {
                self.set_focus(super::Focus::Target(id));
                self.tree_plain(SelKey::Target(id));
            }
            RowKey::Sel(SelKey::Object(id)) => {
                self.set_focus(super::Focus::Object(id));
                self.tree_plain(SelKey::Object(id));
            }
            other => self.pick_cell_row(other),
        }
    }

    /// F2: one thing → its name in place when its row is on screen (else
    /// the Rename window); several → the Rename window for all of them.
    pub(super) fn rename_key(&mut self, ctx: &egui::Context) {
        let sole = self.sole_rows();
        let shown = with(ctx, |s| s.rows_prev.clone());
        if let Some(key) = sole.iter().find(|k| shown.contains(k)).copied() {
            self.start_inline(ctx, key, None);
            return;
        }
        self.ask_rename_selection();
    }
}

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn tab_goes_to_rows_of_the_same_kind() {
        assert_eq!(
            RowKey::Sel(SelKey::Path(0)).class(),
            RowKey::Sel(SelKey::CellRoutine(3)).class()
        );
        assert_eq!(
            RowKey::Sel(SelKey::Move(0, 1)).class(),
            RowKey::Sel(SelKey::CellMove(2)).class()
        );
        assert_ne!(
            RowKey::Sel(SelKey::Move(0, 1)).class(),
            RowKey::Sel(SelKey::Target(station_model::scene::TargetId(1))).class()
        );
        assert_eq!(
            RowKey::CellFrame(0).class(),
            RowKey::Sel(SelKey::Object(station_model::scene::ObjectId(1))).class()
        );
    }

    #[test]
    fn a_name_with_a_problem_is_not_renamed_and_an_unchanged_one_goes_on() {
        let e = Edit {
            key: RowKey::Sel(SelKey::Path(0)),
            row: None,
            old: "Path_10".into(),
            text: "2bad".into(),
            rules: Rules {
                rapid: true,
                path: true,
            },
            taken: Arc::new(HashSet::new()),
            problem: None,
            focus: false,
            missed: 0,
            drawn: false,
            had: false,
        };
        let mut e = e;
        e.problem = problem(&e);
        assert!(e.problem.is_some());
        match finish(&e, Some(false)) {
            Some(Event::Next { back: false, .. }) => {}
            other => panic!("{other:?}"),
        }
        e.text = "Cut_1".into();
        e.problem = problem(&e);
        match finish(&e, None) {
            Some(Event::Commit { new, .. }) => assert_eq!(new, "Cut_1"),
            other => panic!("{other:?}"),
        }
    }
}
