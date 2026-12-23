# SC-M7-01

```
SCENARIO SC-M7-01: A transfer package restores to an identical-running station
  GIVEN  a transfer package exported from the demo station (the "Export
         package" toolbar button / archive::export_package):
         RAPID/TASK1/PROGMOD/MainModule.mod + station.ostation under a
         sorted SHA-256 manifest and a PACKAGE.txt label
  WHEN   the package is verified, restored to a new directory, and the
         restored station.ostation is loaded through the automation hook
         and simulated
  THEN   the restored station's execution log is identical to the
         original station's; flipping one byte of the shipped .mod makes
         verify and restore fail with an error naming MainModule.mod,
         and the failed restore leaves no destination directory behind
  TAGS:  M7-slice backup transfer-package
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m7_01_package_survives_restore_and_tampering_is_named`.

Honesty boundary (`docs/decisions.md`, M2 archive + M7 slice): the
package is **not** a RobotWare `.backup` — its label says so — and
restoring onto a real controller stays an open M7 acceptance criterion
(needs RWS transfer, M6).

Status (2026-12-04): verified locally on Windows; **[UNVERIFIED] in
CI** — no GitHub remote yet (deferred by the user).
