# SC-M2-11 — Multi-edge single path, per-edge hook instructions, polished tree & dockable windows

**Milestone:** M2 / M5 / M7-slice
**Automation:** `sc_m2_11_multi_edge_per_edge_leads_instructions_and_docking` in `crates/openstation-app/tests/e2e_scenarios.rs` + unit tests in `edgepath.rs` & `ui/dock.rs` + smoke screenshots (`--demo-work edges`, `--demo-work calls --demo-menu dragcall`, `--sample-cell`, `--ribbon view`).

## User goal
Select multiple straight and/or circular edges to generate ONE single path where every edge keeps its own lead-in/out, approach/depart, speeds/zones, and optional procedure calls or RAPID instructions from other modules injected before/after approach, lead-in, lead-out, or depart; work inside a tidy icon-driven tree view with fixed user-controlled dock widths (no drift on main-window resize) and dockable/undockable sections that pop out into independent OS windows.

## Scenario
1. Pick a straight box edge (Line lead-in/out, `v100`, `BeforeLeadIn` + `AfterLeadOut` instructions) and a circular cylinder rim (Arc lead-in/out, `v200`, `AfterApproach` + `AfterDepart` instructions) into a single station path (`create_multi_edge_path`).
2. Verify one `ProgramPath` is created containing all moves, distinct speeds/leads per edge, all 4 hook instructions in exact execution order, clean M1 RAPID build, `.ostation` save/load round-trip, and single-step undo.
3. With a controller backup open, pick two edges and attach cross-module procedure calls (`GoHome;` from another module) before approach and after depart (`create_multi_edge_path_in_backup`).
4. Verify one backup procedure is added, links cleanly across modules with 0 build errors, and exports cleanly.
5. Visually verify the multi-edge UI (`--demo-work edges`), polished station & backup trees with icons/guides/right-aligned badges (`--demo-work calls --demo-menu dragcall`, `--sample-cell`), and View ribbon with `Reset layout` and dock headers (`--ribbon view`).
