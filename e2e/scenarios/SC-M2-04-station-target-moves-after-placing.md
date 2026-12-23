# SC-M2-04

```
SCENARIO SC-M2-04: A placed station target moves and the program follows
  GIVEN  the demo station and its program (MoveJ Target_10, MoveL
         Target_20, MoveC Target_30 to Target_40), simulated once
  WHEN   Target_20 is moved 20 mm along world X (the jog panel's target
         editor: Apply, or Nudge +X; StationOp::SetEntityPose on the
         target's name, which calls Station::set_target_world_pose)
  THEN   EntityPose answers the new position; the generated RAPID differs
         in Target_20's robtarget declaration only (the other three are
         unchanged); the program builds; and a run from the same start
         differs from the first one
  TAGS:  M2 station targets editing
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m2_04_a_placed_station_target_moves_and_the_program_follows`
(plus `station_model::scene::tests::targets_resolve_through_their_work_object`
for a moved target staying in its work object, and
`hook::tests::a_station_target_moves_through_the_hook_and_keeps_its_work_object`).

The programmed path the viewport now draws before any simulation (MoveJ
grey, MoveL cyan, MoveC violet along the executor's arc) is
screenshot-verified only.

Status (2026-12-04): verified locally on Windows (`cargo test -p
openstation-app --test e2e_scenarios`, 9 passed). **[UNVERIFIED] in CI**:
there is no GitHub remote yet (the user deferred it).
