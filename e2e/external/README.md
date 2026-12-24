# Third-party files for local regression checks

Everything in this folder except this README is ignored by git: the files
are fetched by whoever runs the check, not kept in the repository.

## NIST STEP test parts (station-model, `step::nist`)

The test `nist_parts_import_without_skips` in
`crates/station-model/src/step/nist.rs` reads two STEP files exported by
commercial CAD systems, as evidence that OpenStation's own STEP reader
handles real exporter output (docs/plan/m2-step.md, package M2-c7).

| File | Bytes |
|---|---|
| `nist_ftc_11_asme1_rb.stp` | 7 634 |
| `nist_ctc_05_asme1_rd.stp` | 326 817 |

Where they come from: the National Institute of Standards and Technology
(NIST), "MBE PMI validation and conformance testing", page
https://www.nist.gov/el/systems-integration-division-73400/mbe-pmi-validation-and-conformance-testing/download-free-cad ,
archive https://www.nist.gov/document/nist-pmi-step-files (a zip file of
13 976 599 bytes). Both files are in its folder
`NIST-PMI-STEP-Files/AP203 geometry only/`. Copy the two files, unchanged,
into this folder.

NIST says on that page: "The test cases, CAD models, and STEP files can be
used without any restrictions." and asks for acknowledgement when they are
used. Acknowledgement: the test parts are from NIST's MBE PMI validation
and conformance testing project. The archive's README also says: "These are
NOT reference STEP files without any errors."

Run the check (from the repository root):

```
cargo test -p station-model nist -- --nocapture
```

With the files present it prints `NIST check ran on 2 of 2 files` and one
line per file (faces, triangles, closed shells, time). Without them it prints
`NIST check did not run: ...` and passes: a passing test line alone does not
show that the files were checked.
