# SC-M7-03

```
SCENARIO SC-M7-03: A backup's targets are checked against CAD hole centres and snapped onto them
  GIVEN  the synthetic sample backup loaded through the hook (load_station,
         the path the Backup box and drag-drop use), and the STEP plate
         e2e/samples/plasma-plate.step imported from its file and placed so
         its first hole's centre lies 0.8 mm / -0.3 mm beside the pierce
         point pStart
  WHEN   the targets are checked against the CAD holes (the Edit tab's
         "CAD holes" section, AppState::hole_matches) and "Snap 1 near
         target onto its hole centre" is pressed
         (AppState::snap_targets_to_holes)
  THEN   before the snap exactly one target relates to a hole: pStart,
         "near the centre", 0.854 mm away; after it, EntityPose answers
         pStart on the hole centre (< 1e-4 mm), the program still builds,
         and the check says "on the centre"; the exported backup differs
         from the original by one line of Seams.mod — pStart's position in
         its work object ([100.8,99.7,0]), its orientation literal
         untouched — and loads again with pStart on the centre
  TAGS:  M7 backup cad-holes snapping
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m7_03_backup_targets_snap_onto_cad_hole_centres`
(plus `holes` unit tests for the on / near / rim rules and their ranking,
`imported::tests::targets_move_onto_world_points_keeping_their_orientation`
for the one-undo-step edit in a turned work object, and
`state::tests::backup_targets_are_checked_against_cad_holes_and_snap_onto_them`
for hiding a part and putting it on a work object).

The tolerances (on a centre ≤ 0.01 mm; near = in the hole's plane ± 0.5 mm
and inside half its radius; rim = within 0.5 mm of the radius) are
OpenStation's choices, labeled as such in the UI; see `docs/decisions.md`.

Status (2026-12-04): verified locally on Windows (`cargo test -p
openstation-app --test e2e_scenarios`, 7 passed); **[UNVERIFIED] in CI**:
there is no GitHub remote yet (the user deferred it). Whether a controller
accepts the edited backup is A29, as for SC-M7-02.
