# M0 — Foundation & Architecture Gate

**Status:** code complete locally (2026-12-21) — workspace, ADR-001 approved, app shell and smoke test; the window is verified on Windows; CI on three OSes and the macOS/Linux window stay [UNVERIFIED] until a GitHub remote exists (deferred by the user) — see [../roadmap.md](../roadmap.md) · **Depends on:** nothing · **Blocks:** all milestones
**Read with:** [../architecture.md](../architecture.md) · [../conventions.md](../conventions.md) · [../decisions.md](../decisions.md) · [../testing.md](../testing.md)

Goal: a buildable skeleton on all three OSes, green CI, and the one big decision made deliberately rather than by accident.

## Scope

- Cargo workspace with the crate skeletons from [../architecture.md](../architecture.md) — empty but compiling, each with a doc comment stating its contract.
- GitHub Actions matrix CI: build + test + clippy + fmt on `windows-latest`, `macos-latest`, `ubuntu-latest`.
- Documentation: this pack pre-seeds `CLAUDE.md`, `docs/`, and `e2e/`. Your job is to verify the set is in place and keep it alive per [../conventions.md](../conventions.md) — not to rewrite it. Create `CHANGELOG.md` and a minimal `docs/USER_GUIDE.md`.
- **ADR-001 — the UI/3D stack gate.** Before writing any GUI code, present a tradeoff matrix and WAIT for user approval. Candidates, criteria, and the pending entry are in [../decisions.md](../decisions.md). Keep the recommendation to one page or less.
- **Test-automation hook:** the UI-facing interface the app must expose from now on (scriptable station load, 3D operations, program build, simulate, assertions) so CI can drive the real app end-to-end per [../testing.md](../testing.md). Design the trait now, even though the first real consumer lands in M2.

## First-session steps

1. Read [../progress.md](../progress.md) and [../roadmap.md](../roadmap.md); state the session plan (CLAUDE.md rule 1).
2. Create the workspace skeleton and the CI matrix.
3. Verify the pre-seeded docs are present; create CHANGELOG.md and the minimal user guide.
4. Produce ADR-001 and stop for user approval.
5. If approved within the same session: begin [m1-rapid-toolchain.md](m1-rapid-toolchain.md) (lexer/parser skeleton, first ten corpus files, round-trip tests). Close the session per CLAUDE.md rule 8.

## Acceptance

- [ ] `cargo build && cargo test` green on all three OSes in CI. *(workflow written; [UNVERIFIED] — no GitHub remote yet, deferred by user 2026-12-03)*
- [ ] Blank application window opens on all three OSes. *(SC-M0-01 **verified on Windows** 2026-12-03 — window title, smoke run, exit 0; macOS/Linux pending CI, see decisions.md ADR-005 resolution)*
- [x] CHANGELOG.md and docs/USER_GUIDE.md exist; roadmap carries every milestone's status.
- [x] ADR-001 written into [../decisions.md](../decisions.md) — **approved by user 2026-12-03** (egui + wgpu via eframe).
