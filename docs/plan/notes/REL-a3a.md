# REL-a3a - Malformed-input harness: fuzzkit generators, station-model and backup tests, examples

## Changelog

- Fixed: importing a broken part file can no longer crash or hang OpenStation in these cases, all found by the new malformed-input harness:
  - a glTF buffer whose file name does not decode to UTF-8 (a crash in every build);
  - a glTF primitive whose POSITION names a missing accessor (a crash in every build);
  - a GLB with a broken header length, accessors with count 0, wrong element types, strides or out-of-range offsets;
  - an OBJ face index far outside its lists;
  - a SAT loop whose coedges run in a circle (now refused at once instead of after a million steps);
  - STEP or SAT geometry placed absurdly far away (radius or coordinate around 1e308), which made the import run forever.
- Changed: these files are now refused (or the face at fault is skipped) with a message that names the format and where: the line, byte, entry, mesh, accessor, face or loop. Error texts of the tar, SAT and Part 21 readers no longer show internal debug forms.
- Internal: malformed-input tests for STEP, Part 21, SAT, STL, OBJ, glTF, tar, controller backups (as `.tar` and as a folder), `*.cfg`, `backinfo.txt` and transfer packages (verify, restore), and two time-boxed fuzzers (`import_fuzz`, `backup_fuzz`).

## User guide

Nothing user-facing beyond clearer error messages; no guide text needed. (Developer note for docs/testing.md or the fuzzing section, if the integrator wants one: "`cargo run --release -p station-model --example import_fuzz -- --secs 60 [--format step|part21|sat|stl|obj|gltf]` and `cargo run --release -p backup --example backup_fuzz -- --secs 60 [--format tar|irc5|cfg|backinfo]` fuzz the file readers; crashes go to `--out` (default `target/<name>`), replay with `--replay <file or folder>`.")

## Decisions and assumptions

For docs/decisions.md:

- **REL-a3a: guards in front of the gltf and tobj crates.** The gltf 1.4.1 / gltf-json 1.4.1 / tobj 4.0.5 sources were read (registry copies) and these unchecked operations found, each reachable from an imported file: gltf-json's `primitive_validate_hook` indexes `root.accessors[...]` unchecked; gltf's `Scheme::parse` calls `urlencoding::decode(uri).unwrap()`; `Glb::from_slice` computes `header.length - 12` unchecked; `accessor::util::Iter::new` computes `offset + stride * (count - 1) + size` unchecked and `debug_assert`s element size and stride; `Reader::read_indices` has `unreachable!()` for non-unsigned index types; tobj's `add_vertex` computes `vt * 2 + 1` and `vn * 3 + 2` unchecked on indices that may have wrapped. `station_model::import` now reads glTF with `Gltf::from_slice_without_validation`, checks the document (`check_position_accessors`, `check_gltf_document`, `check_glb_header`), then validates with `Document::from_json`; OBJ text is checked by `check_obj_indices` before tobj runs. Every check refuses only what glTF 2.0 / OBJ semantics make invalid anyway, except the assumption below. No dependency was added or changed.
- glTF 2.0 facts used (glTF 2.0 specification; the same values appear in gltf-json 1.4.1 `buffer.rs` `MIN_BYTE_STRIDE`/`MAX_BYTE_STRIDE` and `binary.rs` `Header::size_of() == 12`): the GLB header is 12 bytes (magic, version, total length); accessor `count` and sparse `count` are at least 1; POSITION is VEC3 of FLOAT; indices are SCALAR of unsigned byte/short/int; a buffer view's byteStride is at least the element size.
- OBJ: a stricter reading than tobj in one corner: a relative (negative) index that reaches before the first element of its kind, or a positive index larger than the file's line count, is refused even for a kind (texture coordinates, normals) the file has none of, where tobj would have ignored it.

Every `// ASSUMPTION:` added:

- `step/mod.rs` `MAX_REFINED_TRIANGLES = 1 << 17`: refinement stops before one face passes this many triangles (OpenStation's number). A face that needs more is drawn coarser.
- `step/mod.rs` `MAX_COORD_MM = 1e9`: a face boundary point, a STEP `CARTESIAN_POINT`, or an analytic surface's placement or radius farther than 1e9 mm (1000 km) from the origin is refused (OpenStation's number: no robot-cell part is that large, and beyond it squared distances lose precision; 1e308 overflowed them).
- `import.rs` sparse glTF accessor without a buffer view: refused when `count * element size` exceeds the total bytes of the file's buffers (OpenStation's limit, not a glTF rule; stops a hostile count being built in memory).

Other design points:

- The generators sit at the end of `fuzzkit/src/bytes.rs` (before its test module, which clippy's `items_after_test_module` requires); their unit tests were appended to that module. Nothing existing was renamed or reordered.
- Seeds and the oracle are shared between each crate's `tests/malformed.rs` and its example through `tests/malformed_inputs/mod.rs` (`#[path]` in the example), so the format knowledge exists once per crate.
- `ImportError::NoTriangles` and `ImportError::Mesh` do not name the format (no public item was changed to add it); the oracle accepts them as facts about the content of a file that was read, and requires the format name on every `Parse` error. For the third-party readers (stl_io, tobj, gltf) only the format name is required, as the brief says.
- Where, for OpenStation's own readers: a Part 21 error must name its line; every other STEP and SAT error must be of a kind listed in `OWN_READER_ERRORS` (`station-model/tests/malformed_inputs/mod.rs`) and say where (SAT header: the line; SAT records: the record or byte; tessellation: the triangle, vertex or outline edge). A text of an unlisted kind fails the oracle, so a new error text has to be added there with where it points. Exempt, as facts about the whole file with no single place: no body / no shell, an unsupported SAT version, the 32-bit vertex limit, and "no face is in the supported subset" (its reasons are the deduplicated reasons of every face, each face being left out; a face that is skipped while others read is named, with its face or loop, in the import notes).
- Seeds differ from the brief's list in two places: the small plates of `step::sample` / `sat::sample` stand in for `e2e/samples/plasma-plate.*` (the 2nd-pass size rule: debug STEP/SAT import of the full plate is too slow for 16 truncations and 32 mutations per seed), and a synthetic backup written with `backup::tar::build` in the layout of the crate's own tests stands in for `write_sample_backup`, which lives in openstation-app (this lane does not build the app). The folder case writes that backup's members to a temporary folder.
- `Irc5Backup::open` on a folder and `package::{verify, restore}` work on files on disk, so they are covered by `tests/malformed.rs` (the folder written once, one member file mutated at a time; the package's manifest or one of its files mutated) and not by the time-boxed `backup_fuzz`, whose worker protocol carries bytes. The package oracle also requires that `restore` agrees with `verify` and that a refused restore leaves no destination (nor `.partial`) behind.
- `backup_fuzz` also accepts `--format backinfo` (the brief lists tar|irc5|cfg; backinfo is one of the brief's test formats, so it is fuzzed too).
- The SAT records reader gained a `base` offset parameter (private) so its counted-string errors name the byte of the file.

## Progress

Done:

- `fuzzkit::bytes`: `truncation_lengths`, `truncations`, `HOSTILE_NUMBERS`, `HOSTILE_U32`, `HOSTILE_F32`, `number_spans`, `replace_number`, `deep_nesting`, with tests `truncations_are_prefixes_and_capped`, `hostile_numbers_cover_the_edges`, `number_spans_find_numbers_not_names`, `replace_number_swaps_exactly_one_number`, `deep_nesting_is_balanced`.
- `station-model/tests/malformed.rs` (32 tests): `<format>_never_panics_on_truncations`, `_never_panics_on_mutations`, `_hostile_counts_are_handled`, `_errors_say_where` for step, part21, sat, stl, obj, gltf; plus regression tests for every finding and `corpus_inputs_stay_fixed` over `tests/corpus/malformed/` (8 inputs, each with a note). The harness's three gltf panics each have a corpus input and an asserted message: `gltf/position-accessor-missing.gltf` ("mesh 0, primitive 0: its POSITION names accessor 4294967295, but the file has 1 accessor(s)", also a POSITION 1 case in `gltf_refusals_say_which_mesh_buffer_or_accessor`), `gltf/accessor-count-zero.gltf`, `gltf/glb-total-length-zero.gltf`. Checked this session: with the `check_position_accessors` call taken out, those tests fail with gltf-json's "index out of bounds: the len is 1 but the index is 4294967295" (mesh.rs:151).
- `backup/tests/malformed.rs` (24 tests): the same four for tar and irc5; truncations, mutations (with the known-good-field check) and hostile counts for the lenient cfg and backinfo readers; 64 MiB zero buffer for tar and irc5; hostile header fields written with a correct checksum; `irc5_folder_never_panics_on_truncations`, `_on_mutations`, `irc5_folder_hostile_counts_are_handled` (`Irc5Backup::open` on a folder: member files cut, mutated or given hostile numbers with the system id kept when the index was not touched, and damaged layouts: no index, no BACKINFO, no BACKINFO and no RAPID, the index or a module as a folder, 100 nested folders, an empty and a missing folder); `package_never_panics_on_truncations`, `_on_mutations`, `package_hostile_counts_are_handled`, `package_errors_say_where` (`package::verify` and `restore`: the manifest cut, mutated, with hostile numbers, a 10 000-folder path, a 1 MiB path, NUL, drive and network paths, bad hashes, non-UTF-8 bytes, one file listed 300 times; a mutated file named and not restored). No panic or hang found there.
- Examples `station-model/examples/import_fuzz.rs` and `backup/examples/backup_fuzz.rs` on fuzzkit's cli, pool and crash (child workers with a 2 MiB stack, `--replay`).
- Findings and fixes (counts): station-model 8 distinct problems fixed - 3 panics in the gltf crate path (POSITION index, accessor count 0, GLB header length) plus the 3 further gltf panic paths found by reading its sources (URI decoding, index type, stride/element size), 1 tobj overflow, 1 SAT slow loop (1.3-1.8 s debug), 2 hangs (SAT vertex at 1e308; STEP cylinder radius 1e308 / f64::MAX); 6 kinds of SAT error texts with debug forms (`Some(Word(..))`, `sense None`) and the Part 21 token texts. backup: no panic or hang found; tar error texts now name the format.

Stubbed: none. The examples do not minimise a crash with fuzzkit's ddmin (not asked by the brief); they save the input and its description. The backup folder and package entry points are in the tests only, not in `backup_fuzz` (see Other design points).

[UNVERIFIED]: the tests and examples on Linux and macOS (CI `check` job; the nightly `stable-fuzz` rows are REL-a3c). Coverage of the fuzzers is blind (no coverage feedback, as fuzzkit is).

How to run (results from this session, Windows, debug tests, release examples):

- `cargo test -p station-model --offline --target x86_64-pc-windows-msvc --all-targets` -> lib `test result: ok. 154 passed; 0 failed; ...`, malformed `test result: ok. 32 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.89s`
- `cargo test -p backup --offline --target x86_64-pc-windows-msvc --all-targets` -> lib `test result: ok. 28 passed; 0 failed; ...`, malformed `test result: ok. 24 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.29s`
- `cargo test -p fuzzkit ... --all-targets` -> lib `test result: ok. 41 passed; 0 failed; ...`
- `cargo run --release -p station-model --example import_fuzz -- --secs 60` -> `import_fuzz: seed=7504992778173664119 secs=60.0 execs=247264 (4121/s) jobs=2 corpus=18 crashes=0 hangs=0 max_len=10209` (with the stricter STEP/SAT where-rule; the first run, before it: `import_fuzz: seed=15008045007065041489 secs=60.0 execs=345910 (5765/s) jobs=2 corpus=18 crashes=0 hangs=0 max_len=10056`)
- `cargo run --release -p backup --example backup_fuzz -- --secs 60` -> `backup_fuzz: seed=6968051599446699465 secs=60.0 execs=1099982 (18333/s) jobs=2 corpus=6 crashes=0 hangs=0 max_len=11053`
- Before the fixes, an exploration run with overflow checks and debug assertions on in the release build (`CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS=true CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true`) printed `import_fuzz: seed=1 secs=6.0 execs=21932 (3665/s) jobs=2 corpus=18 crashes=28 hangs=2 max_len=10006`; after them the same build ran clean, e.g. `import_fuzz: seed=2 secs=60.0 execs=344784 (5746/s) jobs=2 corpus=18 crashes=0 hangs=0 max_len=10185` and STEP alone `import_fuzz: seed=7 secs=90.0 execs=343182 (3813/s) jobs=2 corpus=4 crashes=0 hangs=0 max_len=10076`.

## Boxes

none (REL-a3a is a developer tool; it prepares the charter's "No known crash-level bugs" box, which is ticked only at release).

## Roadmap rows

none (no E2E scenario: a developer tool, per the brief).
