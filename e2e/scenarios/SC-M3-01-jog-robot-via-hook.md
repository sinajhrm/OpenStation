# SC-M3-01

```
SCENARIO SC-M3-01: Jogging the robot moves the mechanism, within limits
  GIVEN  the demo station with the IRB 4600 at home
  WHEN   SetJointValues jogs IRB4600 to [10, -20, 30, 0, 15, 0] degrees
         through the automation hook
  THEN   JointState echoes the values; the flange link's world pose moved
         by more than 100 mm; a jog with axis 5 at 400 degrees is refused
         with an error naming the axis and leaves the joints unchanged
  TAGS:  M3 robot-jog
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m3_01_jogging_through_the_hook_moves_the_links`
(the UI jog sliders drive the same `RobotInstance::set_joints`).

Status (2026-12-04): verified locally on Windows; **[UNVERIFIED] in
CI** — no GitHub remote yet (deferred by the user).
