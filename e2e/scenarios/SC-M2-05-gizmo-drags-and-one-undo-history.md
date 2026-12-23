# SC-M2-05

```
SCENARIO SC-M2-05: The gizmo drags parts and backup targets, in one undo history
  GIVEN  the synthetic sample backup opened, with the synthetic STEP plate
         added to its station
  WHEN   the plate is dragged by its Y arrow one axis length; then the
         backup's pEdge is dragged along world Y with 10 mm snapping; then
         the plate is scaled x2 by its centre handle
  THEN   the plate moved exactly that far along world Y and nothing else;
         pEdge's text is unchanged during the drag (preview) and on release
         moved by a whole number of 10 mm steps, the program still builds
         and exactly one line of one module changed; the scaled plate keeps
         every exact hole circle; and Undo three times walks back scale,
         target drag and plate drag in that order (texts and poses as
         before), Redo twice brings back the plate drag and the target drag
  TAGS:  M2 gizmo undo imported-cell
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m2_05_gizmo_drags_parts_and_backup_targets_in_one_undo_history`
(plus `viewport::gizmo` unit tests for the drag math, `journal::tests`,
`transform::tests`, `station_model::mesh::tests::a_circle_stays_a_circle_under_uniform_or_in_plane_scaling_only`
and `station_model::scene::tests::objects_and_targets_come_out_and_go_back_where_they_were`).

The mouse path (hover, grab a handle, drag, release) is verified with the
release build's `--demo-drag` flag, which feeds real pointer events through
eframe's input hook before `--smoke-shot`: Move, Rotate and Scale on the
demo station's Plate and Move on the sample backup's pEdge
(screenshots, 2026-12-05). A person using the mouse is the user's to
confirm.

Status (2026-12-05): verified locally on Windows (`cargo test --workspace`,
501 passed). **[UNVERIFIED] in CI**: there is no GitHub remote yet (the user
deferred it).
