# M1 — RAPID Toolchain (frontend to `program-ir`)

**Status:** done locally (2026-12-21) — lexer, parser, checker, formatter, IR lowering (ADR-006/008), target RobotWare checks (ADR-009 phase 1); a real RW 6.10 program passes cleanly. The roadmap counts the corpus and round-trip boxes as met locally; they are ticked here only after a re-run with quoted output. The CI benchmark and the 60 s fuzz run wait for CI — see [../roadmap.md](../roadmap.md) · **Depends on:** M0 · **Blocks:** M4, M5
**Read with:** [../architecture.md](../architecture.md) · [../references.md](../references.md) · [../testing.md](../testing.md) · [../conventions.md](../conventions.md)

Goal: the language layer everything else stands on.

## Scope

- **Parser** (choose `winnow` or `chumsky`; justify in [../decisions.md](../decisions.md)): full-fidelity AST with spans (file:line:col) on every node.
- **RAPID surface to cover** — verify every signature against the official RAPID reference BEFORE implementing ([../references.md](../references.md)):
  - Declarations: `MODULE`, `PROC`, `FUNC`, `TRAP`; `RECORD` types including `tooldata`, `wobjdata`, `zonedata`, `loaddata`, `robtarget`, `jointtarget`, `num`, `bool`, `string`, `pos`, `orient`, `pose`; `VAR` / `PERS` / `CONST`.
  - Motion: `MoveJ`, `MoveL`, `MoveC`, `MoveAbsJ` with all standard switch arguments (`\Conc`, `\ID`, `\V`, `\T`, `\Z`, `\WObj`, `\TLoad`); `ConfJ`, `ConfL`, `SingArea`, `AccSet`, `SpeedLimAxis`, `Stop`, `StopMove`, `StartMove`.
  - Expressions & control flow: arithmetic and logical expressions; `IF`/`ELSEIF`/`ELSE`; `WHILE`; `FOR`; `TEST`/`CASE`/`DEFAULT`; `GOTO`/`Label`; procedure calls with arguments; `Return`; `Exit`; `WaitTime`.
  - I/O: signal declarations; `Set`, `Reset`, `WaitDI`, `WaitDO`, `InvertDO`.
  - Interrupts: `CONNECT`, `ISignalDI`, `ISignalAI`, `ITimer`; `TRAP` bodies and their activation semantics.
  - Error recovery: `ERROR` handlers; `RETRY`; `RAISE`; `ERRNO` access.
  - Builtins: `Abs`, `Round`, `Trunc`, `Sin`, `Cos`, `ATan`; string functions; `Offs`, `RelTool`, `EulerZYX`; pose arithmetic.
  - Record the exact supported subset after verification in [../decisions.md](../decisions.md); anything outside it produces a clear "not yet supported" diagnostic — never a silent misparse.
- **Semantic checker:** typed symbol table; undeclared / duplicate identifiers; type and arity mismatches; constant folding for `CONST`; diagnostics as structured errors carrying spans, rendered as `file:line:col: message` with a caret snippet.
- **Formatter:** idempotent pretty-printer; `parse → format → parse` must yield an identical AST (golden-tested).
- **Test corpus:** `rapid-core/tests/corpus/` with at least 60 files — valid programs (including real exported modules when the user supplies them) plus one dedicated negative case per unsupported/invalid construct. Add `cargo-fuzz` targets for lexer and parser (no panics on arbitrary input; run 60 s in nightly CI).

## Acceptance

- [ ] Entire corpus passes; every diagnostic carries a span and caret snippet.
- [ ] Round-trip property test (text → AST → text → AST) green over the whole corpus.
- [ ] `criterion` benchmark: parse a 5,000-line module in under 100 ms on CI hardware (budget from [../quality.md](../quality.md)).
- [ ] Fuzz targets run clean for 60 s.
