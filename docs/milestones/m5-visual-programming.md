# M5 — Visual Programming & Bidirectional Sync

**Status:** vertical slice done (2026-12-04, extended since) — Program panel and RAPID tab, programs of several paths, paths from part edges, calls, drag and drop, reach check, code to station (acceptance 1 ticked); open: round-trip over the M1 corpus, the north-star program built visually, text-to-rows sync — see [../roadmap.md](../roadmap.md) · **Depends on:** M2, M4 · **Blocks:** none (parallel with M6/M7 possible with user approval)
**Read with:** [../north-star.md](../north-star.md) · [../testing.md](../testing.md) · [../glossary.md](../glossary.md)

Goal: program the robot the way the user asked — visually, from the 3D scene.

## Scope

- Click in 3D → create a `robtarget` (auto-named, stored in a generated RAPID module); drag or gizmo to edit; targets listed and renamable.
- Select targets → "create path": generates the `MoveL`/`MoveJ` sequence with per-move property editing (speed, zone, tool, wobj) in a property grid.
- **Bidirectional sync, strict:** editing RAPID text updates the 3D path; editing the 3D path updates the text. Conflicts resolve only through an explicit source-of-truth prompt — never a silent overwrite.
- **Round-trip guarantee:** text → 3D → text is AST-identical after normalization (golden-tested).
- Program browser (tasks / modules / routines); instruction palette with parameter forms generated from instruction signatures in `rapid-core`.

## Acceptance

- [x] E2E: create four targets on a fixture, build a path, sync to RAPID, change one speed in the text editor, verify the 3D path and property grid reflect it. — SC-M5-02, passes on Windows (local, 2026-12-09); conflicts ask which side wins (Synchronize to RAPID over hand edits, To station over station changes).
- [ ] Round-trip guarantee holds on the full M1 corpus of paths.
- [ ] The north-star demo's program ([../north-star.md](../north-star.md)) can be built entirely visually and is AST-equivalent to its hand-written original.
