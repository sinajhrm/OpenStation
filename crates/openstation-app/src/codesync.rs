//! Code → Station: make the station match the program's RAPID code,
//! statement by statement, losing nothing.
//!
//! The reverse of Synchronize to RAPID ([`AppState::sync_to_rapid`]). The
//! program's code — the module the virtual controller runs, edited in the
//! Code tab — is built by the toolchain that builds an opened backup
//! ([`imported::build_texts`]: parsed and checked for the program's
//! RobotWare, lowered, outlined and placed in world coordinates) and read
//! as its syntax tree, and the station takes from it, as one undo step:
//!
//! - every fixed work object (a `wobjdata` the robot does not hold, with a
//!   programmed user frame) as the station work object of that name at
//!   `uframe ∘ oframe` — the frame Synchronize to RAPID writes as `uframe`
//!   with an identity `oframe`;
//! - every module-level `robtarget` whose value is known before the program
//!   runs, in the work object of its first use, at the written pose;
//! - the tool most move rows name as the robot's tool (`tool0`: none), with
//!   the mass and centre of gravity its `tload` writes;
//! - the module, declaration by declaration, in its order
//!   ([`ModuleDoc`]): the declarations of what the station owns (the
//!   robot's tool, speeds, work objects, targets) are remembered as written;
//!   `main` is kept as written ([`MainDef::Explicit`]) or absent; every
//!   procedure without parameters and every trap routine is a path; every
//!   other declaration (other data, zones, other tools, records, aliases,
//!   functions, procedures with parameters) is carried as written;
//! - each routine statement by statement: a `MoveJ`, `MoveL` or `MoveC` to
//!   declared targets with a plain speed, zone and tool, every name written
//!   as declared, is a move row (drawn in 3D); a call of a path written as
//!   the path is declared is a call step; every other statement (I/O,
//!   waits, assignments, calls with arguments, `IF` and loops with
//!   everything inside them, `MoveAbsJ`, moves to computed targets) is a
//!   code row carried as written. Routine data and the BACKWARD, ERROR and
//!   UNDO sections are carried statement by statement;
//! - comments: those before a declaration go with it, one at the end of a
//!   statement's line with the statement, a comment line of its own in a
//!   routine is a comment row, and those after the last declaration close
//!   the module;
//! - the configurations the code writes, pinned where the program walk
//!   would write another one ([`Program::confs`]).
//!
//! Synchronize to RAPID then writes the module back as the same syntax tree
//! (positions left out, `rapid_core::ast::normalize`), and taking that text
//! again writes the same text. Speeds and zones keep the names the code
//! writes. A move with a comment between its arguments is a code row, so
//! the comment stays. What the take carries as written that is worth
//! knowing (moves that are code rows, routines that are not paths) is
//! named in the report ([`CodeSync::notes`]). Full story: docs/decisions.md,
//! package M5-a3.

use crate::i18n::{WorkText as W, tw};
use crate::imported::{self, CellBuild, FrameRef};
use crate::journal::Step;
use crate::paths::fill;
use crate::program::{
    self, DeclKey, Handler, LayoutItem, MainDef, ModuleDoc, MoveExtra, MoveKind, PathKind,
    PathStep, Program, ProgramPath, ProgramRow, SpeedDef,
};
use crate::robot::ToolDef;
use crate::state::AppState;
use crate::workflow::RapidCode;
use glam::DVec3;
use kine::ik::ConfData;
use program_ir::ir::MotionKind;
use rapid_core::ast::{Arg, DataDecl, Decl, Expr, Module, RoutineDecl, RoutineKind, Stmt};
use rapid_core::diag::Severity;
use rapid_core::lexer::{self, Kw, Span, Token, TokenKind};
use rapid_core::parser;
use rapid_core::target::Target;
use station_model::scene::{ObjectId, ObjectKind, Pose, TargetId};
use std::collections::{BTreeMap, HashMap, HashSet};

/// What Code → Station changed, and what it carries as written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeSync {
    /// Something in the station changed (one undo step was recorded).
    pub changed: bool,
    /// Paths of the station program now.
    pub paths: usize,
    /// Moves in them (and in a `main` as written).
    pub moves: usize,
    /// Statements carried as code rows in the routines' bodies (comment
    /// lines not counted).
    pub code_rows: usize,
    /// Paths the station had that the code does not have.
    pub paths_removed: Vec<String>,
    /// Targets added.
    pub targets_added: usize,
    /// Targets moved or put in another work object.
    pub targets_changed: usize,
    /// Work objects added.
    pub frames_added: usize,
    /// Work objects moved.
    pub frames_moved: usize,
    /// The robot's new tool, when it changed (`tool0`: taken off).
    pub tool: Option<String>,
    /// Configurations kept as the code writes them (pinned).
    pub pinned: usize,
    /// What the take carries as written that is worth knowing, one
    /// sentence each.
    pub notes: Vec<String>,
}

impl CodeSync {
    /// One line for the status bar.
    #[must_use]
    pub fn summary(&self) -> String {
        let mut s = if self.changed {
            fill(
                tw(W::CodeSyncDone),
                &[
                    &self.paths,
                    &self.moves,
                    &self.code_rows,
                    &self.targets_added,
                    &self.targets_changed,
                    &self.frames_added,
                    &self.frames_moved,
                ],
            )
        } else {
            tw(W::CodeSyncUnchanged).to_owned()
        };
        if let Some(tool) = &self.tool {
            s.push_str(&fill(tw(W::CodeSyncTool), &[tool]));
        }
        if self.pinned > 0 {
            s.push_str(&fill(tw(W::CodeSyncPinned), &[&self.pinned]));
        }
        if !self.paths_removed.is_empty() {
            s.push_str(&fill(
                tw(W::CodeSyncRemoved),
                &[&self.paths_removed.join(", ")],
            ));
        }
        if !self.notes.is_empty() {
            s.push_str(&fill(tw(W::CodeSyncNotes), &[&self.notes.len()]));
        }
        s
    }
}

impl AppState {
    /// Code → Station on the program's own code (the Code tab's text).
    ///
    /// # Errors
    /// A sentence when there is no code yet, no robot, or the code does not
    /// build; nothing changes then.
    pub fn sync_from_rapid(&mut self) -> Result<CodeSync, String> {
        let text = self
            .rapid
            .as_ref()
            .map(|c| c.text.clone())
            .ok_or_else(|| tw(W::CodeSyncNoCode).to_owned())?;
        self.sync_from_code(&text)
    }

    /// Make the station match `text`, a RAPID module, as one undo step;
    /// the text becomes the program's code, in sync with the station.
    ///
    /// # Errors
    /// A sentence when the station has no robot or the code does not
    /// build; nothing changes then.
    pub fn sync_from_code(&mut self, text: &str) -> Result<CodeSync, String> {
        let Some(robot) = self.robot.as_ref() else {
            return Err(tw(W::CodeSyncNoRobot).to_owned());
        };
        // The code exactly as the station writes it now: nothing to take.
        if let Some(generated) = self.writes_already(text) {
            let report = CodeSync {
                paths: self.program.paths.len(),
                moves: self.program.all_rows().count(),
                code_rows: code_rows(&self.program),
                ..CodeSync::default()
            };
            self.rapid = Some(RapidCode {
                text: text.to_owned(),
                synced_from: generated,
                station_from: Some(text.to_owned()),
            });
            return Ok(report);
        }
        // What is carried is kept with LF line ends, so the take reads the
        // text with them (the lines and columns stay the same).
        let lf = program::carried(text);
        let module_name = module_name_of(&lf).unwrap_or_else(|| self.program.module_name.clone());
        let rw = Target::parse(&self.program.robotware).ok();
        // The build reads a task image put together from the module, so the
        // module's own syntax tree, with its positions and comments, is read
        // beside it, on a thread of its own (a large module takes about as
        // long to read as to build).
        let read = || match rw.as_ref() {
            Some(t) => (
                parser::parse_module_for(&lf, t),
                lexer::lex_with(&lf, t.reserved_words()),
            ),
            None => (parser::parse_module(&lf), lexer::lex(&lf)),
        };
        let (build, (parsed, tokens)) = std::thread::scope(|scope| {
            let reading = scope.spawn(read);
            let build = imported::build_texts(
                &[(format!("{module_name}.mod"), lf.clone())],
                rw.as_ref(),
                &robot.model,
            );
            // The parser never panics; should its thread end without an
            // answer all the same, the module is read again here.
            (build, reading.join().unwrap_or_else(|_| read()))
        });
        if build.errors() > 0 || build.module.is_none() {
            return Err(build_failure(&build));
        }
        let Some(ast) = parsed.module else {
            return Err(build_failure(&build));
        };
        let src = Source::new(&lf, &tokens);
        let mut report = CodeSync::default();
        let mut undo: Vec<Step> = Vec::new();
        if let Err(e) = self.take_code(&build, &ast, &src, &mut report, &mut undo) {
            // All or nothing.
            for step in undo.into_iter().rev() {
                let _ = self.apply_step(step);
            }
            return Err(e);
        }
        report.paths = self.program.paths.len();
        report.moves = self.program.all_rows().count();
        report.code_rows = code_rows(&self.program);
        report.changed = !undo.is_empty();
        if report.changed {
            undo.reverse();
            self.journal.record(
                Step::Batch(undo),
                tw(W::JournalCodeToStation).to_owned(),
                None,
            );
        }
        // The code stays as written, in sync with the station now; the
        // station writes it back as the same syntax tree (the tests hold
        // the take to that), unless it cannot write the program at all.
        let generated = program::generate_source(&self.station, self.robot.as_ref(), &self.program)
            .unwrap_or_default();
        if generated.is_empty() {
            report.notes.push(tw(W::CodeSyncMore).to_owned());
        }
        self.rapid = Some(RapidCode {
            text: text.to_owned(),
            synced_from: generated,
            station_from: Some(text.to_owned()),
        });
        Ok(report)
    }

    /// The text the station writes now, when `text` is exactly it (the
    /// code was synchronized and neither side changed since).
    fn writes_already(&self, text: &str) -> Option<String> {
        let code = self.rapid.as_ref()?;
        if code.synced_from != text {
            return None;
        }
        let now =
            program::generate_source(&self.station, self.robot.as_ref(), &self.program).ok()?;
        (now == text).then_some(now)
    }

    /// Work objects, targets, the tool and the program from the build and
    /// the syntax tree; each change made pushes the step that takes it
    /// back.
    fn take_code(
        &mut self,
        build: &CellBuild,
        ast: &Module,
        src: &Source<'_>,
        report: &mut CodeSync,
        undo: &mut Vec<Step>,
    ) -> Result<(), String> {
        let declared = Declared::of(ast);
        let frame_ids = self.take_frames(build, &declared, report, undo)?;
        let target_ids = self.take_targets(build, &frame_ids, &declared, report, undo)?;
        let frames_by_name: HashMap<String, ObjectId> = frame_ids
            .iter()
            .filter_map(|(i, id)| build.frames.get(*i).map(|f| (lower(&f.name), *id)))
            .collect();
        let targets_by_name: HashMap<String, TargetId> = target_ids
            .iter()
            .filter_map(|(i, id)| build.targets.get(*i).map(|t| (lower(&t.name), *id)))
            .collect();

        // The routines that become paths: procedures without parameters
        // (not `CellRoutine::runnable`, which also takes procedures whose
        // parameters are all optional) and trap routines.
        let mut path_names: Vec<String> = Vec::new();
        for decl in &ast.decls {
            if let Decl::Routine(r) = decl
                && is_path(r)
            {
                path_names.push(r.name.text.clone());
            }
        }
        let mut taker = Taker::new(src, build, &target_ids, self, path_names);

        // The module, declaration by declaration.
        let mut layout: Vec<Pending> = Vec::new();
        let mut remembered: Vec<(DeclKey, String, String)> = Vec::new();
        let mut speeds: BTreeMap<String, SpeedDef> = BTreeMap::new();
        let mut paths: Vec<ProgramPath> = Vec::new();
        let mut main = MainDef::Absent;
        let mut cursor = 0usize;
        for decl in &ast.decls {
            let Some(span) = decl_span(decl) else {
                continue;
            };
            // A routine kept as rows takes no comment of its own: those
            // before it stand before it as comment lines, one after its
            // last line goes with what follows.
            if let Decl::Routine(r) = decl
                && (is_main(r) || taker.path_names.contains(&r.name.text))
            {
                let lead = src.comment_lines(cursor, span.start);
                if !lead.is_empty() {
                    layout.push(Pending::Item(LayoutItem::Code(lead.join("\n"))));
                }
                cursor = span.end;
                if is_main(r) {
                    let mut routine = taker.routine(r);
                    routine.in_main = false;
                    main = MainDef::Explicit(Box::new(routine));
                    layout.push(Pending::Item(LayoutItem::Main));
                } else {
                    paths.push(taker.routine(r));
                    layout.push(Pending::Item(LayoutItem::Path(r.name.text.clone())));
                }
                continue;
            }
            let lead = src.comment_lines(cursor, span.start);
            let trailing = src.trailing(span.end);
            let end = trailing.map_or(span.end, |c| c.end);
            cursor = end;
            let carried = || with_lead(&lead, &src.block(span.start, end));
            // Declarations of what the station owns: remembered as written,
            // the comments before and after them as their lead.
            let owned_lead = || {
                let mut lines = lead.clone();
                lines.extend(trailing.map(|c| src.slice(c).trim_end().to_owned()));
                lines.join("\n")
            };
            let item = match decl {
                Decl::Data(d) if d.dims.is_empty() => {
                    let name = lower(&d.name.text);
                    let key = match type_of(d).as_str() {
                        "wobjdata" => frames_by_name.get(&name).map(|id| DeclKey::WorkObject(*id)),
                        "robtarget" => targets_by_name.get(&name).map(|id| DeclKey::Target(*id)),
                        "speeddata" => declared_speed(build, &d.name.text).map(|def| {
                            speeds.insert(d.name.text.clone(), def);
                            DeclKey::Speed(d.name.text.clone())
                        }),
                        "tooldata" => {
                            layout.push(Pending::Tool {
                                name: d.name.text.clone(),
                                code: carried(),
                                text: src.block(span.start, span.end),
                                lead: owned_lead(),
                            });
                            continue;
                        }
                        _ => None,
                    };
                    match key {
                        Some(key) => {
                            remembered.push((
                                key.clone(),
                                src.block(span.start, span.end),
                                owned_lead(),
                            ));
                            match key {
                                DeclKey::WorkObject(id) => LayoutItem::WorkObject(id),
                                DeclKey::Target(id) => LayoutItem::Target(id),
                                DeclKey::Speed(name) => LayoutItem::Speed(name),
                                DeclKey::Tool => LayoutItem::Tool,
                            }
                        }
                        None => LayoutItem::Code(carried()),
                    }
                }
                Decl::Routine(r) => {
                    let named = r.name.text.as_str();
                    match &r.kind {
                        RoutineKind::Func { .. } => taker.note(W::CodeSyncNotPath, named),
                        RoutineKind::Proc if !r.params.is_empty() => {
                            taker.note(W::CodeSyncNotPath, named);
                        }
                        RoutineKind::Proc | RoutineKind::Trap => {
                            taker.note(W::CodeSyncNameCarried, named);
                        }
                    }
                    LayoutItem::Code(carried())
                }
                _ => LayoutItem::Code(carried()),
            };
            layout.push(Pending::Item(item));
        }
        let tail = src.comment_lines(cursor, src.text.len()).join("\n");

        // The tool most move rows name.
        let tools = std::mem::take(&mut taker.tools);
        let chosen = self.take_tool(build, &tools, &declared, report, undo)?;
        let robot_tool = self
            .robot
            .as_ref()
            .and_then(|r| r.tool.as_ref())
            .map_or_else(|| "tool0".to_owned(), |t| t.name.clone());
        let mut tool_taken = false;
        let layout: Vec<LayoutItem> = layout
            .into_iter()
            .map(|item| match item {
                Pending::Item(item) => item,
                Pending::Tool {
                    name,
                    code,
                    text,
                    lead,
                } => {
                    if !tool_taken && chosen.as_deref().is_some_and(|c| c == name) {
                        tool_taken = true;
                        remembered.push((DeclKey::Tool, text, lead));
                        LayoutItem::Tool
                    } else {
                        LayoutItem::Code(code)
                    }
                }
            })
            .collect();
        // A move naming the robot's tool as it is declared names no tool of
        // its own.
        let own_tool = |path: &mut ProgramPath| {
            for row in &mut path.rows {
                if row.tool.as_deref() == Some(robot_tool.as_str()) {
                    row.tool = None;
                }
            }
        };
        for path in &mut paths {
            own_tool(path);
        }
        if let MainDef::Explicit(m) = &mut main {
            own_tool(m);
        }
        // A path made from a process template keeps its tag while its
        // moves are as many as before.
        for path in &mut paths {
            path.process = self
                .program
                .paths
                .iter()
                .find(|old| {
                    old.name.eq_ignore_ascii_case(&path.name) && old.rows.len() == path.rows.len()
                })
                .and_then(|old| old.process.clone());
            path.in_main = match &main {
                MainDef::Explicit(m) => m.calls_of(&path.name) > 0,
                MainDef::Generated | MainDef::Absent => false,
            };
        }
        report.notes.append(&mut taker.notes);

        // The program; the code's configurations pinned where the walk
        // would write others; then the declarations remembered, with what
        // the station writes for them now.
        let mut program = Program {
            module_name: ast.name.text.clone(),
            robotware: self.program.robotware.clone(),
            paths,
            confs: self.program.confs.clone(),
            speeds,
            // Which text runs is the user's choice; taking the code into
            // the station does not change it.
            runs: self.program.runs,
            main,
            doc: ModuleDoc {
                attributes: ast.attributes.iter().map(|a| a.text.clone()).collect(),
                layout,
                remembered: BTreeMap::new(),
                tail,
            },
        };
        program
            .confs
            .retain(|id, _| !target_ids.values().any(|t| t == id));
        if let Some(chain) = program.call_cycle() {
            return Err(program::ProgramError::RecursiveCall(chain).to_string());
        }
        report.paths_removed = self
            .program
            .paths
            .iter()
            .filter(|old| program.path_index(&old.name).is_none())
            .map(|old| old.name.clone())
            .collect();
        let before = std::mem::replace(&mut self.program, program);
        let (pinned, confs) = self.pin_code_confs(build, &target_ids);
        report.pinned = pinned;
        if let Err(e) = program::remember_with(
            &self.station,
            self.robot.as_ref(),
            &mut self.program,
            remembered,
            &confs,
        ) {
            self.program = before;
            return Err(e.to_string());
        }
        if self.program != before {
            undo.push(Step::Program(Box::new(before)));
        }
        Ok(())
    }

    /// Fixed work objects the module declares: matched by name, moved or
    /// added; a name that differs only in case takes the code's spelling.
    fn take_frames(
        &mut self,
        build: &CellBuild,
        declared: &Declared,
        report: &mut CodeSync,
        undo: &mut Vec<Step>,
    ) -> Result<BTreeMap<usize, ObjectId>, String> {
        let mut ids = BTreeMap::new();
        for (i, f) in build.frames.iter().enumerate() {
            if !declared.frames.contains(&lower(&f.name)) {
                continue;
            }
            if f.robhold {
                report
                    .notes
                    .push(fill(tw(W::CodeSyncFrameHeld), &[&f.name]));
                continue;
            }
            if !f.ufprog {
                report
                    .notes
                    .push(fill(tw(W::CodeSyncFrameMoving), &[&f.name]));
                continue;
            }
            if program::check_ident(&f.name).is_err() {
                report
                    .notes
                    .push(fill(tw(W::CodeSyncNameCarried), &[&f.name]));
                continue;
            }
            let existing = self
                .station
                .objects()
                .iter()
                .find(|o| o.kind == ObjectKind::WorkObject && o.name.eq_ignore_ascii_case(&f.name))
                .map(|o| (o.id, o.parent, o.name != f.name));
            match existing {
                Some((id, parent, respelt)) => {
                    let now = self.station.world_pose(id).unwrap_or(Pose::IDENTITY);
                    if !same_pose(now, f.world) {
                        let local = match parent.and_then(|p| self.station.world_pose(p)) {
                            Some(pw) => pw.inverse().compose(f.world),
                            None => f.world,
                        };
                        undo.push(self.apply_step(Step::ObjectPose { id, pose: local })?);
                        report.frames_moved += 1;
                    }
                    if respelt {
                        undo.push(self.apply_step(Step::ObjectName {
                            id,
                            name: f.name.clone(),
                        })?);
                    }
                    ids.insert(i, id);
                }
                None => {
                    let id = self
                        .station
                        .add_object(f.name.clone(), ObjectKind::WorkObject, f.world, None)
                        .map_err(|e| e.to_string())?;
                    undo.push(Step::RemoveObject(id));
                    report.frames_added += 1;
                    ids.insert(i, id);
                }
            }
        }
        Ok(ids)
    }

    /// Targets the module declares: matched by name, moved (or put in their
    /// work object) or added; a name that differs only in case takes the
    /// code's spelling.
    fn take_targets(
        &mut self,
        build: &CellBuild,
        frame_ids: &BTreeMap<usize, ObjectId>,
        declared: &Declared,
        report: &mut CodeSync,
        undo: &mut Vec<Step>,
    ) -> Result<BTreeMap<usize, TargetId>, String> {
        let mut ids = BTreeMap::new();
        // The station's targets by name, each name's first (a large module
        // names thousands).
        let mut by_name: HashMap<String, (TargetId, Option<ObjectId>, Pose, String)> =
            HashMap::new();
        for s in self.station.targets() {
            by_name
                .entry(lower(&s.name))
                .or_insert_with(|| (s.id, s.frame, s.pose, s.name.clone()));
        }
        for (i, t) in build.targets.iter().enumerate() {
            let key = lower(&t.name);
            if !declared.targets.contains(&key) {
                continue;
            }
            if program::check_ident(&t.name).is_err() {
                report
                    .notes
                    .push(fill(tw(W::CodeSyncNameCarried), &[&t.name]));
                continue;
            }
            let existing = by_name
                .get(&key)
                .map(|(id, frame, pose, name)| (*id, *frame, *pose, *name != t.name));
            let frame = match &t.frame {
                // Unused in the code: no move says which work object its
                // values are in; a station target keeps its own.
                FrameRef::World if t.uses == 0 => existing.and_then(|(_, f, _, _)| f),
                FrameRef::World => None,
                FrameRef::Frame(fi) => match frame_ids.get(fi) {
                    Some(id) => Some(*id),
                    None => {
                        report
                            .notes
                            .push(fill(tw(W::CodeSyncTargetUnplaced), &[&t.name]));
                        continue;
                    }
                },
                FrameRef::Unresolved(_) => {
                    report
                        .notes
                        .push(fill(tw(W::CodeSyncTargetUnplaced), &[&t.name]));
                    continue;
                }
            };
            if t.mixed_frames {
                let kept = frame
                    .and_then(|f| self.station.object(f))
                    .map_or_else(|| "wobj0".to_owned(), |o| o.name.clone());
                report
                    .notes
                    .push(fill(tw(W::CodeSyncMixedFrames), &[&t.name, &kept]));
            }
            match existing {
                Some((id, f0, p0, respelt)) => {
                    if f0 != frame || !same_pose(p0, t.local) {
                        undo.push(self.apply_step(Step::TargetFrame {
                            id,
                            frame,
                            pose: t.local,
                        })?);
                        report.targets_changed += 1;
                    }
                    if respelt {
                        undo.push(self.apply_step(Step::TargetName {
                            id,
                            name: t.name.clone(),
                        })?);
                    }
                    ids.insert(i, id);
                }
                None => {
                    let id = self.station.add_target(t.name.clone(), t.local, frame);
                    undo.push(Step::RemoveTarget(id));
                    report.targets_added += 1;
                    ids.insert(i, id);
                }
            }
        }
        Ok(ids)
    }

    /// The robot's tool: the one most move rows name, when the module
    /// declares it. Returns the name of the tool declaration that is the
    /// robot's tool now (`None`: `tool0`, or the robot keeps its tool).
    fn take_tool(
        &mut self,
        build: &CellBuild,
        used: &BTreeMap<String, (String, usize)>,
        declared: &Declared,
        report: &mut CodeSync,
        undo: &mut Vec<Step>,
    ) -> Result<Option<String>, String> {
        let Some((written, count)) = used
            .values()
            .max_by_key(|(_, n)| *n)
            .map(|(w, n)| (w.clone(), *n))
        else {
            return Ok(None);
        };
        let total: usize = used.values().map(|(_, n)| n).sum();
        let current = self.robot.as_ref().and_then(|r| r.tool.clone());
        let want: Option<ToolDef> = if written.eq_ignore_ascii_case("tool0") {
            None
        } else {
            let Some(ct) = build
                .tools
                .iter()
                .find(|t| t.name.eq_ignore_ascii_case(&written))
                .filter(|t| declared.tools.contains(&lower(&t.name)))
            else {
                return Ok(None);
            };
            if !ct.robhold {
                report
                    .notes
                    .push(fill(tw(W::CodeSyncToolStationary), &[&ct.name]));
                return Ok(None);
            }
            let fallback = current.clone().unwrap_or_default();
            let (mass_kg, cog) =
                tool_load(build, ct.data).unwrap_or((fallback.mass_kg, fallback.cog));
            let tool = ToolDef {
                name: ct.name.clone(),
                tframe: ct.tframe,
                mass_kg,
                cog,
            };
            if let Some(why) = tool.problem() {
                report
                    .notes
                    .push(fill(tw(W::CodeSyncToolRefused), &[&ct.name, &why]));
                return Ok(None);
            }
            Some(tool)
        };
        let shown = want
            .as_ref()
            .map_or("tool0", |t| t.name.as_str())
            .to_owned();
        if total > count {
            report
                .notes
                .push(fill(tw(W::CodeSyncOtherTools), &[&(total - count), &shown]));
        }
        let chosen = want.as_ref().map(|t| t.name.clone());
        let same =
            current.as_ref().map(ToolDef::rapid_decl) == want.as_ref().map(ToolDef::rapid_decl);
        if !same {
            undo.push(self.apply_step(Step::RobotTool(want.map(Box::new)))?);
            report.tool = Some(shown);
        }
        Ok(chosen)
    }

    /// Pin the code's configuration on every target the program moves to
    /// where Synchronize to RAPID would write another one. A pin changes
    /// how the robot arrives after it, so this runs again until nothing
    /// more differs. Returns how many were pinned and the configurations
    /// Synchronize to RAPID writes now (`written_target_confs` of the
    /// program as it is left).
    fn pin_code_confs(
        &mut self,
        build: &CellBuild,
        ids: &BTreeMap<usize, TargetId>,
    ) -> (usize, BTreeMap<TargetId, [i32; 4]>) {
        let wanted: Vec<(TargetId, ConfData)> = ids
            .iter()
            .filter(|(_, id)| self.program.rows_using(**id) > 0)
            .filter_map(|(ci, id)| {
                build
                    .targets
                    .get(*ci)
                    .and_then(|t| imported::conf_of(t.robconf))
                    .map(|c| (*id, c))
            })
            .collect();
        let mut pinned = 0;
        for _ in 0..=wanted.len() {
            let written =
                program::written_target_confs(&self.station, self.robot.as_ref(), &self.program);
            let mut more = false;
            for (id, conf) in &wanted {
                let code = [conf.cf1, conf.cf4, conf.cf6, conf.cfx];
                if written.get(id) != Some(&code) && self.program.confs.get(id) != Some(conf) {
                    self.program.confs.insert(*id, *conf);
                    pinned += 1;
                    more = true;
                }
            }
            if !more {
                // Nothing was pinned since these were walked.
                return (pinned, written);
            }
        }
        let written =
            program::written_target_confs(&self.station, self.robot.as_ref(), &self.program);
        (pinned, written)
    }
}

/// A module declaration whose layout item waits for the robot's tool to be
/// known.
enum Pending {
    /// Known.
    Item(LayoutItem),
    /// A `tooldata`: the robot's tool when the take chooses it, else carried.
    Tool {
        /// Its name as declared.
        name: String,
        /// Carried text: its lead comments and the declaration.
        code: String,
        /// The declaration as written.
        text: String,
        /// The comments that go with it.
        lead: String,
    },
}

/// The names of the station's kinds of data the module declares at its own
/// level (not inside a routine, not arrays), lower case.
struct Declared {
    frames: HashSet<String>,
    targets: HashSet<String>,
    tools: HashSet<String>,
}

impl Declared {
    fn of(ast: &Module) -> Self {
        let mut out = Self {
            frames: HashSet::new(),
            targets: HashSet::new(),
            tools: HashSet::new(),
        };
        for decl in &ast.decls {
            let Decl::Data(d) = decl else { continue };
            if !d.dims.is_empty() {
                continue;
            }
            let set = match type_of(d).as_str() {
                "wobjdata" => &mut out.frames,
                "robtarget" => &mut out.targets,
                "tooldata" => &mut out.tools,
                _ => continue,
            };
            set.insert(lower(&d.name.text));
        }
        out
    }
}

/// The module's text with its comments, for slicing statements and
/// declarations as written.
struct Source<'a> {
    text: &'a str,
    tokens: &'a [Token],
    /// Every comment, in text order.
    comments: Vec<Span>,
}

impl<'a> Source<'a> {
    fn new(text: &'a str, tokens: &'a [Token]) -> Self {
        Self {
            text,
            tokens,
            comments: tokens
                .iter()
                .filter(|t| t.kind == TokenKind::Comment)
                .map(|t| t.span)
                .collect(),
        }
    }

    fn slice(&self, span: Span) -> &'a str {
        span.text(self.text)
    }

    /// The comments that start in `from..to`.
    fn comments_in(&self, from: usize, to: usize) -> &[Span] {
        let a = self.comments.partition_point(|c| c.start < from);
        let b = self.comments.partition_point(|c| c.start < to).max(a);
        self.comments.get(a..b).unwrap_or(&[])
    }

    /// Those comments as lines of their own.
    fn comment_lines(&self, from: usize, to: usize) -> Vec<String> {
        self.comments_in(from, to)
            .iter()
            .map(|c| self.slice(*c).trim_end().to_owned())
            .collect()
    }

    /// The comment on the same line right after `end`, with only spaces
    /// and tabs between.
    fn trailing(&self, end: usize) -> Option<Span> {
        let rest = self.text.get(end..)?;
        let at = end + (rest.len() - rest.trim_start_matches([' ', '\t']).len());
        let i = self.comments.partition_point(|c| c.start < at);
        self.comments.get(i).filter(|c| c.start == at).copied()
    }

    /// `start..end` as written, the lines after the first moved left by the
    /// column the first starts at (so that lines put before it keep their
    /// place), each without trailing blanks.
    fn block(&self, start: usize, end: usize) -> String {
        let slice = self.text.get(start..end).unwrap_or("");
        if !slice.contains('\n') {
            return slice.trim_end().to_owned();
        }
        let line_start = self
            .text
            .get(..start)
            .and_then(|t| t.rfind('\n'))
            .map_or(0, |i| i + 1);
        let before = self.text.get(line_start..start).unwrap_or("");
        let column = if before.chars().all(|c| c == ' ' || c == '\t') {
            before.chars().count()
        } else {
            0
        };
        let mut out = String::with_capacity(slice.len());
        for (k, line) in slice.split('\n').enumerate() {
            if k > 0 {
                out.push('\n');
            }
            let cut = if k == 0 {
                0
            } else {
                line.char_indices()
                    .take(column)
                    .take_while(|(_, c)| *c == ' ' || *c == '\t')
                    .last()
                    .map_or(0, |(i, c)| i + c.len_utf8())
            };
            out.push_str(line.get(cut..).unwrap_or(line).trim_end());
        }
        out
    }

    /// Where a routine's last line (`ENDPROC`, `ENDTRAP`) starts.
    fn routine_end(&self, span: Span) -> usize {
        let to = self.tokens.partition_point(|t| t.span.start < span.end);
        self.tokens
            .get(..to)
            .and_then(|tokens| tokens.iter().rev().find(|t| !t.kind.is_trivia()))
            .map_or(span.end, |t| t.span.start.max(span.start))
    }

    /// The `BACKWARD`, `ERROR` and `UNDO` words that open a routine's
    /// sections, in order: where each starts and ends.
    fn section_marks(&self, r: &RoutineDecl, end: usize) -> Vec<(usize, usize, Kw)> {
        // What the routine's data and statements cover: a word inside them
        // opens no section.
        let mut covered: Vec<Span> = r.locals.iter().map(|d| d.span).collect();
        covered.extend(r.body.iter().map(Stmt::span));
        for section in [&r.backward, &r.undo].into_iter().flatten() {
            covered.extend(section.iter().map(Stmt::span));
        }
        if let Some((list, stmts)) = &r.error {
            covered.extend(list.iter().map(Expr::span));
            covered.extend(stmts.iter().map(Stmt::span));
        }
        covered.sort_by_key(|s| s.start);
        let from = self.tokens.partition_point(|t| t.span.start < r.span.start);
        let to = self
            .tokens
            .partition_point(|t| t.span.start < end)
            .max(from);
        let mut marks = Vec::new();
        let mut c = 0usize;
        for t in self.tokens.get(from..to).unwrap_or(&[]) {
            let TokenKind::Keyword(kw @ (Kw::Backward | Kw::Error | Kw::Undo)) = t.kind else {
                continue;
            };
            while covered.get(c).is_some_and(|s| s.end <= t.span.start) {
                c += 1;
            }
            if covered.get(c).is_some_and(|s| s.start <= t.span.start) {
                continue;
            }
            marks.push((t.span.start, t.span.end, kw));
        }
        marks
    }
}

/// Turning a module's routines into paths, statement by statement.
struct Taker<'a> {
    src: &'a Source<'a>,
    build: &'a CellBuild,
    /// Where each move of the build starts in the text → the move.
    moves_at: HashMap<usize, usize>,
    /// Code target (index into the build's targets) → station target.
    targets: &'a BTreeMap<usize, TargetId>,
    /// Each station target's name and work object.
    station_targets: HashMap<TargetId, (String, Option<ObjectId>)>,
    /// Each station object's name.
    object_names: HashMap<ObjectId, String>,
    /// The routines that become paths, as declared.
    path_names: Vec<String>,
    /// Tools the move rows name: lower-case name → (as written, rows).
    tools: BTreeMap<String, (String, usize)>,
    /// What the take carries as written that is worth knowing.
    notes: Vec<String>,
}

impl<'a> Taker<'a> {
    fn new(
        src: &'a Source<'a>,
        build: &'a CellBuild,
        targets: &'a BTreeMap<usize, TargetId>,
        state: &AppState,
        path_names: Vec<String>,
    ) -> Self {
        let mut moves_at = HashMap::new();
        for (i, mv) in build.moves.iter().enumerate() {
            if let Some((0, span)) = mv.stmt_span() {
                moves_at.insert(span.start, i);
            }
        }
        Self {
            src,
            build,
            moves_at,
            targets,
            station_targets: state
                .station
                .targets()
                .iter()
                .map(|t| (t.id, (t.name.clone(), t.frame)))
                .collect(),
            object_names: state
                .station
                .objects()
                .iter()
                .map(|o| (o.id, o.name.clone()))
                .collect(),
            path_names,
            tools: BTreeMap::new(),
            notes: Vec::new(),
        }
    }

    fn note(&mut self, key: W, name: &str) {
        self.notes.push(fill(tw(key), &[&name]));
    }

    /// One routine as a path: its data, its statements as moves, calls and
    /// code rows, its sections, each comment where it stands.
    fn routine(&mut self, r: &RoutineDecl) -> ProgramPath {
        let src = self.src;
        let mut path = ProgramPath::new(r.name.text.clone());
        path.in_main = false;
        path.kind = match r.kind {
            RoutineKind::Trap => PathKind::Trap,
            RoutineKind::Proc | RoutineKind::Func { .. } => PathKind::Proc,
        };
        path.local = r.local;
        let end = src.routine_end(r.span);
        let marks = src.section_marks(r, end);
        // Names the routine's own data declares: a move naming one of them
        // does not move to the station's target of that name.
        let own: HashSet<String> = r.locals.iter().map(|d| lower(&d.name.text)).collect();
        let mut cursor = r.span.start;
        for d in &r.locals {
            let lead = src.comment_lines(cursor, d.span.start);
            let to = src.trailing(d.span.end).map_or(d.span.end, |c| c.end);
            path.locals
                .push(with_lead(&lead, &src.block(d.span.start, to)));
            cursor = to;
        }
        let mut moving = 0usize;
        let body_end = marks.first().map_or(end, |m| m.0);
        let mut steps = Vec::with_capacity(r.body.len());
        for stmt in &r.body {
            let span = stmt.span();
            steps.extend(
                src.comment_lines(cursor, span.start)
                    .into_iter()
                    .map(PathStep::Instr),
            );
            let trailing = src.trailing(span.end);
            let to = trailing.map_or(span.end, |c| c.end);
            if let Some(mut row) = self.move_row(stmt, &own) {
                row.comment = trailing.map(|c| src.slice(c).trim_end().to_owned());
                steps.push(PathStep::Move(row));
            } else if let Some(callee) = self.path_call(stmt) {
                steps.push(PathStep::Call(callee));
                // A call step has no comment of its own: the comment of its
                // line follows it as a line of its own.
                if let Some(c) = trailing {
                    steps.push(PathStep::Instr(src.slice(c).trim_end().to_owned()));
                }
            } else {
                if moves_robot(stmt) {
                    moving += 1;
                }
                steps.push(PathStep::Instr(src.block(span.start, to)));
            }
            cursor = to;
        }
        steps.extend(
            src.comment_lines(cursor, body_end)
                .into_iter()
                .map(PathStep::Instr),
        );
        path.set_steps(steps);
        for (k, &(_, word_end, kw)) in marks.iter().enumerate() {
            let next = marks.get(k + 1).map_or(end, |m| m.0);
            cursor = word_end;
            match kw {
                Kw::Backward => {
                    let stmts = r.backward.as_deref().unwrap_or_default();
                    path.backward = Some(self.section(stmts, &mut cursor, next, &mut moving));
                }
                Kw::Error => {
                    let (list, stmts) = r
                        .error
                        .as_ref()
                        .map_or((&[][..], &[][..]), |(l, s)| (l.as_slice(), s.as_slice()));
                    let errors = list
                        .iter()
                        .map(|e| src.block(e.span().start, e.span().end))
                        .collect();
                    if let Some(last) = list.last() {
                        cursor = cursor.max(last.span().end);
                    }
                    let steps = self.section(stmts, &mut cursor, next, &mut moving);
                    path.error = Some(Handler { errors, steps });
                }
                Kw::Undo => {
                    let stmts = r.undo.as_deref().unwrap_or_default();
                    path.undo = Some(self.section(stmts, &mut cursor, next, &mut moving));
                }
                _ => {}
            }
        }
        if moving > 0 {
            self.notes
                .push(fill(tw(W::CodeSyncCodeMoves), &[&r.name.text, &moving]));
        }
        path
    }

    /// A section's statements as written, each comment line where it
    /// stands.
    fn section(
        &self,
        stmts: &[Stmt],
        cursor: &mut usize,
        end: usize,
        moving: &mut usize,
    ) -> Vec<String> {
        let src = self.src;
        let mut out = Vec::with_capacity(stmts.len());
        for stmt in stmts {
            let span = stmt.span();
            out.extend(src.comment_lines(*cursor, span.start));
            let to = src.trailing(span.end).map_or(span.end, |c| c.end);
            if moves_robot(stmt) {
                *moving += 1;
            }
            out.push(src.block(span.start, to));
            *cursor = to;
        }
        out.extend(src.comment_lines(*cursor, end));
        out
    }

    /// A `MoveJ`, `MoveL` or `MoveC` as a move row, when the station writes
    /// it back the same: its points are targets the station took, written
    /// as declared; speed, zone and tool are plain names; `\WObj` is the
    /// target's work object as declared (or an explicit `wobj0` for a
    /// target in none); every other argument is an optional one, kept as
    /// written in its place; no comment stands between its arguments.
    fn move_row(&mut self, stmt: &Stmt, own: &HashSet<String>) -> Option<ProgramRow> {
        let Stmt::Call { name, args, span } = stmt else {
            return None;
        };
        let word = name.text.as_str();
        let circular = match word {
            "MoveJ" | "MoveL" => false,
            "MoveC" => true,
            _ => return None,
        };
        let mv = self.build.moves.get(*self.moves_at.get(&span.start)?)?;
        if !self.src.comments_in(span.start, span.end).is_empty() {
            return None;
        }
        let count = if circular { 5 } else { 4 };
        let mut required: Vec<&str> = Vec::with_capacity(count);
        let mut extras = Vec::new();
        let mut wobj: Option<&str> = None;
        for arg in args {
            match arg {
                Arg::Positional(e) if wobj.is_none() => required.push(plain(e)?),
                Arg::Switch {
                    name: sw, value, ..
                } if sw.eq_ignore_case("WObj") => {
                    if sw.text != "WObj" || wobj.is_some() || required.len() != count {
                        return None;
                    }
                    wobj = Some(plain(value.as_ref()?)?);
                }
                Arg::Switch { span: s, .. } => extras.push(MoveExtra {
                    after: u8::try_from(required.len()).ok()?,
                    after_wobj: wobj.is_some(),
                    text: self.src.slice(*s).to_owned(),
                }),
                _ => return None,
            }
        }
        let (via, rest) = if circular {
            (Some(*required.first()?), required.get(1..)?)
        } else {
            (None, required.as_slice())
        };
        let &[to_name, speed, zone, tool] = rest else {
            return None;
        };
        let to = self.station_target(mv.target?, to_name, own)?;
        let frame = self.station_targets.get(&to)?.1;
        let kind = match (mv.kind, via) {
            (MotionKind::Joint, None) if word == "MoveJ" => MoveKind::Joint,
            (MotionKind::Linear, None) if word == "MoveL" => MoveKind::Linear,
            (MotionKind::Circular, Some(via_name)) => {
                let via = self.station_target(mv.via?, via_name, own)?;
                // A MoveC writes one \WObj for both its points.
                if self.station_targets.get(&via)?.1 != frame {
                    return None;
                }
                MoveKind::Circular { via }
            }
            _ => return None,
        };
        let wobj0 = match (frame, wobj) {
            (None, None) => false,
            (None, Some("wobj0")) => true,
            (Some(obj), Some(w))
                if self.object_names.get(&obj).is_some_and(|n| n == w)
                    && !own.contains(&lower(w)) =>
            {
                false
            }
            _ => return None,
        };
        let mut row = ProgramRow::new(to, kind, speed, zone);
        row.tool = Some(tool.to_owned());
        row.extras = extras;
        row.wobj0 = wobj0;
        self.tools
            .entry(lower(tool))
            .or_insert_with(|| (tool.to_owned(), 0))
            .1 += 1;
        Some(row)
    }

    /// The station target a code target became, when the move writes its
    /// name as the station has it and the routine declares no data of that
    /// name.
    fn station_target(
        &self,
        code: usize,
        written: &str,
        own: &HashSet<String>,
    ) -> Option<TargetId> {
        let id = *self.targets.get(&code)?;
        let (name, _) = self.station_targets.get(&id)?;
        (name == written && !own.contains(&lower(written))).then_some(id)
    }

    /// A call of a path without arguments, written as the path is
    /// declared: the path's name.
    fn path_call(&self, stmt: &Stmt) -> Option<String> {
        let Stmt::Call { name, args, .. } = stmt else {
            return None;
        };
        if !args.is_empty() {
            return None;
        }
        self.path_names.iter().find(|n| **n == name.text).cloned()
    }
}

/// Whether a statement is, or holds, a motion instruction the station draws
/// when it is a move row (`MoveJ`, `MoveL`, `MoveC`) or a `MoveAbsJ`.
fn moves_robot(stmt: &Stmt) -> bool {
    let all = |body: &[Stmt]| body.iter().any(moves_robot);
    match stmt {
        Stmt::Call { name, .. } => ["MoveJ", "MoveL", "MoveC", "MoveAbsJ"]
            .iter()
            .any(|m| name.eq_ignore_case(m)),
        Stmt::If {
            arms, else_body, ..
        } => arms.iter().any(|(_, body)| all(body)) || else_body.as_deref().is_some_and(all),
        Stmt::While { body, .. } | Stmt::For { body, .. } => all(body),
        Stmt::Test { cases, default, .. } => {
            cases.iter().any(|c| all(&c.body)) || default.as_deref().is_some_and(all)
        }
        _ => false,
    }
}

/// A plain name (`p10`, `v200`, `tool0`), as written.
fn plain(e: &Expr) -> Option<&str> {
    match e {
        Expr::Ref(id) => Some(id.text.as_str()),
        _ => None,
    }
}

/// RAPID compares names without case.
fn lower(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// A data declaration's type name, lower case.
fn type_of(d: &DataDecl) -> String {
    lower(&d.ty.text)
}

/// `main`: a procedure of that name without parameters.
fn is_main(r: &RoutineDecl) -> bool {
    matches!(r.kind, RoutineKind::Proc) && r.params.is_empty() && r.name.eq_ignore_case("main")
}

/// A routine that becomes a path: a procedure without parameters or a trap
/// routine, other than `main`, with a name the station writes.
fn is_path(r: &RoutineDecl) -> bool {
    let kind = match r.kind {
        RoutineKind::Proc => r.params.is_empty(),
        RoutineKind::Trap => true,
        RoutineKind::Func { .. } => false,
    };
    kind && !r.name.eq_ignore_case("main") && program::check_ident(&r.name.text).is_ok()
}

/// Where a declaration is written.
fn decl_span(decl: &Decl) -> Option<Span> {
    match decl {
        Decl::Data(d) => Some(d.span),
        Decl::Routine(r) => Some(r.span),
        Decl::Record(r) => Some(r.span),
        Decl::Alias(a) => Some(a.span),
        Decl::Error(s) => Some(*s),
        _ => None,
    }
}

/// Comment lines, then `text`.
fn with_lead(lead: &[String], text: &str) -> String {
    if lead.is_empty() {
        return text.to_owned();
    }
    let mut out = lead.join("\n");
    out.push('\n');
    out.push_str(text);
    out
}

/// A speed the module declares with its value known before the program
/// runs (`[v_tcp, v_ori, v_leax, v_reax]`, speeddata §3.75), when the
/// station can write it.
fn declared_speed(build: &CellBuild, name: &str) -> Option<SpeedDef> {
    program::check_ident(name).ok()?;
    let d = build.outline.data.iter().find(|d| {
        !d.is_array && d.type_name == "speeddata" && d.name.display.eq_ignore_ascii_case(name)
    })?;
    let items = d.value.as_ref()?.as_aggregate().ok()?;
    let n = |i: usize| {
        items
            .get(i)
            .and_then(|v| v.as_num().ok())
            .filter(|x| x.is_finite())
    };
    let tcp = n(0)?;
    if !(tcp > 0.0 && tcp * 10.0 < f64::from(u32::MAX)) {
        return None;
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked positive and in range"
    )]
    let tenths = (tcp * 10.0).round() as u32;
    Some(SpeedDef {
        tcp_tenths: tenths.max(1),
        rest: Some([n(1)?, n(2)?, n(3)?]),
    })
}

/// Statements carried as code rows in the routines' bodies, comment lines
/// not counted.
fn code_rows(program: &Program) -> usize {
    program
        .routines()
        .flat_map(|p| p.instructions.iter())
        .filter(|i| {
            !i.text
                .lines()
                .map(str::trim)
                .all(|l| l.is_empty() || l.starts_with('!'))
        })
        .count()
}

/// A tool's mass and centre of gravity from its `tload` (`[mass, [x, y,
/// z], …]`, the layout [`ToolDef::rapid_decl`] writes).
fn tool_load(build: &CellBuild, data: Option<usize>) -> Option<(f64, DVec3)> {
    let d = build.outline.data.iter().find(|d| Some(d.index) == data)?;
    let items = d.value.as_ref()?.as_aggregate().ok()?;
    let load = items.get(2)?.as_aggregate().ok()?;
    let mass = load.first()?.as_num().ok()?;
    let cog = load.get(1)?.as_aggregate().ok()?;
    let n = |i: usize| cog.get(i).and_then(|v| v.as_num().ok());
    Some((mass, DVec3::new(n(0)?, n(1)?, n(2)?)))
}

/// The module's name, from its `MODULE` line.
fn module_name_of(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        if !words.next()?.eq_ignore_ascii_case("MODULE") {
            return None;
        }
        let name: String = words
            .next()?
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        (!name.is_empty()).then_some(name)
    })
}

/// Two poses that RAPID writes the same (positions and orientations to
/// the six decimals Synchronize to RAPID writes; `q` and `-q` are one
/// orientation).
fn same_pose(a: Pose, b: Pose) -> bool {
    program::fmt_pos(a.translation) == program::fmt_pos(b.translation)
        && (program::fmt_orient(a.rotation) == program::fmt_orient(b.rotation)
            || program::fmt_orient(a.rotation) == program::fmt_orient(-b.rotation))
}

/// Why the code cannot be taken: the first error and where.
fn build_failure(build: &CellBuild) -> String {
    let first = build
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error);
    let line = first.and_then(|d| d.at).map_or(1, |a| a.line);
    let message = first.map_or_else(String::new, |d| d.message.clone());
    fill(
        tw(W::CodeSyncBuildFails),
        &[&build.errors().max(1), &line, &message],
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::workflow::RapidStatus;
    use rapid_core::ast::normalize::normalized;

    fn synced() -> AppState {
        let mut state = AppState::demo();
        state.sync_to_rapid().unwrap();
        state
    }

    fn code(state: &AppState) -> String {
        state.rapid.as_ref().unwrap().text.clone()
    }

    #[test]
    fn the_stations_own_code_changes_nothing() {
        let mut state = synced();
        let before = state.program.clone();
        let targets = state.station.targets().to_vec();
        let undo = state.journal.undo_len();
        let report = state.sync_from_rapid().unwrap();
        assert!(!report.changed, "{report:#?}");
        assert_eq!(report.pinned, 0, "{report:#?}");
        assert!(report.notes.is_empty(), "{report:#?}");
        assert_eq!(state.program, before);
        assert_eq!(state.station.targets(), &targets[..]);
        assert_eq!(state.journal.undo_len(), undo);
        assert_eq!(state.rapid_status(), RapidStatus::InSync);
    }

    #[test]
    fn edited_code_moves_targets_adds_paths_and_undoes_in_one_step() {
        let mut state = synced();
        let text = code(&state);
        let old_path = state.program.paths[0].name.clone();
        let t10 = state
            .station
            .targets()
            .iter()
            .find(|t| t.name == "Target_10")
            .map(|t| (t.id, t.pose))
            .unwrap();
        // Move Target_10 in the code, add a target and a path main calls.
        let line = text
            .lines()
            .find(|l| l.contains("robtarget Target_10 :="))
            .unwrap()
            .to_owned();
        let moved = line.replacen("[50, 50, 0]", "[60, 55, 5]", 1);
        assert_ne!(line, moved, "{line}");
        let mut edited = text.replacen(&line, &moved, 1);
        let new_target =
            moved
                .replacen("Target_10", "Target_99", 1)
                .replacen("[60, 55, 5]", "[120, 80, 0]", 1);
        edited = edited.replacen(&moved, &format!("{moved}\n{new_target}"), 1);
        edited = edited.replacen("    ENDPROC\n", "        Extra;\n    ENDPROC\n", 1);
        let wobj = state
            .station
            .targets()
            .iter()
            .find(|t| t.name == "Target_10")
            .and_then(|t| t.frame)
            .and_then(|f| state.station.object(f))
            .map(|o| o.name.clone())
            .unwrap();
        edited = edited.replacen(
            "ENDMODULE",
            &format!(
                "\n    PROC Extra()\n        MoveL Target_99, v100, z1, tTool \\WObj:={wobj};\n        MoveL Target_10, v100, fine, tTool \\WObj:={wobj};\n    ENDPROC\nENDMODULE"
            ),
            1,
        );
        let tool = state
            .robot
            .as_ref()
            .and_then(|r| r.tool.as_ref())
            .map_or("tool0".to_owned(), |t| t.name.clone());
        let edited = edited.replace("tTool", &tool);
        let report = state.sync_from_code(&edited).unwrap();
        assert!(report.changed, "{report:#?}");
        assert_eq!(report.targets_added, 1, "{report:#?}");
        assert_eq!(report.targets_changed, 1, "{report:#?}");
        // Target_10 moved in its work object.
        let now = state
            .station
            .targets()
            .iter()
            .find(|t| t.id == t10.0)
            .unwrap();
        assert!((now.pose.translation - DVec3::new(60.0, 55.0, 5.0)).length() < 1e-9);
        // Extra is a path main calls after the first one; the new target
        // is in the same work object.
        let extra = state.program.path_index("Extra").unwrap();
        assert!(state.program.in_main(extra));
        assert!(state.program.paths[extra].in_main);
        assert!(state.program.path_index(&old_path).unwrap() < extra);
        assert_eq!(state.program.paths[extra].rows.len(), 2);
        let t99 = state
            .station
            .targets()
            .iter()
            .find(|t| t.name == "Target_99")
            .unwrap();
        assert_eq!(t99.frame, now.frame);
        // The station writes the code back with the change.
        let again =
            program::generate_source(&state.station, state.robot.as_ref(), &state.program).unwrap();
        assert!(again.contains("PROC Extra()"), "{again}");
        assert!(again.contains("CONST robtarget Target_99"), "{again}");
        assert_eq!(state.rapid_status(), RapidStatus::InSync);
        // One undo step takes it all back.
        state.undo().unwrap();
        assert!(state.program.path_index("Extra").is_none());
        assert!(
            state
                .station
                .targets()
                .iter()
                .all(|t| t.name != "Target_99")
        );
        let back = state
            .station
            .targets()
            .iter()
            .find(|t| t.id == t10.0)
            .unwrap();
        assert_eq!(back.pose, t10.1);
        // And redo puts it back.
        state.redo().unwrap();
        assert!(state.program.path_index("Extra").is_some());
        assert!(
            state
                .station
                .targets()
                .iter()
                .any(|t| t.name == "Target_99")
        );
    }

    #[test]
    fn code_that_does_not_build_changes_nothing() {
        let mut state = synced();
        let before = state.program.clone();
        let broken = code(&state).replacen("ENDPROC", "ENDPRC", 1);
        let err = state.sync_from_code(&broken).unwrap_err();
        assert!(err.contains("line"), "{err}");
        assert_eq!(state.program, before);
    }

    #[test]
    fn main_with_its_own_moves_stays_main_and_declared_data_keep_their_names() {
        let mut state = synced();
        let text = code(&state);
        let tool = state
            .robot
            .as_ref()
            .and_then(|r| r.tool.as_ref())
            .map_or("tool0".to_owned(), |t| t.name.clone());
        let wobj = state
            .station
            .targets()
            .iter()
            .find(|t| t.name == "Target_10")
            .and_then(|t| t.frame)
            .and_then(|f| state.station.object(f))
            .map(|o| o.name.clone())
            .unwrap();
        // A speed and a zone of the code's own, a move in main, a wait.
        let decls = "    CONST speeddata vSlow := [230, 500, 5000, 1000];\n    CONST zonedata zMine := [FALSE, 12, 18, 18, 1.8, 18, 1.8];\n";
        let mut edited = text.replacen(
            "\n    PROC main()\n",
            &format!("\n{decls}\n    PROC main()\n"),
            1,
        );
        edited = edited.replacen(
            "    PROC main()\n",
            &format!(
                "    PROC main()\n        MoveL Target_10, vSlow, zMine, {tool} \\WObj:={wobj};\n        WaitTime 0.5;\n"
            ),
            1,
        );
        let paths_before: Vec<String> =
            state.program.paths.iter().map(|p| p.name.clone()).collect();
        let report = state.sync_from_code(&edited).unwrap();
        // main is kept as written: its move, its wait and its calls, in
        // order; no path of its own is made.
        assert!(state.program.path_index("MainPath").is_none());
        assert_eq!(
            state
                .program
                .paths
                .iter()
                .map(|p| p.name.clone())
                .collect::<Vec<_>>(),
            paths_before
        );
        let main = state.program.explicit_main().expect("main as written");
        let steps = main.steps();
        assert!(
            matches!(steps.first(), Some(PathStep::Move(_))),
            "{steps:?}"
        );
        assert_eq!(
            steps.get(1),
            Some(&PathStep::Instr("WaitTime 0.5;".to_owned()))
        );
        assert!(steps.iter().skip(2).all(|s| matches!(s, PathStep::Call(_))));
        assert!((0..state.program.paths.len()).all(|i| state.program.in_main(i)));
        let row = &main.rows[0];
        assert_eq!(
            row.speed, "vSlow",
            "a speed the code declares is kept, name and value"
        );
        assert_eq!(
            state.program.speeds.get("vSlow"),
            Some(&program::SpeedDef {
                tcp_tenths: 2300,
                rest: Some([500.0, 5000.0, 1000.0])
            })
        );
        assert_eq!(row.zone, "zMine", "a zone the code declares keeps its name");
        assert!(
            state
                .program
                .doc
                .layout
                .iter()
                .any(|i| matches!(i, LayoutItem::Code(t) if t.contains("zonedata zMine"))),
            "{:?}",
            state.program.doc.layout
        );
        let src =
            program::generate_source(&state.station, state.robot.as_ref(), &state.program).unwrap();
        assert!(
            src.contains("CONST speeddata vSlow := [230, 500, 5000, 1000];"),
            "{src}"
        );
        assert!(
            src.contains("CONST zonedata zMine := [FALSE, 12, 18, 18, 1.8, 18, 1.8];"),
            "{src}"
        );
        // Nothing is lost, so nothing is to say about it.
        assert!(report.notes.is_empty(), "{report:#?}");
        assert_eq!(report.code_rows, 1, "{report:#?}");
        let rw = Target::parse("6.10.01").unwrap();
        assert_eq!(normalized(&src, Some(&rw)), normalized(&edited, Some(&rw)));
        assert_eq!(state.rapid_status(), RapidStatus::InSync);
        // Editing the code again shows it as edited.
        if let Some(c) = state.rapid.as_mut() {
            c.text.push('\n');
        }
        assert_eq!(state.rapid_status(), RapidStatus::CodeEdited);
    }

    #[test]
    fn a_work_object_and_a_tool_come_from_the_code() {
        let mut state = synced();
        let text = code(&state);
        let wobj = state
            .station
            .targets()
            .iter()
            .find(|t| t.name == "Target_10")
            .and_then(|t| t.frame)
            .and_then(|f| state.station.object(f))
            .map(|o| (o.id, o.name.clone()))
            .unwrap();
        let before = state.station.world_pose(wobj.0).unwrap();
        // The work object 25 mm higher and a new tool every move uses.
        let line = text
            .lines()
            .find(|l| l.contains(&format!("wobjdata {} :=", wobj.1)))
            .unwrap()
            .to_owned();
        let z = program::fmt_num(before.translation.z);
        let raised = line.replacen(
            &format!(", {z}]"),
            &format!(", {}]", program::fmt_num(before.translation.z + 25.0)),
            1,
        );
        assert_ne!(line, raised, "{line}");
        let mut edited = text.replacen(&line, &raised, 1);
        let old_tool = state
            .robot
            .as_ref()
            .and_then(|r| r.tool.as_ref())
            .map(|t| t.name.clone());
        let decl = "    PERS tooldata tGun := [TRUE, [[0, 0, 250], [1, 0, 0, 0]], [2.5, [0, 0, 90], [1, 0, 0, 0], 0, 0, 0]];\n";
        edited = edited.replacen("\n    PROC main()", &format!("\n{decl}    PROC main()"), 1);
        edited = match &old_tool {
            Some(name) => edited.replace(&format!(", {name} "), ", tGun "),
            None => edited.replace(", tool0 ", ", tGun "),
        };
        let report = state.sync_from_code(&edited).unwrap();
        assert_eq!(report.frames_moved, 1, "{report:#?}");
        assert_eq!(report.tool.as_deref(), Some("tGun"), "{report:#?}");
        let after = state.station.world_pose(wobj.0).unwrap();
        assert!((after.translation.z - before.translation.z - 25.0).abs() < 1e-9);
        let tool = state.robot.as_ref().and_then(|r| r.tool.clone()).unwrap();
        assert_eq!(tool.name, "tGun");
        assert!((tool.mass_kg - 2.5).abs() < 1e-12);
        assert!((tool.cog.z - 90.0).abs() < 1e-12);
        assert!((tool.tframe.translation.z - 250.0).abs() < 1e-12);
        // The robot's tool is the module's declaration, remembered as
        // written; the moves name no tool of their own.
        assert!(state.program.doc.layout.contains(&LayoutItem::Tool));
        assert!(state.program.all_rows().all(|r| r.tool.is_none()));
        // Targets stay where they are in the work object.
        assert_eq!(report.targets_changed, 0, "{report:#?}");
        state.undo().unwrap();
        assert_eq!(state.station.world_pose(wobj.0).unwrap(), before);
        assert_eq!(
            state
                .robot
                .as_ref()
                .and_then(|r| r.tool.as_ref())
                .map(|t| t.name.clone()),
            old_tool
        );
    }

    #[test]
    fn module_names_and_poses_compare_as_written() {
        assert_eq!(
            module_name_of("! a comment\nMODULE Cell_1(SYSMODULE)\nENDMODULE"),
            Some("Cell_1".to_owned())
        );
        assert_eq!(module_name_of("no module here"), None);
        let a = Pose {
            translation: DVec3::new(1.0, 2.0, 3.0),
            rotation: glam::DQuat::from_rotation_x(1.0),
        };
        let mut b = a;
        b.translation.x += 1e-8;
        assert!(same_pose(a, b));
        b.rotation = -b.rotation;
        assert!(same_pose(a, b));
        b.translation.x += 1e-3;
        assert!(!same_pose(a, b));
    }

    // ---- Statement by statement (package M5-a3) ----------------------------

    /// A module with what a station owns (a tool, a work object, a speed,
    /// four targets) and what it carries as written (a zone, module data,
    /// a procedure with a parameter, a trap routine), routine data, an
    /// error handler with RETRY, I/O, waits, a call with an argument, a
    /// loop with a move inside, and comments everywhere a comment can be.
    const CELL: &str = "MODULE Cell
    ! A cell to take.
    PERS tooldata tGun := [TRUE, [[0, 0, 200], [1, 0, 0, 0]], [2, [0, 0, 100], [1, 0, 0, 0], 0, 0, 0]];
    TASK PERS wobjdata wobjFix := [FALSE, TRUE, \"\", [[1200, -200, 600], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];
    CONST speeddata vSlow := [80, 500, 5000, 1000];
    CONST zonedata zMine := [FALSE, 12, 18, 18, 1.8, 18, 1.8];
    ! The four corners.
    CONST robtarget p1 := [[0, 0, 0], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget p2 := [[100, 0, 0], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget p3 := [[100, 100, 0], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget p4 := [[0, 100, 0], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]]; ! the last corner
    VAR num nCount := 0;

    PROC main()
        Corners;
    ENDPROC

    LOCAL PROC Corners()
        ! how often it was tried
        VAR num nTry := 0;
        MoveJ p1, v1000, z10, tGun \\WObj:=wobjFix;
        MoveL p2, vSlow, zMine, tGun \\WObj:=wobjFix; ! first edge
        Set doGun; ! gun on
        WaitDI diReady, 1 \\MaxTime:=2;
        ! wait for the part to settle
        WaitTime 0.5;
        Blink 2;
        WHILE nCount < 2 DO
            ! count
            nCount := nCount + 1;
            MoveL p3, v200, z10, tGun \\WObj:=wobjFix;
        ENDWHILE
        MoveL p4, v200, fine, tGun \\WObj:=wobjFix;
        Reset doGun;
    ERROR (ERR_WAIT_MAXTIME)
        ! once more
        IF nTry < 1 THEN
            nTry := nTry + 1;
            RETRY;
        ENDIF
        RAISE;
    ENDPROC

    PROC Blink(num times)
        FOR i FROM 1 TO times DO
            PulseDO doLamp;
        ENDFOR
    ENDPROC

    TRAP trCount
        nCount := nCount + 1;
    ENDTRAP
    ! end of the cell
ENDMODULE
";

    /// A new IRB 4600-40/2.55 station without a tool, checking for `rw`
    /// (`any`: every RobotWare).
    fn fresh(rw: &str) -> AppState {
        let mut state = AppState::new_station(&crate::modeling::NewStation {
            tool: None,
            ..crate::modeling::NewStation::default()
        })
        .unwrap();
        rw.clone_into(&mut state.program.robotware);
        state
    }

    fn written(state: &AppState) -> String {
        program::generate_source(&state.station, state.robot.as_ref(), &state.program).unwrap()
    }

    /// Take `text` into a new station for `rw`; the station and the text
    /// it writes.
    fn taken(text: &str, rw: &str) -> (AppState, CodeSync, String) {
        let mut state = fresh(rw);
        let report = state
            .sync_from_code(text)
            .unwrap_or_else(|e| panic!("{rw}: {e}"));
        let out = written(&state);
        (state, report, out)
    }

    /// The text's syntax tree without positions, for `rw`.
    fn tree(text: &str, rw: &str) -> Module {
        normalized(text, Target::parse(rw).ok().as_ref())
            .unwrap_or_else(|| panic!("does not parse for {rw}:\n{text}"))
    }

    fn assert_same_tree(original: &str, out: &str, rw: &str) {
        assert!(
            tree(out, rw) == tree(original, rw),
            "not the same tree for {rw}:\n--- original\n{original}\n--- written\n{out}"
        );
    }

    fn path<'s>(state: &'s AppState, name: &str) -> &'s ProgramPath {
        let i = state.program.path_index(name).unwrap();
        &state.program.paths[i]
    }

    fn target(state: &AppState, name: &str) -> TargetId {
        state.target_by_name(name).unwrap()
    }

    #[test]
    fn statement_span_includes_semicolon() {
        let text = "MODULE m\n    CONST robtarget pA := [[600, 0, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];\n    PROC p()\n        MoveL pA, v100, z10, tool0;\n        IF TRUE THEN\n            WaitTime 1;\n        ENDIF\n    ENDPROC\nENDMODULE\n";
        let module = parser::parse_module(text).module.unwrap();
        let Some(Decl::Routine(r)) = module.decls.get(1) else {
            panic!("{:?}", module.decls)
        };
        let slice = |s: &Stmt| s.span().text(text).to_owned();
        assert_eq!(slice(&r.body[0]), "MoveL pA, v100, z10, tool0;");
        assert_eq!(
            slice(&r.body[1]),
            "IF TRUE THEN\n            WaitTime 1;\n        ENDIF"
        );
        // The build's move points at the same statement.
        let state = fresh("6.10.01");
        let rw = Target::parse("6.10.01").unwrap();
        let build = imported::build_texts(
            &[("m.mod".to_owned(), text.to_owned())],
            Some(&rw),
            &state.robot.as_ref().unwrap().model,
        );
        assert!(build.is_clean(), "{:?}", build.diagnostics);
        assert_eq!(build.moves[0].stmt_span(), Some((0, r.body[0].span())));
    }

    #[test]
    fn io_waits_calls_become_instruction_rows() {
        let (state, report, out) = taken(CELL, "6.10.01");
        let corners = path(&state, "Corners");
        let instr = |text: &str| PathStep::Instr(text.to_owned());
        let steps = corners.steps();
        assert_eq!(steps.len(), 10, "{steps:#?}");
        assert!(matches!(steps[0], PathStep::Move(_)), "{steps:#?}");
        assert!(matches!(steps[1], PathStep::Move(_)), "{steps:#?}");
        assert_eq!(steps[2], instr("Set doGun; ! gun on"));
        assert_eq!(steps[3], instr("WaitDI diReady, 1 \\MaxTime:=2;"));
        assert_eq!(steps[4], instr("! wait for the part to settle"));
        assert_eq!(steps[5], instr("WaitTime 0.5;"));
        // A call with an argument is a code row; the procedure it calls
        // takes a parameter, so it is no path and is carried as written.
        assert_eq!(steps[6], instr("Blink 2;"));
        assert!(matches!(steps[7], PathStep::Instr(_)), "{steps:#?}");
        assert!(matches!(steps[8], PathStep::Move(_)), "{steps:#?}");
        assert_eq!(steps[9], instr("Reset doGun;"));
        assert!(state.program.path_index("Blink").is_none());
        assert!(
            report
                .notes
                .contains(&fill(tw(W::CodeSyncNotPath), &[&"Blink"])),
            "{report:#?}"
        );
        // A call of a path is a call step: main calls Corners.
        let main = state.program.explicit_main().unwrap();
        assert_eq!(main.steps(), [PathStep::Call("Corners".to_owned())]);
        // Code rows counted: Set, WaitDI, WaitTime, the call, the loop,
        // Reset in Corners; one in the trap routine.
        assert_eq!(report.code_rows, 7, "{report:#?}");
        assert!(
            report.summary().contains("7 code row(s)"),
            "{}",
            report.summary()
        );
        assert_same_tree(CELL, &out, "6.10.01");
    }

    #[test]
    fn compound_statement_is_one_row_verbatim() {
        let (state, report, out) = taken(CELL, "6.10.01");
        let corners = path(&state, "Corners");
        assert_eq!(
            corners.steps()[7],
            PathStep::Instr(
                "WHILE nCount < 2 DO\n    ! count\n    nCount := nCount + 1;\n    MoveL p3, v200, z10, tGun \\WObj:=wobjFix;\nENDWHILE"
                    .to_owned()
            )
        );
        // The move inside the loop is no move row, and the report says so;
        // its target is still the station's, in the work object.
        let p3 = target(&state, "p3");
        assert_eq!(state.program.rows_using(p3), 0);
        let wobj = state.object_by_name("wobjFix").unwrap();
        assert_eq!(
            state
                .station
                .targets()
                .iter()
                .find(|t| t.id == p3)
                .and_then(|t| t.frame),
            Some(wobj)
        );
        assert!(
            report
                .notes
                .contains(&fill(tw(W::CodeSyncCodeMoves), &[&"Corners", &1])),
            "{report:#?}"
        );
        assert_eq!(corners.rows.len(), 3);
        assert!(
            out.contains("        WHILE nCount < 2 DO\n            ! count\n"),
            "{out}"
        );
        assert_same_tree(CELL, &out, "6.10.01");
    }

    #[test]
    fn declared_zone_kept_by_name() {
        let (state, report, out) = taken(CELL, "6.10.01");
        let row = &path(&state, "Corners").rows[1];
        assert_eq!((row.speed.as_str(), row.zone.as_str()), ("vSlow", "zMine"));
        assert_eq!(
            state.program.speeds.get("vSlow"),
            Some(&SpeedDef {
                tcp_tenths: 800,
                rest: Some([500.0, 5000.0, 1000.0])
            })
        );
        assert!(
            state
                .program
                .doc
                .layout
                .contains(&LayoutItem::Speed("vSlow".to_owned()))
        );
        assert!(
            state.program.doc.layout.contains(&LayoutItem::Code(
                "CONST zonedata zMine := [FALSE, 12, 18, 18, 1.8, 18, 1.8];".to_owned()
            )),
            "{:?}",
            state.program.doc.layout
        );
        // Nothing is turned into the nearest predefined data.
        assert!(
            report.notes.iter().all(|n| !n.contains("zMine")),
            "{report:#?}"
        );
        assert!(
            out.contains("MoveL p2, vSlow, zMine, tGun \\WObj:=wobjFix; ! first edge\n"),
            "{out}"
        );
    }

    #[test]
    fn comments_survive_take_and_write() {
        let (state, report, out) = taken(CELL, "6.10.01");
        assert!(
            report.notes.iter().all(|n| n != tw(W::CodeSyncMore)),
            "{report:#?}"
        );
        for comment in [
            "! A cell to take.",
            "! The four corners.",
            "! the last corner",
            "! how often it was tried",
            "! first edge",
            "! gun on",
            "! wait for the part to settle",
            "! count",
            "! once more",
            "! end of the cell",
        ] {
            assert!(out.contains(comment), "{comment} lost:\n{out}");
        }
        // After an instruction's `;`, on its line.
        assert!(out.contains("        Set doGun; ! gun on\n"), "{out}");
        // Among the routine's data: with the declaration after it.
        assert_eq!(
            path(&state, "Corners").locals,
            ["! how often it was tried\nVAR num nTry := 0;"]
        );
        // At the end of a move's line: the row's comment.
        assert_eq!(
            path(&state, "Corners").rows[1].comment.as_deref(),
            Some("! first edge")
        );
        // Before a declaration and after one on its line: its lead.
        let p4 = target(&state, "p4");
        assert_eq!(
            state.program.doc.remembered[&DeclKey::Target(p4)].lead,
            "! the last corner"
        );
        assert_eq!(state.program.doc.tail, "! end of the cell");
        assert_same_tree(CELL, &out, "6.10.01");
        // A comment between a move's arguments stays: that move is a code
        // row.
        let inside = CELL.replacen(
            "MoveL p4, v200, fine,",
            "MoveL p4, v200, ! slow\n            fine,",
            1,
        );
        let (state, report, out) = taken(&inside, "6.10.01");
        assert_eq!(path(&state, "Corners").rows.len(), 2);
        assert!(out.contains("! slow"), "{out}");
        assert!(
            report
                .notes
                .contains(&fill(tw(W::CodeSyncCodeMoves), &[&"Corners", &2])),
            "{report:#?}"
        );
        assert_same_tree(&inside, &out, "6.10.01");
    }

    #[test]
    fn handlers_locals_local_and_trap_taken() {
        let (state, _, out) = taken(CELL, "6.10.01");
        let corners = path(&state, "Corners");
        assert!(corners.local);
        assert_eq!(corners.kind, PathKind::Proc);
        assert_eq!(corners.locals.len(), 1);
        assert!(corners.locals[0].ends_with("VAR num nTry := 0;"));
        assert_same_tree(CELL, &out, "6.10.01");
        let handler = corners.error.as_ref().unwrap();
        assert_eq!(handler.errors, ["ERR_WAIT_MAXTIME"]);
        assert_eq!(
            handler.steps,
            [
                "! once more",
                "IF nTry < 1 THEN\n    nTry := nTry + 1;\n    RETRY;\nENDIF",
                "RAISE;"
            ]
        );
        let trap = path(&state, "trCount");
        assert_eq!(trap.kind, PathKind::Trap);
        assert!(
            !state
                .program
                .in_main(state.program.path_index("trCount").unwrap())
        );
        assert_eq!(
            trap.steps(),
            [PathStep::Instr("nCount := nCount + 1;".to_owned())]
        );
        assert!(out.contains("\n    TRAP trCount\n"), "{out}");
        assert!(out.contains("\n    LOCAL PROC Corners()\n"), "{out}");
        assert!(out.contains("    ERROR (ERR_WAIT_MAXTIME)\n"), "{out}");
        // BACKWARD and UNDO, for every RobotWare (the shape of corpus file
        // 13).
        let sections = "MODULE Sections
    CONST robtarget p_service := [[500, 0, 600], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    VAR num steps := 0;
    PROC back_out()
        MoveL p_service, v500, fine, tool0;
    BACKWARD
        ! the same way back
        MoveL p_service, v500, fine, tool0;
    ENDPROC
    PROC guarded()
        steps := steps + 1;
    ERROR
        TPWrite \"error inside guarded\";
        RAISE;
    UNDO
        steps := steps - 1;
    ENDPROC
    PROC main()
        back_out;
        guarded;
    ENDPROC
ENDMODULE
";
        let (state, report, out) = taken(sections, "any");
        let back = path(&state, "back_out");
        assert_eq!(back.rows.len(), 1);
        assert_eq!(
            back.backward.as_deref(),
            Some(
                &[
                    "! the same way back".to_owned(),
                    "MoveL p_service, v500, fine, tool0;".to_owned()
                ][..]
            )
        );
        let guarded = path(&state, "guarded");
        assert_eq!(
            guarded
                .error
                .as_ref()
                .map(|h| (h.errors.len(), h.steps.len())),
            Some((0, 2))
        );
        assert_eq!(
            guarded.undo.as_deref(),
            Some(&["steps := steps - 1;".to_owned()][..])
        );
        // The move of the BACKWARD section is a code row.
        assert!(
            report
                .notes
                .contains(&fill(tw(W::CodeSyncCodeMoves), &[&"back_out", &1])),
            "{report:#?}"
        );
        assert_same_tree(sections, &out, "any");
    }

    #[test]
    fn take_generate_is_ast_identical_for_demo_and_corpus_04() {
        // The demo station's own code, taken into a new station.
        let demo = code(&synced());
        let (_, _, out) = taken(&demo, "6.10.01");
        assert_same_tree(&demo, &out, "6.10.01");
        // Corpus file 04 for each RobotWare it names.
        let corpus = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../rapid-core/tests/corpus/valid/04-motion-basic.mod"),
        )
        .unwrap();
        for rw in ["any", "6.10.01", "8.3"] {
            let (state, report, out) = taken(&corpus, rw);
            assert!(
                report.notes.iter().all(|n| n != tw(W::CodeSyncMore)),
                "{rw}: {report:#?}"
            );
            assert_same_tree(&corpus, &out, rw);
            // Its moves with optional arguments are move rows, each argument
            // in its place.
            let main = state.program.explicit_main().unwrap();
            assert_eq!(main.rows.len(), 5, "{rw}: {:#?}", main.rows);
            let extras = |k: usize| {
                main.rows[k]
                    .extras
                    .iter()
                    .map(|e| (e.after, e.after_wobj, e.text.as_str()))
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                extras(3),
                [
                    (0, false, "\\Conc"),
                    (2, false, "\\V:=1200"),
                    (3, false, "\\Z:=60")
                ]
            );
            assert_eq!(
                extras(4),
                [
                    (1, false, "\\ID:=11"),
                    (2, false, "\\T:=4"),
                    (4, true, "\\TLoad:=part_load")
                ]
            );
            assert!(
                out.contains("MoveAbsJ j_home, v1000, z50, gripper;"),
                "{out}"
            );
        }
        // Both north-star programs.
        for original in [
            crate::samples::PLASMACUT01_MOD,
            crate::samples::PICKPLACE01_MOD,
        ] {
            let (_, report, out) = taken(original, "6.10.01");
            assert!(
                report.notes.iter().all(|n| n != tw(W::CodeSyncMore)),
                "{report:#?}"
            );
            assert_same_tree(original, &out, "6.10.01");
        }
        // The comparison can fail: one speed changed after the take is
        // another tree.
        let (mut state, _, _) = taken(&corpus, "6.10.01");
        if let Some(main) = state.program.explicit_main_mut() {
            main.rows[1].speed = "v400".to_owned();
        }
        assert!(tree(&written(&state), "6.10.01") != tree(&corpus, "6.10.01"));
    }

    #[test]
    fn take_is_idempotent() {
        let corpus = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../rapid-core/tests/corpus/valid/04-motion-basic.mod"),
        )
        .unwrap();
        for (text, rw) in [
            (CELL, "6.10.01"),
            (corpus.as_str(), "any"),
            (crate::samples::PLASMACUT01_MOD, "6.10.01"),
            (crate::samples::PICKPLACE01_MOD, "6.10.01"),
        ] {
            let (mut state, _, first) = taken(text, rw);
            // Taken again into a new station: the same text, byte for byte.
            let (_, _, second) = taken(&first, rw);
            assert_eq!(second, first, "{rw}");
            // And into the same station: nothing changes.
            let undo = state.journal.undo_len();
            let report = state.sync_from_code(&first).unwrap();
            assert!(!report.changed, "{report:#?}");
            assert_eq!(state.journal.undo_len(), undo);
            assert_eq!(written(&state), first);
        }
    }

    #[test]
    fn proc_with_optional_params_is_a_code_item() {
        let text = "MODULE Opt
    PROC main()
        Wave;
    ENDPROC
    PROC Wave(\\num times)
        WaitTime 1;
    ENDPROC
ENDMODULE
";
        let state = fresh("6.10.01");
        let rw = Target::parse("6.10.01").unwrap();
        let build = imported::build_texts(
            &[("Opt.mod".to_owned(), text.to_owned())],
            Some(&rw),
            &state.robot.as_ref().unwrap().model,
        );
        // The build calls it runnable (it can be called without arguments)
        // …
        let wave = build.routines.iter().find(|r| r.name == "Wave").unwrap();
        assert!(wave.runnable);
        // … but it has a parameter list, so it is carried as written and the
        // call of it is a code row.
        let (state, report, out) = taken(text, "6.10.01");
        assert!(state.program.paths.is_empty(), "{:#?}", state.program.paths);
        assert!(
            state.program.doc.layout.iter().any(
                |i| matches!(i, LayoutItem::Code(t) if t.starts_with("PROC Wave(\\num times)"))
            ),
            "{:?}",
            state.program.doc.layout
        );
        assert_eq!(
            state.program.explicit_main().unwrap().steps(),
            [PathStep::Instr("Wave;".to_owned())]
        );
        assert!(
            report
                .notes
                .contains(&fill(tw(W::CodeSyncNotPath), &[&"Wave"]))
        );
        assert_same_tree(text, &out, "6.10.01");
    }

    #[test]
    fn differently_spelt_names_stay_code_rows() {
        let text = "MODULE Spelt
    CONST robtarget p10 := [[600, 100, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    PROC main()
        MoveL p10, v100, z10, tool0;
        movel p10, v100, z10, tool0;
        MoveL P10, v100, z10, tool0;
        Path_A;
        path_a;
    ENDPROC
    PROC Path_A()
        MoveJ p10, v1000, fine, tool0;
    ENDPROC
ENDMODULE
";
        let (state, report, out) = taken(text, "6.10.01");
        let main = state.program.explicit_main().unwrap();
        let instr = |t: &str| PathStep::Instr(t.to_owned());
        let steps = main.steps();
        assert!(matches!(steps[0], PathStep::Move(_)), "{steps:#?}");
        assert_eq!(steps[1], instr("movel p10, v100, z10, tool0;"));
        assert_eq!(steps[2], instr("MoveL P10, v100, z10, tool0;"));
        assert_eq!(steps[3], PathStep::Call("Path_A".to_owned()));
        assert_eq!(steps[4], instr("path_a;"));
        assert!(
            report
                .notes
                .contains(&fill(tw(W::CodeSyncCodeMoves), &[&"main", &2])),
            "{report:#?}"
        );
        assert_same_tree(text, &out, "6.10.01");
    }

    #[test]
    fn module_without_moves_keeps_no_robot_tool() {
        let text = "MODULE NoMoves
    VAR num n := 0;
    PROC main()
        n := n + 1;
    ENDPROC
ENDMODULE
";
        // A new station whose robot has a tool.
        let mut state = AppState::new_station(&crate::modeling::NewStation::default()).unwrap();
        let tool = state.robot.as_ref().and_then(|r| r.tool.clone()).unwrap();
        let report = state.sync_from_code(text).unwrap();
        assert_eq!(report.tool, None, "{report:#?}");
        assert_eq!(
            state.robot.as_ref().and_then(|r| r.tool.clone()),
            Some(tool)
        );
        let out = written(&state);
        assert!(!out.contains("tooldata"), "{out}");
        assert_same_tree(text, &out, "6.10.01");
    }

    #[test]
    fn engine_takes_record_one_merged_undo_step() {
        use crate::api::{self, Call, Ctx};
        let mut app = crate::hook::AppAutomation::new(fresh("6.10.01"));
        let program = app.state.program.clone();
        let targets = app.state.station.targets().len();
        let objects = app.state.station.objects().len();
        assert_eq!(app.state.robot.as_ref().and_then(|r| r.tool.clone()), None);
        let undo = app.state.journal.undo_len();
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        let said = api::run(&mut ctx, &Call::new("rapid.write").with("text", CELL)).unwrap();
        assert!(
            said.message
                .contains("2 path(s), 3 move(s), 7 code row(s); targets 4 added"),
            "{}",
            said.message
        );
        // Work object, targets, tool and program: one entry.
        assert_eq!(app.state.journal.undo_len(), undo + 1);
        assert_eq!(app.state.station.targets().len(), targets + 4);
        assert!(app.state.object_by_name("wobjFix").is_ok());
        let tool = |app: &crate::hook::AppAutomation| {
            app.state
                .robot
                .as_ref()
                .and_then(|r| r.tool.as_ref())
                .map(|t| t.name.clone())
        };
        assert_eq!(tool(&app).as_deref(), Some("tGun"));
        let taken = app.state.program.clone();
        assert!(taken.explicit_main().is_some());
        // One undo puts everything back.
        app.state.undo().unwrap();
        assert_eq!(app.state.program, program);
        assert_eq!(app.state.station.targets().len(), targets);
        assert_eq!(app.state.station.objects().len(), objects);
        assert!(app.state.object_by_name("wobjFix").is_err());
        assert_eq!(tool(&app), None);
        // One redo brings it all.
        app.state.redo().unwrap();
        assert_eq!(app.state.program, taken);
        assert_eq!(app.state.station.targets().len(), targets + 4);
        assert_eq!(tool(&app).as_deref(), Some("tGun"));
    }

    #[test]
    fn crlf_text_is_carried_as_lf() {
        let crlf = CELL.replace('\n', "\r\n");
        let (state, report, out) = taken(&crlf, "6.10.01");
        assert!(
            report.notes.iter().all(|n| n != tw(W::CodeSyncMore)),
            "{report:#?}"
        );
        let program = &state.program;
        let mut carried: Vec<&str> = Vec::new();
        for routine in program.routines() {
            carried.extend(routine.instructions.iter().map(|i| i.text.as_str()));
            carried.extend(routine.locals.iter().map(String::as_str));
            carried.extend(routine.rows.iter().filter_map(|r| r.comment.as_deref()));
            if let Some(h) = &routine.error {
                carried.extend(h.errors.iter().map(String::as_str));
                carried.extend(h.steps.iter().map(String::as_str));
            }
        }
        for item in &program.doc.layout {
            if let LayoutItem::Code(text) = item {
                carried.push(text);
            }
        }
        for r in program.doc.remembered.values() {
            carried.extend([r.text.as_str(), r.lead.as_str(), r.fingerprint.as_str()]);
        }
        carried.push(&program.doc.tail);
        assert!(carried.len() > 20, "{carried:?}");
        for text in carried {
            assert!(!text.contains('\r'), "{text:?}");
        }
        assert!(!out.contains('\r'));
        // The same module as the one with LF line ends.
        assert_eq!(out, taken(CELL, "6.10.01").2);
        assert_same_tree(CELL, &out, "6.10.01");
    }
}
