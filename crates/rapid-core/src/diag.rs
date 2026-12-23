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
    #[must_use]
    pub fn render(&self, file: &str, source: &str, index: &LineIndex) -> String {
        let (line, col) = index.line_col(source, self.span.start);
        let line_text = index.line_text(source, line);
        // Caret column in display characters up to the span start.
        let caret_pad: usize = line_text
            .char_indices()
            .take_while(|(i, _)| *i + index.line_start(line) < self.span.start)
            .count();
        let in_line_len = self
            .span
            .len()
            .min(
                line_text
                    .len()
                    .saturating_sub(caret_pad.min(line_text.len())),
            )
            .max(1);
        let mut caret = String::new();
        caret.push('^');
        for _ in 1..in_line_len {
            caret.push('~');
        }
        format!(
            "{file}:{line}:{col}: {}: {}\n    {}\n    {}{caret}",
            self.severity,
            self.message,
            line_text.trim_end(),
            " ".repeat(caret_pad),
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

    #[test]
    fn column_counts_chars_not_bytes() {
        let src = "! kommentar — åäö\nx := 1;";
        let idx = LineIndex::new(src);
        let off = src.find('x').unwrap();
        assert_eq!(idx.line_col(src, off), (2, 1));
    }
}
