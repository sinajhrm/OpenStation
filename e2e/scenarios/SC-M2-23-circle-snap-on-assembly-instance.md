# SC-M2-23

```
SCENARIO SC-M2-23: The circle-centre snap works on a turned part of an assembly
  GIVEN  e2e/samples/spline-assembly.step imported as one part per leaf
         (SC-M2-22); "SplinePlate 2" sits at (1000, 500, 0) turned +90 deg
         about Z and shares its mesh with "SplinePlate"; the robot jogged to
         axis 1 = -90 deg so it does not cover the plate
  WHEN   with the "Circle centre" snap and the Place-target tool, a user
         clicks the top face of "SplinePlate 2" beside its hole at (150, 150)
         in the top view (the pixel comes from the real camera projection,
         the click goes through the same path as SC-M2-03)
  THEN   the click lands on "SplinePlate 2"; the new target's world
         translation, answered by EntityPose through the automation hook,
         equals R*c + t of that hole's top rim (R the quarter turn, c the
         rim centre (150, 150, 10) in the plate's coordinates, t the
         placement) to 1e-9 mm, and its tool Z points down the hole axis
         (-Z) to 1e-12
  TAGS:  M2 step-import assembly snapping
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m2_23_circle_snap_on_a_rotated_assembly_instance`.

The expected point is written from the sample's placement (an integer quarter
turn and a whole-number translation), not from the reader's composition. The
part's pose is a quaternion, so the snapped point is compared within 1e-9 mm,
not bit for bit. **[UNVERIFIED]:** the direction of the placement (U1 in
`docs/plan/m2-step.md`), as for SC-M2-22.

Runs in CI on Windows, Linux and macOS with the rest of `cargo test`.
