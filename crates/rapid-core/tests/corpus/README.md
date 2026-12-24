# RAPID test corpus

- `valid/`: modules that must lex with **zero** error tokens, parse, check
  and lower with **zero** diagnostics, and round-trip through the formatter.
  Target: ≥ 60 files by M1 close (`docs/milestones/m1-rapid-toolchain.md`).
- `invalid/`: one dedicated negative case per invalid construct. Each names
  the error it was written for in `! expect: <text>` lines, which a
  diagnostic of the first failing stage (parse, check, lower) must contain.
- `fuzz/`: inputs the RAPID fuzzer found breaking an invariant, kept as
  regressions once fixed (`fuzz/README.md`). They are neither valid nor
  invalid RAPID and are not read by the tests below.

Every file, valid or invalid, also takes part in two whole-corpus tests:

- **Diagnostics** (`tests/diagnostics.rs`): each diagnostic of every stage
  must point at real text and render with its caret under the right
  character. The rendered diagnostics of the invalid files are pinned in
  `tests/golden/invalid-diagnostics.txt`. After adding or changing an invalid
  file, or changing a message, rewrite the snapshot with
  `OPENSTATION_BLESS=1 cargo test -p rapid-core --test diagnostics`, read the
  diff, and say why in the change.
- **Round-trip** (`tests/format_roundtrip.rs`): a file that lexes clean
  parses to the same syntax tree, with the same parse diagnostics, before and
  after formatting. A file with a *lexical* error (an error token) gets a
  weaker property and must be listed in `LEX_INVALID`
  (`tests/common/mod.rs`); the test fails for a file that is on the wrong
  side of that list.

## Target RobotWare (ADR-009)

A file names the RobotWare releases it is written for in `! target:` lines,
and runs once per line:

- `! target: 6.10.01` (any version `rapid_core::target::Target::parse`
  accepts) checks it against that release;
- `! target: any` checks it for "any RobotWare", the union of the manuals on
  file;
- a file with no `! target:` line is for the union only.

Files for RobotWare 6 must keep comments and strings within ISO 8859-1: an
em dash, for example, is an error there (kernel 3HAC050946-001 rev L §2.1).

## Builtin arguments (RobotWare 6)

Under a RobotWare 6 target up to 6.16.04 the checker holds every call of a
builtin against the parameter list of its Syntax block in the instructions
manual (3HAC050917-001 rev AC); each such message names the page ("syntax p.
N"). Whatever targets a valid file names, `valid_corpus_passes_rw6_builtin_signatures`
(`tests/corpus_parse.rs`) also runs it for RobotWare 6.10.01 and 6.16.04 and
allows no such message. A valid file that fails there is wrong, or the manual
was misread (`crates/rapid-core/tools/README.md`); the test has no list of
exceptions. Files 109 to 116 of `invalid/` hold one slip per rule.

Honesty note (`docs/references.md`): these files are written against the
RAPID surface listed in the M1 milestone and standard RAPID syntax; they have
**not** been validated on a real ABB controller yet. When the user supplies
real exported modules, they join `valid/` and outrank these, but only with the
user's permission (they may carry company data). Assumption log:
`docs/decisions.md`.
