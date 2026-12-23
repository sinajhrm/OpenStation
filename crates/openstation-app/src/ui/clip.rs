//! Copy, cut, paste and duplicate — from the keyboard (Ctrl+C, Ctrl+X,
//! Ctrl+V, Ctrl+D), the Edit menu, the ribbon's Clipboard group and the
//! right-click menus — and the bridge to the system clipboard.
//!
//! What is copied is what was picked last: a part or another station
//! object, a target, a path or moves of a path (the Paths & targets tree
//! and the path editor), or in an opened backup its moves, a routine or a
//! target. Station things are copied as [`Clip`]s (`crate::clipboard`);
//! a backup's as RAPID text. Every copy also goes to the system clipboard
//! as text, and RAPID copied in another program pastes into a backup's
//! path.

use super::cell::{CellSubject, PathOp};
use super::shell::fill;
use super::{BrowserTab, Focus, OpenStationApp};
use crate::clipboard::{CellClip, Clip, ClipBody, PasteAt, Pasted};
use crate::i18n::{WorkText as W, tw};
use eframe::egui;
use station_model::scene::{ObjectId, TargetId};

/// Put on egui's own clipboard when the app starts: with nothing on it
/// egui does not report Ctrl+V at all, so text another program copied
/// could not be pasted. Never sent to the system clipboard.
pub(super) const PRIMER: &str = "\u{200b}";

/// What the Paths & targets tree (or the path editor) picked last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TreePick {
    /// A whole path.
    Path(usize),
    /// Steps of a path, by step position (`ProgramPath::order`).
    Steps {
        /// The path.
        path: usize,
        /// The positions, in order.
        positions: Vec<usize>,
    },
}

/// What copy takes.
#[derive(Debug, Clone, PartialEq)]
enum Subject {
    Objects(Vec<ObjectId>),
    Targets(Vec<TargetId>),
    Paths(Vec<usize>),
    Steps(usize, Vec<usize>),
    Cell(CellSubject),
    /// Several targets of an opened backup.
    CellTargets(Vec<usize>),
    /// Several routines of an opened backup.
    CellRoutines(Vec<usize>),
}

/// The same text, line ends and trailing blanks aside.
fn same_text(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        s.replace("\r\n", "\n")
            .lines()
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_owned()
    };
    norm(a) == norm(b)
}

/// What kind of RAPID a text is, for a paste into a backup.
fn cell_clip_of(text: &str) -> CellClip {
    let first_word = |l: &str| {
        l.trim_start()
            .chars()
            .take_while(char::is_ascii_alphabetic)
            .collect::<String>()
            .to_ascii_uppercase()
    };
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('!'))
        .collect();
    let is_routine = lines.iter().any(|l| {
        let w = first_word(l);
        w == "PROC"
            || w == "FUNC"
            || w == "TRAP"
            || (w == "LOCAL" && {
                let rest = l.trim_start()[5..].trim_start();
                ["PROC", "FUNC", "TRAP"]
                    .iter()
                    .any(|k| rest.to_ascii_uppercase().starts_with(k))
            })
    });
    let is_target = !is_routine
        && lines.len() == 1
        && lines
            .first()
            .is_some_and(|l| l.to_ascii_lowercase().contains("robtarget"));
    if is_routine {
        CellClip::Routine {
            name: String::new(),
            text: text.to_owned(),
        }
    } else if is_target {
        CellClip::Target {
            name: String::new(),
            text: text.to_owned(),
        }
    } else {
        CellClip::Lines(text.to_owned())
    }
}

impl OpenStationApp {
    /// What copy would take now.
    fn clip_subject(&self) -> Option<Subject> {
        if let Some(cell) = self.automation.state.cell.as_ref()
            && matches!(self.focus, Focus::Cell | Focus::None)
            && let Some(s) = self.cell_ui.subject(&cell.build)
        {
            return Some(Subject::Cell(s));
        }
        if self.automation.state.cell.is_none() {
            match &self.work.tree_pick {
                Some(TreePick::Path(i)) => return Some(Subject::Paths(vec![*i])),
                Some(TreePick::Steps { path, positions }) if !positions.is_empty() => {
                    return Some(Subject::Steps(*path, positions.clone()));
                }
                _ => {}
            }
        }
        match self.focus {
            Focus::Object(id) => Some(Subject::Objects(vec![id])),
            Focus::Target(id) => Some(Subject::Targets(vec![id])),
            Focus::Multi => {
                let sel = &self.automation.state.selection;
                if !sel.cell_moves.is_empty() {
                    Some(Subject::Cell(CellSubject::Moves(sel.cell_moves.clone())))
                } else if !sel.cell_targets.is_empty() {
                    Some(Subject::CellTargets(sel.cell_targets.clone()))
                } else if sel.cell_routines.len() > 1 {
                    Some(Subject::CellRoutines(sel.cell_routines.clone()))
                } else if let Some(&r) = sel.cell_routines.first() {
                    Some(Subject::Cell(CellSubject::Routine(r)))
                } else if !sel.paths.is_empty() {
                    Some(Subject::Paths(sel.paths.clone()))
                } else if !sel.objects.is_empty() {
                    Some(Subject::Objects(sel.objects.clone()))
                } else if !sel.targets.is_empty() {
                    Some(Subject::Targets(sel.targets.clone()))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Something is picked that copy can take.
    pub(super) fn can_copy(&self) -> bool {
        self.clip_subject().is_some()
    }

    fn make_clip(&self, s: &Subject) -> Result<Clip, String> {
        let state = &self.automation.state;
        match s {
            Subject::Objects(ids) => state.copy_objects(ids),
            Subject::Targets(ids) => state.copy_targets(ids),
            Subject::Paths(ix) => state.copy_paths(ix),
            Subject::Steps(p, pos) => state.copy_steps(*p, pos),
            Subject::Cell(c) => {
                let cell = state
                    .cell
                    .as_ref()
                    .ok_or_else(|| tw(W::NoBackup).to_owned())?;
                match c {
                    CellSubject::Moves(m) => cell
                        .moves_text(m)
                        .map(|t| Clip::cell(CellClip::Lines(t.clone()), t)),
                    CellSubject::Routine(r) => cell.routine_text(*r).map(|(name, text)| {
                        Clip::cell(
                            CellClip::Routine {
                                name,
                                text: text.clone(),
                            },
                            text,
                        )
                    }),
                    CellSubject::Target(t) => {
                        return crate::clipboard::cell_targets_clip(cell, &[*t]);
                    }
                }
                .map_err(|e| e.to_string())
            }
            Subject::CellTargets(v) => {
                let cell = state
                    .cell
                    .as_ref()
                    .ok_or_else(|| tw(W::NoBackup).to_owned())?;
                crate::clipboard::cell_targets_clip(cell, v)
            }
            Subject::CellRoutines(v) => {
                let cell = state
                    .cell
                    .as_ref()
                    .ok_or_else(|| tw(W::NoBackup).to_owned())?;
                let mut all = Vec::with_capacity(v.len());
                for r in v {
                    all.push(cell.routine_text(*r).map_err(|e| e.to_string())?);
                }
                let text = all
                    .iter()
                    .map(|(_, t)| t.as_str())
                    .collect::<Vec<_>>()
                    .join(
                        "
",
                    );
                Ok(Clip::cell(CellClip::Routines(all), text))
            }
        }
    }

    /// Copy (with `cut`, then remove) what was picked last. The system
    /// clipboard gets it as text.
    pub(super) fn copy_selection(&mut self, ctx: &egui::Context, cut: bool) {
        let Some(subject) = self.clip_subject() else {
            self.status = tw(W::NothingToCopy).to_owned();
            return;
        };
        let clip = match self.make_clip(&subject) {
            Ok(c) => c,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        ctx.copy_text(clip.text.clone());
        let what = clip.describe();
        self.automation.clip = Some(clip);
        if !cut {
            self.status = fill(tw(W::StatusCopied), &[&what]);
            return;
        }
        self.status = match self.remove_subject(&subject) {
            Ok(()) => fill(tw(W::StatusCut), &[&what]),
            Err(e) => fill(tw(W::StatusCutKept), &[&what, &e]),
        };
        self.after_change();
    }

    /// Remove what was cut.
    fn remove_subject(&mut self, s: &Subject) -> Result<(), String> {
        let state = &mut self.automation.state;
        let result = match s {
            Subject::Objects(ids) => ids
                .iter()
                .try_for_each(|id| state.delete_object(*id).map(|_| ())),
            Subject::Targets(ids) => ids
                .iter()
                .try_for_each(|id| state.delete_target(*id).map(|_| ())),
            Subject::Paths(ix) => ix
                .iter()
                .rev()
                .try_for_each(|i| state.delete_path(*i, false).map(|_| ())),
            Subject::Steps(p, pos) => {
                state.remove_steps(*p, pos);
                Ok(())
            }
            Subject::Cell(c) => match c {
                CellSubject::Moves(m) => state.edit_backup(|cell| cell.delete_moves(m)).map(|_| ()),
                CellSubject::Routine(r) => state
                    .edit_backup(|cell| cell.delete_routine(*r))
                    .map(|_| ()),
                CellSubject::Target(t) => {
                    state.edit_backup(|cell| cell.delete_target(*t)).map(|_| ())
                }
            },
            Subject::CellTargets(v) => state
                .edit_backup(|cell| cell.delete_targets(v, false))
                .map(|_| ()),
            Subject::CellRoutines(v) => state
                .edit_backup(|cell| cell.delete_routines(v, false, false))
                .map(|_| ()),
        };
        match s {
            Subject::Objects(_) | Subject::Targets(_) if result.is_ok() => {
                self.set_focus(Focus::None);
            }
            Subject::Paths(_) | Subject::Steps(..) => self.work.tree_pick = None,
            Subject::Cell(_) | Subject::CellTargets(_) | Subject::CellRoutines(_) => {
                if let Some(cell) = self.automation.state.cell.as_ref() {
                    self.cell_ui.after_edit(&cell.build);
                }
                self.cell_ui.clear_selection();
            }
            _ => {}
        }
        result
    }

    /// Where pasted paths and steps go in the station: after the picked
    /// steps, at the end of the picked path, else after the selected path.
    fn paste_at(&self) -> PasteAt {
        let n = self.automation.state.program.paths.len();
        match &self.work.tree_pick {
            Some(TreePick::Path(i)) => PasteAt {
                path: Some(*i),
                pos: None,
            },
            Some(TreePick::Steps { path, positions }) => PasteAt {
                path: Some(*path),
                pos: positions.iter().max().map(|p| p + 1),
            },
            None => PasteAt {
                path: (n > 0).then(|| self.work.selected_path.min(n - 1)),
                pos: None,
            },
        }
    }

    /// Paste (Edit ▸ Paste, the ribbon, a right-click menu): what
    /// OpenStation copied last, unless another program copied text since.
    pub(super) fn paste_command(&mut self) {
        // Verification runs leave the user's clipboard alone.
        let os = if self.smoke == super::SmokeMode::Off {
            crate::osclip::get_text().filter(|t| !t.trim().is_empty())
        } else {
            None
        };
        self.paste_from(os.as_deref());
    }

    /// Ctrl+V outside a text field: the system clipboard's text is `text`.
    fn paste_from(&mut self, text: Option<&str>) {
        match (self.automation.clip.clone(), text) {
            (Some(clip), Some(t)) if !same_text(&clip.text, t) => self.paste_text(t),
            (Some(clip), _) => self.paste_clip(&clip),
            (None, Some(t)) => self.paste_text(t),
            (None, None) => self.status = tw(W::NothingToPaste).to_owned(),
        }
    }

    /// Paste a clip made in OpenStation: the Paste window asks where it
    /// goes (and whether a path's targets are copied); a backup's
    /// instruction lines go straight after the picked move.
    fn paste_clip(&mut self, clip: &Clip) {
        let cell_open = self.automation.state.cell.is_some();
        match &clip.body {
            ClipBody::Cell(CellClip::Lines(_)) => {
                if let ClipBody::Cell(c) = &clip.body {
                    self.paste_cell(c.clone(), None);
                }
            }
            ClipBody::Cell(_) if cell_open => self.open_paste_window(),
            ClipBody::Cell(_) => self.status = tw(W::PasteCellIntoStation).to_owned(),
            // Station things into a backup: their RAPID, if it builds there.
            _ if cell_open => self.paste_cell(cell_clip_of(&clip.text), None),
            _ => self.open_paste_window(),
        }
    }

    /// The path pasted paths follow and pasted moves go into.
    pub(super) fn paste_at_path(&self) -> Option<usize> {
        self.paste_at().path
    }

    /// Select what the `paste` command made (its names).
    pub(super) fn select_named(&mut self, names: &[String]) {
        let state = &self.automation.state;
        let mut keys = Vec::new();
        for n in names {
            if let Some(i) = state.program.path_index(n) {
                keys.push(crate::selection::SelKey::Path(i));
            } else if let Some(t) = state.target_by_name(n) {
                keys.push(crate::selection::SelKey::Target(t));
            } else if let Ok(o) = state.object_by_name(n) {
                keys.push(crate::selection::SelKey::Object(o));
            }
        }
        if !keys.is_empty() {
            self.select_keys(&keys);
        }
    }

    /// Select what a paste made and say so.
    fn select_pasted(&mut self, p: &Pasted) {
        self.status = p.message.clone();
        if let Some(id) = p.objects.first() {
            self.set_focus(Focus::Object(*id));
            self.browser_tab = BrowserTab::Station;
        } else if let Some(i) = p.paths.first() {
            self.work.selected_path = *i;
            self.work.tree_pick = Some(TreePick::Path(*i));
            self.browser_tab = BrowserTab::Program;
        } else if let Some((path, first, count)) = p.steps {
            self.work.selected_path = path;
            self.work.tree_pick = Some(TreePick::Steps {
                path,
                positions: (first..first + count).collect(),
            });
            self.browser_tab = BrowserTab::Program;
        } else if let Some(t) = p.targets.first() {
            self.set_focus(Focus::Target(*t));
        }
        self.after_change();
    }

    /// Paste RAPID into the opened backup: lines after the picked move (or
    /// at the end of the picked routine), a routine into the picked
    /// routine's module, a target declaration likewise. With `at`, lines
    /// go there.
    fn paste_cell(&mut self, c: CellClip, at: Option<crate::imported::InsertAt>) {
        let Some(cell) = self.automation.state.cell.as_ref() else {
            self.status = tw(W::PasteCellIntoStation).to_owned();
            return;
        };
        let op = match c {
            CellClip::Lines(text) => match at.or_else(|| self.cell_ui.paste_at(&cell.build)) {
                Some(at) => PathOp::PasteLines { at, text },
                None => {
                    self.status = tw(W::PickAPath).to_owned();
                    return;
                }
            },
            CellClip::Routine { text, .. } => {
                let (module, after) = self.cell_ui.paste_module(cell);
                PathOp::PasteRoutine {
                    module,
                    after,
                    text,
                }
            }
            CellClip::Target { text, .. } => {
                let (module, _) = self.cell_ui.paste_module(cell);
                PathOp::PasteTarget { module, text }
            }
            CellClip::Routines(_) => {
                // Several routines: the engine's paste (same targets).
                let call = crate::api::Call::new("paste").with("targets", "same");
                self.run_calls(vec![call]);
                return;
            }
            CellClip::Targets(list) => {
                let (module, _) = self.cell_ui.paste_module(cell);
                let list: Vec<(String, station_model::scene::Pose)> =
                    list.into_iter().map(|t| (t.text, t.frame)).collect();
                let result = self.automation.state.edit_backup(|c| {
                    c.paste_targets(module, &list, station_model::scene::Pose::IDENTITY)
                });
                self.status = match result {
                    Ok(names) => fill(tw(W::StatusPastedTargets), &[&names.join(", ")]),
                    Err(e) => e,
                };
                self.after_change();
                return;
            }
        };
        self.apply_path_op(op);
    }

    /// Text another program copied: RAPID into an opened backup; in a
    /// station, a pointer to where text goes.
    fn paste_text(&mut self, text: &str) {
        if self.automation.state.cell.is_some() {
            self.paste_cell(cell_clip_of(text), None);
        } else {
            self.status = tw(W::PasteTextHint).to_owned();
        }
    }

    /// Duplicate what was picked last: a copy beside it, the clipboard
    /// untouched.
    pub(super) fn duplicate_selection(&mut self) {
        let Some(subject) = self.clip_subject() else {
            self.status = tw(W::NothingToCopy).to_owned();
            return;
        };
        // A path: ask whether its copy gets new targets or shares them.
        let names: Vec<String> = match &subject {
            Subject::Paths(ix) => ix
                .iter()
                .filter_map(|&i| self.automation.state.program.paths.get(i))
                .map(|p| p.name.clone())
                .collect(),
            Subject::Cell(CellSubject::Routine(r)) => self
                .automation
                .state
                .cell
                .as_ref()
                .and_then(|c| c.build.routines.get(*r))
                .map(|r| vec![r.name.clone()])
                .unwrap_or_default(),
            Subject::CellRoutines(v) => self
                .automation
                .state
                .cell
                .as_ref()
                .map(|c| {
                    v.iter()
                        .filter_map(|r| c.build.routines.get(*r).map(|x| x.name.clone()))
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        if !names.is_empty() {
            self.dup_ask = Some(names);
            return;
        }
        let clip = match self.make_clip(&subject) {
            Ok(c) => c,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        match (&subject, &clip.body) {
            (Subject::Cell(CellSubject::Moves(m)), ClipBody::Cell(c)) => {
                let at = m
                    .iter()
                    .max()
                    .map(|mv| crate::imported::InsertAt::After(*mv));
                self.paste_cell(c.clone(), at);
            }
            (Subject::Cell(_), ClipBody::Cell(c)) => self.paste_cell(c.clone(), None),
            _ => {
                let at = match &subject {
                    Subject::Paths(ix) => PasteAt {
                        path: ix.iter().max().copied(),
                        pos: None,
                    },
                    _ => self.paste_at(),
                };
                match self.automation.state.paste(&clip, at) {
                    Ok(p) => self.select_pasted(&p),
                    Err(e) => self.status = e,
                }
            }
        }
    }

    /// The question Duplicate asks for a path: new targets, or the same.
    pub(super) fn duplicate_window(&mut self, ctx: &egui::Context) {
        let Some(names) = self.dup_ask.clone() else {
            return;
        };
        let mut open = true;
        let mut choice: Option<bool> = None;
        let title = if names.len() == 1 {
            fill(tw(W::DupTitle), &[&names[0]])
        } else {
            fill(tw(W::DupTitleMany), &[&names.len()])
        };
        let mut cancel = false;
        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                ui.label(tw(W::DupQuestion));
                ui.add_space(6.0);
                if super::kit::primary(ui, tw(W::DupNew), true)
                    .on_hover_text(tw(W::DupNewTip))
                    .clicked()
                {
                    choice = Some(true);
                }
                ui.label(egui::RichText::new(tw(W::DupNewTip)).small().weak());
                ui.add_space(4.0);
                if ui
                    .button(tw(W::DupSame))
                    .on_hover_text(tw(W::DupSameTip))
                    .clicked()
                {
                    choice = Some(false);
                }
                ui.label(egui::RichText::new(tw(W::DupSameTip)).small().weak());
                ui.add_space(6.0);
                if ui.button(tw(W::DupCancel)).clicked() {
                    cancel = true;
                }
            });
        if let Some(new_targets) = choice {
            self.dup_ask = None;
            // One after another (a backup's in the background).
            let calls = names
                .into_iter()
                .map(|n| {
                    crate::api::Call::new("path.duplicate")
                        .with("path", n)
                        .with("targets", if new_targets { "new" } else { "same" })
                })
                .collect();
            self.run_calls(calls);
            self.after_change();
        } else if !open || cancel {
            self.dup_ask = None;
        }
    }

    /// Select every move of the selected path (station) or routine
    /// (backup), for copy, cut or a drag.
    pub(super) fn select_all_moves(&mut self) {
        if let Some(cell) = self.automation.state.cell.as_ref() {
            let Some(r) = self
                .cell_ui
                .selected_routine_index()
                .and_then(|r| cell.build.routines.get(r))
            else {
                self.status = tw(W::PickAPath).to_owned();
                return;
            };
            let moves: Vec<usize> = r.moves.clone().collect();
            if let Some(first) = moves.first() {
                self.cell_ui.select_move(&cell.build, *first);
                for m in moves.iter().skip(1) {
                    self.cell_ui.toggle_move(&cell.build, *m);
                }
                self.focus = Focus::Cell;
                self.status = fill(tw(W::StatusSelectedSteps), &[&moves.len()]);
            }
            return;
        }
        let n = self.automation.state.program.paths.len();
        if n == 0 {
            self.status = tw(W::NoPathsYet).to_owned();
            return;
        }
        let path = self.work.selected_path.min(n - 1);
        let count = self.automation.state.program.paths[path].order().len();
        self.work.tree_pick = Some(TreePick::Steps {
            path,
            positions: (0..count).collect(),
        });
        self.status = fill(tw(W::StatusSelectedSteps), &[&count]);
    }

    /// Ctrl+C, Ctrl+X and Ctrl+V when no text field has the keyboard
    /// (a text field handles them itself).
    pub(super) fn clipboard_keys(&mut self, ctx: &egui::Context) {
        if self.frames == 0 {
            // See PRIMER.
            ctx.copy_text(PRIMER.to_owned());
        }
        if ctx.egui_wants_keyboard_input() || self.capturing.is_some() {
            return;
        }
        let events: Vec<egui::Event> = ctx.input(|i| {
            i.events
                .iter()
                .filter(|e| {
                    matches!(
                        e,
                        egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_)
                    )
                })
                .cloned()
                .collect()
        });
        for e in events {
            match e {
                egui::Event::Copy => self.copy_selection(ctx, false),
                egui::Event::Cut => self.copy_selection(ctx, true),
                egui::Event::Paste(text) if text != PRIMER => self.paste_from(Some(&text)),
                egui::Event::Paste(_) => self.paste_from(None),
                _ => {}
            }
        }
    }
}

/// Before egui reads the input: Ctrl+V pastes what the system clipboard
/// holds now (egui's own clipboard only knows what this app copied).
pub(super) fn bridge_paste(raw: &mut egui::RawInput) {
    if !crate::osclip::AVAILABLE {
        return;
    }
    let mut os: Option<Option<String>> = None;
    for e in &mut raw.events {
        if let egui::Event::Paste(text) = e {
            let now = os.get_or_insert_with(crate::osclip::get_text);
            if let Some(t) = now.as_ref().filter(|t| !t.is_empty()) {
                text.clone_from(t);
            }
        }
    }
}

/// After the frame: what any widget copied (a text field, a list) goes to
/// the system clipboard too.
pub(super) fn forward_copies(ctx: &egui::Context) {
    let last = ctx.output(|o| {
        o.commands.iter().rev().find_map(|c| match c {
            egui::OutputCommand::CopyText(t) if t != PRIMER && !t.is_empty() => Some(t.clone()),
            _ => None,
        })
    });
    if let Some(text) = last {
        crate::osclip::set_text(&text);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn rapid_text_is_sorted_into_lines_routines_and_targets() {
        assert!(matches!(
            cell_clip_of("MoveL p10, v100, z1, tool0;\nSetDO do1, 1;"),
            CellClip::Lines(_)
        ));
        assert!(matches!(
            cell_clip_of("  PROC Weld()\n    MoveL p, v, z, t;\n  ENDPROC"),
            CellClip::Routine { .. }
        ));
        assert!(matches!(
            cell_clip_of("LOCAL PROC x()\nENDPROC"),
            CellClip::Routine { .. }
        ));
        assert!(matches!(
            cell_clip_of(
                "CONST robtarget p1:=[[1,2,3],[1,0,0,0],[0,0,0,0],[9E9,9E9,9E9,9E9,9E9,9E9]];"
            ),
            CellClip::Target { .. }
        ));
        assert!(same_text("a\r\nb \n", "a\nb"));
        assert!(!same_text("a", "b"));
    }
}
