# Conventions

**Read when:** writing or reviewing any code, adding a dependency, writing a commit, or ending a session.
**Related:** [architecture.md](architecture.md) · [testing.md](testing.md) · [decisions.md](decisions.md)

## Code style

- `cargo fmt` with the default config — no per-crate overrides.
- `cargo clippy --workspace --all-targets -- -D warnings` is part of Definition of Done, not an aspiration.
- No `unwrap()` / `expect()` / `panic!()` on any user-triggerable path. Panics are bugs, full stop.

## Error handling

- `thiserror` in library crates; `anyhow` only at the application boundary.
- Errors are actionable and specific. Target: `wobj 'fixture1' references no geometry — attach a reference or mark it free` — never a raw dump of internals.
- `Result` on every fallible public API. Fallible private helpers too, unless the invariant is locally provable (then a comment saying so).

## Logging and observability

- The `log` facade for logging, with OpenStation's own logger in the app (`openstation_app::diag::log`: one redacted file per run, user-controllable levels; decision D17). Library crates log nothing: they return errors and the app logs them. Never `println!`/`eprintln!` in library crates.
- A diagnostics-bundle export (log tail + station summary + versions) exists for support (see [quality.md](quality.md)).

## `unsafe`

- No `unsafe` without a `// SAFETY:` comment and a test that exercises the unsafe path.

## Dependencies

- Allowed licenses only: MIT / Apache-2.0 / BSD / ISC / Zlib.
- The rule behind the list (user, 2026-12-23): everything used to create OpenStation is free for commercial use or written by the project. That covers linked code, embedded data and fonts, and the tools and libraries the build needs. An exception is recorded in [decisions.md](decisions.md) with the licence text read; the recorded ones are the UI library's fonts and Unicode data (OFL-1.1, Ubuntu Font Licence 1.0, Unicode-3.0) and `libfuzzer-sys` (NCSA) for CI-only fuzzing.
- The licence list and every exception live in `packaging/licence-policy.txt`; `cargo test -p openstation-app --test licence_rule` checks every crate of the Windows, Linux and macOS builds against it and runs in CI. A new dependency whose licence is outside the list fails that test. A row is added to the policy only after the owner's decision is written in [decisions.md](decisions.md), and the row names that decision.
- Every non-trivial new dependency gets a one-line justification in [decisions.md](decisions.md).
- Heavyweight or exotic dependencies: ask the user first (CLAUDE.md rule 6).

## Commits

- One logical change per commit; message format `M<milestone>: <what>`.
- Never commit code that does not compile.

## Internationalization

- UI text externalized (i18n-ready) from M2 onward. No hard-coded user-facing strings in the UI crate.

## Documentation duties (part of Definition of Done, not optional)

- `docs/progress.md` — session summary at every session end (done / stubbed / `[UNVERIFIED]` / next + verified how-to-run paragraph).
- `docs/decisions.md` — an ADR for every architecture or dependency decision; `// ASSUMPTION:` items from code are logged here too.
- `docs/roadmap.md` — tick acceptance checkboxes and update the status column as milestones complete; also update the Current status line in [../CLAUDE.md](../CLAUDE.md).
- CHANGELOG entry per user-visible change.
- `docs/USER_GUIDE.md` grows with every user-facing feature.
