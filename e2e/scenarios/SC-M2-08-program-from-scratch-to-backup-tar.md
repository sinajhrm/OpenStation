# SC-M2-08

```
SCENARIO SC-M2-08: A program from scratch goes to a controller backup .tar
  GIVEN  File ▸ New station (empty: no table) whose robot carries a 250 mm
         torch tTorch defined in the dialog
  WHEN   two targets are created with Create target (tool pointing down)
         and added as MoveL; the path is repeated 3 × 2 at 60 / 80 mm
         (Repeat path); the program is synchronized to RAPID; and it is
         written into the synthetic sample backup as a .tar
         (AppState::write_into_backup)
  THEN   the program builds and runs on the virtual controller with the
         torch: 12 moves over six paths
  AND    the .tar holds the code as the task's program — the module with
         main replaced, the other program module gone (file and index
         line), the system module kept — opens again, builds, declares
         PERS tooldata tTorch and moves with it; a later change of the
         visual program is flagged until synchronized again
  AND    with no backup at all, the program is written as a program package
         .tar (module, .pgf program file, index, README) that opens again,
         builds, and runs main (AppState::write_program_tar)
  TAGS:  M2 M5 M7 new-station tool create-target pattern sync export tar
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m2_08_a_program_from_scratch_goes_to_a_controller_backup_tar`.

UI: File ▸ New station (tool section), Robot tab ▸ Tool, Path ▸ Create
target… (Ctrl+Shift+A), Path ▸ Repeat path… (Ctrl+Shift+P), Program ▸
RAPID ▸ Synchronize to RAPID (Ctrl+Shift+Y), File ▸ Export to controller
backup (.tar)… (Ctrl+E). Screenshot-verified with `--demo-work
new|tool|target|pattern|export` (2026-12-08).

That the controller loads exactly the modules the backup's index lists for
the task is assumption A37 (decisions.md); whether a controller restores the
written backup is A29. **[UNVERIFIED] on a controller and in CI**.