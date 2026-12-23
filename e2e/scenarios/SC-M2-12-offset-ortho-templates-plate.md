# SC-M2-12 — Offset targets in a chosen frame, orthographic view, process templates and one-click plate programs

**Milestone:** M2 / M7-slice
**Automation:** `sc_m2_12_offset_in_a_frame_ortho_pick_and_one_click_plate_programs` in `crates/openstation-app/tests/e2e_scenarios.rs` + unit tests in `align.rs` (offset frames), `process.rs` (cut table, library, plate face, one click, reapply), `codesync.rs` (declared speeddata kept), `viewport::camera` (orthographic rays and sizes) + smoke screenshots (`--demo-menu plate`, `--demo-menu platemenu`, `--demo-menu ortho`, `--demo-menu treetoggle`).

## User goal
Move targets by typed values relative to a frame the user chooses (its work object, the world, the target's own axes, another target, a work object or part), seeing the pose in that frame; switch the 3D view to orthographic; expand, collapse, edit and drag rows of the Paths & targets tree; give a section of a program its own speed; keep process templates (speed and zone per section, leads, directions, I/O, a cut-speed-by-thickness table) and program another plate with the same procedure in ONE click on its face.

## Scenario
1. Offset `Target_10` by +15 mm along its work object's Z, then +15 mm along its own Z (`AppState::offset_targets` with `OffsetFrame::WorkObject` / `Own`): the first moves it up, the second (tool Z points down) brings it back; two undo steps restore it exactly.
2. Add the STEP plate, switch the camera to orthographic, project a point of its top face and pick at that pixel: the hit is the plate at that point.
3. `plate_features` on the hit finds the outline and every hole; `program_plate` with the plasma template makes one path tagged with the template and a role per move: Approach/Depart at the template's travel speed, Process at the table's speed for the plate's 10 mm.
4. A second, different plate (240 × 160 × 6 mm box, no holes): the same call gives a new path whose Process speed is the table's for 6 mm; the program builds clean with the template's `Set doTorch;`.
5. Give the Process section (the moves between two instructions, `ProgramPath::section_of`) `v30`: every move of the section changes, no other move does.
6. A changed template (faster travel) re-applied with `reapply_template`: every Approach move of both paths takes it.
7. `.ostation` save/load keeps the paths' template tags and the program's own speeddata.
8. Visually: Program a plate window with a real scripted click on the plate (`--demo-menu plate`), the part's right-click menu with Program this plate (`--demo-menu platemenu`), the orthographic view (`--demo-menu ortho`), a tree row collapsed by a click on its triangle (`--demo-menu treetoggle`).
