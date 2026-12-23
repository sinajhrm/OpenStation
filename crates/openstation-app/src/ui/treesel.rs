//! Selecting in the trees the way file lists do it, the same in every tree
//! (the station's Paths & targets, the station's objects, a backup's
//! routines, moves and targets):
//! - a click selects that row (and does what it always did: a move's
//!   target takes the gizmo, a path opens in the editor, …);
//! - Ctrl+click adds the row or takes it out;
//! - Shift+click selects every row of the same kind from the last clicked
//!   one to this one, as the tree shows them;
//! - Ctrl+Shift+click adds that range.
//!
//! Whatever is selected this way is what the 3D view highlights, what
//! Properties edits together, what Delete, Copy and the Move window take.

use super::OpenStationApp;
use super::shell::fill;
use crate::i18n::{WorkText as W, tw};
use crate::selection::{self, SelKey, SelectionSet};
use eframe::egui;

/// A click with these keys extends the selection (Ctrl) or selects a range
/// (Shift) instead of picking one row.
pub(super) fn extends(m: egui::Modifiers) -> bool {
    m.command || m.shift
}

impl OpenStationApp {
    /// A plain click on a tree row: it is the only selected row and where
    /// a later Shift+click ranges from. The row's own action (focus, the
    /// editor) is the tree's to do.
    pub(super) fn tree_plain(&mut self, key: SelKey) {
        self.tree_anchor = Some(key);
        let state = &mut self.automation.state;
        match key {
            // `set_focus` selects these.
            SelKey::Object(_) | SelKey::Target(_) => {}
            _ => state.selection = SelectionSet::only(key),
        }
    }

    /// A Ctrl or Shift click on a tree row (see the module text).
    pub(super) fn tree_select(&mut self, key: SelKey, m: egui::Modifiers) {
        let state = &self.automation.state;
        // A click on a move focuses its target: the move is what was
        // clicked, so the range or the Ctrl+click starts from it.
        let current = match self.tree_anchor {
            Some(a) if !state.selection.contains(a) && state.selection.len() <= 1 => {
                SelectionSet::only(a)
            }
            _ => state.selection.clone(),
        };
        let (mut sel, anchor) = selection::tree_click(
            &current,
            &self.tree_rows_prev,
            self.tree_anchor,
            key,
            m.command,
            m.shift,
        );
        sel.validate(state);
        self.tree_anchor = Some(anchor);
        self.automation.state.selection = sel;
        self.apply_selection_sync();
        let summary = self.automation.state.selection.summary();
        self.status = if summary.is_empty() {
            tw(W::StatusTreeNothing).to_owned()
        } else {
            fill(tw(W::StatusSelectedMulti), &[&summary])
        };
    }

    /// Note the rows a tree drew (in order), for Shift+click ranges.
    pub(super) fn tree_rows_drawn(&mut self, rows: Vec<SelKey>) {
        self.tree_rows.extend(rows);
    }
}
