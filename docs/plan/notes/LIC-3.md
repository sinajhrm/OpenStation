# LIC-3 A Windows build without Microsoft libraries (LLVM/MinGW): the experiment

Package of [../licences.md](../licences.md) (section "LIC-3" and "The Windows build chain"). Written 2026-12-23. The integrator moves this content into the shared docs and deletes the file. It reports what was built, run and read; it is not legal advice.

**Result in one paragraph.** The whole workspace builds for `x86_64-pc-windows-gnullvm` with no Microsoft C runtime and no Windows SDK library linked in. The program starts (`--version`, `--smoke`), all workspace tests pass (1225 with llvm-mingw's clang driver as the linker, 1227 with rust-lld after two tests were added), it imports only DLLs that are part of Windows, it starts as fast as the msvc build, and its CPU work is as fast (parse benchmark and optimized test binaries). The optimized program is 18 % larger. The cause of the old `x86_64-pc-windows-gnu` crash was found and confirmed: the import libraries that an llvm-dlltool makes, linked by GNU ld. That target starts with GNU dlltool, or with rust-lld. No default was switched: the launchers, CI and the docs still build `x86_64-pc-windows-msvc`.

**Changed after the review (2026-12-23).** The import test lists API sets by their full names instead of accepting a prefix, and the delay-load table has tests. The workspace tests were run with rust-lld as the linker. GNU dlltool and llvm-mingw's llvm-dlltool were tried on the gnu target. A link map of the gnu program shows what it links. CPU work was compared between the msvc and the gnullvm build. What is still open is under "Stubbed" and "[UNVERIFIED]".

## Changelog

Internal. A new test checks that the Windows program imports only DLLs that Windows itself ships, whichever build chain made it. `.cargo/config.toml` describes the experimental target `x86_64-pc-windows-gnullvm` (no build setting changed).

## User guide

Section "Building by hand", at its end, ready to paste:

> **Building for Windows without Microsoft's libraries (experimental).** The normal Windows build (`x86_64-pc-windows-msvc`) links Microsoft's C runtime and Windows SDK libraries into the program. OpenStation also builds for `x86_64-pc-windows-gnullvm`, which uses the MinGW-w64 runtime and LLVM's unwinder instead, and the C runtime that Windows 10 and 11 already contain. The launchers do not use this target yet. To try it:
>
> 1. `rustup target add x86_64-pc-windows-gnullvm`
> 2. Download the llvm-mingw tool chain (the `ucrt-x86_64.zip` archive of a release at https://github.com/mstorsjo/llvm-mingw/releases), check its SHA-256 against the one GitHub publishes for the release file, and unpack it into a folder of its own. Do not add it to PATH.
> 3. Tell cargo where its linker is: set `CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER` to `<that folder>\bin\x86_64-w64-mingw32-clang.exe`, or put the same path under `[target.x86_64-pc-windows-gnullvm]` as `linker` in your own `~/.cargo/config.toml`.
> 4. `cargo fetch --locked --target x86_64-pc-windows-gnullvm` once, then `cargo build --release --target x86_64-pc-windows-gnullvm` and `cargo test --workspace --target x86_64-pc-windows-gnullvm`.
>
> The program is `target\x86_64-pc-windows-gnullvm\release\openstation-app.exe`. It needs nothing installed beside it on Windows 10 or 11. A debug build of this target is large (more than 200 MB), because its debug information is inside the program file.

## Decisions and assumptions

Entries for docs/decisions.md, dated 2026-12-23.

**1. LIC-3 result: OpenStation can be built for Windows without Microsoft's libraries.**
- Target: `x86_64-pc-windows-gnullvm` (Rust tier 2 with host tools). The rustc book says of it: "Building those targets requires an LLVM-based C toolchain, for example, llvm-mingw or MSYS2 with CLANG* environment, with static libunwind library available." (https://doc.rust-lang.org/rustc/platform-support/windows-gnullvm.html, read this session).
- Linker: llvm-mingw's clang driver (`x86_64-w64-mingw32-clang`, the target's default linker name), which runs llvm-mingw's own LLD. It is named per machine (a variable or the user's own cargo configuration), never by PATH: with llvm-mingw's `bin` first on PATH, a link for the windows-gnu host fails with `lld: error: unable to find library -lgcc_eh` (run this session), and build scripts are linked for the host.
- rust-lld works as the linker too, without clang: the whole workspace was built and tested that way (1227 tests, see "Other routes"). It needs four flags, two of them with a machine path, so the clang driver stays the simpler setting.
- No rustflags are needed with the clang driver. `-C target-feature=+crt-static` changes nothing for this target (two hello-world builds, with and without it, have the same size and the same imports). rustc itself passes `--unwindlib=libunwind -static-libgcc`, so the unwinder is linked statically.
- What the program then contains and needs is listed under "Licences of what is now linked" below. What Microsoft's terms covered (libcmt, libvcruntime, libucrt and the SDK import libraries, licences.md) is no longer linked.
- Not decided here: the switch of the default Windows target. It needs the owner's answers below and its own package (LIC-2 in its "switch the default Windows target" form).

**2. Tool chain changes on the development PC (`rustup target add`: allowed by the owner's decision in "Licence audit", 2026-12-23; the llvm-mingw download: by the lead's note for this package).**
- `rustup target add x86_64-pc-windows-gnullvm`: installs only the Rust standard library for the target (rust-std 1.100.1, 142 MB).
- llvm-mingw 20261215 unpacked into a new folder `%LOCALAPPDATA%\openstation-tools\llvm-mingw-20261215\` (717 MB). Nothing was put on PATH and no cargo configuration outside the repository was changed.
- After the review nothing more was installed or downloaded. GNU dlltool is part of the Rust tool chain that was already there; the forwarding program for it, the link maps and all build outputs are in this package's build folder.

**3. A licence outside the project's list: the MinGW-w64 runtime (owner's decision needed before a switch).**
- The MinGW-w64 runtime that is linked into every program of this target is under the Zope Public License 2.1, with parts in the public domain and a few files under their own permissive notices. ZPL-2.1 is not one of MIT, Apache-2.0, BSD, ISC, Zlib. It allows commercial use and distribution at no cost; its condition is that the notice goes with the program ("in the documentation and/or other materials provided with the distribution").
- The notice file the MinGW-w64 project asks to be shipped (`COPYING.MinGW-w64-runtime.txt`) contains the paragraph "FIXME: Cephes math lib / Copyright (C) 1984-1998 Stephen L. Moshier" with no explicit licence. None of the 36 runtime objects linked into OpenStation comes from a Cephes file: the source of each was opened at the pinned commit (list below). The paragraph would still be shipped as part of the notice file.
- Recommendation: record ZPL-2.1 (MinGW-w64 runtime) as an exception with scope `linked`, as the fonts and Unicode-3.0 were, and ship `COPYING.MinGW-w64-runtime.txt` and LLVM's `LICENSE.TXT` in the third-party notices (REL-b1b).

**4. The cause of the `x86_64-pc-windows-gnu` crash (corrects ADR-005 and "Unverified" in licences.md).**
- The crash comes from the program's import table, not from the code of wgpu. The program calls a Windows function through an import slot that the Windows loader never filled in, and jumps to a meaningless address. The import table that GNU ld writes for this program is incomplete: 39 imports have no import descriptor.
- The cause is the pair "import libraries made by an llvm-dlltool" and "GNU ld". The hypothesis of ADR-005 and the audit is confirmed. Three builds of the same sources, all linked by GNU ld 2.44, differ only in the dlltool:

  | dlltool that makes the import libraries | Import descriptors in the program | `--version` |
  |---|---|---|
  | the stand-in (the Rust tool chain's `llvm-ar.exe`, LLVM 23.1.5, which runs as llvm-dlltool) | 32 | exit `0xC0000005`, no output |
  | llvm-mingw's `llvm-dlltool.exe` (LLVM 23.1.8) | 32 | exit `0xC0000005`, no output |
  | GNU dlltool 2.44 (in the Rust tool chain's `rust-mingw` component) | 43 | `openstation 0.0.1`, exit 0; `--smoke` passes |

- An llvm-dlltool names the symbols of a library after the DLL (`__IMPORT_DESCRIPTOR_kernel32`), so the libraries of several crates define the same symbol. GNU dlltool names them after the library file (`_head_<path of the library>`), which differs for every crate. With an llvm-dlltool the program has 11 descriptors fewer (kernel32 3 instead of 8, oleaut32 1 instead of 4, user32 2 instead of 3, combase and ole32 1 instead of 2): one descriptor is left for all the libraries that define the same name. GNU ld itself was not traced.
- The other way out is the linker: with the stand-in's libraries, rust-lld instead of GNU ld gives a program that starts.
- ADR-005 says the crash was "reproduced in ... GNU ld and lld". In this session `-C link-arg=-fuse-ld=lld` did not change the linker (the program's linker-version field stayed 2.44, GNU ld), so an lld attempt made that way would have tested GNU ld again. How ADR-005's attempt was made is not recorded.
- The evidence is under "Second data point" below.

**5. Deviations from the brief.**
- The brief says "Build the workspace with rust-lld as the linker". The first full build and test run used llvm-mingw's clang driver, the route Rust documents. After the review the whole workspace was also built and tested with rust-lld (see "Other routes"). Both work.
- The brief says "No code change is committed unless the owner then chooses the switch". The lead note for this package asks for the minimal repository changes with tests, so one test file and a comment in `.cargo/config.toml` are committed. No build setting changed.
- The brief's step 2 asks to compare "the per-frame budget". This package was allowed to run the app only with `--version` and `--smoke`. Start-up and CPU work were measured (see "Start-up" and "CPU work"). The time of a frame with the window open was not.
- The brief's step 3 is written for the case that gnullvm also crashes. gnullvm did not crash, and the step was done all the same as the second data point: the import tables were compared and GNU dlltool was tried.
- The builds used this package's own build folder (one sub-folder per target), not a separate one.

No `// ASSUMPTION:` was added to the code.

**For the integrator: the pointer in `.cargo/config.toml`.** Its comment names "package LIC-3 of docs/plan/licences.md" and the entry "Licence audit" of docs/decisions.md; both exist today. When entry 1 above goes into docs/decisions.md, keep "LIC-3" in its title, so that a search for the package name finds the result.

**Questions for the owner before a switch.**
1. Accept ZPL-2.1 (MinGW-w64 runtime) as a recorded exception, with the notice file shipped as it is (Cephes paragraph included)?
2. Accept an optimized program that is 18 % larger (30.6 MB against 25.9 MB)?
3. Accept that debugging the Windows build then uses DWARF information (lldb, gdb) instead of a PDB file (Visual Studio, WinDbg)?

## Progress

**Done**
- `x86_64-pc-windows-gnullvm`: whole workspace built (debug and release), `--version` and `--smoke` run, all workspace tests run, clippy with warnings denied clean.
- A test that reads the program's import tables and accepts only Windows' own DLLs and API sets, each by its full name (`crates/openstation-app/tests/windows_imports.rs`, 6 tests), green on both targets. It has no third-party dependency.
- `.cargo/config.toml`: a comment that describes the target and what a machine needs for it.
- Import list, sizes, start-up times, the list of everything linked from llvm-mingw (link map), licences read.
- `x86_64-pc-windows-gnullvm` with rust-lld as the linker: whole workspace built, `--version` and `--smoke` run, all workspace tests run.
- CPU work compared between the optimized msvc and gnullvm builds: the parse benchmark and four optimized test binaries.
- Second data point: the gnu crash explained and its cause confirmed with three dlltools; the gnu target starts with GNU dlltool (all workspace tests run there) and with rust-lld; a link map of the gnu program.

**Stubbed** (steps of the brief that stay out)
- Step 2, the time of a frame with the window open, gnullvm against msvc (D32). This package ran the app only with `--version` and `--smoke`, which render two frames. What was measured instead is start-up and CPU work. To do before a switch, on both optimized programs: `openstation-app.exe --smoke-shot shot.png --perf-log frames.txt` (60 frames, slow frames written to the file), and the same with a heavy station (the 1M-triangle box of M2-b5 once it exists).
- Step 4, the Cephes question for the gnu route. The gnu program links 57 MinGW-w64 math objects (list under "Licences, the gnu route"); only one of them (`hypotf`) is among the sources opened for gnullvm. The Rust tool chain does not say which MinGW-w64 commit its libraries were built from, so the source files of the others were not opened. It matters only if the gnu route is ever chosen.

**[UNVERIFIED]**
- The time of a frame (first item of "Stubbed").
- The gnullvm program on another PC, and on Windows 10. It was run on one Windows 11 PC only. This includes the eleven API sets of the import list on Windows 10: Microsoft's pages say Windows 8 for one and "Windows 10 or later" for the C runtime; no Windows 10 PC was at hand.
- CI for this target. Nothing was pushed; `ci.yml` is unchanged.
- The linker named in a user's cargo configuration file (`[target.x86_64-pc-windows-gnullvm] linker = ...`). Every build here named it with the variable `CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER`; the file form is cargo's documented equivalent and is what the launcher writes for msvc today.
- The exact versions of `addr2line`, `object`, `miniz_oxide` and `adler2` inside Rust's standard library for this target: the tool chain's `COPYRIGHT-library.html` does not list them. Their licences were read from other versions of the same crates (below).
- The workspace tests on `x86_64-pc-windows-gnu` linked with rust-lld: not run. Only `--version` and `--smoke` were run there. (With GNU dlltool and GNU ld they were run.)
- The optimized gnu program: only debug builds of the gnu target were made. Its size, and whether the path of the build folder (which GNU dlltool puts into symbol names) stays in an optimized program, were not looked at.
- Which MinGW-w64 version the Rust tool chain's `rust-mingw` libraries are (second item of "Stubbed").
- Why GNU ld leaves the import descriptors out: the mechanism in "Second data point" fits every observation and the dlltool comparison confirms the cause, but GNU ld itself was not traced.
- Two routes that need no llvm-mingw download were not tried, because they change the tool chain beyond what this package was allowed: the `rust-mingw` component for gnullvm (listed by `rustup component list` as `rust-mingw-x86_64-pc-windows-gnullvm`), and the gnullvm host tool chain. The rustc book says of the latter: "When used as the host and building pure Rust programs, no additional C toolchain is required. The only requirements are to install rust-mingw component and to set rust-lld as the linker."

**How to run what exists** (verified this session; `<llvm-mingw>` is the unpacked folder `llvm-mingw-20261215-ucrt-x86_64`):

```
rustup target add x86_64-pc-windows-gnullvm
cargo fetch --locked --target x86_64-pc-windows-gnullvm
set CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=<llvm-mingw>\bin\x86_64-w64-mingw32-clang.exe
cargo build --workspace --offline --target x86_64-pc-windows-gnullvm
cargo test --workspace --offline --target x86_64-pc-windows-gnullvm
cargo build --workspace --release --offline --target x86_64-pc-windows-gnullvm
<build folder>\x86_64-pc-windows-gnullvm\release\openstation-app.exe --version
<build folder>\x86_64-pc-windows-gnullvm\release\openstation-app.exe --smoke
```

**Real result lines**

gnullvm, the app (debug and release gave the same lines):

```
> openstation-app.exe --version
openstation 0.0.1
exit=0
> openstation-app.exe --smoke
smoke: window opened and closed cleanly
exit=0
```

gnullvm, `cargo test --workspace --offline --target x86_64-pc-windows-gnullvm`: exit 0, 1225 passed, 0 failed, 0 ignored. Every result line with tests in it:

| Test binary | Result line |
|---|---|
| ai-core, lib | `test result: ok. 47 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.02s` |
| ai-core, `tests\parallel_calls.rs` | `test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| ai-core, `tests\winhttp_local.rs` | `test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.81s` |
| automation-api, lib | `test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| backup, lib | `test result: ok. 28 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s` |
| controller-comms, lib | `test result: ok. 74 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.05s` |
| kine, lib | `test result: ok. 82 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.38s` |
| kine, `tests\ik_conf.rs` | `test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.93s` |
| mcp, lib | `test result: ok. 43 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.23s` |
| openstation-app, lib | `test result: ok. 325 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.63s` |
| openstation-app, `tests\api_engine.rs` | `test result: ok. 17 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.43s` |
| `tests\assistant_chat.rs` | `test result: ok. 17 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.31s` |
| `tests\batch_rename.rs` | `test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.35s` |
| `tests\delete_paste_plate.rs` | `test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.83s` |
| `tests\e2e_scenarios.rs` | `test result: ok. 30 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.84s` |
| `tests\lines_measure.rs` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.08s` |
| `tests\local_api_stop.rs` | `test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.73s` |
| `tests\mcp_station.rs` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.47s` |
| `tests\multi_rename_pattern.rs` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.16s` |
| `tests\windows_imports.rs` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.31s` |
| program-ir, lib | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| rapid-core, lib | `test result: ok. 227 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s` |
| rapid-core, `tests\corpus_lex.rs` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.35s` |
| `tests\corpus_parse.rs` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.25s` |
| `tests\diagnostics.rs` | `test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.16s` |
| `tests\format_roundtrip.rs` | `test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.28s` |
| `tests\lexer_properties.rs` | `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.75s` |
| `tests\lowering.rs` | `test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.17s` |
| `tests\normalize.rs` | `test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.15s` |
| `tests\parser_properties.rs` | `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.15s` |
| station-model, lib | `test result: ok. 113 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.10s` |
| viewport, lib | `test result: ok. 35 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s` |
| virtual-controller, lib | `test result: ok. 76 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.55s` |
| virtual-controller, `tests\corpus_motion_settings.rs` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s` |

(Rows without a crate name belong to the crate named above them.) That run was made with llvm-mingw's clang driver as the linker and before the review, when the new test file had 4 tests. The run with rust-lld after the review (6 tests in that file) is under "Other routes"; the last runs on the committed files are under "Regression".

gnullvm, `cargo clippy --workspace --all-targets --offline --target x86_64-pc-windows-gnullvm -- -D warnings`: exit 0, no `warning` or `error` line, ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 25s``.

**Regression: the msvc build is unchanged.** The lines of the last run on the committed files are in the section "Regression run on the committed files" at the end of this file.

## Boxes

None. The package is an experiment; it closes no acceptance box.

## Roadmap rows

None (no feature, no scenario id). For the roadmap's notes on the Windows build, the integrator may add: "builds, starts and passes all tests for `x86_64-pc-windows-gnullvm` without Microsoft libraries (LIC-3, 2026-12-23, one Windows 11 PC); not the default target".

---

## Record of the experiment

### What was installed, and from where

| What | Version | Source | Checksum |
|---|---|---|---|
| Rust standard library for the target (`rustup target add x86_64-pc-windows-gnullvm`, rustup 1.29.3, tool chain stable 1.100.1 with host `x86_64-pc-windows-gnu`) | rust-std 1.100.1, 142 MB installed | `https://static.rust-lang.org/dist/2026-11-27/rust-std-1.100.1-x86_64-pc-windows-gnullvm.tar.xz` (the URL in the tool chain's channel manifest) | SHA-256 of the `.tar.xz` in the channel manifest: `3bb7db0c0ccd10dd6f4c4f15929d0a0f7552e6972a3957121c3252d69369d3d7`; rustup checks it itself |
| llvm-mingw, archive `llvm-mingw-20261215-ucrt-x86_64.zip` | release 20261215 "llvm-mingw 20261215 with LLVM 23.1.8"; clang and LLD 23.1.8; MinGW-w64 at commit `6bbf64ca2c67b4571e8bd46024f6cdfe2f9c4875` (the release's `build-mingw-w64.sh`) | `https://github.com/mstorsjo/llvm-mingw/releases/download/20261215/llvm-mingw-20261215-ucrt-x86_64.zip`, 190,743,735 bytes | SHA-256 `3a8a99a53ba23f48e8f9c41214e3170a97aeb1b0b7d9dd2eb4e2c514669a2797`: the digest GitHub publishes for the release asset, equal to the hash of the downloaded file |
| Crates for the target (`cargo fetch --locked --target x86_64-pc-windows-gnullvm`) | one crate the msvc build does not use: `windows_x86_64_gnullvm` 0.52.6 | crates.io | `Cargo.lock` unchanged; it already named the crate |

The archive was unpacked with Windows' `tar.exe` into the new, empty folder `%LOCALAPPDATA%\openstation-tools\llvm-mingw-20261215\`. The build uses from it: `bin\x86_64-w64-mingw32-clang.exe` (a wrapper for clang), LLD, and the libraries under `x86_64-w64-mingw32\lib`. Nothing else in the archive is run.

The crate sets of the two targets differ in one crate (`cargo tree --workspace -e normal,no-proc-macro --prefix none`, 158 crates each): `windows_x86_64_gnullvm` 0.52.6 in place of `windows_x86_64_msvc` 0.52.6, both through winit's `windows-sys` 0.52.

### Build times and program sizes

Wall time on the development PC with 4 jobs while other builds ran; not a benchmark.

| | `x86_64-pc-windows-gnullvm` | `x86_64-pc-windows-msvc` |
|---|---|---|
| Debug build of the workspace, target crates only | 193 s | not timed |
| Release build of the workspace | 485 s (cargo: "8m 04s") | 642 s (cargo: "10m 41s") |
| `openstation-app.exe`, debug (line tables only) | 222,814,208 bytes, debug information inside | 61,253,632 bytes, plus a 218,308,608-byte PDB |
| `openstation-app.exe`, release | 32,081,408 bytes (30.6 MB) | 27,150,336 bytes (25.9 MB), plus a 12,955,648-byte PDB |

The release program for gnullvm has no debug sections (sections: `.text`, `.rdata`, `.data`, `.pdata`, `.tls`, `.reloc`).

### Start-up

Optimized programs, same PC, one after the other, wall time of the whole process from PowerShell. Round 1 ran right after the builds; round 2 is the steady state.

| | msvc | gnullvm |
|---|---|---|
| `--version`, 15 runs, round 1 | median 99 ms (79 to 135) | median 89 ms (77 to 113) |
| `--version`, 15 runs, round 2 | median 79 ms (77 to 80) | median 79 ms (78 to 109) |
| `--smoke`, 6 runs, round 1 | median 911 ms (638 to 1318) | median 680 ms (645 to 880) |
| `--smoke`, 6 runs, round 2 | median 676 ms (634 to 768) | median 658 ms (630 to 691) |

No difference beyond the noise. `--smoke` opens the window, renders two frames and closes it, so this also covers the first two frames; it is not a per-frame measurement.

### CPU work

The same optimized code on both targets, same PC, the two targets run in turn (msvc, gnullvm, msvc, ...), while no build of this package ran. This is the part of the frame budget that can be measured without the window (D32: "a budget for the per-frame CPU work that runs as a test"); it says nothing about drawing.

| What | msvc | gnullvm |
|---|---|---|
| Parse benchmark `cargo bench -p rapid-core` (a 5,023-line module; budget 100 ms, docs/quality.md); criterion's estimate, 6 runs of the benchmark program | median 23.9 ms (22.6 to 25.2) | median 23.4 ms (21.6 to 25.3) |
| kine, lib tests (`cargo test --release`, the test program with `--test-threads=1`, wall time of the process, 9 runs) | median 248 ms (245 to 469) | median 236 ms (234 to 299) |
| kine, `tests\ik_conf.rs` (inverse kinematics, property tests) | median 633 ms (617 to 819) | median 578 ms (560 to 682) |
| virtual-controller, lib tests | median 264 ms (257 to 447) | median 254 ms (251 to 306) |
| station-model, lib tests | median 253 ms (247 to 506) | median 252 ms (245 to 552) |

The gnullvm build is as fast as the msvc build, or a little faster in the kinematics tests. The highest value of each row is the first run. The property tests draw new random cases in every run, so that row compares many runs, not one identical workload.

Three earlier rounds of `cargo bench` for both targets, run while other builds used the PC, gave 29.6, 41.8 and 60.3 ms for msvc and 31.0, 44.9 and 33.9 ms for gnullvm: the load of the PC, not the target, decided the number. The table above is from the quiet runs.

### The import list of the program

`llvm-objdump -p` on the optimized gnullvm program, 30 DLLs:

- Windows system DLLs (20, the same 20 the msvc program imports): `advapi32.dll`, `api-ms-win-core-synch-l1-2-0.dll`, `bcryptprimitives.dll`, `combase.dll`, `dwmapi.dll`, `dxgi.dll`, `gdi32.dll`, `imm32.dll`, `kernel32.dll`, `ntdll.dll`, `ole32.dll`, `oleaut32.dll`, `opengl32.dll`, `setupapi.dll`, `shell32.dll`, `uiautomationcore.dll`, `user32.dll`, `uxtheme.dll`, `winhttp.dll`, `ws2_32.dll`.
- The Universal C Runtime, through 10 API-set names: `api-ms-win-crt-convert-l1-1-0.dll`, `-environment-`, `-filesystem-`, `-heap-`, `-locale-`, `-math-`, `-private-`, `-runtime-`, `-stdio-`, `-string-`.

No `libunwind.dll`, `libc++.dll`, `libwinpthread-1.dll`, no Visual C++ runtime DLL.

Why these are "Windows' own":
- Each of the 19 named system DLLs (all but the API-set name) is in the Windows system folder of the test PC with the product name "Microsoft® Windows® Operating System" in its version resource (checked this session; `vcruntime140.dll`, by contrast, says "Microsoft® Visual Studio®").
- The Universal C Runtime: "The Universal CRT (UCRT) is a Microsoft Windows operating system component. It's included as part of the operating system in Windows 10 or later, and Windows Server 2016 or later." (https://learn.microsoft.com/en-us/cpp/windows/universal-crt-deployment, read this session). OpenStation does not ship it; Windows provides it. The same page: "On Windows 10 or Windows 11, the centrally deployed version matches the version of the operating system." All ten `crt` sets are in the first version of their contract (`l1-1-0`).
- `api-ms-win-core-synch-l1-2-0.dll` gives `WaitOnAddress`, `WakeByAddressAll` and `WakeByAddressSingle` to Rust's standard library (`llvm-objdump -p`). Microsoft's page for `WaitOnAddress` has in its requirements table: minimum supported client "Windows 8 [desktop apps | UWP apps]", DLL "API-MS-Win-Core-Synch-l1-2-0.dll" (https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-waitonaddress, read this session).
- An API set name is not a file and its prefix proves nothing: "an API set name identifies a *contract*, not a file", and "The loader assigns no significance to the prefix; it resolves **api-** and **ext-** names by the same rules. Don't infer availability from the prefix." (https://learn.microsoft.com/en-us/windows/win32/apiindex/windows-apisets, read this session). So the eleven API sets are accepted by their full names only. On the test PC each has a stub file in `System32\downlevel` with the product name "Microsoft® Windows® Operating System" and the description "ApiSet Stub DLL".

The msvc program does not import the C runtime, because Microsoft's static one is inside it. That is the difference this experiment is about.

### The test that keeps it so

`crates/openstation-app/tests/windows_imports.rs` (Windows only, std only). It reads the import table and the delay-load table of the program cargo built for the target under test (`CARGO_BIN_EXE_openstation-app`) with a small reader for the PE format, and accepts a name only if it is one of the 19 DLLs or one of the 11 API sets above, each by its full name. Run-time DLLs of a build chain (`vcruntime*`, `msvcp1*`, `ucrtbased`, `libunwind`, `libc++`, `libstdc++`, `libwinpthread`, `libgcc_s`) are refused with a message that says what to do. Any other API set (`api-...`, `ext-...`, also a later version of a listed one) and any other new name is refused with a message that says where its list is.

- `the_program_imports_only_dlls_that_are_part_of_windows`: the real program.
- `the_reader_lists_the_import_table_of_a_program_file`: a hand-built program file.
- `the_reader_lists_the_delay_load_table_too`: a hand-built file with a delay-load table (32-byte entries, the name's address 4 bytes in); its names are listed, `libunwind.dll` there is refused, a cut table and a table that points nowhere are errors.
- `an_api_set_that_is_not_in_the_list_is_refused`: an extension set, a set of another family, an unlisted `crt` set and later versions of listed sets are refused; the listed ones pass in any letter case.
- `a_program_that_needs_a_tool_chain_dll_is_refused`: the rule fails for `libunwind.dll`, `VCRUNTIME140.dll` and six more, and for an unknown name.
- `a_damaged_program_file_is_an_error_not_a_pass`: an empty file, a text file, a cut import table and a table that points nowhere are errors.

That the first test can fail on the real program was checked by taking `winhttp.dll` out of the list for one run: `test the_program_imports_only_dlls_that_are_part_of_windows ... FAILED`, with "winhttp.dll is not in the list of Windows' own DLLs; if Windows 10 and 11 ship it, add it to WINDOWS_DLLS in crates/openstation-app/tests/windows_imports.rs, otherwise remove the dependency that imports it". The entry was put back.

Checks made after the review, each by changing the test file for one run and putting it back:
- The name's place in a delay-load entry changed from 4 to 8: `the_reader_lists_the_delay_load_table_too ... FAILED` (the names come out empty).
- The size of a delay-load entry changed from 32 to 20: the same test and the API-set test fail ("the delay-load table points outside every section").
- The old rule put back (any `api-ms-win-` or `ext-ms-win-` name passes): `an_api_set_that_is_not_in_the_list_is_refused ... FAILED`.
- The reader against a real file with a delay-load table: for `shell32.dll` of the test PC (file version 10.0.26100.9549) it lists 79 names from the import table and 139 from the delay-load table, the same counts and the same first and last names as `llvm-readobj --coff-imports`. The real OpenStation programs have no delay-load table today (`llvm-objdump -p`: the entry is zero).

The gnu target (below) imports five more names: `msvcrt.dll`, `userenv.dll`, `rpcrt4.dll`, `propsys.dll` and the API set `api-ms-win-core-winrt-error-l1-1-0.dll`. They are not in the lists, because that target is not a supported build, and the test refuses them (run on the gnu program, see "Second data point"). The first version of this file counted four: the API set went unseen, because the first rule accepted every `api-ms-win-` name. That is the gap the full-name rule closes.

### Other routes for the same target

- **rust-lld directly, with only llvm-mingw's library folder** (the brief's wording). For the last link of the optimized app: `cargo rustc --release -p openstation-app --bin openstation-app --target x86_64-pc-windows-gnullvm -- -C linker=rust-lld -C linker-flavor=ld.lld -C link-self-contained=no -L native=<llvm-mingw>\x86_64-w64-mingw32\lib -C link-arg=<llvm-mingw>\x86_64-w64-mingw32\lib\crt2.o`. Result: same size (32,081,408 bytes), the same 30 imports, `openstation 0.0.1`, `smoke: window opened and closed cleanly`, exit 0. It needs no clang, but more flags, and two of them carry a machine path.
- **rust-lld for the whole workspace** (after the review), in a build folder of its own, with two variables in place of the clang driver:

  ```
  set CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=rust-lld
  set CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_RUSTFLAGS=-C linker-flavor=ld.lld -C link-self-contained=no -L native=<llvm-mingw>\x86_64-w64-mingw32\lib -C link-arg=<llvm-mingw>\x86_64-w64-mingw32\lib\crt2.o
  cargo test --workspace --offline --target x86_64-pc-windows-gnullvm
  ```

  Exit 0 after 361 s (build and tests), 1227 passed, 0 failed, 0 ignored. The result line of every test binary is the same as in the table above, apart from the times, except `tests\windows_imports.rs`: `test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.15s` (and, for example, openstation-app, lib: `test result: ok. 325 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.03s`). The debug program of that build: 222,814,208 bytes, 30 imported DLLs, linker-version field 14.0 (LLD), `openstation 0.0.1` exit 0, `smoke: window opened and closed cleanly` exit 0. clang is not run at all on this route; llvm-mingw gives only its library folder.
- **`-C link-self-contained=yes` with llvm-mingw's libraries** fails (tried on a hello-world): the `crt2.o` that rust-std ships for the target does not fit llvm-mingw's runtime libraries (`rust-lld: error: undefined symbol: _gnu_exception_handler`, `__mingw_app_type`, `__native_startup_lock` and others). That mode is presumably meant for the `rust-mingw` component (not tried, see [UNVERIFIED]).

### Second data point: `x86_64-pc-windows-gnu`

Built in the same build folder with the existing `dlltool` stand-in on PATH: `cargo build -p openstation-app --offline --target x86_64-pc-windows-gnu`, exit 0 in 183 s.

1. The crash is reproduced. `openstation-app.exe --version`: exit code `0xC0000005`, no output.
2. Where it stops (lldb from llvm-mingw, running `--version`): `stop reason = Exception 0xc0000005 encountered at address 0x5ff4378: User-mode data execution prevention (DEP) violation at location 0x05ff4378`. The program jumped to the address `0x05FF4378` and tried to run it.
3. What that address is. The program's `.idata` section (its import data) is at `0x5FF1000`, size `0x409C`, relative to the image. `0x5FF4378` is, relative to the image, the hint/name entry of `GetCurrentThreadId`. An import slot holds this value in the file, and the Windows loader replaces it with the function's address when it loads the DLL. Here the slot was never replaced, and the program called through it.
4. Why it was not replaced. The import directory has 32 descriptors (one per DLL block; `kernel32.dll` three times). The import slots at `0x5FF26B0`-`0x5FF26F8` (9 slots), `0x5FF2718`-`0x5FF2758` (8) and `0x5FF29E8`-`0x5FF2A98` (22) lie between the ranges of the descriptors and belong to none. They are 39 imports of several DLLs with no terminator between them, among them `GetLastError`, `LoadLibraryExW`, `GetProcAddress`, `HeapAlloc`, `SysFreeString`, `QueryPerformanceCounter`, `GetCurrentThreadId`, `TlsGetValue`, `WaitForSingleObject`, `OleInitialize`. The loader only fills slots that a descriptor names.
5. Where the import libraries come from. The stand-in `dlltool.exe` has the same SHA-256 as the tool chain's `llvm-ar.exe` and answers `--version` with "OVERVIEW: llvm-dlltool". The rlibs of eleven crates carry import-library members named after DLLs (`windows`, `windows_core`, `windows_result`, `windows_strings`, `windows_sys`, `windows_future`, `windows_threading`, `windows_numerics`, `libloading`, `parking_lot_core`, `getrandom`; `llvm-ar t`). Five of them were looked into, and each defines the same symbols for the same DLL: `windows_result`, `windows_strings`, `parking_lot_core`, `libloading` and `windows_threading` each define `__IMPORT_DESCRIPTOR_kernel32`, `__NULL_IMPORT_DESCRIPTOR` and `kernel32_NULL_THUNK_DATA` (`llvm-nm --defined-only`).
6. The same objects, another linker. The last link repeated with rust-lld (`cargo rustc -p openstation-app --bin openstation-app --target x86_64-pc-windows-gnu -- -C linker=rust-lld -C linker-flavor=ld.lld -C link-self-contained=yes`): the linker-version field of the program changes from 2.44 (GNU ld) to 14.0 (LLD), and

   ```
   > openstation-app.exe --version
   openstation 0.0.1
   exit=0 (0x00000000)
   > openstation-app.exe --smoke
   smoke: window opened and closed cleanly
   exit=0 (0x00000000)
   ```
7. `-C link-arg=-fuse-ld=lld` is not a way to get LLD here: the link succeeds, the linker-version field stays 2.44 and the program still crashes.

8. GNU dlltool in place of the stand-in (after the review; the brief's step 3). The Rust tool chain's `rust-mingw` component has a GNU dlltool (`<sysroot>\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained\dlltool.exe`, "GNU Binutils 2.44"), but no assembler, and GNU dlltool writes assembly text and runs `as` on it. Alone it fails with "dlltool.exe: CreateProcess". llvm-mingw's clang was used as its assembler through a small forwarding program (it adds `-S <assembler>` for dlltool, and for clang adds `-c` and drops GNU's `--64`, which clang refuses with "unknown argument: '--64'"). So the import libraries are GNU dlltool's, assembled by clang. rustc was pointed at it with `-C dlltool=<forwarder>` in `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS`, and the app was built again: `cargo build -p openstation-app --offline --target x86_64-pc-windows-gnu`, exit 0 in 197 s. Linker-version field 2.44 (GNU ld), 240,320,854 bytes, and

   ```
   > openstation-app.exe --version
   openstation 0.0.1
   exit=0 (0x00000000)
   > openstation-app.exe --smoke
   smoke: window opened and closed cleanly
   exit=0 (0x00000000)
   ```

   The program has 43 import descriptors for 25 DLLs (`kernel32.dll` 8 times, `oleaut32.dll` 4, `user32.dll` 3); the crashing one has 32 for the same 25 DLLs. In the rlib of `windows_result` the import members are now named `kernel32.dllh.o`, `kernel32.dllt.o`, `kernel32.dlls00000.o` and so on, and define `_head_<path of the library file>` and `<path of the library file>_iname` in place of `__IMPORT_DESCRIPTOR_kernel32`. The path is the full path of the build folder, so these names differ for every crate (and they carry the path of the build folder into the object files).
9. llvm-mingw's llvm-dlltool in place of the stand-in (LLVM 23.1.8 against the stand-in's 23.1.5; `-C dlltool=<llvm-mingw>\bin\llvm-dlltool.exe`), again GNU ld: build exit 0 in 144 s, 32 import descriptors, and `--version` ends with exit code `0xC0000005` and no output. A newer llvm-dlltool does not help.
10. The workspace tests on the gnu target with GNU dlltool and GNU ld: `cargo test --workspace --no-fail-fast --offline --target x86_64-pc-windows-gnu`, 351 s, 1226 passed, 1 failed. Every test binary has the same result line as for gnullvm apart from the times, except `tests\windows_imports.rs`: `test result: FAILED. 5 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.28s`. The failure is the expected one: `the_program_imports_only_dlls_that_are_part_of_windows` refuses the five names this target adds, for example "msvcrt.dll is not in the list of Windows' own DLLs; ..." and "api-ms-win-core-winrt-error-l1-1-0.dll is an API set that is not in the list; a Windows that lacks it does not start the program. ...".
11. What the gnu program links (link map of the GNU ld link, `-C link-arg=-Wl,-Map=<file>`; the section "Archive member included to satisfy reference" and the `LOAD` lines). Apart from Rust's own objects and import members:
    - start-up object `crt2.o`;
    - libgcc: two objects, `libgcc.a(_ctors.o)` and `libgcc_eh.a(unwind-seh.o)`;
    - `libmingw32.a`, 20 members; `libmingwex.a`, 10 members (`cosl_internal`, `cossin`, `exp2l`, `hypotf`, `internal_logl`, `ldexp`, `log2l`, `mingw_matherr`, `powi`, `sinl_internal`);
    - the static part of `libmsvcrt.a`, 51 members: 47 math functions (`acosf`, `acosh`, `acoshf`, `asinf`, `asinh`, `asinhf`, `atan2`, `atan2f`, `atanf`, `cbrt`, `cbrtf`, `ceil`, `ceilf`, `cos`, `cosf`, `coshf`, `exp`, `exp2`, `exp2f`, `expf`, `floor`, `floorf`, `fma`, `fmaf`, `fmod`, `fmodf`, `frexp`, `hypot`, `log`, `log1p`, `log1pf`, `log2`, `log2f`, `logf`, `pow`, `powf`, `rint`, `rintf`, `round`, `roundf`, `sin`, `sinf`, `sinhf`, `tanf`, `tanhf`, `trunc`, `truncf`) and `acrt_iob_func`, `__p__commode`, `__p__fmode`, `invalid_parameter_handler`;
    - **no winpthreads**: `libpthread.a` is given to the linker (a `LOAD` line), but the map names no member of it, and the program imports no `libwinpthread-1.dll`.

Reading: with several import libraries that define the same descriptor symbol for one DLL, GNU ld 2.44 keeps one descriptor and places the import entries of the others where no descriptor covers them; LLD handles such libraries by DLL name, and GNU dlltool does not make such libraries. Points 1 to 11 are observations. Points 8 and 9 confirm the cause (which dlltool makes the libraries decides, with GNU ld); how GNU ld comes to drop the descriptors was not traced inside GNU ld.

What it means: the gnu target starts in two ways, with GNU dlltool (all tests but the import list pass) or with rust-lld, and needs no download for its libraries (they come with the Rust tool chain). It stays the second choice: it links libgcc (GPL with the GCC Runtime Library Exception), it uses the old `msvcrt.dll` and therefore links 57 math objects of MinGW-w64 whose sources were not checked, its import list has five names nobody has reviewed, and the working GNU dlltool needs an assembler that the Rust tool chain does not ship.

## Licences of what is now linked

"Linked" means inside the gnullvm program. The link map of the optimized program (`-Wl,-Map`) lists every object that contributes a section; apart from Rust's own objects it names 41, all from llvm-mingw:

- MinGW-w64 start-up objects: `crt2.o`, `crtbegin.o`, `crtend.o`.
- `libmingw32.a`, 12 members: `_newmode`, `cinitexe`, `dllargv`, `gccmain`, `merr`, `pseudo-reloc`, `pseudo-reloc-list`, `tlssup`, `wildcard`, `xncommod`, `xthdloc`, `xtxtmode`.
- `libmingwex.a`, 12 members: `__mingw_setusermatherr`, `CRT_fp10`, `dmisc`, `gdtoa`, `gmisc`, `misc` (the gdtoa number conversion), `guard_dispatch`, `mingw_cfguard_support`, `loadcfg`, `hypotf`, `mingw_fprintf`, `mingw_pformat`.
- The static part of `libmsvcrt.a` (the UCRT flavour), 9 members: `__initenv`, `__p___initenv`, `sincos`, `sincosf`, `ucrt___local_stdio_printf_options`, `ucrt__getmainargs`, `ucrt_amsg_exit`, `ucrt_fprintf`, `ucrt_vfprintf`.
- LLVM libunwind, 5 objects: `libunwind.cpp`, `UnwindLevel1.c`, `UnwindLevel1-gcc-ext.c`, `UnwindRegistersSave.S`, `Unwind-seh.cpp`.

Not linked: winpthreads, libc++, compiler-rt builtins, libgcc, anything from Microsoft's Visual Studio or Windows SDK.

| Linked | Licence | Text opened | The sentence on use | On the project's list? |
|---|---|---|---|---|
| MinGW-w64 runtime (the 36 objects above) | Zope Public License 2.1 for the project's own code; many files "placed in the Public Domain"; gdtoa and the printf formatter under their own notices | In the archive: `x86_64-w64-mingw32\share\mingw32\COPYING` and `COPYING.MinGW-w64-runtime.txt`. At the pinned commit: `COPYING`, `DISCLAIMER`, `DISCLAIMER.PD` and the source file of each of the 36 objects (see the Cephes note below) | "Redistribution and use in source and binary forms, with or without modification, are permitted provided that the following conditions are met: ... 2. Redistributions in binary form must reproduce the accompanying copyright notice, this list of conditions, and the following disclaimer in the documentation and/or other materials provided with the distribution." gdtoa: "Permission to use, copy, modify, and distribute this software and its documentation for any purpose and without fee is hereby granted, provided that the above copyright notice appear in all copies". The printf formatter: "This is free software. You may redistribute and/or modify it as you see fit, without restriction of copyright." `pseudo-reloc.c`: "This source code is offered for use in the public domain. You may use, modify or distribute it freely." | **No: ZPL-2.1 is outside the list.** Free for commercial use, with the notice. Needs the owner's exception |
| LLVM libunwind | Apache-2.0 WITH LLVM-exception (also offered under the older NCSA and MIT terms) | `LICENSE.TXT` at the root of the archive; `libunwind/LICENSE.TXT` at `llvmorg-23.1.8` | "each Contributor hereby grants to You a perpetual, worldwide, non-exclusive, no-charge, royalty-free, irrevocable copyright license to reproduce, prepare Derivative Works of, publicly display, publicly perform, sublicense, and distribute the Work and such Derivative Works in Source or Object form." The exception: "if, as a result of your compiling your source code, portions of this Software are embedded into an Object form of such source code, you may redistribute such embedded portions in such Object form without complying with the conditions of Sections 4(a), 4(b) and 4(d) of the License." | Yes (Apache-2.0) |
| `windows_x86_64_gnullvm` 0.52.6: the import library `lib/libwindows.0.52.0.a` (names of Windows functions, no code of Microsoft's runtime). Written by Microsoft's windows-rs project; it replaces `windows_x86_64_msvc` 0.52.6 of the same project and licence | MIT OR Apache-2.0 | `license-mit` and `license-apache-2.0` in the crate folder of the cargo registry | "Permission is hereby granted, free of charge, to any person obtaining a copy of this software ... to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software" | Yes |
| Rust standard library for gnullvm: the msvc set (licences.md) plus `addr2line`, `gimli`, `object`, `memchr`, `miniz_oxide`, `adler2`, `libc` (it reads its own debug information for backtraces) | `gimli` MIT OR Apache-2.0, `memchr` Unlicense OR MIT, `libc` MIT OR Apache-2.0 (`<sysroot>/share/doc/rust/COPYRIGHT-library.html`); `addr2line` Apache-2.0 OR MIT (its repository's `Cargo.toml` and `LICENSE-MIT`); `object` Apache-2.0 OR MIT, `miniz_oxide` MIT OR Zlib OR Apache-2.0, `adler2` 0BSD OR MIT OR Apache-2.0 (`Cargo.toml` of the copies in the cargo registry) | as named | `addr2line`: "Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction" | Yes, taking the MIT or Apache side. Versions of four of them [UNVERIFIED], see Progress |
| MinGW-w64 import libraries (`libkernel32.a` and the like): names of Windows functions only | part of the MinGW-w64 runtime | as the first row | as the first row | as the first row |

Needed by the program at run time, not shipped by OpenStation: the Universal C Runtime of Windows 10 and 11 (above).

Tools the build runs, not in the program:
- clang and LLD from llvm-mingw: Apache-2.0 WITH LLVM-exception (the archive's `LICENSE.TXT`).
- llvm-mingw's own wrappers and scripts: ISC. "Permission to use, copy, modify, and/or distribute this software for any purpose with or without fee is hereby granted, provided that the above copyright notice and this permission notice appear in all copies." (`LICENSE.txt` of the llvm-mingw repository at tag 20261215).
- The archive also holds programs under the GPL (make, gendef, busybox, each with its `COPYING` or `LICENSE` file). The build does not run them.

Notes the MinGW-w64 notice file brings with it:
- **Cephes.** `COPYING.MinGW-w64-runtime.txt` says "FIXME: Cephes math lib / Copyright (C) 1984-1998 Stephen L. Moshier" and gives no licence for it. The source file of each of the 36 linked runtime objects was opened at the pinned commit (under `mingw-w64-crt/`: `crt/`, `misc/`, `cfguard/`, `gdtoa/`, `math/`, `stdio/`). None mentions Cephes or Moshier. 28 say "This file has no copyright assigned and is placed in the Public Domain" (or, `pseudo-reloc.c`, "THIS SOFTWARE IS NOT COPYRIGHTED"); the four gdtoa files carry the Lucent notice; `mingw_fprintf.c` and `mingw_pformat.c` say "This is free software. You may redistribute and/or modify it as you see fit, without restriction of copyright."; `math/hypotf.c` refers to the package's `DISCLAIMER` (ZPL-2.1); `crt/cinitexe.c` has no notice of its own, so the package's `COPYING` (ZPL-2.1) applies. The MinGW-w64 project recommends shipping the whole file: "you can simply copy COPYING.MinGW-w64-runtime.txt into your package to fulfill the license requirements of the MinGW runtime" (`COPYING.MinGW-w64.txt`).
- **Wine headers.** The same file says some headers and IDL files came from Wine under the LGPL. OpenStation compiles no C code, so no header of the archive is used.
- **winpthreads** (MIT and BSD-3-Clause, `COPYING.winpthreads.txt`) is in the archive but not linked.

What the route removes: the three Microsoft libraries and the SDK import libraries of licences.md, the xwin download, and the Microsoft licence prompt of the launcher.

### Licences, the gnu route

For the second choice only (`x86_64-pc-windows-gnu`); what is linked is point 11 of "Second data point". The libraries are those of the Rust tool chain's `rust-mingw` component.

| Linked | Licence | Text opened | The sentence on use | On the project's list? |
|---|---|---|---|---|
| libgcc, two objects (`_ctors.o`, `unwind-seh.o`) | GPL version 3 or later with the GCC Runtime Library Exception 3.1 | `<sysroot>/share/doc/README.txt` ("licensed either under the terms of the GNU General Public License, or the GNU General Public License with the GCC Runtime Library Exception") and `<sysroot>/share/doc/COPYING.RUNTIME` | "You have permission to propagate a work of Target Code formed by combining the Runtime Library with Independent Modules, even if such propagation would otherwise violate the terms of GPLv3, provided that all Target Code was generated by Eligible Compilation Processes. You may then convey such a combination under terms of your choice, consistent with the licensing of the Independent Modules." A process is eligible "if it is done using GCC, alone or with other GPL-compatible software, or if it is done without using any work based on GCC." | **No: GPL is outside the list.** The exception allows a program under any terms; it needs the owner's exception (licences.md already records this reading for the host tool chain) |
| MinGW-w64 runtime: `crt2.o`, 20 members of `libmingw32.a`, 10 of `libmingwex.a`, 51 of `libmsvcrt.a` | as for gnullvm: ZPL-2.1, public domain, own notices | The tool chain ships no notice file for it; its `README.txt` names the MinGW-w64 project as the source. The texts read are those of the first table (llvm-mingw's copy of the project's notice files). Which MinGW-w64 version these libraries are is [UNVERIFIED] | as in the first table | **No: ZPL-2.1**, as for gnullvm. The Cephes question is open for its 57 math objects (see "Stubbed") |
| winpthreads | MIT, and BSD-3-Clause for the parts from Lockless Inc. | `COPYING.winpthreads.txt` in the llvm-mingw archive | "Permission is hereby granted, free of charge, to any person obtaining a copy of this software ... to deal in the Software without restriction"; for the Lockless parts: "Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the following disclaimer in the documentation and/or other materials provided with the distribution." | Yes. **Not linked today**: the link map names no member of `libpthread.a`, and no `libwinpthread-1.dll` is imported. No winpthreads notice is needed for this program; it would be if a later change pulls a member in, which a link map shows |

Needed at run time on this route, not shipped by OpenStation: `msvcrt.dll`, the old C runtime that Windows contains.

## Recommendation

1. **Switch the Windows build to `x86_64-pc-windows-gnullvm`**, after the owner's three answers (ZPL-2.1 exception, 18 % size, DWARF debugging). Everything the experiment could check holds: no Microsoft library, only Windows' own DLLs, all tests (with either linker), clippy, start-up, CPU work.
2. Before the switch, measure the time of a frame on both optimized programs (`--smoke-shot shot.png --perf-log frames.txt`, then a heavy station), and run the program once on a second PC and on Windows 10. CPU work and start-up are already equal.
3. The switch is its own package (LIC-2 in its "switch the default Windows target" form). What it has to do, from this run:
   - Launcher: a tool chain route that downloads the pinned llvm-mingw archive (URL, size and SHA-256 above), unpacks it under `%LOCALAPPDATA%\openstation-tools\`, runs `rustup target add`, and writes `[target.x86_64-pc-windows-gnullvm] linker = '<folder>\bin\x86_64-w64-mingw32-clang.exe'` into the user's cargo configuration (as the xwin route does for msvc today). It must not put the folder on PATH. The xwin route and the Microsoft licence prompt go.
   - `$Triple`, CI `--target`, `pack`, and the docs that name the triple.
   - Third-party notices: `COPYING.MinGW-w64-runtime.txt` and LLVM's `LICENSE.TXT`; the licence policy file gets the ZPL-2.1 exception.
   - Keep `windows_imports.rs`; it already covers the target.
4. Try first, with the owner's OK, the route that needs no download from outside the Rust project: the `rust-mingw` component for gnullvm with rust-lld (see [UNVERIFIED]). If it works, the launcher needs only rustup, and the repository's `.cargo/config.toml` can carry the whole setting.
5. Keep `x86_64-pc-windows-gnu` as a known fallback, not as the choice. It starts with rust-lld, or with GNU dlltool; it must never be built with an llvm-dlltool and GNU ld together. ADR-005's sentence on the crash and the "Unverified" line of licences.md can be corrected from decision 4.

## Regression run on the committed files

Run after the review fixes and after the last edit of the two changed code files, on the development PC, 2026-12-23.

`cargo test -p openstation-app --offline --target x86_64-pc-windows-msvc`: exit 0, 426 passed, 0 failed.

| Test binary | Result line |
|---|---|
| lib | `test result: ok. 325 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.99s` |
| `tests\api_engine.rs` | `test result: ok. 17 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.19s` |
| `tests\assistant_chat.rs` | `test result: ok. 17 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.20s` |
| `tests\batch_rename.rs` | `test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.58s` |
| `tests\delete_paste_plate.rs` | `test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.06s` |
| `tests\e2e_scenarios.rs` | `test result: ok. 30 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.53s` |
| `tests\lines_measure.rs` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s` |
| `tests\local_api_stop.rs` | `test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.71s` |
| `tests\mcp_station.rs` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.98s` |
| `tests\multi_rename_pattern.rs` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s` |
| `tests\windows_imports.rs` | `test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s` |

- `cargo clippy --workspace --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings`: exit 0, no `warning` or `error` line.
- `cargo fmt --all --check`: no output, exit 0.
- `cargo test -p openstation-app --test windows_imports --offline --target x86_64-pc-windows-gnullvm` (clang driver as the linker): `test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.18s`.
- `cargo clippy -p openstation-app --all-targets --offline --target x86_64-pc-windows-gnullvm -- -D warnings`: exit 0, no `warning` or `error` line.

The two whole-workspace runs made after the review (gnullvm with rust-lld, 1227 passed; gnu with GNU dlltool, 1226 passed and the expected failure) used the test file before its last edit, which changed a comment only.

Not run by this package: the launcher's `smoke` and `doctor` (they build into a shared folder; the integration step runs them), and the tests of the other crates on msvc (no file of theirs changed).
