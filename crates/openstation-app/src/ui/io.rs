//! The I/O tab (Simulation ▸ I/O): the simulated I/O of the station or the
//! opened backup, in one window for both ([`crate::io`]).
//!
//! - Signals: the merged list (a station's own signals; a backup's EIO.cfg
//!   rows and the ones added), with type, start value, where each comes
//!   from, what uses it, its value now and its problems; add, change and
//!   delete act on every ticked signal at once. "Now" is the controller's
//!   live value while its run goes on (the Controller tab's Start: each
//!   input a scripted input sets shows when the run's virtual time reaches
//!   it), else the last run's value at the playback time. Under the table a
//!   signal is set by hand on the controller's loaded program (`io.force`).
//! - Scripted inputs: the list with numbers, a one-line editor for a timed
//!   input and one for a reaction.
//! - The automatic answer to waits.
//! - The last run's I/O trace and trap routines, with the interrupts that
//!   waited in the queue or were ignored while asleep, and their count.
//!
//! Every button runs an `io.*` command of the engine through the window's
//! command path ([`OpenStationApp::run_call`]): one undo step each, shown
//! in the Command line; nothing here changes the model itself.

use super::OpenStationApp;
use super::cell::CellTab;
use super::kit;
use super::shell::fill;
use crate::api::Call;
use crate::i18n::{CellText as C, WorkText as W, tc, tw};
use crate::io::{self, RowSource, SignalLine, Use};
use crate::program::Simulation;
use crate::state::AppState;
use eframe::egui;
use std::collections::BTreeSet;
use virtual_controller::exec::RunReport;

/// A signal that is on at the playback time.
const COLOR_SIGNAL_ON: egui::Color32 = egui::Color32::from_rgb(90, 220, 110);
/// Height of the signal table before it scrolls, points.
const TABLE_HEIGHT: f32 = 320.0;
/// Height of the last run's trace before it scrolls, points.
const TRACE_HEIGHT: f32 = 220.0;
/// Width of a number field, points.
const NUM_W: f32 = 48.0;
/// Width of a signal-name field, points.
const NAME_W: f32 = 96.0;

/// Which occurrences of the watched change a reaction answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Which {
    #[default]
    Every,
    Nth,
    From,
}

/// What the program's signal instructions were found for; they are found
/// again when any of it changes (a station's are in its built RAPID code).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UsesKey {
    uid: crate::clipboard::StationUid,
    generation: u64,
    cell: Option<u64>,
    /// A hash of the station's RAPID text: an edit that keeps its length
    /// or skips the journal still finds the uses again.
    rapid: Option<u64>,
    robot: bool,
    paths: usize,
}

/// What the I/O tab keeps between frames: typed fields, ticked rows, the
/// last refusal and two caches.
#[derive(Default)]
pub(super) struct IoUi {
    /// The station or backup all of this belongs to: another one opened
    /// starts the tab afresh (its rules number from 1 again).
    source: Option<crate::clipboard::StationUid>,
    /// Ticked signals, by name in lower case.
    selected: BTreeSet<String>,
    add_names: String,
    add_kind: usize,
    add_initial: String,
    add_min: String,
    add_max: String,
    add_bits: String,
    edit_initial: String,
    edit_kind: usize,
    edit_min: String,
    edit_max: String,
    edit_bits: String,
    /// Ticked scripted inputs, by number.
    rules_selected: BTreeSet<u32>,
    at_t: String,
    at_signal: String,
    at_value: String,
    react_when: String,
    react_becomes: String,
    react_after: String,
    react_signal: String,
    react_value: String,
    react_which: Which,
    react_n: String,
    answer_text: String,
    /// The answer field holds a typed value not yet applied.
    answer_dirty: bool,
    /// The last command's refusal, shown in the tab until the next success.
    error: Option<String>,
    /// The last Delete was refused because scripted inputs use the signals.
    delete_refused: bool,
    uses: Option<(UsesKey, Vec<Use>)>,
    /// The last run's trace as lines and its held interrupts' counts, by
    /// the run's id: worked out once per run, not on every frame.
    trace: Option<(u64, Vec<String>, io::InterruptCounts)>,
    /// The widest value text the last run sets, by the run's id: worked
    /// out once per run (see [`now_width`]).
    now_run: Option<(u64, String)>,
    /// The widest text the signal table's Now column took last frame.
    now_widest: String,
    /// The hash of the open program's text, by what it was worked out for:
    /// the controller's live values are shown only for the program it
    /// loaded from that text.
    open_hash: Option<(UsesKey, Option<[u8; 32]>)>,
    /// The signal to set by hand on the controller, and its value.
    force_signal: String,
    force_value: String,
}

/// The controller's live signal values, while the I/O tab shows them.
pub(super) struct Live {
    /// The controller's virtual time, s.
    pub t: f64,
    /// Every signal of the loaded program with its value then.
    pub values: Vec<(String, f64)>,
}

impl Live {
    /// The live value of `name` (matched without regard to case).
    fn value(&self, name: &str) -> Option<f64> {
        self.values
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| *v)
    }
}

/// What to tidy after a command of the tab succeeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    Nothing,
    Added,
    Deleted,
    RulesDeleted,
    AtAdded,
    ReactAdded,
    Answered,
}

/// The id of one of the tab's text fields (`add_names`, `add_initial`,
/// `edit_initial`, `edit_min`, `edit_max`, `edit_bits`, `at_t`,
/// `at_signal`, `at_value`, `react_when`,
/// `react_becomes`, `react_after`, `react_signal`, `react_value`,
/// `react_n`, `answer`, `force_signal`, `force_value`), for window tests.
pub(super) fn field(which: &str) -> egui::Id {
    egui::Id::unique(("io_tab_field", which))
}

/// A one-line text field with an id and a hint.
fn text_field(
    ui: &mut egui::Ui,
    text: &mut String,
    id: &str,
    hint: &str,
    w: f32,
) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(text)
            .id(field(id))
            .hint_text(hint)
            .desired_width(w),
    )
}

/// Enter was pressed in this field.
fn entered(ui: &egui::Ui, r: &egui::Response) -> bool {
    r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

/// A field for a signal name, with a list of the known names beside it.
fn signal_field(ui: &mut egui::Ui, text: &mut String, id: &str, names: &[String]) {
    text_field(ui, text, id, tw(W::IoTabSignalHint), NAME_W);
    if names.is_empty() {
        return;
    }
    egui::ComboBox::from_id_salt(("io_tab_pick", id))
        .selected_text("…")
        .width(24.0)
        .show_ui(ui, |ui| {
            for n in names {
                if ui
                    .selectable_label(text.eq_ignore_ascii_case(n), n)
                    .clicked()
                {
                    n.clone_into(text);
                }
            }
        })
        .response
        .on_hover_text(tw(W::IoTabPickTip));
}

/// The automatic answer as one line of a Run tab (a station's and a
/// backup's alike), with a button to the I/O tab, where it is changed: the
/// I/O tab is its only editor, so nothing else can write it back. True
/// when the button was clicked.
pub(super) fn answer_line(ui: &mut egui::Ui, current: Option<f64>) -> bool {
    let mut open = false;
    ui.horizontal_wrapped(|ui| {
        let text = match current {
            Some(s) => fill(tw(W::IoTabAnswerIs), &[&io::fmt_value(s)]),
            None => tw(W::IoTabAnswerOff).to_owned(),
        };
        ui.label(text).on_hover_text(tw(W::IoTabAnswerTip));
        open = ui
            .small_button(tw(W::IoTabAnswerChange))
            .on_hover_text(tw(W::IoTabButtonTip))
            .clicked();
    });
    open
}

/// The automatic answer that a run of what is open uses: a backup's own
/// setting, else the station's I/O model's.
pub(super) fn current_answer(state: &AppState) -> Option<f64> {
    match &state.cell {
        Some(c) => c.response_s,
        None => state.io.answer_s,
    }
}

/// `call` with `key=value` when the typed value is not blank.
fn with_typed(call: Call, key: &str, value: &str) -> Call {
    let v = value.trim();
    if v.is_empty() {
        call
    } else {
        call.with(key, v)
    }
}

impl OpenStationApp {
    /// The Simulation section's sub-tabs, Run and I/O, the same for a
    /// station and an opened backup. True when I/O is chosen (the caller
    /// then draws [`OpenStationApp::io_tab`] in place of its Run body).
    pub(super) fn simulation_tabs(&mut self, ui: &mut egui::Ui) -> bool {
        if !matches!(self.cell_ui.tab, CellTab::Run | CellTab::Io) {
            self.cell_ui.tab = CellTab::Run;
        }
        let subs = [(CellTab::Run, tc(C::TabRun)), (CellTab::Io, tc(C::TabIo))];
        kit::segmented(ui, &mut self.cell_ui.tab, &subs);
        ui.add_space(6.0);
        self.cell_ui.tab == CellTab::Io
    }

    /// Show the I/O tab, as the Controller's I/O button and a click on the
    /// sub-tab do: the Simulation section with I/O chosen.
    pub(super) fn show_io_tab(&mut self) {
        self.ribbon = super::ribbon::RibbonTab::Simulation;
        self.station_tab = super::StationTab::Simulation;
        self.cell_ui.tab = CellTab::Io;
        self.show_properties = true;
    }

    /// `--demo-menu io`: signals and scripted inputs set up through the
    /// `io.*` commands, a run, and the I/O tab shown (the demo station, or
    /// an opened backup such as `--sample-cell`).
    pub(super) fn demo_io(&mut self) {
        let lines: &[&str] = if self.automation.state.cell.is_some() {
            &[
                "io.signal.add names=diDoorClosed type=di initial=1",
                "io.react when=doTorch becomes=1 after=0.2 signal=diArcOk value=1",
                "simulate",
            ]
        } else {
            &[
                "io.signal.add names=doGripper type=do",
                "io.signal.add names=diPartPresent type=di",
                "io.at t=0.5 signal=diPartPresent value=1",
                "io.answer s=0.3",
                "simulate",
            ]
        };
        let calls: Vec<Call> = lines.iter().filter_map(|l| Call::parse(l).ok()).collect();
        self.run_calls(calls);
        self.show_io_tab();
    }

    /// What the program's signal instructions and its text depend on.
    fn io_key(&self) -> UsesKey {
        let state = &self.automation.state;
        UsesKey {
            uid: state.uid,
            generation: state.journal.generation(),
            cell: state
                .cell
                .as_ref()
                .map(crate::imported::ImportedCell::revision),
            rapid: state.rapid.as_ref().map(|r| {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                r.text.hash(&mut h);
                h.finish()
            }),
            robot: state.robot.is_some(),
            paths: state.program.paths.len(),
        }
    }

    /// The program's signal instructions, found again only when the
    /// station or backup changed.
    fn io_uses(&mut self, key: UsesKey) -> Vec<Use> {
        match &self.io_ui.uses {
            Some((k, uses)) if *k == key => uses.clone(),
            _ => {
                let uses = io::uses(&self.automation.state);
                self.io_ui.uses = Some((key, uses.clone()));
                uses
            }
        }
    }

    /// The controller's live signal values, when the Now column shows them:
    /// while the open program, loaded in the controller, runs or stands
    /// stopped in the middle of its run (not before its start, nor after
    /// its end, when the run played back has the values). The open
    /// program's hash is worked out again only when the program changed;
    /// a frame reads the host's view and nothing that grows with the run.
    fn io_live(&mut self, key: UsesKey) -> Option<Live> {
        let handle = self.automation.controller.handle()?.clone();
        let state = handle.state();
        let mid_run = state.exec == controller_api::ExecState::Running
            || (handle.log_len() > 0
                && !matches!(
                    state.cause,
                    Some(
                        controller_api::StopCause::ProgramEnd
                            | controller_api::StopCause::Error(_)
                            | controller_api::StopCause::Cycle
                    )
                ));
        if !state.loaded || !mid_run {
            return None;
        }
        let source = handle.source()?;
        if source.backup != self.automation.state.cell.is_some() {
            return None;
        }
        let open = match &self.io_ui.open_hash {
            Some((k, hash)) if *k == key => *hash,
            _ => {
                let hash = crate::vcbuild::open_source_hash(&self.automation.state);
                self.io_ui.open_hash = Some((key, hash));
                hash
            }
        };
        (open == Some(source.hash)).then(|| Live {
            t: state.virtual_time_s.unwrap_or(0.0),
            values: handle.signal_values(),
        })
    }

    /// The I/O tab's body (see the module comment).
    pub(super) fn io_tab(&mut self, ui: &mut egui::Ui) {
        // Ticks, typed values and a refusal belong to what was open.
        let uid = self.automation.state.uid;
        if self.io_ui.source != Some(uid) {
            self.io_ui = IoUi {
                source: Some(uid),
                ..IoUi::default()
            };
        }
        let key = self.io_key();
        let uses = self.io_uses(key);
        let live = self.io_live(key);
        let loaded = self
            .automation
            .controller
            .handle()
            .is_some_and(|h| h.state().loaded);
        let lines = io::lines_with(&self.automation.state, &uses);
        let mut acts: Vec<(Call, After)> = Vec::new();
        let mut show: Option<usize> = None;
        {
            let Self {
                automation, io_ui, ..
            } = self;
            let state = &automation.state;
            let sim = automation.last_sim.as_ref();
            let play_t = automation.playback.t;
            if let Some(e) = &io_ui.error {
                ui.colored_label(ui.visuals().warn_fg_color, e.as_str());
                ui.add_space(4.0);
            }
            kit::card(ui, tw(W::IoTabSignals), |ui| {
                signals_card(
                    ui,
                    state,
                    Now {
                        sim,
                        play_t,
                        live: live.as_ref(),
                    },
                    &lines,
                    uses.len(),
                    io_ui,
                    &mut acts,
                    &mut show,
                );
                force_line(ui, &lines, loaded, io_ui, &mut acts);
            });
            kit::card(ui, tw(W::IoTabRules), |ui| {
                rules_card(ui, state, &lines, io_ui, &mut acts);
            });
            kit::card(ui, tw(W::IoTabAnswerTitle), |ui| {
                answer_card(ui, state, io_ui, &mut acts);
            });
            kit::card(ui, tw(W::IoTabTraceTitle), |ui| {
                trace_card(ui, sim, io_ui);
            });
        }
        for (call, after) in acts {
            self.io_act(&call, after);
        }
        if let Some(module) = show {
            self.cell_ui.show_module(module);
        }
    }

    /// Run one of the tab's commands through the window and tidy after it.
    fn io_act(&mut self, call: &Call, after: After) {
        match self.run_call(call) {
            Ok(_) => {
                let iu = &mut self.io_ui;
                iu.error = None;
                iu.delete_refused = false;
                match after {
                    After::Nothing => {}
                    After::Added => {
                        iu.add_names.clear();
                    }
                    After::Deleted => iu.selected.clear(),
                    After::RulesDeleted => iu.rules_selected.clear(),
                    After::AtAdded => {
                        iu.at_t.clear();
                        iu.at_value.clear();
                    }
                    After::ReactAdded => {
                        iu.react_becomes.clear();
                        iu.react_value.clear();
                    }
                    After::Answered => iu.answer_dirty = false,
                }
            }
            Err(e) => {
                let iu = &mut self.io_ui;
                iu.error = Some(e.message);
                // A delete of signals that scripted inputs use: offer the
                // delete with them (the command's rules=true).
                iu.delete_refused = after == After::Deleted
                    && call.get("rules").is_none()
                    && {
                        let names: Vec<&str> = call
                            .get("names")
                            .unwrap_or_default()
                            .split(',')
                            .map(str::trim)
                            .collect();
                        self.automation.state.io.rules.iter().any(|r| {
                        let named = |n: &str| names.iter().any(|m| m.eq_ignore_ascii_case(n));
                        named(&r.signal)
                            || matches!(&r.trigger, virtual_controller::io::Trigger::When { signal, .. } if named(signal))
                    })
                    };
            }
        }
    }
}

/// What the Now column shows: the controller's live values while its run
/// goes on ([`Live`]), else the last run's values at the playback time.
#[derive(Clone, Copy)]
struct Now<'a> {
    sim: Option<&'a Simulation>,
    play_t: f64,
    live: Option<&'a Live>,
}

/// The line under the signal table that sets a signal by hand on the
/// controller's loaded program (`io.force`): offered while a program is
/// loaded (the Controller tab's Load or Start), so that what a cell would
/// do to an input can be done to a run that goes on.
fn force_line(
    ui: &mut egui::Ui,
    lines: &[SignalLine],
    loaded: bool,
    iu: &mut IoUi,
    acts: &mut Vec<(Call, After)>,
) {
    let names: Vec<String> = lines
        .iter()
        .filter(|l| l.name != io::SETUP_LINE)
        .map(|l| l.name.clone())
        .collect();
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(loaded, |ui| {
            ui.label(tw(W::IoTabForceLabel))
                .on_hover_text(tw(W::IoTabForceTip));
            signal_field(ui, &mut iu.force_signal, "force_signal", &names);
            ui.label(tw(W::IoTabTo));
            let r = text_field(ui, &mut iu.force_value, "force_value", "1", NUM_W);
            let go = ui
                .button(tw(W::IoTabForceButton))
                .on_hover_text(tw(W::IoTabForceTip))
                .clicked()
                || entered(ui, &r);
            if go {
                let call = with_typed(Call::new("io.force"), "signal", &iu.force_signal);
                acts.push((with_typed(call, "value", &iu.force_value), After::Nothing));
            }
        });
    });
    if !loaded {
        ui.label(egui::RichText::new(tw(W::IoTabForceHint)).small().weak());
    }
}

/// The Signals card: summary, problems, the table, the ticked signals'
/// changes and the Add line.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn signals_card(
    ui: &mut egui::Ui,
    state: &AppState,
    now: Now<'_>,
    lines: &[SignalLine],
    n_uses: usize,
    iu: &mut IoUi,
    acts: &mut Vec<(Call, After)>,
    show: &mut Option<usize>,
) {
    let cell = state.cell.as_ref();
    let listed = lines.iter().filter(|l| l.row.is_some()).count();
    let with_problems = lines.iter().filter(|l| !l.problems.is_empty()).count();
    ui.label(fill(
        tw(W::IoTabSummary),
        &[&listed, &n_uses, &with_problems],
    ));
    let hint = if cell.is_some() {
        tw(W::IoTabBackupHint)
    } else {
        tw(W::IoTabStationHint)
    };
    ui.label(egui::RichText::new(hint).small().weak());
    if cell.is_some_and(|c| c.io.is_none()) {
        ui.colored_label(ui.visuals().warn_fg_color, tc(C::IoNoEio));
    }

    // Where a signal is first written in the backup (Show opens it).
    let first_use = |name: &str| {
        cell.and_then(|c| {
            c.build
                .signal_uses
                .iter()
                .find(|u| u.signal.eq_ignore_ascii_case(name) && u.at.is_some())
                .and_then(|u| u.at)
        })
    };

    // Problems first, in full.
    if with_problems > 0 {
        ui.add_space(4.0);
        ui.strong(tw(W::IoTabProblems));
        for l in lines.iter().filter(|l| !l.problems.is_empty()) {
            for p in &l.problems {
                ui.horizontal(|ui| {
                    if let Some(at) = first_use(&l.name)
                        && ui.small_button(tc(C::IoShow)).clicked()
                    {
                        *show = Some(at.module);
                    }
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        fill(tw(W::IoTabProblemRow), &[&l.name, p]),
                    );
                });
            }
        }
    }

    // Ticked names that are gone are forgotten.
    iu.selected.retain(|s| {
        lines
            .iter()
            .any(|l| l.row.is_some() && l.name.eq_ignore_ascii_case(s))
    });

    ui.add_space(4.0);
    let table: Vec<&SignalLine> = lines.iter().filter(|l| l.name != io::SETUP_LINE).collect();
    if table.is_empty() {
        ui.label(egui::RichText::new(tw(W::IoTabNone)).weak());
    } else {
        let now_w = now_width(ui, now, &table, iu);
        // Wider than a narrow panel: the table scrolls sideways on its own,
        // with a solid bar under it, so that the cut columns show they are
        // there (a floating bar shows only under the pointer).
        ui.scope(|ui| {
            ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
            egui::ScrollArea::both()
                .id_salt("io_tab_table")
                .max_height(TABLE_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Grid::new("io_tab_grid")
                        .striped(true)
                        .num_columns(7)
                        .show(ui, |ui| {
                            ui.strong(tc(C::IoSignal));
                            ui.strong(tc(C::IoType));
                            ui.strong(tw(W::IoTabStartsAt));
                            // The header holds the column at the run's
                            // widest value.
                            ui.scope(|ui| {
                                ui.set_min_width(now_w);
                                ui.strong(tc(C::IoNow));
                            });
                            ui.strong(tw(W::IoTabFrom));
                            ui.strong(tw(W::IoTabUsedBy));
                            ui.strong(tw(W::IoTabProblem));
                            ui.end_row();
                            for l in &table {
                                signal_row(ui, state, now, l, iu);
                                ui.end_row();
                            }
                        });
                });
        });
        match now.live {
            Some(live) => {
                ui.label(
                    egui::RichText::new(fill(tw(W::IoTabLiveHint), &[&format!("{:.3}", live.t)]))
                        .small(),
                );
            }
            None => {
                ui.label(egui::RichText::new(tc(C::IoNowHint)).small().weak());
            }
        }
    }

    // What the ticked signals get, all at once.
    ui.add_space(4.0);
    let picked_lines: Vec<(&SignalLine, &io::SignalRow)> = lines
        .iter()
        .filter(|l| iu.selected.contains(&l.name.to_ascii_lowercase()))
        .filter_map(|l| l.row.as_ref().map(|r| (l, r)))
        .collect();
    let picked: Vec<String> = picked_lines.iter().map(|(l, _)| l.name.clone()).collect();
    let picked_rows: Vec<&io::SignalRow> = picked_lines.iter().map(|(_, r)| *r).collect();
    // Limits and a width are the station's own signals' (a backup's
    // EIO.cfg signals keep theirs): offered when every ticked one is such
    // an analog, or such a group, signal.
    let own_and = |f: fn(virtual_controller::io::SignalKind) -> bool| {
        !picked_rows.is_empty()
            && picked_rows
                .iter()
                .all(|r| r.source == RowSource::Station && r.kind.is_some_and(f))
    };
    let picked_analog = own_and(virtual_controller::io::SignalKind::is_analog);
    let picked_group = own_and(virtual_controller::io::SignalKind::is_group);
    if picked.is_empty() {
        ui.label(egui::RichText::new(tw(W::IoTabSelectHint)).small().weak());
    } else {
        let names = picked.join(",");
        ui.horizontal_wrapped(|ui| {
            ui.label(fill(tw(W::IoTabSelected), &[&picked.len()]));
            let r = text_field(
                ui,
                &mut iu.edit_initial,
                "edit_initial",
                tw(W::IoTabStartsAt),
                NUM_W,
            );
            if ui.button(tw(W::IoTabSetStart)).clicked() || entered(ui, &r) {
                acts.push((
                    with_typed(
                        Call::new("io.signal.edit").with("names", &names),
                        "initial",
                        &iu.edit_initial,
                    ),
                    After::Nothing,
                ));
            }
            kind_combo(ui, "io_tab_edit_kind", &mut iu.edit_kind);
            if ui.button(tw(W::IoTabChangeType)).clicked() {
                acts.push((
                    Call::new("io.signal.edit")
                        .with("names", &names)
                        .with("type", kind_word(iu.edit_kind)),
                    After::Nothing,
                ));
            }
            if picked_analog {
                ui.label(tw(W::IoTabMin));
                let a = text_field(ui, &mut iu.edit_min, "edit_min", "", NUM_W);
                ui.label(tw(W::IoTabMax));
                let b = text_field(ui, &mut iu.edit_max, "edit_max", "", NUM_W);
                if ui.button(tw(W::IoTabSetLimits)).clicked() || entered(ui, &a) || entered(ui, &b)
                {
                    let call = Call::new("io.signal.edit").with("names", &names);
                    let call = with_typed(call, "min", &iu.edit_min);
                    acts.push((with_typed(call, "max", &iu.edit_max), After::Nothing));
                }
            }
            if picked_group {
                ui.label(tw(W::IoTabBits));
                let r = text_field(ui, &mut iu.edit_bits, "edit_bits", "", NUM_W);
                if ui.button(tw(W::IoTabSetBits)).clicked() || entered(ui, &r) {
                    acts.push((
                        with_typed(
                            Call::new("io.signal.edit").with("names", &names),
                            "bits",
                            &iu.edit_bits,
                        ),
                        After::Nothing,
                    ));
                }
            }
            if ui.button(tw(W::IoTabDelete)).clicked() {
                acts.push((
                    Call::new("io.signal.delete").with("names", &names),
                    After::Deleted,
                ));
            }
            if iu.delete_refused && ui.button(tw(W::IoTabDeleteWithRules)).clicked() {
                acts.push((
                    Call::new("io.signal.delete")
                        .with("names", &names)
                        .with("rules", "true"),
                    After::Deleted,
                ));
            }
        });
    }

    // Add signals.
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(tw(W::IoTabAddLabel));
        let r = text_field(
            ui,
            &mut iu.add_names,
            "add_names",
            tw(W::IoTabNamesHint),
            NAME_W * 1.6,
        );
        let mut go = entered(ui, &r);
        ui.label(tw(W::IoTabTypeLabel));
        kind_combo(ui, "io_tab_add_kind", &mut iu.add_kind);
        ui.label(tw(W::IoTabStartsAt));
        text_field(ui, &mut iu.add_initial, "add_initial", "0", NUM_W);
        let kind = io::kind_of_word(kind_word(iu.add_kind));
        let analog = kind.is_some_and(virtual_controller::io::SignalKind::is_analog);
        let group = kind.is_some_and(virtual_controller::io::SignalKind::is_group);
        if analog {
            ui.label(tw(W::IoTabMin));
            text_field(ui, &mut iu.add_min, "add_min", "", NUM_W);
            ui.label(tw(W::IoTabMax));
            text_field(ui, &mut iu.add_max, "add_max", "", NUM_W);
        }
        if group {
            ui.label(tw(W::IoTabBits));
            text_field(ui, &mut iu.add_bits, "add_bits", "23", NUM_W);
        }
        go |= ui.button(tw(W::IoTabAddSignals)).clicked();
        if go {
            let names: Vec<&str> = iu
                .add_names
                .split(',')
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .collect();
            let mut call = Call::new("io.signal.add")
                .with("names", names.join(","))
                .with("type", kind_word(iu.add_kind));
            call = with_typed(call, "initial", &iu.add_initial);
            if analog {
                call = with_typed(call, "min", &iu.add_min);
                call = with_typed(call, "max", &iu.add_max);
            }
            if group {
                call = with_typed(call, "bits", &iu.add_bits);
            }
            acts.push((call, After::Added));
        }
    });
}

/// The kind word at `i` of [`io::KIND_WORDS`].
fn kind_word(i: usize) -> &'static str {
    io::KIND_WORDS.get(i).copied().unwrap_or("di")
}

/// A choice of the six kinds, by their words (DI, DO, AI, AO, GI, GO).
fn kind_combo(ui: &mut egui::Ui, salt: &str, kind: &mut usize) {
    egui::ComboBox::from_id_salt(salt)
        .selected_text(kind_word(*kind).to_ascii_uppercase())
        .width(52.0)
        .show_ui(ui, |ui| {
            for (i, w) in io::KIND_WORDS.iter().enumerate() {
                ui.selectable_value(kind, i, w.to_ascii_uppercase());
            }
        });
}

/// The Now column's width for the whole run: the widest text it can show,
/// a value the run sets (with its "answered" mark) or a value a signal
/// starts with; 0 before a run. The grid places each cell by the last
/// frame's column widths, so a value that grew while the playback moved
/// ran into the From column for a frame; with one width per run it cannot,
/// and a frame in which the width changes (a new run, an edited start
/// value) is laid out again before it is shown.
///
/// While the controller's values are shown live, the widest is that of the
/// values it has now (one per signal), so the column grows when a wider
/// value comes and that frame is laid out again.
fn now_width(ui: &egui::Ui, now: Now<'_>, table: &[&SignalLine], iu: &mut IoUi) -> f32 {
    let mut widest = match (now.live, now.sim) {
        (Some(live), _) => {
            let mut w = String::new();
            for (_, v) in &live.values {
                keep_wider(&mut w, io::fmt_value(*v));
            }
            // Never narrower than the run played back last asked for.
            if let Some((_, run)) = &iu.now_run {
                keep_wider(&mut w, run.clone());
            }
            w
        }
        (None, Some(sim)) => {
            let key = sim.run_id();
            if iu.now_run.as_ref().is_none_or(|(k, _)| *k != key) {
                iu.now_run = Some((key, widest_set_value(&sim.report)));
            }
            iu.now_run
                .as_ref()
                .map(|(_, w)| w.clone())
                .unwrap_or_default()
        }
        (None, None) => return 0.0,
    };
    for l in table {
        keep_wider(
            &mut widest,
            io::fmt_value(l.row.as_ref().map_or(0.0, |r| r.initial)),
        );
    }
    if widest != iu.now_widest {
        iu.now_widest.clone_from(&widest);
        ui.ctx()
            .request_discard("the I/O table's Now column changed width");
    }
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    ui.painter()
        .layout_no_wrap(widest, font, egui::Color32::PLACEHOLDER)
        .size()
        .x
}

/// The widest value text a run sets, as the Now column writes it: inputs
/// the simulator set carry the "answered" mark.
fn widest_set_value(rep: &RunReport) -> String {
    let mut widest = String::new();
    for e in &rep.io_trace {
        let v = io::fmt_value(e.value);
        keep_wider(
            &mut widest,
            if e.simulated {
                fill(tc(C::IoSimulated), &[&v])
            } else {
                v
            },
        );
    }
    widest
}

/// `s` in place of `widest` when it has more characters (the Now column's
/// texts are monospace).
fn keep_wider(widest: &mut String, s: String) {
    if s.chars().count() > widest.chars().count() {
        *widest = s;
    }
}

/// One row of the signal table: signal, type, start value, value now,
/// where from, used by, problem.
fn signal_row(ui: &mut egui::Ui, state: &AppState, now: Now<'_>, l: &SignalLine, iu: &mut IoUi) {
    let report = now.sim.map(|s| &s.report);
    let play_t = now.play_t;
    let cell = state.cell.as_ref();
    let weak_dash = |ui: &mut egui::Ui| {
        ui.label(egui::RichText::new("–").weak());
    };
    // Signal (ticked to act on it), type, start value.
    match &l.row {
        Some(row) => {
            let key = l.name.to_ascii_lowercase();
            let mut on = iu.selected.contains(&key);
            if ui
                .checkbox(&mut on, egui::RichText::new(&l.name).monospace())
                .changed()
            {
                if on {
                    iu.selected.insert(key);
                } else {
                    iu.selected.remove(&key);
                }
                // Delete with their scripted inputs was offered for the
                // signals ticked before.
                iu.delete_refused = false;
            }
            if row.kind.is_some() {
                ui.label(&row.type_label);
            } else {
                ui.colored_label(ui.visuals().warn_fg_color, &row.type_label);
            }
            let v = io::fmt_value(row.initial);
            if row.overridden {
                ui.label(fill(tw(W::IoTabSetHere), &[&v]));
            } else {
                ui.label(v);
            }
        }
        None => {
            ui.label(egui::RichText::new(&l.name).monospace().weak());
            ui.colored_label(ui.visuals().warn_fg_color, tw(W::IoTabNotListed));
            weak_dash(ui);
        }
    }
    // The controller's value now while its run goes on (a signal it has
    // not changed has the value it starts with); else the value at the
    // playback time: the last change at or before it, else the value it
    // starts with.
    match (now.live, report) {
        (Some(live), _) => {
            let v = live
                .value(&l.name)
                .unwrap_or_else(|| l.row.as_ref().map_or(0.0, |r| r.initial));
            let text = egui::RichText::new(io::fmt_value(v)).monospace();
            if v != 0.0 {
                ui.colored_label(COLOR_SIGNAL_ON, text);
            } else {
                ui.label(text);
            }
        }
        (None, Some(rep)) => {
            let initial = l.row.as_ref().map_or(0.0, |r| r.initial);
            let (v, by) = io::value_at(rep, &l.name, play_t, initial);
            let text = io::fmt_value(v);
            match by {
                Some(e) => {
                    let text = egui::RichText::new(if e.simulated {
                        fill(tc(C::IoSimulated), &[&text])
                    } else {
                        text
                    })
                    .monospace();
                    if v != 0.0 {
                        ui.colored_label(COLOR_SIGNAL_ON, text);
                    } else {
                        ui.label(text);
                    }
                }
                None => {
                    ui.label(egui::RichText::new(text).monospace().weak());
                }
            }
        }
        (None, None) => weak_dash(ui),
    }
    // Where it comes from.
    match l.row.as_ref().map(|r| r.source) {
        Some(RowSource::Eio) => {
            let device = cell
                .and_then(|c| c.io.as_ref())
                .and_then(|io| io.signal(&l.name))
                .and_then(|s| s.device.clone());
            match device {
                Some(d) => ui.label(fill(tw(W::IoTabFromEioDevice), &[&d])),
                None => ui.label(tw(W::IoTabFromEio)),
            };
        }
        Some(RowSource::Station) => {
            ui.label(tw(W::IoTabFromStation));
        }
        None => weak_dash(ui),
    }
    // Used by: the instructions; in a backup the places on hover.
    if l.used_by.is_empty() {
        ui.label(egui::RichText::new(tc(C::IoUnused)).weak());
    } else {
        let r = ui.label(l.used_by.join(", "));
        if let Some(c) = cell {
            let places: Vec<String> = c
                .build
                .signal_uses
                .iter()
                .filter(|u| u.signal.eq_ignore_ascii_case(&l.name))
                .map(|u| format!("{}: {} {}", c.describe_at(u.at), u.instruction, u.signal))
                .collect();
            r.on_hover_text(places.join("\n"));
        }
    }
    if l.problems.is_empty() {
        ui.label("");
    } else {
        ui.colored_label(ui.visuals().warn_fg_color, tw(W::IoTabProblemMark))
            .on_hover_text(l.problems.join("\n"));
    }
}

/// The Scripted inputs card: the list and the two one-line editors.
fn rules_card(
    ui: &mut egui::Ui,
    state: &AppState,
    lines: &[SignalLine],
    iu: &mut IoUi,
    acts: &mut Vec<(Call, After)>,
) {
    ui.label(egui::RichText::new(tw(W::IoTabRulesHint)).small().weak());
    let rules = &state.io.rules;
    iu.rules_selected
        .retain(|id| rules.iter().any(|r| r.id == *id));
    if rules.is_empty() {
        ui.label(egui::RichText::new(tw(W::IoTabNoRules)).weak());
    } else {
        for r in rules {
            let mut on = iu.rules_selected.contains(&r.id);
            let text = fill(tw(W::IoTabRuleRow), &[&r.id, &io::rule_text(r)]);
            if ui.checkbox(&mut on, text).changed() {
                if on {
                    iu.rules_selected.insert(r.id);
                } else {
                    iu.rules_selected.remove(&r.id);
                }
            }
        }
        let any = !iu.rules_selected.is_empty();
        if ui
            .add_enabled(any, egui::Button::new(tw(W::IoTabDeleteRules)))
            .clicked()
        {
            let ids: Vec<String> = iu.rules_selected.iter().map(u32::to_string).collect();
            acts.push((
                Call::new("io.rule.delete").with("ids", ids.join(",")),
                After::RulesDeleted,
            ));
        }
    }
    let names: Vec<String> = lines
        .iter()
        .filter(|l| l.name != io::SETUP_LINE)
        .map(|l| l.name.clone())
        .collect();
    ui.add_space(4.0);
    // At [t] s set [signal] to [v].
    ui.horizontal_wrapped(|ui| {
        ui.label(tw(W::IoTabAt));
        text_field(ui, &mut iu.at_t, "at_t", "0", NUM_W);
        ui.label(tw(W::IoTabSecondsSet));
        signal_field(ui, &mut iu.at_signal, "at_signal", &names);
        ui.label(tw(W::IoTabTo));
        let r = text_field(ui, &mut iu.at_value, "at_value", "1", NUM_W);
        if ui.button(tw(W::IoTabAddAt)).clicked() || entered(ui, &r) {
            let mut call = with_typed(Call::new("io.at"), "t", &iu.at_t);
            call = with_typed(call, "signal", &iu.at_signal);
            call = with_typed(call, "value", &iu.at_value);
            acts.push((call, After::AtAdded));
        }
    });
    // When [signal] becomes [v], [s] s later set [signal] to [v] [which].
    ui.horizontal_wrapped(|ui| {
        ui.label(tw(W::IoTabWhen));
        signal_field(ui, &mut iu.react_when, "react_when", &names);
        ui.label(tw(W::IoTabBecomes));
        text_field(ui, &mut iu.react_becomes, "react_becomes", "1", NUM_W);
        text_field(ui, &mut iu.react_after, "react_after", "0", NUM_W);
        ui.label(tw(W::IoTabLaterSet));
        signal_field(ui, &mut iu.react_signal, "react_signal", &names);
        ui.label(tw(W::IoTabTo));
        text_field(ui, &mut iu.react_value, "react_value", "1", NUM_W);
        let which_text = |w: Which| match w {
            Which::Every => tw(W::IoTabEvery),
            Which::Nth => tw(W::IoTabOnlyNth),
            Which::From => tw(W::IoTabFromNth),
        };
        egui::ComboBox::from_id_salt("io_tab_react_which")
            .selected_text(which_text(iu.react_which))
            .show_ui(ui, |ui| {
                for w in [Which::Every, Which::Nth, Which::From] {
                    ui.selectable_value(&mut iu.react_which, w, which_text(w));
                }
            });
        if iu.react_which != Which::Every {
            ui.label(tw(W::IoTabNthLabel));
            text_field(ui, &mut iu.react_n, "react_n", "2", NUM_W);
        }
        if ui.button(tw(W::IoTabAddReact)).clicked() {
            let mut call = with_typed(Call::new("io.react"), "when", &iu.react_when);
            call = with_typed(call, "becomes", &iu.react_becomes);
            call = with_typed(call, "after", &iu.react_after);
            call = with_typed(call, "signal", &iu.react_signal);
            call = with_typed(call, "value", &iu.react_value);
            call = match iu.react_which {
                Which::Every => call,
                Which::Nth => with_typed(call, "nth", &iu.react_n),
                Which::From => with_typed(call, "from", &iu.react_n),
            };
            acts.push((call, After::ReactAdded));
        }
    });
}

/// The Automatic answer card: on or off, and its seconds.
fn answer_card(ui: &mut egui::Ui, state: &AppState, iu: &mut IoUi, acts: &mut Vec<(Call, After)>) {
    // A backup's answer is its own setting; a station's is in its I/O
    // model. This card is its only editor (the Run tabs show it).
    let current = current_answer(state);
    if !iu.answer_dirty {
        iu.answer_text = io::fmt_value(current.unwrap_or(crate::imported::DEFAULT_RESPONSE_S));
    }
    ui.horizontal_wrapped(|ui| {
        let mut on = current.is_some();
        if ui
            .checkbox(&mut on, tw(W::IoTabAnswerOn))
            .on_hover_text(tw(W::IoTabAnswerTip))
            .changed()
        {
            let call = if on {
                Call::new("io.answer").with("s", iu.answer_text.trim())
            } else {
                Call::new("io.answer").with("off", "true")
            };
            acts.push((call, After::Answered));
        }
        let r = text_field(ui, &mut iu.answer_text, "answer", "0.5", NUM_W);
        if r.changed() {
            iu.answer_dirty = true;
        }
        ui.label(tw(W::IoTabSeconds));
        let apply = ui
            .add_enabled(iu.answer_dirty, egui::Button::new(tw(W::IoTabApply)))
            .clicked();
        if iu.answer_dirty && (apply || entered(ui, &r)) {
            acts.push((
                Call::new("io.answer").with("s", iu.answer_text.trim()),
                After::Answered,
            ));
        }
    });
}

/// The Last run card: the I/O trace, trap routines and the interrupts that
/// waited or were ignored, in time order, with their counts.
fn trace_card(ui: &mut egui::Ui, sim: Option<&Simulation>, iu: &mut IoUi) {
    let Some(sim) = sim else {
        ui.label(egui::RichText::new(tw(W::IoTabNoRun)).weak());
        return;
    };
    let rep = &sim.report;
    let key = sim.run_id();
    if iu.trace.as_ref().is_none_or(|(k, _, _)| *k != key) {
        iu.trace = Some((key, io::trace_lines(rep), io::interrupt_counts(rep)));
    }
    let Some((_, lines, held)) = &iu.trace else {
        return;
    };
    ui.label(fill(
        tw(W::IoTabTraceCount),
        &[&rep.io_trace.len(), &rep.traps.len()],
    ));
    // The interrupts that did not run their trap routine when they came;
    // their lines are among the trace's.
    if *held != io::InterruptCounts::default() {
        ui.label(fill(
            tw(W::IoTabInterruptCount),
            &[&held.queued, &held.ignored],
        ));
    }
    if lines.is_empty() {
        ui.label(egui::RichText::new(tw(W::IoTabTraceEmpty)).weak());
        return;
    }
    let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
    egui::ScrollArea::vertical()
        .id_salt("io_tab_trace")
        .max_height(TRACE_HEIGHT)
        .show_rows(ui, row_h, lines.len(), |ui, range| {
            for l in lines.get(range).unwrap_or_default() {
                ui.monospace(l);
            }
        });
}
