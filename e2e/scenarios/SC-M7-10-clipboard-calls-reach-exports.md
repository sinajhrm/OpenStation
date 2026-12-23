# SC-M7-10

```
SCENARIO SC-M7-10: Copy, paste and drag in the program; calls between
         paths; the reach and configuration check; exports; autosave
  GIVEN  the demo station (AppState::demo) behind the hook
  WHEN   Path_10 is copied and pasted after itself (copy_paths, paste);
         the copy is dropped on a new path (add_call) and a target is
         dropped on that path before the call (insert_steps); main runs;
         a MoveL behind the robot that crosses axis 1's limit from the
         configuration given to its start is checked (check_station) and
         the suggestion applied (apply_conf_suggestions); the station is
         saved and loaded; the parts are exported as STL
         (export_geometry); an autosave copy is left behind
         (recovery::Recovery)
  THEN   Path_10_2 follows Path_10 with the same moves; Path_20's RAPID
         calls Path_10_2 after its MoveJ, main runs, a call back to the
         caller is refused (a loop); the check is clean for the demo; for
         the line it suggests another configuration at Behind_left, and
         with it the check is clean and the path runs; calls and the given
         configuration come back from the file (format 4) with identical
         RAPID; the STL reads back with the same triangles; the next run
         finds the copy (Windows: its lock is free) and it opens
  GIVEN  the synthetic sample backup loaded through the hook
  WHEN   Seam_1's first two moves are copied as RAPID lines and pasted
         into a new routine (moves_text, insert_lines); Seam_1's last move
         is dragged there (move_moves); main is given a call of it
         (insert_call); Seam_1 is copied and pasted (routine_text,
         paste_routine)
  THEN   the copy is Seam_1_2; the program builds, main runs; the export
         reopens, builds and runs; every edit undoes back to the backup
         as imported
  TAGS:  M7 clipboard copy paste drag-drop calls reach configuration
         confdata export stl autosave recovery undo
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m7_10_clipboard_calls_reach_check_and_exports`.

UI: Edit menu, ribbon ▸ Home ▸ Clipboard, right-click menus and Ctrl+C /
Ctrl+X / Ctrl+V / Ctrl+D / Ctrl+A. Drag and drop in the Browser's Paths &
targets tree (station) and Program tree (backup): a path onto a path calls
it, moves move (Ctrl copies), a target adds a move. The reach check runs
with every simulation (Simulation and Program panels; a backup's Run tab)
and on Simulation ▸ Reach check. File ▸ Export geometry writes STL/OBJ.
The drag itself, the dialogs and the system clipboard with other programs
are checked by hand and screenshots, not by this test; the Win32 clipboard
round trip has its own unit test (`osclip`).
