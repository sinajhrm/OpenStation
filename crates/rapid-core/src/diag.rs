//! Diagnostics: structured errors carrying spans, rendered as
//! `file:line:col: severity: message` with a caret snippet
//! (`docs/milestones/m1-rapid-toolchain.md`).

use crate::lexer::Span;
use std::fmt;

/// How bad a diagnostic is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The input is not a valid program (or not one this tool supports yet).
    Error,
    /// Suspicious but not fatal.
    Warning,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Error => "error",
            Self::Warning => "warning",
        })
    }
}

/// One structured diagnostic. Messages must meet the actionability bar in
/// `docs/conventions.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Severity class.
    pub severity: Severity,
    /// Byte range in the source this diagnostic points at.
    pub span: Span,
    /// Human-readable, actionable message.
    pub message: String,
}

impl Diagnostic {
    /// Convenience constructor for an error.
    #[must_use]
    pub fn error(span: Span, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            span,
            message: message.into(),
        }
    }

    /// Convenience constructor for a warning.
    #[must_use]
    pub fn warning(span: Span, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            span,
            message: message.into(),
        }
    }

    /// Render as `file:line:col: severity: message` plus a caret snippet.
    ///
    /// Three lines: the header, the source line the span starts on, and a
    /// caret line (`^` under the span's first character, `~` under the rest
    /// of the span on that line), the last two indented by four spaces.
    ///
    /// The caret line repeats every tab that stands before the span on the
    /// source line and puts a space under any other character, so the caret
    /// sits under the right character whatever width a terminal or editor
    /// gives a tab. Widths count characters, not bytes. Total: a span that
    /// lies outside `source` or inside a character still renders.
    #[must_use]
    pub fn render(&self, file: &str, source: &str, index: &LineIndex) -> String {
        let (line, col) = index.line_col(source, self.span.start);
        let line_text = index.line_text(source, line);
        let line_start = index.line_start(line);
        // The text between the line's start and the span: the same slice
        // `line_col` counts, so the pad is always `col - 1` characters.
        let pad: String = source
            .get(line_start..self.span.start.min(source.len()))
            .unwrap_or("")
            .chars()
            .map(|c| if c == '\t' { '\t' } else { ' ' })
            .collect();
        // The span's characters on this line (its terminator excluded); a
        // span that is empty, or that starts at the line's end, still gets
        // its caret.
        let line_end = line_start + line_text.len();
        let width = source
            .get(self.span.start..self.span.end.min(line_end))
            .map_or(0, |s| s.chars().count())
            .max(1);
        format!(
            "{file}:{line}:{col}: {}: {}\n    {}\n    {pad}^{}",
            self.severity,
            self.message,
            line_text.trim_end(),
            "~".repeat(width - 1),
        )
    }
}

/// Maps byte offsets to 1-based line/column numbers.
#[derive(Debug, Clone)]
pub struct LineIndex {
    /// Byte offset at which each line starts; `line_starts[0] == 0`.
    line_starts: Vec<usize>,
}

impl LineIndex {
    /// Build the index for `source`.
    #[must_use]
    pub fn new(source: &str) -> Self {
        let mut line_starts = vec![0];
        for (i, b) in source.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        Self { line_starts }
    }

    /// 1-based line number containing `offset`.
    #[must_use]
    pub fn line_of(&self, offset: usize) -> usize {
        match self.line_starts.binary_search(&offset) {
            Ok(i) => i + 1,
            Err(i) => i, // insertion point; line is the one before it
        }
    }

    /// Byte offset where 1-based `line` starts.
    #[must_use]
    pub fn line_start(&self, line: usize) -> usize {
        self.line_starts
            .get(line.saturating_sub(1))
            .copied()
            .unwrap_or(0)
    }

    /// 1-based (line, column); the column counts characters, not bytes.
    #[must_use]
    pub fn line_col(&self, source: &str, offset: usize) -> (usize, usize) {
        let line = self.line_of(offset);
        let start = self.line_start(line);
        let col = source
            .get(start..offset.min(source.len()))
            .map_or(1, |s| s.chars().count() + 1);
        (line, col)
    }

    /// The text of 1-based `line`, without its terminator.
    #[must_use]
    pub fn line_text<'s>(&self, source: &'s str, line: usize) -> &'s str {
        let start = self.line_start(line);
        let end = self.line_starts.get(line).copied().unwrap_or(source.len());
        source
            .get(start..end)
            .unwrap_or("")
            .trim_end_matches(['\n', '\r'])
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn line_col_basics() {
        let src = "abc\ndef\r\nghi";
        let idx = LineIndex::new(src);
        assert_eq!(idx.line_col(src, 0), (1, 1));
        assert_eq!(idx.line_col(src, 2), (1, 3));
        assert_eq!(idx.line_col(src, 4), (2, 1)); // 'd'
        assert_eq!(idx.line_col(src, 9), (3, 1)); // 'g'
        assert_eq!(idx.line_text(src, 2), "def");
    }

    #[test]
    fn render_has_file_line_col_and_caret() {
        let src = "MODULE m\n    x ?= 1;\nENDMODULE\n";
        let idx = LineIndex::new(src);
        let off = src.find('?').unwrap();
        let d = Diagnostic::error(
            Span {
                start: off,
                end: off + 2,
            },
            "'?=' is not a RAPID operator — assignment is ':='",
        );
        let rendered = d.render("station.mod", src, &idx);
        assert!(
            rendered.starts_with("station.mod:2:7: error:"),
            "{rendered}"
        );
        assert!(rendered.contains("x ?= 1;"), "{rendered}");
        assert!(
            rendered.lines().last().unwrap().trim_end().ends_with("^~"),
            "{rendered}"
        );
    }

    fn at(src: &str, needle: &str) -> Span {
        let start = src.find(needle).unwrap();
        Span {
            start,
            end: start + needle.len(),
        }
    }

    #[test]
    fn caret_lines_up_under_tabs() {
        let src = "MODULE m\n\tx ?= 1;\nENDMODULE\n";
        let idx = LineIndex::new(src);
        let rendered = Diagnostic::error(at(src, "?="), "bad operator").render("f.mod", src, &idx);
        let lines: Vec<&str> = rendered.split('\n').collect();
        assert_eq!(
            lines,
            [
                "f.mod:2:4: error: bad operator",
                "    \tx ?= 1;",
                "    \t  ^~"
            ]
        );
        // A tab between other characters is repeated in its own position.
        let src = "a\tb\t\tc !";
        let idx = LineIndex::new(src);
        let rendered = Diagnostic::warning(at(src, "!"), "w").render("f.mod", src, &idx);
        assert_eq!(rendered.split('\n').nth(2), Some("     \t \t\t  ^"));
    }

    #[test]
    fn caret_width_counts_characters() {
        // Six bytes, three characters, after a two-byte character.
        let src = "é := \"åäö\";";
        let idx = LineIndex::new(src);
        let span = at(src, "åäö");
        assert_eq!(span.len(), 6);
        let rendered = Diagnostic::error(span, "m").render("f.mod", src, &idx);
        let lines: Vec<&str> = rendered.split('\n').collect();
        assert_eq!(
            lines,
            ["f.mod:1:7: error: m", "    é := \"åäö\";", "          ^~~"]
        );
    }

    #[test]
    fn caret_run_stops_at_the_end_of_the_line() {
        // A span over several lines is underlined on its first line only,
        // and the line terminator is never underlined.
        let src = "IF a THEN\r\n  b;\r\nENDIF\r\n";
        let idx = LineIndex::new(src);
        let span = Span {
            start: src.find("THEN").unwrap(),
            end: src.len(),
        };
        let rendered = Diagnostic::error(span, "m").render("f.mod", src, &idx);
        let lines: Vec<&str> = rendered.split('\n').collect();
        assert_eq!(
            lines,
            ["f.mod:1:6: error: m", "    IF a THEN", "         ^~~~"]
        );
    }

    #[test]
    fn span_at_end_of_file_renders() {
        for src in ["", "MODULE m\n", "MODULE m\r\n"] {
            let idx = LineIndex::new(src);
            let span = Span {
                start: src.len(),
                end: src.len(),
            };
            let rendered = Diagnostic::error(span, "found end of file").render("f.mod", src, &idx);
            let lines: Vec<&str> = rendered.split('\n').collect();
            let line = src.matches('\n').count() + 1;
            assert_eq!(
                lines,
                [
                    format!("f.mod:{line}:1: error: found end of file").as_str(),
                    "    ",
                    "    ^"
                ],
                "{src:?}"
            );
        }
        // No final newline: the caret stands just past the last character.
        let src = "MODULE m";
        let idx = LineIndex::new(src);
        let span = Span { start: 8, end: 8 };
        let rendered = Diagnostic::error(span, "m").render("f.mod", src, &idx);
        let lines: Vec<&str> = rendered.split('\n').collect();
        assert_eq!(
            lines,
            ["f.mod:1:9: error: m", "    MODULE m", "            ^"]
        );
    }

    #[test]
    fn render_is_total_on_spans_outside_the_text() {
        let src = "x := \"é\";\n";
        let idx = LineIndex::new(src);
        let inside_char = src.find('é').unwrap() + 1;
        for (start, end) in [
            (inside_char, inside_char + 1),
            (src.len() + 5, src.len() + 9),
            (4, 2),
            (0, usize::MAX),
        ] {
            let rendered = Diagnostic::error(Span { start, end }, "m").render("f.mod", src, &idx);
            let lines: Vec<&str> = rendered.split('\n').collect();
            assert_eq!(lines.len(), 3, "{start}..{end}: {rendered}");
            assert!(lines[2].trim_start().starts_with('^'), "{rendered}");
        }
    }

    #[test]
    fn column_counts_chars_not_bytes() {
        let src = "! kommentar — åäö\nx := 1;";
        let idx = LineIndex::new(src);
        let off = src.find('x').unwrap();
        assert_eq!(idx.line_col(src, off), (2, 1));
    }
}
