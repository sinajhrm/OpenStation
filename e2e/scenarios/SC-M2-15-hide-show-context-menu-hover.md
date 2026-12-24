# SC-M2-15 — Hide, Show only, Show everything; the right-click menu and the hover highlight

**Milestone:** M2 (scope "Display modes panel" and the shell's visibility controls; the roadmap's "Still unmapped" scenarios for Hide / Show only / Show everything, the 3D right-click menu and the hover highlight)
**Automation:** two tests.
- Engine half: `sc_m2_15_hide_show_only_and_show_everything` in `crates/openstation-app/tests/e2e_scenarios.rs`: the engine's `object.hide`, `object.show`, `display.show-only`, `target.snap`, `undo` (what the window's menus run), then the `automation_api::AutomationHook` trait (`Probe::Display`, `Probe::EntityPose`).
- Window half: `sc_m2_15_right_click_hide_and_hover_in_the_window` in `crates/openstation-app/tests/ui_headless.rs`: the real window driven without a window (`openstation_app::ui::testkit::Headless`), with the `--demo-menu hide` and `--demo-menu hover` pointer scripts sending real egui pointer events through the real right-click menu and 3D view.
**Tags:** M2 shell visibility context-menu hover

## User goal
Hide a part that is in the way, show only the part being worked on, and bring everything back; do it from the 3D view's right-click menu; see which part the pointer is over before clicking.

## Scenario
```
SCENARIO SC-M2-15: Hide, Show only, Show everything; right-click menu and hover
  GIVEN  the demo station, robot.joints deg=-90,0,0,0,0,0 (out of the ray, A4)
  WHEN   object.hide objects=Plate; display.show-only objects=Table;
         object.show; (window) --demo-menu hide script on the selected
         Plate; --demo-menu hover script
  THEN   Plate reports visible=false and a Free target.snap at (1600,0,730)
         lands on the Table at z=720; show-only leaves Table, the robot and
         wobj_plate visible and Plate hidden; object.show makes all visible
         and reports how many; each is one undo step; (window) after the
         right-click Hide, Plate is hidden and the status names it; the
         hover script's hovered name equals the object hit_at finds at
         the MARK_OTHER pixel, a Part or Fixture (A6)
  TAGS:  M2 shell visibility context-menu hover
```

The engine half runs the steps in this order, so that each one changes something (a step that changes nothing records no undo step, by design):
1. `object.hide objects=Plate` answers `hid 1 part`; the plate's display probe reports `visible == false` and `drawn.hidden`; one undo step.
2. `target.snap at=1600,0,730 mode=free name=pThrough` goes through where the plate was and lands on the Table (the message names it) at (1600, 0, 720) within 1e-9 mm (a ray/triangle point, not bit-exact); then `undo` takes the target away again.
3. `object.show` answers `showed 1 part`; everything is visible; one undo step.
4. `display.show-only objects=Table` hides the plate (`hid 1 part`); the Table, `wobj_plate`, the robot base and all its links stay visible; one undo step.
5. `object.show` (`showed 1 part`), then `undo`: back to "only the table". A second `object.show` after a first one answers `showed 0 parts` and records nothing.

The window half:
- `Headless::new` with `demo_menu: Some("hide")` sets up what `--demo-menu hide` sets up (the plate selected, parts only selectable), the robot is turned to -90 degrees on axis 1, and `run_demo("hide", …)` right-clicks the plate's projected centre and clicks Hide in the menu. The plate is hidden in one undo step and the status bar reads `Hid Plate (Show everything brings it back).`
- In a fresh window `run_demo("hover", …)` rests the pointer on the projected bounds centre of the first visible part or fixture that is not selected. The name the window highlights (`Headless::hovered_name`) equals the name of the object `AppState::hit_at` finds at the pointer's pixel (`Headless::pointer_in_view`), and that object is a Part or a Fixture. On the demo station with the robot turned away it is the Table; the test does not hard-code that (A6).

## What this scenario proves, and what it does not
- It proves the engine path of hiding and showing, with its undo steps and the rule that a hidden part is not hit, and that the window's right-click menu and hover highlight work with real pointer events on the real window.
- The headless window has no GPU: the 3D view paints "renderer missing" after its picking, hover, menus and marks, so the pixels of the hover tint and the menu's look are not checked here; they stay screenshot-verified (`--demo-menu hide|hover|context` with `--smoke-shot`).
- "Show only" from the right-click menu and "Show everything" from the menu run the same commands (`display.show-only`, `object.show`) through the same `OpenStationApp::run_call`; they are not clicked by a pointer script here.
