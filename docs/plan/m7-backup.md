# M7 backups: station archive, restore test, tamper test, atomic restore, archive hardening, MOC base frame - brief

**Packages:** M7-a (split below into M7-a1 ... M7-a8) - **Closes:** "E2E: backup → wipe workspace → restore → run the north-star demo (../north-star.md) → execution log is hash-identical to the pre-backup run." and "A tampered archive (one flipped byte) is detected and rejected with a precise message." (docs/milestones/m7-backups.md, Acceptance) - **Researched:** 2026-12-23

**Checked by a second pass 2026-12-23:** 19 facts confirmed, 5 corrected, 0 moved to unverified (2 earlier assumptions are now facts: the MOC.cfg attribute names and how std classifies junctions). Design corrections: header bytes the tar checksum cannot see (the checksum field's terminator and trailing byte, leading pad characters), the order of checks so a flipped byte gives the right message, quaternion defaults, a guard so Replace cannot delete an arbitrary folder, non-ASCII member names, the M6 upload path, the agent and window-thread lists, and the threading of the base into the cell build.

**Reconciled with the plan 2026-12-23:** the transfer package (M7-a7) now lands before M6-c2 with the exact file list M6's `controller.load package=` walks, the window part of the station backup is its own package (M7-a8), file writes go through the shared `fsutil::write_atomic`, the commands carry `Spec` kinds, the acceptance run uses M4-c's canonical log, `run_station` and `sim.expect`, CI coverage per check is stated, and the brief is cleaned for a public repository.

The arrows in the quoted boxes are part of the milestone text. Do not copy them into UI strings: i18n.rs must not contain "→".

## What exists

**`crates/backup` (no dependencies, Cargo.toml has an empty `[dependencies]`)**

- `lib.rs:1-49`. The crate contract promises "archive extraction is guarded against zip-slip and size bombs; restore is atomic". The slice status (lib.rs:19-32) says "The full M7 archive (station + geometry + settings in one versioned file) comes later". That archive does not exist yet.
- `sha256.rs:30,61`. `digest(&[u8]) -> [u8;32]` and `hex_digest(&[u8]) -> String`: one-shot only, with no incremental hasher. NIST known-answer tests are in the same file. M4-c3 hashes the canonical execution log with `backup::sha256::hex_digest` (`docs/plan/m4-services.md`, "Hash (M7-a)"). If the shared `codec` crate is approved (decision D11), this module moves there; the digest values do not change.
- `package.rs`: a package is a **directory**, not one file. It holds the files, `MANIFEST.sha256` (`<hex>  <path>` lines, sorted) and `PACKAGE.txt`.
  - `create` (124-134) writes straight into `dest`. On failure it runs `remove_dir_all(dest)` (dest did not exist before; checked at 125). It does not stage, so it is not atomic.
  - `safe_rel_path` (110-116) refuses empty paths, `\`, a leading `/`, and any component that is not `Component::Normal`.
  - `read_manifest` (170-195) parses the lines and checks the paths. It accepts upper-case hex and lowercases it (186, 192), and skips blank lines (178).
  - `verify` (202-220) re-hashes every listed file with whole-file `fs::read`. `path.is_file()` and `fs::read` follow symlinks and junctions. There is no size or count cap. Files present but not listed are not reported.
  - `restore` (229-252) runs `verify`, then `copy_tree` into the sibling `<dest>.partial`, then one `fs::rename`.
    - If `<dest>.partial` already exists it is **deleted** (`remove_dir_all`, 237-239).
    - `copy_tree` (263-281) copies with `fs::copy` and does not re-hash, so a file changed after `verify` is restored unverified.
    - It refuses an existing dest and cannot replace one.
  - Tests (310-398): round trip, one flipped byte named (`one_flipped_byte_is_detected_and_named`), never overwrites, unsafe paths, missing files and bad lines.
- `tar.rs`: own reader and patcher for V7 and ustar.
  - `parse` (144-218):
    - checks each header checksum (byte sum with the checksum field read as eight spaces, `checksum` 289-301) **before** reading the size (158-169);
    - refuses GNU long names and pax headers (173-184);
    - bounds each entry's size by the buffer length (199-203), so there is no allocation bomb;
    - stops at the first all-zero block (155-156) and keeps everything after it as `tail` without looking at it;
    - does **not** check that data padding bytes are zero;
    - has **no** limit on entry count.
  - `parse_octal` (305-320) skips leading spaces, stops at the first NUL or space after a digit and ignores the rest of the field. Consequence (second pass): in the headers our writer produces, some bytes are covered by **neither** the checksum nor the parsed value. The checksum field is written as `format!("{sum:>6o}\0 ")` (V7, 451) or `"{sum:06o}\0 "` (ustar, 468): byte 155 (the trailing space) is ignored by `parse_octal` and read as a space by `checksum`, so any value there passes; byte 154 (NUL) changed to a space parses to the same value; in V7, a leading pad space changed to `'0'` parses to the same value. A flipped byte there is **not** detected by `parse`.
  - `normalize` (369-386): turns `\` into `/`, refuses a leading `/`, a `:` at byte 1, and `..`. Other Windows hazards pass: `:` elsewhere (NTFS alternate data streams), reserved device names, trailing dot or space, control characters, and duplicate or case-colliding names.
  - `stored_path` (346-365) reads name bytes as Latin-1 (`char::from(b)`), while the writer `testkit::header` (439-472) writes `path.as_bytes()` (UTF-8). A non-ASCII path therefore does **not** round-trip through `build` then `parse`: "Ö" written as two UTF-8 bytes reads back as two Latin-1 characters.
  - `with_replacements` (245-284) patches in place. `build` (395-416) writes the RobotStudio V7 dialect when every path is under 100 bytes, else ustar; the writer is `pub(crate) mod testkit` (420-496), fixed mtime `15304621247`, mode/uid/gid constants, two zero end blocks (493).
- `irc5.rs`: RobotWare 6 backup read and re-emit.
  - `Irc5Backup` keeps the whole backup **in memory**: `files: BTreeMap<String, Vec<u8>>`, `dirs`, `prefix`, and `archive: Option<TarArchive>` (the original `.tar` bytes when opened from a `.tar`).
  - `open` (282-296): 1 GiB cap on a `.tar` (`MAX_TOTAL_BYTES`, 34). `from_tar_bytes` (303) is public and has no cap of its own.
  - `read_tree` (698-737): `symlink_metadata`, so links and junctions are skipped (see Fact 19). Caps of 1 GiB and 50 000 files (34-36). `meta.len()` is checked before `fs::read`, so a file that grows in between can exceed the cap. Directory count and depth are uncapped. Names go through `to_string_lossy` (708).
  - `export_dir` (479-497) stages into `<dest>.partial` (`staging_path`, 596-603) and renames. A pre-existing `<dest>.partial` is written into (`create_dir_all`, `fs::write` truncates), and **removed on failure** (491).
  - `write_tree` (500-519) joins archive paths onto the root. On Windows two names that differ only in case overwrite each other silently.
  - `write_atomically` (575-584) truncates a pre-existing `<dest>.partial` file and removes it on failure.
- `cfg.rs`: read-only `.cfg` parser (layout per A33).
  - `CfgFile::parse` (68-131); `instances(type)` (134-139) compares type names case-insensitively; `CfgInstance::get/has` (31-42) compare attribute names case-insensitively. A bare value starting `-` followed by a non-letter is a value (`is_attr_start`, 184-187), so `-0.25` parses as a value.
  - Nothing reads MOC.cfg today.

**App (`crates/openstation-app`)**

- `archive.rs:1-13,87-454`: `.ostation` is one JSON document. Meshes are inline (`meshes[i].positions/triangles/outline/circles`, 155-190). "Save → load → save is byte-identical" (6-8).
  - A linked controller backup is stored by **absolute path**: `backup.origin` (`cell.origin.to_string_lossy()`, 435-437), plus `backup.edits` (changed module texts, 439-452; load at 877-906). If the path no longer exists, the station loads without the backup and a note says so (899-904).
  - `load_file` (976-982) runs `read_to_string` with no size cap. jsonio caps nesting at 128 (`jsonio.rs:187`).
  - The `.ostation` `VERSION` will rise several times before M7-a5 lands (M2-d3, M3-b4, M4-d1, M5-a2; allocated at integration per decision D19). Nothing in this brief changes the `.ostation` format.
- `archive.rs:946-970` `export_package`: transfer package = `RAPID/TASK1/PROGMOD/<module>.mod` (from `program::generate_source`) + `station.ostation`, written through `backup::package::create`. The UI calls it from File > "Export transfer package…" (`i18n.rs:1118`, `ui/shell.rs:785-790`, folder `<module>_package`). There is **no engine command** for it.
- `workflow.rs:596-689` `write_program_tar`: a program package `.tar` (README, BACKINFO index, `.mod` in CRLF + ISO 8859-1, `RAPID/TASK1/PROGMOD/<Module>.pgf`; A38). Its staging file `dest.with_extension("tar.partial")` (679) overwrites a pre-existing file of that name.
- `workflow.rs:705+` `write_into_backup` (A37).
- There is no `fsutil.rs` yet. The plan's shared atomic file write (critic item S16) is `fsutil::write_atomic(path, bytes) -> io::Result<()>` in `crates/openstation-app/src/fsutil.rs`, created by whichever package lands first (M7-a1 in the wave order; `docs/plan/m2-perf.md` M2-b4 otherwise).
- Engine (`api/commands.rs:106-162`): `station.new`, `open`, `save`, `import`, `export.backup`, `export.program`, `export.geometry`. There is no `backup.*` and no `export.package`.
- Two lists every new file command must join (second pass):
  - `agent.rs:71-84` `always_asks`: commands that read or write files are asked in every AI mode and never tried on a copy (`open`, `save`, `import`, `station.new`, `export.*`, `measure.export`). `agent.rs:86-90` `destructive`. Decision D15 gives `api::Spec` an explicit `kind` (Read, Edit, Setting, File, Controller) from which these derive; until that field exists, the lists are the rule.
  - `ui/tasks.rs:62-80` `ON_THE_WINDOW: [&str; 16]`: file and station-replacing commands that stay on the window thread when a backup is open; everything else that changes something runs in the background.
- Run settings: `imported.rs:644-668` `RunSettings { entry, start_joints, speed_override, warm_start }` (default `main`, zeros, 1.0, false); `ImportedCell::job` (3014-3060) builds `ExecOptions` from it plus `self.base` and `self.response_s`.
- Robot base for backups, `imported.rs` (line numbers as of 2026-12-23; M2-d3 and M3-c4 edit this file earlier in the wave order, so locate by symbol):
  - `from_backup` (1275-1284) hard-codes `let base = Pose::IDENTITY;` with `// ASSUMPTION: A32` and a cell note.
  - `base` is already passed everywhere that matters:
    - `ExecOptions::base_pose` (3040); the virtual controller turns world targets into the base frame: `self.opts.base_pose.inverse().compose(target_world)`, `virtual-controller/src/exec.rs:1358-1361`;
    - preflight reach `base_inv` (3302-3312);
    - `flange_with` (3386-3396) turns a **world** TCP pose into a base-frame flange pose (`self.base.inverse().compose(tcp_world.compose(tool.tframe.inverse()))`); `follow_path` (3522-3565) and `conf_options` go through it, so their `from`/`via`/`to` arguments are **world** poses;
    - run insights turn the base-frame TCP trace into world (3089-3094);
    - `optimize.rs:467`, `edgepath.rs:819,1319`;
    - robot spawn `state.rs:239`, `ui/tasks.rs:171`;
    - trace drawing `ui/simman.rs:87-94`.
  - Places that build world poses with FK **without** the base:
    - `imported.rs:1946` (MoveAbsJ end pose for drawing; comment 1942-1943 cites A32). It is inside `motion(ctx: &Placing, ..)`; `Placing` (1851-1859) has no base, and `build(modules, target, robot)` (1496) is called from three places (1285, 1434, 1491). The base must be threaded through `build` into `Placing`.
    - `imported.rs:3656` (auto-configure `from` pose, passed to `follow_path`, which expects world): must become `self.base.compose(fk::flange_pose(..)).compose(tool.tframe)`.
    - `imported.rs:887-889` compares two FK rotations (an angle between them): base-independent, leave it.
  - The synthetic sample backup has `SYSPAR/MOC.cfg` = header + comment only (`imported.rs:4305-4308`); `write_sample_backup` is at `imported.rs:4221`; `EIO_CFG` const at `imported.rs:62`.
- The virtual controller's log: `RunReport.log: Vec<String>`, "Deterministic execution log, one entry per line" (`virtual-controller/src/exec.rs:167-169`). Entries hold names and virtual times only (`MoveJ {target_name}: {dur:.3} s (t={:.3} s)`, exec.rs:1181-1184; MoveAbsJ 1136-1139; WaitSignal 808-810; Set 1441-1444; TPWrite 1031), no positions and no wall clock. `TcpSample.pos` is in the **robot base frame** (exec.rs:117-126). M4-c3 adds the canonical execution log beside it (below, "The canonical execution log").
- E2E today:
  - SC-M7-01 (`tests/e2e_scenarios.rs:466`): demo station → `export_package` → `package::verify`/`restore` → load → log equal, plus one flipped byte in the `.mod` named. This is a directory package, not the versioned single-file archive the scope asks for.
  - SC-M7-02 (`e2e_scenarios.rs:930`): controller backup loop. Its scenario text records A29, A30, A32.
  - Scenario files exist up to SC-M7-18. SC-M7-19..22 are this brief's (the north-star brief records the same claim); the SC-M7-19 test name is `sc_m7_19_northstar_backup_wipe_restore_runs_hash_identical` (decision D30).
- There are no north-star station files yet. They come from `docs/plan/northstar.md` M4-d1 (`e2e/northstar/plasmacut-01/{PlasmaCut01.mod, station.ostation, bare.ostation, expected.json, run.oscmd}`, `e2e/northstar/pickandplace-01/`), completed by M4-d2 (PlasmaCut-01 headless) and M4-d3 (PickAndPlace-01). M4-d1 also adds `program::run_station` / `station_source` (the one station-run entry point, decision D20) and the engine command `sim.expect path=` (decision D28).
- `docs/testing.md:10`: the `backup` crate is under the 85 % line-coverage gate.
- CI: `.github/workflows/ci.yml` runs fmt, clippy -D, build and test on Windows, Linux and macOS, plus an `e2e-smoke` job on Linux under `xvfb-run` (`docs/plan/xplat.md`; owned by REL-b). A public remote exists now (N1), so these jobs can run.

## What is missing

Against the milestone scope:

- **Station backup as a single versioned archive.** Missing entirely: a format header, station JSON, content-hashed geometry, RAPID modules, controller settings, a manifest in one file, plus create / verify / restore. Today there is only a directory package with two files.
- **Self-contained backups.** A station linked to a controller backup stores only an absolute path to it (archive.rs:436-437). A backup that does not carry those files cannot survive "wipe workspace".
- **Precise tamper detection over every byte.** A flipped byte in tar padding, the end-of-archive blocks, or the checksum field's unchecked bytes is not detected today. A flipped byte in a manifest hash is reported against the file, not the manifest.
- **Atomic restore with an existing destination** (replace, rollback), crash recovery, and restore that verifies while it copies.
- **Fault-injection tests.**
- **Extraction hardening.**
  - Reserved names, ADS colons, trailing dot or space, NUL and control characters, case collisions, depth and entry caps, reading through links in `package::verify`.
  - Staging names that collide with user files and are then deleted (four places).
  - No size cap on `.ostation` load.
- **Engine commands** `backup.create`, `backup.verify`, `backup.restore`, `export.package`; a UI for them; E2E scenarios.
- **The acceptance E2E on the north-star demos.** Needs M4-d's station files and M4-c's canonical execution log.
- **Transfer package in the layout M6 uploads.** Modules in the controller's line-ending and encoding (CRLF, ISO 8859-1 as `write_program_tar` does), a listing M6 can drive, atomic create, an engine command.
- **A32.** Read the robot base frame from MOC.cfg, place the robot, fix the two FK sites, and tests with a synthetic MOC.cfg.
- **User guide.** A precise "what is and is not in a station backup" section (scope: "document exactly what is and is not included in the user guide").

## Facts

1. **The base frame is a parameter of the type Robot in the Motion topic.** Its parameters are Base Frame x, y, z, q1-q4 and Moved by. Source: *Technical reference manual - System parameters*, 3HAC050948-001 rev AD (RobotWare 6.16.03), p. 478, https://library.e.abb.com/public/87beb894aafd4a4a8e5ba0da8b774bc3/3HAC050948%20TRM%20System%20parameters%20RW%206-en.pdf (reached through `https://search.abb.com/library/Download.aspx?DocumentID=3HAC050948-001&LanguageCode=en&DocumentPartId=&Action=Launch`, whose HTML page links the PDF; printed page = PDF page). Quote: "1 In the Motion topic, choose the type Robot. 2 Select the robot to define the base frame for. 3 Edit the parameters defining the base frame: • Base Frame x • Base Frame y • Base Frame z • Base Frame q1 • Base Frame q2 • Base Frame q3 • Base Frame q4 • Base Frame Moved by". [confirmed]
2. **Meaning.** sysparam p. 478: "Normally, the base frame of the robot coincides with the world frame. However, the base frame can be moved relative to the world frame." and "CAUTION The programmed positions are always related to the world frame. Therefore, all positions are also moved, as seen from the robot." The figure on the same page labels floor mounted "(X, Y, Z, 1,0,0,0)", suspended case 1 "(X, Y, Z, 0,1,0,0)" and suspended case 2 "(X, Y, Z, 0,0,1,0)": q1 first, and no rotation = 1,0,0,0, so q1 is the scalar part. [confirmed]
3. **Position units are meters, range ±1000.** sysparam p. 811: "Base Frame x defines the x-direction of the base frame position in relation to the world frame (in meters)." and "A value between -1000 and 1000, specifying the relation in meters." [confirmed]
4. **Orientation is a quaternion, each component in [-1, 1].** sysparam p. 812: "Base Frame q1 defines the first quaternion (q1) of the base frame orientation in relation to the world frame." and "A value between -1 and 1 specifying the orientation." [confirmed]
5. **Moved by.** sysparam p. 813: "Base Frame Moved by defines the name of robot or single that moves the base frame of the robot." [confirmed]
6. **Robot instances.** sysparam p. 805: "Parameters of this type are used to define which joints the robot consists of and the base frame of the robot." and "A maximum of 8 instances of the type Robot can be configured in a system." p. 806: "Name defines the name of the robot." [confirmed]
7. **Defaults are not written.** sysparam p. 34: "A parameter with a default value will not be saved in the configuration file, but will be visible in the editors in RobotStudio and FlexPendant." p. 35: "A configuration parameter that is defined with a default value will not be listed in the configuration file." and "Configuration files and backups shall not be loaded into systems running an older RobotWare version than the one they were created in." [confirmed]
8. **The manual's display names are not the file's attribute names.** sysparam p. 206 (RMQ Max Message Size): "The only way to change the value is to edit the sys.cfg file by adding the attribute RmqMaxMsgSize with the desired value." [confirmed]
9. **MOC.cfg attribute names for the type Robot (corrected: this is the authoritative source).** *Application manual - Additional axes and standalone controller*, 3HAC051016-001 Revision N (© 2004-2026), sec. 8.18 "Robot", pp. 138-139, https://library.e.abb.com/public/f9cd425134f3450994aa29219b3d07fa/3HAC051016%20AM%20Additional%20axes%20and%20standalone%20controller%20RW%206-en.pdf (reached through `search.abb.com/library/Download.aspx?DocumentID=3HAC051016-001...`; the first pass's direct link answered 403). The table has columns "Cfg name / Parameter name / Description" and is headed "Parameters for non-ABB robots". Rows: "name Name", "use_robot_type Use Robot Type", "base_frame_pos_x Base Frame x Base frame position in respect of world frame coordinate system, x - direction (meters). Min.=1000, Max.=1000, Default=0." (the minus sign of -1000 is missing in the PDF; p. 811 gives -1000), "base_frame_pos_y Base Frame y", "base_frame_pos_z Base Frame z", "base_frame_orient_u0 Base Frame q1 ... first quaternion (q1). Min.=-1, Max.=1, Default=0.", "base_frame_orient_u1 Base Frame q2", "base_frame_orient_u2 Base Frame q3", "base_frame_orient_u3 Base Frame q4", and on p. 139 "base_frame_moved_by Base Frame Moved by Base Frame Moved by defines the name of robot or single that moves the base frame of the robot." So u0 = q1 (the scalar, Fact 2), u1..u3 = q2..q4.
10. **A second, older ABB source spells the position differently.** *Product manual FlexMT*, 3HAC051768-001 Revision - (© 2014), p. 62, sec. 3.5.1, https://library.e.abb.com/public/1cc6aa402a7c44679c4a5a49b6ae25b2/3HAC051768-en.pdf: "The following values were changed in the robot configuration (cf. MOC.CFG) in order to take inclination into account. • gravity_alpha, gravity_beta • base_frame_orient_u0, base_frame_orient_u1, base_frame_orient_u2, base_frame_orient_u3 • base_frame_x, base_frame_y, base_frame_z". This is a prose bullet list, not a parameter table; Fact 9 (a Cfg-name table, current revision) wins. [confirmed as quoted; corrected in weight: the first pass took `base_frame_x` as the primary spelling]
11. **MOC.cfg layout in ABB's own examples.** 3HAC051016-001 rev N p. 74: "Open moc.cfg in a text editor." followed by "ROBOT:" and "-name "ROB_11" -use_robot_type "ROB11_XYZ" -use_robot_calib "r11_uncalib"\" (a type line, lowercase `-name`, `\` continuation), matching the A33 layout `cfg.rs` reads.
12. **RAPID `orient`: q1 is the scalar part.** docs/decisions.md:857-860 (verified earlier from 3HAC050917-001 **rev AC** §3.50; the first pass wrote rev J): "`orient` §3.50: `[q1, q2, q3, q4]` with **q1 the scalar part**; `[1,0,0,0]` is no rotation". [corrected citation]
13. **What the one real MOC.cfg on file holds.** docs/decisions.md:1338-1347 (A32) records that the one real MOC.cfg inspected (a private sample, never committed; attribute names only) carries no base-frame attribute in its `ROBOT` section. [confirmed]
14. **Which robot a task moves (display names only).** *Application manual - MultiMove*, 3HAC050961-001 rev M, p. 26: "Use Mechanical Unit Group ... Defines which mechanical unit group is used for the task." and, for the type Mechanical Unit Group in the topic Controller, "Specifies the robot (with TCP), if there is any, in the mechanical unit group. Robot refers to the parameter Name for the type Mechanical Unit in the topic Motion." sysparam p. 676: "Use Robot defines which robot is part of the mechanical unit." The chain is task → Mechanical Unit Group (SYS.cfg) → Mechanical Unit (MOC.cfg) → Robot (MOC.cfg). The cfg attribute spellings of this chain were not found; see Assumptions.
15. **Windows names: reserved characters.** Microsoft Learn, "Naming Files, Paths, and Namespaces" (https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file). Reserved: "< (less than) > (greater than) : (colon) " (double quote) / (forward slash) \ (backslash) | (vertical bar or pipe) ? (question mark) * (asterisk)", "Integer value zero, sometimes referred to as the ASCII NUL character." and "Characters whose integer representations are in the range from 1 through 31, except for alternate data streams where these characters are allowed." [confirmed; corrected: the first pass left out NUL]
16. **Windows names: reserved device names.** Same page: "Do not use the following reserved names for the name of a file: CON, PRN, AUX, NUL, COM1, ... COM9, COM¹, COM², COM³, LPT1, ... LPT9, LPT¹, LPT², and LPT³. Also avoid these names followed immediately by an extension; for example, NUL.txt and NUL.tar.gz are both equivalent to NUL." and "Windows recognizes the 8-bit ISO/IEC 8859-1 superscript digits ¹, ², and ³ as digits and treats them as valid parts of COM# and LPT# device names, making them reserved in every directory." [confirmed]
17. **Windows names: trailing dot or space; case.** Same page: "Do not end a file or directory name with a space or a period. Although the underlying file system may support such names, the Windows shell and user interface does not." and "Do not assume case sensitivity. ... Note that NTFS supports POSIX semantics for case sensitivity but this is not the default behavior." [confirmed]
18. **`std::fs::rename`.** https://doc.rust-lang.org/std/fs/fn.rename.html: "This function currently corresponds to the rename function on Unix, and `MoveFileExW` with a fallback to `SetFileInformationByHandle` on Windows." "On Unix, when `from` is a directory and `to` exists, `to` must be an empty directory." "On Windows 10 version 1607 and above, the behavior is the same as Unix if the filesystem supports `FileRenameInfoEx`." "Otherwise on Windows, `from` can be anything but `to` must not be a directory." Errors include "`from` and `to` are on separate filesystems." Std source (https://raw.githubusercontent.com/rust-lang/rust/master/library/std/src/sys/fs/windows.rs, `rename`) passes `c::MOVEFILE_REPLACE_EXISTING` and `c::FILE_RENAME_FLAG_REPLACE_IF_EXISTS | c::FILE_RENAME_FLAG_POSIX_SEMANTICS`. Consequences: stage as a **sibling**; never rename onto an existing directory (remove an empty one first); a file rename replaces an existing file. [confirmed]
19. **Junctions are neither `is_dir()` nor `is_file()` under `symlink_metadata` (promoted from Assumptions).** Same std source: `FileType::new`: "let is_reparse_point = attributes & c::FILE_ATTRIBUTE_REPARSE_POINT != 0;" "let is_reparse_tag_name_surrogate = reparse_tag & 0x20000000 != 0;" "is_reparse_point && is_reparse_tag_name_surrogate"; `is_dir`: "!self.is_symlink && self.is_directory"; `is_file`: "!self.is_symlink && !self.is_directory"; lstat opens with `FILE_FLAG_OPEN_REPARSE_POINT`. MS-FSCC Reparse Tags (https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-fscc/c8e77b37-3909-4fe6-a4ea-2b9d423b1ee4): "IO_REPARSE_TAG_MOUNT_POINT 0xA0000003" and "N (1 bit): Name Surrogate bit." (0xA... has bit 0x20000000 set). [confirmed]
20. **`remove_dir_all` does not follow links.** https://doc.rust-lang.org/std/fs/fn.remove_dir_all.html: "This function does **not** follow symbolic links and it will simply remove the symbolic link itself." and "This function may return `io::ErrorKind::DirectoryNotEmpty` if the directory is concurrently written into, which typically indicates some contents were removed but not all." So removing `old` after a replace cannot delete files outside it through a junction, but can stop half way.
21. **RWS file upload.** RWS manual 3HAC050973-001 Revision M, https://developercenter.robotstudio.com/api/rwsApi/fs_file_upload_page.html: "/fileservice/{device|environment_variable|directory}/{file}", method "PUT", data "The file content", success "HTTP_OK(200), CREATED(201)". [confirmed]
22. **RWS module load.** Same manual, https://developercenter.robotstudio.com/api/rwsApi/rapid_task_loadmod_page.html: "/rw/rapid/tasks/{task}", "POST", "action=loadmod", "modulepath = {module_path}" (sample `-d "modulepath=$HOME/mymod.mod"` against `http://localhost/rw/rapid/tasks/T_ROB1?action=loadmod`), "replace = {true | false}" optional, default false; success "NO_CONTENT(204)". [confirmed] The M6 brief (`docs/plan/m6-rws.md`, "Input validation" and "Upload flow") owns the upload: its `RemotePath` is `$home/<file>` or `$HOME/<file>` with a plain file name (letters, digits, `_`, `-`, `.`; `.mod`/`.modx`/`.sys`/`.pgf`), **no sub-folders**.
23. **Repository facts.** The tar header checksum is the byte sum with the checksum field as spaces (`tar.rs:289-301`). The VC log is deterministic text without positions (`exec.rs:168`, log formats above). The TCP trace is in the base frame (`exec.rs:117-126`). The base is converted at `exec.rs:1360`. [confirmed]

## Assumptions / unverified

Assumption numbers: other briefs also claim "A41" (m2-robots, m6-rws). Log these under the next free numbers at implementation time; this brief calls them **A-moc** and **A-rename**.

- **A-moc: MOC.cfg base frame, the residue after Fact 9.**
  - The names come from a table headed "Parameters for non-ABB robots" (Fact 9). That ABB robots' ROBOT instances use the same cfg names is assumed: it is the same type Robot (sysparam §6.33) and the FlexMT manual (Fact 10) uses the same `base_frame_orient_u*` names for an ABB IRB robot. `base_frame_x/y/z` (Fact 10) is also accepted as a second spelling.
  - **Defaults.** The table prints "Default=0" in the `base_frame_orient_u0` row. Taken literally, a ROBOT instance with no orientation attributes would have the quaternion (0,0,0,0), which is not a rotation; the controller must treat that case somehow, and p. 478 says the base "Normally ... coincides with the world frame". Rule chosen: a missing component reads as 0 (the documented default, and Fact 7 says default values are not written); **all four missing** means no rotation (1,0,0,0). With this rule a file written with only `-base_frame_orient_u3 1` (u0 at its documented default 0) reads as 180° about Z, a unit quaternion. If u0's real default were 1, such a file would have norm √2 and is reported as an error, never guessed.
  - The base frame in the backup's MOC.cfg is assumed to be the one that applies to the cell's robot even when several ROBOT instances exist; with more than one, OpenStation takes the first and says so (the SYS.cfg/MOC.cfg chain of Fact 14 is not read; its attribute spellings were not found).
  - `base_frame_moved_by` set: OpenStation places the robot where MOC.cfg puts it and does not follow the moving unit (no track model).
  - Not verifiable here: the only real MOC.cfg on file has no base-frame attribute (Fact 13). How to verify: attribute names (no values) from the MOC.cfg of a cell whose base is moved, or a RobotStudio virtual controller with a moved base.
- **A32 narrowed, not retired.** When the ROBOT instance has no base-frame attribute, base = world. Rests on Facts 2 and 7 and the rule above. Retire A32 for the "absent" case when a VC or manual shows the absent-attribute case explicitly.
- **A-rename: rename retry on Windows.** Directory renames can fail transiently with access denied while an antivirus, indexer or sync client holds a handle; a workspace or repository may sit in a folder a sync client watches. The restore engine retries a failed rename 5 times (50, 100, 200, 400, 800 ms) before giving up and rolling back. Not from a Microsoft source; a defensive choice. Verify by running SC-M7-21 in `%TEMP%` (CI does this on every system) and once, locally on the development PC, inside a folder watched by a sync client.
- **Junction creation in tests.** `cmd /c mklink /J` without admin rights is not verified here, nor on CI's Windows runner. The junction test skips with a printed reason when `mklink` fails (never `#[ignore]`); the Unix symlink variant needs no special rights.
- **Unicode case folding.** NTFS compares names with its own upcase table; `str::to_lowercase` is a close but not identical stand-in. It may refuse a few pairs NTFS would accept (safe direction) and may miss exotic pairs (rare). Not verified against NTFS.
- **A29, A37, A38 are unchanged.** Whether a real controller restores an edited backup, loads exactly the indexed modules, or reads the `.pgf` is not touched by this work. The transfer package does not settle them.
- **Whether a controller loads LF-only modules** stays [UNVERIFIED] (decisions.md:503). The transfer package therefore writes CRLF.
- **The canonical execution log is M4-c's, not this brief's.** `docs/plan/m4-services.md` M4-c3 defines it: lines `{secs}.{micros:06} {seq} {kind} {routine} {where}[ {text}]` from integer virtual time, no wall clock, thread id, path or hash-order iteration; `ExecLog::canonical_text` joins them with `\n` and a trailing `\n`; the hash is `backup::sha256::hex_digest(canonical_text.as_bytes())`, returned by `controller.execlog hash=true` and readable in tests through `AppAutomation::last_exec_log_text()`. This brief relies on that design; SC-M7-19 still asserts that no log line contains the workspace path, so a regression in M4-c is caught here too.

## Approach

### A. Path safety shared by every extraction (`backup::safe_path`, new)

Reading archives into memory stays tolerant: `tar::parse` keeps accepting what RobotStudio writes, and real controller backups must keep opening. Every **write to disk** of a path that came from an archive or manifest goes through one checker:

```rust
pub struct Limits { pub max_archive_bytes: u64, pub max_entries: usize, pub max_file_bytes: u64,
                    pub max_total_bytes: u64, pub max_path_bytes: usize, pub max_depth: usize }
impl Limits { pub const DEFAULT: Limits = Limits { max_archive_bytes: 1 << 30, max_entries: 50_000,
    max_file_bytes: 1 << 30, max_total_bytes: 1 << 30, max_path_bytes: 240, max_depth: 32 }; }
pub enum PathProblem { Empty, Absolute, Drive, Parent, Colon, Reserved(String), TrailingDotOrSpace(String),
                       BadChar(char), TooLong(usize), TooDeep(usize), Duplicate(String), FileAndFolder(String) }
pub fn check(rel: &str, limits: &Limits) -> Result<(), PathProblem>   // '/'-separated relative path
pub fn check_all<'a>(paths: impl Iterator<Item = &'a str>, limits: &Limits) -> Result<(), (String, PathProblem)>
```

Every function that reads or writes with a cap takes `&Limits` (or a cap argument), so tests use small caps instead of gigabyte files.

`check` refuses, per component:

- `""`, `.`, `..`; a leading `/`;
- any `:` (drive letters and ADS);
- `\ < > " | ? *`, NUL and chars 1-31 (Fact 15);
- a trailing `.` or space (Fact 17);
- a reserved device stem, compared case-insensitively on the part before the first `.`: CON, PRN, AUX, NUL, COM1-9, LPT1-9, and COM/LPT followed by `\u{b9}`, `\u{b2}` or `\u{b3}` (Fact 16). Write these as escapes, not glyphs; see the house glyph rule.

It also enforces the byte length and depth limits.

`check_all` additionally refuses:

- two paths equal after `str::to_lowercase`, including exact duplicates;
- a path that is both a file and a parent folder of another.

Error messages name the path and the reason, for example: `entry "RAPID/x.mod:hidden" is not a safe file name here (a ':' would write a hidden stream on Windows)`.

The same checker applies on every platform so that archives stay portable.

`safe_path::check`, `tar::parse_strict` and `osbackup::open` are natural targets for the release brief's malformed-input tests (REL-a3, on the shared fuzz engine of decision D12); this brief adds no fuzzing of its own.

### B. Station backup format 1 (`backup::osbackup`, new; pure, no app types)

One uncompressed tar file, extension `.osbackup`, **always in the ustar dialect** (write with `tar::testkit::archive(members, Dialect::Ustar)`, not `tar::build`, which picks V7 for short paths). No timestamps anywhere: the same station gives the same bytes.

Member order:

1. `OSBACKUP.txt` (first);
2. all payload files (and directories, for empty folders of a controller backup folder), sorted;
3. `MANIFEST.sha256` (last);
4. then exactly two 512-byte zero blocks and end of file.

**Member names.** Tar names are bytes and the reader turns them into Latin-1 characters (`stored_path`), while the writer writes UTF-8: a non-ASCII name would not round-trip. In `.osbackup`, a member name holds only bytes 0x20-0x7E; every byte of the UTF-8 path outside that range, and `%` itself, is written as `%XX` (upper-case hex). The manifest lists the same encoded names. `open` decodes, then runs `safe_path` on the decoded names. A path whose encoded form exceeds the ustar fields (prefix 155 + name 100) is refused by `create` with the path named.

`OSBACKUP.txt` is UTF-8 `key: value` lines, unknown keys ignored:

```
format: openstation-station-backup
version: 1
created-by: OpenStation <crate version>
robotware: 6.10.01            (optional)
station: <file name of the .ostation>
note: This is an OpenStation station backup, not a RobotWare backup. It cannot be restored on a controller.
```

The `.osbackup` format version is its own sequence (starting at 1); it is not allocated from the `.ostation` `VERSION` sequence of decision D19.

`MANIFEST.sha256` (strict, so every byte matters):

- one `<64 lowercase hex>  <path>\n` line per member that is a file, **including `OSBACKUP.txt`**, sorted by path, no duplicates, LF only, no blank lines, no other whitespace; upper-case hex is an error (today's `package::read_manifest` lowercases it, which would let `a`→`A` pass);
- then a last line `<hex>  MANIFEST.sha256\n`, whose hex is the SHA-256 of every manifest byte before that line (the self-check).
- **This manifest syntax and its position as the last member are frozen for every future format version**, so that a reader can check integrity before it interprets the version.

```rust
pub const FORMAT: &str = "openstation-station-backup"; pub const VERSION: u32 = 1;
pub struct Header { pub version: u32, pub created_by: String, pub robotware: Option<String>, pub station: String }
pub fn create(header: &Header, files: &[(String, Vec<u8>)], dirs: &[String], limits: &Limits) -> Result<Vec<u8>, BackupError>;
pub struct Verified { /* private: header, files: BTreeMap<String, Vec<u8>>, dirs: Vec<String> */ } // getters; built only by open()
pub fn open(bytes: Vec<u8>, limits: &Limits) -> Result<Verified, BackupError>;
pub fn open_file(path: &Path, limits: &Limits) -> Result<Verified, BackupError>; // metadata().len() cap, then File + take(cap+1)
```

`open` is the single verification path. It runs the checks **in this order**, so that each flipped byte gets the message of the region it is in:

1. size cap; `TarArchive::parse_strict(bytes, limits)` (headers: checksum, then **canonical header**, see below; data padding zero; entry count);
2. the last member is `MANIFEST.sha256` and after its data come exactly 1024 zero bytes and end of file (`EndMarker`);
3. manifest syntax and self-check (`ManifestDamaged`);
4. every listed member's hash (`Tampered`), then set comparison (`Unlisted` / `Missing`);
5. the first member is `OSBACKUP.txt` with `format` = FORMAT (`NotABackup`); `version` ≤ VERSION (`NewerFormat`);
6. decoded names through `safe_path::check_all` (`UnsafePath`); geometry file names equal their own hash (`Tampered`).

**Canonical header check (second pass; closes the gap described under What exists).** The tar checksum alone does not cover the checksum field's NUL, its trailing byte, or pad characters that parse to the same number. In strict mode, after the checksum matches, re-render the header with `testkit::header(stored_name, size, typeflag, Dialect::Ustar)` (typeflag `b'0'` for files, `b'5'` for directories; any other type is refused) and require byte equality with the stored 512 bytes. Then any change to any header byte fails: outside the checksum field the byte sum changes (`HeaderDamaged`, checksum); inside it the re-rendered field differs (`HeaderDamaged`, not canonical).

| Region hit by a flipped byte | Detection | Message (BackupError) |
|---|---|---|
| a member header | checksum, else canonical re-render | `HeaderDamaged { entry, after: Option<String>, offset }`: "the backup is damaged at byte {offset}: entry {n}'s header does not match (the entry after {after})" |
| a payload file's data | manifest hash | `Tampered { path, expected, actual }`: "{path} was modified or corrupted (sha256 {actual}, the manifest says {expected})" |
| `OSBACKUP.txt` data | its manifest line (checked before the header is read) | `Tampered { path: "OSBACKUP.txt", .. }` |
| `MANIFEST.sha256` data, including a hash or path inside it | self-check line, or line syntax | `ManifestDamaged { line: Option<usize> }`: "the manifest itself is damaged (line {n})" |
| padding after a file's data | strict: padding must be zero | `Padding { path, offset }`: "bytes after the end of {path} at byte {offset} are not zero: the file was altered" |
| end-of-archive blocks | strict: exactly 1024 zero bytes after the manifest, then EOF | `EndMarker { offset }` |
| member present but not listed / listed but absent | set comparison | `Unlisted { path }` / `Missing { path }` |
| truncated | tar | `Truncated { entry }` |

Note for the end blocks: `parse_strict` must not read the end blocks as headers. Rule: `parse_strict` stops at the first all-zero block as `parse` does; step 2 then checks that the stop point is right after `MANIFEST.sha256`, that exactly 1024 bytes remain, and that they are all zero. A flipped byte inside the first end block makes that block non-zero, so `parse_strict` would try it as a header: make `parse_strict` take `last: Option<&str>` and, once the member named `last` has been read, hand the rest to the end-marker check instead of reading another header.

Also:

- `NotABackup` (first member is not `OSBACKUP.txt`, or `format` is wrong);
- `NewerFormat { found, supported }`;
- `TooLarge { what }` (limits);
- `UnsafePath { path, problem }` (from `safe_path::check_all`, applied in `open` so a bad archive is refused before any disk write);
- `Io`.

Plain `parse` gets only the entry-count limit, so controller backups are unaffected.

If `open_file` needs an incremental SHA-256 (`sha256::Hasher`), it is added to `backup/src/sha256.rs` with the comment `// Shared-primitive candidate: see docs/completion-plan.md (codec)` and pinned by the FIPS 180-4 examples already in that file (decision D11); otherwise `open_file` reads the capped file whole and calls `digest`.

### C. Atomic restore engine (`backup::restore`, new; used by station restore, `package::restore`, `irc5::export_dir`)

```rust
pub enum Existing { Refuse, Replace }
pub struct Tree<'a> { pub files: &'a BTreeMap<String, Vec<u8>>, pub dirs: &'a [String] }
#[doc(hidden)] #[derive(Clone, Copy)] pub enum Fault { None, AfterFiles(usize), BeforeSwap, BetweenRenames }
pub struct RestoreReport { pub files: usize, pub replaced: bool, pub leftover: Option<PathBuf> }
pub const MARKER: &str = ".openstation-restore";   // written into every restored folder
pub fn restore_tree(tree: &Tree<'_>, dest: &Path, existing: Existing, limits: &Limits, fault: Fault)
    -> Result<RestoreReport, RestoreError>;
pub fn recover(dest: &Path) -> Result<Option<String>, RestoreError>; // undo an interrupted swap; message for the user
```

Steps:

1. `safe_path::check_all` over every file and dir (and refuse a tree that itself contains `MARKER`).
2. If `dest` is a file, refuse. If `dest` is an **empty** directory, treat it as absent (it is removed with `fs::remove_dir`, which only removes empty folders, just before the final rename; Fact 18: never rename onto a directory). If `dest` is a non-empty directory:
   - `existing == Refuse` → refuse;
   - `existing == Replace` → allowed **only if `dest/MARKER` exists**, i.e. the folder is one OpenStation restored before. Otherwise refuse with "OpenStation only replaces a folder it restored itself; choose an empty or new folder". This keeps Replace from moving away and deleting an arbitrary folder (Documents, a project folder) chosen by mistake.
3. `create_dir_all(dest.parent())`.
4. Run `recover(dest)` first (step 8).
5. **Stage.** Create a sibling `.<name>.osrestore-<pid>-<n>` with `fs::create_dir`. On `AlreadyExists`, increment `n` up to 1000. A pre-existing folder is never reused or deleted, which fixes the data-loss pattern.
   - Write each file with `OpenOptions::new().write(true).create_new(true)`, then `write_all` and `sync_all`; then write `MARKER` (one line: format and version).
   - Fault `AfterFiles(k)` returns an injected error after k files.
   - Then re-read every written file and compare its bytes, which catches disk and scanner interference.
6. **No existing dest.** `rename(stage, dest)`, with retry per A-rename.
7. **Existing dest, `Replace`.**
   - Write a journal `.<name>.osrestore.journal` (`create_new`, `sync_all`) containing `stage: …` and `old: .<name>.osold-<pid>-<n>` (the `old` name chosen like the stage name, must not exist).
   - `rename(dest, old)` (fault `BeforeSwap` fires before this). Fault `BetweenRenames` fires next.
   - `rename(stage, dest)`.
   - If that second rename fails, `rename(old, dest)` back, remove the stage, remove the journal, and return the error. Dest is untouched.
   - On success, remove the journal, then `remove_dir_all(old)` (does not follow links, Fact 20). If that fails, report `leftover: Some(old)`; the restore is still complete.
8. **`recover(dest)`.** If a journal exists:
   - dest missing and old present → rename old back to dest and delete the stage;
   - dest present → delete the stage and old (only the two names the journal lists);
   - then delete the journal.
   It is also called when the app starts a restore and by `backup.restore`. Stage folders from a crash **before** the journal (step 5) stay as litter and are listed in the result's notes; they are never deleted automatically.
9. On any error before the swap, `remove_dir_all(stage)`. The stage is our own fresh folder.

This engine is the plan's one folder-level atomic writer (critic item S16: files go through the app's `fsutil::write_atomic`, folders through `backup::restore`). The backup crate cannot depend on the app, so `irc5::write_atomically` keeps its own unique-name file staging (M7-a1).

Alternatives rejected:

- Restoring file by file into dest with per-file backups: not atomic for the folder as a whole.
- Replacing any non-empty folder: too easy to lose a user's folder; the marker rule is enough for "restore over my earlier restore".
- A Windows transactional file system (TxF): deprecated by Microsoft (not re-verified this pass); and `windows-sys` FFI would add an `unsafe` site for no gain over rename.

### D. App: station backup (`crates/openstation-app/src/station_backup.rs`, new)

What "workspace" means: the files a station needs to reopen and run identically.

- The `.ostation`;
- the linked controller backup (folder or `.tar`) when one is open;
- the run settings that change the log (`RunSettings`, imported.rs:646).

It is **not** the user's OpenStation settings folder.

**Controller content comes from memory, not from `origin` on disk.** `ImportedCell` holds its `Irc5Backup` (imported.rs:1120), which keeps the original files and, for a `.tar`, the original `TarArchive` bytes. Add `Irc5Backup::source(&self) -> Source<'_>` with `enum Source<'a> { Tar(&'a [u8]), Folder { files: &'a BTreeMap<String, Vec<u8>>, dirs: &'a [String] } }` (folder paths relative to the folder that was opened, i.e. with `prefix` put back). The module edits are already in the station JSON (`backup.edits`). This works even when `origin` was moved after opening, and it cannot pick up a file changed on disk since.

Archive layout inside `.osbackup`:

```
OSBACKUP.txt
station/station.json            .ostation text with meshes[i] replaced by {"geometry":"<hex>"} and backup.origin = "controller/<name>"
geometry/<hex>.json             one file per distinct mesh object (jsonio text); <hex> = sha256 of the file: content-addressed, deduplicated
rapid/<TASK>/<Module>.mod       station: what the code export writes (sync_to_rapid / rapid_for_export); backup: every module of the motion task, current text, its own encoding
controller/<name>.tar           the linked backup's .tar, byte for byte, or
controller/<name>/...           the linked backup folder's files and empty folders
settings/simulation.txt         key: value lines for RunSettings (entry, start_joints, speed_override, warm_start) and the station's scripted inputs (M4-a3's io section) when present
MANIFEST.sha256
```

`split` and `join` treat the station JSON generically (they only touch `meshes[i]` and `backup.origin`), so they keep working across the `.ostation` versions that M2-d3, M3-b4, M4-d1 and M5-a2 introduce (decision D19). The station's own `VERSION` passes through unchanged.

```rust
pub struct CreateSummary { pub files: usize, pub geometry: usize, pub controller_files: usize, pub bytes: u64 }
pub fn create(state: &AppState, run: &RunSettings, dest: &Path) -> Result<CreateSummary, String>;     // fsutil::write_atomic
pub struct Checked { pub header: backup::osbackup::Header, pub files: usize, pub geometry: usize, pub has_controller: bool }
pub fn verify(path: &Path) -> Result<Checked, String>;
pub struct Restored { pub station: PathBuf, pub controller: Option<PathBuf>, pub run: RunSettings, pub replaced: bool, pub notes: Vec<String> }
pub fn restore(path: &Path, to: &Path, replace: bool) -> Result<Restored, String>;
fn split(ostation: &str) -> Result<(String, Vec<(String, Vec<u8>)>), String>;      // station.json + geometry files
fn join(station_json: &str, geometry: &BTreeMap<String, Vec<u8>>, origin: Option<&Path>) -> Result<String, String>;
```

`create` writes the archive bytes with `fsutil::write_atomic` (unique temp sibling, `create_new`, `sync_all`, rename; a file rename replaces an existing `.osbackup`, Fact 18).

Restore writes, all through one `restore_tree` call so the whole folder appears atomically:

- `<to>/<station>.ostation`: `join` inlines the meshes and rewrites `backup.origin` to the absolute `<to>/controller/<name>`;
- `<to>/controller/<name>…`.

`rapid/` and `settings/` are verified but not written into the workspace:

- `settings/` comes back as `Restored::run`; `backup.restore open=true` makes it the app's run settings;
- `rapid/` is compared with what the restored station generates, and a difference becomes a note.

`join(split(t)) == t` must hold byte for byte when origin is unchanged, because jsonio's write is deterministic (archive.rs:6-8). Test it; do not assume it.

**Engine commands** (`api/commands.rs`, "Files" section; the window calls these, decision D28 makes this brief their owner):

| Command | Parameters | Spec kind (D15) | Agent lists until `kind` exists | Owner package |
|---|---|---|---|---|
| `backup.create` | `path=<file.osbackup>` (File, required), `controller=true` (Bool; see Question 1) | File | `always_asks` | M7-a5 |
| `backup.verify` | `path=<file>` (File, required); rows = header fields and counts; precise error text from `BackupError` | File | `always_asks` | M7-a5 |
| `backup.restore` | `path=<file>` (File), `to=<folder>` (File), `replace=false`, `open=true`; `edits:true`, `reloaded:true` when opened; `replace=true` is needed for a non-empty `to` and only works on a folder with the restore marker | File | `always_asks`, `destructive` (it replaces the station when `open=true`) | M7-a5 |
| `export.package` | `path=<folder>` (File, required): what File > Export transfer package does | File | `always_asks` | M7-a7 |

All four refuse lists; their parameters are single paths. If `api::Spec` has its `kind` field when the owning package lands, set `kind: File` (and keep `backup.restore` in `destructive`); if not, add the names to the append-only `agent::always_asks` list (agent.rs:71-84). For threading, route them as `open` and `export.backup` are routed in `ui/tasks.rs` (`ON_THE_WINDOW`, extend the array length); if create or restore is slow on a large controller backup, run the file work as a background task with progress (the `ui/tasks.rs` rule) and apply the opened station on the window thread, as opening a backup already does.

**Window (M7-a8).** File menu gets "Back up station…" (Save dialog, `.osbackup`), "Restore station backup…" (Open dialog, then folder dialog; a non-empty folder that OpenStation restored before asks Replace / Choose another folder / Cancel; any other non-empty folder only offers Choose another folder / Cancel) and "Verify backup…". Each runs the engine command above. Strings go in i18n.rs with keys `MenuBackupCreate`, `MenuBackupRestore`, `MenuBackupVerify`, `DialogBackup*`, `BackupDone`, `BackupRestored`, `BackupReplaceAsk`. No "→", "▸", curly quotes or "²" in them. The same menu entries work for a station, a backup and an `.ostation` (one window). Where `ui::testkit::Headless` (M2-a5, critic item S12) exists, the Replace question is tested through it instead of a screenshot.

### E. MOC base frame (A32 → A-moc)

Add to `backup::cfg`:

```rust
pub struct BaseFrame { pub robot: String, pub pos_m: [f64; 3], pub quat_wxyz: [f64; 4], pub moved_by: Option<String>, pub unread: Vec<String> }
pub enum BaseFrameError { NotFinite(String), BadQuaternion { norm: f64 }, OutOfRange(String) }
pub fn robot_base_frames(moc: &CfgFile) -> Vec<Result<BaseFrame, (String, BaseFrameError)>>
```

For each `ROBOT` instance (Fact 11 layout):

- `robot` = `-name`.
- Position: `base_frame_pos_x` (Fact 9), else `base_frame_x` (Fact 10); likewise y, z; a missing attribute means 0 (documented default, Fact 9).
- Orientation: `base_frame_orient_u0..u3` → (w, x, y, z) = (u0, u1, u2, u3) (Facts 2, 9). A missing component means 0 (documented default); **all four missing** means (1,0,0,0) (A-moc). Then the norm must be within 1e-3 of 1 (else `BadQuaternion`), then normalize.
- Validation: each position value finite and in [-1000, 1000] m (Fact 3); each u finite and in [-1, 1] (Fact 4).
- `moved_by` = `base_frame_moved_by` when present (Fact 9).
- Any other attribute starting `base_frame` goes into `unread`.

In `imported.rs::from_backup`, replace `Pose::IDENTITY`:

1. Read `SYSPAR/MOC.cfg` (`backup.file`, case-insensitive like the EIO read).
2. Pick the instance: exactly one → it. Several → the first, with a note listing the names (A-moc; ROBOT instances are at most 8, Fact 6).
3. `base = Pose { translation: DVec3::from(pos_m) * 1000.0 (mm), rotation: DQuat::from_xyzw(u1, u2, u3, u0) }`.
4. Notes:
   - none found: "The robot base is at the world origin: MOC.cfg sets no base frame, which means the default (assumption A32)";
   - found: "The robot base is placed from MOC.cfg: X … Y … Z … mm, turned … (MOC.cfg names per the Additional axes manual; assumption A-moc)";
   - `moved_by`: "The robot base is moved by {unit}; OpenStation places it where MOC.cfg puts it and does not follow the unit";
   - `unread`: "MOC.cfg has base-frame settings OpenStation does not read ({names}); world positions shown may be offset";
   - error: identity plus a note naming the attribute.

Effect: the robot is drawn at the base (`state.rs:239`). The VC converts world targets with `base⁻¹` (`exec.rs:1360`; Fact 2: "programmed positions are always related to the world frame"). Reach preflight, `flange_with` users, optimizer, edge paths, insights and the trace already use `cell.base`. M2-d3 (`docs/plan/m2-robots.md`) moves the robot model to a description from `station_model::robots` (decision D4); the base stays a separate `Pose` on the cell and is not part of the description.

Fix the two FK sites:

- `imported.rs:1946`: add `base: Pose` to `build(...)` (imported.rs:1496) and to `Placing` (1851); pass `base` at the three call sites (1285 with the new base, 1434 and 1491 with `self.base`/the cell's base). Then `ctx.base.compose(fk::flange_pose(ctx.robot, &j)).compose(tool.tframe)`.
- `imported.rs:3656`: `let from = self.base.compose(fk::flange_pose(&self.robot, p)).compose(tool.tframe);` because `follow_path` takes world poses and converts them through `flange_with`.

Also grep `flange_pose(`, `tcp_trace`, `.pos` and `world` across `imported*`, `cellpaths.rs`, `codesync.rs`, `reach.rs` and `ui/cell*` for base-frame/world mixing (second-pass grep of `flange_pose(`: `collision.rs:87,160`, `reach.rs:275`, `robot.rs:401`, `ui/movewin.rs:1079`, `workflow.rs:946` already compose a base; `imported.rs:887-889` is a relative angle). MoveAbsJ joints themselves are base-independent.

Never writes MOC.cfg (cfg.rs contract).

### F. Transfer package for M6 (scope bullet 2; critic item U8)

Today, `<module>_package/` holds `RAPID/TASK1/PROGMOD/<module>.mod`, `station.ostation`, `MANIFEST.sha256` and `PACKAGE.txt`.

**The layout (both this brief and `docs/plan/m6-rws.md` M6-c2 name exactly these files):**

```
<Module>_package/
  PACKAGE.txt                          backup::package's description file (unchanged)
  MANIFEST.sha256                      backup::package's manifest over every file below
  TRANSFER.txt                         task: T_ROB1, then one "module: <rel path>" line per module, in load order
  RAPID/TASK1/PROGMOD/<Module>.mod     written as write_program_tar writes it: built clean first, CRLF, ISO 8859-1
  RAPID/TASK1/PROGMOD/<Module>.pgf     the program file (A38); not listed in TRANSFER.txt
  station.ostation                     until M7-a5 lands; then station.osbackup (the full station archive) in its place
```

- `TRANSFER.txt`: `task: T_ROB1` (the task name in the RWS loadmod sample, Fact 22), then one `module: RAPID/TASK1/PROGMOD/<file>` line per module in load order; every `<file>` must be a plain name M6's `RemotePath` accepts (Fact 22: letters, digits, `_`, `-`, `.`, extension `.mod`/`.modx`/`.sys`/`.pgf`), else export refuses with the name. Only `module:` lines are uploaded and loaded; the `.pgf` stays in the package for a manual program load (A38 unchanged).
- Created atomically: the files are assembled in memory, then written through one `restore_tree(.., Existing::Refuse, ..)` call, so the package folder appears whole or not at all.
- Engine command `export.package path=<folder>` (table in D); File > "Export transfer package…" calls it.

Export `backup::package::transfer_list(dir) -> Result<Vec<(String /*task*/, String /*rel path*/)>, PackageError>`. It verifies the package first (manifest, links refused, limits; M7-a1) and then reads `TRANSFER.txt`.

**M6's side (owned by `docs/plan/m6-rws.md` M6-c2, not built here).** M6-c2 adds `controller.load package=<folder>`, which calls `transfer_list` and, for each listed module, M6's `upload_and_load`: `PUT /fileservice/<RemotePath>` (Fact 21) to the plain file name, then `POST /rw/rapid/tasks/<task>?action=loadmod` with `modulepath=<RemotePath>` and `replace=true` (Fact 22), using the M6 brief's spellings (`$home` for the file service, `$HOME` for loadmod, as their samples write them); no sub-folders (M6's `RemotePath` refuses them). M6-c2's SC-M6-01 gains the step: `export.package` then `controller.load package=` against the mock, asserting the mock received each listed file's bytes. That is why M7-a7 must land before M6-c2 (Work packages, order).

The restore-to-an-older-RobotWare refusal (ADR-009 point 5; sysparam p. 35, Fact 7) belongs to the M6 transfer: compare `OSBACKUP.txt robotware` with the controller's version.

### G. Network, processes and CI

- No package here adds a network or process site in `src`: no socket, no HTTP call, no `Command::new`. Nothing needs a `netguard` purpose (decision D6). The junction test's `cmd /c mklink /J` runs inside a `#[cfg(test)]` module, which `tests/network_sites.rs` skips by design.
- CI (`.github/workflows/ci.yml`, N1/N3): every unit test, `tests/api_engine.rs` test and E2E scenario named below runs in the `test` job on Windows, Linux and macOS, with fmt and clippy -D. Exceptions: `verify_refuses_link_inside_package` and `locked_file_in_dest_keeps_invariant` are `cfg(windows)` (Windows runner only); `verify_refuses_symlink_inside_package` is `cfg(unix)` (Linux and macOS runners). The rename-onto-empty-directory path differs by system (Fact 18), so the Linux and macOS runs are what verify the Unix side of the restore engine.
- Before pushing, `cfg(windows)` code (the share-mode lock, the junction test) can also be clippy-checked for the Linux and macOS targets on the development PC (decision D9).
- Local only: `openstation.cmd smoke` and `doctor` on the development PC (Windows, no C compiler, no admin rights); SC-M7-21 once in a folder a sync client watches (A-rename); opening real controller backups kept outside the repository (counts only, never identifiers). The 85 % line-coverage reading for the `backup` crate is taken with the coverage script M1-a5 creates (`scripts/coverage.ps1`), run by REL-a6.

## Work packages

**Order and waves** (the critic's wave list, adjusted for the transfer package):

- M7-a1 → M7-a4 in wave 5 (App lane A1).
- M7-a2 → M7-a3 in wave 6 (small-crate lane; backup crate only).
- M7-a7 after M7-a3 and **before M6-c2** (wave 21). The integrator places it in an App lane in any wave from 7 to 20 that has no other `archive.rs` package (critic item F3). Moving it here from wave 22 is needed because M6-c2 consumes its layout (U8); its old dependency on the station archive now sits in M7-a5.
- M7-a5 → M7-a8 → M7-a6 in wave 22 (App lane A1), after M4-c3, M4-d2 and M4-d3.

Shared files: `archive.rs` (M7-a1 load cap, M7-a7 and M7-a5 `export_package`) is never shared with another `archive.rs` package in one wave (F3; M2-b6 also reads the loader for its load-time work); `imported.rs` (M7-a4, M7-a5) and `ui/tasks.rs` (M7-a5) stay in the serial spine lane (F11, F20); `agent.rs` lists, `api/commands.rs` SPECS, `i18n.rs`, `tests/api_engine.rs` and `tests/e2e_scenarios.rs` are append-only registry files (F6, F7); `ui/shell.rs` (M7-a8) is a menu entry (F9).

Every package keeps `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check` and the 85 % line coverage of the `backup` crate (docs/testing.md:10), and finishes with `openstation.cmd smoke` and `doctor`. CI coverage per test: section G.

### M7-a1 Extraction hardening (M, backup crate + App; builds the app)

Files: add `backup/src/safe_path.rs`; change `tar.rs`, `irc5.rs`, `package.rs`, `lib.rs`; `openstation-app/src/archive.rs` (load cap), `workflow.rs:676-684`; add `openstation-app/src/fsutil.rs` if it does not exist yet.

Steps:

1. `safe_path` (Approach A).
2. Entry-count limit in `tar::parse` (`parse_limited(bytes, &Limits)`; `parse` = `parse_limited(.., &Limits::DEFAULT)`).
3. `irc5`:
   - `from_tar_bytes` checks `bytes.len()` against the limit;
   - `read_tree` reads with `File::open(..).take(remaining+1)` and counts dirs toward `MAX_FILES`; caps come from a `&Limits` argument (internal `read_tree_limited`) so tests use small caps;
   - `write_tree`/`export_dir` run `check_all` before writing and use unique staging names (`create_dir` / `create_new`, never delete a pre-existing path);
   - `write_atomically` does the same.
4. `package`:
   - manifest paths go through `check_all`;
   - `verify` uses `symlink_metadata`, refuses links and junctions ("{path} is a link; packages hold plain files only") and applies the size and count limits;
   - `restore`: stop deleting a pre-existing `<dest>.partial` now; M7-a3 then turns it into "read + hash + compare + write" through `restore_tree`.
5. `fsutil::write_atomic(path, bytes) -> io::Result<()>` (shared item S16; the signature `docs/plan/m2-perf.md` M2-b4 expects): a temp sibling `.<name>.ostmp-<pid>-<n>` opened with `create_new` (n incremented on `AlreadyExists`, so a user's file is never reused or deleted), `write_all`, `sync_all`, `rename` onto `path` (replaces an existing file, Fact 18); on failure it removes only its own temp. If M2-b4 has already created the file, use it and add the unique-name rule only if missing.
6. `archive::load_file`: refuse files over 1 GiB with a message (`load_file_capped(path, cap)` inside, tested with a small cap).
7. `write_program_tar`: write through `fsutil::write_atomic` instead of the fixed `tar.partial` name.

Unit tests:

- `safe_path::tests::{reserved_names_refused, superscript_com_lpt_refused, colon_and_ads_refused, trailing_dot_space_refused, nul_and_control_chars_refused, case_collision_refused, file_and_folder_conflict_refused, depth_and_length_limits, ordinary_controller_paths_accepted}` (the last uses the layout names from `irc5.rs` tests: `RAPID/TASK1/PROGMOD/…`, `HOME/New folder/`).
- `tar::tests::too_many_entries_refused`.
- `irc5::tests::{export_refuses_unsafe_names_before_writing, export_never_deletes_existing_partial, folder_cap_counts_bytes_read_not_metadata}` (small cap via `read_tree_limited`).
- `package::tests::{verify_refuses_link_inside_package (cfg(windows), junction via mklink /J; skip with a printed reason if mklink fails, never #[ignore]), verify_refuses_symlink_inside_package (cfg(unix), std::os::unix::fs::symlink), restore_never_deletes_existing_partial, manifest_case_collision_refused}`.
- `archive::tests::oversize_file_refused` (cap of 1 KiB, a 2 KiB file; no gigabyte files).
- `fsutil::tests::{write_atomic_replaces_whole_and_leaves_no_temp, write_atomic_skips_existing_temp_name}`.
- `workflow` tests for `write_program_tar` stay green (the existing program-package test).

Local check: if real controller backups are available on the development PC (outside the repository, never committed), they still open; report counts only, never identifiers.

### M7-a2 Station backup format (M, backup crate only) - depends on M7-a1

Files: add `backup/src/osbackup.rs`; `tar.rs` (`parse_strict(bytes, &Limits, last: Option<&str>)` with byte offsets and the canonical header check; `testkit` stays the single writer); `sha256.rs` (optional `Hasher` for `open_file`; only if needed, marked as a shared-primitive candidate, Approach B).

Unit tests:

- `osbackup::tests::{round_trip, header_first_manifest_last, always_ustar, newer_format_refused, not_a_backup_refused, unlisted_and_missing_named, manifest_self_check, manifest_uppercase_hex_refused, non_ascii_names_round_trip, too_long_encoded_name_refused}`.
- `every_single_flipped_byte_is_rejected`: build a ~6 KB archive with at least one file whose length is not a multiple of 512, one directory member and one non-ASCII name; for **every** offset, XOR 0x01, `open` must return `Err`; repeat for XOR 0x20 (space ↔ NUL, the case the plain checksum misses) and XOR 0xFF. This test fails on a checksum-only design, which is the point.
- `each_region_gives_its_message`: one flip per table row, including byte 155 and byte 154 of a header's checksum field; assert the variant and that the message names the path or offset.
- `tar::tests::{strict_padding_and_end_marker, strict_canonical_header}`.
- If `Hasher` is added: `sha256::tests::hasher_matches_digest_on_fips_examples` (incremental input split at every byte of the FIPS 180-4 messages).

### M7-a3 Atomic restore engine (M, backup crate only) - depends on M7-a1

Files: add `backup/src/restore.rs`; rewire `package::restore` and `irc5::export_dir` onto it (`irc5::export_dir` keeps `Existing::Refuse`).

Unit tests in `restore::tests`:

- `fresh_destination_appears_complete`
- `empty_existing_destination_is_used`
- `existing_destination_refused_by_default`
- `replace_refused_without_marker` (a non-empty folder with no `MARKER` stays byte-identical)
- `replace_swaps_and_removes_old` (dest made by an earlier `restore_tree`)
- `fault_after_files_leaves_dest_untouched_and_no_stage`
- `fault_before_swap_leaves_dest_untouched`
- `fault_between_renames_then_recover_restores_old`
- `pre_existing_stage_name_is_skipped_not_deleted`
- `unsafe_tree_refused_before_any_write`
- `dest_is_a_file_refused`
- `written_bytes_reverified`
- `locked_file_in_dest_keeps_invariant`: Windows; a file in dest opened with `std::os::windows::fs::OpenOptionsExt::share_mode(0)`. Assert that either the replace succeeded completely or dest is byte-identical to before, and no stage remains. Do not assert which one happened.

Existing `package::tests` (round trip, flipped byte named, never overwrites) and `irc5` export tests stay green on the new engine.

Tests use `std::env::temp_dir()` scratch folders with pid + thread id, never a real user folder.

### M7-a4 MOC base frame (M, backup + App; builds the app) - no package dependency; serial on `imported.rs` after M2-d3 and M3-c4; closes A32 for the "absent" case

Files: `backup/src/cfg.rs` (`robot_base_frames`); `openstation-app/src/imported.rs` (from_backup, `build`/`Placing` base, the MoveAbsJ draw site, the auto-configure site); `i18n.rs` (if the notes are UI strings); `docs/decisions.md` (A32 narrowed; A-moc with Facts 1-11 and the "Default=0" reading); e2e scenario file `SC-M7-22-robot-base-from-moc-cfg.md`.

Steps: Approach E. Add a `MOC_CFG` const next to `EIO_CFG` (imported.rs:62). Add a test-only writer (or an optional `moc` argument to `write_sample_backup`, imported.rs:4221) so tests can write a synthetic MOC.cfg.

Unit tests:

- `cfg::tests::{base_frame_read_meters_and_quaternion, absent_means_identity, missing_components_default_to_zero, non_unit_quaternion_refused, out_of_range_refused, both_position_spellings_accepted, unknown_base_frame_attribute_listed, moved_by_reported, several_robots_listed}`. Use synthetic text such as:

  ```
  MOC:CFG_1.0:6:0::
  ROBOT:
        -name "ROB_1" -use_robot_type "ROB1_X"\
        -base_frame_pos_x 1.5 -base_frame_pos_y -0.25 -base_frame_pos_z 0.1\
        -base_frame_orient_u0 0.7071068 -base_frame_orient_u3 0.7071068
  ```

  `ROB1_X`, the numbers and the robot name are invented. Under the rule above, u1 and u2 read as 0, giving 90° about Z. `missing_components_default_to_zero`: only `-base_frame_orient_u3 1` gives 180° about Z. `non_unit_quaternion_refused`: `-base_frame_orient_u0 1 -base_frame_orient_u3 1`.
- `imported::tests::{moved_base_places_robot_and_targets_reach_same, absent_base_note_says_default, moveabsj_end_pose_drawn_in_world, auto_configure_unchanged_by_matching_base}`.
  - Build the sample cell twice: once plain, once with a MOC.cfg that moves the base by (1500, -250, 100) mm and turns it 90° about Z.
  - In the twin, apply the same transform to every work object's `uframe` in the module text **and** to every robtarget used with `wobj0` (no work object), so that the robot-relative geometry is unchanged. Check the sample first; if it uses a stationary tool, leave that routine out.
  - Assert: the logs are equal (they hold names and times to 3 decimals only; if a rounding boundary flips a digit, change the offsets rather than loosen the test); final joints within 1e-9 rad; `cell.base` as expected; preflight reach unchanged; insights' world TCP trace = base transform of the plain trace within 1e-6 mm; the MoveAbsJ end pose drawn in world moves by the base.
  - Then a run with the base moved but work objects not moved: the log or the reach report differs and the note mentions MOC.cfg.

E2E: **SC-M7-22 "The robot base comes from the backup's MOC.cfg"**

- GIVEN the synthetic sample backup with a MOC.cfg moving the base, and its twin with matching work objects and wobj0 targets.
- WHEN each is opened through the hook, built and simulated.
- THEN:
  - the robot entity stands at the base pose;
  - both runs produce identical logs and final joints (1e-9 rad);
  - the cell notes name MOC.cfg;
  - a MOC.cfg with no base attributes gives the identity and the "default" note;
  - a non-unit quaternion gives the identity and a note naming the attribute.

Test: `e2e_scenarios.rs::sc_m7_22_robot_base_from_moc_cfg`.

Docs: USER_GUIDE "What is not verified yet" bullet for A32 rewritten; SC-M7-02's honesty line updated; roadmap row and CHANGELOG.

### M7-a7 Transfer package for M6 (M, backup + App; builds the app) - depends on M7-a1, M7-a3; must land before M6-c2

Files: `archive.rs::export_package` (layout of Approach F, written through `restore_tree`), `backup/src/package.rs` (`transfer_list`), `api/commands.rs` (`export.package`), `agent.rs` (`always_asks`, unless `Spec::kind` exists), `ui/shell.rs` (the existing menu entry calls the command), `i18n.rs` (label text), `tests/api_engine.rs`, `tests/e2e_scenarios.rs` (SC-M7-01), `e2e/scenarios/SC-M7-01-*.md`. The `.mod` encoder is the one `write_program_tar` uses (reuse, do not copy).

Steps: Approach F, with `station.ostation` still in the package (M7-a5 swaps it for `station.osbackup`).

Tests:

- `package::tests::{transfer_list_reads_order_after_verify, transfer_list_refuses_subfolder_or_bad_name, transfer_list_refuses_tampered_package}`.
- `archive::tests::{package_module_is_crlf_latin1, package_has_pgf_not_listed_in_transfer}`.
- `tests/api_engine.rs::export_package_command` (writes the folder; `fails()` on an existing non-empty folder and on a list of paths) and `export_package_always_asks`.
- Extend SC-M7-01. GIVEN as before. THEN, additionally: the package holds exactly the files of Approach F; `transfer_list` returns T_ROB1 and the module; the module bytes use CRLF and decode as ISO 8859-1; the station file in it reloads and its log equals the original.

Docs: SC-M7-01 file, USER_GUIDE transfer bullet (`USER_GUIDE.md:1342-1348`), roadmap row and CHANGELOG. The M6 side (`controller.load package=`, the SC-M6-01 step) is M6-c2's work, named in Approach F.

### M7-a5 Station backup: module, engine commands, E2E (M, App; builds the app) - depends on M7-a2, M7-a3, M7-a7; uses M4-c3's canonical log

Files: add `openstation-app/src/station_backup.rs`; change `api/commands.rs` (`backup.create|verify|restore`), `agent.rs` (`always_asks`, `destructive`, unless `Spec::kind` exists), `ui/tasks.rs` (`ON_THE_WINDOW`), `backup/src/irc5.rs` (`source()`), `imported.rs` (an accessor for the cell's `Irc5Backup` if none exists), `archive.rs::export_package` (`station.osbackup` in place of `station.ostation`, Approach F), `lib.rs`; e2e scenario files SC-M7-19 (first form), SC-M7-20, SC-M7-21 and their tests.

Unit tests:

- `station_backup::tests::{split_join_is_byte_identical_demo, split_join_step_plate_station, meshes_deduplicated_by_content, linked_folder_backup_included_and_origin_rewritten, linked_tar_backup_byte_identical, controller_taken_from_memory_after_origin_removed, settings_round_trip, rapid_copy_matches_generated, restore_into_nonempty_needs_replace_and_marker}`.

`tests/api_engine.rs`:

- `backup_commands_create_verify_restore`: create, verify rows, restore with `open=true`, and `fails()` on a non-empty `to` without `replace=true`, and on a non-empty unmarked `to` with `replace=true`.
- `backup_commands_always_ask` (agent: the three names ask in every mode; `backup.restore` is destructive).

E2E (all in `tests/e2e_scenarios.rs`; simulations through the `simulate` engine command, which calls `program::run_station` for stations, decision D20):

- **SC-M7-19, first form (demo station and the synthetic sample cell).** GIVEN / WHEN / THEN as in M7-a6, on the demo station and on the synthetic sample backup linked to a station. Test: `sc_m7_19_northstar_backup_wipe_restore_runs_hash_identical` (decision D30); M7-a6 extends the same test to the north-star stations.
- **SC-M7-20 "One flipped byte in a station backup is rejected with a precise message"**. Test: `sc_m7_20_flipped_byte_rejected_precisely`.
  - GIVEN a `.osbackup` made by `backup.create` from the demo station.
  - WHEN one byte is flipped in, in turn: a geometry file's data, the station.json data, a member header (a name byte, and the checksum field's trailing byte), the manifest, the padding after a file, and the end marker.
  - THEN:
    - `backup.verify` fails with the expected message, naming the file or the byte offset;
    - `backup.restore` fails with the same message;
    - the target folder does not exist afterwards;
    - an existing (marked) target folder is byte-identical afterwards;
    - the unmodified file still verifies.
- **SC-M7-21 "A restore completes or leaves everything as it was"**. Test: `sc_m7_21_restore_all_or_nothing`.
  - GIVEN a workspace folder made by an earlier restore (so it carries the marker) and a `.osbackup` of a different station.
  - WHEN `restore_tree` is driven with each `Fault`, and once more with a real lock on a file in the workspace (Windows only).
  - THEN after each failure the workspace is byte-identical (tree comparison, as in `e2e_scenarios.rs` SC-M7-01) and no `.osrestore-*` folder remains. After `BetweenRenames`, `recover` brings the old workspace back. A successful replace leaves only the restored files plus the marker. A non-empty folder without the marker is refused and untouched.
- SC-M7-01 (from M7-a7) now also asserts that `station.osbackup` in the package verifies and restores, and its log equals the original.

Docs:

- USER_GUIDE section "Station backups: what is in one, and what is not". Draft:
  - **In it:** the station (parts as triangles with their exact edges and circles, objects, targets, paths, program, robot and tool, RobotWare target, work frame, kept measurements); the RAPID code; the linked controller backup's files exactly as they were when it was opened, plus your unsaved module edits; the run settings; a SHA-256 manifest.
  - **Not in it:** your OpenStation preferences (theme, keys, layout); AI provider settings and keys (never); the local API key (`api.txt`); recent files; autosave; process templates (`processes.json`); the original STEP/SAT files (the geometry is kept, not the CAD file); simulation results (they are recomputed).
  - **Restore:** into a new or empty folder; Replace only over a folder OpenStation restored before.
  - **Honesty boundary:** it is not a RobotWare backup and cannot be restored on a controller; a controller backup written by OpenStation is still unverified on a controller (A29).
- decisions.md entry "Station backup format 1; atomic restore" (format, frozen manifest syntax, canonical headers, name encoding, marker rule, A-rename).
- roadmap rows; CHANGELOG.

### M7-a8 Station backup in the window (S, App; builds the app) - depends on M7-a5

Files: `ui/shell.rs` (File menu entries and dialogs), the menu wiring that `ui/shell.rs:785-790` uses for the transfer package, `i18n.rs` (keys in Approach D), `ui/context.rs` `DEMO_MENUS` if a demo menu is wanted for screenshots.

Steps: Approach D, "Window". Every entry runs the engine command; no file logic in the UI.

Tests:

- glyph test (`i18n.rs`) passes with the new strings.
- If `ui::testkit::Headless` (M2-a5) exists: `ui::shell::tests::restore_into_marked_folder_asks_replace` and `restore_into_unmarked_folder_offers_no_replace`. Otherwise screenshots of the three dialogs through the launcher, recorded in progress.md.
- Checked for all three sources: a station, an opened controller backup, and an `.ostation` (one window).

Docs: USER_GUIDE menu lines; CHANGELOG.

### M7-a6 North-star acceptance (S, App tests; builds the app) - depends on M7-a5, M4-c3 (canonical log), M4-d2 (PlasmaCut-01 files and golden), M4-d3 (PickAndPlace-01); closes both M7 boxes

E2E: **SC-M7-19 "Backup, wipe, restore: the north-star demo runs with a hash-identical log"**. Test: `sc_m7_19_northstar_backup_wipe_restore_runs_hash_identical` (decision D30), extended from M7-a5.

- GIVEN a scratch workspace holding each north-star station M4-d has committed (PlasmaCut-01 from `e2e/northstar/plasmacut-01/station.ostation`; PickAndPlace-01 from `e2e/northstar/pickandplace-01/` once M4-d3 has its station), and the synthetic sample cell linked to a station for the controller part.
- WHEN:
  1. the station is opened and `simulate` runs `main`; log hash A = the canonical-log hash (`controller.execlog hash=true`, i.e. `backup::sha256::hex_digest` of `AppAutomation::last_exec_log_text()`);
  2. `backup.create` writes `ws.osbackup` **outside** the workspace;
  3. the workspace folder is deleted and the app instance dropped;
  4. a fresh `AppAutomation::new(AppState::default())` runs `backup.verify` then `backup.restore path=ws.osbackup to=<same workspace path> open=true`;
  5. the station is simulated: hash B;
  6. it is restored again to a **different** folder: hash C.
- THEN:
  - A == B == C;
  - `sim.expect path=e2e/northstar/<demo>/expected.json` passes on the restored station (all checks; requested by the north-star brief). A log's hash is compared only with a hash taken in the same test run, as A, B and C are: no stored hash is met on every system (north-star brief, "Golden files across machines"; lead note L28);
  - final joints and I/O trace are equal;
  - no log line contains the workspace path;
  - the restored station's RAPID equals `rapid/` in the archive;
  - PlasmaCut: the north-star check 7 (pierce targets = CAD hole centres bit for bit) passes on the restored station.

No golden file of its own: the goldens belong to M4-d and are blessed there under `OPENSTATION_BLESS=1` (decision D18); this test never blesses.

The tamper box is SC-M7-20 (from M7-a5), linked from the milestone file.

Docs: tick both M7 boxes (with the CI run that executed SC-M7-19 and SC-M7-20 quoted); milestone status line; progress.md; CLAUDE.md status line.

## Risks and what stays [UNVERIFIED]

- **Attribute names (A-moc).** Now from an ABB Cfg-name table, but one headed "non-ABB robots", and the documented u0 default (0) is read with an explicit rule. A real MOC.cfg with a moved base is still needed to confirm. The note about unread `base_frame*` attributes makes a wrong guess visible instead of silent.
- **Controller restore.** A real controller restoring anything OpenStation writes stays [UNVERIFIED] (A29, A37, A38). The station backup is explicitly not a controller artifact.
- **Windows folder renames** inside a folder a sync client watches may fail. A-rename's retry plus rollback keeps "all or nothing", but a restore can still fail and must say why. CI runs SC-M7-21 in the runners' temp folders on all three systems; the sync-client case is run once locally before it is claimed.
- **Memory.** Archives are processed in memory: up to 1 GiB, about 2-3x transiently with `tar::parse` copies. Acceptable for today's stations; revisit if 1M-triangle stations (M2 perf) produce archives over ~300 MB.
- **jsonio round trip.** `join(split())` byte identity depends on jsonio's deterministic writer. If it fails for some station, keep the station JSON whole (meshes inline) as a fallback and mark "geometry content-hashed" as partial in progress.md. Do not ship a silently different station.
- **The acceptance box needs M4-d and M4-c.** In the wave order both land before M7-a5; if they slip, SC-M7-19 runs on the demo station and sample cell only and the box stays open. That is acceptable; it is not fake-done.
- **Transfer package order.** If M6-c2 is scheduled before M7-a7 after all, M6-c2's package step has nothing to read; the integrator must keep M7-a7 first (Work packages, order).
- **Long absolute paths.** A deep controller folder restored under a long `<to>` can exceed what Windows APIs accept without the long-path prefix; whether std adds it automatically was not checked this pass. A failing write is an error with the path named, inside the all-or-nothing restore.
- **Junction and lock tests on CI's Windows runner** are [UNVERIFIED] until the first CI run: `mklink /J` may be unavailable there (the test then skips with its printed reason, which the CI log shows).

## Questions for the user

These are the critic's merged question Q28; no decision of record settles them yet.

1. **Should a station backup carry the linked controller backup's files?** They include the controller's identity and licence files, which matters if you share the `.osbackup`. Recommendation: include them by default (otherwise a wipe makes the restored station lose its program), say so in the save dialog's note, and offer `controller=false` on `backup.create` plus a checkbox to leave them out.
2. **May OpenStation place the robot from MOC.cfg automatically when it finds base-frame settings?** It moves every world position shown for such backups. Recommendation: yes, with the note in the cell and the Robot tab. Separately, if you can provide attribute names only (no values) from a MOC.cfg of a cell whose base is moved, A-moc can be confirmed.
3. **The file extension `.osbackup`, and restore that replaces a whole folder only when OpenStation restored that folder before** (never merging into it; the old folder is kept until the new one is complete; any other non-empty folder is refused). Recommendation: yes to both.

## Reconciliation notes

- N1 (public repository): the real MOC.cfg fact paraphrased as "a private sample, never committed"; "the user's" backups/folders replaced by neutral wording; the synced-folder remark no longer describes the development PC; the local check reports counts only.
- N1/N3 (CI): new section G lists which tests run on which CI system; "no remote" wording removed from Risks; junction and lock tests marked [UNVERIFIED] only until the first CI run; added a `cfg(unix)` symlink test so the link refusal is checked on Linux and macOS too.
- U8: Approach F now names the exact package files shared with M6-c2, states that only `module:` lines are uploaded, and describes M6-c2's `controller.load package=` and its SC-M6-01 step; M7-a7 must land before M6-c2.
- U8 / waves: M7-a7 moved ahead of M6-c2 (wave 21); its embedding of `station.osbackup` moved into M7-a5, so M7-a7 depends only on M7-a1 and M7-a3.
- C16 / D30: the SC-M7-19 test name kept as `sc_m7_19_northstar_backup_wipe_restore_runs_hash_identical`, cited as decision D30 instead of "the name the north-star brief uses".
- D15 / C23 / S17: the four commands carry `kind: File` when `Spec::kind` exists, else join `always_asks` (and `destructive` for `backup.restore`); table added in Approach D.
- D28 / C17: this brief owns `backup.create|verify|restore` (M7-a5) and `export.package` (M7-a7; the critic listed it under M7-a5, same name).
- D20 / C25: the acceptance runs simulate through the `simulate` command, which calls `program::run_station`.
- M4-c canonical log (m4-services) and D28: the hash is `controller.execlog hash=true` / `last_exec_log_text()`; the old "assumed log format" item became a dependency note.
- Northstar request: M7-a6 runs `sim.expect` with each demo's `expected.json` and check 7 after the restore; north-star paths use M4-d1's folder names; dependencies are now M4-c3, M4-d2, M4-d3.
- D18 / S14: M7-a6 has no golden of its own and never blesses; goldens are M4-d's under `OPENSTATION_BLESS=1`.
- S16: file writes (`write_program_tar`, `station_backup::create`) go through the shared `fsutil::write_atomic`, which M7-a1 creates if absent with the unique-temp-name rule; folders use `backup::restore`.
- D11 / S1: SHA-256 stays in `backup` (it already exists); an optional incremental hasher is marked as a shared-primitive candidate; a move to `codec` changes no digest.
- D19 / C9 / F3: nothing here bumps `.ostation`; `split`/`join` are version-agnostic; the `.osbackup` version is its own sequence; `archive.rs` packages never share a wave.
- D6 / C22: no network or process site in `src`; the test-only `mklink` is inside `#[cfg(test)]`, which the netguard scan skips.
- D12: malformed-input testing of the new readers is left to REL-a3 on the shared fuzz engine.
- D4: the base pose stays on the cell, separate from M2-d3's robot description.
- D9: cross-target clippy named for the `cfg(windows)` code.
- F6, F7, F9, F11, F20: shared-file rules stated in the Work packages order section.
- S12: the Replace dialog is tested with `ui::testkit::Headless` when M2-a5 has landed.
- Package sizes re-checked: M7-a1 S→M (it now also creates `fsutil.rs`); M7-a7 S→M (engine command and tests); M7-a5 split into M7-a5 (module, commands, E2E) and the new M7-a8 (window) to stay under about 1,500 new lines each.
