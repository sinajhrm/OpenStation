# SC-M7-02

```
SCENARIO SC-M7-02: A controller backup is imported, edited, simulated and exported again
  GIVEN  a RobotWare 6 backup folder in the controller's layout
         (imported::write_sample_backup — synthetic: invented names and
         values; BACKINFO index, RAPID/TASK1 program and system modules,
         SYSPAR) with one work object, one tool, a seam of MoveJ/MoveL/MoveC
         moves and a torch output answered by a digital input
  WHEN   the folder is loaded through the automation hook, a target is
         moved 5 mm in world Z through SetEntityPose, the program is built
         and main is simulated, and the cell is exported (what the
         "Export backup" button calls) to a new folder
  THEN   the robot, the work object and every target are entities, placed
         in world coordinates through their work object; the build is
         clean and the run drives the torch output on and off; the moved
         target reads back at its new pose; in the exported folder only
         the edited module differs from the original, by exactly the
         edited line, and every other file is byte-identical; a change
         report is written next to it; the export loads again through
         the hook with the target at its new pose and simulates cleanly;
         a garbage pose, an unknown name and an export over an existing
         folder are refused with actionable errors; the folder-read backup
         also exports as a .tar that reads back with the same edited module
         (since 2026-12-08)
  TAGS:  M7-slice backup import edit simulate export
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m7_02_backup_import_edit_simulate_export`.

Honesty boundary (`docs/decisions.md`, "User decisions — 2026-12-04,
fourth round" and "Imported cells"): that a real controller restores an
edited backup is assumption **A29** (not verified); the robot base is
placed where the backup's `SYSPAR/MOC.cfg` puts it, and the synthetic
sample's MOC.cfg defines no robot, so here it stands at the world origin
(**A32** for that absent case; a moved base is SC-M7-22, **A-moc**); the
input that answers the torch is simulated (**A30**).

Status (2026-12-04): verified locally on Windows; **[UNVERIFIED] in
CI** — no GitHub remote yet (deferred by the user).
