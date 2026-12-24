# SC-M7-22 — The robot base comes from the backup's MOC.cfg

**Milestone:** M7 (controller backups; closes assumption A32 for the case where MOC.cfg sets no base frame)
**Automation:** `sc_m7_22_robot_base_from_moc_cfg` in `crates/openstation-app/tests/e2e_scenarios.rs`.
- Unit tests: `backup::cfg::moc::tests::{base_frame_read_meters_and_quaternion, absent_means_identity, missing_components_default_to_zero, non_unit_quaternion_refused, out_of_range_refused, both_position_spellings_accepted, unknown_base_frame_attribute_listed, moved_by_reported, several_robots_listed}` and `imported::tests::{moved_base_places_robot_and_targets_reach_same, absent_base_note_says_default, moveabsj_end_pose_drawn_in_world, auto_configure_unchanged_by_matching_base}`.
**Tags:** M7 backup MOC.cfg base-frame A32 A-moc

## User goal
Open a controller backup whose robot base is moved from the world origin (a robot on a pedestal, turned, or hung) and see the robot, its targets and its simulation where the controller has them, with a note saying where the base came from.

## Scenario
```
SCENARIO SC-M7-22: The robot base comes from the backup's MOC.cfg
  GIVEN  the synthetic sample backup (imported::write_sample_backup), and
         its twin: a MOC.cfg whose ROBOT moves the base to 1.5 m, -0.25 m,
         0.1 m turned 90 degrees about Z (base_frame_pos_x|y|z,
         base_frame_orient_u0 and u3; u1 and u2 left at their default 0),
         with the work object's user frame and pHome (the one target
         programmed without a work object) moved by the same base
  WHEN   each is opened through the hook, built and simulated (main)
  THEN   the twin's robot entity stands at (1500, -250, 100) mm turned 90
         degrees about Z, the plain one at the world origin; the engine's
         overview says "base at (1500.0, -250.0, 100.0)"; both builds are
         clean; both runs give the same log and final joints (1e-9 rad);
         the twin's cell notes say the base is placed from MOC.cfg with
         its position and turn; a MOC.cfg whose robot sets no base-frame
         attribute gives the world origin, the "default" note and the same
         log; a non-unit quaternion gives the world origin and a note
         naming base_frame_orient_u0
  TAGS:  M7 backup MOC.cfg base-frame A32 A-moc
```

The unit tests also check:
- The reader (`backup::cfg::robot_base_frames`): meters and the quaternion with q1 = u0 the scalar part; a missing component reads as 0 and an instance that writes none of the four means no rotation; only `base_frame_orient_u3 1` is 180 degrees about Z; a norm off 1 by more than 1e-3 is refused (`1, 0, 0, 1` and four zeros); positions outside -1000..1000 m and components outside -1..1 are refused, as are values that are not finite numbers or are written without a value; `base_frame_x|y|z` is read when `base_frame_pos_x|y|z` is absent, and listed as not read when both are written; attribute names are compared without case; other `base_frame*` attributes are listed as not read; `base_frame_moved_by` is reported; several ROBOT instances are all listed, in file order; instances of other types are ignored.
- The cell: preflight reach and the targets' world poses follow the base; the insights' world TCP trace is the plain trace carried by the base within 1e-6 mm (checked on a base turned 180 degrees, whose arithmetic is exact: see below); with the base moved and the work objects not, the reach report or the log changes; the MoveAbsJ end pose drawn for a routine is forward kinematics carried by the base; auto-configure on a routine that goes on from a MoveAbsJ gives the same plan on the plain cell and the twin; several robots (the first is used, the names listed), a moving unit and a base-frame attribute OpenStation does not read each get their note; a backup with no MOC.cfg, or one that defines no ROBOT, keeps the world origin with its own note.

## One window for every source
The base is read when a backup opens, whichever way it opens (File menu, drag and drop, `--open`, the engine's `open`, the hook's `load_station`): the robot is placed at it in 3D, the Backup panel lists the note with the cell's other notes, and every world position the window, the engine and the virtual controller use goes through it. A station has its own robot base (New station, the Robot tab); a station that links a backup keeps the station's robot.

## What this scenario proves, and what it does not
- It proves that OpenStation reads the base frame from MOC.cfg under the attribute names ABB's Additional axes manual lists, places the robot there, and that a program whose world positions moved with the base runs exactly as before (same log, same final joints), which is what "programmed positions are always related to the world frame" (System parameters, p. 478) requires.
- It does not prove that a real controller's MOC.cfg spells the attributes this way for an ABB robot: the table is headed "Parameters for non-ABB robots" (assumption A-moc), and the only real MOC.cfg on file sets no base frame. Every MOC.cfg in these tests is hand-written from the documented layout.
- Several ROBOT instances (MultiMove) are not resolved to the motion task's robot: the first is used and the note says so. A base moved by a track or another unit is placed where MOC.cfg puts it and not followed.
- Turned a quarter, the twin's targets differ from the plain ones by rounding (about 1e-13 mm), and the virtual controller amplifies that on the MoveL after Seam_1's first MoveJ (about 4e-4 mm, 4 microseconds); the logs (3 decimals) and final joints still agree. The 1e-6 mm trace check therefore runs on a half turn, where every number is exact.
