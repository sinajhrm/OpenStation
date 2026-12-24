//! The Code tab: the program's RAPID modules in a full-size editor with
//! syntax colours, line numbers, IntelliSense (the program's procedures
//! and data from every module, then RAPID's instructions, functions, data
//! types and predefined data), go-to-definition across modules (F12),
//! find (Ctrl+F), formatting, and a check with clickable errors.
//!
//! Without a backup, the code is the program's synchronized RAPID module
//! (edits are kept with the station). With a backup, each module is edited
//! in a buffer and applied to the backup as one undoable edit.

use super::OpenStationApp;
use super::kit;
use super::shell::fill;
use crate::codeassist::{self, CodeIndex, Highlight, Symbol, SymbolKind};
use crate::i18n::{WorkText as W, tw};
use crate::program;
use eframe::egui;
use egui::text::{CCursor, CCursorRange};
use rapid_core::diag::{LineIndex, Severity};

/// A Code button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CodeAct {
    Check,
    Apply,
    Run,
    Complete,
    Find,
    Definition,
    Format,
    /// Open a module file into the editor.
    OpenFile,
    /// Save the module shown to a file.
    SaveFile,
}

/// One problem the check found.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct CodeProblem {
    pub module: usize,
    pub line: usize,
    pub error: bool,
    pub text: String,
}

/// The completion list.
#[derive(Debug, Clone, PartialEq)]
struct Popup {
    items: Vec<Symbol>,
    sel: usize,
    /// Byte range of the word being completed.
    start: usize,
    end: usize,
}

/// The Code tab's state.
#[derive(Debug, Clone, Default)]
pub(super) struct CodeUi {
    /// The module shown.
    pub module: usize,
    /// A backup's module texts being edited (index = module).
    buffers: Vec<String>,
    /// The backup revision the buffers were loaded from.
    loaded: Option<u64>,
    index: Option<CodeIndex>,
    index_dirty: bool,
    /// Byte offset of the cursor.
    cursor: usize,
    popup: Option<Popup>,
    open_popup: bool,
    pub find: String,
    find_open: bool,
    /// Put the cursor here (byte offset) and scroll to it.
    jump: Option<(usize, usize)>,
    pub problems: Option<Vec<CodeProblem>>,
    /// What the last Code → Station took and left in the code.
    pub sync_report: Option<crate::codesync::CodeSync>,
    /// A synchronization that would overwrite changes the other side does
    /// not have, waiting for the user to choose which side wins.
    pub sync_ask: Option<SyncAsk>,
    /// The controller's program and motion pointer in the module shown,
    /// as the last frame drew them.
    pub markers: CodeMarkers,
    /// Where the editor's right-click menu was opened (byte offset).
    menu_at: Option<usize>,
}

/// The rows of the module shown where the Code tab marks the controller's
/// program pointer (a yellow arrow) and motion pointer (a robot), read
/// from the controller's state each frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CodeMarkers {
    /// The module shown (an index into the Code tab's modules).
    pub module: usize,
    /// The program pointer's line (from 1), when it is in this module.
    pub pp: Option<u32>,
    /// The motion pointer's line (from 1), when it is in this module.
    pub mp: Option<u32>,
    /// A program is loaded, but the text shown is not the text it was
    /// loaded from: its lines would point elsewhere, so none is marked.
    pub stale: bool,
}

/// What the editor's right-click menu asked for.
enum CodeMenu {
    /// The program pointer to this line (from 1).
    PpHere(u32),
    /// Watch this name.
    Watch(String),
}

/// The line (from 1) of byte `at` of `text`.
fn line_of(text: &str, at: usize) -> u32 {
    let before = text.get(..at.min(text.len())).unwrap_or(text);
    u32::try_from(before.matches('\n').count() + 1).unwrap_or(u32::MAX)
}

/// A word that can name program data: a RAPID identifier (a letter, then
/// letters, digits and underscores).
fn is_identifier(word: &str) -> bool {
    let mut chars = word.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The module name of a Code tab module's file name (the name without its
/// extension), as the controller's pointers name modules.
fn module_stem(file: &str) -> &str {
    file.rsplit_once('.').map_or(file, |(stem, _)| stem)
}

/// Paint the program pointer's arrow in `rect` (one row of the gutter).
fn paint_pp_mark(painter: &egui::Painter, rect: egui::Rect) {
    let c = rect.center();
    let h = (rect.height() * 0.32).min(6.0);
    let points = vec![
        egui::pos2(c.x - h, c.y - h),
        egui::pos2(c.x + h, c.y),
        egui::pos2(c.x - h, c.y + h),
    ];
    painter.add(egui::Shape::convex_polygon(
        points,
        egui::Color32::from_rgb(240, 196, 25),
        egui::Stroke::new(1.0, egui::Color32::from_rgb(120, 90, 0)),
    ));
}

/// Paint the motion pointer's robot in `rect` (one row of the gutter): a
/// base, two links and the tool.
fn paint_mp_mark(painter: &egui::Painter, rect: egui::Rect) {
    let color = egui::Color32::from_rgb(70, 150, 230);
    let stroke = egui::Stroke::new(1.6, color);
    let s = (rect.height() * 0.4).min(6.0);
    let c = rect.center();
    let base = egui::pos2(c.x - s * 0.6, c.y + s);
    let elbow = egui::pos2(c.x - s * 0.4, c.y - s * 0.6);
    let wrist = egui::pos2(c.x + s * 0.8, c.y - s * 0.2);
    painter.line_segment(
        [
            egui::pos2(base.x - s * 0.5, base.y),
            egui::pos2(base.x + s * 0.5, base.y),
        ],
        stroke,
    );
    painter.line_segment([base, elbow], stroke);
    painter.line_segment([elbow, wrist], stroke);
    painter.circle_filled(elbow, 1.6, color);
    painter.circle_filled(wrist, 1.8, color);
}

/// A synchronization asked for while the side it overwrites has changes of
/// its own: the user chooses which side is the source of truth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SyncAsk {
    /// Synchronize to RAPID, with the code edited by hand since.
    ToRapid,
    /// Code to station, with the station changed since.
    ToStation,
}

fn color(h: Highlight, dark: bool) -> egui::Color32 {
    let rgb = egui::Color32::from_rgb;
    match (h, dark) {
        (Highlight::Keyword, true) => rgb(198, 120, 221),
        (Highlight::Keyword, false) => rgb(130, 40, 160),
        (Highlight::Comment, true) => rgb(106, 153, 85),
        (Highlight::Comment, false) => rgb(40, 120, 40),
        (Highlight::Str, true) => rgb(206, 145, 120),
        (Highlight::Str, false) => rgb(160, 60, 30),
        (Highlight::Number, true) => rgb(181, 206, 168),
        (Highlight::Number, false) => rgb(30, 110, 90),
        (Highlight::Builtin, true) => rgb(86, 156, 214),
        (Highlight::Builtin, false) => rgb(20, 80, 170),
        (Highlight::Declared, true) => rgb(220, 220, 170),
        (Highlight::Declared, false) => rgb(120, 90, 10),
        (Highlight::Plain, true) => rgb(212, 212, 212),
        (Highlight::Plain, false) => rgb(30, 30, 30),
    }
}

/// RAPID module files.
const RAPID_EXTENSIONS: [&str; 5] = ["mod", "modx", "sys", "sysx", "prg"];

/// A RAPID file's text: UTF-8, else ISO-8859-1 (what controllers write
/// beyond ASCII), with LF line ends kept as they are.
fn rapid_text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(t) => t.trim_start_matches('\u{feff}').to_owned(),
        Err(_) => bytes.iter().map(|b| char::from(*b)).collect(),
    }
}

fn byte_of_char(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(b, _)| b)
}

/// The name a RAPID text's `MODULE` line gives, if it starts with one.
fn module_name(text: &str) -> Option<String> {
    let mut words = text.split_whitespace();
    if !words.next()?.eq_ignore_ascii_case("MODULE") {
        return None;
    }
    let name: String = words
        .next()?
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    (!name.is_empty()).then_some(name)
}

fn char_of_byte(text: &str, byte: usize) -> usize {
    text.get(..byte.min(text.len()))
        .map_or(0, |t| t.chars().count())
}

impl OpenStationApp {
    /// The controller's pointers in module `module` (file `file`) of the
    /// Code tab, from the controller's state: marked only while the text
    /// shown is the text the program was loaded from (a station's code as
    /// the controller loaded it; a backup's module unchanged since the
    /// load, with nothing typed and not applied). A frame reads the state
    /// and compares one module's text, nothing that grows with the run.
    fn code_markers(&self, module: usize, file: &str) -> CodeMarkers {
        let mut markers = CodeMarkers {
            module,
            ..CodeMarkers::default()
        };
        let Some(handle) = self.automation.controller.handle() else {
            return markers;
        };
        let state = handle.state();
        let Some(source) = handle.source().filter(|_| state.loaded) else {
            return markers;
        };
        let same = match self.automation.state.cell.as_ref() {
            Some(cell) => {
                source.backup
                    && source
                        .job
                        .as_ref()
                        .is_some_and(|j| j.revision() == cell.revision())
                    && cell.modules.get(module).map(|m| &m.text) == self.code.buffers.get(module)
            }
            None => {
                !source.backup
                    && self
                        .automation
                        .state
                        .rapid
                        .as_ref()
                        .is_some_and(|r| r.text == source.text)
            }
        };
        if !same {
            markers.stale = true;
            return markers;
        }
        let stem = module_stem(file);
        let line = |p: Option<&controller_api::PointerPos>| {
            p.filter(|p| p.module.eq_ignore_ascii_case(stem))
                .map(|p| p.begin.0)
        };
        markers.pp = line(state.program_pointer.as_ref());
        markers.mp = line(state.motion_pointer.as_ref());
        markers
    }

    /// The text of module `module` as the open program has it now (a
    /// backup's module as applied; the station's code as its paths
    /// generate it): a line of the Code tab names a line of the program
    /// only while the Code tab shows this text.
    fn code_open_text(&self, module: usize) -> Option<String> {
        let state = &self.automation.state;
        match state.cell.as_ref() {
            Some(cell) => cell.modules.get(module).map(|m| m.text.clone()),
            None => {
                program::generate_source(&state.station, state.robot.as_ref(), &state.program).ok()
            }
        }
    }

    /// The editor's "Move the program pointer here": `controller.pp` to
    /// `line` of the module shown (the routine that holds it), after the
    /// open program is loaded. Refused here, before any command, when the
    /// Code tab shows text that is not the open program's (typed and not
    /// applied, or edited by hand in a station): its lines are not the
    /// program's.
    pub(super) fn code_pp_to_line(&mut self, line: u32) {
        let modules = self.code_modules();
        let Some((file, shown)) = modules.get(self.code.module).cloned() else {
            return;
        };
        if self.code_open_text(self.code.module).as_deref() != Some(shown.as_str()) {
            self.status = fill(tw(W::CodeNotLoadedText), &[&file]);
            return;
        }
        if !self.vc_ensure_loaded() {
            return;
        }
        let call = crate::api::Call::new("controller.pp")
            .with("module", module_stem(&file))
            .with("line", line.to_string());
        let _ = self.run_call(&call);
    }

    /// The modules the Code tab edits: (file name, text).
    pub(super) fn code_modules(&mut self) -> Vec<(String, String)> {
        let state = &self.automation.state;
        if let Some(cell) = state.cell.as_ref() {
            if self.code.loaded != Some(cell.revision())
                || self.code.buffers.len() != cell.modules.len()
            {
                self.code.buffers = cell.modules.iter().map(|m| m.text.clone()).collect();
                self.code.loaded = Some(cell.revision());
                self.code.index_dirty = true;
            }
            return cell
                .modules
                .iter()
                .zip(&self.code.buffers)
                .map(|(m, b)| (m.file_name.clone(), b.clone()))
                .collect();
        }
        match &state.rapid {
            Some(code) => vec![(
                format!("{}.mod", state.program.module_name),
                code.text.clone(),
            )],
            None => Vec::new(),
        }
    }

    fn refresh_index(&mut self, modules: &[(String, String)]) {
        if self.code.index.is_none() || self.code.index_dirty {
            let list: Vec<(String, &str)> = modules
                .iter()
                .map(|(n, t)| (n.clone(), t.as_str()))
                .collect();
            self.code.index = Some(CodeIndex::build(&list, &program::SPEEDS, &program::ZONES));
            self.code.index_dirty = false;
        }
    }

    /// The text being edited, mutably.
    pub(super) fn code_text_mut(&mut self) -> Option<&mut String> {
        let m = self.code.module;
        if self.automation.state.cell.is_some() {
            self.code.buffers.get_mut(m)
        } else {
            self.automation.state.rapid.as_mut().map(|c| &mut c.text)
        }
    }

    /// Do what a Code button asks.
    pub(super) fn code_act(&mut self, _ctx: &egui::Context, act: CodeAct) {
        match act {
            CodeAct::Check => self.code_check(),
            CodeAct::Apply => self.code_apply(),
            CodeAct::Run => {
                if self.automation.state.cell.is_some() {
                    self.code_apply();
                    self.start_cell_run();
                } else {
                    let rw = self.automation.state.program.robotware.clone();
                    self.run_rapid_text(&rw);
                }
            }
            CodeAct::Complete => self.code.open_popup = true,
            CodeAct::Find => self.code.find_open = !self.code.find_open,
            CodeAct::Definition => self.code_definition(),
            CodeAct::Format => {
                let rw = self.automation.state.program.robotware.clone();
                let target = rapid_core::target::Target::parse(&rw).ok();
                if let Some(text) = self.code_text_mut() {
                    let formatted = match &target {
                        Some(t) => rapid_core::format::format_source_for(text, t),
                        None => rapid_core::format::format_source(text),
                    };
                    *text = formatted;
                    self.code.index_dirty = true;
                    self.status = tw(W::CodeFormatted).to_owned();
                }
            }
            CodeAct::OpenFile => self.code_open_file(),
            CodeAct::SaveFile => self.code_save_file(),
        }
    }

    /// Code ▸ Open module: a RAPID file into the editor — in a station it
    /// becomes the program's code (Check and Run test it), in a backup it
    /// replaces the module shown in the editor until Apply writes it.
    fn code_open_file(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title(tw(W::DialogOpenModule))
            .add_filter(tw(W::FilterRapid), &RAPID_EXTENSIONS)
            .pick_file()
        else {
            return;
        };
        let text = match std::fs::read(&path) {
            Ok(bytes) => rapid_text(&bytes),
            Err(e) => {
                self.status = fill(tw(W::StatusFileFailed), &[&path.display(), &e]);
                return;
            }
        };
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        self.code_load_text(&name, text);
    }

    /// RAPID text into the editor, as Code ▸ Open module puts a file's
    /// (`name` says where it came from in the status bar): in a station it
    /// becomes the program's code, in a backup it replaces the module shown
    /// until Apply writes it. A text that is a module whose name a backup
    /// module has opens in that module.
    pub(super) fn code_load_text(&mut self, name: &str, text: String) {
        if self.automation.state.cell.is_some() {
            let modules = self.code_modules();
            if let Some(i) = module_name(&text).and_then(|m| {
                modules.iter().position(|(file, _)| {
                    file.rsplit_once('.')
                        .map_or(file.as_str(), |(stem, _)| stem)
                        .eq_ignore_ascii_case(&m)
                })
            }) {
                self.code.module = i;
            }
            if let Some(buf) = self.code_text_mut() {
                *buf = text;
            }
            self.status = fill(tw(W::StatusModuleLoadedBackup), &[&name]);
        } else {
            let synced = self
                .automation
                .state
                .rapid
                .as_ref()
                .map(|r| r.synced_from.clone())
                .unwrap_or_default();
            self.automation.state.rapid = Some(crate::workflow::RapidCode {
                text,
                synced_from: synced,
                station_from: None,
            });
            self.code.module = 0;
            self.status = fill(tw(W::StatusModuleLoaded), &[&name]);
        }
        self.code.index_dirty = true;
        self.code.problems = None;
    }

    /// Code ▸ Save module as: the module shown, to a file.
    fn code_save_file(&mut self) {
        let modules = self.code_modules();
        let Some((name, text)) = modules.get(self.code.module).cloned() else {
            self.status = tw(W::RapidEmptyHint).to_owned();
            return;
        };
        let Some(path) = rfd::FileDialog::new()
            .set_title(tw(W::DialogSaveModule))
            .add_filter(tw(W::FilterRapid), &RAPID_EXTENSIONS)
            .set_file_name(&name)
            .save_file()
        else {
            return;
        };
        self.status = match std::fs::write(&path, text.as_bytes()) {
            Ok(()) => fill(tw(W::StatusModuleSaved), &[&path.display()]),
            Err(e) => fill(tw(W::StatusFileFailed), &[&path.display(), &e]),
        };
    }

    /// Check: the whole program as the toolchain builds it.
    fn code_check(&mut self) {
        let state = &self.automation.state;
        let mut problems = Vec::new();
        if let Some(cell) = state.cell.as_ref() {
            let mut trial = cell.clone();
            for (i, b) in self.code.buffers.iter().enumerate() {
                if cell.modules.get(i).is_some_and(|m| &m.text != b) {
                    let _ = trial.set_module_text(i, b.clone());
                }
            }
            for d in &trial.build.diagnostics {
                if let Some(at) = d.at {
                    problems.push(CodeProblem {
                        module: at.module,
                        line: at.line,
                        error: d.severity == Severity::Error,
                        text: d.message.clone(),
                    });
                }
            }
        } else if let Some(code) = state.rapid.as_ref() {
            match program::build_source(code.text.clone(), &state.program.robotware) {
                Ok(b) => {
                    let lines = LineIndex::new(&code.text);
                    for d in &b.diagnostics {
                        let (line, _) = lines.line_col(&code.text, d.span.start);
                        problems.push(CodeProblem {
                            module: 0,
                            line,
                            error: d.severity == Severity::Error,
                            text: d.message.clone(),
                        });
                    }
                }
                Err(e) => problems.push(CodeProblem {
                    module: 0,
                    line: 1,
                    error: true,
                    text: e.to_string(),
                }),
            }
        }
        let errors = problems.iter().filter(|p| p.error).count();
        self.status = if errors == 0 {
            fill(tw(W::CodeCheckClean), &[&problems.len()])
        } else {
            fill(tw(W::CodeCheckErrors), &[&errors])
        };
        self.code.problems = Some(problems);
    }

    /// Synchronize to RAPID, asked for by a button or a shortcut: when the
    /// code was edited by hand since, the user first chooses which side
    /// wins (a hand edit is never overwritten silently).
    pub(super) fn sync_to_rapid_asked(&mut self) {
        use crate::workflow::RapidStatus;
        let state = &self.automation.state;
        // A station that runs its code as written: writing the code again
        // from the paths would lose what they cannot hold, so it asks too.
        let runs_code =
            state.program.runs == crate::program::RunsFrom::Code && state.rapid.is_some();
        if state.cell.is_none() && (runs_code || state.rapid_status() == RapidStatus::CodeEdited) {
            self.code.sync_ask = Some(SyncAsk::ToRapid);
            return;
        }
        self.sync_to_rapid_now();
    }

    /// Synchronize to RAPID: the code written again from the station.
    fn sync_to_rapid_now(&mut self) {
        self.status = match self.automation.state.sync_to_rapid() {
            Ok(()) => tw(W::StatusSynced).to_owned(),
            Err(e) => e,
        };
        self.code.index_dirty = true;
        self.code.problems = None;
        self.code.sync_report = None;
        self.rapid_check = None;
    }

    /// Code → Station: make the station's targets, work objects, tool and
    /// paths match the code (one undo step). With a backup open its 3D
    /// view is built from its modules, so the edited modules are applied.
    /// When the station changed since the code was written, the user first
    /// chooses which side wins.
    pub(super) fn sync_station_from_code(&mut self) {
        use crate::workflow::RapidStatus;
        if self.automation.state.cell.is_some() {
            self.code_apply();
            return;
        }
        if self.automation.state.rapid_status() == RapidStatus::VisualChanged {
            self.code.sync_ask = Some(SyncAsk::ToStation);
            return;
        }
        self.sync_station_now();
    }

    /// The question when a synchronization would overwrite changes of the
    /// other side: take the code, write the code from the station, or
    /// cancel.
    pub(super) fn sync_ask_window(&mut self, ctx: &egui::Context) {
        let Some(ask) = self.code.sync_ask else {
            return;
        };
        let text = match ask {
            SyncAsk::ToRapid
                if self.automation.state.program.runs == crate::program::RunsFrom::Code =>
            {
                tw(W::SyncAskRunsCode)
            }
            SyncAsk::ToRapid => tw(W::SyncAskCodeEdited),
            SyncAsk::ToStation => tw(W::SyncAskStationChanged),
        };
        // 0: the code wins, 1: the station wins, 2: cancel.
        let mut answer: Option<u8> = None;
        egui::Window::new(tw(W::SyncAskTitle))
            .collapsible(false)
            .resizable(false)
            .default_width(460.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(text);
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    // What was asked for comes first.
                    let (first, second) = match ask {
                        SyncAsk::ToStation => ((0, W::SyncAskUseCode), (1, W::SyncAskUseStation)),
                        SyncAsk::ToRapid => ((1, W::SyncAskUseStation), (0, W::SyncAskUseCode)),
                    };
                    if kit::primary(ui, tw(first.1), true).clicked() {
                        answer = Some(first.0);
                    }
                    if ui.button(tw(second.1)).clicked() {
                        answer = Some(second.0);
                    }
                    if ui.button(tw(W::Cancel)).clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Escape))
                    {
                        answer = Some(2);
                    }
                });
            });
        match answer {
            Some(0) => {
                self.code.sync_ask = None;
                self.sync_station_now();
            }
            Some(1) => {
                self.code.sync_ask = None;
                self.sync_to_rapid_now();
            }
            Some(_) => {
                self.code.sync_ask = None;
                self.status = tw(W::SyncAskCancelled).to_owned();
            }
            None => {}
        }
    }

    /// Code → Station, without asking.
    fn sync_station_now(&mut self) {
        match self.automation.state.sync_from_rapid() {
            Ok(report) => {
                self.status = report.summary();
                self.code.sync_report = Some(report);
                self.code.index_dirty = true;
                self.code.problems = None;
                self.rapid_check = None;
                self.after_change();
            }
            Err(e) => self.status = e,
        }
    }

    /// Verification screenshots (`--demo-menu tostation`, with `--ribbon
    /// code`): the code edited as a user would — Target_10 40 mm further
    /// along X, a WaitTime in main — then Code → Station.
    pub(super) fn demo_code_to_station(&mut self) {
        let state = &mut self.automation.state;
        if state.cell.is_some() {
            return;
        }
        if state.rapid.is_none() {
            let _ = state.sync_to_rapid();
        }
        let Some(code) = state.rapid.as_mut() else {
            return;
        };
        if let Some(line) = code
            .text
            .lines()
            .find(|l| l.contains("robtarget Target_10 :="))
            .map(str::to_owned)
        {
            let moved = line.replacen("[[50, 50, 0]", "[[90, 50, 0]", 1);
            code.text = code.text.replacen(&line, &moved, 1);
        }
        code.text = code.text.replacen(
            "    PROC main()\n",
            "    PROC main()\n        WaitTime 0.2;\n",
            1,
        );
        self.code.index_dirty = true;
        self.sync_station_from_code();
    }

    /// The last Code → Station's report, under the editor.
    pub(super) fn code_sync_report(&mut self, ui: &mut egui::Ui) {
        let Some(report) = &self.code.sync_report else {
            return;
        };
        let mut close = false;
        kit::card(ui, tw(W::CodeSyncReport), |ui| {
            ui.label(report.summary());
            if !report.notes.is_empty() {
                ui.label(
                    egui::RichText::new(tw(W::CodeSyncReportHint))
                        .small()
                        .weak(),
                );
                egui::ScrollArea::vertical()
                    .id_salt("code_sync_notes")
                    .max_height(110.0)
                    .show(ui, |ui| {
                        for note in &report.notes {
                            ui.label(format!("• {note}"));
                        }
                    });
            }
            if ui.small_button(tw(W::Close)).clicked() {
                close = true;
            }
        });
        if close {
            self.code.sync_report = None;
        }
    }

    /// Apply a backup's edited modules (one undo step each).
    fn code_apply(&mut self) {
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        let changed: Vec<(usize, String)> = self
            .code
            .buffers
            .iter()
            .enumerate()
            .filter(|(i, b)| cell.modules.get(*i).is_some_and(|m| &m.text != *b))
            .map(|(i, b)| (i, b.clone()))
            .collect();
        if changed.is_empty() {
            self.status = tw(W::CodeNothingToApply).to_owned();
            return;
        }
        let n = changed.len();
        for (i, text) in changed {
            if let Err(e) = self
                .automation
                .state
                .edit_backup(|c| c.set_module_text(i, text))
            {
                self.status = e;
                return;
            }
        }
        if let Some(cell) = self.automation.state.cell.as_ref() {
            self.cell_ui.after_edit(&cell.build);
            self.code.loaded = Some(cell.revision());
            let errors = cell.build.errors();
            self.status = fill(tw(W::CodeApplied), &[&n, &errors]);
        }
        self.check_reach();
    }

    /// Jump to the definition of the word at the cursor.
    fn code_definition(&mut self) {
        let modules = self.code_modules();
        self.refresh_index(&modules);
        let Some((_, text)) = modules.get(self.code.module) else {
            return;
        };
        let (s, e) = codeassist::word_at(text, self.code.cursor);
        let Some(word) = text.get(s..e).filter(|w| !w.is_empty()) else {
            return;
        };
        let Some(sym) = self
            .code
            .index
            .as_ref()
            .and_then(|ix| ix.definition(word))
            .cloned()
        else {
            self.status = fill(tw(W::CodeNoDefinition), &[&word]);
            return;
        };
        match (sym.module_index, sym.offset) {
            (Some(m), Some(at)) => {
                self.code.module = m;
                self.code.jump = Some((at, at + sym.name.len()));
                self.status = fill(tw(W::CodeAtDefinition), &[&sym.name, &sym.detail()]);
            }
            _ => self.status = fill(tw(W::CodeBuiltinInfo), &[&sym.name, &sym.detail()]),
        }
    }

    /// The Browser in the Code tab: modules and their declarations.
    /// Verification screenshots (`--ribbon code --demo-menu complete`):
    /// start a new line in `main` with "To" and open the list, as typing
    /// does. Nothing is applied to the program.
    pub(super) fn code_demo_completion(&mut self) {
        let modules = self.code_modules();
        let Some(m) = modules.iter().position(|(_, t)| t.contains("PROC main(")) else {
            return;
        };
        self.code.module = m;
        let Some(text) = self.code_text_mut() else {
            return;
        };
        let Some(at) = text
            .find("PROC main(")
            .and_then(|p| text.get(p..).and_then(|r| r.find('\n')).map(|e| p + e + 1))
        else {
            return;
        };
        text.insert_str(at, "        To\n");
        let cursor = at + "        To".len();
        self.code.jump = Some((cursor, cursor));
        self.code.cursor = cursor;
        self.code.open_popup = true;
        self.code.index_dirty = true;
    }

    pub(super) fn code_browser(&mut self, ui: &mut egui::Ui) {
        let modules = self.code_modules();
        self.refresh_index(&modules);
        if modules.is_empty() {
            ui.label(egui::RichText::new(tw(W::RapidEmptyHint)).weak());
            return;
        }
        let mut pick: Option<(usize, Option<usize>)> = None;
        let dirty: Vec<bool> = match self.automation.state.cell.as_ref() {
            Some(cell) => cell
                .modules
                .iter()
                .zip(&self.code.buffers)
                .map(|(m, b)| &m.text != b)
                .collect(),
            None => vec![false; modules.len()],
        };
        for (i, (name, _)) in modules.iter().enumerate() {
            let title = if dirty.get(i).copied().unwrap_or(false) {
                format!("{name} •")
            } else {
                name.clone()
            };
            let header = egui::CollapsingHeader::new(egui::RichText::new(title).strong())
                .id_salt(("code_mod", i))
                .default_open(i == self.code.module)
                .show(ui, |ui| {
                    if let Some(ix) = &self.code.index {
                        for s in ix.outline(i) {
                            let label = format!(
                                "{}  {}",
                                s.name,
                                s.detail().split(" — ").next().unwrap_or("")
                            );
                            if ui
                                .add(
                                    egui::Button::selectable(
                                        false,
                                        egui::RichText::new(label).monospace(),
                                    )
                                    .truncate(),
                                )
                                .clicked()
                            {
                                pick = Some((i, s.offset));
                            }
                        }
                    }
                });
            if header.header_response.clicked() {
                pick = Some((i, None));
            }
        }
        if let Some((m, at)) = pick {
            self.code.module = m;
            self.code.popup = None;
            if let Some(at) = at {
                self.code.jump = Some((at, at));
            }
        }
    }

    /// The editor, filling the centre.
    #[allow(clippy::too_many_lines)]
    pub(super) fn code_editor(&mut self, ui: &mut egui::Ui) {
        let modules = self.code_modules();
        if modules.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new(tw(W::RapidEmptyHint)).size(16.0));
                ui.add_space(8.0);
                if kit::primary(ui, tw(W::SyncToRapid), true).clicked() {
                    self.status = match self.automation.state.sync_to_rapid() {
                        Ok(()) => tw(W::StatusSynced).to_owned(),
                        Err(e) => e,
                    };
                    self.code.index_dirty = true;
                }
            });
            return;
        }
        self.code.module = self.code.module.min(modules.len() - 1);
        self.refresh_index(&modules);
        let dark = ui.visuals().dark_mode;
        let id = egui::Id::unique(("rapid_editor", self.code.module));

        // Header: module tabs, find bar.
        ui.horizontal_wrapped(|ui| {
            let mut m = self.code.module;
            let options: Vec<(usize, &str)> = modules
                .iter()
                .enumerate()
                .map(|(i, (n, _))| (i, n.as_str()))
                .collect();
            if kit::segmented(ui, &mut m, &options) {
                self.code.module = m;
                self.code.popup = None;
            }
        });
        let find_key = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F));
        if find_key {
            self.code.find_open = true;
        }
        let mut find_next = false;
        if self.code.find_open {
            ui.horizontal(|ui| {
                ui.label(tw(W::BtnFind));
                let r =
                    ui.add(egui::TextEdit::singleline(&mut self.code.find).desired_width(220.0));
                if find_key {
                    r.request_focus();
                }
                if (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                    || ui.button(tw(W::FindNext)).clicked()
                {
                    find_next = true;
                }
                if ui.button(tw(W::Close)).clicked() {
                    self.code.find_open = false;
                }
            });
        }
        if find_next && !self.code.find.is_empty() {
            let needle = self.code.find.to_ascii_lowercase();
            let text = &modules[self.code.module].1;
            let hay = text.to_ascii_lowercase();
            let from = (self.code.cursor + 1).min(hay.len());
            let at = hay
                .get(from..)
                .and_then(|h| h.find(&needle))
                .map(|i| i + from)
                .or_else(|| hay.find(&needle));
            match at {
                Some(i) => self.code.jump = Some((i, i + needle.len())),
                None => self.status = fill(tw(W::FindNone), &[&self.code.find]),
            }
        }

        // Keys the completion list takes before the editor sees them.
        let mut accept = false;
        if self.code.popup.is_some() {
            ui.input_mut(|i| {
                if let Some(p) = self.code.popup.as_mut() {
                    if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                        p.sel = (p.sel + 1).min(p.items.len().saturating_sub(1));
                    }
                    if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                        p.sel = p.sel.saturating_sub(1);
                    }
                    if i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                        || i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)
                    {
                        accept = true;
                    }
                }
                if i.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                    self.code.popup = None;
                }
            });
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Space)) {
            self.code.open_popup = true;
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F12)) {
            self.code_definition();
        }

        let index = self.code.index.clone().unwrap_or_default();
        let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
            let text = buf.as_str();
            let font = egui::FontId::monospace(13.5);
            let mut job = egui::text::LayoutJob::default();
            for (range, h) in codeassist::highlight(text, &index) {
                if let Some(piece) = text.get(range) {
                    job.append(
                        piece,
                        0.0,
                        egui::TextFormat::simple(font.clone(), color(h, dark)),
                    );
                }
            }
            // Code does not wrap: the line numbers stay with their lines.
            let _ = wrap;
            job.wrap.max_width = f32::INFINITY;
            ui.ctx().fonts_mut(|f| f.layout_job(job))
        };

        // Accept a completion: replace the word, put the cursor after it.
        if accept
            && let Some(p) = self.code.popup.take()
            && let Some(sym) = p.items.get(p.sel).cloned()
        {
            let ins = codeassist::insertion(&sym);
            if let Some(text) = self.code_text_mut()
                && p.start <= p.end
                && p.end <= text.len()
            {
                text.replace_range(p.start..p.end, &ins);
                let after = p.start + ins.len();
                // A template selects its first placeholder.
                let sel = ins
                    .find(' ')
                    .and_then(|sp| {
                        let rest = &ins[sp + 1..];
                        rest.find([',', ';'])
                            .map(|e| (p.start + sp + 1, p.start + sp + 1 + e))
                    })
                    .filter(|_| ins.contains(','))
                    .unwrap_or((after, after));
                self.code.jump = Some(sel);
                self.code.index_dirty = true;
            }
        }

        let module = self.code.module;
        let line_count = modules[module].1.lines().count().max(1);
        // The controller's pointers, marked in the gutter.
        let markers = self.code_markers(module, &modules[module].0);
        self.code.markers = markers;
        if markers.stale {
            ui.label(egui::RichText::new(tw(W::CodeMarkersStale)).small().weak());
        }
        let mut output = None;
        let mut changed = false;
        let row_h = ui
            .ctx()
            .fonts_mut(|f| f.row_height(&egui::FontId::monospace(13.5)));
        egui::ScrollArea::both()
            .id_salt(("code_scroll", module))
            .auto_shrink([false, false])
            .max_height(
                ui.available_height()
                    - if self.code.problems.is_some() {
                        150.0
                    } else {
                        0.0
                    }
                    - if self.code.sync_report.is_some() {
                        190.0
                    } else {
                        0.0
                    },
            )
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    // The pointers' column, painted once the text is laid
                    // out (each mark on its line's row).
                    #[allow(clippy::cast_precision_loss, reason = "rows on screen")]
                    let (marks, _) = ui.allocate_exact_size(
                        egui::vec2(26.0, row_h * line_count as f32),
                        egui::Sense::hover(),
                    );
                    // Line numbers.
                    let numbers: String = (1..=line_count).map(|n| format!("{n:>4}\n")).collect();
                    let gutter = egui::RichText::new(numbers)
                        .monospace()
                        .size(13.5)
                        .color(ui.visuals().weak_text_color());
                    ui.add(egui::Label::new(gutter).selectable(false));
                    let _ = row_h;
                    let Some(text) = self.code_text_mut() else {
                        return;
                    };
                    let out = egui::TextEdit::multiline(text)
                        .id(id)
                        .code_editor()
                        .lock_focus(true)
                        .desired_width(f32::INFINITY)
                        .desired_rows(40)
                        .frame(egui::Frame::NONE)
                        .layouter(&mut layouter)
                        .show(ui);
                    changed = out.response.changed();
                    // The motion pointer's robot on the left, the program
                    // pointer's arrow beside the line numbers.
                    let row = |line: u32| {
                        let index = usize::try_from(line).ok()?.checked_sub(1)?;
                        let r = out.galley.rows.get(index)?.rect();
                        let y = r.translate(out.galley_pos.to_vec2());
                        Some((y.top(), y.bottom()))
                    };
                    let painter = ui.painter();
                    let at = |x0: f32, (top, bottom): (f32, f32)| {
                        egui::Rect::from_min_max(egui::pos2(x0, top), egui::pos2(x0 + 13.0, bottom))
                    };
                    if let Some(y) = markers.mp.and_then(row) {
                        let rect = at(marks.left(), y);
                        paint_mp_mark(painter, rect);
                        ui.interact(rect, id.with("mp"), egui::Sense::hover())
                            .on_hover_text(tw(W::CodeMpMarkTip));
                    }
                    if let Some(y) = markers.pp.and_then(row) {
                        let rect = at(marks.left() + 13.0, y);
                        paint_pp_mark(painter, rect);
                        ui.interact(rect, id.with("pp"), egui::Sense::hover())
                            .on_hover_text(tw(W::CodePpMarkTip));
                    }
                    output = Some(out);
                });
            });
        let Some(out) = output else {
            return;
        };
        if let Some(range) = out.cursor_range {
            let text = self.code_text_mut().map(|t| t.clone()).unwrap_or_default();
            self.code.cursor = byte_of_char(&text, range.primary.index.0);
        }
        // The right-click menu: the program pointer to the line under the
        // pointer, and a watch of the name there.
        if out.response.secondary_clicked()
            && let Some(pos) = out.response.interact_pointer_pos()
        {
            let at = out.galley.cursor_from_pos(pos - out.galley_pos);
            let text = self.code_text_mut().map(|t| t.clone()).unwrap_or_default();
            self.code.menu_at = Some(byte_of_char(&text, at.index.0));
        }
        let mut menu: Option<CodeMenu> = None;
        if let Some(at) = self.code.menu_at {
            let text = &modules[module].1;
            let line = line_of(text, at);
            let (s, e) = codeassist::word_at(text, at);
            let word = text
                .get(s..e)
                .filter(|w| is_identifier(w))
                .map(str::to_owned);
            let open = out.response.context_menu(|ui| {
                if ui
                    .button(fill(tw(W::CodePpHere), &[&line]))
                    .on_hover_text(tw(W::CodePpHereTip))
                    .clicked()
                {
                    menu = Some(CodeMenu::PpHere(line));
                    ui.close();
                }
                if let Some(word) = &word
                    && ui
                        .button(fill(tw(W::CodeWatchWord), &[word]))
                        .on_hover_text(tw(W::CodeWatchWordTip))
                        .clicked()
                {
                    menu = Some(CodeMenu::Watch(word.clone()));
                    ui.close();
                }
            });
            if open.is_none() && !out.response.secondary_clicked() {
                self.code.menu_at = None;
            }
        }
        match menu {
            Some(CodeMenu::PpHere(line)) => self.code_pp_to_line(line),
            Some(CodeMenu::Watch(name)) => self.vc_watch(&name),
            None => {}
        }
        // Jump: set the cursor (and selection) and scroll there.
        if let Some((a, b)) = self.code.jump.take() {
            let text = self.code_text_mut().map(|t| t.clone()).unwrap_or_default();
            let (ca, cb) = (char_of_byte(&text, a), char_of_byte(&text, b));
            let mut state = out.state.clone();
            state
                .cursor
                .set_char_range(Some(CCursorRange::two(CCursor::new(ca), CCursor::new(cb))));
            state.store(ui.ctx(), id);
            let rect = out.galley.pos_from_cursor(CCursor::new(ca));
            ui.scroll_to_rect(
                rect.translate(out.galley_pos.to_vec2()),
                Some(egui::Align::Center),
            );
            out.response.request_focus();
            self.code.cursor = a;
        }
        if changed {
            self.code.index_dirty = true;
        }
        // Open, refresh or close the completion list.
        let text = self.code_text_mut().map(|t| t.clone()).unwrap_or_default();
        let (start, end) = codeassist::word_at(&text, self.code.cursor);
        let prefix = text.get(start..self.code.cursor).unwrap_or("");
        let typed_word = changed
            && text
                .get(..self.code.cursor)
                .and_then(|t| t.chars().next_back())
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if typed_word || self.code.open_popup || (self.code.popup.is_some() && changed) {
            self.code.open_popup = false;
            let items: Vec<Symbol> = index.complete(prefix, 12).into_iter().cloned().collect();
            self.code.popup = (!items.is_empty() && !prefix.is_empty()).then_some(Popup {
                items,
                sel: 0,
                start,
                end,
            });
        } else if changed {
            self.code.popup = None;
        }
        // The list, under the cursor.
        if let Some(p) = &self.code.popup {
            let ccur = CCursor::new(char_of_byte(&text, self.code.cursor));
            let at = out.galley.pos_from_cursor(ccur).left_bottom() + out.galley_pos.to_vec2();
            let mut clicked: Option<usize> = None;
            egui::Area::new(egui::Id::unique("code_completion"))
                .order(egui::Order::Foreground)
                .fade_in(false)
                .fixed_pos(at + egui::vec2(0.0, 2.0))
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style())
                        .fill(ui.visuals().window_fill)
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for (k, s) in p.items.iter().enumerate() {
                                if completion_row(ui, s, k == p.sel).clicked() {
                                    clicked = Some(k);
                                }
                            }
                            ui.add_space(4.0);
                            ui.label(egui::RichText::new(tw(W::CompletionHint)).small().weak());
                        });
                });
            if let Some(k) = clicked
                && let Some(pp) = self.code.popup.as_mut()
            {
                pp.sel = k;
                // Accepted next frame through the same path.
                let p = pp.clone();
                if let Some(sym) = p.items.get(p.sel).cloned() {
                    let ins = codeassist::insertion(&sym);
                    if let Some(t) = self.code_text_mut()
                        && p.end <= t.len()
                    {
                        t.replace_range(p.start..p.end, &ins);
                        let after = p.start + ins.len();
                        self.code.jump = Some((after, after));
                        self.code.index_dirty = true;
                    }
                }
                self.code.popup = None;
            }
        }

        // Problems from the last check.
        if let Some(problems) = self.code.problems.clone() {
            ui.separator();
            ui.horizontal(|ui| {
                ui.strong(fill(tw(W::CodeProblems), &[&problems.len()]));
                if ui.small_button(tw(W::Close)).clicked() {
                    self.code.problems = None;
                }
            });
            egui::ScrollArea::vertical()
                .id_salt("code_problems")
                .max_height(110.0)
                .show(ui, |ui| {
                    if problems.is_empty() {
                        ui.label(tw(W::CodeNoProblems));
                    }
                    for p in &problems {
                        let file = modules.get(p.module).map_or("?", |(n, _)| n.as_str());
                        let text = format!("{file}:{}  {}", p.line, p.text);
                        let rt = if p.error {
                            egui::RichText::new(text).color(ui.visuals().error_fg_color)
                        } else {
                            egui::RichText::new(text).color(ui.visuals().warn_fg_color)
                        };
                        if ui
                            .add(egui::Button::selectable(false, rt).truncate())
                            .clicked()
                            && let Some((_, t)) = modules.get(p.module)
                        {
                            self.code.module = p.module;
                            let at = t
                                .split_inclusive('\n')
                                .take(p.line.saturating_sub(1))
                                .map(str::len)
                                .sum::<usize>();
                            self.code.jump = Some((at, at));
                        }
                    }
                });
        }
        if self.code.sync_report.is_some() {
            ui.add_space(4.0);
            self.code_sync_report(ui);
        }
    }
}

/// One suggestion: a kind badge, the name, where it comes from.
fn completion_row(ui: &mut egui::Ui, s: &Symbol, selected: bool) -> egui::Response {
    let (badge, tint) = match &s.kind {
        SymbolKind::Procedure => ("P", egui::Color32::from_rgb(198, 120, 221)),
        SymbolKind::Function(_) | SymbolKind::BuiltinFunction => {
            ("F", egui::Color32::from_rgb(97, 175, 239))
        }
        SymbolKind::Trap => ("T", egui::Color32::from_rgb(224, 108, 117)),
        SymbolKind::Data(_) | SymbolKind::Predefined(_) => {
            ("D", egui::Color32::from_rgb(152, 195, 121))
        }
        SymbolKind::Instruction => ("I", egui::Color32::from_rgb(229, 192, 123)),
        SymbolKind::DataType => ("Y", egui::Color32::from_rgb(86, 182, 194)),
    };
    let v = ui.visuals().clone();
    let name_font = egui::FontId::monospace(13.0);
    let detail_font = egui::FontId::proportional(11.0);
    let name = ui
        .painter()
        .layout_no_wrap(s.name.clone(), name_font, v.strong_text_color());
    let detail_color = if selected {
        v.selection.stroke.color
    } else {
        v.weak_text_color()
    };
    let detail = ui
        .painter()
        .layout_no_wrap(s.detail(), detail_font, detail_color);
    let width = (30.0 + name.size().x + 24.0 + detail.size().x + 8.0).max(340.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::click());
    let painter = ui.painter_at(rect);
    if selected {
        painter.rect_filled(rect, 4.0, v.selection.bg_fill);
    } else if resp.hovered() {
        painter.rect_filled(rect, 4.0, v.widgets.hovered.weak_bg_fill);
    }
    let b = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 13.0, rect.center().y),
        egui::vec2(16.0, 16.0),
    );
    painter.rect_filled(b, 3.0, tint.gamma_multiply(0.85));
    painter.text(
        b.center(),
        egui::Align2::CENTER_CENTER,
        badge,
        egui::FontId::proportional(10.5),
        egui::Color32::BLACK,
    );
    let ny = rect.center().y - name.size().y / 2.0;
    painter.galley(
        egui::pos2(rect.left() + 28.0, ny),
        name,
        v.strong_text_color(),
    );
    let dy = rect.center().y - detail.size().y / 2.0;
    painter.galley(
        egui::pos2(rect.right() - 6.0 - detail.size().x, dy),
        detail,
        detail_color,
    );
    resp
}
