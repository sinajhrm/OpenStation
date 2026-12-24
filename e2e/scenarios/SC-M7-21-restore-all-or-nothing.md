# SC-M7-21 - A restore completes or leaves everything as it was

**Milestone:** M7 (backups: restore is atomic).
**Automation:** `sc_m7_21_restore_all_or_nothing` in
`crates/openstation-app/tests/e2e_scenarios.rs`.
- The restore engine's own tests: `backup::restore::tests` (every fault
  from a missing, an empty and a marked destination, the locked file, the
  marker rule).
- Checks before the first write:
  `station_backup::tests::unreadable_settings_refused_before_writing` (a
  sound backup whose run settings cannot be read is refused; a new folder
  is not made and an earlier restore asked to be replaced stays byte for
  byte).
**Tags:** M7 backup station-backup restore atomic

## Scenario
```
SCENARIO SC-M7-21: A restore completes or leaves everything as it was
  GIVEN  a workspace folder made by an earlier station restore (it holds
         the restore mark), and a station backup of a different station
         (the demo station with a STEP plate)
  WHEN   the station restore (station_backup::restore_with, what
         backup.restore runs) replaces the workspace with each fault of the
         restore engine injected in turn: an error after 0 and after 1
         written file, a changed staged file, a crash after staging, an
         error before the swap, a crash between the two renames, a failed
         second rename, a crash after the swap, a failed removal of the old
         folder; then once with a file in the workspace held open with no
         sharing (Windows only)
  THEN   after each failure the workspace and everything beside it are
         byte-identical to before (after the crash between the renames,
         the next restore's recovery step brings the old workspace back);
         a crash after the swap and a failed removal of the old folder
         leave exactly the new workspace (the old folder that could not be
         removed is named in the notes); no .osrestore-* folder remains
         (the stage a crash before the journal leaves is there and is
         removed by the test, never by OpenStation); a successful replace
         leaves only the restored station file and the restore mark; a
         folder with content that OpenStation did not restore is refused,
         also with replace=true, and left as it was; with the locked file
         the replace either completes or leaves the workspace as it was,
         and no stage or old folder remains
  TAGS:  M7 backup station-backup restore atomic
```

## What this scenario proves, and what it does not
- Folder renames on Windows retry for about 1.5 s when a program holds a
  handle (assumption A-rename, a defensive choice). Whether the locked-file
  replace completes or is refused depends on the system; both outcomes are
  all or nothing, which is what is asserted.
- A run inside a folder a sync client watches is a local check, not part of
  CI.

CI: runs in the `test` job on Windows, Linux and macOS; the locked-file
step only on Windows.
