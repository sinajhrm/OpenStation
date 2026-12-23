# RAPID test corpus

- `valid/`: modules that must lex with **zero** error tokens, parse, check
  and lower with **zero** diagnostics, and round-trip through the formatter.
  Target: ≥ 60 files by M1 close (`docs/milestones/m1-rapid-toolchain.md`).
- `invalid/`: one dedicated negative case per invalid construct. Each names
  the error it was written for in `! expect: <text>` lines, which a
  diagnostic of the first failing stage (parse, check, lower) must contain.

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

Honesty note (`docs/references.md`): these files are written against the
RAPID surface listed in the M1 milestone and standard RAPID syntax; they have
**not** been validated on a real ABB controller yet. When the user supplies
real exported modules, they join `valid/` and outrank these, but only with the
user's permission (they may carry company data). Assumption log:
`docs/decisions.md`.
