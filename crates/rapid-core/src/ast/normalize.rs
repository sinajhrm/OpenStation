//! Span normalization: compare two syntax trees by structure alone.
//!
//! Every AST node carries the byte [`Span`] of the text it came from, so two
//! parses of the same program laid out differently are never equal as they
//! stand. [`strip_spans`] zeroes every span and touches nothing else; after
//! it, `==` on two [`Module`]s answers "is this the same program text, token
//! for token, apart from layout?".
//!
//! What compares equal afterwards: indentation, blank lines, line breaks,
//! comments, the letter case of reserved words, and the comma before an
//! optional argument (`v1000 \V:=1200` and `v1000, \V:=1200` are the same
//! argument list, kernel §3.11). What stays different, because the tree
//! records it: every name as spelled (identifiers keep their letter case),
//! number and string values, parentheses (`Expr::Paren`), the compact form
//! of IF, and the recovered `Error` nodes of a broken file.
//!
//! **Spans only.** The formatter round-trip tests, the fuzzer's oracle and
//! the visual-programming comparisons (M5) all rely on this exact
//! normalization. Widening it (folding identifier case, dropping
//! parentheses, …) changes what those comparisons prove and needs an entry
//! in `docs/decisions.md`.
//!
//! **Depth.** The walk is recursive, like the checker and lowering, and
//! runs on the caller's stack: its depth follows the tree's. The parser
//! bounds that depth for delimiters, block statements and runs of prefix
//! operators ([`crate::parser::MAX_NESTING_DEPTH`]), but **not for chains**:
//! `a + a + a + …` nests one level per operator, and so does a chain of
//! `.name` or `{i}` (a test below pins this). A caller that takes hostile
//! input, such as a fuzzer's oracle, must bound such chains itself or run
//! on a stack sized for them; comparing and dropping the tree recurse the
//! same way, so a walk without recursion here would not lift that duty.

use super::{
    AliasDecl, Arg, DataDecl, Decl, Expr, Ident, Module, Param, ParamGroup, RecordDecl,
    RoutineDecl, RoutineKind, Stmt, TestCase,
};
use crate::diag::Severity;
use crate::lexer::Span;
use crate::parser::{parse_module, parse_module_for};
use crate::target::Target;

/// Zero every span: two modules that differ only in layout, comments,
/// keyword case and optional commas compare equal afterwards.
///
/// Every [`Span`] in the tree becomes `0..0`, the spans of recovered
/// `Error` nodes included; no other field changes (see the module docs for
/// what that leaves comparable).
pub fn strip_spans(module: &mut Module) {
    // Each pattern below names every field of its node, so adding a field
    // to the AST stops this file from compiling until the new field is
    // either stripped or deliberately left alone.
    let Module {
        name,
        attributes,
        decls,
        span,
    } = module;
    ident(name);
    for attribute in attributes {
        ident(attribute);
    }
    for d in decls {
        decl(d);
    }
    zero(span);
}

/// Parse `text` for `target` (None: the union) and strip spans; None when the
/// parse gives no module or any error-severity diagnostic.
///
/// Warnings do not refuse the text: under a target, a rule the manuals on
/// file cannot settle is reported as a warning, and such a program is still
/// one whose tree can be compared.
#[must_use]
pub fn normalized(text: &str, target: Option<&Target>) -> Option<Module> {
    let outcome = match target {
        Some(t) => parse_module_for(text, t),
        None => parse_module(text),
    };
    if outcome
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Error)
    {
        return None;
    }
    let mut module = outcome.module?;
    strip_spans(&mut module);
    Some(module)
}

fn zero(span: &mut Span) {
    span.start = 0;
    span.end = 0;
}

fn ident(id: &mut Ident) {
    let Ident { text: _, span } = id;
    zero(span);
}

fn exprs(list: &mut [Expr]) {
    for e in list {
        expr(e);
    }
}

fn stmts(list: &mut [Stmt]) {
    for s in list {
        stmt(s);
    }
}

fn decl(d: &mut Decl) {
    match d {
        Decl::Data(data) => data_decl(data),
        Decl::Routine(routine) => routine_decl(routine),
        Decl::Record(RecordDecl {
            local: _,
            name,
            components,
            span,
        }) => {
            ident(name);
            for (ty, component, component_span) in components {
                ident(ty);
                ident(component);
                zero(component_span);
            }
            zero(span);
        }
        Decl::Alias(AliasDecl {
            local: _,
            base,
            name,
            span,
        }) => {
            ident(base);
            ident(name);
            zero(span);
        }
        Decl::Error(span) => zero(span),
    }
}

fn data_decl(data: &mut DataDecl) {
    let DataDecl {
        local: _,
        task: _,
        kind: _,
        ty,
        name,
        dims,
        init,
        span,
    } = data;
    ident(ty);
    ident(name);
    exprs(dims);
    if let Some(e) = init {
        expr(e);
    }
    zero(span);
}

fn routine_decl(routine: &mut RoutineDecl) {
    let RoutineDecl {
        local: _,
        kind,
        name,
        params,
        locals,
        body,
        backward,
        error,
        undo,
        span,
    } = routine;
    match kind {
        RoutineKind::Func { ret } => ident(ret),
        RoutineKind::Proc | RoutineKind::Trap => {}
    }
    ident(name);
    for group in params {
        match group {
            ParamGroup::Required(p) => param(p),
            ParamGroup::Optional(alternatives) => {
                for p in alternatives {
                    param(p);
                }
            }
        }
    }
    for local in locals {
        data_decl(local);
    }
    stmts(body);
    if let Some(section) = backward {
        stmts(section);
    }
    if let Some((numbers, section)) = error {
        exprs(numbers);
        stmts(section);
    }
    if let Some(section) = undo {
        stmts(section);
    }
    zero(span);
}

fn param(p: &mut Param) {
    let Param {
        mode: _,
        ty,
        name,
        dims: _,
        span,
    } = p;
    ident(ty);
    ident(name);
    zero(span);
}

fn stmt(s: &mut Stmt) {
    match s {
        Stmt::Assign {
            target,
            value,
            span,
        } => {
            expr(target);
            expr(value);
            zero(span);
        }
        Stmt::Call { name, args, span } => {
            ident(name);
            for a in args {
                arg(a);
            }
            zero(span);
        }
        Stmt::If {
            arms,
            else_body,
            compact: _,
            span,
        } => {
            for (cond, body) in arms {
                expr(cond);
                stmts(body);
            }
            if let Some(body) = else_body {
                stmts(body);
            }
            zero(span);
        }
        Stmt::While { cond, body, span } => {
            expr(cond);
            stmts(body);
            zero(span);
        }
        Stmt::For {
            var,
            from,
            to,
            step,
            body,
            span,
        } => {
            ident(var);
            expr(from);
            expr(to);
            if let Some(e) = step {
                expr(e);
            }
            stmts(body);
            zero(span);
        }
        Stmt::Test {
            subject,
            cases,
            default,
            span,
        } => {
            expr(subject);
            for case in cases {
                let TestCase { values, body, span } = case;
                exprs(values);
                stmts(body);
                zero(span);
            }
            if let Some(body) = default {
                stmts(body);
            }
            zero(span);
        }
        Stmt::Goto { label, span } => {
            ident(label);
            zero(span);
        }
        Stmt::Label { name, span } => {
            ident(name);
            zero(span);
        }
        Stmt::Return { value, span } => {
            if let Some(e) = value {
                expr(e);
            }
            zero(span);
        }
        Stmt::Raise { error, span } => {
            if let Some(e) = error {
                expr(e);
            }
            zero(span);
        }
        Stmt::Connect {
            interrupt,
            trap,
            span,
        } => {
            expr(interrupt);
            ident(trap);
            zero(span);
        }
        Stmt::Break { span }
        | Stmt::Continue { span }
        | Stmt::Retry { span }
        | Stmt::TryNext { span }
        | Stmt::Exit { span }
        | Stmt::Error { span } => zero(span),
    }
}

fn arg(a: &mut Arg) {
    match a {
        Arg::Positional(e) => expr(e),
        Arg::Named { name, value, span } => {
            ident(name);
            expr(value);
            zero(span);
        }
        Arg::Switch { name, value, span } => {
            ident(name);
            if let Some(e) = value {
                expr(e);
            }
            zero(span);
        }
        Arg::Conditional { name, param, span } => {
            ident(name);
            expr(param);
            zero(span);
        }
    }
}

fn expr(e: &mut Expr) {
    match e {
        Expr::Num { value: _, span }
        | Expr::Str { value: _, span }
        | Expr::Bool { value: _, span }
        | Expr::Error { span } => zero(span),
        Expr::Ref(id) => ident(id),
        Expr::Call { name, args, span } => {
            ident(name);
            for a in args {
                arg(a);
            }
            zero(span);
        }
        Expr::Index {
            base,
            indices,
            span,
        } => {
            expr(base);
            exprs(indices);
            zero(span);
        }
        Expr::Field { base, name, span } => {
            expr(base);
            ident(name);
            zero(span);
        }
        Expr::Unary {
            op: _,
            operand,
            span,
        } => {
            expr(operand);
            zero(span);
        }
        Expr::Binary {
            op: _,
            lhs,
            rhs,
            span,
        } => {
            expr(lhs);
            expr(rhs);
            zero(span);
        }
        Expr::Aggregate { items, span } => {
            exprs(items);
            zero(span);
        }
        Expr::Paren { inner, span } => {
            expr(inner);
            zero(span);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    // That no span is left behind (every node kind, recovered `Error`
    // nodes, every corpus tree) is tested in `tests/normalize.rs`, which
    // shares the reader of the trees' `Debug` text with the other
    // integration tests.
    use super::*;
    use crate::parser::MAX_NESTING_DEPTH;

    fn parsed(text: &str) -> Module {
        let outcome = parse_module(text);
        assert!(
            outcome.diagnostics.is_empty(),
            "the test text must parse clean: {:?}",
            outcome.diagnostics
        );
        outcome.module.expect("a module")
    }

    /// One statement in a PROC, normalized.
    fn body(statement: &str) -> Module {
        normalized(
            &format!("MODULE m\nPROC p()\n{statement}\nENDPROC\nENDMODULE\n"),
            None,
        )
        .unwrap_or_else(|| panic!("'{statement}' must parse clean"))
    }

    const TIGHT: &str = "MODULE m\n\
        VAR num n := 1;\n\
        PROC p()\n\
        IF n = 1 THEN\n\
        MoveL p10, v1000 \\V:=1200, z50, tool0;\n\
        ENDIF\n\
        ENDPROC\n\
        ENDMODULE\n";

    /// The same tokens as [`TIGHT`] with other indentation, blank lines,
    /// comments, lower-case reserved words, a joined line, and the optional
    /// comma before `\V`.
    const LOOSE: &str = "! a header comment\n\
        module m\n\n\n\
        \tvar num n:=1;   ! trailing comment\n\
        proc p()\n\
        \t\tif n=1 then MoveL p10,v1000,\\V:=1200,z50,\n\
        \t\t\ttool0;\n\
        ! a comment between statements\n\
        endif\n\
        endproc\n\
        endmodule\n";

    #[test]
    fn strip_spans_ignores_layout_comments_and_keyword_case() {
        let mut tight = parsed(TIGHT);
        let mut loose = parsed(LOOSE);
        assert_ne!(tight, loose, "spans differ before stripping");
        strip_spans(&mut tight);
        strip_spans(&mut loose);
        assert_eq!(tight, loose);
    }

    #[test]
    fn strip_spans_keeps_number_values_and_parens() {
        assert_ne!(body("x := 1;"), body("x := 2;"));
        assert_ne!(body("x := (a + b);"), body("x := a + b;"));
        // What the tree records stays: names as spelled, string values, the
        // compact form of IF.
        assert_ne!(body("x := abc;"), body("x := ABC;"));
        assert_ne!(body("s := \"a\";"), body("s := \"b\";"));
        assert_ne!(body("IF a b := 1;"), body("IF a THEN\nb := 1;\nENDIF"));
        // And the comparison is not trivially unequal.
        assert_eq!(body("x := (a + b);"), body("x:=( a+b ) ;"));
    }

    #[test]
    fn normalized_is_none_on_a_parse_error() {
        let good = "MODULE m\nPROC p()\nx := 1;\nENDPROC\nENDMODULE\n";
        assert!(normalized(good, None).is_some());
        // A recovered tree exists for this text, and it is still refused.
        let broken = "MODULE m\nPROC p()\nx ?= 1;\nENDPROC\nENDMODULE\n";
        assert!(parse_module(broken).module.is_some());
        assert_eq!(normalized(broken, None), None);
        // No module shape at all.
        assert_eq!(normalized("", None), None);
        // A lexical error alone refuses the text too.
        let bad_token = "MODULE m\nPROC p()\nx := 0x;\nENDPROC\nENDMODULE\n";
        assert_eq!(normalized(bad_token, None), None);
    }

    #[test]
    fn normalized_parses_for_the_target_it_is_given() {
        // `continue` is a name in RobotWare 6 and a reserved word in
        // RobotWare 8 (and so in the union).
        let text = "MODULE m\nVAR bool continue := FALSE;\nENDMODULE\n";
        let rw6 = Target::parse("6.10.01").unwrap();
        assert!(normalized(text, Some(&rw6)).is_some());
        assert_eq!(normalized(text, None), None);
    }

    /// How deep the expression assigned in the first statement of the first
    /// routine nests, counted with a work list (no recursion).
    fn assigned_depth(module: &Module) -> usize {
        let root = module
            .decls
            .iter()
            .find_map(|d| match d {
                Decl::Routine(routine) => match routine.body.first() {
                    Some(Stmt::Assign { value, .. }) => Some(value),
                    _ => None,
                },
                _ => None,
            })
            .expect("an assignment in the test module");
        let mut deepest = 0;
        let mut work = vec![(root, 1usize)];
        while let Some((e, depth)) = work.pop() {
            deepest = deepest.max(depth);
            match e {
                Expr::Binary { lhs, rhs, .. } => {
                    work.push((lhs, depth + 1));
                    work.push((rhs, depth + 1));
                }
                Expr::Unary { operand, .. } => work.push((operand, depth + 1)),
                Expr::Index { base, .. } | Expr::Field { base, .. } => {
                    work.push((base, depth + 1));
                }
                _ => {}
            }
        }
        deepest
    }

    /// The module docs' note on depth, pinned: the parser's nesting guard
    /// does not bound a chain, so a chain longer than the guard's limit
    /// parses clean into a tree deeper than that limit. (If the guard ever
    /// learns to bound chains, this test fails: reword the module docs then.)
    /// At this length the walk and the comparison are well within a test
    /// thread's stack.
    #[test]
    fn chains_nest_deeper_than_the_parsers_nesting_guard() {
        let links = MAX_NESTING_DEPTH + 8;
        for (what, chain) in [
            ("binary operators", format!("a{}", " + a".repeat(links))),
            ("record components", format!("a{}", ".b".repeat(links))),
            ("array elements", format!("a{}", "{1}".repeat(links))),
        ] {
            let text = format!("MODULE m\nPROC p()\nx := {chain};\nENDPROC\nENDMODULE\n");
            let mut module = parsed(&text);
            let depth = assigned_depth(&module);
            assert!(
                depth > MAX_NESTING_DEPTH,
                "a chain of {links} {what} nests only {depth} deep"
            );
            strip_spans(&mut module);
            assert_eq!(Some(module), normalized(&text.replace(' ', "  "), None));
        }
    }
}
