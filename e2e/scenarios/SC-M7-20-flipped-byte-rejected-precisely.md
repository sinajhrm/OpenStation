# SC-M7-20 - One flipped byte in a station backup is rejected with a precise message

**Milestone:** M7 (backups): the box "A tampered archive (one flipped byte)
is detected and rejected with a precise message."
**Automation:** `sc_m7_20_flipped_byte_rejected_precisely` in
`crates/openstation-app/tests/e2e_scenarios.rs`.
- The format's own tests (every byte of an archive flipped three ways, one
  flip per region): `backup::osbackup::tests::{every_single_flipped_byte_is_rejected,
  each_region_gives_its_message}`.
**Tags:** M7 backup station-backup tamper

## Scenario
```
SCENARIO SC-M7-20: One flipped byte in a station backup is rejected with a precise message
  GIVEN  a station backup written by backup.create from the demo station,
         and a folder an earlier backup.restore made from it
  WHEN   one byte is flipped, in turn: in a geometry file's data, in the
         station file's data, in a member header's name, in the trailing
         byte of a header's checksum field, in the manifest, in the zero
         padding after a file, and in the end-of-archive blocks
  THEN   backup.verify fails with a message that names the file (geometry,
         station, padding) or the byte offset (header, checksum byte, end
         blocks) and says what is wrong; backup.restore fails with the same
         message; the target folder does not exist afterwards; the folder
         restored before is byte-identical after a refused replace=true;
         the unmodified file still verifies
  TAGS:  M7 backup station-backup tamper
```

## Messages (examples)
- data: `"station/station.json" in the station backup was modified or
  corrupted (sha256 ..., the manifest says ...; its data starts at byte N)`
- header: `the station backup is damaged at byte N: entry K's header does
  not match (its checksum differs; the entry after "...")`
- checksum field's trailing byte: `... damaged at byte N+155 ... (it is not
  in the one form OpenStation writes; ...)`
- padding: `the station backup was altered: the bytes after the end of
  "OSBACKUP.txt" at byte N are not zero`
- end blocks: `the station backup is damaged at byte N: it must end with
  its manifest and two empty 512-byte blocks`
- manifest: `the station backup's manifest itself is damaged (...)`

CI: runs in the `test` job on Windows, Linux and macOS.
