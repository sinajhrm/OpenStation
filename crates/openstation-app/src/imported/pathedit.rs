//! Structural edits of an imported cell's paths: the moves of a routine
//! can be added, removed, reordered, retargeted, converted and reversed,
//! and a routine's targets moved as one body.
//!
//! Like every edit of an imported cell these are patches of the module
//! text ([`ImportedCell::apply`]): comments, layout and every untouched
//! instruction survive, each edit is one undo step, and an edit that would
//! stop a building program from building is refused with nothing changed.
//!
//! An instruction is only moved or removed when it has its lines to
//! itself — one inside a compact `IF`, or sharing a line with another
//! instruction, is left to the RAPID editor.

use glam::DVec3;
use program_ir::ir::MotionKind;
use rapid_core::lexer::Span;
use station_model::scene::Pose;
use virtual_controller::sysdata;

use super::{
    CellError, CellMove, FrameRef, ImportedCell, Patch, fmt_pos, fmt_quat, is_identifier,
    kind_word, local_of, module_layout, show_pos, valid_pose,
};

/// Where a new instruction goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertAt {
    /// On the line before a move (index into [`super::CellBuild::moves`]).
    Before(usize),
    /// On the line after a move.
    After(usize),
    /// At the end of a routine's body (index into
    /// [`super::CellBuild::routines`]): before `ENDPROC`, or before its
    /// `ERROR` / `UNDO` / `BACKWARD` section.
    End(usize),
}

/// What a new move goes to.
#[derive(Debug, Clone, PartialEq)]
pub enum MoveTo {
    /// A target the task declares (index into
    /// [`super::CellBuild::targets`]).
    Target(usize),
    /// A new `CONST robtarget`, declared in the routine's module with the
    /// move.
    New {
        /// Its name; empty for the next free `Target_10`, `Target_20`, ….
        name: String,
        /// The TCP pose in world coordinates (written in the move's work
        /// object).
        world: Pose,
        /// `[cf1, cf4, cf6, cfx]`.
        conf: [i32; 4],
    },
}

/// A move to add to a routine.
#[derive(Debug, Clone, PartialEq)]
pub struct NewMove {
    /// `Joint` (MoveJ) or `Linear` (MoveL).
    pub kind: MotionKind,
    /// The destination.
    pub to: MoveTo,
    /// Speed data name (`v200`).
    pub speed: String,
    /// Zone data name (`z10`, `fine`).
    pub zone: String,
    /// Tool name (`tool0` or a declared `tooldata`).
    pub tool: String,
    /// The work object the move is programmed in.
    pub frame: FrameRef,
}

/// The whole lines an instruction occupies, when it has them to itself
/// (a comment may follow it on its last line).
pub(super) fn own_lines(text: &str, stmt: Span) -> Option<Span> {
    let before = text.get(..stmt.start)?;
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    if !before.get(line_start..)?.trim().is_empty() {
        return None;
    }
    let mut end = stmt.end;
    if !text.get(stmt.start..stmt.end)?.trim_end().ends_with(';') {
        let rest = text.get(end..)?;
        let skip = rest.len() - rest.trim_start().len();
        if !rest.get(skip..)?.starts_with(';') {
            return None;
        }
        end += skip + 1;
    }
    let rest = text.get(end..)?;
    let line_len = rest.find('\n').map_or(rest.len(), |i| i + 1);
    let tail = rest.get(..line_len)?.trim();
    (tail.is_empty() || tail.starts_with('!')).then_some(Span {
        start: line_start,
        end: end + line_len,
    })
}

/// The leading blanks of the line starting at `line_start`.
fn indent_of(text: &str, line_start: usize) -> &str {
    let line = text.get(line_start..).unwrap_or("");
    let len = line
        .find(|c: char| c != ' ' && c != '\t')
        .unwrap_or(line.len());
    line.get(..len).unwrap_or("")
}

/// The line ending a module's text uses (controllers write CRLF).
fn eol_of(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

/// 1-based line of an offset.
fn line_of(text: &str, offset: usize) -> usize {
    text.get(..offset)
        .map_or(1, |t| t.bytes().filter(|b| *b == b'\n').count() + 1)
}

/// Where a new instruction goes at the end of a routine's body: the start
/// of the line that closes it (`ENDPROC`, or the `ERROR` / `UNDO` /
/// `BACKWARD` section — kernel 3HAC098388-001 §5.1), and the body's
/// indentation.
fn body_end(text: &str, routine_start: usize) -> Option<(usize, String)> {
    let line_start = text.get(..routine_start)?.rfind('\n').map_or(0, |i| i + 1);
    let header_indent = indent_of(text, line_start);
    let mut offset = line_start;
    let mut body_indent: Option<&str> = None;
    for (i, line) in text.get(line_start..)?.split_inclusive('\n').enumerate() {
        if i > 0 {
            let trimmed = line.trim_start();
            let word: String = trimmed
                .chars()
                .take_while(char::is_ascii_alphabetic)
                .collect::<String>()
                .to_ascii_uppercase();
            if matches!(
                word.as_str(),
                "ENDPROC" | "ENDFUNC" | "ENDTRAP" | "ERROR" | "UNDO" | "BACKWARD"
            ) {
                let indent =
                    body_indent.map_or_else(|| format!("{header_indent}    "), str::to_owned);
                return Some((offset, indent));
            }
            if !trimmed.trim().is_empty() {
                body_indent = Some(indent_of(text, offset));
            }
        }
        offset += line.len();
    }
    None
}

/// `text` with the parts at `cuts` (spans of the same module as `stmt`,
/// inside it) replaced.
fn respelled(text: &str, stmt: Span, cuts: &[(Span, &str)]) -> Option<String> {
    let mut out = text.get(stmt.start..stmt.end)?.to_owned();
    let mut cuts: Vec<&(Span, &str)> = cuts.iter().collect();
    cuts.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
    for (span, with) in cuts {
        if span.start < stmt.start || span.end > stmt.end || span.start > span.end {
            return None;
        }
        let (a, b) = (span.start - stmt.start, span.end - stmt.start);
        if !out.is_char_boundary(a) || !out.is_char_boundary(b) {
            return None;
        }
        out.replace_range(a..b, with);
    }
    Some(out)
}

/// True when the line before the one starting at `line_start` is blank.
pub(super) fn blank_line_before(text: &str, line_start: usize) -> bool {
    let Some(before) = text.get(..line_start).and_then(|t| t.strip_suffix('\n')) else {
        return false;
    };
    before
        .rfind('\n')
        .map_or(before, |i| before.get(i + 1..).unwrap_or(""))
        .trim()
        .is_empty()
}

/// Where a move's instruction, destination and zone are written.
struct Parts {
    module: usize,
    stmt: Span,
    target: Span,
    zone: Span,
}

pub(super) fn shown(names: &[String]) -> String {
    let first: Vec<&str> = names.iter().take(8).map(String::as_str).collect();
    let more = names.len().saturating_sub(first.len());
    if more > 0 {
        format!("{} and {more} more", first.join(", "))
    } else {
        first.join(", ")
    }
}

impl ImportedCell {
    /// An operand as written in the module text, else `fallback`.
    fn written(&self, span: Option<(usize, Span)>, fallback: &str) -> String {
        span.and_then(|(module, span)| {
            self.modules
                .get(module)
                .and_then(|m| m.text.get(span.start..span.end))
        })
        .map_or_else(|| fallback.to_owned(), |t| t.trim().to_owned())
    }

    /// A move's destination as written (`pEdge`, `Offs(pStart,0,0,80)`).
    #[must_use]
    pub fn move_target_text(&self, mv: usize) -> String {
        self.build.moves.get(mv).map_or_else(String::new, |m| {
            self.written(m.text.target, &m.target_label)
        })
    }

    /// A MoveC's circle point as written; `None` for other moves.
    #[must_use]
    pub fn move_via_text(&self, mv: usize) -> Option<String> {
        let m = self.build.moves.get(mv)?;
        m.text.via.map(|span| self.written(Some(span), ""))
    }

    fn a_move(&self, mv: usize) -> Result<&CellMove, CellError> {
        self.build
            .moves
            .get(mv)
            .ok_or_else(|| CellError::Unknown(format!("move #{mv}")))
    }

    pub(super) fn module_text(&self, module: usize) -> Result<&str, CellError> {
        self.modules
            .get(module)
            .map(|m| m.text.as_str())
            .ok_or_else(|| CellError::Unknown(format!("module #{module}")))
    }

    /// A move's instruction: its module, its span and the whole lines it
    /// has to itself.
    pub(super) fn move_lines(&self, mv: usize) -> Result<(usize, Span, Span), CellError> {
        let m = self.a_move(mv)?;
        let what = || {
            CellError::NotLiteral(format!(
                "{} {} ({}) shares its line with another instruction, so its place in the \
                 routine",
                kind_word(m.kind),
                self.written(m.text.target, &m.target_label),
                self.describe_at(m.at)
            ))
        };
        let (module, stmt) = m.text.stmt.ok_or_else(what)?;
        let lines = own_lines(self.module_text(module)?, stmt).ok_or_else(what)?;
        Ok((module, stmt, lines))
    }

    /// True when a move's instruction has its lines to itself, so it can
    /// be moved, removed or have another put beside it.
    #[must_use]
    pub fn move_is_movable(&self, mv: usize) -> bool {
        self.move_lines(mv).is_ok()
    }

    /// The module a routine is written in.
    #[must_use]
    pub fn routine_module(&self, routine: usize) -> Option<usize> {
        let r = self.build.routines.get(routine)?;
        local_of(&self.build.image, r.span).map(|(m, _)| m)
    }

    /// The declared targets a routine's moves go to or through, each once,
    /// in the order they are first used.
    #[must_use]
    pub fn routine_targets(&self, routine: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let Some(r) = self.build.routines.get(routine) else {
            return out;
        };
        for m in self.build.moves.get(r.moves.clone()).unwrap_or(&[]) {
            for t in [m.via, m.target].into_iter().flatten() {
                if !out.contains(&t) {
                    out.push(t);
                }
            }
        }
        out
    }

    /// How many of a routine's targets other routines use too (they move
    /// along when the routine is transformed).
    #[must_use]
    pub fn routine_targets_shared(&self, routine: usize) -> usize {
        let own = self.routine_targets(routine);
        own.iter()
            .filter(|t| {
                self.build
                    .moves
                    .iter()
                    .any(|m| m.routine != routine && (m.target == Some(**t) || m.via == Some(**t)))
            })
            .count()
    }

    /// The centre of a routine's targets in world coordinates (the pivot
    /// its transform turns about); `None` when none can be placed.
    #[must_use]
    pub fn routine_centre(&self, routine: usize) -> Option<DVec3> {
        let points: Vec<DVec3> = self
            .routine_targets(routine)
            .iter()
            .filter_map(|t| self.build.targets.get(*t)?.world.map(|w| w.translation))
            .collect();
        if points.is_empty() {
            return None;
        }
        #[allow(clippy::cast_precision_loss, reason = "a count of targets")]
        let n = points.len() as f64;
        Some(points.iter().copied().sum::<DVec3>() / n)
    }

    /// True for a predefined or declared data name of type `ty`.
    fn known_data(&self, name: &str, ty: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        let predefined = sysdata::lookup(&lower).is_some() && sysdata::type_of(&lower) == Some(ty);
        let declared = self
            .build
            .outline
            .data
            .iter()
            .any(|d| d.type_name == ty && d.name.display.eq_ignore_ascii_case(name));
        is_identifier(name) && (predefined || declared)
    }

    /// The names of the program's own data of a type (`speeddata`,
    /// `zonedata`, …), as declared, each once, in order.
    #[must_use]
    pub fn declared_data_names(&self, ty: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for d in self.build.outline.data.iter().filter(|d| d.type_name == ty) {
            let n = &d.name.display;
            if !out.iter().any(|x| x.eq_ignore_ascii_case(n)) {
                out.push(n.clone());
            }
        }
        out
    }

    fn require_data(&self, name: &str, ty: &str) -> Result<(), CellError> {
        if self.known_data(name, ty) {
            Ok(())
        } else {
            Err(CellError::BadValue(format!(
                "'{name}' is not a predefined or declared {ty}"
            )))
        }
    }

    /// The next free `Target_10`, `Target_20`, … (RobotStudio's naming).
    #[must_use]
    pub fn free_target_name(&self) -> String {
        (1u32..)
            .map(|k| format!("Target_{}", k * 10))
            .find(|n| self.name_free(n))
            .unwrap_or_else(|| "Target_OS".to_owned())
    }

    /// The next free `Path_10`, `Path_20`, ….
    #[must_use]
    pub fn free_path_name(&self) -> String {
        (1u32..)
            .map(|k| format!("Path_{}", k * 10))
            .find(|n| self.name_free(n))
            .unwrap_or_else(|| "Path_OS".to_owned())
    }

    /// Where a new robtarget declaration goes in a module: after its last
    /// robtarget declared before the routines, else before the first
    /// routine (A8: data comes before routines). The offset and the
    /// indentation to use.
    fn target_decl_site(&self, module: usize) -> Result<(usize, String), CellError> {
        let text = self.module_text(module)?;
        let (first_routine, end_module) = module_layout(text);
        let limit = first_routine.or(end_module).ok_or_else(|| {
            CellError::BadValue(format!(
                "{} has no ENDMODULE line",
                self.modules
                    .get(module)
                    .map_or("the module", |m| m.file_name.as_str())
            ))
        })?;
        let last = self
            .build
            .outline
            .data
            .iter()
            .filter(|d| d.type_name == "robtarget")
            .filter_map(|d| local_of(&self.build.image, d.span))
            .filter(|(m, span)| *m == module && span.end <= limit)
            .map(|(_, span)| span)
            .max_by_key(|span| span.end);
        Ok(match last {
            Some(span) => {
                let line_start = text
                    .get(..span.start)
                    .and_then(|t| t.rfind('\n'))
                    .map_or(0, |i| i + 1);
                let after = text
                    .get(span.end..)
                    .and_then(|t| t.find('\n'))
                    .map_or(limit, |i| span.end + i + 1);
                (after.min(limit), indent_of(text, line_start).to_owned())
            }
            None => (limit, "    ".to_owned()),
        })
    }

    /// Where an instruction is inserted: module, offset, indentation and
    /// the index the new move will have.
    fn insert_site(&self, at: InsertAt) -> Result<(usize, usize, String, usize), CellError> {
        match at {
            InsertAt::Before(mv) | InsertAt::After(mv) => {
                let (module, _, lines) = self.move_lines(mv)?;
                let indent = indent_of(self.module_text(module)?, lines.start).to_owned();
                Ok(match at {
                    InsertAt::Before(_) => (module, lines.start, indent, mv),
                    _ => (module, lines.end, indent, mv + 1),
                })
            }
            InsertAt::End(routine) => {
                let r = self
                    .build
                    .routines
                    .get(routine)
                    .ok_or_else(|| CellError::Unknown(format!("routine #{routine}")))?;
                let (module, span) = local_of(&self.build.image, r.span)
                    .ok_or_else(|| CellError::NotLiteral(format!("routine {}", r.name)))?;
                let (offset, indent) =
                    body_end(self.module_text(module)?, span.start).ok_or_else(|| {
                        CellError::BadValue(format!("routine {} has no closing line", r.name))
                    })?;
                Ok((module, offset, indent, r.moves.end))
            }
        }
    }

    fn routine_name_of(&self, at: InsertAt) -> String {
        let routine = match at {
            InsertAt::Before(mv) | InsertAt::After(mv) => {
                self.build.moves.get(mv).map(|m| m.routine)
            }
            InsertAt::End(r) => Some(r),
        };
        routine
            .and_then(|r| self.build.routines.get(r))
            .map_or_else(|| "?".to_owned(), |r| r.name.clone())
    }

    /// Add a MoveJ or MoveL to a routine, to a declared target or to a new
    /// one (declared in the routine's module with the move). Returns the
    /// new move's index.
    ///
    /// # Errors
    /// [`CellError`] when the program does not build, a name is not a
    /// known speed, zone, tool or free target name, the place is not on
    /// its own line, or the program would stop building.
    pub fn insert_move(&mut self, at: InsertAt, new: &NewMove) -> Result<usize, CellError> {
        self.require_built()?;
        if !matches!(new.kind, MotionKind::Joint | MotionKind::Linear) {
            return Err(CellError::BadValue(
                "a new move is a MoveJ or a MoveL — join two moves to make a MoveC".to_owned(),
            ));
        }
        self.require_data(new.speed.trim(), "speeddata")?;
        self.require_data(new.zone.trim(), "zonedata")?;
        self.require_data(new.tool.trim(), "tooldata")?;
        let (module, offset, indent, index) = self.insert_site(at)?;
        let text = self.module_text(module)?;
        let eol = eol_of(text);
        let wobj = match &new.frame {
            FrameRef::World => String::new(),
            other => format!("\\WObj:={}", self.frame_name(other)),
        };
        let mut patches = Vec::new();
        let mut added_above = 0;
        let target = match &new.to {
            MoveTo::Target(i) => self
                .build
                .targets
                .get(*i)
                .map(|t| t.name.clone())
                .ok_or_else(|| CellError::Unknown(format!("target #{i}")))?,
            MoveTo::New { name, world, conf } => {
                let name = if name.trim().is_empty() {
                    self.free_target_name()
                } else {
                    name.trim().to_owned()
                };
                if !is_identifier(&name) {
                    return Err(CellError::BadValue(format!(
                        "'{name}' is not a RAPID name (a letter, then letters, digits or _, at \
                         most 32)"
                    )));
                }
                if !self.name_free(&name) {
                    return Err(CellError::BadValue(format!(
                        "the name {name} is already used in the program"
                    )));
                }
                let frame = self.frame_world(&new.frame).ok_or_else(|| {
                    CellError::BadValue(format!(
                        "work object {} cannot be placed, so a new target cannot be written \
                         in it",
                        self.frame_name(&new.frame)
                    ))
                })?;
                let local = frame.inverse().compose(valid_pose(world)?);
                let (site, decl_indent) = self.target_decl_site(module)?;
                patches.push(Patch {
                    module,
                    span: Span {
                        start: site,
                        end: site,
                    },
                    text: format!(
                        "{decl_indent}CONST robtarget {name}:=[{},{},[{},{},{},{}],\
                         [9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];{eol}",
                        fmt_pos(local.translation, ","),
                        fmt_quat(local.rotation, ","),
                        conf[0],
                        conf[1],
                        conf[2],
                        conf[3]
                    ),
                });
                added_above = 1;
                name
            }
        };
        let word = kind_word(new.kind);
        patches.push(Patch {
            module,
            span: Span {
                start: offset,
                end: offset,
            },
            text: format!(
                "{indent}{word} {target},{},{},{}{wobj};{eol}",
                new.speed.trim(),
                new.zone.trim(),
                new.tool.trim()
            ),
        });
        let log = format!(
            "{}: added {word} {target} to {} (line {}){}",
            self.modules
                .get(module)
                .map_or("?", |m| m.file_name.as_str()),
            self.routine_name_of(at),
            line_of(text, offset) + added_above,
            if added_above > 0 {
                " with its new robtarget"
            } else {
                ""
            }
        );
        self.apply(patches, vec![log])?;
        Ok(index)
    }

    /// Add a call of a procedure to a routine (`Seam_2;`).
    ///
    /// # Errors
    /// [`CellError`] when the program does not build, `name` is not a
    /// procedure without required parameters, or the place is not on its
    /// own line.
    pub fn insert_call(&mut self, at: InsertAt, name: &str) -> Result<(), CellError> {
        self.insert_calls(at, &[name.to_owned()]).map(|_| ())
    }

    /// Add calls of several procedures, in the order given, at one place
    /// (one edit, one build, one undo step). Returns how many went in.
    ///
    /// # Errors
    /// As [`ImportedCell::insert_call`], for the first name that cannot be
    /// called there (a routine calling itself included); nothing changes
    /// then.
    pub fn insert_calls(&mut self, at: InsertAt, names: &[String]) -> Result<usize, CellError> {
        self.require_built()?;
        if names.is_empty() {
            return Err(CellError::Nothing("no procedure to call".to_owned()));
        }
        let caller = self.routine_name_of(at);
        let mut callees = Vec::with_capacity(names.len());
        for name in names {
            let callee = self
                .build
                .routines
                .iter()
                .find(|r| r.name.eq_ignore_ascii_case(name.trim()))
                .ok_or_else(|| CellError::Unknown(format!("procedure {name}")))?;
            if !callee.runnable {
                return Err(CellError::NotRunnable(callee.name.clone()));
            }
            if callee.name.eq_ignore_ascii_case(&caller) {
                return Err(CellError::BadValue(format!("{caller} would call itself")));
            }
            callees.push(callee.name.clone());
        }
        let (module, offset, indent, _) = self.insert_site(at)?;
        let text = self.module_text(module)?;
        let eol = eol_of(text);
        let log = format!(
            "{}: {caller} now calls {} (line {})",
            self.modules
                .get(module)
                .map_or("?", |m| m.file_name.as_str()),
            shown(&callees),
            line_of(text, offset)
        );
        let lines: String = callees
            .iter()
            .map(|c| format!("{indent}{c};{eol}"))
            .collect();
        let patch = Patch {
            module,
            span: Span {
                start: offset,
                end: offset,
            },
            text: lines,
        };
        let n = callees.len();
        self.apply(vec![patch], vec![log])?;
        Ok(n)
    }

    /// Add moves to several declared targets, in the order given, at one
    /// place, all written like `style` (one edit, one build, one undo
    /// step). Returns the index of the first new move.
    ///
    /// # Errors
    /// As [`ImportedCell::insert_move`]; nothing changes then.
    #[allow(clippy::too_many_arguments)] // the words of one RAPID move line
    pub fn insert_target_moves(
        &mut self,
        at: InsertAt,
        targets: &[usize],
        kind: MotionKind,
        speed: &str,
        zone: &str,
        tool: &str,
        frame: &FrameRef,
    ) -> Result<usize, CellError> {
        self.require_built()?;
        if targets.is_empty() {
            return Err(CellError::Nothing("no target".to_owned()));
        }
        if !matches!(kind, MotionKind::Joint | MotionKind::Linear) {
            return Err(CellError::BadValue(
                "a new move is a MoveJ or a MoveL — join two moves to make a MoveC".to_owned(),
            ));
        }
        self.require_data(speed.trim(), "speeddata")?;
        self.require_data(zone.trim(), "zonedata")?;
        self.require_data(tool.trim(), "tooldata")?;
        let (module, offset, indent, index) = self.insert_site(at)?;
        let text = self.module_text(module)?;
        let eol = eol_of(text);
        let wobj = match frame {
            FrameRef::World => String::new(),
            other => format!("\\WObj:={}", self.frame_name(other)),
        };
        let word = kind_word(kind);
        let mut lines = String::new();
        let mut names = Vec::with_capacity(targets.len());
        for &t in targets {
            let name = self
                .build
                .targets
                .get(t)
                .map(|x| x.name.clone())
                .ok_or_else(|| CellError::Unknown(format!("target #{t}")))?;
            lines.push_str(&format!(
                "{indent}{word} {name},{},{},{}{wobj};{eol}",
                speed.trim(),
                zone.trim(),
                tool.trim()
            ));
            names.push(name);
        }
        let log = format!(
            "{}: added {} {word} to {} (line {}) — {}",
            self.modules
                .get(module)
                .map_or("?", |m| m.file_name.as_str()),
            names.len(),
            self.routine_name_of(at),
            line_of(text, offset),
            shown(&names)
        );
        self.apply(
            vec![Patch {
                module,
                span: Span {
                    start: offset,
                    end: offset,
                },
                text: lines,
            }],
            vec![log],
        )?;
        Ok(index)
    }

    /// Remove moves from their routines (their whole lines). One undo
    /// step. Returns how many were removed.
    ///
    /// # Errors
    /// [`CellError`] for an unknown move, one that shares its line, or
    /// when the program would stop building; nothing changes then.
    pub fn delete_moves(&mut self, moves: &[usize]) -> Result<usize, CellError> {
        self.require_built()?;
        let mut unique = moves.to_vec();
        unique.sort_unstable();
        unique.dedup();
        let mut patches = Vec::new();
        let mut logs = Vec::new();
        for &mv in &unique {
            let (module, _, lines) = self.move_lines(mv)?;
            let m = self.a_move(mv)?;
            logs.push(format!(
                "Removed {} {} ({})",
                kind_word(m.kind),
                self.written(m.text.target, &m.target_label),
                self.describe_at(m.at)
            ));
            patches.push(Patch {
                module,
                span: lines,
                text: String::new(),
            });
        }
        if patches.is_empty() {
            return Ok(0);
        }
        let n = patches.len();
        self.apply(patches, logs).map(|()| n)
    }

    /// Move a move one place earlier or later among its routine's moves:
    /// the two motion instructions change places, and what stands between
    /// them (signals, calls, comments) stays where it is. Returns the
    /// move's new index.
    ///
    /// # Errors
    /// [`CellError::Nothing`] at the routine's ends; otherwise as
    /// [`ImportedCell::delete_moves`].
    pub fn shift_move(&mut self, mv: usize, earlier: bool) -> Result<usize, CellError> {
        self.require_built()?;
        let routine = self.a_move(mv)?.routine;
        let other = if earlier {
            mv.checked_sub(1)
        } else {
            Some(mv + 1)
        }
        .filter(|o| {
            self.build
                .moves
                .get(*o)
                .is_some_and(|m| m.routine == routine)
        })
        .ok_or_else(|| {
            CellError::Nothing(format!(
                "it is already the {} move of its routine",
                if earlier { "first" } else { "last" }
            ))
        })?;
        let (module, _, a) = self.move_lines(mv)?;
        let (other_module, _, b) = self.move_lines(other)?;
        let text = self.module_text(module)?;
        let other_text = self.module_text(other_module)?;
        let (Some(a_text), Some(b_text)) =
            (text.get(a.start..a.end), other_text.get(b.start..b.end))
        else {
            return Err(CellError::BadValue(
                "an instruction lies outside its module's text".to_owned(),
            ));
        };
        let m = self.a_move(mv)?;
        let log = format!(
            "{} {} ({}): moved one place {}",
            kind_word(m.kind),
            self.written(m.text.target, &m.target_label),
            self.describe_at(m.at),
            if earlier { "earlier" } else { "later" }
        );
        let patches = vec![
            Patch {
                module,
                span: a,
                text: b_text.to_owned(),
            },
            Patch {
                module: other_module,
                span: b,
                text: a_text.to_owned(),
            },
        ];
        self.apply(patches, vec![log])?;
        Ok(other)
    }

    /// The instruction word of a move (`MoveL`), when it is the plain
    /// instruction of its kind — not a `TriggL` or `MoveLDO`.
    fn keyword(&self, mv: usize) -> Result<(usize, Span, Span), CellError> {
        let m = self.a_move(mv)?;
        let not_plain = || {
            CellError::NotLiteral(format!(
                "the instruction at {} is not a plain {}, so its kind",
                self.describe_at(m.at),
                kind_word(m.kind)
            ))
        };
        let (module, stmt) = m.text.stmt.ok_or_else(not_plain)?;
        let text = self
            .module_text(module)?
            .get(stmt.start..stmt.end)
            .ok_or_else(not_plain)?;
        let len = text
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(text.len());
        let word = text.get(..len).ok_or_else(not_plain)?;
        if !word.eq_ignore_ascii_case(kind_word(m.kind)) {
            return Err(not_plain());
        }
        Ok((
            module,
            stmt,
            Span {
                start: stmt.start,
                end: stmt.start + len,
            },
        ))
    }

    /// Change a move between MoveJ and MoveL. A MoveC becomes two moves of
    /// the new kind — to its circle point, then to its end — so the path
    /// still passes every target.
    ///
    /// # Errors
    /// [`CellError`] for an unknown move, a kind other than joint or
    /// linear, an instruction that is not the plain one of its kind, or
    /// when the program would stop building.
    pub fn set_move_kind(&mut self, mv: usize, kind: MotionKind) -> Result<(), CellError> {
        self.require_built()?;
        if !matches!(kind, MotionKind::Joint | MotionKind::Linear) {
            return Err(CellError::BadValue(
                "a move is changed to MoveJ or MoveL here — join two moves to make a MoveC"
                    .to_owned(),
            ));
        }
        let m = self.a_move(mv)?.clone();
        if m.kind == kind {
            return Ok(());
        }
        if m.kind == MotionKind::JointAbsolute {
            return Err(CellError::BadValue(
                "a MoveAbsJ goes to axis angles, not to a target — it cannot become a MoveJ or \
                 MoveL here"
                    .to_owned(),
            ));
        }
        let (module, stmt, word) = self.keyword(mv)?;
        let new_word = kind_word(kind);
        let text = self.module_text(module)?;
        let log_head = format!(
            "{} {} ({})",
            kind_word(m.kind),
            self.written(m.text.target, &m.target_label),
            self.describe_at(m.at)
        );
        if m.kind != MotionKind::Circular {
            let patch = Patch {
                module,
                span: word,
                text: new_word.to_owned(),
            };
            return self.apply(vec![patch], vec![format!("{log_head}: now {new_word}")]);
        }
        // A MoveC: one instruction to the circle point, one to the end.
        let not_literal = || CellError::NotLiteral(format!("the circle point of {log_head}"));
        let (_, via) = m.text.via.ok_or_else(not_literal)?;
        let (_, target) = m.text.target.ok_or_else(not_literal)?;
        let to_via = respelled(
            text,
            stmt,
            &[
                (word, new_word),
                (
                    Span {
                        start: via.end,
                        end: target.end,
                    },
                    "",
                ),
            ],
        )
        .ok_or_else(not_literal)?;
        let to_end = respelled(
            text,
            stmt,
            &[
                (word, new_word),
                (
                    Span {
                        start: via.start,
                        end: target.start,
                    },
                    "",
                ),
            ],
        )
        .ok_or_else(not_literal)?;
        let line_start = text
            .get(..stmt.start)
            .and_then(|t| t.rfind('\n'))
            .map_or(0, |i| i + 1);
        let semi = if to_via.trim_end().ends_with(';') {
            ""
        } else {
            ";"
        };
        let patch = Patch {
            module,
            span: stmt,
            text: format!(
                "{to_via}{semi}{}{}{to_end}",
                eol_of(text),
                indent_of(text, line_start)
            ),
        };
        self.apply(
            vec![patch],
            vec![format!("{log_head}: now two {new_word} moves")],
        )
    }

    /// Join a move and the one after it into one MoveC: this move's
    /// destination becomes the circle point, the next move's the end
    /// (it keeps its speed, zone and tool). Returns the MoveC's index.
    ///
    /// # Errors
    /// [`CellError`] when there is no next move in the routine, either is
    /// circular or a MoveAbsJ already, or the program would stop building.
    pub fn join_as_circle(&mut self, mv: usize) -> Result<usize, CellError> {
        self.require_built()?;
        let first = self.a_move(mv)?.clone();
        let next = self
            .build
            .moves
            .get(mv + 1)
            .filter(|n| n.routine == first.routine)
            .cloned()
            .ok_or_else(|| {
                CellError::Nothing(
                    "there is no move after this one in its routine to end the arc".to_owned(),
                )
            })?;
        let plain = |m: &CellMove| matches!(m.kind, MotionKind::Joint | MotionKind::Linear);
        if !plain(&first) || !plain(&next) {
            return Err(CellError::BadValue(
                "an arc is made from two MoveL or MoveJ moves".to_owned(),
            ));
        }
        let (module, _, lines) = self.move_lines(mv)?;
        let text = self.module_text(module)?;
        let via_text = first
            .text
            .target
            .and_then(|(_, span)| text.get(span.start..span.end))
            .ok_or_else(|| CellError::NotLiteral("the destination of this move".to_owned()))?
            .to_owned();
        let (next_module, _, word) = self.keyword(mv + 1)?;
        let (_, target) = next
            .text
            .target
            .ok_or_else(|| CellError::NotLiteral("the destination of the next move".to_owned()))?;
        let log = format!(
            "{} {} and {} {} ({}): joined into MoveC {via_text},{}",
            kind_word(first.kind),
            self.written(first.text.target, &first.target_label),
            kind_word(next.kind),
            self.written(next.text.target, &next.target_label),
            self.describe_at(first.at),
            self.written(next.text.target, &next.target_label)
        );
        let patches = vec![
            Patch {
                module,
                span: lines,
                text: String::new(),
            },
            Patch {
                module: next_module,
                span: word,
                text: "MoveC".to_owned(),
            },
            Patch {
                module: next_module,
                span: Span {
                    start: target.start,
                    end: target.start,
                },
                text: format!("{via_text},"),
            },
        ];
        self.apply(patches, vec![log])?;
        Ok(mv)
    }

    /// Send a move to another declared target (`via`: its circle point
    /// instead of its destination).
    ///
    /// # Errors
    /// [`CellError`] for an unknown move or target, a move without that
    /// operand, or when the program would stop building (a target local
    /// to another module).
    pub fn set_move_target(
        &mut self,
        mv: usize,
        target: usize,
        via: bool,
    ) -> Result<(), CellError> {
        self.require_built()?;
        let m = self.a_move(mv)?.clone();
        let name = self
            .build
            .targets
            .get(target)
            .map(|t| t.name.clone())
            .ok_or_else(|| CellError::Unknown(format!("target #{target}")))?;
        if m.kind == MotionKind::JointAbsolute {
            return Err(CellError::BadValue(
                "a MoveAbsJ goes to axis angles, not to a target".to_owned(),
            ));
        }
        let (what, span) = if via {
            ("circle point", m.text.via)
        } else {
            ("destination", m.text.target)
        };
        let (module, span) =
            span.ok_or_else(|| CellError::NotLiteral(format!("the {what} of this move")))?;
        let old = self
            .module_text(module)?
            .get(span.start..span.end)
            .unwrap_or("")
            .to_owned();
        if old.eq_ignore_ascii_case(&name) {
            return Ok(());
        }
        let log = format!(
            "{} ({}): {what} {old} to {name}",
            kind_word(m.kind),
            self.describe_at(m.at)
        );
        self.apply(
            vec![Patch {
                module,
                span,
                text: name,
            }],
            vec![log],
        )
    }

    /// Move targets as one body: each world pose becomes `delta ∘ pose`
    /// (a rotation about a pivot is a `delta` with the matching
    /// translation), written back into each target's work object. One
    /// undo step; `what` starts the change-log line. Returns how many
    /// targets changed.
    ///
    /// # Errors
    /// As [`ImportedCell::set_target_local`], for the first target that
    /// cannot be moved; nothing changes then.
    pub fn transform_targets(
        &mut self,
        targets: &[usize],
        delta: Pose,
        what: &str,
    ) -> Result<usize, CellError> {
        self.require_built()?;
        let delta = valid_pose(&delta)?;
        let mut unique = Vec::new();
        for &t in targets {
            if !unique.contains(&t) {
                unique.push(t);
            }
        }
        let mut patches = Vec::new();
        let mut names = Vec::new();
        for (k, &i) in unique.iter().enumerate() {
            self.step("Writing the targets", k, unique.len())?;
            let t = self
                .build
                .targets
                .get(i)
                .cloned()
                .ok_or_else(|| CellError::Unknown(format!("target #{i}")))?;
            let frame = self.frame_world(&t.frame).ok_or_else(|| {
                CellError::BadValue(format!(
                    "the work object of target {} cannot be placed",
                    t.name
                ))
            })?;
            let world = frame.compose(t.local);
            let local = frame.inverse().compose(delta.compose(world));
            let label = format!("target {}", t.name);
            let (p, changes) = self.pose_patches(t.data, &[0], &[1], t.local, local, &label)?;
            if !changes.is_empty() {
                patches.extend(p);
                names.push(t.name);
            }
        }
        if patches.is_empty() {
            return Ok(0);
        }
        let (axis, angle) = delta.rotation.to_axis_angle();
        let turned = if angle.abs() > 1e-9 {
            format!(
                ", turned {:.3}° about [{:.3}, {:.3}, {:.3}]",
                angle.to_degrees(),
                axis.x,
                axis.y,
                axis.z
            )
        } else {
            format!(", moved by {} mm", show_pos(delta.translation))
        };
        let log = format!(
            "{what}: {} target(s){turned} in world coordinates — {}",
            names.len(),
            shown(&names)
        );
        self.apply(patches, vec![log])?;
        Ok(names.len())
    }

    /// Give targets new world poses and, where given, configurations, as
    /// one undo step (the orientation optimizer's edit). `what` starts
    /// the change-log line. Returns how many targets changed.
    ///
    /// # Errors
    /// As [`ImportedCell::set_target_local`], for the first target that
    /// cannot be changed; nothing changes then.
    pub fn set_targets_world_conf(
        &mut self,
        list: &[(usize, Pose, Option<kine::ik::ConfData>)],
        what: &str,
    ) -> Result<usize, CellError> {
        self.write_targets_world(list, what, "turned")
    }

    /// Give targets new world poses (each its own: a turn about its own
    /// axes, a placement) as **one** edit: one patch set, one build, one
    /// undo step, however many targets. Returns how many changed.
    ///
    /// # Errors
    /// As [`ImportedCell::set_target_local`], for the first target that
    /// cannot be changed; nothing changes then.
    pub fn set_targets_world(
        &mut self,
        list: &[(usize, Pose)],
        what: &str,
    ) -> Result<usize, CellError> {
        let list: Vec<(usize, Pose, Option<kine::ik::ConfData>)> =
            list.iter().map(|&(i, p)| (i, p, None)).collect();
        self.write_targets_world(&list, what, "moved")
    }

    fn write_targets_world(
        &mut self,
        list: &[(usize, Pose, Option<kine::ik::ConfData>)],
        what: &str,
        verb: &str,
    ) -> Result<usize, CellError> {
        self.require_built()?;
        let mut patches = Vec::new();
        let mut names = Vec::new();
        for (k, (i, world, conf)) in list.iter().enumerate() {
            self.step("Writing the targets", k, list.len())?;
            let t = self
                .build
                .targets
                .get(*i)
                .cloned()
                .ok_or_else(|| CellError::Unknown(format!("target #{i}")))?;
            let frame = self.frame_world(&t.frame).ok_or_else(|| {
                CellError::BadValue(format!(
                    "the work object of target {} cannot be placed",
                    t.name
                ))
            })?;
            let local = frame.inverse().compose(valid_pose(world)?);
            let label = format!("target {}", t.name);
            let (p, changes) = self.pose_patches(t.data, &[0], &[1], t.local, local, &label)?;
            let mut changed = !changes.is_empty();
            patches.extend(p);
            if let Some(c) = conf
                && let Some((patch, _)) = self.conf_patch(*i, *c)?
            {
                patches.push(patch);
                changed = true;
            }
            if changed {
                names.push(t.name);
            }
        }
        if patches.is_empty() {
            return Ok(0);
        }
        let log = format!(
            "{what}: {} target(s) {verb} — {}",
            names.len(),
            shown(&names)
        );
        self.apply(patches, vec![log])?;
        Ok(names.len())
    }

    /// Declare a work object in a module: `TASK PERS wobjdata name :=
    /// [FALSE, TRUE, "", [user frame], [[0, 0, 0], [1, 0, 0, 0]]];` (the
    /// wobjdata layout the toolchain reads: robhold, ufprog, ufmec,
    /// uframe, oframe) with its user frame at `user` (world). An empty
    /// name takes the next free `wobj_1`, `wobj_2`, …. Returns the name.
    ///
    /// # Errors
    /// [`CellError`] for a name that is taken or not a RAPID name, an
    /// unknown module, or when the program would stop building.
    pub fn add_work_object(
        &mut self,
        module: usize,
        name: &str,
        user: Pose,
    ) -> Result<String, CellError> {
        self.require_built()?;
        let user = valid_pose(&user)?;
        let name = if name.trim().is_empty() {
            (1u32..)
                .map(|k| format!("wobj_{k}"))
                .find(|n| self.name_free(n))
                .unwrap_or_else(|| "wobj_OS".to_owned())
        } else {
            name.trim().to_owned()
        };
        if !is_identifier(&name) || name.eq_ignore_ascii_case("wobj0") {
            return Err(CellError::BadValue(format!(
                "'{name}' is not a RAPID name for a work object"
            )));
        }
        if !self.name_free(&name) {
            return Err(CellError::BadValue(format!(
                "the name {name} is already used in the program"
            )));
        }
        let (site, indent) = self.target_decl_site(module)?;
        let eol = eol_of(self.module_text(module)?);
        let text = format!(
            "{indent}TASK PERS wobjdata {name}:=[FALSE,TRUE,\"\",[{},{}],[[0,0,0],[1,0,0,0]]];{eol}",
            fmt_pos(user.translation, ","),
            fmt_quat(user.rotation, ",")
        );
        let log = format!(
            "{}: new work object {name} at {} mm (3 points)",
            self.modules
                .get(module)
                .map_or("?", |m| m.file_name.as_str()),
            show_pos(user.translation)
        );
        self.apply(
            vec![Patch {
                module,
                span: Span {
                    start: site,
                    end: site,
                },
                text,
            }],
            vec![log],
        )?;
        Ok(name)
    }

    /// Run a routine's moves the other way round: from its last
    /// destination back to its first.
    ///
    /// Each stretch keeps how it is travelled — its instruction, speed
    /// and, for a MoveC, its circle point — and each destination keeps how
    /// it is passed: its zone travels with it, so a stop point stays a
    /// stop point. Instructions between the moves (signals, calls) stay
    /// where they are, so what was switched on after the second move is
    /// now switched on after the new second move.
    ///
    /// # Errors
    /// [`CellError`] when the routine has fewer than two moves, branches,
    /// starts with a MoveC, holds a MoveAbsJ, or its moves use more than
    /// one tool or work object; nothing changes then.
    pub fn reverse_routine(&mut self, routine: usize) -> Result<usize, CellError> {
        self.reverse_routines(&[routine])
    }

    /// Reverse several routines in one edit (one build, one undo step).
    /// Returns how many moves were reversed.
    ///
    /// # Errors
    /// As [`ImportedCell::reverse_routine`], for the first routine that
    /// cannot be reversed; nothing changes then.
    pub fn reverse_routines(&mut self, routines: &[usize]) -> Result<usize, CellError> {
        self.require_built()?;
        let mut list = routines.to_vec();
        list.sort_unstable();
        list.dedup();
        let mut patches = Vec::new();
        let mut logs = Vec::new();
        let mut moved = 0;
        for (k, &routine) in list.iter().enumerate() {
            self.step("Reversing paths", k, list.len())?;
            let (p, log, n) = self.reverse_patches(routine)?;
            patches.extend(p);
            logs.push(log);
            moved += n;
        }
        if patches.is_empty() {
            return Ok(0);
        }
        self.apply(patches, logs)?;
        Ok(moved)
    }

    fn reverse_patches(&self, routine: usize) -> Result<(Vec<Patch>, String, usize), CellError> {
        let r = self
            .build
            .routines
            .get(routine)
            .cloned()
            .ok_or_else(|| CellError::Unknown(format!("routine #{routine}")))?;
        let moves: Vec<CellMove> = self
            .build
            .moves
            .get(r.moves.clone())
            .map(<[CellMove]>::to_vec)
            .unwrap_or_default();
        let n = moves.len();
        let refuse = |why: &str| {
            Err(CellError::BadValue(format!(
                "{} cannot be reversed here: {why}",
                r.name
            )))
        };
        if n < 2 {
            return refuse("it has fewer than two moves");
        }
        if r.has_branches {
            return refuse("it branches or loops, so its moves do not run once each in order");
        }
        if moves.iter().any(|m| m.kind == MotionKind::JointAbsolute) {
            return refuse("it holds a MoveAbsJ, which goes to axis angles");
        }
        if moves
            .first()
            .is_some_and(|m| m.kind == MotionKind::Circular)
        {
            return refuse("it starts with a MoveC, whose arc starts outside the routine");
        }
        if moves
            .iter()
            .any(|m| !m.tool.eq_ignore_ascii_case(&moves[0].tool) || m.frame != moves[0].frame)
        {
            return refuse("its moves use more than one tool or work object");
        }
        let mut parts = Vec::with_capacity(n);
        for m in &moves {
            let (Some((module, stmt)), Some((_, target)), Some((_, zone))) =
                (m.text.stmt, m.text.target, m.text.zone)
            else {
                return refuse("one of its moves is not written out in the module text");
            };
            parts.push(Parts {
                module,
                stmt,
                target,
                zone,
            });
        }
        let piece = |module: usize, span: Span| -> Result<String, CellError> {
            self.module_text(module)?
                .get(span.start..span.end)
                .map(str::to_owned)
                .ok_or_else(|| CellError::BadValue("a move lies outside its module".to_owned()))
        };
        let mut patches = Vec::with_capacity(n);
        for slot in 0..n {
            // Slot 0 keeps the first instruction and goes to the old last
            // destination; slot j runs the old stretch n−j backwards, to
            // where that stretch started.
            let (travel, point) = if slot == 0 {
                (0, n - 1)
            } else {
                (n - slot, n - slot - 1)
            };
            let (t, p) = (&parts[travel], &parts[point]);
            let dest = piece(p.module, p.target)?;
            let zone = piece(p.module, p.zone)?;
            let text = respelled(
                self.module_text(t.module)?,
                t.stmt,
                &[(t.target, dest.as_str()), (t.zone, zone.as_str())],
            )
            .ok_or_else(|| CellError::BadValue("a move lies outside its module".to_owned()))?;
            patches.push(Patch {
                module: parts[slot].module,
                span: parts[slot].stmt,
                text,
            });
        }
        let log = format!(
            "{} ({}): reversed — {n} moves now run from {} back to {}",
            r.name,
            self.describe_at(r.at),
            self.written(moves[n - 1].text.target, &moves[n - 1].target_label),
            self.written(moves[0].text.target, &moves[0].target_label)
        );
        Ok((patches, log, n))
    }

    /// Give every move of a routine this speed and/or zone (one undo
    /// step). Moves whose speed or zone is an expression keep it. Returns
    /// how many operands changed.
    ///
    /// # Errors
    /// [`CellError`] for an unknown routine or name; nothing changes then.
    pub fn set_routine_motion(
        &mut self,
        routine: usize,
        speed: Option<&str>,
        zone: Option<&str>,
    ) -> Result<usize, CellError> {
        self.require_built()?;
        let r = self
            .build
            .routines
            .get(routine)
            .cloned()
            .ok_or_else(|| CellError::Unknown(format!("routine #{routine}")))?;
        let speed = speed.map(str::trim).filter(|s| !s.is_empty());
        let zone = zone.map(str::trim).filter(|s| !s.is_empty());
        if let Some(s) = speed {
            self.require_data(s, "speeddata")?;
        }
        if let Some(z) = zone {
            self.require_data(z, "zonedata")?;
        }
        let mut patches = Vec::new();
        for m in self.build.moves.get(r.moves.clone()).unwrap_or(&[]) {
            for (new, old, span) in [
                (speed, &m.speed, m.speed_span),
                (zone, &m.zone, m.zone_span),
            ] {
                if let (Some(new), Some((module, span))) = (new, span)
                    && !old.eq_ignore_ascii_case(new)
                {
                    patches.push(Patch {
                        module,
                        span,
                        text: new.to_owned(),
                    });
                }
            }
        }
        if patches.is_empty() {
            return Ok(0);
        }
        let n = patches.len();
        let mut said = Vec::new();
        if let Some(s) = speed {
            said.push(format!("speed {s}"));
        }
        if let Some(z) = zone {
            said.push(format!("zone {z}"));
        }
        let log = format!(
            "{} ({}): {} on all its moves ({n} changed)",
            r.name,
            self.describe_at(r.at),
            said.join(", ")
        );
        self.apply(patches, vec![log]).map(|()| n)
    }

    /// Set the speed and/or zone on a specific list of moves in one undo step.
    ///
    /// # Errors
    /// [`CellError`] when the program does not build or a speed/zone name is
    /// unknown; nothing changes then.
    pub fn set_moves_motion(
        &mut self,
        moves: &[usize],
        speed: Option<&str>,
        zone: Option<&str>,
    ) -> Result<usize, CellError> {
        self.require_built()?;
        let speed = speed.map(str::trim).filter(|s| !s.is_empty());
        let zone = zone.map(str::trim).filter(|s| !s.is_empty());
        if let Some(s) = speed {
            self.require_data(s, "speeddata")?;
        }
        if let Some(z) = zone {
            self.require_data(z, "zonedata")?;
        }
        let mut unique = moves.to_vec();
        unique.sort_unstable();
        unique.dedup();
        let mut patches = Vec::new();
        for &mi in &unique {
            let Some(m) = self.build.moves.get(mi) else {
                continue;
            };
            for (new, old, span) in [
                (speed, &m.speed, m.speed_span),
                (zone, &m.zone, m.zone_span),
            ] {
                if let (Some(new), Some((module, span))) = (new, span)
                    && !old.eq_ignore_ascii_case(new)
                {
                    patches.push(Patch {
                        module,
                        span,
                        text: new.to_owned(),
                    });
                }
            }
        }
        if patches.is_empty() {
            return Ok(0);
        }
        let n = patches.len();
        let log = format!(
            "Updated motion on {} selected move(s) ({n} field(s))",
            unique.len()
        );
        self.apply(patches, vec![log]).map(|()| n)
    }

    /// Change several moves between MoveJ and MoveL in one edit (one undo
    /// step). A MoveC (it would become two moves) and a MoveAbsJ (axis
    /// angles, no target) are left as they are. Returns how many changed.
    ///
    /// # Errors
    /// [`CellError`] for a kind other than joint or linear, an unknown
    /// move, or when the program would stop building; nothing changes then.
    pub fn set_moves_kind(
        &mut self,
        moves: &[usize],
        kind: MotionKind,
    ) -> Result<usize, CellError> {
        self.require_built()?;
        if !matches!(kind, MotionKind::Joint | MotionKind::Linear) {
            return Err(CellError::BadValue(
                "moves are changed to MoveJ or MoveL here".to_owned(),
            ));
        }
        let mut unique = moves.to_vec();
        unique.sort_unstable();
        unique.dedup();
        let mut patches = Vec::new();
        let mut logs = Vec::new();
        for mv in unique {
            let m = self.a_move(mv)?.clone();
            if m.kind == kind || matches!(m.kind, MotionKind::JointAbsolute | MotionKind::Circular)
            {
                continue;
            }
            let (module, _, word) = self.keyword(mv)?;
            patches.push(Patch {
                module,
                span: word,
                text: kind_word(kind).to_owned(),
            });
            logs.push(format!(
                "{} {} ({}): now {}",
                kind_word(m.kind),
                self.written(m.text.target, &m.target_label),
                self.describe_at(m.at),
                kind_word(kind)
            ));
        }
        let n = patches.len();
        if n == 0 {
            return Ok(0);
        }
        self.apply(patches, logs).map(|()| n)
    }

    /// Add an empty procedure — a new path — at the end of a module.
    /// Returns its name (`name`, or the next free `Path_10` when empty).
    ///
    /// # Errors
    /// [`CellError`] for an unknown module, a name that is not a RAPID
    /// name or is taken, or a module without `ENDMODULE`.
    pub fn add_path(&mut self, module: usize, name: &str) -> Result<String, CellError> {
        self.require_built()?;
        let name = if name.trim().is_empty() {
            self.free_path_name()
        } else {
            name.trim().to_owned()
        };
        if !is_identifier(&name) {
            return Err(CellError::BadValue(format!(
                "'{name}' is not a RAPID name (a letter, then letters, digits or _, at most 32)"
            )));
        }
        if !self.name_free(&name) {
            return Err(CellError::BadValue(format!(
                "the name {name} is already used in the program"
            )));
        }
        let routine = format!("    PROC {name}()\n    ENDPROC\n");
        self.add_routine(module, "", &routine, &format!("new empty path {name}"))?;
        Ok(name)
    }

    /// Remove a routine from its module (its whole lines). Refused while
    /// another routine calls it.
    ///
    /// # Errors
    /// [`CellError`] for an unknown routine, one that is still called, or
    /// when the program would stop building.
    pub fn delete_routine(&mut self, routine: usize) -> Result<String, CellError> {
        let made = self.delete_routines(&[routine], false, false)?;
        Ok(made.routines.into_iter().next().unwrap_or_default())
    }

    /// Remove the declaration of a target no move uses.
    ///
    /// # Errors
    /// [`CellError`] for an unknown target, one a move still uses, or when
    /// the program would stop building (the name is used elsewhere).
    pub fn delete_target(&mut self, target: usize) -> Result<String, CellError> {
        let name = self
            .build
            .targets
            .get(target)
            .map(|t| t.name.clone())
            .ok_or_else(|| CellError::Unknown(format!("target #{target}")))?;
        self.delete_targets(&[target], false)?;
        Ok(name)
    }
}

// ---------------------------------------------------------------------------
// Copy and paste, and moving moves between routines

/// The lines of `text` without their common indentation (each keeps what
/// it has beyond it), without blank lines at either end.
fn dedented(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let first = lines.iter().position(|l| !l.trim().is_empty());
    let last = lines.iter().rposition(|l| !l.trim().is_empty());
    let (Some(first), Some(last)) = (first, last) else {
        return Vec::new();
    };
    let lines = &lines[first..=last];
    let margin = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start_matches([' ', '\t']).len())
        .min()
        .unwrap_or(0);
    lines
        .iter()
        .map(|l| {
            if l.trim().is_empty() {
                String::new()
            } else {
                l.get(margin..)
                    .unwrap_or(l.trim_start())
                    .trim_end()
                    .to_owned()
            }
        })
        .collect()
}

/// Lines indented by `indent`, each ended by `eol` (blank lines stay
/// blank).
fn reindented(lines: &[String], indent: &str, eol: &str) -> String {
    lines
        .iter()
        .map(|l| {
            if l.is_empty() {
                eol.to_owned()
            } else {
                format!("{indent}{l}{eol}")
            }
        })
        .collect()
}

/// The first word of a line, upper-cased.
fn first_word(line: &str) -> String {
    line.trim_start()
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .collect::<String>()
        .to_ascii_uppercase()
}

/// Where the name of the routine `text` declares stands in it, and the
/// name: after `PROC` or `TRAP`, or after `FUNC <type>` (an optional
/// `LOCAL` first).
fn routine_name_span(text: &str) -> Option<(usize, String)> {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('!') {
            offset += line.len();
            continue;
        }
        let mut rest = trimmed;
        let mut at = offset + (line.len() - trimmed.len());
        let mut words_to_skip = 1;
        let word = first_word(rest);
        let word = if word == "LOCAL" {
            let skip = rest.find(|c: char| c.is_whitespace())?;
            let after = rest[skip..].trim_start();
            at += rest.len() - after.len();
            rest = after;
            first_word(rest)
        } else {
            word
        };
        match word.as_str() {
            "PROC" | "TRAP" => {}
            "FUNC" => words_to_skip = 2,
            _ => return None,
        }
        for _ in 0..words_to_skip {
            let skip = rest.find(|c: char| c.is_whitespace())?;
            let after = rest[skip..].trim_start();
            at += rest.len() - after.len();
            rest = after;
        }
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        return (!name.is_empty()).then_some((at, name));
    }
    None
}

/// Where the name a `… robtarget <name> …` declaration declares stands in
/// it, and the name.
fn data_name_span(text: &str) -> Option<(usize, String)> {
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find("robtarget") {
        let start = from + i;
        let end = start + "robtarget".len();
        let before_ok = lower[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
        let rest = &text[end..];
        if before_ok && rest.starts_with(|c: char| c.is_whitespace()) {
            let after = rest.trim_start();
            let at = end + (rest.len() - after.len());
            let name: String = after
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                return Some((at, name));
            }
        }
        from = end;
    }
    None
}

impl ImportedCell {
    /// The lines of moves as written (copy), each move once, in program
    /// order, without their common indentation.
    ///
    /// # Errors
    /// [`CellError`] for an unknown move or one that shares its line.
    pub fn moves_text(&self, moves: &[usize]) -> Result<String, CellError> {
        let mut unique = moves.to_vec();
        unique.sort_unstable();
        unique.dedup();
        let mut all = String::new();
        for mv in unique {
            let (module, _, lines) = self.move_lines(mv)?;
            all.push_str(
                self.module_text(module)?
                    .get(lines.start..lines.end)
                    .unwrap_or(""),
            );
        }
        let lines = dedented(&all);
        if lines.is_empty() {
            return Err(CellError::BadValue("there is nothing to copy".to_owned()));
        }
        Ok(lines.join("\n") + "\n")
    }

    /// Put RAPID instruction lines into a routine (paste): indented like
    /// their new neighbours (keeping their own nesting), with the module's
    /// line ends. One undo step; refused, nothing changed, when the
    /// program would stop building. Returns how many lines went in.
    ///
    /// # Errors
    /// [`CellError`] when there is no text, it holds whole routines or
    /// modules, the place is not on its own line, or the program would not
    /// build.
    pub fn insert_lines(&mut self, at: InsertAt, text: &str) -> Result<usize, CellError> {
        self.require_built()?;
        let lines = dedented(text);
        if lines.iter().all(String::is_empty) {
            return Err(CellError::BadValue("there is no RAPID to paste".to_owned()));
        }
        if lines.iter().any(|l| {
            matches!(
                first_word(l).as_str(),
                "MODULE"
                    | "ENDMODULE"
                    | "PROC"
                    | "ENDPROC"
                    | "FUNC"
                    | "ENDFUNC"
                    | "TRAP"
                    | "ENDTRAP"
            )
        }) {
            return Err(CellError::BadValue(
                "this RAPID holds whole routines or modules: paste it on a module (as a \
                 routine) or into the Code tab"
                    .to_owned(),
            ));
        }
        let (module, offset, indent, _) = self.insert_site(at)?;
        let mtext = self.module_text(module)?;
        let body = reindented(&lines, &indent, eol_of(mtext));
        let n = lines.iter().filter(|l| !l.is_empty()).count();
        let log = format!(
            "{}: pasted {n} line(s) into {} (line {})",
            self.modules
                .get(module)
                .map_or("?", |m| m.file_name.as_str()),
            self.routine_name_of(at),
            line_of(mtext, offset)
        );
        self.apply(
            vec![Patch {
                module,
                span: Span {
                    start: offset,
                    end: offset,
                },
                text: body,
            }],
            vec![log],
        )?;
        Ok(n)
    }

    /// Move moves (their whole lines) to another place, in their routine or
    /// another one: one edit, one undo step. Dropping moves next to
    /// themselves changes nothing. Returns how many moved.
    ///
    /// # Errors
    /// [`CellError`] for an unknown move, one that shares its line, or when
    /// the program would stop building.
    pub fn move_moves(&mut self, moves: &[usize], to: InsertAt) -> Result<usize, CellError> {
        self.require_built()?;
        let mut unique = moves.to_vec();
        unique.sort_unstable();
        unique.dedup();
        if let InsertAt::Before(m) | InsertAt::After(m) = to
            && unique.contains(&m)
        {
            return Ok(0);
        }
        let text = self.moves_text(&unique)?;
        let lines = dedented(&text);
        let (module, offset, indent, _) = self.insert_site(to)?;
        let mut patches = Vec::new();
        for &mv in &unique {
            let (m, _, span) = self.move_lines(mv)?;
            patches.push(Patch {
                module: m,
                span,
                text: String::new(),
            });
        }
        // After the removals in the list: at a removed span's start the
        // insertion is then applied after it (stable sort in `apply`).
        let mtext = self.module_text(module)?;
        patches.push(Patch {
            module,
            span: Span {
                start: offset,
                end: offset,
            },
            text: reindented(&lines, &indent, eol_of(mtext)),
        });
        let log = format!(
            "Moved {} move(s) to {} ({})",
            unique.len(),
            self.routine_name_of(to),
            self.modules
                .get(module)
                .map_or("?", |m| m.file_name.as_str())
        );
        self.apply(patches, vec![log])?;
        Ok(unique.len())
    }

    /// A routine's name and whole text (`PROC` to `ENDPROC`, as written,
    /// without its indentation): copy.
    ///
    /// # Errors
    /// [`CellError`] for an unknown routine or one that shares a line.
    pub fn routine_text(&self, routine: usize) -> Result<(String, String), CellError> {
        let r = self
            .build
            .routines
            .get(routine)
            .ok_or_else(|| CellError::Unknown(format!("routine #{routine}")))?;
        let (module, span) = local_of(&self.build.image, r.span)
            .ok_or_else(|| CellError::NotLiteral(format!("routine {}", r.name)))?;
        let text = self.module_text(module)?;
        let start = text
            .get(..span.start)
            .and_then(|t| t.rfind('\n'))
            .map_or(0, |i| i + 1);
        let end = text
            .get(span.end..)
            .and_then(|t| t.find('\n'))
            .map_or(text.len(), |i| span.end + i + 1);
        let lines = dedented(text.get(start..end).unwrap_or(""));
        Ok((r.name.clone(), lines.join("\n") + "\n"))
    }

    /// Paste a routine into a module: after routine `after` (one of that
    /// module's), else before `ENDMODULE`; renamed `<name>_2`, … when its
    /// name is taken. One undo step; refused when the program would stop
    /// building (a target it uses is not declared here, say). Returns the
    /// name it got.
    ///
    /// # Errors
    /// [`CellError`] when the text is not one routine, the module is
    /// unknown or has no `ENDMODULE`, or the program would not build.
    pub fn paste_routine(
        &mut self,
        module: usize,
        after: Option<usize>,
        text: &str,
    ) -> Result<String, CellError> {
        self.require_built()?;
        let lines = dedented(text);
        let joined = lines.join("\n");
        let (at, old) = routine_name_span(&joined).ok_or_else(|| {
            CellError::BadValue("the clipboard does not hold a routine (PROC … ENDPROC)".to_owned())
        })?;
        let name = if self.name_free(&old) {
            old.clone()
        } else {
            crate::clipboard::copy_name(&old, &|n| !self.name_free(n))
        };
        let renamed = format!("{}{}{}", &joined[..at], name, &joined[at + old.len()..]);
        let lines: Vec<String> = renamed.lines().map(str::to_owned).collect();
        let mtext = self.module_text(module)?;
        let eol = eol_of(mtext);
        let after_end = after.and_then(|r| {
            let r = self.build.routines.get(r)?;
            let (m, span) = local_of(&self.build.image, r.span)?;
            (m == module).then(|| {
                mtext
                    .get(span.end..)
                    .and_then(|t| t.find('\n'))
                    .map_or(mtext.len(), |i| span.end + i + 1)
            })
        });
        let (offset, indent) = match after_end {
            Some(end) => {
                let line_start = mtext
                    .get(..end.saturating_sub(1))
                    .and_then(|t| t.rfind('\n'))
                    .map_or(0, |i| i + 1);
                (end, indent_of(mtext, line_start).to_owned())
            }
            None => {
                let (_, end_module) = module_layout(mtext);
                let end = end_module.ok_or_else(|| {
                    CellError::BadValue(format!(
                        "{} has no ENDMODULE line",
                        self.modules
                            .get(module)
                            .map_or("the module", |m| m.file_name.as_str())
                    ))
                })?;
                (end, "    ".to_owned())
            }
        };
        let body = format!("{eol}{}", reindented(&lines, &indent, eol));
        let log = format!(
            "{}: pasted routine {name}{}",
            self.modules
                .get(module)
                .map_or("?", |m| m.file_name.as_str()),
            if name == old {
                String::new()
            } else {
                format!(" (a copy of {old})")
            }
        );
        self.apply(
            vec![Patch {
                module,
                span: Span {
                    start: offset,
                    end: offset,
                },
                text: body,
            }],
            vec![log],
        )?;
        Ok(name)
    }

    /// A target's name and declaration as written (copy).
    ///
    /// # Errors
    /// [`CellError`] for an unknown target or one declared on a line with
    /// other code.
    pub fn target_text(&self, target: usize) -> Result<(String, String), CellError> {
        let t = self
            .build
            .targets
            .get(target)
            .ok_or_else(|| CellError::Unknown(format!("target #{target}")))?;
        let not_literal = || CellError::NotLiteral(format!("the declaration of {}", t.name));
        let (module, span) = self
            .build
            .outline
            .data
            .iter()
            .find(|d| d.index == t.data)
            .and_then(|d| local_of(&self.build.image, d.span))
            .ok_or_else(not_literal)?;
        let text = self.module_text(module)?;
        let lines = own_lines(text, span).ok_or_else(not_literal)?;
        let decl = dedented(text.get(lines.start..lines.end).unwrap_or(""));
        Ok((t.name.clone(), decl.join("\n") + "\n"))
    }

    /// Paste a robtarget declaration into a module, with its data, renamed
    /// `<name>_2`, … when its name is taken. One undo step. Returns the
    /// name it got.
    ///
    /// # Errors
    /// [`CellError`] when the text declares no robtarget, the module has
    /// no `ENDMODULE`, or the program would not build.
    pub fn paste_target(&mut self, module: usize, text: &str) -> Result<String, CellError> {
        self.require_built()?;
        let joined = dedented(text).join("\n");
        let (at, old) = data_name_span(&joined).ok_or_else(|| {
            CellError::BadValue("the clipboard does not hold a robtarget declaration".to_owned())
        })?;
        let name = if self.name_free(&old) {
            old.clone()
        } else {
            crate::clipboard::copy_name(&old, &|n| !self.name_free(n))
        };
        let renamed = format!("{}{}{}", &joined[..at], name, &joined[at + old.len()..]);
        let (site, indent) = self.target_decl_site(module)?;
        let mtext = self.module_text(module)?;
        let lines: Vec<String> = renamed.lines().map(str::to_owned).collect();
        let log = format!(
            "{}: pasted target {name}{}",
            self.modules
                .get(module)
                .map_or("?", |m| m.file_name.as_str()),
            if name == old {
                String::new()
            } else {
                format!(" (a copy of {old})")
            }
        );
        self.apply(
            vec![Patch {
                module,
                span: Span {
                    start: site,
                    end: site,
                },
                text: reindented(&lines, &indent, eol_of(mtext)),
            }],
            vec![log],
        )?;
        Ok(name)
    }

    /// Paste robtarget declarations into a module in one edit, each renamed
    /// `<name>_2`, … when its name is taken, then moved by `motion` (a
    /// world motion; each declaration comes with the world pose of the
    /// work object it was used in, so it moves as it stood there). One
    /// undo step. Returns the names they got.
    ///
    /// # Errors
    /// [`CellError`] when a text declares no robtarget, the module has no
    /// `ENDMODULE`, a number is not finite, or the program would not
    /// build; nothing changes then.
    pub fn paste_targets(
        &mut self,
        module: usize,
        list: &[(String, Pose)],
        motion: Pose,
    ) -> Result<Vec<String>, CellError> {
        self.require_built()?;
        let motion = valid_pose(&motion)?;
        let mut used = self.words_in_use();
        let mut lines: Vec<String> = Vec::new();
        let mut names = Vec::with_capacity(list.len());
        for (k, (text, _)) in list.iter().enumerate() {
            self.step("Pasting targets", k, list.len())?;
            let joined = dedented(text).join("\n");
            let (at, old) = data_name_span(&joined).ok_or_else(|| {
                CellError::BadValue(
                    "the clipboard does not hold a robtarget declaration".to_owned(),
                )
            })?;
            let name = if used.contains(&old.to_ascii_lowercase()) {
                crate::clipboard::copy_name(&old, &|n: &str| used.contains(&n.to_ascii_lowercase()))
            } else {
                old.clone()
            };
            used.insert(name.to_ascii_lowercase());
            let renamed = format!("{}{}{}", &joined[..at], name, &joined[at + old.len()..]);
            lines.extend(renamed.lines().map(str::to_owned));
            names.push(name);
        }
        if names.is_empty() {
            return Err(CellError::Nothing("nothing to paste".to_owned()));
        }
        let (site, indent) = self.target_decl_site(module)?;
        let mtext = self.module_text(module)?;
        let log = format!(
            "{}: pasted {} target(s) — {}",
            self.modules
                .get(module)
                .map_or("?", |m| m.file_name.as_str()),
            names.len(),
            shown(&names)
        );
        let from = self.history.len();
        self.apply(
            vec![Patch {
                module,
                span: Span {
                    start: site,
                    end: site,
                },
                text: reindented(&lines, &indent, eol_of(mtext)),
            }],
            vec![log],
        )?;
        let still = motion.translation.length() < 1e-9
            && motion.rotation.angle_between(glam::DQuat::IDENTITY) < 1e-12;
        if !still {
            // A pasted target no move uses yet is written in the world:
            // move its values as they stood in their work object.
            let moved: Vec<(usize, Pose)> = names
                .iter()
                .zip(list)
                .filter_map(|(n, (_, frame))| {
                    let i = self.build.target_by_name(n)?;
                    let local = self.build.targets.get(i)?.local;
                    let world = frame.compose(local);
                    Some((i, frame.inverse().compose(motion.compose(world))))
                })
                .collect();
            if let Err(e) = self.set_targets_world(&moved, "Paste") {
                self.take_back_to(from);
                return Err(e);
            }
            self.squash_history(from);
        }
        Ok(names)
    }

    /// Paste a routine: with `new_targets`, a copy of routine `name` of
    /// this backup with copies of its targets (moved by `motion`); else
    /// its text, moving to the targets it names (shared, so they stay).
    /// One undo step. Returns the new routine's name.
    ///
    /// # Errors
    /// [`CellError`] when new targets are asked for a routine this backup
    /// does not have, shared targets are asked to move, or as
    /// [`ImportedCell::paste_routine`] and
    /// [`ImportedCell::duplicate_routine_new_targets`].
    pub fn paste_routine_placed(
        &mut self,
        module: usize,
        after: Option<usize>,
        name: &str,
        text: &str,
        new_targets: bool,
        motion: Pose,
    ) -> Result<String, CellError> {
        let motion = valid_pose(&motion)?;
        let still = motion.translation.length() < 1e-9
            && motion.rotation.angle_between(glam::DQuat::IDENTITY) < 1e-12;
        if !new_targets {
            if !still {
                return Err(CellError::BadValue(
                    "shared targets stay where they are: paste with new targets to put the path \
                     somewhere else"
                        .to_owned(),
                ));
            }
            return self.paste_routine(module, after, text);
        }
        let routine = self.build.routine_by_name(name).ok_or_else(|| {
            CellError::BadValue(format!(
                "{name} is not in this backup: paste it with shared targets (they must be \
                 declared here)"
            ))
        })?;
        let from = self.history.len();
        let made = self.duplicate_routine_new_targets(routine)?;
        if !still {
            let r = self
                .build
                .routine_by_name(&made)
                .ok_or_else(|| CellError::Unknown(made.clone()))?;
            let moved: Vec<(usize, Pose)> = self
                .routine_targets(r)
                .into_iter()
                .filter_map(|t| Some((t, motion.compose(self.build.targets.get(t)?.world?))))
                .collect();
            if let Err(e) = self.set_targets_world(&moved, "Paste") {
                self.take_back_to(from);
                return Err(e);
            }
            self.squash_history(from);
        }
        Ok(made)
    }

    /// The kind of thing a name declared in the task is: `routine`,
    /// `robtarget`, `wobjdata`, `tooldata`, … (`None`: not declared here).
    #[must_use]
    pub fn declared_kind(&self, name: &str) -> Option<String> {
        if let Some(r) = self.build.routine_by_name(name) {
            return self.build.routines.get(r).map(|_| "routine".to_owned());
        }
        self.build
            .outline
            .data
            .iter()
            .find(|d| d.name.display.eq_ignore_ascii_case(name))
            .map(|d| d.type_name.clone())
    }

    /// Rename a routine or data the task declares — the declaration and
    /// every use of the name in every module (whole words; strings and
    /// comments keep theirs). One edit, one build, one undo step.
    ///
    /// # Errors
    /// [`CellError`] when `old` is not a routine or data of the task, `new`
    /// is not a RAPID name or is already a word of the program (a name
    /// RAPID knows, too: refused by the build), or the program would stop
    /// building; nothing changes then.
    pub fn rename(&mut self, old: &str, new: &str) -> Result<String, CellError> {
        let kind = self
            .declared_kind(old)
            .ok_or_else(|| CellError::Unknown(format!("{old} is not declared in the program")))?;
        if new.trim() == old {
            return Err(CellError::Nothing(format!("{old} is already called that")));
        }
        self.rename_many(&[(old.to_owned(), new.trim().to_owned())])?;
        Ok(kind)
    }

    /// Rename several routines and data at once — the declarations and
    /// every use, in every module, all in one pass (so names can swap:
    /// A→B and B→A). One edit, one build, one undo step. Returns how many
    /// names changed.
    ///
    /// # Errors
    /// [`CellError`] when an old name is not declared in the task (or is
    /// `main`, where the program starts), a new name is not a RAPID name,
    /// is given twice or is already a word of the program that stays, or
    /// the program would stop building; nothing changes then.
    pub fn rename_many(&mut self, pairs: &[(String, String)]) -> Result<usize, CellError> {
        self.require_built()?;
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(o, n)| (o.trim().to_owned(), n.trim().to_owned()))
            .filter(|(o, n)| o != n)
            .collect();
        if pairs.is_empty() {
            return Err(CellError::Nothing("no name changes".to_owned()));
        }
        let leaving: std::collections::HashSet<String> =
            pairs.iter().map(|(o, _)| o.to_ascii_lowercase()).collect();
        let words = self.words_in_use();
        let mut map = std::collections::HashMap::new();
        for (old, new) in &pairs {
            if self.declared_kind(old).is_none() {
                return Err(CellError::Unknown(format!(
                    "{old} is not declared in the program"
                )));
            }
            if old.eq_ignore_ascii_case("main") {
                return Err(CellError::BadValue(
                    "main is where the program starts; it keeps its name".to_owned(),
                ));
            }
            if !is_identifier(new) {
                return Err(CellError::BadValue(format!(
                    "'{new}' is not a RAPID name (a letter, then letters, digits or _, at most 32)"
                )));
            }
            let lower = new.to_ascii_lowercase();
            if !new.eq_ignore_ascii_case(old) && words.contains(&lower) && !leaving.contains(&lower)
            {
                return Err(CellError::BadValue(format!(
                    "the name {new} is already used in the program"
                )));
            }
            if map.values().any(|v: &String| v.eq_ignore_ascii_case(new)) {
                return Err(CellError::BadValue(format!("{new} is given twice")));
            }
            map.insert(old.to_ascii_lowercase(), new.clone());
        }
        let mut patches = Vec::new();
        for (i, m) in self.modules.iter().enumerate() {
            let renamed = renamed_words(&m.text, &map);
            if renamed != m.text {
                patches.push(Patch {
                    module: i,
                    span: Span {
                        start: 0,
                        end: m.text.len(),
                    },
                    text: renamed,
                });
            }
        }
        if patches.is_empty() {
            return Err(CellError::Nothing(
                "the names are not written anywhere".to_owned(),
            ));
        }
        let log = match pairs.as_slice() {
            [(old, new)] => format!("Renamed {old} to {new} ({} module(s))", patches.len()),
            many => format!("Renamed {} names ({} module(s))", many.len(), patches.len()),
        };
        self.apply(patches, vec![log])?;
        Ok(pairs.len())
    }

    /// Every word written in the task's modules, lower case (names in use:
    /// a new name must be none of them).
    pub(crate) fn words_in_use(&self) -> std::collections::HashSet<String> {
        let mut out = std::collections::HashSet::new();
        for m in &self.modules {
            let mut word = String::new();
            for c in m.text.chars() {
                if c.is_ascii_alphanumeric() || c == '_' {
                    word.push(c.to_ascii_lowercase());
                } else if !word.is_empty() {
                    out.insert(std::mem::take(&mut word));
                }
            }
            if !word.is_empty() {
                out.insert(word);
            }
        }
        out
    }

    /// Repeat a routine (Repeat path, "nest"): copies of it whose targets
    /// are copies of its targets, shifted by the pattern's steps and
    /// turned per step along A — each copy its own routine (written after
    /// the original and called after it wherever `main` calls it) or all
    /// in the original routine. The new targets go into the routine's
    /// module. One undo step and two builds, however many copies.
    ///
    /// # Errors
    /// [`CellError`] for an unknown or empty routine, a pattern out of
    /// range, a target that cannot be placed or is not written as a
    /// literal, or when the program would stop building (nothing changes
    /// then).
    pub fn repeat_routine(
        &mut self,
        routine: usize,
        p: &crate::workflow::Pattern,
    ) -> Result<crate::workflow::Patterned, CellError> {
        self.repeat_routine_with(routine, p, true)
    }

    /// Duplicate a routine with copies of its targets at the same places
    /// (a new routine after it, not called anywhere). One undo step.
    ///
    /// # Errors
    /// As [`ImportedCell::repeat_routine`].
    pub fn duplicate_routine_new_targets(&mut self, routine: usize) -> Result<String, CellError> {
        let p = crate::workflow::Pattern {
            count_a: 2,
            step_a: DVec3::ZERO,
            count_b: 1,
            step_b: DVec3::ZERO,
            turn_deg: 0.0,
            in_work_object: true,
            separate: true,
            skip: Vec::new(),
        };
        let made = self.repeat_routine_with(routine, &p, false)?;
        made.paths
            .into_iter()
            .next()
            .ok_or_else(|| CellError::Nothing("nothing was duplicated".to_owned()))
    }

    /// Duplicate a routine moving to the same targets (a new routine after
    /// it, not called anywhere). One undo step.
    ///
    /// # Errors
    /// As [`ImportedCell::paste_routine`].
    pub fn duplicate_routine_same_targets(&mut self, routine: usize) -> Result<String, CellError> {
        let module = self
            .routine_module(routine)
            .ok_or_else(|| CellError::Unknown(format!("routine #{routine}")))?;
        let (_, text) = self.routine_text(routine)?;
        self.paste_routine(module, Some(routine), &text)
    }

    fn repeat_routine_with(
        &mut self,
        routine: usize,
        p: &crate::workflow::Pattern,
        call_from_main: bool,
    ) -> Result<crate::workflow::Patterned, CellError> {
        use std::collections::HashMap;
        self.require_built()?;
        let total = p.check().map_err(CellError::BadValue)?;
        let r = self
            .build
            .routines
            .get(routine)
            .cloned()
            .ok_or_else(|| CellError::Unknown(format!("routine #{routine}")))?;
        let none = crate::workflow::Patterned {
            paths: Vec::new(),
            targets: 0,
            moves: 0,
        };
        if total == 1 {
            return Ok(none);
        }
        let targets = self.routine_targets(routine);
        if targets.is_empty() {
            return Err(CellError::BadValue(format!(
                "{} has no targets to repeat",
                r.name
            )));
        }
        let module = self
            .routine_module(routine)
            .ok_or_else(|| CellError::NotLiteral(format!("routine {}", r.name)))?;
        // Each target: its world pose, its work object's axes, its text.
        let mut worlds = Vec::with_capacity(targets.len());
        let mut decls = Vec::with_capacity(targets.len());
        for &t in &targets {
            let ct = self
                .build
                .targets
                .get(t)
                .ok_or_else(|| CellError::Unknown(format!("target #{t}")))?;
            let world = ct.world.ok_or_else(|| {
                CellError::BadValue(format!("target {} cannot be placed", ct.name))
            })?;
            let axes = match ct.frame {
                FrameRef::Frame(f) if p.in_work_object => self
                    .build
                    .frames
                    .get(f)
                    .map_or(glam::DQuat::IDENTITY, |fr| fr.world.rotation),
                _ => glam::DQuat::IDENTITY,
            };
            worlds.push((world, axes));
            decls.push(self.target_text(t)?);
        }
        #[allow(clippy::cast_precision_loss, reason = "a count of targets")]
        let centre = worlds.iter().map(|(w, _)| w.translation).sum::<DVec3>() / worlds.len() as f64;
        let (_, routine_lines) = self.routine_text(routine)?;
        let mtext = self.module_text(module)?;
        let eol = eol_of(mtext);

        // New names: none of the words written anywhere, none made here.
        let mut used = self.words_in_use();
        let mut fresh = |base: &str| {
            let name = crate::clipboard::copy_name(base, &|n: &str| {
                used.contains(&n.to_ascii_lowercase())
            });
            used.insert(name.to_ascii_lowercase());
            name
        };
        let mut new_decls: Vec<String> = Vec::new();
        let mut new_routines: Vec<String> = Vec::new();
        let mut new_bodies: Vec<String> = Vec::new();
        let mut placed: Vec<(String, Pose)> = Vec::new();
        let mut routine_names = Vec::new();
        for (a, b) in p.instances() {
            let mut map: HashMap<String, String> = HashMap::new();
            for ((name, _), &(world, axes)) in decls.iter().zip(&worlds) {
                let new = fresh(name);
                placed.push((new.clone(), p.place(world, centre, axes, a, b)));
                map.insert(name.to_ascii_lowercase(), new);
            }
            for (_, text) in &decls {
                new_decls.push(renamed_words(text.trim_end(), &map));
            }
            if p.separate {
                let new_name = fresh(&r.name);
                let mut with_routine = map.clone();
                with_routine.insert(r.name.to_ascii_lowercase(), new_name.clone());
                new_routines.push(renamed_words(routine_lines.trim_end(), &with_routine));
                routine_names.push(new_name);
            } else {
                // The body: the lines between PROC and ENDPROC.
                let lines: Vec<&str> = routine_lines.trim_end().lines().collect();
                if lines.len() > 2 {
                    new_bodies.push(renamed_words(&lines[1..lines.len() - 1].join("\n"), &map));
                }
            }
        }

        let mut patches = Vec::new();
        // The declarations, after the module's robtargets.
        let (site, decl_indent) = self.target_decl_site(module)?;
        let decl_lines: Vec<String> = new_decls.iter().flat_map(|d| dedented(d)).collect();
        patches.push(Patch {
            module,
            span: Span {
                start: site,
                end: site,
            },
            text: reindented(&decl_lines, &decl_indent, eol),
        });
        let (_, span) = local_of(&self.build.image, r.span)
            .ok_or_else(|| CellError::NotLiteral(format!("routine {}", r.name)))?;
        if p.separate {
            // After the original routine.
            let end = mtext
                .get(span.end..)
                .and_then(|t| t.find('\n'))
                .map_or(mtext.len(), |i| span.end + i + 1);
            let line_start = mtext
                .get(..span.start)
                .and_then(|t| t.rfind('\n'))
                .map_or(0, |i| i + 1);
            let indent = indent_of(mtext, line_start).to_owned();
            let mut body = String::new();
            for text in &new_routines {
                body.push_str(eol);
                body.push_str(&reindented(&dedented(text), &indent, eol));
            }
            patches.push(Patch {
                module,
                span: Span { start: end, end },
                text: body,
            });
            // Called after the original wherever main calls it.
            if call_from_main
                && let Some(main) = self.build.routine_by_name("main")
                && main != routine
                && let Some((mm, mspan)) = self
                    .build
                    .routines
                    .get(main)
                    .and_then(|m| local_of(&self.build.image, m.span))
            {
                let mt = self.module_text(mm)?;
                let meol = eol_of(mt);
                let mut offset = mspan.start;
                for line in mt
                    .get(mspan.start..mspan.end)
                    .unwrap_or("")
                    .split_inclusive('\n')
                {
                    let code = line.split('!').next().unwrap_or("").trim();
                    let called = code
                        .strip_suffix(';')
                        .is_some_and(|c| c.trim().eq_ignore_ascii_case(&r.name));
                    offset += line.len();
                    if called {
                        let indent = indent_of(mt, offset - line.len()).to_owned();
                        let calls: String = routine_names
                            .iter()
                            .map(|n| format!("{indent}{n};{meol}"))
                            .collect();
                        patches.push(Patch {
                            module: mm,
                            span: Span {
                                start: offset,
                                end: offset,
                            },
                            text: calls,
                        });
                    }
                }
            }
        } else {
            let (offset, indent) = body_end(mtext, span.start).ok_or_else(|| {
                CellError::BadValue(format!("routine {} has no closing line", r.name))
            })?;
            let lines: Vec<String> = new_bodies.iter().flat_map(|b| dedented(b)).collect();
            patches.push(Patch {
                module,
                span: Span {
                    start: offset,
                    end: offset,
                },
                text: reindented(&lines, &indent, eol),
            });
        }
        let moves_each = r.moves.len();
        let copies = total - 1;
        let log = format!(
            "{}: repeated {} — {copies} cop(ies), {} new target(s){}",
            self.modules
                .get(module)
                .map_or("?", |m| m.file_name.as_str()),
            r.name,
            placed.len(),
            if p.separate {
                format!(" in {}", shown(&routine_names))
            } else {
                " in the same routine".to_owned()
            }
        );
        let from = self.history.len();
        self.apply(patches, vec![log])?;
        // Then the copies' poses (their declarations are built now).
        let list: Vec<(usize, Pose)> = placed
            .iter()
            .filter_map(|(name, pose)| {
                self.build
                    .targets
                    .iter()
                    .position(|t| t.name.eq_ignore_ascii_case(name))
                    .map(|i| (i, *pose))
            })
            .collect();
        if list.len() != placed.len() {
            self.take_back();
            return Err(CellError::BadValue(
                "the copied targets could not be found after writing them".to_owned(),
            ));
        }
        if let Err(e) = self.write_targets_world(
            &list.iter().map(|&(i, w)| (i, w, None)).collect::<Vec<_>>(),
            "Repeat",
            "placed",
        ) {
            self.take_back();
            return Err(e);
        }
        self.squash_history(from);
        Ok(crate::workflow::Patterned {
            paths: routine_names,
            targets: placed.len(),
            moves: moves_each * copies,
        })
    }
}

/// `text` with whole words renamed (`map`: lower-case word → new name),
/// leaving strings and comments as written.
fn renamed_words(text: &str, map: &std::collections::HashMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            out.push(c);
            // A string: "" is a quote inside it.
            while let Some(s) = chars.next() {
                out.push(s);
                if s == '"' {
                    if chars.peek() == Some(&'"') {
                        if let Some(q) = chars.next() {
                            out.push(q);
                        }
                    } else {
                        break;
                    }
                }
            }
        } else if c == '!' {
            out.push(c);
            for s in chars.by_ref() {
                out.push(s);
                if s == '\n' {
                    break;
                }
            }
        } else if c.is_ascii_alphabetic() || c == '_' {
            let mut word = String::from(c);
            while let Some(&n) = chars.peek() {
                if n.is_ascii_alphanumeric() || n == '_' {
                    word.push(n);
                    chars.next();
                } else {
                    break;
                }
            }
            match map.get(&word.to_ascii_lowercase()) {
                Some(new) => out.push_str(new),
                None => out.push_str(&word),
            }
        } else if c.is_ascii_digit() {
            // A number (9E+09): its letters are not a name.
            out.push(c);
            while let Some(&n) = chars.peek() {
                if n.is_ascii_alphanumeric() || n == '.' {
                    out.push(n);
                    chars.next();
                } else {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use glam::DQuat;

    use super::super::{RunSettings, write_sample_backup};
    use super::*;

    fn sample(tag: &str) -> (PathBuf, ImportedCell) {
        let root = std::env::temp_dir().join(format!(
            "openstation-pathedit-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let backup = root.join("SampleCell");
        write_sample_backup(&backup).unwrap();
        let cell = ImportedCell::open(&backup).unwrap();
        (root, cell)
    }

    /// The trimmed lines of a routine's body.
    fn body(cell: &ImportedCell, routine: &str) -> Vec<String> {
        let r = cell.build.routine_by_name(routine).unwrap();
        let module = cell.routine_module(r).unwrap();
        let text = &cell.modules[module].text;
        let start = text.find(&format!("PROC {routine}(")).unwrap();
        text[start..]
            .lines()
            .skip(1)
            .take_while(|l| !l.trim().starts_with("ENDPROC"))
            .map(|l| l.trim().to_owned())
            .collect()
    }

    fn seam(cell: &ImportedCell) -> (usize, usize) {
        let r = cell.build.routine_by_name("Seam_1").unwrap();
        (r, cell.build.routines[r].moves.start)
    }

    #[test]
    fn instructions_are_found_on_their_own_lines() {
        let text = "PROC a()\r\n    MoveL p,v,z,t; ! weld\r\n  IF x MoveL q,v,z,t;\r\nENDPROC\r\n";
        let first = text.find("MoveL p").unwrap();
        let stmt = Span {
            start: first,
            end: text.find("; !").unwrap() + 1,
        };
        let lines = own_lines(text, stmt).unwrap();
        assert_eq!(
            &text[lines.start..lines.end],
            "    MoveL p,v,z,t; ! weld\r\n"
        );
        // Without its `;` in the span, the `;` is found.
        let bare = Span {
            start: stmt.start,
            end: stmt.end - 1,
        };
        assert_eq!(own_lines(text, bare), Some(lines));
        // Inside a compact IF: not on its own line.
        let second = text.find("MoveL q").unwrap();
        let inner = Span {
            start: second,
            end: text.find("t;\r\nENDPROC").unwrap() + 2,
        };
        assert_eq!(own_lines(text, inner), None);
        assert_eq!(indent_of(text, lines.start), "    ");
        assert_eq!(eol_of(text), "\r\n");
        assert_eq!(line_of(text, first), 2);
        let (end, indent) = body_end(text, 0).unwrap();
        assert_eq!(&text[end..], "ENDPROC\r\n");
        assert_eq!(indent, "  ");
        // An empty body: the header's indentation and four blanks; an
        // error handler closes the body.
        let empty = "  PROC b()\n  ERROR\n    RETRY;\n  ENDPROC\n";
        let (end, indent) = body_end(empty, 2).unwrap();
        assert_eq!(&empty[end..end + 7], "  ERROR");
        assert_eq!(indent, "      ");
    }

    #[test]
    fn a_move_is_added_to_a_declared_target_and_the_task_still_runs() {
        let (_root, mut cell) = sample("insert");
        let (r, first) = seam(&cell);
        let edge = cell.build.target_by_name("pEdge").unwrap();
        let back = cell.build.target_by_name("pBack").unwrap();
        let frame = cell.build.moves[first].frame.clone();
        let new = NewMove {
            kind: MotionKind::Linear,
            to: MoveTo::Target(back),
            speed: "v300".to_owned(),
            zone: "z5".to_owned(),
            tool: "tTorch".to_owned(),
            frame,
        };
        // After the MoveL to pEdge (the fourth line of the body).
        let at = cell.build.moves[first..]
            .iter()
            .position(|m| m.target == Some(edge))
            .unwrap()
            + first;
        let index = cell.insert_move(InsertAt::After(at), &new).unwrap();
        assert_eq!(index, at + 1);
        assert!(cell.build.is_clean(), "{:#?}", cell.build.diagnostics);
        let lines = body(&cell, "Seam_1");
        assert_eq!(lines[3], "MoveL pEdge,v100,z1,tTorch\\WObj:=wTable;");
        assert_eq!(lines[4], "MoveL pBack,v300,z5,tTorch\\WObj:=wTable;");
        assert_eq!(cell.build.moves[index].target, Some(back));
        assert_eq!(cell.build.routines[r].moves.len(), 7);
        // The module still ends its lines as the controller wrote them.
        let text = &cell.modules[cell.routine_module(r).unwrap()].text;
        assert_eq!(text.matches('\n').count(), text.matches("\r\n").count());
        // Before the first move, and at the end of the routine.
        cell.insert_move(InsertAt::Before(first), &new).unwrap();
        cell.insert_move(InsertAt::End(r), &new).unwrap();
        let lines = body(&cell, "Seam_1");
        assert_eq!(lines[0], "MoveL pBack,v300,z5,tTorch\\WObj:=wTable;");
        assert_eq!(lines.last().unwrap(), &lines[0]);
        assert_eq!(cell.build.routines[r].moves.len(), 9);
        // One undo step each.
        assert_eq!(cell.undo_depth(), 3);
        cell.undo().unwrap();
        cell.undo().unwrap();
        cell.undo().unwrap();
        assert!(!cell.is_changed());
        // Unknown names are refused before anything changes.
        let bad = NewMove {
            speed: "vFast".to_owned(),
            ..new.clone()
        };
        assert!(matches!(
            cell.insert_move(InsertAt::End(r), &bad),
            Err(CellError::BadValue(_))
        ));
        let circular = NewMove {
            kind: MotionKind::Circular,
            ..new
        };
        assert!(cell.insert_move(InsertAt::End(r), &circular).is_err());
        assert!(!cell.is_changed());
    }

    #[test]
    fn a_new_target_is_declared_with_its_move() {
        let (_root, mut cell) = sample("teach");
        let (r, first) = seam(&cell);
        let frame = cell.build.moves[first].frame.clone();
        let table = cell.frame_world(&frame).unwrap();
        let world = table.compose(Pose {
            translation: DVec3::new(250.0, 180.0, 12.5),
            rotation: DQuat::from_xyzw(0.0, 1.0, 0.0, 0.0),
        });
        let new = NewMove {
            kind: MotionKind::Linear,
            to: MoveTo::New {
                name: String::new(),
                world,
                conf: [0, -1, 0, 1],
            },
            speed: "v100".to_owned(),
            zone: "fine".to_owned(),
            tool: "tTorch".to_owned(),
            frame,
        };
        let index = cell.insert_move(InsertAt::End(r), &new).unwrap();
        assert!(cell.build.is_clean(), "{:#?}", cell.build.diagnostics);
        let t = cell.build.target_by_name("Target_10").unwrap();
        assert_eq!(cell.build.moves[index].target, Some(t));
        let target = &cell.build.targets[t];
        assert!((target.local.translation - DVec3::new(250.0, 180.0, 12.5)).length() < 1e-9);
        assert_eq!(target.robconf, [0.0, -1.0, 0.0, 1.0]);
        assert!((target.world.unwrap().translation - world.translation).length() < 1e-9);
        // Declared after the module's last robtarget, before the routine.
        let module = cell.routine_module(r).unwrap();
        let text = &cell.modules[module].text;
        let decl = text.find("CONST robtarget Target_10:=").unwrap();
        assert!(decl > text.find("CONST robtarget pBack").unwrap());
        assert!(decl < text.find("PROC Seam_1").unwrap());
        assert_eq!(
            body(&cell, "Seam_1").last().unwrap(),
            "MoveL Target_10,v100,fine,tTorch\\WObj:=wTable;"
        );
        // The next new target takes the next name; a taken name is refused.
        let again = cell.insert_move(InsertAt::End(r), &new).unwrap();
        assert!(cell.build.target_by_name("Target_20").is_some());
        assert_eq!(again, index + 1);
        let taken = NewMove {
            to: MoveTo::New {
                name: "pStart".to_owned(),
                world,
                conf: [0, 0, 0, 0],
            },
            ..new
        };
        let err = cell.insert_move(InsertAt::End(r), &taken).unwrap_err();
        assert!(err.to_string().contains("already used"), "{err}");
        // An unused target can be removed again; a used one cannot.
        cell.delete_moves(&[again]).unwrap();
        let unused = cell.build.target_by_name("Target_20").unwrap();
        assert_eq!(cell.delete_target(unused).unwrap(), "Target_20");
        assert!(cell.build.target_by_name("Target_20").is_none());
        assert!(cell.delete_target(t).is_err());
    }

    #[test]
    fn moves_are_removed_and_reordered_line_by_line() {
        let (_root, mut cell) = sample("order");
        let (r, first) = seam(&cell);
        let before = body(&cell, "Seam_1");
        // The MoveL to pEdge (4th line) and the MoveC after it change places;
        // TorchOn before them stays where it is.
        let edge = first + 2;
        assert_eq!(cell.build.moves[edge].target_label, "pEdge");
        let now = cell.shift_move(edge, false).unwrap();
        assert_eq!(now, edge + 1);
        let lines = body(&cell, "Seam_1");
        assert_eq!(lines[2], "TorchOn;");
        assert_eq!(lines[3], before[4]);
        assert_eq!(lines[4], before[3]);
        assert_eq!(cell.build.moves[now].target_label, "pEdge");
        // … and back.
        assert_eq!(cell.shift_move(now, true).unwrap(), edge);
        assert_eq!(body(&cell, "Seam_1"), before);
        // The ends of the routine.
        assert!(matches!(
            cell.shift_move(first, true),
            Err(CellError::Nothing(_))
        ));
        let last = cell.build.routines[r].moves.end - 1;
        assert!(matches!(
            cell.shift_move(last, false),
            Err(CellError::Nothing(_))
        ));
        // Removing two moves takes exactly their lines, in one step.
        let depth = cell.undo_depth();
        assert_eq!(cell.delete_moves(&[edge, edge + 1, edge]).unwrap(), 2);
        assert_eq!(cell.undo_depth(), depth + 1);
        let lines = body(&cell, "Seam_1");
        assert_eq!(lines.len(), before.len() - 2);
        assert_eq!(lines[2], "TorchOn;");
        assert_eq!(lines[3], before[5]);
        assert!(cell.build.is_clean());
        cell.undo().unwrap();
        assert_eq!(body(&cell, "Seam_1"), before);
    }

    #[test]
    fn kinds_targets_and_arcs_change_in_place() {
        let (_root, mut cell) = sample("kind");
        let (_r, first) = seam(&cell);
        let before = body(&cell, "Seam_1");
        // MoveL ↔ MoveJ: only the word changes.
        cell.set_move_kind(first + 1, MotionKind::Joint).unwrap();
        assert_eq!(
            body(&cell, "Seam_1")[1],
            "MoveJ pStart,v200,fine,tTorch\\WObj:=wTable;"
        );
        assert_eq!(cell.build.moves[first + 1].kind, MotionKind::Joint);
        cell.set_move_kind(first + 1, MotionKind::Linear).unwrap();
        assert_eq!(body(&cell, "Seam_1"), before);
        // A MoveC becomes two MoveL through the same targets.
        let arc = first + 3;
        assert_eq!(cell.build.moves[arc].kind, MotionKind::Circular);
        cell.set_move_kind(arc, MotionKind::Linear).unwrap();
        let lines = body(&cell, "Seam_1");
        assert_eq!(lines[4], "MoveL pArcMid,v100,z1,tTorch\\WObj:=wTable;");
        assert_eq!(lines[5], "MoveL pArcEnd,v100,z1,tTorch\\WObj:=wTable;");
        assert!(cell.build.is_clean());
        // … and joining them makes the MoveC again.
        assert_eq!(cell.join_as_circle(arc).unwrap(), arc);
        assert_eq!(body(&cell, "Seam_1"), before);
        assert_eq!(cell.build.moves[arc].kind, MotionKind::Circular);
        // A MoveC cannot start an arc, and the last move has no next one.
        assert!(cell.join_as_circle(arc).is_err());
        // Another destination; an expression is replaced by the name.
        let back = cell.build.target_by_name("pBack").unwrap();
        cell.set_move_target(first, back, false).unwrap();
        assert_eq!(
            body(&cell, "Seam_1")[0],
            "MoveJ pBack,v1000,z20,tTorch\\WObj:=wTable;"
        );
        let start = cell.build.target_by_name("pStart").unwrap();
        cell.set_move_target(arc, start, true).unwrap();
        assert!(body(&cell, "Seam_1")[4].starts_with("MoveC pStart,pArcEnd,"));
        // A MoveL has no circle point.
        assert!(matches!(
            cell.set_move_target(first, back, true),
            Err(CellError::NotLiteral(_))
        ));
    }

    #[test]
    fn a_routine_is_reversed_with_its_stop_points() {
        let (_root, mut cell) = sample("reverse");
        let (r, _first) = seam(&cell);
        assert_eq!(cell.reverse_routine(r).unwrap(), 6);
        assert!(cell.build.is_clean(), "{:#?}", cell.build.diagnostics);
        assert_eq!(
            body(&cell, "Seam_1"),
            [
                // The approach: the first instruction, above the old end.
                "MoveJ Offs(pBack,0,0,80),v1000,z20,tTorch\\WObj:=wTable;",
                // The old depart stretch, down to the old end: a stop point.
                "MoveL pBack,v500,fine,tTorch\\WObj:=wTable;",
                "TorchOn;",
                "MoveL pArcEnd,v100,z1,tTorch\\WObj:=wTable;",
                // The same arc, through the same circle point.
                "MoveC pArcMid,pEdge,v100,z1,tTorch\\WObj:=wTable;",
                "MoveL pStart,v100,fine,tTorch\\WObj:=wTable;",
                "TorchOff;",
                "MoveL Offs(pStart,0,0,80),v200,z20,tTorch\\WObj:=wTable;",
            ]
        );
        // It still runs, and reversing again restores the text.
        let report = cell.simulate(&RunSettings::default()).unwrap();
        assert!(report.error.is_none(), "{:#?}", report.log);
        cell.reverse_routine(r).unwrap();
        let module = cell.routine_module(r).unwrap();
        assert_eq!(cell.modules[module].text, cell.modules[module].original);
        // One move, or a routine that starts with an arc: refused.
        let home = cell.build.routine_by_name("GoHome").unwrap();
        let err = cell.reverse_routine(home).unwrap_err();
        assert!(err.to_string().contains("fewer than two"), "{err}");
    }

    #[test]
    fn a_routine_is_moved_and_turned_as_one_body() {
        let (_root, mut cell) = sample("transform");
        let (r, _) = seam(&cell);
        let targets = cell.routine_targets(r);
        let names: Vec<&str> = targets
            .iter()
            .map(|t| cell.build.targets[*t].name.as_str())
            .collect();
        assert_eq!(names, ["pStart", "pEdge", "pArcMid", "pArcEnd", "pBack"]);
        assert_eq!(cell.routine_targets_shared(r), 0);
        let centre = cell.routine_centre(r).unwrap();
        let before: Vec<Pose> = targets
            .iter()
            .map(|t| cell.build.targets[*t].world.unwrap())
            .collect();
        // A quarter turn about the vertical through the centre, and 10 mm up.
        let turn = DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2);
        let delta = Pose {
            rotation: turn,
            translation: centre - turn * centre + DVec3::new(0.0, 0.0, 10.0),
        };
        assert_eq!(
            cell.transform_targets(&targets, delta, "Path Seam_1")
                .unwrap(),
            5
        );
        assert_eq!(cell.undo_depth(), 1);
        for (t, old) in targets.iter().zip(&before) {
            let now = cell.build.targets[*t].world.unwrap();
            let want = delta.compose(*old);
            assert!((now.translation - want.translation).length() < 1e-4);
            assert!(now.rotation.angle_between(want.rotation) < 1e-6);
            // Distances to the centre are kept: the body is rigid.
            let d0 = (old.translation - centre).length();
            let d1 = (now.translation - centre - DVec3::new(0.0, 0.0, 10.0)).length();
            assert!((d0 - d1).abs() < 1e-4);
        }
        assert!(cell.edits().last().unwrap().contains("turned 90.000°"));
        // Nothing to do: no edit.
        assert_eq!(
            cell.transform_targets(&targets, Pose::IDENTITY, "Path Seam_1")
                .unwrap(),
            0
        );
        assert_eq!(cell.undo_depth(), 1);
    }

    #[test]
    fn a_whole_routine_takes_one_speed_and_zone() {
        let (_root, mut cell) = sample("motion");
        let (r, _) = seam(&cell);
        // Six speeds, of which one is already v200; zones untouched.
        assert_eq!(cell.set_routine_motion(r, Some("v200"), None).unwrap(), 5);
        assert!(
            body(&cell, "Seam_1")
                .iter()
                .filter(|l| l.starts_with("Move"))
                .all(|l| l.contains(",v200,"))
        );
        assert_eq!(
            cell.set_routine_motion(r, Some("v200"), Some("")).unwrap(),
            0
        );
        assert_eq!(cell.set_routine_motion(r, None, Some("z5")).unwrap(), 6);
        assert!(matches!(
            cell.set_routine_motion(r, Some("z5"), None),
            Err(CellError::BadValue(_))
        ));
        assert_eq!(cell.undo_depth(), 2);
    }

    #[test]
    fn paths_are_added_called_and_removed() {
        let (_root, mut cell) = sample("paths");
        let (r, first) = seam(&cell);
        let module = cell.routine_module(r).unwrap();
        let name = cell.add_path(module, "").unwrap();
        assert_eq!(name, "Path_10");
        let path = cell.build.routine_by_name("Path_10").unwrap();
        assert!(cell.build.routines[path].runnable);
        assert!(cell.build.routines[path].moves.is_empty());
        // A move goes into the empty routine, indented under its header.
        let frame = cell.build.moves[first].frame.clone();
        let start = cell.build.target_by_name("pStart").unwrap();
        let new = NewMove {
            kind: MotionKind::Joint,
            to: MoveTo::Target(start),
            speed: "v500".to_owned(),
            zone: "z10".to_owned(),
            tool: "tTorch".to_owned(),
            frame,
        };
        cell.insert_move(InsertAt::End(path), &new).unwrap();
        assert!(
            cell.modules[module]
                .text
                .contains("    PROC Path_10()\r\n        MoveJ pStart,v500,z10,tTorch\\WObj:=wTable;\r\n    ENDPROC\r\n")
        );
        // main calls it after the seam …
        let main = cell.build.routine_by_name("main").unwrap();
        cell.insert_call(InsertAt::End(main), "path_10").unwrap();
        assert_eq!(
            body(&cell, "main"),
            ["GoHome;", "Seam_1;", "GoHome;", "Path_10;"]
        );
        let report = cell.simulate(&RunSettings::default()).unwrap();
        assert!(report.error.is_none(), "{:#?}", report.log);
        // … so it cannot be removed until the call is gone.
        let path = cell.build.routine_by_name("Path_10").unwrap();
        let err = cell.delete_routine(path).unwrap_err();
        assert!(err.to_string().contains("called by main"), "{err}");
        cell.undo().unwrap();
        let path = cell.build.routine_by_name("Path_10").unwrap();
        assert_eq!(cell.delete_routine(path).unwrap(), "Path_10");
        assert!(cell.build.routine_by_name("Path_10").is_none());
        assert_eq!(cell.modules[module].text, cell.modules[module].original);
        // Names: taken, or not a RAPID name.
        assert!(cell.add_path(module, "Seam_1").is_err());
        assert!(cell.add_path(module, "1st").is_err());
        assert!(cell.insert_call(InsertAt::End(main), "Nowhere").is_err());
    }

    #[test]
    fn moves_copy_and_paste_as_rapid_lines_and_move_between_routines() {
        let (_root, mut cell) = sample("clip-moves");
        let (r, first) = seam(&cell);
        let module = cell.routine_module(r).unwrap();
        let text = cell.moves_text(&[first + 1, first + 2]).unwrap();
        assert_eq!(text.lines().count(), 2, "{text}");
        assert!(text.starts_with("MoveL pStart"), "{text}");
        // Into a new routine: indented under its header, CRLF like the module.
        let name = cell.add_path(module, "").unwrap();
        let path = cell.build.routine_by_name(&name).unwrap();
        assert_eq!(cell.insert_lines(InsertAt::End(path), &text).unwrap(), 2);
        assert_eq!(body(&cell, &name).len(), 2);
        assert!(
            cell.modules[module]
                .text
                .contains("    PROC Path_10()\r\n        MoveL pStart")
        );
        // Text that does not parse is refused and changes nothing.
        let before = cell.modules[module].text.clone();
        let path = cell.build.routine_by_name(&name).unwrap();
        assert!(cell.insert_lines(InsertAt::End(path), "ENDIF").is_err());
        assert_eq!(cell.modules[module].text, before);
        // A whole routine is not pasted as lines.
        assert!(
            cell.insert_lines(InsertAt::End(path), "PROC x()\nENDPROC")
                .is_err()
        );
        // Move Seam_1's last move to the end of Path_10: one undo step.
        let (r, _) = seam(&cell);
        let last = cell.build.routines[r].moves.end - 1;
        let seam_before = body(&cell, "Seam_1").len();
        let depth = cell.undo_depth();
        let path = cell.build.routine_by_name(&name).unwrap();
        assert_eq!(cell.move_moves(&[last], InsertAt::End(path)).unwrap(), 1);
        assert_eq!(cell.undo_depth(), depth + 1);
        assert_eq!(body(&cell, "Seam_1").len(), seam_before - 1);
        assert_eq!(body(&cell, &name).len(), 3);
        // Reordering inside a routine: the first move after the last.
        let (r, first) = seam(&cell);
        let end = cell.build.routines[r].moves.end - 1;
        let was = body(&cell, "Seam_1");
        let end_line = cell.moves_text(&[end]).unwrap().trim().to_owned();
        let first_line = cell.moves_text(&[first]).unwrap().trim().to_owned();
        cell.move_moves(&[first], InsertAt::After(end)).unwrap();
        let now = body(&cell, "Seam_1");
        assert_eq!(now.len(), was.len());
        // Right after the last move (what follows the moves stays last).
        let i = now.iter().position(|l| *l == first_line).unwrap();
        let j = now.iter().position(|l| *l == end_line).unwrap();
        assert_eq!(i, j + 1, "{now:?}");
        // Dropped on itself: nothing.
        let (_, first) = seam(&cell);
        assert_eq!(
            cell.move_moves(&[first], InsertAt::After(first)).unwrap(),
            0
        );
        let report = cell.simulate(&RunSettings::default()).unwrap();
        assert!(report.error.is_none(), "{:#?}", report.log);
    }

    #[test]
    fn routines_and_targets_paste_under_free_names() {
        let (_root, mut cell) = sample("clip-routines");
        let (r, _) = seam(&cell);
        let module = cell.routine_module(r).unwrap();
        let (name, text) = cell.routine_text(r).unwrap();
        assert_eq!(name, "Seam_1");
        assert!(text.starts_with("PROC Seam_1()"), "{text}");
        assert!(text.trim_end().ends_with("ENDPROC"), "{text}");
        let got = cell.paste_routine(module, Some(r), &text).unwrap();
        assert_eq!(got, "Seam_1_2");
        let copy = cell.build.routine_by_name("Seam_1_2").unwrap();
        assert_eq!(
            cell.build.routines[copy].moves.len(),
            cell.build.routines[cell.build.routine_by_name("Seam_1").unwrap()]
                .moves
                .len()
        );
        // Right after the original, indented like it.
        let mtext = &cell.modules[module].text;
        let a = mtext.find("PROC Seam_1()").unwrap();
        let b = mtext.find("PROC Seam_1_2()").unwrap();
        assert!(b > a && mtext[a..b].matches("ENDPROC").count() == 1);
        assert!(mtext.contains("\r\n    PROC Seam_1_2()\r\n"));
        // A target's declaration pastes as pStart_2, same values.
        let t = cell.build.target_by_name("pStart").unwrap();
        let (tname, decl) = cell.target_text(t).unwrap();
        assert_eq!(tname, "pStart");
        assert!(decl.contains("robtarget pStart"), "{decl}");
        let pasted = cell.paste_target(module, &decl).unwrap();
        assert_eq!(pasted, "pStart_2");
        // The same values as written (its work object comes with the moves
        // that will use it).
        let a = &cell.build.targets[cell.build.target_by_name("pStart").unwrap()];
        let b = &cell.build.targets[cell.build.target_by_name("pStart_2").unwrap()];
        assert_eq!((a.local, a.robconf), (b.local, b.robconf));
        // Text that is not a routine or a target is refused.
        assert!(cell.paste_routine(module, None, "MoveL p,v,z,t;").is_err());
        assert!(cell.paste_target(module, "VAR num x := 1;").is_err());
        // Both undo.
        cell.undo().unwrap();
        cell.undo().unwrap();
        assert_eq!(cell.modules[module].text, cell.modules[module].original);
    }

    #[test]
    fn a_routine_repeats_as_copies_with_their_own_targets_in_one_undo_step() {
        let (_root, mut cell) = sample("repeat");
        let seam = cell.build.routine_by_name("Seam_1").unwrap();
        let module = cell.routine_module(seam).unwrap();
        let main_module = cell
            .routine_module(cell.build.routine_by_name("main").unwrap())
            .unwrap();
        let start = cell.build.target_by_name("pStart").unwrap();
        let start_world = cell.build.targets[start].world.unwrap();
        let history = cell.history.len();
        // 3 along A, 100 mm in the work object's X: two copies.
        let p = crate::workflow::Pattern {
            count_a: 3,
            step_a: DVec3::new(100.0, 0.0, 0.0),
            count_b: 1,
            step_b: DVec3::ZERO,
            turn_deg: 0.0,
            in_work_object: true,
            separate: true,
            skip: Vec::new(),
        };
        let made = cell.repeat_routine(seam, &p).unwrap();
        assert_eq!(made.paths, ["Seam_1_2", "Seam_1_3"]);
        assert_eq!(made.targets, 10, "5 targets in each of 2 copies");
        assert_eq!(made.moves, 12);
        assert!(cell.build.is_clean(), "{:#?}", cell.build.diagnostics);
        assert_eq!(cell.history.len(), history + 1, "one undo step");
        // The copies move to the copies' targets, shifted along X.
        let copy = cell.build.routine_by_name("Seam_1_3").unwrap();
        assert_eq!(cell.build.routines[copy].moves.len(), 6);
        let s3 = cell.build.target_by_name("pStart_3").unwrap();
        let w3 = cell.build.targets[s3].world.unwrap();
        assert!((w3.translation - start_world.translation - DVec3::X * 200.0).length() < 1e-6);
        assert!(
            body(&cell, "Seam_1_3")
                .iter()
                .any(|l| l.contains("Offs(pStart_3,0,0,80)"))
        );
        // Called after the original in main.
        assert_eq!(
            body(&cell, "main"),
            ["GoHome;", "Seam_1;", "Seam_1_2;", "Seam_1_3;", "GoHome;"]
        );
        // The original is untouched; one undo takes all of it back.
        assert_eq!(cell.build.targets[start].world.unwrap(), start_world);
        cell.undo().unwrap();
        assert_eq!(cell.modules[module].text, cell.modules[module].original);
        assert_eq!(
            cell.modules[main_module].text,
            cell.modules[main_module].original
        );

        // All in the same routine: its moves three times.
        let p = crate::workflow::Pattern {
            separate: false,
            ..p
        };
        let made = cell.repeat_routine(seam, &p).unwrap();
        assert!(made.paths.is_empty());
        let seam = cell.build.routine_by_name("Seam_1").unwrap();
        assert_eq!(cell.build.routines[seam].moves.len(), 18);
        assert!(cell.build.is_clean());
        // Strings and comments keep their words.
        let map = std::collections::HashMap::from([("pa".to_owned(), "pB".to_owned())]);
        assert_eq!(
            renamed_words(
                "MoveL pA,v; TPWrite \"pA \"\"pA\"\"\"; ! pA\nMoveL Offs(pA,1E+09,0,0)",
                &map
            ),
            "MoveL pB,v; TPWrite \"pA \"\"pA\"\"\"; ! pA\nMoveL Offs(pB,1E+09,0,0)"
        );
    }
}
