# SC-M7-11

```
SCENARIO SC-M7-11: Code to station; a part and a path aligned to frames;
         a backup routine moved onto a frame; where a click snaps
  GIVEN  the demo station behind the hook, synchronized to RAPID
  WHEN   the code is edited (Target_20 15 mm along Y in its work object; a
         new PROC Approach that main calls first) and Code to station runs
         (sync_from_rapid)
  THEN   Target_20 is at [250, 165, 0] in its work object, Approach is the
         first path and main calls it, code and station are in sync; main
         runs; the station writes the change back; one undo takes it out
  WHEN   the plate's far top corner is put onto Target_40 with Flip Z and
         a 30° turn (align_object_to)
  THEN   the corner is on the target, the plate upright and turned 30°;
         one undo puts it back
  WHEN   Path_10's first target is put onto a picked frame on the table,
         turned 90° (alignment, transform_path)
  THEN   every target of the path moved as one body; one undo puts them
         back
  GIVEN  the synthetic sample backup loaded
  WHEN   a routine is moved so its first target lands 20/−10/5 mm away
         (alignment, backup_transform_routine)
  THEN   the target is there as written in its module; the task builds
  GIVEN  the demo station with the STEP plate
  WHEN   the pointer is over its top face beside a hole (a pick straight
         down), with Circle centre and then Vertex snapping
  THEN   the snap is the rim's exact CAD centre and the rim the preview
         draws is that hole's; the preview's face outline holds the corner
         the Vertex snap takes
  TAGS:  M7 M5 code-to-station sync align frame transform snap preview undo
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m7_11_code_to_station_align_to_frames_and_snap_preview`.

UI: Code ▸ To station, Controller ▸ Synchronize, Program ▸ RAPID ▸
Synchronize to station, Ctrl+Shift+U (report under the editor); Geometry ▸
Align, Ctrl+Shift+G, right-click ▸ Align to a frame… on parts, paths and
backup routines; the snap preview and snap bar in the 3D view whenever a
point is picked. The window, the picks and the preview are checked by
screenshots with scripted pointer events (`--demo-menu
snap|snaprim|align|alignpath|tostation`), not by this test.
