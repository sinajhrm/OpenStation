# SC-M7-01

```
SCENARIO SC-M7-01: A transfer package holds the controller layout and restores to an identical-running station
  GIVEN  a transfer package written from the demo station by the engine
         command export.package (what File > Export transfer package runs)
  WHEN   the package is read: its files, TRANSFER.txt through
         backup::package::transfer_list, the module's bytes; then it is
         verified and restored to a new folder; the station backup in it,
         station.osbackup, is checked with backup.verify and restored and
         opened with backup.restore, and the restored station is simulated
  THEN   the package holds exactly MANIFEST.sha256, PACKAGE.txt,
         TRANSFER.txt, RAPID/TASK1/PROGMOD/MainModule.mod,
         RAPID/TASK1/PROGMOD/MainModule.pgf and station.osbackup;
         transfer_list returns task T_ROB1 and the module (the .pgf is not
         listed); the module is the generated code with CR LF line ends,
         one byte per character (ISO 8859-1), and decodes back to it;
         the restored station's execution log is identical to the
         original station's; flipping one byte of the shipped .mod makes
         verify, restore and transfer_list fail with an error naming
         MainModule.mod, and the failed restore leaves no folder behind
  AND GIVEN the synthetic sample controller backup opened in the same
         window, and export.package run on it
  THEN   the package holds the motion task's program modules
         (MainModule.mod, Seams.mod, in the backup's order) with
         MainModule.pgf listing both, TRANSFER.txt naming T_ROB1 and the
         two modules in that order, and station.osbackup; the system
         module (Service.sys) is not in it; each module is the backup's
         current text with CR LF line ends in ISO 8859-1; with the opened
         backup's folder deleted, the station backup in the package
         restores with the controller backup it carries and its execution
         log equals the original's (both runs made in the same test run)
  TAGS:  M7 backup transfer-package
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m7_01_package_survives_restore_and_tampering_is_named`;
the command itself: `tests/api_engine.rs::export_package_command` and
`export_package_always_asks`; the list: `backup::package::tests::transfer_list_*`.

What goes into the package:

- A station: its synchronized RAPID code (or the code generated from the
  program when it was never synchronized), which must build, as
  `<Module>.mod`; the task is T_ROB1.
- An opened controller backup: every program module of its motion task,
  current text with unsaved edits, in the backup's order; the task is the
  backup's motion task; the task must build. System modules stay out: they
  belong to the controller's system and are already on the controller the
  backup came from.
- Both: `<Module>.pgf` (the program file, not listed in TRANSFER.txt) and
  the station backup `station.osbackup` (SC-M7-19: the station, its RAPID
  and run settings, and with a backup open the controller backup itself,
  in one checked file; since M7-a5, in place of the `.ostation` file).

Honesty boundary: the package is **not** a RobotWare `.backup`, and its
label says so. Uploading it to a controller is the controller connection's
work (M6); that a real controller loads the modules it lists, and reads the
`.pgf`, stays **[UNVERIFIED]** (assumptions A29 and A38).

CI: runs in the `test` job on Windows, Linux and macOS.
