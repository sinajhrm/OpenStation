# SC-M2-09 — 3D box selection, selection modes, and separate station vs robot program saving

**Milestone:** M2 / M7-slice
**Implemented in:** `crates/openstation-app/tests/e2e_scenarios.rs` (`sc_m2_09_box_selection_filters_and_station_separate_from_program`)

## Scenario

1. **Selection modes & drag-box selection**
   - Given the demo station with 3D shapes (`Table`, `Plate`), 4 targets, and a 3-move path.
   - Dragging a selection box with **Selection mode = Targets** selects only targets (4 targets, 0 shapes, 0 path moves).
   - Dragging a crossing box with **Selection mode = Paths** selects only path moves (3 moves, 0 targets, 0 shapes).
   - Dragging a crossing box with **Selection mode = 3D shapes** selects only 3D shapes (0 targets, 0 path moves).
   - Moving the selected targets together records a single undo step and undoes cleanly.

2. **Station file (`.ostation`) separate from robot program / backup (`.tar`)**
   - Given an opened controller backup with a 3D STEP part added to the station and an edit made to a RAPID module.
   - Saving the station writes a `.ostation` file without overwriting the backup or forcing `.tar` export.
   - Reopening the `.ostation` file restores both the 3D part and the linked controller backup with its unsaved RAPID edits.
   - Exporting the robot program writes a separate `.tar` controller backup independently of the `.ostation` file.
