# SC-M5-02

```
SCENARIO SC-M5-02: A speed changed in the RAPID text reaches the visual path
  GIVEN  the demo station's fixture (the table) with a work object on its
         top (add_work_object)
  WHEN   four targets are created on it, tool pointing down
         (create_target); a path is built to them — MoveJ, then three
         MoveL (add_path, add_move); it is synchronized to RAPID and run;
         the RAPID text's move to the third target is changed from v200 to
         v50, and Code to station runs (sync_from_rapid)
  THEN   the path's moves (what the path editor's grid shows) read v1000,
         v200, v50, v200; no target moved (the 3D path is the same); the
         path's run takes longer; code and station are in sync and the
         station writes the same move back
  TAGS:  M5 bidirectional-sync rapid-text speed
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m5_02_a_speed_changed_in_the_rapid_text_reaches_the_path`
(M5 acceptance 1). The grid itself is the Program panel's path editor
showing these rows; the UI path (Program ▸ RAPID ▸ Synchronize to station,
Code ▸ To station) was screenshot-checked with `--demo-menu tostation`.
