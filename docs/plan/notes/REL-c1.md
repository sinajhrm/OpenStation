# REL-c1 Cross-target clippy for Linux and macOS from the development PC

Package of [../xplat.md](../xplat.md) (section "1. Compile checks for the other systems (REL-c1)" and the package entry). Written 2026-12-23. The integrator moves this content into the shared docs and deletes the file.

## Changelog

- Internal: the whole workspace (all 12 crates, every target: library, binaries, tests) was checked with clippy (warnings denied) for Linux (`x86_64-unknown-linux-gnu`) and macOS on Apple silicon (`aarch64-apple-darwin`) from the Windows development PC. Both came out clean, and no code change was needed. (Early run; the closing run after REL-c2..c5 is still to come.)

## User guide

Section "Building by hand" (at its end), ready to paste:

> **Checking that the code compiles for Linux and macOS from Windows.** You can find most Linux or macOS compile errors before you push, without a Mac or a Linux machine. Install the two standard libraries once (a one-time download): `rustup target add x86_64-unknown-linux-gnu aarch64-apple-darwin`. Then run, in a build folder of its own (outside a synced folder):
>
> ```
> cargo clippy --workspace --all-targets --locked --offline --target x86_64-unknown-linux-gnu -- -D warnings
> cargo clippy --workspace --all-targets --locked --offline --target aarch64-apple-darwin -- -D warnings
> ```
>
> If cargo reports a missing crate for one of these targets, run `cargo fetch --locked --target <target>` once and repeat. This only checks the code: nothing is linked or run for the other system, so tests on Linux and macOS still run in CI (the `check` job on `ubuntu-latest` and `macos-latest`). The launchers get an `xcheck` command for this later (REL-c5).

## Decisions and assumptions

Entry for docs/decisions.md (one line, under the M0/tooling entries, dated 2026-12-23):

- **Cross-target standard libraries installed on the development PC (D9).** `rustup target add x86_64-unknown-linux-gnu aarch64-apple-darwin` was run so that `cargo clippy --target <t> -- -D warnings` can check the Linux and macOS code paths (`cfg(not(windows))`, `cfg(unix)`, `cfg(target_os = ...)`) before a push. `rustup target add` installs only the standard library (https://rust-lang.github.io/rustup/cross-compilation.html: "`rustup target add` only installs the Rust standard library for a given target."), so this checks code but cannot link or run it; CI's native clippy and tests on `ubuntu-latest` / `macos-latest` stay the authoritative result. `x86_64-apple-darwin` is left out: it has the same crate set as `aarch64-apple-darwin` (xplat brief, What exists).

Brief assumption settled by this run:

- **A-X1 (xplat brief): settled.** `cargo clippy` for `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` succeeds on the development PC after `rustup target add`, with no C compiler: no locked crate's build script needed a C compiler, pkg-config or a system library for either target (`wayland-backend`, `wayland-sys`, `x11-dl`, `smithay-client-toolkit`, `khronos-egl`, `objc-sys` and the rest built and ran their build scripts without one), and the `cfg(not(windows))` code in this tree had no warnings. This settles A-X1 for the crate set locked today; REL-c2..c5 add no new dependency under D8 (system curl and key tools), but the wave-25 rerun confirms it.

No `// ASSUMPTION:` was added (no code changed).

Deviation from the brief: the brief names the build folder `%LOCALAPPDATA%\openstation-target-xcheck`; this run used the package lane's own build folder instead (the lane rules allow only that folder). The commands are otherwise the brief's, unchanged.

## Progress

Done:
- Installed the `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` standard libraries (D9) and fetched the crates those targets lock (`cargo fetch --locked --target <t>`, both exit 0; every later cargo call was `--offline`).
- Ran the brief's two clippy lines over the whole workspace. All 12 crates were checked for each target (program-ir, rapid-core, station-model, kine, ai-core, backup, virtual-controller, viewport, mcp, automation-api, controller-comms, openstation-app), each run being the first for its target in that build folder (every dependency was compiled, nothing came from an earlier run).
- Nothing to fix in the code as it stands today: neither target reported a warning or an error, so no source file changed.

This was the EARLY run (brief, Work packages: "a first run may also be made early"). It is not the package's closing run.

Stubbed: nothing. (The launcher command `xcheck` and the doctor row `cross targets` are REL-c5's, per the brief.)

[UNVERIFIED]:
- The `cfg(not(windows))` code of REL-c2..c5 (the curl transport in `ai-core`, the macOS `security` / Linux `secret-tool` key store, the launcher work) was not in the tree when this check ran, so it has NOT been cross-checked. The two clippy lines must be run again after REL-c2..c5 land (the closing run, wave 25), and any warning they report fixed then.
- Linking, running and testing on Linux and macOS: not possible from this PC (no linker or libc for those targets). CI's `check` job on `ubuntu-latest` and `macos-latest` is the real result after a push.
- Intel macOS (`x86_64-apple-darwin`) was not checked (left out per the brief).

Run on the Windows development PC, 2026-12-23:

- `cargo clippy --workspace --all-targets --locked --offline --target x86_64-unknown-linux-gnu -- -D warnings`: exit 0, no `warning`/`error` line; last line ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 51s``.
- `cargo clippy --workspace --all-targets --locked --offline --target aarch64-apple-darwin -- -D warnings`: exit 0, no `warning`/`error` line; last line ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 00s``.
- Windows stays green:
  - `cargo clippy --workspace --all-targets --locked --offline --target x86_64-pc-windows-msvc -- -D warnings`: exit 0, `Finished`, no warning.
  - `cargo fmt --all --check`: no output (exit 0).
  - `cargo test -p openstation-app --offline --target x86_64-pc-windows-msvc`: exit 0; lib unit tests `test result: ok. 298 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.98s`; every test file passed: api_engine 13, assistant_chat 17, batch_rename 5, delete_paste_plate 5, e2e_scenarios 26, lines_measure 7, local_api_stop 3, mcp_station 7, multi_rename_pattern 4 (each `0 failed`); 385 tests in all.

How to run what exists: after `rustup target add x86_64-unknown-linux-gnu aarch64-apple-darwin`, the two clippy lines above (in a build folder of their own) check the workspace for Linux and macOS; each takes 2 to 3 minutes from scratch on the development PC.

## Boxes

None. The brief says this package closes no box by itself; it prepares M0 "Blank application window opens on all three OSes" and the release boxes that need CI, which are ticked only with CI output (REL-c6).

## Roadmap rows

None (no feature or scenario; the brief lists no new tests: "the evidence is the quoted clippy summary for both targets"). For the roadmap's "CI [UNVERIFIED]" note on macOS/Linux, the integrator may add: "compiles and is clippy-clean for Linux and macOS (cross-checked on Windows, REL-c1, 2026-12-23); not built or run there until CI".
