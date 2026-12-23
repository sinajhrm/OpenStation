# SC-M7-12 — Tree selection like a file list, properties of everything selected, the Move window with a preview, configuration previews, the Simulations manager and the trace setting

**Milestone:** M7-slice (station and backup alike)
**Automation:** `sc_m7_12_tree_ranges_bulk_properties_move_preview_conf_ghosts_and_runs` in `crates/openstation-app/tests/e2e_scenarios.rs` + unit tests in `selection.rs` (tree clicks, paths cover their moves and targets), `align.rs` (the Move window's plan and apply, one undo step), `settings.rs` (trace mode kept and checked), `ui/simman.rs` (trace stays / fades / waits for Clear), `imported.rs` (auto-configure rows carry the axes they show), `i18n.rs` (every literal in the UI code has a glyph) + smoke screenshots (`--demo-menu movewin`, `confghost`, `treeshift`, `simman`; `--sample-cell --tab run`).

## User goal
Select rows in every tree with Shift+click (a range) and Ctrl+click (one in or out) as in a file list; change the properties of everything selected at once; move, turn, place and align anything from ONE window that follows the selection, seeing a see-through copy of where things go before applying; see a configuration (the conf chooser, auto-configure, the reach check) as a see-through robot before showing or writing it; see a plate's outline and holes before the one click; manage every simulation (pause, resume, stop each or all, play an earlier run again); choose whether the tool's trace stays, fades, or stays until cleared.

## Scenario
1. In the Paths & targets row order, click the first move, Shift+click the third: three moves; Ctrl+click the second: out; Ctrl+Shift+click a target row: added, the moves stay (a range keeps to its kind).
2. A selected path covers all its moves; a selected MoveC brings its circle point among the targets that move.
3. Speed, zone and type for all the path's moves at once.
4. A part and two targets offset in each one's work object (12, −4, 6 mm and 0.2 rad about Z): the Move window's plan (what the see-through copies show) equals what Apply does; one undo step restores all three.
5. The preview robot for a configuration: the axes `station_conf_joints` returns put the TCP on the target, in that configuration.
6. A backup (`write_sample_backup`): a routine's targets moved 5 mm back along their own tool Z — plan equals result; its MoveL moves made MoveJ at once (one patch per move), the program builds clean, the declared data a bulk combo offers includes the routine's robtargets; both undo to the backup as it was.
7. Two backup runs (main and Seam_1) computed at once on threads: both complete without error.
8. The trace setting parses, writes and reads back (`fade` with seconds, `until_cleared`).
9. Visually: the Move window with an offset typed and its see-through copy (`movewin`); the robot see-through in the configuration most different from the programmed one at Target_10 (`confghost`); a Shift range of three moves highlighted in the tree with Moves (3) Speed/Zone (mixed)/Type in Properties (`treeshift`); the Simulations card with the run playing, an earlier run, the trace fading (`simman`); the same card in a backup's Run tab (`--sample-cell --tab run`).
