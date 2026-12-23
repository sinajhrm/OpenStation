# SC-M7-07

```
SCENARIO SC-M7-07: An imported backup's path is edited like a station's
  GIVEN  the synthetic sample backup loaded through the hook (load_station)
  WHEN   the robot is put on pEdge and a MoveL is taught at the end of
         Seam_1 (AppState::backup_teach), a MoveJ to pStart is added after
         its first move (backup_add_move), that move is moved one place
         later (ImportedCell::shift_move), Seam_1 is reversed
         (reverse_routine), and the whole path is turned 5° about its
         centre and moved 20 mm along Y (backup_transform_routine)
  THEN   the backup builds with two more moves; the taught target is the
         TCP's whole pose — position and orientation — moved with the
         path; Seam_1 and main run on the virtual controller
  AND    the five edits are five undo steps of the one history; the
         written backup changes only Seams.mod, reopens, builds, and holds
         the new target where it was (within 1e-3 mm); undoing all five
         restores the backup's text
  TAGS:  M7 backup path-edit teach reorder reverse transform export undo
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m7_07_an_imported_backups_path_is_edited_like_a_stations`.

Every edit is a patch of the module text located by the toolchain; new
robtargets go before the module's first routine (RAPID kernel module
layout, A8 in `docs/decisions.md`). Instructions that share a line with
other code are not moved or removed (the RAPID editor does that).

UI: with a backup open, Program ▸ Paths tab (moves list, Move up/down,
Remove, kind, target, speed/zone, Add move, Teach, Add call, Reverse,
speed/zone for every move, move/turn the whole path); right-click menus in
the Browser; Place tool (T) adds a target on a part to the selected path;
selecting a path alone and dragging it with Move (W) / Rotate (E).
Screenshot-verified with `--sample-cell --select pEdge --tab path`.

Status (2026-12-07): verified locally on Windows (`cargo test --workspace`).
Whether a controller accepts the edited backup is A29, as for SC-M7-02.
**[UNVERIFIED] in CI**.