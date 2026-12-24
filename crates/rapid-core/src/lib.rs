//! RAPID language frontend: lexer, parser, semantic checks, formatter.
//!
//! # Contract
//!
//! Industrial-grade handling of ABB RAPID source text:
//!
//! - **Lex / parse** RAPID modules into a lossless syntax tree (comments and
//!   whitespace preserved well enough for round-tripping).
//! - **Check**: semantic diagnostics with precise spans and actionable
//!   messages (see `docs/conventions.md`, error-handling bar).
//! - **Format**: deterministic, idempotent formatting.
//! - **Lower** checked syntax into the language-neutral IR (`program-ir`);
//!   nothing downstream of this crate sees RAPID syntax.
//!
//! RAPID language facts (keywords, grammar, builtin semantics) are verified
//! against the sources in `docs/references.md` — never invented. Unverified
//! behavior is marked `// ASSUMPTION:` in code and logged in
//! `docs/decisions.md`.
//!
//! UI-agnostic: no rendering or windowing dependency may ever appear here.
//!
//! # Status (M1 in progress)
//!
//! The lossless, total, span-carrying lexer is implemented ([`lexer`]), with
//! the corpus under `tests/corpus/`. The parser ([`parser`]) builds a
//! spanned AST ([`ast`]) with error recovery and structured diagnostics
//! ([`diag`]); the semantic checker ([`check`]) adds single-module analysis
//! (scopes, labels, call shapes, CONST rules, trivially-known types); the
//! formatter ([`format`]) pretty-prints deterministically and idempotently
//! while preserving comments and the parse; lowering ([`lower`]) produces the
//! language-neutral IR (`docs/milestones/m1-rapid-toolchain.md`).
//!
//! Each stage also takes a target RobotWare ([`target`], ADR-009):
//! [`parser::parse_module_for`], [`check::check_module_for`] and
//! [`format::format_source_for`] apply that release's reserved words,
//! language rules, builtins and options. The plain functions check for "any
//! RobotWare", the union of the manuals on file.

pub mod ast;
pub mod check;
pub mod diag;
pub mod format;
pub mod lexer;
pub mod lower;
pub mod parser;
mod stack;
pub mod target;
pub mod task;

/// This crate's version as compiled into the binary.
#[must_use]
pub fn crate_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_nonempty() {
        assert!(!super::crate_version().is_empty());
    }
}
