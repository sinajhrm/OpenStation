//! Task images: the modules of one task merged into a single module.
//!
//! A RAPID task is a set of modules whose non-`LOCAL` data and routines
//! share one scope: `main` in one module calls a procedure of another and
//! moves to a target declared in a third. The toolchain downstream of the
//! parser (check, lower, the virtual controller) works on one module, so a
//! task is *linked at the source level*: the bodies of its modules are
//! joined inside one synthetic `MODULE … ENDMODULE`, and a segment table
//! maps every position in the merged text back to the module and offset
//! it came from. Diagnostics, runtime errors and edits keep pointing into
//! the user's own files.
//!
//! A module lists its type definitions first, then its data, then its
//! routines (kernel §9.2), so the image cannot simply append whole bodies:
//! the data of the second module would follow the routines of the first.
//! The image is therefore built in three passes — every module's type
//! definitions, then every module's data, then every module's routines —
//! with the text of each declaration (and the comments above it) copied
//! verbatim.
//!
//! The image exists to link, not to judge a module's own layout: check
//! each module on its own for the per-module rules (declaration order, a
//! global object named like its module). What the merge does not model,
//! and reports instead of guessing: `LOCAL` declarations with the same
//! name in two modules become duplicate declarations in the image (the
//! checker names them); module attributes (`SYSMODULE`, `NOSTEPIN`, …)
//! are dropped, which affects only editing and stepping rights on a
//! controller, not execution.

use std::ops::Range;

use crate::lexer::{self, Kw, Span, TokenKind};

/// The name of the synthetic module that wraps a task image.
pub const IMAGE_MODULE_NAME: &str = "OpenStationTaskImage";

/// One module going into an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskModule<'a> {
    /// A label for messages (the file name).
    pub name: &'a str,
    /// The module's full source text.
    pub source: &'a str,
}

/// Where one stretch of a module's body sits in the merged text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// Index of the module in the slice given to [`merge`].
    pub module: usize,
    /// The stretch's byte range in [`TaskImage::source`].
    pub merged: Range<usize>,
    /// Byte offset of the stretch's first byte in the module's own source.
    pub local_start: usize,
}

impl Segment {
    /// The stretch's byte range in the module's own source.
    #[must_use]
    pub fn local(&self) -> Range<usize> {
        self.local_start..self.local_start + self.merged.len()
    }
}

/// A module that could not go into the image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// Index of the module in the slice given to [`merge`].
    pub module: usize,
    /// Why, in user terms.
    pub reason: String,
}

/// Several modules linked into one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskImage {
    /// The merged module text.
    pub source: String,
    /// The copied stretches, in the order they appear in the merged text:
    /// up to three per well-formed module (types, data, routines).
    pub segments: Vec<Segment>,
    /// Modules left out, with the reason.
    pub skipped: Vec<Skipped>,
}

impl TaskImage {
    /// The segment holding `offset` of the merged text (its end included,
    /// so that a position just after the last character still belongs).
    fn segment_at(&self, offset: usize) -> Option<&Segment> {
        // Segments are in merged order and never touch: a line break
        // separates each from the next.
        let after = self.segments.partition_point(|s| s.merged.start <= offset);
        let seg = self.segments.get(after.checked_sub(1)?)?;
        (offset <= seg.merged.end).then_some(seg)
    }

    /// Map an offset in the merged text to `(module, offset in that
    /// module's source)`. `None` for offsets in the synthetic header or
    /// footer.
    #[must_use]
    pub fn locate(&self, offset: usize) -> Option<(usize, usize)> {
        self.segment_at(offset)
            .map(|s| (s.module, s.local_start + (offset - s.merged.start)))
    }

    /// Map a span of the merged text to a module and the same span in that
    /// module's own source. `None` when the span is not inside one stretch
    /// of one module.
    #[must_use]
    pub fn locate_span(&self, span: Span) -> Option<(usize, Span)> {
        let seg = self.segment_at(span.start)?;
        if span.end < span.start || span.end > seg.merged.end {
            return None;
        }
        let start = seg.local_start + (span.start - seg.merged.start);
        Some((
            seg.module,
            Span {
                start,
                end: start + (span.end - span.start),
            },
        ))
    }

    /// Map an offset in a module's own source into the merged text. `None`
    /// when the module was skipped or the offset is outside its body.
    #[must_use]
    pub fn to_merged(&self, module: usize, local: usize) -> Option<usize> {
        self.segments
            .iter()
            .filter(|s| s.module == module)
            .find(|s| s.local_start <= local && local <= s.local().end)
            .map(|s| s.merged.start + (local - s.local_start))
    }

    /// Map a span of a module's own source into the merged text. `None`
    /// when it is not inside one copied stretch.
    #[must_use]
    pub fn span_to_merged(&self, module: usize, local: Span) -> Option<Span> {
        self.segments
            .iter()
            .filter(|s| s.module == module)
            .find(|s| s.local_start <= local.start && local.end <= s.local().end)
            .map(|s| {
                let start = s.merged.start + (local.start - s.local_start);
                Span {
                    start,
                    end: start + (local.end.saturating_sub(local.start)),
                }
            })
    }
}

/// The three parts of a module body, in the order a module lists them
/// (kernel §9.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Types,
    Data,
    Routines,
}

/// A module body as runs of declarations of one kind, in source order.
type Runs = Vec<(Part, Range<usize>)>;

/// What ends the declaration being scanned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Closer {
    Semi,
    Keyword(Kw),
}

/// Split a module body into runs of declarations of one kind. The runs
/// cover the body exactly: the comments, blank lines and `LOCAL` / `TASK`
/// prefixes in front of a declaration stay with it, and whatever follows
/// the last declaration stays with that one.
fn runs(source: &str, body: &Range<usize>) -> Runs {
    fn push(out: &mut Runs, part: Part, range: Range<usize>) {
        match out.last_mut() {
            Some((last, r)) if *last == part && r.end == range.start => r.end = range.end,
            _ => out.push((part, range)),
        }
    }

    let Some(text) = source.get(body.clone()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut chunk_start = body.start;
    let mut open: Option<(Part, Closer)> = None;
    for token in lexer::lex(text).iter().filter(|t| !t.kind.is_trivia()) {
        match open {
            None => {
                open = match token.kind {
                    TokenKind::Keyword(Kw::Record) => {
                        Some((Part::Types, Closer::Keyword(Kw::Endrecord)))
                    }
                    TokenKind::Keyword(Kw::Alias) => Some((Part::Types, Closer::Semi)),
                    TokenKind::Keyword(Kw::Var | Kw::Pers | Kw::Const) => {
                        Some((Part::Data, Closer::Semi))
                    }
                    TokenKind::Keyword(Kw::Proc) => {
                        Some((Part::Routines, Closer::Keyword(Kw::Endproc)))
                    }
                    TokenKind::Keyword(Kw::Func) => {
                        Some((Part::Routines, Closer::Keyword(Kw::Endfunc)))
                    }
                    TokenKind::Keyword(Kw::Trap) => {
                        Some((Part::Routines, Closer::Keyword(Kw::Endtrap)))
                    }
                    // A prefix or stray text: it goes with what follows.
                    _ => None,
                };
            }
            Some((part, closer)) => {
                let closes = match closer {
                    Closer::Semi => token.kind == TokenKind::Semi,
                    Closer::Keyword(kw) => token.kind == TokenKind::Keyword(kw),
                };
                if closes {
                    let chunk_end = body.start + token.span.end;
                    push(&mut out, part, chunk_start..chunk_end);
                    chunk_start = chunk_end;
                    open = None;
                }
            }
        }
    }
    if chunk_start < body.end {
        match (open, out.last_mut()) {
            // An unterminated declaration: the parser will say so.
            (Some((part, _)), _) => push(&mut out, part, chunk_start..body.end),
            // Trailing comments and blank lines.
            (None, Some((_, last))) => last.end = body.end,
            // A body with no declaration at all.
            (None, None) => out.push((Part::Routines, chunk_start..body.end)),
        }
    }
    out
}

/// The byte range of a module's body: everything between its header
/// (`MODULE name` and an optional attribute list) and its `ENDMODULE`.
///
/// # Errors
/// A user-terms reason when the text does not have that shape.
pub fn body_range(source: &str) -> Result<Range<usize>, String> {
    let tokens = lexer::lex(source);
    let significant: Vec<_> = tokens.iter().filter(|t| !t.kind.is_trivia()).collect();
    let (Some(first), Some(last)) = (significant.first(), significant.last()) else {
        return Err("the file is empty".to_owned());
    };
    if first.kind != TokenKind::Keyword(Kw::Module) {
        return Err("the file does not start with MODULE".to_owned());
    }
    if last.kind != TokenKind::Keyword(Kw::Endmodule) {
        return Err("the file does not end with ENDMODULE".to_owned());
    }
    let Some(name) = significant.get(1) else {
        return Err("the module has no name".to_owned());
    };
    let mut start = name.span.end;
    if significant
        .get(2)
        .is_some_and(|t| t.kind == TokenKind::LParen)
    {
        let close = significant
            .iter()
            .skip(2)
            .find(|t| t.kind == TokenKind::RParen)
            .ok_or_else(|| "the module's attribute list is not closed".to_owned())?;
        start = close.span.end;
    }
    let end = last.span.start;
    if start > end {
        return Err("the module header overlaps its ENDMODULE".to_owned());
    }
    Ok(start..end)
}

/// Link `modules` into one image. Modules that do not have the
/// `MODULE … ENDMODULE` shape are skipped and listed.
#[must_use]
pub fn merge(modules: &[TaskModule<'_>]) -> TaskImage {
    let mut skipped = Vec::new();
    let mut bodies: Vec<(usize, Runs)> = Vec::new();
    for (index, module) in modules.iter().enumerate() {
        match body_range(module.source) {
            Ok(body) => bodies.push((index, runs(module.source, &body))),
            Err(reason) => skipped.push(Skipped {
                module: index,
                reason: format!("{}: {reason}", module.name),
            }),
        }
    }
    let mut source = format!("MODULE {IMAGE_MODULE_NAME}\n");
    let mut segments = Vec::new();
    for part in [Part::Types, Part::Data, Part::Routines] {
        for (index, module_runs) in &bodies {
            let Some(module) = modules.get(*index) else {
                continue;
            };
            for (_, range) in module_runs.iter().filter(|(p, _)| *p == part) {
                let Some(text) = module.source.get(range.clone()) else {
                    continue;
                };
                let start = source.len();
                source.push_str(text);
                segments.push(Segment {
                    module: *index,
                    merged: start..source.len(),
                    local_start: range.start,
                });
                // A stretch may end in a `!` comment: keep the next one off
                // its line (and segments from touching).
                source.push('\n');
            }
        }
    }
    source.push_str("ENDMODULE\n");
    TaskImage {
        source,
        segments,
        skipped,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::diag::Severity;
    use crate::{check, lower, parser};
    use program_ir::ir::{Callee, InstrKind, SlotRef};

    const MAIN: &str = "MODULE MainModule\r\n    TASK PERS wobjdata Fixture:=[FALSE,TRUE,\"\",[[100,200,300],[1,0,0,0]],[[0,0,0],[1,0,0,0]]];\r\n    PROC main()\r\n        GoHome;\r\n        Seam_1;\r\n    ENDPROC\r\nENDMODULE\r\n";
    const PATHS: &str = "MODULE Paths\r\n    CONST robtarget pA:=[[10,20,30],[0,0,1,0],[0,-1,0,1],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];\r\n    PROC Seam_1()\r\n        MoveL pA,v100,fine,tool0\\WObj:=Fixture;\r\n        ArcOn;\r\n    ENDPROC\r\nENDMODULE";
    const SERVICE: &str = "\r\nMODULE Service (SYSMODULE, NOSTEPIN)\r\n ! service routines\r\n    CONST robtarget pHome:=[[900,0,1200],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];\r\n    PROC GoHome()\r\n        MoveJ pHome,v300,fine,tool0;\r\n    ENDPROC\r\n    PROC ArcOn()\r\n        Set doArc;\r\n        WaitDI diArcOk,1;\r\n    ENDPROC\r\n ! trailing comment\r\nENDMODULE\r\n";
    const TYPES: &str = "MODULE Types\n  RECORD seam\n    num length;\n  ENDRECORD\n  ALIAS num level;\n  LOCAL VAR seam current;\n  ! before the routine\n  LOCAL PROC ResetSeam()\n    current.length:=0;\n  ENDPROC\nENDMODULE\n";

    fn errors_of(image: &TaskImage) -> Vec<crate::diag::Diagnostic> {
        let parsed = parser::parse_module(&image.source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        check::check_module(&parsed.module.unwrap())
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .collect()
    }

    fn body_bytes(mods: &[TaskModule<'_>]) -> usize {
        mods.iter()
            .filter_map(|m| body_range(m.source).ok())
            .map(|r| r.len())
            .sum()
    }

    fn modules() -> Vec<TaskModule<'static>> {
        vec![
            TaskModule {
                name: "MainModule.mod",
                source: MAIN,
            },
            TaskModule {
                name: "Paths.mod",
                source: PATHS,
            },
            TaskModule {
                name: "Service.sys",
                source: SERVICE,
            },
        ]
    }

    #[test]
    fn body_ranges_exclude_header_and_footer() {
        let body = &MAIN[body_range(MAIN).unwrap()];
        assert!(body.trim_start().starts_with("TASK PERS wobjdata Fixture"));
        assert!(body.trim_end().ends_with("ENDPROC"));
        let body = &SERVICE[body_range(SERVICE).unwrap()];
        assert!(body.trim_start().starts_with("! service routines"));
        assert!(body.trim_end().ends_with("! trailing comment"));
        assert!(!body.contains("SYSMODULE"));
    }

    #[test]
    fn shapeless_text_is_refused_with_a_reason() {
        assert_eq!(body_range("").unwrap_err(), "the file is empty");
        assert!(
            body_range("PROC main()\nENDPROC")
                .unwrap_err()
                .contains("MODULE")
        );
        assert!(
            body_range("MODULE a\nPROC b()\nENDPROC")
                .unwrap_err()
                .contains("ENDMODULE")
        );
        assert!(
            body_range("MODULE a (SYSMODULE\nENDMODULE")
                .unwrap_err()
                .contains("attribute")
        );
    }

    #[test]
    fn the_image_parses_checks_and_links_calls_across_modules() {
        let image = merge(&modules());
        assert!(image.skipped.is_empty());
        // Data and routines of each of the three modules.
        assert_eq!(image.segments.len(), 6);
        let parsed = parser::parse_module(&image.source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let ast = parsed.module.unwrap();
        let errors: Vec<_> = check::check_module(&ast)
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(errors.is_empty(), "{errors:?}");
        let ir = lower::lower_module(&ast).module.unwrap();
        assert_eq!(ir.name.display, IMAGE_MODULE_NAME);

        // main's calls now resolve to routines of the image, and the move in
        // Seam_1 loads the target and work object as module data.
        let main = ir
            .routines
            .iter()
            .find(|r| r.name.identity == "main")
            .unwrap();
        for instr in &main.body.instrs {
            if let InstrKind::CallProcedure { callee, .. } = &instr.kind {
                assert!(matches!(callee, Callee::Routine(_)), "{callee:?}");
            }
        }
        let seam = ir
            .routines
            .iter()
            .find(|r| r.name.identity == "seam_1")
            .unwrap();
        let InstrKind::Motion(motion) = &seam.body.instrs[0].kind else {
            panic!("expected a motion first");
        };
        let program_ir::ir::ExprIr::Load { place } = &motion.target else {
            panic!("expected a plain load");
        };
        assert!(matches!(place.base, SlotRef::ModuleData(_)));
        // Signals stay symbolic: they belong to the controller's I/O system.
        let arc_on = ir
            .routines
            .iter()
            .find(|r| r.name.identity == "arcon")
            .unwrap();
        let InstrKind::SetSignal { signal, .. } = &arc_on.body.instrs[0].kind else {
            panic!("expected Set first");
        };
        let program_ir::ir::ExprIr::Load { place } = signal else {
            panic!("expected a plain load");
        };
        assert!(matches!(place.base, SlotRef::External(_)));
    }

    #[test]
    fn positions_map_back_to_their_module() {
        let mods = modules();
        let image = merge(&mods);
        for (index, needle) in [
            (0usize, "Fixture:="),
            (1, "pA:="),
            (2, "pHome:="),
            (2, "Set doArc"),
        ] {
            let merged_at = image.source.find(needle).unwrap();
            let (module, local) = image.locate(merged_at).unwrap();
            assert_eq!(module, index, "{needle}");
            assert_eq!(&mods[module].source[local..local + needle.len()], needle);
            assert_eq!(image.to_merged(module, local), Some(merged_at));
            let span = Span {
                start: merged_at,
                end: merged_at + needle.len(),
            };
            let (m2, local_span) = image.locate_span(span).unwrap();
            assert_eq!(m2, index);
            assert_eq!(local_span.text(mods[m2].source), needle);
        }
        // The synthetic header and footer belong to no module.
        assert_eq!(image.locate(3), None);
        assert_eq!(image.locate(image.source.len() - 2), None);
        assert_eq!(
            image.locate_span(Span {
                start: 0,
                end: image.source.len()
            }),
            None
        );
    }

    #[test]
    fn a_broken_module_is_skipped_and_named() {
        let mut mods = modules();
        mods.push(TaskModule {
            name: "Junk.mod",
            source: "this is not RAPID",
        });
        let image = merge(&mods);
        assert_eq!(image.segments.len(), 6);
        assert_eq!(image.skipped.len(), 1);
        assert_eq!(image.skipped[0].module, 3);
        assert!(image.skipped[0].reason.starts_with("Junk.mod: "));
        assert!(parser::parse_module(&image.source).diagnostics.is_empty());
    }

    #[test]
    fn declarations_are_regrouped_types_then_data_then_routines() {
        let mut mods = modules();
        mods.push(TaskModule {
            name: "Types.mod",
            source: TYPES,
        });
        let image = merge(&mods);
        let at = |needle: &str| image.source.find(needle).unwrap();
        // The last module's types come before the first module's data …
        assert!(at("RECORD seam") < at("Fixture:="));
        assert!(at("ALIAS num level") < at("Fixture:="));
        // … and every module's data before any module's routines.
        for data in ["Fixture:=", "pA:=", "pHome:=", "LOCAL VAR seam current"] {
            assert!(at(data) < at("PROC main()"), "{data}");
        }
        // Prefixes and the comments above a declaration travel with it.
        assert!(at("PROC ArcOn()") < at("! before the routine"));
        assert!(at("! before the routine") < at("LOCAL PROC ResetSeam()"));
        let (module, local) = image.locate(at("LOCAL PROC ResetSeam()")).unwrap();
        assert_eq!(module, 3);
        assert!(TYPES[local..].starts_with("LOCAL PROC ResetSeam()"));
        // Nothing is lost or duplicated: the segments are the bodies.
        let copied: usize = image.segments.iter().map(|s| s.merged.len()).sum();
        assert_eq!(copied, body_bytes(&mods));
        for seg in &image.segments {
            assert_eq!(
                &image.source[seg.merged.clone()],
                &mods[seg.module].source[seg.local()]
            );
        }
        let errors = errors_of(&image);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn a_module_out_of_order_still_links() {
        // Data after a routine is that module's own mistake, reported when
        // the module is checked alone. The image regroups it so that the
        // rest of the task still links.
        const LATE: &str = "MODULE Late\n  PROC P1()\n  ENDPROC\n  CONST num late:=1;\n  PROC P2()\n  ENDPROC\nENDMODULE\n";
        let alone = check::check_module(&parser::parse_module(LATE).module.unwrap());
        assert!(
            alone
                .iter()
                .any(|d| d.message.contains("comes after routines"))
        );
        let mods = [TaskModule {
            name: "Late.mod",
            source: LATE,
        }];
        let image = merge(&mods);
        // One data stretch, then the two routines as two stretches.
        assert_eq!(image.segments.len(), 3);
        assert!(image.source.find("late:=1").unwrap() < image.source.find("PROC P1()").unwrap());
        let copied: usize = image.segments.iter().map(|s| s.merged.len()).sum();
        assert_eq!(copied, body_bytes(&mods));
        let errors = errors_of(&image);
        assert!(errors.is_empty(), "{errors:?}");
        // Both routines map back into the one module, at their own offsets.
        for needle in ["PROC P1()", "late:=1", "PROC P2()"] {
            let merged_at = image.source.find(needle).unwrap();
            let (module, local) = image.locate(merged_at).unwrap();
            assert_eq!(module, 0);
            assert_eq!(local, LATE.find(needle).unwrap());
            assert_eq!(image.to_merged(0, local), Some(merged_at));
            let local_span = Span {
                start: local,
                end: local + needle.len(),
            };
            let merged_span = image.span_to_merged(0, local_span).unwrap();
            assert_eq!(merged_span.text(&image.source), needle);
            assert_eq!(image.locate_span(merged_span), Some((0, local_span)));
        }
    }

    #[test]
    fn an_unterminated_routine_keeps_its_text_together() {
        let broken = "MODULE Broken\n  CONST num a:=1;\n  PROC p()\n    a_call;\nENDMODULE\n";
        let image = merge(&[TaskModule {
            name: "Broken.mod",
            source: broken,
        }]);
        assert_eq!(image.segments.len(), 2);
        // The parser, not the merge, reports the missing ENDPROC.
        assert!(!parser::parse_module(&image.source).diagnostics.is_empty());
    }
}
