# SC-M7-19 - Backup, wipe, restore: the north-star demo runs with a hash-identical log

**Milestone:** M7 (backups). The first form (M7-a5) ran the demo station and
a station linked to the synthetic sample controller backup; M7-a6 extends
the same test to both north-star stations, PlasmaCut-01 and
PickAndPlace-01 ([../../docs/north-star.md](../../docs/north-star.md)).
This scenario proves the milestone's first acceptance box.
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
- The north-star stations, their expectations and their golden logs:
  `tests/northstar.rs` (SC-M4-01, SC-M4-04).
**Tags:** M7 backup station-backup restore execution-log north-star

## User goal
Keep a station, with everything it needs to run, in one file; lose the
workspace; get it back from that file and see the program run exactly as
before.

## Scenario
```
SCENARIO SC-M7-19: Backup, wipe, restore: the north-star demo runs with a hash-identical log
  GIVEN  four scratch workspaces in a temporary folder, each holding one
         station.ostation: the demo station; a station that links the
         synthetic sample controller backup, kept in the same workspace;
         PlasmaCut-01 and PickAndPlace-01, each copied from its committed
         file e2e/northstar/<demo>/station.ostation
  WHEN   the station is opened (open) and run (simulate log= report=, the
         files written beside the workspace): hash A is the SHA-256 of the
         run's canonical execution log (the text controller.execlog
         hash=true hashes); backup.create writes a station backup outside
         the workspace; the workspace is deleted and the app dropped; a
         fresh app runs backup.verify, then backup.restore into the same
         workspace path with open=true, and runs it: hash B; a third app
         restores it into a different folder and runs it: hash C
  THEN   A == B == C, and the canonical logs, report logs, final joints
         and I/O traces are equal (all taken in the same test run); the log
         file simulate wrote is that canonical log and its report's
         log_sha256 is that hash;
         for the two north-star stations, sim.expect with the demo's
         committed expected.json meets every check on the run before the
         backup and on both restored stations (PlasmaCut-01: 9 checks,
         PickAndPlace-01: 7);
         PlasmaCut-01's check 7 holds on both restored stations: each
         pierce target stands bit for bit on the centre of its hole's top
         CAD rim and on its whole-millimetre centre;
         no log line of the three runs holds either workspace path;
         the RAPID each restored station gives is the archive's rapid/ byte
         for byte (for a north-star station, the demo's hand-written
         module);
         the linked station's controller backup is restored from the
         archive into <folder>/controller/Cell_1 (the original was deleted
         with the workspace);
         the committed files under e2e/northstar/ are byte for byte as they
         were before the test
  TAGS:  M7 backup station-backup restore execution-log north-star
```

## What the station backup holds
- The station file, with each mesh stored once by its SHA-256
  (geometry/<hex>.json) and put back on restore byte for byte; every other
  section passes through untouched (also one this build does not know):
  a north-star station's program run from its code, its signals and its
  scripted inputs come back as they were.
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
  hash is met on every system. The scenario writes no golden file and never
  blesses; the north-star golden logs belong to SC-M4-01 and SC-M4-04.
- The workspaces, the station backups and the run files live in the
  system's temporary folder; nothing of the user's settings is read.
- The station backup is not a RobotWare backup and cannot be restored on a
  controller; a controller restoring a backup OpenStation writes stays
  [UNVERIFIED] (A29).

CI: runs in the `test` job on Windows, Linux and macOS.
