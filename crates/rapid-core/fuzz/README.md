# cargo-fuzz targets for rapid-core

libFuzzer targets for the RAPID lexer and parser (milestone M1: "Add `cargo-fuzz` targets for lexer and parser (no panics on arbitrary input; run 60 s in nightly CI)"). They run every night in CI, job `fuzz` of `.github/workflows/nightly.yml`, 60 seconds per target on Linux. OpenStation's own fuzzer on stable Rust (`examples/rapid_fuzz.rs`) runs beside them in the job `stable-fuzz`.

| Target | Checks (invariants of `tests/fuzz/oracle.rs`) |
|---|---|
| `lex` | I1: the lexer's tokens tile any input |
| `parse` | I1, I2, I3, I5: lexing, parsing, checking and lowering return; every diagnostic points at real text, is not an internal error and renders as three lines; lowered IR passes `program_ir::validate` |
| `roundtrip` | I1 to I6: the above, plus the formatter's round trip and the task merge |

Each input is decoded like the stable fuzzer's (UTF-8, else ISO-8859-1 byte for byte) and checked for any RobotWare, 6.10.01 and 8.3, on a thread with a 64 MiB stack (the size of rapid-core's own parse threads). A broken invariant panics with its failure record, and libFuzzer saves the input as a crash. The oracle is the stable fuzzer's own file, included with `#[path]`; it uses only rapid-core, program-ir and the standard library, and must stay that way, since nothing on a stable toolchain builds these targets.

## Why a separate workspace

`Cargo.toml` here declares `[workspace] members = ["."]`. The root workspace (`members = ["crates/*"]`) does not reach this folder, so:

- `cargo build`, `test` and `clippy --workspace` at the root never build these targets, and `libfuzzer-sys` is not in the root `Cargo.lock` (this folder has its own `Cargo.lock`);
- `cargo fmt --all` at the root does not check these files: the nightly job runs `cargo fmt --manifest-path fuzz/Cargo.toml --check` itself. Clippy does not run on them.

`libfuzzer-sys` is licensed "(MIT OR Apache-2.0) AND NCSA" and compiles libFuzzer's C++ sources. The project accepted it for fuzz targets that run only in CI; nothing here is shipped.

## Running them

They need the nightly compiler, a C++ compiler and cargo-fuzz (`cargo install cargo-fuzz --locked`); the job pins cargo-fuzz 0.13.2. On a system that has them (x86-64 Linux, macOS), from `crates/rapid-core`, as the nightly job does:

```sh
mkdir -p /tmp/rapid-corpus/parse
cp tests/corpus/valid/*.mod tests/corpus/invalid/*.mod tests/corpus/fuzz/*.mod tests/golden/*.mod /tmp/rapid-corpus/parse/
cargo +nightly fuzz build --fuzz-dir "$PWD/fuzz"
cargo +nightly fuzz run --fuzz-dir "$PWD/fuzz" parse /tmp/rapid-corpus/parse -- \
    -max_total_time=60 -timeout=1 -dict="$PWD/fuzz/dict/rapid.dict"
```

The corpus is a scratch copy because libFuzzer writes new inputs back into the first corpus folder. A crash lands in `fuzz/artifacts/<target>/`; the job prints each one in base64 into its log. Run one again with `cargo +nightly fuzz run --fuzz-dir "$PWD/fuzz" <target> <file>`, or with the stable fuzzer: `cargo run --release -p rapid-core --example rapid_fuzz -- --replay <file>`. Once fixed, copy it to `tests/corpus/fuzz/` with a first line `! fuzz: I<n> <what broke>` (see that folder's README).

## The dictionary

`dict/rapid.dict` is the stable fuzzer's dictionary (`tests/fuzz/dict.rs`: reserved words, names, operators, number and string forms, comments and line ends, every name of the RobotWare 6 catalogue) in libFuzzer's format. It is generated: the test `dict_file_matches_the_dictionary` (`tests/fuzz_smoke.rs`) fails when it is out of date, and

```sh
OPENSTATION_BLESS=1 cargo test -p rapid-core --test fuzz_smoke dict_file_matches_the_dictionary
```

rewrites it.
