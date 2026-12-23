# SC-M7-04

```
SCENARIO SC-M7-04: A backup target's robot configuration is chosen and written back
  GIVEN  the synthetic sample backup loaded through the hook (load_station),
         and its target pEdge — reached by MoveL from pStart, programmed
         [0,0,0,0], a configuration the robot cannot take there (the
         reach check says "other arm configuration")
  WHEN   the Edit tab lists pEdge's configurations
         (ImportedCell::conf_options, seeded from the robot's joints),
         "Show" is pressed on the one the MoveL from pStart arrives in (the
         robot's joints are set to it), and "Use" is pressed on it
         (ImportedCell::set_target_conf)
  THEN   before the choice no option is the programmed one and the MoveL
         arrives in a definite one; after "Show", JointState answers that
         option's joints; after "Use", the reach check says "programmed
         configuration", the MoveL arrives in the programmed configuration,
         the program builds and main runs; the written backup differs from
         the original by one line of Seams.mod — pEdge's robconf, with its
         position and orientation literals untouched — and the change
         report names the configuration change
  TAGS:  M7 backup configuration confdata
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m7_04_a_targets_configuration_is_chosen_and_written_back`
(plus `imported::tests::configurations_at_a_target_are_listed_and_one_is_written_back`
for every option reaching the target within limits, the MoveC and MoveJ
cases, the whole-turn variants of axes 4 and 6, undo, and refusals; and
`kine::ik::tests::quadrants_match_manual_examples` for quadrant numbers at
a boundary).

What "arrives in" means: the move into the target is followed in small
steps (5 mm / 2°) with the executor's own interpolation (`kine::path`),
keeping the inverse-kinematics branch nearest to the previous step — how a
robot on a linear move keeps its configuration. Configuration values come
from OpenStation's robot model (assumptions A17 for the `cfx` mapping and
A32 for the base frame; see `docs/decisions.md`).

Status (2026-12-04): verified locally on Windows (`cargo test -p
openstation-app --test e2e_scenarios`, 9 passed); the Edit tab section is
screenshot-verified; the Show/Use clicks themselves are driven through the
same calls the buttons make. **[UNVERIFIED] in CI**: there is no GitHub
remote yet (the user deferred it). Whether a controller accepts the edited
backup is A29, as for SC-M7-02.
