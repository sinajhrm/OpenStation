# SC-M2-02

```
SCENARIO SC-M2-02: A saved station archive restores entities and poses
  GIVEN  the demo station saved to a .ostation file (the "Save station"
         toolbar button / archive::save_file)
  WHEN   a fresh application loads it through the automation hook
         (load_station — the same path the UI's drag-drop uses)
  THEN   EntityList returns the same objects and targets under the same
         names; wobj_plate and Target_20 answer their original world
         poses to 1e-9 mm; loading a missing file is an error naming the
         path, never a panic
  TAGS:  M2 station-archive
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m2_02_station_archive_round_trips_through_the_hook`
(plus the byte-identical re-save and identical-simulation integration
tests in `crates/openstation-app/src/archive.rs`).

Status (2026-12-04): verified locally on Windows (`cargo test -p
openstation-app --test e2e_scenarios`); **[UNVERIFIED] in CI** — no
GitHub remote yet (deferred by the user).
