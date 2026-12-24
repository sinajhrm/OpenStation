//! The questions a delete asks before it removes more than was clicked:
//! a path other paths (or main) call — its calls, the path, its own
//! targets, each a choice — and targets that moves use — with those moves,
//! or only the unused ones. The answer runs as commands of the engine
//! (`path.delete … calls= targets=`, `path.uncall`, `target.delete …
//! moves=`), one undo step each, a backup's in the background.

use super::OpenStationApp;
use super::shell::fill;
use crate::api::Call;
use crate::i18n::{WorkText as W, tw};
use eframe::egui;

/// What a delete asks about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DeleteAsk {
    /// Paths (a backup's routines).
    Paths {
        /// Their names.
        names: Vec<String>,
        /// Who calls them, outside them.
        callers: Vec<String>,
        /// How many calls (main's counts one).
        calls: usize,
        /// Targets only they use.
        own_targets: usize,
        /// Their targets something else uses too.
        shared_targets: usize,
        /// Remove the calls.
        remove_calls: bool,
        /// Delete the paths.
        remove_paths: bool,
        /// Delete their own targets.
        remove_targets: bool,
    },
    /// Targets, some of them used by moves.
    Targets {
        /// Their names.
        names: Vec<String>,
        /// The ones no move uses.
        unused: Vec<String>,
        /// How many moves use them.
        moves: usize,
    },
}

impl DeleteAsk {
    /// The engine commands the question's main button runs as it is
    /// answered now (paths: Delete; targets: with their moves). `None` when
    /// that button is disabled: nothing chosen, or called paths whose calls
    /// are to stay.
    pub(super) fn answer(&self) -> Option<Vec<Call>> {
        match self {
            Self::Paths {
                names,
                calls,
                remove_calls,
                remove_paths,
                remove_targets,
                ..
            } => {
                let blocked = *remove_paths && *calls > 0 && !*remove_calls;
                let nothing = !*remove_paths && !(*remove_calls && *calls > 0);
                if blocked || nothing {
                    return None;
                }
                let list = names.join(",");
                Some(if *remove_paths {
                    vec![
                        Call::new("path.delete")
                            .with("paths", &list)
                            .with("calls", *remove_calls)
                            .with("targets", *remove_targets),
                    ]
                } else {
                    vec![Call::new("path.uncall").with("paths", &list)]
                })
            }
            Self::Targets { names, .. } => Some(vec![
                Call::new("target.delete")
                    .with("targets", names.join(","))
                    .with("moves", true),
            ]),
        }
    }
}

/// A list of names, shortened.
fn short(names: &[String]) -> String {
    let first: Vec<&str> = names.iter().take(6).map(String::as_str).collect();
    let more = names.len().saturating_sub(first.len());
    if more > 0 {
        format!("{} +{more}", first.join(", "))
    } else {
        first.join(", ")
    }
}

impl OpenStationApp {
    /// Delete paths: straight away when nothing calls them and they have no
    /// targets of their own, else ask what goes with them.
    pub(super) fn ask_delete_paths(&mut self, names: Vec<String>) {
        if names.is_empty() {
            return;
        }
        let state = &self.automation.state;
        let mut callers: Vec<String> = Vec::new();
        let (mut calls, mut own, mut shared) = (0, 0, 0);
        let add_caller = |c: &str, callers: &mut Vec<String>| {
            if !names.iter().any(|n| n.eq_ignore_ascii_case(c))
                && !callers.iter().any(|x| x.eq_ignore_ascii_case(c))
            {
                callers.push(c.to_owned());
            }
        };
        if let Some(cell) = state.cell.as_ref() {
            for n in &names {
                let Some(r) = cell.build.routine_by_name(n) else {
                    continue;
                };
                let u = cell.routine_use(r);
                for c in &u.callers {
                    add_caller(c, &mut callers);
                }
                calls += u.calls;
                own += u.own_targets.len();
                shared += u.shared_targets;
            }
        } else {
            for n in &names {
                let Some(i) = state.program.path_index(n) else {
                    continue;
                };
                let u = state.path_use(i);
                for c in &u.callers {
                    add_caller(c, &mut callers);
                }
                calls += u.calls;
                own += u.own_targets.len();
                shared += u.shared_targets;
            }
        }
        self.delete_ask = Some(DeleteAsk::Paths {
            names,
            callers,
            calls,
            own_targets: own,
            shared_targets: shared,
            remove_calls: true,
            remove_paths: true,
            remove_targets: own > 0,
        });
    }

    /// Delete targets: straight away when no move uses them, else ask
    /// whether their moves go too.
    pub(super) fn ask_delete_targets(&mut self, names: Vec<String>) {
        if names.is_empty() {
            return;
        }
        let state = &self.automation.state;
        let (moves, unused): (usize, Vec<String>) = if let Some(cell) = state.cell.as_ref() {
            let idx: Vec<usize> = names
                .iter()
                .filter_map(|n| cell.build.target_by_name(n))
                .collect();
            let unused = idx
                .iter()
                .filter_map(|t| cell.build.targets.get(*t))
                .filter(|t| t.uses == 0)
                .map(|t| t.name.clone())
                .collect();
            (cell.moves_using(&idx).len(), unused)
        } else {
            let ids: Vec<_> = names
                .iter()
                .filter_map(|n| state.target_by_name(n))
                .collect();
            let unused = ids
                .iter()
                .filter(|id| state.rows_using(**id).is_none())
                .filter_map(|id| {
                    state
                        .station
                        .targets()
                        .iter()
                        .find(|t| t.id == *id)
                        .map(|t| t.name.clone())
                })
                .collect();
            (state.moves_using(&ids).len(), unused)
        };
        if moves == 0 {
            self.run_calls(vec![
                Call::new("target.delete").with("targets", names.join(",")),
            ]);
            self.after_change();
            return;
        }
        self.delete_ask = Some(DeleteAsk::Targets {
            names,
            unused,
            moves,
        });
    }

    /// The question, while one is asked.
    #[allow(clippy::too_many_lines)]
    pub(super) fn delete_window(&mut self, ctx: &egui::Context) {
        let Some(mut ask) = self.delete_ask.take() else {
            return;
        };
        let mut open = true;
        let mut done: Option<Vec<Call>> = None;
        let mut go = false;
        let mut cancel = false;
        let title = match &ask {
            DeleteAsk::Paths { names, .. } if names.len() == 1 => {
                fill(tw(W::DelPathTitle), &[&names[0]])
            }
            DeleteAsk::Paths { names, .. } => fill(tw(W::DelPathsTitle), &[&names.len()]),
            DeleteAsk::Targets { names, .. } => fill(tw(W::DelTargetsTitle), &[&names.len()]),
        };
        egui::Window::new(title)
            .id(egui::Id::unique("delete_ask"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                ui.set_max_width(460.0);
                match &mut ask {
                    DeleteAsk::Paths {
                        names,
                        callers,
                        calls,
                        own_targets,
                        shared_targets,
                        remove_calls,
                        remove_paths,
                        remove_targets,
                    } => {
                        if *calls > 0 {
                            ui.label(fill(
                                tw(W::DelPathCalledBy),
                                &[&short(names), &short(callers), &*calls],
                            ));
                        }
                        ui.label(fill(
                            tw(W::DelPathTargetsLine),
                            &[&*own_targets, &*shared_targets],
                        ));
                        ui.add_space(6.0);
                        ui.add_enabled(
                            *calls > 0,
                            egui::Checkbox::new(
                                remove_calls,
                                fill(tw(W::DelRemoveCalls), &[&*calls, &short(callers)]),
                            ),
                        );
                        ui.checkbox(remove_paths, fill(tw(W::DelRemovePaths), &[&names.len()]));
                        ui.add_enabled(
                            *remove_paths && *own_targets > 0,
                            egui::Checkbox::new(
                                remove_targets,
                                fill(tw(W::DelRemoveTargets), &[&*own_targets]),
                            ),
                        )
                        .on_hover_text(tw(W::DelRemoveTargetsTip));
                        let blocked = *remove_paths && *calls > 0 && !*remove_calls;
                        let nothing = !*remove_paths && !(*remove_calls && *calls > 0);
                        if blocked {
                            ui.colored_label(ui.visuals().warn_fg_color, tw(W::DelCallsNeeded));
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if super::kit::primary(ui, tw(W::DelGo), !blocked && !nothing).clicked()
                            {
                                go = true;
                            }
                            if ui.button(tw(W::DupCancel)).clicked() {
                                cancel = true;
                            }
                        });
                    }
                    DeleteAsk::Targets {
                        names,
                        unused,
                        moves,
                    } => {
                        ui.label(fill(tw(W::DelTargetsUsed), &[&short(names), &*moves]));
                        ui.add_space(6.0);
                        if super::kit::primary(
                            ui,
                            &fill(tw(W::DelTargetsWithMoves), &[&names.len(), &*moves]),
                            true,
                        )
                        .clicked()
                        {
                            go = true;
                        }
                        if ui
                            .add_enabled(
                                !unused.is_empty(),
                                egui::Button::new(fill(tw(W::DelTargetsUnused), &[&unused.len()])),
                            )
                            .clicked()
                        {
                            done = Some(vec![
                                Call::new("target.delete").with("targets", unused.join(",")),
                            ]);
                        }
                        ui.add_space(4.0);
                        if ui.button(tw(W::DupCancel)).clicked() {
                            cancel = true;
                        }
                    }
                }
            });
        if go {
            done = ask.answer();
        }
        if let Some(calls) = done {
            self.delete_go(calls);
        } else if open && !cancel {
            self.delete_ask = Some(ask);
        }
    }

    /// Run a delete question's answer: nothing stays picked or selected,
    /// the selected path stays in range.
    pub(super) fn delete_go(&mut self, calls: Vec<Call>) {
        self.work.tree_pick = None;
        self.automation.state.selection.clear();
        self.run_calls(calls);
        let n = self.automation.state.program.paths.len();
        self.work.selected_path = self.work.selected_path.min(n.saturating_sub(1));
        self.after_change();
    }
}
