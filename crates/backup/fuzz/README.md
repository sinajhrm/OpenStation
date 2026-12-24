# cargo-fuzz targets for backup

libFuzzer targets for the controller-backup readers and the station backup reader. They run every night in CI, job `fuzz` of `.github/workflows/nightly.yml`, 60 seconds per target on Linux. OpenStation's own fuzzer on stable Rust (`examples/backup_fuzz.rs`) runs beside them in the job `stable-fuzz`.

| Target | Reader |
|---|---|
| `irc5_from_tar` | `backup::irc5::Irc5Backup::from_tar_bytes`, which parses the archive with `backup::tar::TarArchive::parse` and the backup index (`BACKINFO/backinfo.txt`) with `BackInfo::parse`; on a backup that opens, every file is read, then the robot type and the index rewrite the app does when it leaves a module out of an export |
| `cfg_parse` | `backup::cfg::CfgFile::parse` on the text `backup::irc5::decode_text` gives (lenient: it always returns a value) |
| `osbackup_open` | `backup::osbackup::open`, the station backup, which reads every input with the strict tar reader `backup::tar::TarArchive::parse_strict` first (canonical headers, zero padding), then checks the end blocks, the manifest, every hash, `OSBACKUP.txt` and the names; a refusal must name the station backup and a byte offset in at most 400 characters |

The tar readers and the index reader have no targets of their own: every input of `irc5_from_tar` goes through the tolerant tar reader and the index reader, every input of `osbackup_open` through the strict tar reader. Opening a backup folder and checking or restoring a transfer package work on files on disk; the malformed-input test (`tests/malformed.rs`) covers them, not these targets.

Each target runs one input through the malformed-input harness's reader and oracle (`tests/malformed_inputs/mod.rs`, included with `#[path]`): the input is read, or refused with a message that names the format and the entry or file at fault. A panic in a reader, or a message that breaks that rule, aborts the process (libfuzzer-sys's panic hook), and libFuzzer saves the input as a crash. The harness uses only the backup crate and the standard library, and must stay that way, since nothing on a stable toolchain builds these targets.

## Seeds and dictionaries

`seeds/<target>/` holds the harness's seeds (synthetic backups written with the crate's own tar writer, a synthetic station backup, and a synthetic `EIO.cfg`) and `dict/<target>.dict` its token list, in libFuzzer's dictionary format; `irc5_from_tar`'s dictionary holds the archive's tokens and the backup index's (`>>TASK1: (`, ` @ `, ...), since the index is file data inside the archive. Both are generated: the test `tests/fuzz_files.rs` fails when they differ from the harness, when a target here is missing from `Cargo.toml` or runs another reader than its name says, or when the `targets:` of this crate's row in `nightly.yml` differ from the targets here, and

```sh
OPENSTATION_BLESS=1 cargo test -p backup --test fuzz_files
```

rewrites them. The seed files are binary to git (`.gitattributes`): the backup text inside them uses CRLF line ends, which a text checkout would change.

## Why a separate workspace

`Cargo.toml` here declares `[workspace] members = ["."]`. The root workspace (`members = ["crates/*"]`) does not reach this folder, so:

- `cargo build`, `test` and `clippy --workspace` at the root never build these targets, and `libfuzzer-sys` is not in the root `Cargo.lock` (this folder has its own `Cargo.lock`, seeded from the root one: every crate the two share stays at the root's version, which `tests/fuzz_files.rs` checks; to refresh it, copy the root `Cargo.lock` here and let cargo add the fuzzer's crates, for example with `cargo metadata --format-version 1` in this folder);
- `cargo fmt --all` at the root does not check these files: the nightly job runs `cargo fmt --manifest-path fuzz/Cargo.toml --check` itself. Clippy does not run on them.

`libfuzzer-sys` is licensed "(MIT OR Apache-2.0) AND NCSA" and compiles libFuzzer's C++ sources. The project accepted it for fuzz targets that run only in CI; nothing here is shipped.

## Running them

They need the nightly compiler, a C++ compiler and cargo-fuzz (`cargo install cargo-fuzz --locked`); the job pins cargo-fuzz 0.13.2. On a system that has them (x86-64 Linux, macOS), from `crates/backup`, as the nightly job does:

```sh
mkdir -p /tmp/backup-corpus/irc5_from_tar
cp fuzz/seeds/irc5_from_tar/* /tmp/backup-corpus/irc5_from_tar/
cargo +nightly fuzz build --fuzz-dir "$PWD/fuzz"
cargo +nightly fuzz run --fuzz-dir "$PWD/fuzz" irc5_from_tar /tmp/backup-corpus/irc5_from_tar -- \
    -max_total_time=60 -timeout=2 -dict="$PWD/fuzz/dict/irc5_from_tar.dict"
```

The corpus is a scratch copy because libFuzzer writes new inputs back into the first corpus folder. A crash lands in `fuzz/artifacts/<target>/`; the job prints each one in base64 into its log. Run one again with `cargo +nightly fuzz run --fuzz-dir "$PWD/fuzz" <target> <file>`, or with the stable fuzzer after giving the file the reader's ending (`.irc5.tar`, `.cfg`): `cargo run --release -p backup --example backup_fuzz -- --replay <file>`.
