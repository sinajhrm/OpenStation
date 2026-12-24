# SC-M2-21 - A station with an IRB 1200 from the robot catalog

**Milestone:** M2 (scope "Robot support begins with built-in descriptions of the ABB IRB 1200 and IRB 4600 families (kinematic structure, joint limits, geometry). If official meshes are unavailable, generate clean approximations and mark them as such."); M3 (scope "Robot descriptions as data (joint frames, limits, max speeds, home position) consumed from `station-model`")
**Automation:** `sc_m2_21_a_station_with_an_irb_1200_from_the_catalog` in `crates/openstation-app/tests/e2e_scenarios.rs`: the engine's `robot.models`, `station.new robot=`, `robot.joints` and `save` commands (what the Command line, scripts, the local API and AI clients run), the `automation_api::AutomationHook` trait (`Probe::EntityList`, `EntityPose`, `JointState`, `load_station`) and the saved file itself.
**Tags:** M2 M3 robots catalog archive

## User goal
Start a station with the robot of the cell, not only the IRB 4600-40/2.55: pick any robot the build carries, see where its numbers come from and that its shape is drawn, not ABB CAD, move it within its own limits, and save and reopen the station with that robot.

## Scenario
```
SCENARIO SC-M2-21: A station with an IRB 1200 from the robot catalog
  GIVEN  a fresh app (no station robot, no user settings touched)
  WHEN   robot.models
  THEN   six rows; the IRB 1200-7/0.7 row names "3HAC046982-001 rev V"
         and "approximate"
  WHEN   station.new name=PickCell robot=irb1200-7-0.7 table=true
  THEN   the entities include IRB1200, IRB1200_link1..6 and Table; the
         robot base is at the world origin; the flange is at
         (433, 0, 791.1) within 1e-9; robot.models marks the
         IRB 1200-7/0.7 row current
  WHEN   robot.joints deg=0,90,-83,0,30,0
  THEN   the wrist centre (82 mm behind the flange along its Z) is at
         X 703 +- 1.5, Z 398 +- 1.5
  WHEN   robot.joints deg=0,140,0,300,0,0
  THEN   the probed axes are 0, 135, 0, 270, 0, 0 (clamped)
  WHEN   save path=<scratch>/PickCell.ostation, then load_station
  THEN   the file's version is archive::V_ROBOT_MODEL, robot.model is
         irb1200-7-0.7, and the reopened robot has the same name and axes
  WHEN   a copy with robot.model irb9999 is opened
  THEN   the open fails with "robot model 'irb9999' is not one this build
         carries" listing the ids, and the open station stays
  TAGS:  M2 M3 robots catalog archive
```

## Expected numbers and where they come from
- **Flange at the zero pose (433, 0, 791.1):** (a1 + d4 + d6, 0, d1 + a2 + a3) with the IRB 1200-7/0.7 link lengths of *Product specification - IRB 1200*, 3HAC046982-001 revision V, p. 23 (drawing xx1300000366): d1 399.1, a1 0, a2 350, a3 42, d4 351, d6 82 (`station_model::robots::IRB1200_7_07`).
- **Pos3 (X 703, Z 398):** the working-range table of the same specification, p. 57, row Pos3 (axis 2 +90, axis 3 -83). The table rounds to 1 mm and the stretched axis-3 angle to 1 degree (exact -83.18), so the model is held to 1.5 mm; the model gives (703.5, 398.0).
- **Clamping at 135 and 270:** the working ranges on p. 56: axis 2 "+135 to -100" for the 7/0.7, axis 4 "+270 to -270".
- **Six rows:** the catalog holds the IRB 1200-7/0.7 and -5/0.9 (PS IRB 1200) and the IRB 4600-60/2.05, -45/2.05, -40/2.55 and -20/2.50 (PS IRB 4600, 3HAC032885-001 revision AK).
- **The file version:** `archive::V_ROBOT_MODEL` (5 when this package is the first format change to land, plan decision D19); the test compares against the constant, never a typed number. A station with the IRB 4600-40/2.55 keeps writing version 3 or 4 and the old model string `IRB4600-40/2.55`.

## What this scenario proves, and what it does not
- It proves, end to end through the engine and the hook, that a catalog robot other than the IRB 4600-40/2.55 can be chosen, stands in the station with its own object names, kinematics and limits, and survives a save and reopen; and that a file naming an unknown robot is refused without losing the open station.
- It does not cover the New station window itself: the window lists the same catalog through `modeling::robot_choices` (unit test `modeling::tests::robot_choices_are_the_catalog`) and calls the same `AppState::new_station`; the window was checked by screenshot, not by an automated test: `--demo-work newlist --smoke-shot` shows the robot list open with the six robots (IRB 1200-7/0.7, IRB 1200-5/0.9, IRB 4600-60/2.05, -45/2.05, -40/2.55 selected, -20/2.50, each with payload and reach) and the approximate-shape line; a station made with an IRB 1200-7/0.7 and a table was reopened and shot beside its table.
- It does not cover backups with another robot (unit tests `imported::tests::backup_robot_line_selects_the_model` and `unknown_robot_line_still_refuses_simulation`; `tests/api_engine.rs::robot_models_lists_the_catalog` checks that a backup naming no catalog robot marks no row current) or a station linked to a backup with another robot (`archive::tests::linked_backup_with_another_robot_adds_a_note`).
- It does not prove the robot's link shapes: they are approximations drawn from the drawings' overall dimensions, not ABB geometry, and are labelled so.
- Axis 4/6 signs, the tool0 frame and the cfx mapping (assumptions A14, A16, A17) and the axis ramps (A25) hold for every catalog robot unverified until a controller settles them.
