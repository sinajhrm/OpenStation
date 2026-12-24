# SC-M7-19 - Backup, wipe, restore: the station runs with a hash-identical log

**Milestone:** M7 (backups). This is the first form (M7-a5): the demo
station and a station linked to the synthetic sample controller backup.
M7-a6 extends the same test to the north-star stations; the milestone box
is ticked there.
**Automation:** `sc_m7_19_northstar_backup_wipe_restore_runs_hash_identical`
in `crates/openstation-app/tests/e2e_scenarios.rs`.
- Unit tests: `station_backup::tests::{split_join_is_byte_identical_demo,
  split_join_step_plate_station, unknown_section_passes_through,
  meshes_deduplicated_by_content,
  linked_folder_backup_included_and_origin_rewritten,
  linked_tar_backup_byte_identical,
  controller_taken_from_memory_after_origin_removed, settings_round_trip,
  last_run_settings_go_together, rapid_copy_matches_generated,
  unreadable_settings_refused_before_writing,
  restore_into_nonempty_needs_replace_and_marker}`;
  `backup::irc5::tests::source_gives_the_tar_bytes_or_the_folder_tree`.
- The commands: `tests/api_engine.rs::{backup_commands_create_verify_restore,
  backup_commands_always_ask}`.
**Tags:** M7 backup station-backup restore execution-log

## User goal
Keep a station, with everything it needs to run, in one file; lose the
workspace; get it back from that file and see the program run exactly as
before.

## Scenario
```
SCENARIO SC-M7-19: Backup, wipe, restore: the station runs with a hash-identical log
  GIVEN  a scratch workspace holding the demo station (station.ostation),
         and a second workspace holding a station that links the
         synthetic sample controller backup, kept in the same workspace
  WHEN   the station is opened (open) and run (simulate): hash A is the
         SHA-256 of the run's canonical execution log
         (ExecLog::canonical_text); backup.create writes a station backup
         outside the workspace; the workspace is deleted and the app
         dropped; a fresh app runs backup.verify, then backup.restore into
         the same workspace path with open=true, and runs it: hash B; a
         third app restores it into a different folder and runs it: hash C
  THEN   A == B == C, and the canonical logs, report logs, final joints
         and I/O traces are equal (all taken in the same test run); no log
         line holds either workspace path; the RAPID each restored station
         gives is the archive's rapid/ byte for byte; the linked station's
         controller backup is restored from the archive into
         <folder>/controller/Cell_1 (the original was deleted with the
         workspace)
  TAGS:  M7 backup station-backup restore execution-log
```

## What the station backup holds
- The station file, with each mesh stored once by its SHA-256
  (geometry/<hex>.json) and put back on restore byte for byte; every other
  section passes through untouched (also one this build does not know).
- The RAPID code (rapid/<task>/<file>): a station's exported module, or
  every module of an opened controller backup's motion task with its
  current text.
- The linked controller backup, from memory as it was read (a .tar byte for
  byte, or a folder's files and empty folders), with unsaved module edits in
  the station file; the station links it at controller/<name>.
- The run settings (settings/simulation.txt): the last run's entry, start
  joints, speed override and warm start, recorded together (or main, the
  robot's joints, full speed and no warm start when the last run did not
  record them), and an opened backup's input response time.
  backup.restore with open=true puts the robot at the start joints and
  lists the rest, so a run with those settings starts as the backed-up run
  did (here: main, full speed, as the scenario runs it).

## One window for every source
The same commands work for a station, a station linked to an opened
controller backup (folder or .tar) and a controller backup opened on its
own; the transfer package (export.package) now carries the station as
station.osbackup (SC-M7-01).

## What this scenario proves, and what it does not
- Hashes are compared only within one test run (lead note L28): no stored
  hash is met on every system.
- The north-star stations (PlasmaCut-01, PickAndPlace-01) are M7-a6's.
- The station backup is not a RobotWare backup and cannot be restored on a
  controller; a controller restoring a backup OpenStation writes stays
  [UNVERIFIED] (A29).

CI: runs in the `test` job on Windows, Linux and macOS.
