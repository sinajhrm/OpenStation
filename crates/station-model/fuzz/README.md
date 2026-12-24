# cargo-fuzz targets for station-model

libFuzzer targets for the part readers. They run every night in CI, job `fuzz` of `.github/workflows/nightly.yml`, 60 seconds per target on Linux. OpenStation's own fuzzer on stable Rust (`examples/import_fuzz.rs`) runs beside them in the job `stable-fuzz`.

| Target | Reader (`station_model::import::import_bytes` unless noted) |
|---|---|
| `import_step` | `Format::Step`: the Part 21 parser, the B-rep reader and the tessellation (Part 21 has no target of its own: every STEP input goes through it first) |
| `import_sat` | `Format::Sat`: the ACIS text reader and the tessellation |
| `import_stl` | `Format::Stl`: ASCII and binary STL (the stl_io crate) |
| `import_obj` | `Format::Obj`: OpenStation's index check, then the tobj crate |
| `import_gltf` | `Format::Gltf`: JSON glTF and GLB, OpenStation's document checks, then the gltf crate |

Each target runs one input through the malformed-input harness's reader and oracle (`tests/malformed_inputs/mod.rs`, included with `#[path]`): the input is read, or refused with a message that names the format, and for OpenStation's own STEP and SAT readers says where. A panic in a reader, or a message that breaks that rule, aborts the process (libfuzzer-sys's panic hook), and libFuzzer saves the input as a crash. The harness uses only station-model, glam and the standard library, and must stay that way, since nothing on a stable toolchain builds these targets.

## Seeds and dictionaries

`seeds/<target>/` holds the harness's seeds and `dict/<target>.dict` its token list for that format, in libFuzzer's dictionary format. Both are generated: the test `tests/fuzz_files.rs` fails when they differ from the harness, when a target here is missing from `Cargo.toml` or runs another reader than its name says, or when the `targets:` of this crate's row in `nightly.yml` differ from the targets here, and

```sh
OPENSTATION_BLESS=1 cargo test -p station-model --test fuzz_files
```

rewrites them. The seed files are binary to git (`.gitattributes`), so their line endings stay as the harness writes them.

## Why a separate workspace

`Cargo.toml` here declares `[workspace] members = ["."]`. The root workspace (`members = ["crates/*"]`) does not reach this folder, so:

- `cargo build`, `test` and `clippy --workspace` at the root never build these targets, and `libfuzzer-sys` is not in the root `Cargo.lock` (this folder has its own `Cargo.lock`, seeded from the root one: every crate the two share, glam and serde_json among them, stays at the root's version, so the readers are fuzzed with the program's dependencies and a crash replays with the stable fuzzer; `tests/fuzz_files.rs` checks it. To refresh it, copy the root `Cargo.lock` here and let cargo add the fuzzer's crates, for example with `cargo metadata --format-version 1` in this folder);
- `cargo fmt --all` at the root does not check these files: the nightly job runs `cargo fmt --manifest-path fuzz/Cargo.toml --check` itself. Clippy does not run on them.

`libfuzzer-sys` is licensed "(MIT OR Apache-2.0) AND NCSA" and compiles libFuzzer's C++ sources. The project accepted it for fuzz targets that run only in CI; nothing here is shipped.

## Running them

They need the nightly compiler, a C++ compiler and cargo-fuzz (`cargo install cargo-fuzz --locked`); the job pins cargo-fuzz 0.13.2. On a system that has them (x86-64 Linux, macOS), from `crates/station-model`, as the nightly job does:

```sh
mkdir -p /tmp/station-model-corpus/import_step
cp fuzz/seeds/import_step/* /tmp/station-model-corpus/import_step/
cargo +nightly fuzz build --fuzz-dir "$PWD/fuzz"
cargo +nightly fuzz run --fuzz-dir "$PWD/fuzz" import_step /tmp/station-model-corpus/import_step -- \
    -max_total_time=60 -timeout=2 -dict="$PWD/fuzz/dict/import_step.dict"
```

The corpus is a scratch copy because libFuzzer writes new inputs back into the first corpus folder. A crash lands in `fuzz/artifacts/<target>/`; the job prints each one in base64 into its log. Run one again with `cargo +nightly fuzz run --fuzz-dir "$PWD/fuzz" <target> <file>`, or with the stable fuzzer after giving the file the reader's ending (`.step`, `.sat`, `.stl`, `.obj`, `.gltf`): `cargo run --release -p station-model --example import_fuzz -- --replay <file>`. Once fixed, keep it under `tests/corpus/malformed/<format>/` with a note beside it, as the inputs already there have.
