# SC-M2-13 — Display modes per object and globally; three targets with three snap modes

**Milestone:** M2 (Acceptance 2 "Every display mode toggles live, per object and globally." and Acceptance 3 "E2E via the M0 test hook: load a sample station, toggle each display mode, create three targets on a mesh using three different snap modes, assert their exact poses.")
**Automation:** `sc_m2_13_display_modes_toggle_and_three_snaps_give_exact_poses` in `crates/openstation-app/tests/e2e_scenarios.rs`, driven through the `automation_api::AutomationHook` trait (`StationOp::SetDisplay`, `SetGlobalDisplay`, `SetSnapMode`, `PlaceTargetOnRay`; `Probe::Display`, `GlobalDisplay`, `EntityPose`) + unit tests in `hook.rs` (`display_ops_round_trip_through_probes`, `every_new_op_and_probe_is_wired`, `a_target_is_placed_on_a_ray_through_the_hook`, `trial_copy_carries_templates_clip_and_kept_previews_only`), `state.rs` (`place_target_on_ray_*`, `a_click_places_what_the_ray_through_its_pixel_places`) and `tests/api_engine.rs` (`snap_mode_command_sets_the_mode`, `target_snap_places_station_and_backup_targets`).
**Tags:** M2 display snapping hook acceptance

## User goal
Change how one part is drawn, and how every part is drawn at once, and see the change at once; then put three targets on a part's face with three different snap modes and get exactly the poses the snap modes promise.

## Scenario
```
SCENARIO SC-M2-13: Display modes per object and globally; three targets with three snap modes
  GIVEN  the demo station saved with archive::save_file and loaded through
         load_station; the robot jogged to [-90,0,0,0,0,0] (SetJointValues)
  WHEN   SetDisplay Plate Mode(m) for each of the 5 modes; then
         SetGlobalDisplay(Some(m)) for each mode, then None; then Plate
         Visible(false), Opacity(0.5), ColorRgbLinear([0.25,0.5,0.75])
         and back; then SetSnapMode Vertex + PlaceTargetOnRay "pVertex"
         from (1470,-85,5000) dir (0,0,-1); EdgeMidpoint + "pEdge" from
         (1550,-40,5000); FaceOrigin + "pFace" from (1700,50,5000)
  THEN   Probe::Display(Plate) reports own == effective == m and DrawnAs
         as the table below, Table stays Shaded; under a global mode both
         report effective == m and keep their own mode; None restores them;
         hidden Plate reports drawn.hidden and a Free target cast at
         (1600,0) lands on the Table (z = 720 within 1e-9); opacity 0.5 reports
         transparent; colour reads back exactly; pVertex = (1450,-100,730)
         and pEdge = (1600,-100,730) bit-exact, pFace = (1600,0,730)
         within 1e-9 mm; every target's tool Z = (0,0,-1) and X = (1,0,0)
         within 1e-12; a Place-tool click on the projected pixel of each
         ray point through the fitted Top view gives the identical pose
  TAGS:  M2 display snapping hook acceptance
```

What is drawn for a part that is neither selected nor under the pointer (`DrawnAs`, from the render plan the window's draw loop uses, `render::plan::object_draw`):

| Mode | fill | edges | points | bounding box |
|---|---|---|---|---|
| Shaded | yes | | | |
| Shaded + edges | yes | yes | | |
| Wireframe | | yes | | |
| Vertices (`Points`) | | | yes | |
| Bounding box | | | | yes |

The plate's top face is 300 x 200 mm at z = 720 + 10 = 730, its corner at world (1450, -100).

- **Vertex** at local (20, 15) takes the nearest corner of the face, (0, 0): world (1450, -100, 730).
- **Edge midpoint** at local (100, 60) is 60 mm from the outline edge y = 0 and 5.5 mm from the diagonal the mesh splits the face along ((0, 0) to (300, 200)); the face-outline rule takes the edge's midpoint (150, 0): world (1600, -100, 730). The old hit-triangle rule would have taken the diagonal's midpoint (150, 100).
- **Face origin** is the centre of the 300 x 200 face: world (1600, 0, 730).
- Each target is the tool's frame: Z into the surface (world -Z), X along world X (`viewport::snap`, an OpenStation convention). Rotations are compared as axes, not as quaternion components (a quaternion and its negative are one rotation).

Also, on the same application: one `display.set objects=Plate mode=wireframe` through the engine is one undo step, and `undo` returns the plate to its first display (the hook has no undo operation).

## What this scenario proves, and what it does not
- **Exactness.** pVertex and pEdge are compared bit for bit: they are a corner and half of a whole number, under the identity rotation the plate has. pFace is a mean of the face's triangles worked out in floating point, so it is compared within 1e-9 mm, not bit for bit. The Free target on the table is a ray/triangle intersection and is compared within 1e-9 mm too.
- **Which snap checks the M2-a1 fix.** Only pEdge. pVertex comes out the same with or without the face outline (a rectangle split into two triangles: every point of either triangle is nearest to a corner of that triangle), and Face origin already used the face outline before M2-a1. So "three snap modes with exact poses" is the acceptance's check of the poses, not three independent bug checks. The Vertex fix itself is checked by `state::tests::vertex_snap_ignores_interior_vertices`.
- **"Live".** The probe reports the render plan's decision for the station as it is at that moment, the same function the window's draw loop calls every frame. That the window's frame really contains the change is checked by `display_mode_change_reaches_the_frame`, which needs the headless window harness of M2-a5; until it lands, that last link is verified by screenshots only.
- **The pixel cross-check** is the one step that reaches past the hook (the hook has no pixels): it sets the Place tool and the camera on `app.state` and calls `click_place_target`, which casts the ray through the pixel and then runs exactly what `PlaceTargetOnRay` runs.
- With a backup open, `PlaceTargetOnRay` is refused (a backup's target belongs to a routine); `target.snap path=<routine>` covers that case and is tested in `tests/api_engine.rs`.
