//! Code assistance for the RAPID editor: what the program declares (every
//! module's procedures, functions, traps and data, with where each is),
//! completions for the word being typed, go-to-definition, syntax colours
//! and instruction templates.
//!
//! Declarations are read from the RAPID lexer's tokens (the toolchain's
//! own tokenizer), so comments and strings never yield false names. The
//! builtins offered are the RobotWare 6 manual's sections
//! (`rapid_core::target::rw6_catalog`), the predefined speeds and zones are
//! the ones the program editor offers (`program::SPEEDS` / `ZONES`).

use rapid_core::lexer::{self, Kw, TokenKind};
use rapid_core::target::{BuiltinKind, rw6_catalog};

/// What a name is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymbolKind {
    /// `PROC`.
    Procedure,
    /// `FUNC`, with its return type.
    Function(String),
    /// `TRAP`.
    Trap,
    /// Declared data, with its type.
    Data(String),
    /// A RAPID instruction (manual chapter 1).
    Instruction,
    /// A RAPID function (chapter 2).
    BuiltinFunction,
    /// A RAPID data type (chapter 3).
    DataType,
    /// Predefined data (`v100`, `fine`, `tool0`, …) of this type.
    Predefined(&'static str),
}

/// A name the editor can offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    /// The name as written.
    pub name: String,
    /// What it is.
    pub kind: SymbolKind,
    /// The module (file) declaring it; `None` for builtins.
    pub module: Option<String>,
    /// Index of that module in the list the index was built from.
    pub module_index: Option<usize>,
    /// Byte offset of the name in that module's text.
    pub offset: Option<usize>,
    /// 1-based line there.
    pub line: Option<usize>,
    /// The manual page (builtins).
    pub page: Option<u16>,
}

impl Symbol {
    /// One line describing it: `PROC Seam_1 — Seams.mod:7`.
    #[must_use]
    pub fn detail(&self) -> String {
        let what = match &self.kind {
            SymbolKind::Procedure => "PROC".to_owned(),
            SymbolKind::Function(t) => format!("FUNC {t}"),
            SymbolKind::Trap => "TRAP".to_owned(),
            SymbolKind::Data(t) => t.clone(),
            SymbolKind::Instruction => "instruction".to_owned(),
            SymbolKind::BuiltinFunction => "function".to_owned(),
            SymbolKind::DataType => "data type".to_owned(),
            SymbolKind::Predefined(t) => format!("predefined {t}"),
        };
        match (&self.module, self.line, self.page) {
            (Some(m), Some(l), _) => format!("{what} — {m}:{l}"),
            (_, _, Some(p)) => format!("{what} — RAPID manual p. {p}"),
            _ => what,
        }
    }

    /// Declared in the program (not a builtin).
    #[must_use]
    pub fn is_declared(&self) -> bool {
        self.module.is_some()
    }
}

/// Everything the program declares, plus the builtins.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CodeIndex {
    /// Declared names, in module order.
    pub declared: Vec<Symbol>,
    builtins: Vec<Symbol>,
}

fn line_of(text: &str, offset: usize) -> usize {
    text.get(..offset)
        .map_or(1, |t| t.bytes().filter(|b| *b == b'\n').count() + 1)
}

impl CodeIndex {
    /// Index `modules` (file name, text).
    #[must_use]
    pub fn build(
        modules: &[(String, &str)],
        speeds: &[&'static str],
        zones: &[&'static str],
    ) -> Self {
        let mut declared = Vec::new();
        for (mi, (file, text)) in modules.iter().enumerate() {
            let toks: Vec<lexer::Token> = lexer::lex(text)
                .into_iter()
                .filter(|t| !t.kind.is_trivia())
                .collect();
            let ident = |k: usize| -> Option<(&str, usize)> {
                let t = toks.get(k)?;
                (t.kind == TokenKind::Ident).then(|| (t.text(text), t.span.start))
            };
            let mut push = |name: &str, kind: SymbolKind, at: usize| {
                declared.push(Symbol {
                    name: name.to_owned(),
                    kind,
                    module: Some(file.clone()),
                    module_index: Some(mi),
                    offset: Some(at),
                    line: Some(line_of(text, at)),
                    page: None,
                });
            };
            // Statements start after `;` or a routine header's `)`; a data
            // declaration is [LOCAL|TASK] VAR|PERS|CONST <type> <name>.
            let mut depth = 0usize;
            for (k, tok) in toks.iter().enumerate() {
                match tok.kind {
                    TokenKind::LParen | TokenKind::LBracket => depth += 1,
                    TokenKind::RParen | TokenKind::RBracket => depth = depth.saturating_sub(1),
                    _ => {}
                }
                if depth > 0 {
                    continue;
                }
                match tok.kind {
                    TokenKind::Keyword(Kw::Proc) => {
                        if let Some((n, at)) = ident(k + 1) {
                            push(n, SymbolKind::Procedure, at);
                        }
                    }
                    TokenKind::Keyword(Kw::Trap) => {
                        if let Some((n, at)) = ident(k + 1) {
                            push(n, SymbolKind::Trap, at);
                        }
                    }
                    TokenKind::Keyword(Kw::Func) => {
                        if let (Some((ty, _)), Some((n, at))) = (ident(k + 1), ident(k + 2)) {
                            push(n, SymbolKind::Function(ty.to_owned()), at);
                        }
                    }
                    TokenKind::Keyword(Kw::Var | Kw::Pers | Kw::Const) => {
                        if let (Some((ty, _)), Some((n, at))) = (ident(k + 1), ident(k + 2)) {
                            push(n, SymbolKind::Data(ty.to_owned()), at);
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut builtins: Vec<Symbol> = rw6_catalog()
            .map(|e| Symbol {
                name: e.name.to_owned(),
                kind: match e.kind {
                    BuiltinKind::Instruction => SymbolKind::Instruction,
                    BuiltinKind::Function => SymbolKind::BuiltinFunction,
                    BuiltinKind::DataType => SymbolKind::DataType,
                },
                module: None,
                module_index: None,
                offset: None,
                line: None,
                page: Some(e.page),
            })
            .collect();
        let predefined = |name: &str, ty: &'static str| Symbol {
            name: name.to_owned(),
            kind: SymbolKind::Predefined(ty),
            module: None,
            module_index: None,
            offset: None,
            line: None,
            page: None,
        };
        builtins.extend(speeds.iter().map(|s| predefined(s, "speeddata")));
        builtins.extend(zones.iter().map(|z| predefined(z, "zonedata")));
        builtins.push(predefined("tool0", "tooldata"));
        builtins.push(predefined("wobj0", "wobjdata"));
        Self { declared, builtins }
    }

    /// Names starting with `prefix` (case-insensitive): the program's own
    /// first (procedures and data from every module), then builtins;
    /// shorter names first within each. At most `max`.
    #[must_use]
    pub fn complete(&self, prefix: &str, max: usize) -> Vec<&Symbol> {
        let p = prefix.to_ascii_lowercase();
        if p.is_empty() {
            return Vec::new();
        }
        let matches = |s: &&Symbol| {
            let n = s.name.to_ascii_lowercase();
            n.starts_with(&p) && n != p
        };
        let mut own: Vec<&Symbol> = self.declared.iter().filter(matches).collect();
        own.sort_by_key(|s| (s.name.len(), s.name.to_ascii_lowercase()));
        own.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name) && a.kind == b.kind);
        let mut lib: Vec<&Symbol> = self.builtins.iter().filter(matches).collect();
        lib.sort_by_key(|s| (s.name.len(), s.name.to_ascii_lowercase()));
        own.into_iter().chain(lib).take(max).collect()
    }

    /// Where `name` is declared (the first declaration; RAPID names ignore
    /// case), else the builtin of that name.
    #[must_use]
    pub fn definition(&self, name: &str) -> Option<&Symbol> {
        self.declared
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
            .or_else(|| {
                self.builtins
                    .iter()
                    .find(|s| s.name.eq_ignore_ascii_case(name))
            })
    }

    /// Every declaration in module `index`, in order (the outline).
    pub fn outline(&self, index: usize) -> impl Iterator<Item = &Symbol> {
        self.declared
            .iter()
            .filter(move |s| s.module_index == Some(index))
    }
}

/// The identifier around byte `cursor`: (start, end); the part before the
/// cursor is `text[start..cursor]`.
#[must_use]
pub fn word_at(text: &str, cursor: usize) -> (usize, usize) {
    let cursor = cursor.min(text.len());
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let start = text
        .get(..cursor)
        .and_then(|t| t.char_indices().rev().find(|(_, c)| !is_word(*c)))
        .map_or(0, |(i, c)| i + c.len_utf8());
    let end = text
        .get(cursor..)
        .and_then(|t| t.char_indices().find(|(_, c)| !is_word(*c)))
        .map_or(text.len(), |(i, _)| cursor + i);
    (start, end)
}

/// What to insert for a chosen symbol: an instruction's argument template
/// for the motion and signal instructions the virtual controller runs
/// (their argument lists as the program generator writes them), a call for
/// a procedure, else the name.
#[must_use]
pub fn insertion(symbol: &Symbol) -> String {
    match (&symbol.kind, symbol.name.as_str()) {
        (SymbolKind::Instruction, "MoveL") => "MoveL ToPoint, v100, z10, tool0;".to_owned(),
        (SymbolKind::Instruction, "MoveJ") => "MoveJ ToPoint, v1000, z50, tool0;".to_owned(),
        (SymbolKind::Instruction, "MoveC") => {
            "MoveC CirPoint, ToPoint, v100, z10, tool0;".to_owned()
        }
        (SymbolKind::Instruction, "MoveAbsJ") => {
            "MoveAbsJ ToJointPos, v1000, fine, tool0;".to_owned()
        }
        (SymbolKind::Instruction, "WaitTime") => "WaitTime 1;".to_owned(),
        (SymbolKind::Instruction, "Set") => "Set Signal;".to_owned(),
        (SymbolKind::Instruction, "Reset") => "Reset Signal;".to_owned(),
        (SymbolKind::Instruction, "WaitDI") => "WaitDI Signal, 1;".to_owned(),
        (SymbolKind::Procedure, _) => format!("{};", symbol.name),
        _ => symbol.name.clone(),
    }
}

/// How a span of code is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Highlight {
    /// A reserved word.
    Keyword,
    /// A comment.
    Comment,
    /// A string literal.
    Str,
    /// A number.
    Number,
    /// A builtin instruction, function or data type.
    Builtin,
    /// A name the program declares.
    Declared,
    /// Anything else.
    Plain,
}

/// The spans of `text` and how to colour them, covering it whole.
#[must_use]
pub fn highlight(text: &str, index: &CodeIndex) -> Vec<(std::ops::Range<usize>, Highlight)> {
    let mut out = Vec::new();
    let mut at = 0;
    for t in lexer::lex(text) {
        let (s, e) = (t.span.start, t.span.end);
        if s > at {
            out.push((at..s, Highlight::Plain));
        }
        let h = match t.kind {
            TokenKind::Keyword(_) => Highlight::Keyword,
            TokenKind::Comment => Highlight::Comment,
            TokenKind::String => Highlight::Str,
            TokenKind::Number => Highlight::Number,
            TokenKind::Ident => {
                let name = t.text(text);
                if index
                    .declared
                    .iter()
                    .any(|d| d.name.eq_ignore_ascii_case(name))
                {
                    Highlight::Declared
                } else if index
                    .builtins
                    .iter()
                    .any(|d| d.name.eq_ignore_ascii_case(name))
                {
                    Highlight::Builtin
                } else {
                    Highlight::Plain
                }
            }
            _ => Highlight::Plain,
        };
        out.push((s..e, h));
        at = e;
    }
    if at < text.len() {
        out.push((at..text.len(), Highlight::Plain));
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const MAIN: &str = "MODULE MainModule\n    PERS tooldata tTorch:=[TRUE,[[0,0,300],[1,0,0,0]],[3,[0,0,120],[1,0,0,0],0,0,0]];\n    PROC main()\n        ! Seam_2 is not called here\n        Seam_1;\n    ENDPROC\nENDMODULE\n";
    const SEAMS: &str = "MODULE Seams\n    CONST robtarget pStart:=[[100,100,0],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];\n    LOCAL VAR num nCount:=0;\n    PROC Seam_1()\n        MoveL pStart,v200,fine,tTorch;\n    ENDPROC\n    FUNC num Half(num x)\n        RETURN x/2;\n    ENDFUNC\n    TRAP tStop\n    ENDTRAP\nENDMODULE\n";

    fn index() -> CodeIndex {
        CodeIndex::build(
            &[
                ("MainModule.mod".to_owned(), MAIN),
                ("Seams.mod".to_owned(), SEAMS),
            ],
            &["v100", "v200", "v1000"],
            &["fine", "z10"],
        )
    }

    #[test]
    fn declarations_of_every_module_are_found_with_where_they_are() {
        let ix = index();
        let names: Vec<(&str, &str)> = ix
            .declared
            .iter()
            .map(|s| (s.name.as_str(), s.module.as_deref().unwrap()))
            .collect();
        assert_eq!(
            names,
            [
                ("tTorch", "MainModule.mod"),
                ("main", "MainModule.mod"),
                ("pStart", "Seams.mod"),
                ("nCount", "Seams.mod"),
                ("Seam_1", "Seams.mod"),
                ("Half", "Seams.mod"),
                ("tStop", "Seams.mod"),
            ]
        );
        // The comment's "Seam_2" is not a declaration.
        assert!(ix.definition("Seam_2").is_none());
        let seam = ix.definition("seam_1").unwrap();
        assert_eq!(seam.kind, SymbolKind::Procedure);
        assert_eq!(seam.detail(), "PROC — Seams.mod:4");
        assert_eq!(
            ix.definition("Half").unwrap().kind,
            SymbolKind::Function("num".to_owned())
        );
        assert_eq!(ix.outline(1).count(), 5);
    }

    #[test]
    fn completions_put_the_programs_names_first_then_rapid() {
        let ix = index();
        // Typing "Se" in MainModule offers the procedure from Seams.mod.
        let c = ix.complete("Se", 10);
        assert_eq!(c[0].name, "Seam_1");
        assert_eq!(c[0].module.as_deref(), Some("Seams.mod"));
        assert!(
            c.iter()
                .any(|s| s.kind == SymbolKind::Instruction && s.name == "Set")
        );
        // Builtins from the manual, with their page.
        let m = ix.complete("MoveL", 5);
        assert!(m.iter().any(|s| s.name == "MoveLDO" && s.page.is_some()));
        assert_eq!(ix.complete("v1", 10)[0].name, "v100");
        assert!(ix.complete("", 10).is_empty());
        // A whole word typed is not offered again.
        assert!(ix.complete("pStart", 10).is_empty());
    }

    #[test]
    fn the_word_at_the_cursor_and_what_is_inserted() {
        let text = "  MoveL pSt;";
        assert_eq!(word_at(text, 11), (8, 11));
        assert_eq!(word_at(text, 4), (2, 7));
        assert_eq!(word_at(text, 0), (0, 0));
        let ix = index();
        let movel = ix.definition("MoveL").unwrap();
        assert_eq!(insertion(movel), "MoveL ToPoint, v100, z10, tool0;");
        assert_eq!(insertion(ix.definition("Seam_1").unwrap()), "Seam_1;");
        assert_eq!(insertion(ix.definition("pStart").unwrap()), "pStart");
    }

    #[test]
    fn highlighting_covers_the_text_and_tells_names_apart() {
        let ix = index();
        let spans = highlight(SEAMS, &ix);
        let total: usize = spans.iter().map(|(r, _)| r.len()).sum();
        assert_eq!(total, SEAMS.len());
        let kind_of = |word: &str| {
            let at = SEAMS.find(word).unwrap();
            spans.iter().find(|(r, _)| r.start == at).map(|(_, h)| *h)
        };
        assert_eq!(kind_of("MODULE"), Some(Highlight::Keyword));
        assert_eq!(kind_of("MoveL"), Some(Highlight::Builtin));
        assert_eq!(kind_of("pStart,"), None.or(kind_of("pStart")));
        assert_eq!(kind_of("9E+09"), Some(Highlight::Number));
    }
}
