# M1 — RAPID Toolchain (frontend to `program-ir`)

**Status:** done locally (2026-12-21) — lexer, parser, checker, formatter, IR lowering (ADR-006/008), target RobotWare checks (ADR-009 phase 1); a real RW 6.10 program passes cleanly. 2026-12-23: the corpus and caret box is ticked (M1-a1); the round-trip box is met under a stated reading and waits for the user's OK; builtin arguments are checked against the RobotWare 6 instructions manual for targets up to 6.16.04 (M1-a4). The CI benchmark and the 60 s fuzz run wait for CI — see [../roadmap.md](../roadmap.md) · **Depends on:** M0 · **Blocks:** M4, M5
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

- [x] Entire corpus passes; every diagnostic carries a span and caret snippet. — *2026-12-23 (M1-a1): `valid_corpus_parses_clean` and `invalid_corpus_reports_diagnostics` (the corpus passes), `every_diagnostic_has_a_span_and_caret` (every stage: span inside the text on character boundaries, no internal-error message, header, source line and caret line in the documented form, caret column and width checked) and `invalid_corpus_diagnostics_match_snapshot` (`tests/golden/invalid-diagnostics.txt`); pass in the integration run of 2026-12-23 (1113 tests, 0 failed), Windows; CI pending.*
- [x] Round-trip property test (text → AST → text → AST) green over the whole corpus. — *2026-12-23 (M1-a1): ticked on the reading below, which the user left to the project's judgment (decisions.md, "User decisions on the plan"); passes in the integration run of 2026-12-23 (1113 tests, 0 failed), Windows; CI pending. The reading: every corpus file that lexes clean round-trips to an identical AST (recovered trees included) with the same parse diagnostics, except the RobotWare 8 one-PERS-per-line rule that formatting fixes, while the six files with a lexical error keep an error and format to a fixpoint (`whole_corpus_round_trips`; decisions.md, wave 1, M1-a1, decision 2).*
- [x] `criterion` benchmark: parse a 5,000-line module in under 100 ms on CI hardware (budget from [../quality.md](../quality.md)). — *2026-12-23 (M1-a5): `parse_budget` and the 20 % `bench_gate` are built and the CI job `bench` runs them. Its first CI run (run 51480583233, `ubuntu-latest`, commit b011917) printed, from criterion, `parse/module_5023_lines time: [17.031 ms 17.264 ms 17.793 ms]`; from the budget check, `parse_budget: lines=5023 median=19.22ms min=18.67ms max=26.47ms budget=100ms`; and from the gate against the commit before, `bench_gate: parse/module_5023_lines mean=+1.01% lower_bound=-0.99% confidence=95% limit=+20% result=ok`. On the development PC, in the package's own run, `median=22.00ms`.*
- [ ] Fuzz targets run clean for 60 s. — *2026-12-23 (M1-a2a): the generic engine is the dev-only crate `fuzzkit` (ADR-014). Open: the RAPID fuzzer and its 60 s run (M1-a2b) and the nightly CI jobs (M1-a3).*
