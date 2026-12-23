# SC-M7-05

```
SCENARIO SC-M7-05: A routine is auto-configured in one step
  GIVEN  the synthetic sample backup loaded through the hook (load_station),
         and its routine Seam_1 — an approach computed by Offs, then
         MoveL/MoveC through pStart and pEdge, both programmed [0,0,0,0]
  WHEN   Auto-configure previews the routine (ImportedCell::auto_configure,
         seeded from the robot's joints), then "Select all" and "Write 2
         configuration(s)" are pressed (ImportedCell::set_target_confs)
  THEN   the preview follows 5 MoveL/MoveC, 4 of them to declared targets, 2
         arriving as written; pStart and pEdge arrive in another axis-1
         quadrant, which the model cannot replace with the written one, so
         neither is pre-selected and neither is blocked; pEdge's proposal is
         what the configuration chooser says the MoveL arrives in; after the
         write the change list names both targets, a new preview proposes
         nothing (4 arrive as written), the program builds and main runs;
         the written backup differs from the original in two lines of
         Seams.mod, each only in its robconf; one undo takes both back
  TAGS:  M7 backup configuration confdata auto-configure
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m7_05_a_routine_is_auto_configured_in_one_step`
(plus `imported::tests::auto_configure_proposes_the_arrivals_and_writes_them_in_one_step`
for the proposal against the chooser, the row classes and the batch write).

How the walk works: the routine's moves are taken in written order from the
robot's pose. A MoveJ puts the robot in its programmed configuration (or
the closest, A31). A MoveL or MoveC is followed from the previous point in
5 mm / 2° steps (as in SC-M7-04). A MoveAbsJ, or a destination or tool
known only while the program runs, restarts the walk. Branches and loops
are not followed. Which rows are pre-selected is OpenStation's choice, not
an ABB rule (see `docs/decisions.md`, "Auto-configure a routine").

UI: Tools ▸ Auto-configure routine (Ctrl+K), or the "Auto-configure
<routine>" section under the routine's Shift block in the Properties tab.
Screenshot-verified on the sample cell with
`--sample-cell --select pEdge --auto-conf --smoke-shot <png>`.

Status (2026-12-05): verified locally on Windows (`cargo test -p
openstation-app --test e2e_scenarios`, 11 passed). **[UNVERIFIED] in CI**:
there is no GitHub remote yet (the user deferred it). Whether a controller
accepts the edited backup is A29, as for SC-M7-02.
