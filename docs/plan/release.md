# Release: diagnostics, first run, crash sweep, scenario audit, installers, CI, versioning - brief

**Packages:** REL-a, REL-b (split below into REL-a1, REL-a2, REL-a3a … REL-a3c, REL-a4a, REL-a4b, REL-a5, REL-a6a … REL-a6d, REL-a7, REL-a8a, REL-a8b, REL-b1a, REL-b1b, REL-b2 … REL-b5) - **Closes:** prepares and partly closes the charter's release boxes: "No known crash-level bugs; all error paths produce actionable messages." (crash sweep, crash reports, malformed-file tests, error-text audit); "Every feature in the milestones has at least one green E2E scenario; the full suite passes on all three OSes" (scenario audit REL-a8, CI on three systems); "A fresh user installs from the CI-built installer, opens the bundled sample station, and reaches a simulated program run in under 30 minutes without reading documentation." (sample, welcome, installers - the box stays open until a tagged CI build exists and a person has done the trial); "CHANGELOG, version tag, installers, and user guide are current." (procedure, scripts, release workflow; the tag is pushed to the project's GitHub repository). Also extends the CI jobs that close M0 "`cargo build && cargo test` green on all three OSes in CI"; M1's benchmark job (M1-a5) and nightly fuzz workflow (M1-a3) are created by the M1 brief and only extended here. - **Researched:** 2026-12-23

**Checked by a second pass 2026-12-23:** 41 facts confirmed, 9 corrected, 2 moved to unverified (and 1 assumption moved to fact: Rust's stdout after `AttachConsole`). The second pass also corrected 12 code claims and changed the design in 9 places. They are marked "(2nd pass)" where it matters.

**Reconciled with the plan 2026-12-23:** scenario ids are now SC-M0-02/03, the log follows D17 with a fallback, redaction builds on `Redactor::scrub`, every new command sets `kind: CmdKind` on its `Spec` (ENG-1), netguard and the shared helpers (fuzzkit, timefmt, Headless) are used, U9 and U10 became REL-a8 and an extended REL-a4, oversized packages were split, CI (now available) is named per check, and the text is cleaned for a public repository.

Scope note: REL-c (`docs/plan/xplat.md`: macOS/Linux compile checks, HTTPS and secret store there, launcher parity, `system.info`) is a separate package. REL-b2 depends on it for builds on macOS/Linux, and REL-c6 adds the non-Windows CI checks beside REL-b3. The diagnostics bundle puts REL-c4's `system.info` rows in when that command exists.

Coordination with other briefs:
- `docs/plan/northstar.md` (M4-d1) creates `crates/openstation-app/src/samples.rs` (builders `plasmacut_01()` / `pickandplace_01()` that drive engine commands) and the blessed file `e2e/northstar/plasmacut-01/station.ostation`, kept equal to its builder by `northstar_station_files_match_their_builders`. REL-a5 adds to that module and embeds that file. It never creates a second `samples.rs` or a second sample file.
- Scenario ids (D30): this brief owns **SC-M0-02** (first run) and **SC-M0-03** (diagnostics and crash report). xplat owns SC-M0-04 (launchers) and SC-M0-05 (`system.info`). New scenarios written by REL-a8b take the next free id of their milestone at integration.
- Command names (D28): `sample.open`, `welcome`, `diagnostics`, `diagnostics.save`, `log.level`, `crash.list`, `crash.show` belong to this brief; M8-ev2 rewires UI to them and never adds a second name (its proposed `open sample=true` is dropped, C17). Stop uses `sim.stop` (the Simulations manager's name, D28).
- ADR numbers: the next free number when the package lands (other briefs claim numbers in parallel).

## What exists

Start-up, samples, first window
- `crates/openstation-app/src/main.rs:79-422` reads flags by hand. `--version` prints `openstation {CARGO_PKG_VERSION}` (`:82-85`). There is no `--help` flag (2nd pass). There is no panic hook, no logger and no `windows_subsystem` attribute in the workspace: Grep `set_hook|take_hook|windows_subsystem|with_icon` over `crates/` finds nothing. So the optimized Windows exe opens a console window when it is started from a shortcut.
- `ui.rs:477` `OpenStationApp::new` always starts on `AppState::demo()` (`ui.rs:534`). Smoke and verification runs keep settings, recent files and process templates in memory (`ui.rs:502-523`). Every new store must follow that pattern.
- `state.rs:249` `AppState::demo()`: a built-in demo station (IRB 4600 at the origin, Table, Plate, `wobj_plate`, Target_10..40, `Path_10` with MoveJ, MoveL and MoveC). It is code, not a file.
- `ui/cell.rs:1005-1014` `open_sample_cell` writes the synthetic sample backup (`imported::write_sample_backup`, `imported.rs:4221`) to `%TEMP%\OpenStation\sample-cell` once and opens it. It is reached through `Command::OpenSample` (`ui/shell.rs:24`), the File menu and the flag `--sample-cell`. **No engine command opens it** (2nd pass: Grep `name: "sample` in `api/commands.rs` finds nothing). That is a gap against the house rule.
- How a run starts today: the Home ribbon's Simulate button (`ui/ribbon.rs:564-568`, `Command::Simulate`), F5 (`ui/keys.rs:266`), and the engine command `simulate entry=` (`api/commands.rs:725-731`, `edits: false`). A fresh user already sees a station and can press F5, but nothing tells them so, and no bundled sample *station file* exists.
- `e2e/samples/plasma-plate.step` and `plasma-plate.sat` are synthetic parts only. North-star "PlasmaCut-01" is specified in `docs/north-star.md`; its station and program files are package M4-d1 (not built).
- Recovery: an autosave and an offer at the next start (`ui.rs:639-645`; `recovery.rs:27` puts the copies in `autosave` next to the settings; on Windows a lock file held without sharing tells a running copy from one left behind, `recovery.rs:7-12,40-49`). Config folder: `%APPDATA%\OpenStation`, `~/Library/Application Support/OpenStation`, `$XDG_CONFIG_HOME/openstation` (`recent.rs:21-46`). `settings.txt`, `recent.txt`, `processes.json`, `autosave/` and `api.txt` live there.
- **There is no "work folder" in the code** (2nd pass: Grep finds only a comment in `settings.rs:19`). The design below writes no sample file at all.

Engine and AI tool layer (2nd pass)
- A command is a `Spec { name, summary, params, edits, run }` in `api/commands.rs` `SPECS` (`api.rs:421-431,545`). Handlers sit in submodules (`run: super::aicmds::preview`, `commands.rs:1101`). Parameter kinds are the enum `Kind` (`Bool`, `Integer`, `Text`, `Choice(&[..])`, `File`, …; `api.rs:338-363`); the command classification that ENG-1 adds to `Spec` is a different type, `CmdKind` (below). `Ctx { app: &mut AppAutomation, settings: Option<&mut Settings> }` (`api.rs:328-333`).
- `AppAutomation` (`hook.rs:31-46`) holds `state`, `last_sim`, `clip`, `templates` and `previews`. It has no config or crash folder, so a `diagnostics` command has no folder to read until one is added.
- **`Kind::File` does not make MCP or the assistant ask.** A fixed list does: `agent::always_asks` (`agent.rs:73-85`: open, save, import, station.new, export.backup, export.program, export.geometry, measure.export). `agent::destructive` (`agent.rs:87-91`) marks commands that replace the station. `agent::hidden` (`agent.rs:66-68`) hides `mcp.*` and `ai.*`. Package ENG-1 (`docs/completion-plan.md`, first in the app lane, D15) adds `pub enum CmdKind { Read, Edit, Setting, File, Controller }` and the field `kind: CmdKind` on `api::Spec`, sets it on every existing command, and derives `agent::is_reading`, try-on-a-copy and the always-ask rules from it. Every command this brief adds sets `kind`; no package here puts a command on a name list for asking or reading. `agent::destructive` (deletes, uncalls, `open`, `station.new`) is a separate hint that ENG-1 does not derive from the kind.

Logging and errors
- No logging crate is a direct dependency. `log` 0.4.35 is in the build through eframe, egui, egui-wgpu, egui-winit, epaint, gpu-allocator, naga, rfd, vello_common and wgpu* (`cargo tree --offline -p openstation-app --target x86_64-pc-windows-msvc -i log -e normal --depth 1`, re-run by the second pass). `tracing` 0.1.44 comes only through winit and zbus. No `tracing-subscriber` is in `Cargo.lock`. No dependency enables a `log` max-level feature: `-e features` shows only `default`, `std` and `alloc`.
- The only log in the app is the Controller tab's event log. Each new status line becomes a `VcEvent`, kept in memory, at most 500 (`ui/controller.rs:31-103`; `log_status` at `:88`, `is_warning` at `:65`). `--perf-log <file>` writes slow frames (`perf.rs`).
- `eprintln!`/`println!` appear only in `main.rs` (CLI output, allowed by `#[allow]` at `main.rs:79`) and in examples and tests. `--mcp` logs to stderr (`main.rs:128`).
- Secret masking exists for engine calls: `api.rs:132` `const SECRET_KEYS: [&str; 5] = ["key", "token", "secret", "password", "api_key"]` (private). `Call::masked` is at `:137` and `masked_line` at `:150`. There is also `ai-core/src/http.rs:47` `redacted()`. M8-3c3 (m8-s6-everywhere) adds `ai_core::secrets::Redactor` (value-based scrubbing of every registered secret), extends `SECRET_KEYS` with `access_token`, `refresh_token`, `client_secret`, and the planted-secret test `tests/secret_leaks.rs` that scans the whole profile folder (D16).
- Background tasks: `ui/tasks.rs:99` spawns one thread per task. A task whose thread panicked shows `TaskPanicked` (`tasks.rs:124`, text in `i18n.rs:2104`). `jobs.rs:77-101` `par_map` does a panicked chunk's work again on the calling thread. These threads survive a panic, so a panic on them is not a crash of the app.
- Date helpers: `ai_core::usage::day_of` (`usage.rs:242`) and `month_of` (`usage.rs:249-260`, Hinnant's `civil_from_days`, returns year and month only) (2nd pass). M8-3b-1 adds `ai_core::timefmt` (RFC 3339 parse and format, `days_from_civil`), which REL-a1 reuses (S15).
- Workspace lints (`Cargo.toml:14-26`): `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented`, `dbg_macro`, `print_stdout` and `print_stderr` are warn, raised to errors by `clippy -D warnings`. `unsafe_code = "deny"`, `missing_docs = "warn"`. Workspace `members = ["crates/*"]` (`Cargo.toml:4`), so any new folder directly under `crates/` becomes a member.

Panic sites (the first author counted these with a heuristic script over each `crates/*/src/**/*.rs` file up to its first `#[cfg(test)]`, comments stripped; not re-counted by the second pass)
- `.unwrap()` 0, real `.expect(` 0 (the 16 hits are parser methods named `expect` in `jsonio.rs` and `step/part21.rs`), `panic!` 0, `unreachable!` 0, `assert!`/`assert_eq!` 0. All 130 `#[allow(clippy::unwrap_used|expect_used|panic)]` attributes sit on test modules or test files.
- Implicit panics remain: index expressions `x[i]` about 1,129 sites, range slices `x[a..b]` about 91, and `/` or `%` between names about 326 (an upper bound that includes float division). Per crate (index / slice): openstation-app 504/46, station-model 315/15, kine 113/0, backup 57/15, virtual-controller 48/0, ai-core 38/11, mcp 22/3, viewport 20/1, rapid-core 12/0. These are heuristic counts; REL-a4a's clippy census replaces them.
- Release builds wrap on integer overflow and debug builds panic (Fact 35). Existing robustness tests: `station-model/src/import.rs:525` (malformed and empty inputs), `step/part21.rs:713`, `step/triangulate.rs:377`, `virtual-controller/src/value.rs:526`, and the rapid-core proptests `parser_never_panics_on_arbitrary_input`, `format_never_panics` and `lowering_never_panics`. `jsonio.rs:187` caps JSON depth at 128. The tar reader guards against path escapes (`backup/src/tar.rs:55`, test `:651`) and size (`irc5.rs:84` `TooLarge`).
- A third-party importer is safer than the first draft feared (2nd pass): `stl_io-0.11.1/src/lib.rs:69-70` says "Do not reserve memory in those structures based on size_hint, because we might have just read bogus data". Its binary probe checks `len == 84 + 50 * u64::from(num_faces)` (`binary_reader.rs:28`). `tobj` and `gltf` were not read.

Importer and parser entry points (the malformed-input surface; corrected and completed by the 2nd pass)
- Fallible (return `Result`): `station_model::import::import_bytes` (`import.rs:187`; STL via `stl_io` at `:252`, OBJ via `tobj`, glTF via `gltf`, STEP, SAT), `step::read` (`step/mod.rs:1382`), `step::part21::parse` (`part21.rs:609`), `sat::read` (`sat/mod.rs:778`), `backup::tar::Archive::parse` (`tar.rs:144`), `backup::irc5::Backup::{open, from_tar_bytes}` (`irc5.rs:282,303`), `backup::package::{verify, restore}` (`package.rs:202,229`), `openstation_app::archive::{load_text, load_file}` (`archive.rs:502,976`), `jsonio::parse` (`jsonio.rs:103`), `ImportedCell::open` (`imported.rs:1168`), `api::Call::parse` (`api.rs:89`, typed and network input), `mcp::rpc::parse` (`mcp/src/rpc.rs:39`), `ai_core::http` URL parse (`http.rs:140`), `rapid_core::target::*::parse` (`target.rs:113,322`).
- Lenient (return a value, never an error): `backup::cfg::parse` (`cfg.rs:68`), `irc5.rs:175` `parse`, `irc5::decode_text` (`:753`), `settings::Settings::parse` (`settings.rs:361`), `recent::RecentFiles::load` (`recent.rs:68`), `process::ProcessLibrary::load` (`process.rs:271`), `assistant::load_chats` (`assistant.rs:853`), `assistant.rs:485` `load`, `imported.rs:403,469` (two text parsers), `ai_core::usage::load` (`usage.rs:353`).
- Option-returning: `assistant::Chat::from_json` (`assistant.rs:304`), `ai_core::chat::*::from_json` (`chat.rs:138`), `ai_core::providers::*::from_json` (`providers/mod.rs:221`), `mcp::sign::open` (`sign.rs:114`, signed state from the client).
- Later briefs add more entry points (controller-comms responses, OAuth and cloud responses, extension manifests, `.osbackup`); REL-a3b re-reads the list at the time it runs and covers what exists then.

Accessibility
- The eframe feature `accesskit` is on (`openstation-app/Cargo.toml:30`). Shortcuts are configurable (`ui/keys.rs`; defaults at `:196-271`; the F1 window's groups at `:640-678` - this is **not** a menu table, 2nd pass). Commands are the `ui/shell.rs:19-90` `Command` enum.
- **There is no keyboard navigation of the menu bar** (2nd pass: Grep `F10|Key::Alt` finds nothing). Primary actions without a default shortcut today: `OpenSample`, `ExportPackage` (export program), `About`, and Stop (no `Command` exists for it).
- The first author counted 30 custom-painted interactive widgets that allocate their own response (ribbon.rs 9, cell.rs 4, tree.rs 3, linesview 2, optimizer 2, programming 2, rename 2, and 1 each in assistant, code, controller, dock, handles and kit). None uses egui's widget style lookup (Grep `.interact(&|widgets.style(` = 0), so a custom widget with keyboard focus draws no focus state (Fact 42).
- M2-a5 (m2-display-snap) adds the headless window harness `ui::testkit::Headless` (shared code S12), which drives the real window with scripted pointer and key events and no screen.

Packaging, CI, versions
- `scripts/openstation.ps1` (1,389 lines) has the commands start/setup/run/build/test/check/smoke/doctor/pack (`$known` at `:1337`). `Invoke-Pack` (`:1087`) writes `dist/OpenStation-transfer.zip`. `Get-WorkspaceVersion` is at `:1031` and `Invoke-Doctor` at `:1202`. Helpers exist for the installer step: `Save-Download` (`:214`), `Test-Sha256` (`:228`), `Invoke-Live` (`:185`), `Invoke-BuildApp` (`:919`), `Test-Confirmed` (`:122`). REL-c5 adds a parity test that fails when a command exists in only one of `openstation.ps1` and `openstation.sh` (F18: every launcher change edits both).
- `.cargo/config.toml`: `crt-static` and `/IGNORE:4099` for `x86_64-pc-windows-msvc`.
- `.github/workflows/ci.yml` (72 lines) has two jobs. `check` runs fmt, clippy -D, build and test on ubuntu, windows and macos with `actions/checkout@v7`, `dtolnay/rust-toolchain@stable` and `actions/cache@v6` (since the licence audit, `docs/plan/licences.md`: `Swatinem/rust-cache` is LGPL-3.0 and is not used; every new job takes the same three actions). `e2e-smoke` runs `--smoke` on **all three OSes**: Linux under `xvfb-run` with `mesa-vulkan-drivers libxkbcommon-x11-0`, Windows and macOS directly (2nd pass correction; `ci.yml:42-71`). There is no `permissions` key and no coverage, bench, fuzz, installer or release job. It had not run when this brief was researched; the project now has a GitHub remote (N1), so it runs from the first publication (REL-b5). Other briefs add to it before REL-b3: M1-a5 adds the `bench` job to `ci.yml`, M1-a3 creates `.github/workflows/nightly.yml` (the `stable-fuzz` job, and the cargo-fuzz `fuzz` job if libfuzzer-sys's licence is approved), m8-live one Windows step in `e2e-smoke`, REL-c6 the non-Windows launcher, curl and key-store checks. REL-b3 extends these files and never recreates them.
- The workspace version is `0.0.1` (`Cargo.toml:7`). `openstation-app/Cargo.toml` pins 10 path dependencies with `version = "0.0.1"` and `virtual-controller/Cargo.toml` 3 more; the new crates planned elsewhere (`controller-api`, `netguard`, `codec`, `fuzzkit`) may add more. There are no git tags. The local history is not published: the user decided to publish one clean commit (N1). `CHANGELOG.md` has only `## [Unreleased]`. `LICENSE-MIT` and `LICENSE-APACHE` now exist at the root with the copyright holder "The OpenStation Authors" (N2), matching `license = "MIT OR Apache-2.0"`. There are no third-party notices and no application icon.
- `crates.zip` at the root is already git-ignored by the working tree's `.gitignore:17` `/*.zip` (`git check-ignore -v crates.zip`, 2nd pass). That `.gitignore` change must be in the published commit.
- The development PC (Windows, no C compiler, no admin rights) is not assumed to have makensis, WiX, a .NET SDK, `gh`, 7z or a POSIX shell; each design below either fetches its tool into a user folder or runs only in CI. Python 3's standard library is used for two small scripts (on CI runners it is preinstalled).
- `docs/plan/m1-toolchain.md` designs the dev-only crate `crates/fuzzkit` (M1-a2a: modules `rng`, `bytes`, `ddmin`, `guard` with `guard::run_guarded`, `pool`, `crash`, `cli`; D12), which is the generic fuzz engine this brief builds on (lead note L1: the engine is fuzzkit, not `rapid-core/tests/fuzz/`), with only the RAPID oracle, dictionary and mutators in `rapid-core/tests/fuzz/` (M1-a2b), cargo-fuzz targets in their own workspace for CI (M1-a3), the examples `parse_budget` and `bench_gate` and the `bench` CI job (M1-a5), and `scripts/coverage.ps1` (M1-a5). **`scripts/coverage.ps1` does not exist yet** (2nd pass).

### Licence census of the shipped graph (2nd pass)

`cargo metadata --offline --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc` lists 234 packages. `cargo tree --offline --workspace --target all -e normal -i <crate>` shows these **runtime** dependencies of the app whose licence expression cannot be met from MIT / Apache-2.0 / BSD / ISC / Zlib:
- `epaint_default_fonts 0.38.0` - `(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0`. It comes in through epaint (eframe feature `default_fonts`, chosen in ADR-005, `decisions.md:114`), and its fonts are compiled into the exe.
- `yoke 0.8.4`, `zerofrom 0.1.8` - `Unicode-3.0`. They come in through epaint's text shaping (harfrust, read-fonts).
- `unicode-properties 0.1.5` - `(MIT OR Apache-2.0) AND Unicode-3.0`. It comes in through epaint.
- Build-time only (not in the exe): `unicode-ident` (`AND Unicode-3.0`, through proc-macro2) and `yoke-derive`/`zerofrom-derive` (proc macros).
- In the lock file but not in the app's normal graph: `clipboard-win`, `error-code` (BSL-1.0). Passes when only normal edges are walked: `self_cell` (`Apache-2.0 OR GPL-2.0-only`), `adler2` (`0BSD OR MIT OR Apache-2.0`).

A notices script that "fails on a licence outside the list" therefore fails the first release on today's tree. The user has to decide this (Question 12).

## What is missing

1. A log on disk and a diagnostics bundle (log tail, station summary, versions; `quality.md:25`, `conventions.md:21`). Nothing writes a log file, and the event log dies with the window.
2. A crash report. There is no panic hook, and a panic on the UI thread closes the window with no message (stderr is invisible from a shortcut).
3. A bundled sample station that opens from a first-start card that leads to Run, plus a scripted E2E of that path. An engine command for the samples, the existing sample cell included.
4. Malformed-input tests for every entry point listed above, and a time-boxed mutation fuzzer pointed at them. cargo-fuzz targets beyond rapid-core for nightly CI.
5. A triage of the index and slice sites on paths fed by files, and of overflow on hostile counts.
6. An audit that every error path gives an actionable message: engine command errors, background-task failures and window error paths (U10), not only parser errors.
7. An audit that every built feature has a green E2E scenario, against the roadmap's feature-to-scenario table, and the missing scenarios (U9).
8. Line coverage numbers for kine, virtual-controller and backup, and the work to reach 85 %.
9. Accessibility: focus drawn on custom widgets, a keyboard path for each primary action, no colour-only status.
10. Installers: Windows (per user, no admin), macOS dmg, Linux AppImage and deb. An icon, third-party notices (after Question 12), and a GUI-subsystem exe that still serves the CLI modes.
11. CI jobs: a coverage gate, more nightly fuzz targets, a release-mode test run, installers as artifacts, and a draft release on a version tag.
12. Versioning: a first version number, path-dependency version keys that do not block a bump, a check that the tag equals the version, the CHANGELOG release step, and the version and commit in the app.
13. The first publication to the GitHub remote: privacy scan, the one clean commit with the no-reply address, first CI run and its triage.

## Facts

Repository facts:
1. Release definition - `docs/charter.md:33-36` - "A fresh user installs from the CI-built installer, opens the bundled sample station, and reaches a simulated program run in under 30 minutes without reading documentation." / "Every feature in the milestones has at least one green E2E scenario; the full suite passes on all three OSes (see [testing.md](testing.md))." / "No known crash-level bugs; all error paths produce actionable messages." / "CHANGELOG, version tag, installers, and user guide are current."
2. Quality bar - `docs/quality.md:16-17,25,29-31` - "Installers: Windows MSI/NSIS, macOS dmg, Linux AppImage + deb — all built in CI." / "Semver tags; CHANGELOG maintained." / "Diagnostics-bundle export (log tail + station summary + versions) for support." / "Keyboard path for every primary action." "Visible focus." "No color-only status signals." Also `:12` "`criterion` benchmarks with a 20% regression gate."
3. Coverage gate - `docs/testing.md:10` - "at least 85% line coverage on `rapid-core`, `kine`, `virtual-controller`, `backup` (cargo-llvm-cov in CI, gate from M2 onward)."
4. Logging rule - `docs/conventions.md:20` - "`tracing` for logging, with user-controllable levels. Never `println!`/`eprintln!` in library crates." Licences - `:29` "Allowed licenses only: MIT / Apache-2.0 / BSD / ISC / Zlib."
4a. Scenario rule - `docs/testing.md:37` - "Every user-facing feature in the milestones must appear in at least one E2E scenario; each milestone adds its acceptance scenarios to the E2E suite. **A feature without an E2E test is not done.** Maintain the feature ↔ scenario-ID mapping in [roadmap.md](roadmap.md)." The table is `docs/roadmap.md:24-63`; its "Still unmapped" paragraph is `:65`.

External facts (each source opened again by the second pass):

5. WiX fee - https://www.firegiant.com/blog/2025/4/7/wix-v600-available/ - "WiX v6.0.0 is the first release of WiX that falls under an Open Source Maintenance Fee." / "if you make money using WiX, there is now a fee for using aspects of the WiX project." Install: "dotnet tool install --global wix --version 6.0.0" (a .NET tool, so a .NET SDK is needed).
6. WiX fee terms - https://docs.firegiant.com/wix/osmf/ (text past offset 100000) - "you owe the fee if you use the project's binary releases for revenue-generating activities"; the threshold is "at least US$10,000 in annual gross revenue". The fee amounts are on the FAQ page (not read).
7. WiX licence - https://raw.githubusercontent.com/wixtoolset/wix/main/LICENSE.TXT - "This software is released under the Microsoft Reciprocal License (MS-RL)".
8. GitHub Windows image - https://raw.githubusercontent.com/actions/runner-images/main/images/windows/Windows2025-Readme.md - "Image Version: 20261213.363.1"; "WiX Toolset 3.14.1.8722"; "7zip 26.06"; "Rust 1.100.1"; .NET SDKs up to "11.0.101". **No line mentions NSIS.**
9. NSIS licence - https://nsis.sourceforge.io/License - NSIS is under the "zlib/libpng license": "Permission is granted to anyone to use this software for any purpose, including commercial applications". **Correction (2nd pass):** the compression modules are excepted. The bzip2 module is under the bzip2 licence. The LZMA module is under the Common Public License 1.0, with a special exception that lets code link to the LZMA module files without falling under the CPL. A `SetCompressor lzma` installer therefore carries CPL code under that exception.
10. Per-user NSIS installer - https://nsis.sourceforge.io/Reference/RequestExecutionLevel - levels none, user, highest, admin. user requests "normal user privileges with no administrative rights"; installers that do not write to system folders or HKLM should use the user level (page paraphrased by the fetch tool; the original page sentence was not quoted).
11. NSIS without installing - https://sourceforge.net/projects/nsis/files/NSIS%203/3.13/ - the 3.13 folder lists `nsis-3.13.zip` (2.4 MB) beside `nsis-3.13-setup.exe` and shows **no checksum**. https://nsis.sourceforge.io/Download - "NSIS 3.13", "Released September 27th, 2026". The first author downloaded the zip (2,363,925 bytes, SHA-256 `BA63DFFC4410EE89193E1CB5A41989991BD77C61068DA17E3156D136B7B0B3D8`, 441 entries including `nsis-3.13/makensis.exe`, `Include/MUI2.nsh`, `COPYING`). That hash is not checked against any published value (see Assumptions).
12. NSIS folders - https://nsis.sourceforge.io/Docs/Chapter4.html - `$LOCALAPPDATA`: "The local (non-roaming) application data directory." "The context of this constant (All Users or Current user) depends on the SetShellVarContext setting." The default is the current user. `$SMPROGRAMS`: "The start menu programs folder". `Unicode`: default true, "It can only be used outside of sections and functions and before any data is compressed." Uninstall entry - https://nsis.sourceforge.io/Add_uninstall_information_to_Add/Remove_Programs - "it's also possible to create the key in the HKCU hive, so it will only appear for the current user." Required: DisplayName, UninstallString (quoted). Optional: DisplayIcon, NoModify, NoRepair (DWORD 1), EstimatedSize (DWORD, **in KB**), InstallLocation, DisplayVersion, Publisher.
13. Installer command line (2nd pass) - https://nsis.sourceforge.io/Docs/Chapter3.html - `/S` "runs the installer or uninstaller silently." `/D` "sets the default installation directory"; "It must be the last parameter used in the command line and must not contain any quotes, even if the path contains spaces. Only absolute paths are supported." Uninstaller `_?=` "sets $INSTDIR" and "stops the uninstaller from copying itself to the temporary directory and running from there"; it too must be last and unquoted. Example: `uninstaller.exe /S _?=C:\Program Files\NSIS`.
14. Uninstall values - https://learn.microsoft.com/en-us/windows/win32/msi/uninstall-registry-key - key `HKEY_LOCAL_MACHINE\Software\Microsoft\Windows\CurrentVersion\Uninstall`; values DisplayName, DisplayVersion, Publisher, InstallLocation, EstimatedSize, UninstallString, ….
15. SmartScreen - https://learn.microsoft.com/en-us/windows/security/operating-system-security/virus-and-threat-protection/microsoft-defender-smartscreen/ - "If a URL, a file, an app, or a certificate has an established reputation, users don't see any warnings. If there's no reputation, the item is marked as a higher risk and presents a warning to the user."
16. Gatekeeper - https://support.apple.com/en-us/102445 - under "Alert that the app developer cannot be verified": "macOS can't verify that the app is free of malware." The user goes to System Settings, Privacy & Security, clicks "Open Anyway", then "Open". The app is then saved as an exception.
17. dmg - https://ss64.com/mac/hdiutil.html - "hdiutil create -volname "Volume Name" -srcfolder /path/to/folder -ov diskimage.dmg"; "The default when a source is specified is UDZO." (UDIF zlib-compressed); `-ov` "overwrite an existing file."
18. AppImage - https://github.com/AppImage/appimagetool - usage "ARCH=x86_64 ./appimagetool-x86_64.AppImage some.AppDir"; "this version downloads the latest AppImage runtime"; `--runtime-file` "Runtime file to use" (or `APPIMAGETOOL_RUNTIME_FILE`). The page says nothing about FUSE. https://docs.appimage.org/reference/appdir.html - AppRun is "A file (executable, script, etc.) or symlink, serving as the 'entry point'". The desktop file is "A desktop file located in the root directory". The icon "filename must be equal to what is set in the `Icon=` entry in the desktop file" (the file has the extension, the key does not). https://github.com/AppImage/type2-runtime - "Since the runtime is linked statically, libfuse2 is no longer required on the target system." appimagetool licence MIT (first author, from its LICENSE file; not re-read).
19. deb - https://manpages.debian.org/bookworm/dpkg-dev/deb-control.5.en.html - "Package: package-name (required)", "Version: version-string (required)", "Architecture: arch|all (required)", "Maintainer: fullname-email (recommended)", "Description: short-description (recommended)". https://manpages.debian.org/bookworm/dpkg/dpkg-deb.1.en.html (2nd pass) - `--root-owner-group` "Set the owner and group for each entry in the filesystem tree data to root with id 0 (since dpkg 1.19.0)."; `-b, --build binary-directory`; `-I, --info archive`. https://www.debian.org/doc/debian-policy/ch-archive.html (2nd pass) - the section list includes "science".
20. Desktop category (2nd pass) - https://specifications.freedesktop.org/menu/latest/additional-category-registry.html - "Engineering | Engineering software, e.g. CAD programs" with no related-category restriction.
21. cargo-packager (rejected) - https://docs.crabnebula.dev/packager/ - dmg and .app; deb, AppImage, Pacman; "NSIS (.exe)" and "MSI using WiX Toolset (.msi)"; `cargo install cargo-packager --locked`.
22. Runners - https://docs.github.com/en/actions/reference/runners/github-hosted-runners - public repositories: Linux 4 CPU / 16 GB x64 (`ubuntu-latest`, `ubuntu-24.04`, …); Windows 4 / 16 GB x64 (`windows-latest`, `windows-2025`, …); macOS 3 (M1) / 7 GB arm64 (`macos-latest`, `macos-15`, `macos-26`, …); Intel macOS 4 / 14 GB (`macos-15-intel`, `macos-26-intel`). "Use of the standard GitHub-hosted runners is free and unlimited on public repositories."
23. Ubuntu image (2nd pass) - https://raw.githubusercontent.com/actions/runner-images/main/images/ubuntu/Ubuntu2404-Readme.md - "Image Version: 20261129.29.1"; "GitHub CLI 2.106.0"; "Rust 1.100.1"; apt packages "dpkg-dev | 1.22.6ubuntu6.6", "xvfb | 2:21.1.12-1ubuntu1.9". **No fuse or libfuse2 entry.**
24. Schedule - https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows - "Scheduled workflows run on the latest commit on the default branch"; "The `schedule` event can be delayed during periods of high loads of GitHub Actions workflow runs."; "In a public repository, scheduled workflows are automatically disabled when no repository activity has occurred in 60 days."
25. Tag trigger - same page - `on: push: tags: - v1.**` (runs for tags that start with `v1.`).
26. Actions majors - https://raw.githubusercontent.com/actions/checkout/main/README.md - "- uses: actions/checkout@v7"; fetch-depth "0 indicates all history for all branches and tags", default 1. https://raw.githubusercontent.com/actions/upload-artifact/main/README.md - "uses: actions/upload-artifact@v7"; "Artifact names must be unique since each created artifact is idempotent so multiple jobs cannot modify the same artifact." **Added (2nd pass):** https://raw.githubusercontent.com/actions/download-artifact/main/README.md - "uses: actions/download-artifact@v8"; `merge-multiple`: "If true, the downloaded artifacts will be in the same directory specified by path."
27. Releases - https://cli.github.com/manual/gh_release_create - "gh release create [<tag>] [<filename>... | <pattern>...]"; `--verify-tag` "Abort in case the git tag doesn't already exist in the remote repository"; `--draft` "Save the release as a draft instead of publishing it"; `-F, --notes-file <file>`. https://docs.github.com/en/actions/tutorials/authenticate-with-github_token - "Use the `permissions` key in your workflow file to modify permissions for the `GITHUB_TOKEN`"; the CLI example sets `GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}` in `env`.
28. cargo-llvm-cov - https://raw.githubusercontent.com/taiki-e/cargo-llvm-cov/main/README.md - `--fail-under-lines`: "Exit with a status of 1 if the total line coverage is less than MIN percent"; `--ignore-filename-regex`: "Skip source code files with file paths that match the given regular expression"; `-p/--package` is only "Package to run tests for". **Added (2nd pass):** `--exclude-from-report` "Exclude packages from the report (but not from the test)". Directories named `tests`, `examples` and `benches` are excluded by default. CI: `- uses: taiki-e/install-action@cargo-llvm-cov`. `CARGO_LLVM_COV_SETUP` controls what happens "if `llvm-tools-preview` component is not installed". "Licensed under either of Apache License, Version 2.0 or MIT license".
29. Local coverage - `docs/plan/m1-toolchain.md:122` (**line corrected, 2nd pass**) - per-file Lines/Missed for rapid-core sum to 7,404 lines with 313 missed, "about 95.8 % for rapid-core's own sources". The run printed "warning: 40 functions have mismatched data", which was not investigated.
30. Bench gate inputs - `docs/plan/m1-toolchain.md:100,120` (**lines corrected**) - criterion's baseline page "says nothing about a non-zero exit" on regression; an unchanged-code comparison on the development PC gave "change: [−2.0607% +6.2211% +15.884%] (p = 0.17 > 0.05)".
31. Instruction-count benches - https://gungraun.github.io/gungraun/latest/html/index.html - Gungraun "can take accurate measurements with Valgrind even in virtualized CI environments"; "Gungraun cannot be run on Windows or targets that support neither the Valgrind-based tools nor Linux perf." Licence not stated on the page.
32. cargo-fuzz - `docs/plan/m1-toolchain.md:102-104` (**lines corrected**) - "This project requires the nightly compiler…"; "Requires a C++ compiler with C++11 support."; libfuzzer-sys `license = "(MIT OR Apache-2.0) AND NCSA"`.
33. Panic hook - https://doc.rust-lang.org/std/panic/fn.set_hook.html - "The panic hook is invoked when a thread panics, but before the panic runtime is invoked." / "The default hook, which is registered at startup, prints a message to standard error and generates a backtrace if requested." / "The panic hook is a global resource." / "Panics if called from a panicking thread."
34. Backtraces - https://doc.rust-lang.org/std/backtrace/struct.Backtrace.html - `capture` "will be a noop if the `RUST_BACKTRACE` or `RUST_LIB_BACKTRACE` backtrace variables are both not set"; `force_capture` "Forcibly captures a full backtrace, regardless of environment variable configuration." The page says nothing about symbols in release builds.
35. Profiles - https://doc.rust-lang.org/cargo/reference/profiles.html - "When overflow-checks are enabled, a panic will occur on overflow."; dev: `debug = true, debug-assertions = true, overflow-checks = true, panic = 'unwind'`; release: `debug = false, debug-assertions = false, overflow-checks = false, panic = 'unwind', strip = "none"`; `debug = "line-tables-only"` "Generates the minimal amount of debug info for backtraces with filename/line number info".
36. Subsystem - https://doc.rust-lang.org/reference/runtime.html - "Accepted values are `"console"` and `"windows"`." "The `"console"` subsystem is the default. If a console process is run from an existing console then it will be attached to that console; otherwise a new console window will be created." "The `"windows"` subsystem will run detached from any existing console." "may only be applied to the crate root"; "ignored on non-Windows targets and non-`bin` crate types".
37. AttachConsole - https://learn.microsoft.com/en-us/windows/console/attachconsole - `ATTACH_PARENT_PROCESS (DWORD)-1` "Use the console of the parent of the current process." If the process is already attached, the error is ERROR_ACCESS_DENIED. If the parent has no console, it is ERROR_INVALID_HANDLE. "This function is primarily useful to applications that were linked with /SUBSYSTEM:WINDOWS … the standard handles retrieved with GetStdHandle will likely be invalid on startup until AttachConsole is called. The exception to this is if the application is launched with handle inheritance by its parent process."
38. Standard handles (2nd pass) - https://learn.microsoft.com/en-us/windows/console/getstdhandle - "If an application does not have associated standard handles … and has not redirected them, the return value is NULL." "When attaching to a new console, standard handles are always replaced with console handles unless STARTF_USESTDHANDLES was specified during process creation." "If the existing value of the standard handle is NULL, or the existing value of the standard handle looks like a console pseudohandle, the handle is replaced with a console handle." "Graphical user interface (GUI) applications can be started without the standard handles and they will not be automatically filled."
39. Rust's stdout on Windows (2nd pass; moved here from Assumptions) - https://raw.githubusercontent.com/rust-lang/rust/main/library/std/src/sys/stdio/windows.rs (main branch, not the 1.100 tag) - `get_handle` calls `c::GetStdHandle(handle_id)` on every call and returns `None` for null or `INVALID_HANDLE_VALUE`. `write` starts with "// If no handle is available, treat it like writing to NUL" / `let Some(handle) = get_handle(handle_id) else { return Ok(data.len()) };`. So output written after `AttachConsole` reaches the console, and `println!` in a GUI exe with no console succeeds silently.
40. windows-sys - local source `windows-sys-0.61.2/src/Windows/Win32/System/Console/mod.rs:4,53,98,427` - `fn AttachConsole(dwprocessid : u32)`, `fn GetStdHandle(nstdhandle : STD_HANDLE)`, `ATTACH_PARENT_PROCESS: u32 = 4294967295`, `STD_OUTPUT_HANDLE`. They are behind feature `Win32_System_Console` on the dependency already present (`openstation-app/Cargo.toml:42-43`).
41. log facade - local source `log-0.4.35/src/lib.rs:18,80,466,1512` - "If no logging implementation is selected, the facade falls back to a "noop" implementation"; "Executables should choose a logging implementation and initialize it early"; `static MAX_LOG_LEVEL_FILTER: AtomicUsize = AtomicUsize::new(0)` (Off until `set_max_level`); `pub fn set_logger(logger: &'static dyn Log) -> Result<(), SetLoggerError>`.
42. egui focus - local source `egui-0.38.0/src/style/widget_visuals.rs:34-45` - `Widgets::style(response)` returns `&self.active` when `response.has_focus()`. `Style::interact(&self, response)` calls it (`style/mod.rs:208-210`). `sense.rs:60-62`: `Sense::click()` is `Self::CLICK | Self::FOCUSABLE`.
43. Window icon - local source `egui-0.38.0/src/viewport.rs:189-191,440` - `pub struct IconData { pub rgba: Vec<u8>, … }` ("RGBA pixels, with separate/unmultiplied alpha"); `pub fn with_icon(mut self, icon: impl Into<Arc<IconData>>) -> Self`.
44. GPU info - local source `egui-wgpu-0.38.0/src/lib.rs:107` `pub adapter: wgpu::Adapter`; `wgpu-30.0.2/src/api/adapter.rs:169` `pub fn get_info(&self) -> AdapterInfo`.
45. Exe resources without a C toolchain (2nd pass) - https://lld.llvm.org/windows_support.html - "If an `.res` file is given, LLD converts the file to a COFF file using LLVM's Object library."
46. SemVer - https://semver.org/ - "Major version zero (0.y.z) is for initial development. Anything MAY change at any time." / "Version 1.0.0 defines the public API." / "No, "v1.2.3" is not a semantic version."
47. CHANGELOG - https://keepachangelog.com/en/1.1.0/ - "Keep an `Unreleased` section at the top to track upcoming changes."; "At release time, you can move the `Unreleased` section changes into a new release version section."; example "## [1.1.2] - 2024-09-27".
48. Path dependency versions - https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html - "The `git` or `path` dependency will be used locally (in which case the `version` is checked against the local copy)"; "# Note: if a version doesn't match, Cargo will fail to compile!"; "0.0.3  :=  >=0.0.3, <0.0.4". So `version = "0.0.1"` on a path dependency fails once the workspace version becomes 0.1.0.
49. One-commit history - https://git-scm.com/docs/git-checkout - `--orphan`: "The first commit made on this new branch will have no parents and it will be the root of a new history totally disconnected from all the other branches and commits." (first author; not re-read)
50. No-reply address - https://docs.github.com/en/account-and-profile/reference/email-addresses-reference - "If you created your account after July 18, 2017, your noreply email address is an ID number and your username", in the form `ID+USERNAME@users.noreply.github.com`.
51. Licence texts (2nd pass) - https://openfontlicense.org/open-font-license-official-text/ - "Original or Modified Versions of the Font Software may be bundled, redistributed and/or sold with any software," "provided that each copy contains the above copyright notice and this license." https://www.unicode.org/license.txt - "Unicode License V3"; permission applies "provided that either (a) this copyright and permission notice appear with all copies of the Data Files or Software, or (b) this copyright and permission notice appear in associated Documentation." MIT - https://opensource.org/license/mit - "The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software" (first author; not re-read).

## Assumptions / unverified

- **makensis runs from the unzipped folder without admin.** The zip layout was seen (Fact 11), but running `makensis.exe /VERSION` was blocked by the research session's permissions. REL-b1b verifies it on the development PC by running it (the user may need to approve the first run); the release workflow's Windows job verifies it on `windows-latest`.
- **The NSIS zip's SHA-256** (Fact 11) is the first author's download over HTTPS from a SourceForge mirror. SourceForge shows no checksum for the file (2nd pass), so it cannot be compared. REL-b1b pins it. A second download from a different mirror (the CI runner's download is one) that gives the same hash is the best check available.
- **A GUI-subsystem exe keeps working for `--mcp` over pipes.** Facts 37-38 say inherited handles stay (with STARTF_USESTDHANDLES) and Fact 39 says std reads them on every call. It has not been run. REL-b1a verifies it with an MCP `initialize` over pipes against a release exe, locally and in the release workflow's Windows job.
- **cmd.exe does not wait for a GUI-subsystem program**, so `--version` output can appear after the next prompt. This is not verified. REL-b1a records what cmd.exe and PowerShell show.
- **Does a change of `OPENSTATION_COMMIT` trigger a rebuild of a crate that reads it with `option_env!`?** rustc's env-dep tracking in dep-info was seen only in search snippets (rust-lang/rust PR 71858), not opened. Either way the launcher must not set it on everyday builds (Approach I). Verify by building twice with different values and comparing `--version`.
- **Apple Silicon needs an (ad-hoc) signature.** Only search snippets were seen (the Apple page body did not load). The CI step runs `codesign -s - --force OpenStation.app` (no `--deep`, since the bundle has one binary). Verified on the first macOS release-workflow run.
- **`iconutil -c icns`** turns an `.iconset` folder into `.icns`. This is from memory; no source was opened. If it fails in CI, ship PNGs and leave `CFBundleIconFile` out.
- **macOS and Linux runners can run the wgpu smoke.** Linux uses Mesa's software Vulkan under xvfb (`ci.yml:59-67`). macOS M1 runners are VMs, and Metal there is not verified; the first `e2e-smoke` run settles it.
- **appimagetool on GitHub's Ubuntu runner.** appimagetool is itself an AppImage. The Ubuntu 24.04 image lists no fuse/libfuse2 package (Fact 23). The usual fallback, `--appimage-extract-and-run`, was not found in any source opened. Verify in the first release-workflow run; if it fails, install `libfuse2t64` with apt or extract the tool first.
- **Linux runtime dependencies for the deb** (`libxkbcommon-x11-0`, `libvulkan1`, a Vulkan driver such as `mesa-vulkan-drivers`, `libwayland-client0`) are inferred from `ci.yml` and the dlopen-style crates in `Cargo.lock` (`x11-dl`, `xkbcommon-dl`, `wayland-sys`). With D8 (pending), the app also runs the system `curl` and `secret-tool` (xplat Fact 26: neither is on Ubuntu's desktop image), so `curl` and `libsecret-tools` join Depends. Confirm with `ldd` and a clean-container run in CI.
- **Hostile counts in `tobj` and `gltf`.** An allocation sized from a hostile header aborts the process (not a catchable panic). `stl_io` does not reserve by count (What exists). `tobj` and `gltf` were not read. REL-a3a tests them, and if needed checks sizes before calling the crate.
- **Release backtraces on msvc** may lack function names without debug info (Fact 34 says nothing about it). REL-a2 checks a release crash report. If names are missing, propose `[profile.release] debug = "line-tables-only"` (Fact 35) and keep the `.pdb` in CI artifacts only (the user decides).
- **Coverage of kine, virtual-controller and backup** was not measured (no builds were allowed in this research). REL-a6a measures first. Also check what M1's "40 functions have mismatched data" warning means before trusting the numbers (Fact 29).
- **"Under 30 minutes without reading documentation"** can only be shown by a person who has not used OpenStation. The E2E proves the path exists and is short; the box needs that trial.
- **The OSMF threshold** (Fact 6) applies to an organisation using WiX binaries for revenue. Whether any organisation using OpenStation would count is a legal question and is not answered here. It is one reason NSIS is recommended.
- **The Ubuntu-font-1.0 licence text** was not opened (Question 12).
- **`.res` writing** (Fact 45): the RES file layout (RT_ICON and RT_GROUP_ICON entries) was not read from Microsoft's documentation, and MSVC `link.exe` accepting `.res` inputs on the CI runner was not checked. It is an optional step in REL-b1a.

## Approach

### A. Log and diagnostics bundle (REL-a1)

**Logging facade (D17, pending the user's OK).** Use the `log` 0.4 facade with our own logger, not `tracing`. `log` is already compiled into the app and no max-level feature caps it (What exists, Fact 41). egui, wgpu, naga and rfd report through it, so GPU and windowing warnings land in our log for free. The `log::Log` trait is three methods (`enabled`, `log`, `flush`). `tracing` has no subscriber in the build, and its `Subscriber` trait is much larger. The cost: winit's and zbus's `tracing` events are not captured. This departs from `conventions.md:20`, so it needs an ADR and the conventions line updated. `log` becomes a direct dependency of `openstation-app` only (MIT OR Apache-2.0, already in `Cargo.lock`, no new download). Library crates keep no logging: they return errors and the app logs them.

> **Fallback if the user keeps `tracing`:** `tracing` 0.1 (already in `Cargo.lock` through winit and zbus) becomes a direct dependency of `openstation-app` with our own small `tracing::Subscriber` (no `tracing-subscriber`); `diag/log.rs` implements that trait instead of `log::Log`, and the ring, the per-run file, the redaction, the filters and the bundle stay as designed. Records that eframe, egui, wgpu, naga and rfd send through `log` are then not captured (there is no `tracing-log` bridge in the lock file), so GPU and window warnings are missing from the log; the bundle says so in its header.

New module `crates/openstation-app/src/diag.rs` with `diag/log.rs`, `diag/crash.rs`, `diag/bundle.rs` and `diag/redact.rs` (all without egui).

```rust
// diag.rs
pub struct DiagDirs { pub root: PathBuf }               // the config folder; logs/ and crashes/ below it
impl DiagDirs { pub fn logs(&self) -> PathBuf; pub fn crashes(&self) -> PathBuf; pub fn user_default() -> Option<Self> } // from recent::default_store().parent()
pub fn utc_text(unix_ms: u64) -> String;                // "YYYY-MM-DD HH:MM:SS.mmm", through ai_core::timefmt (S15)
pub fn version_line() -> String;                        // REL-b4; "openstation 0.1.0 (abc1234)" or "(dev)"

// diag/log.rs
pub struct Logger { ring: Mutex<Ring>, file: Mutex<Option<LogFile>>, start: OnceLock<Instant>, level: AtomicUsize }
struct Ring { lines: VecDeque<String>, cap: usize }    // cap 2_000
struct LogFile { path: PathBuf, out: BufWriter<File>, bytes: u64 } // stops at 5 MiB with one final "log full" line
impl Logger { pub const fn new() -> Self; pub fn tail(&self, n: usize) -> Vec<String>; pub fn try_tail(&self, n: usize) -> Vec<String> /* try_lock, for the panic hook */ }
pub static LOGGER: Logger = Logger::new();              // Mutex::new, VecDeque::new, OnceLock::new are const (2nd pass: Instant is not)
pub fn init(dirs: Option<&DiagDirs>, level: log::LevelFilter) -> Result<Option<PathBuf>, DiagError>; // set_logger once; a second call only changes level/file; None = memory only
pub fn set_level(level: log::LevelFilter);
pub fn level_from(text: &str) -> Option<log::LevelFilter>; // error|warn|info|debug|trace|off
impl log::Log for Logger { fn enabled(..); fn log(..); fn flush(..) }
```

- **Dates (S15):** `utc_text` formats through `ai_core::timefmt` (M8-3b-1; the app already depends on ai-core). If `timefmt` has no form with milliseconds and a space separator, add one function there with its test rather than a second civil-date copy in the app.
- **One file per run (2nd pass change):** `logs/openstation-<yyyymmdd-hhmmss>-<pid>.log`, keeping the 10 newest. Two running copies (a window and an AI client's `--mcp`) would otherwise write and rotate the same file, and a Windows rename of an open file fails. A per-run file also keeps the log of the session that crashed: the bundle shows the current run's tail and the newest previous run's tail.
- Line format: `YYYY-MM-DD HH:MM:SS.mmm LEVEL target: message` (UTC). Every line passes `redact::line` before it enters the ring or the file.
- Filters: our targets (`openstation`, `status`, `api`, `task`, `import`, `sim`, `mcp`, `ai`) at the chosen level (default Info); external targets (`wgpu*`, `naga`, `egui*`, `eframe`, `rfd`, `gpu_allocator`) at Warn. The level comes from env `OPENSTATION_LOG` if set, else from a new setting `log_level` (`settings.rs` parse/to_text; Preferences, General, row "Log detail").
- Where: `DiagDirs::user_default()` for normal windows, `--serve` and `--mcp`. Smoke runs, `--script`/`--exec` and tests use memory only, the same rule as settings (`ui.rs:502-523`). Unit tests construct their own `Logger` value and never call `init`. Only one integration test binary installs the global logger.
- What is logged (calls added, no new behaviour): a start banner (`version_line()`, profile, target triple, OS/arch, and the wgpu adapter name/backend/driver from `cc.wgpu_render_state` `adapter.get_info()`, Fact 44); every status line (in `ui/controller.rs::log_status`, warn when `is_warning`); engine command failures with `Call::masked()` (console, server, MCP, scripts); task start, finish and panic (`ui/tasks.rs`); open/import/save/export results with file *base names* only; simulation start and end with cycle time and error count; MCP and AI session start and end (no message bodies).
- `AppAutomation` gets `pub diag: Option<crate::diag::DiagDirs>` (default `None`). The window sets it from `user_default()` unless it is a smoke run. Headless `--serve` and `--mcp` set it the same way. Tests set a scratch folder. Engine commands read crash reports and logs only from there, never from `%APPDATA%` directly (house rule: tests never touch the user's real folders). The field joins whatever trial-copy constructor `hook.rs` has by then (F4: `AppAutomation::trial_copy()`), so copies used by extensions and subagents keep `diag: None`.

**Redaction (`diag/redact.rs`; D16, C24, S13)** applies to log lines, crash reports and the bundle, in this order:
1. `ai_core::secrets::Redactor::scrub` (M8-3c3) first: every secret value registered in this process (stored keys, environment keys, helper tokens, the local-API key, sign-in tokens, controller passwords once M6-c1 registers them) becomes `••••`.
2. The home folder prefix (`USERPROFILE` / `HOME`, case-insensitive on Windows, both slash kinds) becomes `~`; the config folder becomes `<config>`; the temp folder becomes `<temp>`.
3. `name=value` and `name: value`, where name is in the one list `api::SECRET_KEYS` (made `pub(crate)`; M8-3c3 adds `access_token`, `refresh_token`, `client_secret`; REL-a1 appends `authorization` and `x-api-key`), become `name=••••`. No second key list exists in `diag`.
4. `Bearer <token>` becomes `Bearer ••••`. No provider-specific key prefixes are assumed.

**Bundle (`diag/bundle.rs`):** one UTF-8 text file the user can read before sending. A text file was chosen over a zip because the user can check every line (privacy) and no zip writer exists.

```rust
pub struct BundleInput<'a> { pub app: &'a AppAutomation, pub settings: Option<&'a Settings>,
    pub gpu: Option<String>, pub names: bool, pub log_lines: usize, pub now_ms: u64 }
pub fn bundle_text(input: &BundleInput, logger: &Logger) -> String;
```

The sections, in order:
1. Header: `OpenStation diagnostics`, the UTC time it was made.
2. Versions: `version_line()` plus profile and target triple, e.g. `openstation 0.1.0 (abc1234, release, x86_64-pc-windows-msvc)`.
3. System: `std::env::consts` OS and arch, `available_parallelism`, the GPU line, and REL-c4's `system.info` rows once that command exists.
4. Settings: theme, scale, navigation, api_server on/off, mcp_server on/off, "Use the assistant" on/off (`ai_enabled`, D6), ai mode, log level. No ports, no paths, and only a count of AI providers (read from the AI settings file; the key store is never called).
5. Network (D6): the netguard policy flags and the counts of allowed and denied attempts this run (`netguard::attempts()`); no hosts, ports or program names.
6. What is open: demo, new station, `.ostation` or backup; the robot model; counts of parts, work objects, targets, paths and moves. For a backup also the RobotWare version, module/routine/target counts and the number of edited modules. Then the build diagnostics count and the last simulation (`last_sim`: ok/error, cycle time, error count). Names of things appear only when `names=true`.
7. Crash reports: the count, the newest one's date, thread, first line and location.
8. Log tail: the last N lines of this run, then up to 100 lines of the previous run's file, both already redacted.

File names appear only as base names; full paths never.

**Engine commands** (new `api/diagcmds.rs`, entries in `commands::SPECS` with `run: super::diagcmds::…`). Each `Spec` sets `kind: CmdKind::…` (ENG-1):

| Command | Params | edits | `kind` (`CmdKind`, ENG-1) | Does |
|---|---|---|---|---|
| `diagnostics` | `names` (Bool, false), `lines` (Integer, 400, 0..=2000) | false | `Read` | returns the bundle text as rows; works headless |
| `diagnostics.save` | `path` (File, required), `names`, `lines` | false | `File` | writes the bundle text |
| `log.level` | `level` (Choice `error\|warn\|info\|debug\|trace\|off`, required) | false | `Setting` | sets the live filter, and the setting when `ctx.settings` is present |
| `log.folder` | none | false | `Setting` | opens the log folder in the system's file manager (window only; headless returns the folder as `<config>/logs`) |

The kinds do the rest through ENG-1's derived rules: `CmdKind::File` makes MCP and the assistant always ask before `diagnostics.save` (the parameter kind `Kind::File` alone never did), and `CmdKind::Setting` keeps `log.level` and `log.folder` out of `agent::is_reading`. `agent.rs` is not edited.

**Opening the log folder (D6, C22).** `log.folder` starts the system's file manager (`explorer.exe <folder>` on Windows, `open` on macOS, `xdg-open` elsewhere) through one function `diag::open_folder` that calls `netguard::check(netguard::Purpose::Spawn, netguard::Reach::Spawn { program: <the program name>.into() })` immediately before `Command::new` and returns the `Denied` sentence as its error. `Purpose::Spawn` is M8-3c1's purpose for a local child process that opens no connection (always allowed, recorded). The site is the row "app `diag`: Open the log folder | REL-a1 | `Spawn` | Spawn | after" of m8-s6-everywhere's site table, and REL-a1 adds it to the allow-list of `tests/network_sites.rs` in the same commit. It is the only process REL-a1 starts.

**UI:** Help menu items "Save diagnostics…" (a save dialog, default name `openstation-diagnostics-<yyyymmdd-hhmmss>.txt` in the user's Documents folder as rfd proposes) and "Open the log folder". Both run the engine commands. Strings go in `i18n.rs` (no "→", "▸", curly quotes or "²").

**The planted-secret test covers the log and the bundle (C24).** REL-a1 appends to M8-3c3's `tests/secret_leaks.rs`: run 1 ends with `diagnostics.save path=W\diag.txt`, and run 4 (`--serve`) now writes a per-run log under the child's profile, which the test already scans. The test then fails if a planted secret reaches a log file or the bundle.

### B. Crash reports (REL-a2)

`diag/crash.rs`:

```rust
pub struct CrashInfo { pub version: &'static str, pub commit: Option<&'static str>, pub target: &'static str }
pub struct PanicFacts<'a> { pub message: &'a str, pub location: &'a str, pub thread: &'a str, pub backtrace: &'a str, pub tail: &'a [String] }
pub fn install(dir: Option<PathBuf>, info: CrashInfo);            // first thing in main, every mode; None = only the previous hook
pub fn write_report(dir: &Path, facts: &PanicFacts, info: &CrashInfo, now_s: u64, pid: u32) -> Result<PathBuf, DiagError>; // the hook calls it; tests call it directly
pub struct CrashReport { pub file: String, pub when_s: u64, pub thread: String, pub first_line: String, pub location: String }
pub fn list(dir: &Path) -> Vec<CrashReport>;                     // newest first
pub fn pending_stops(dir: &Path) -> Vec<CrashReport>;            // thread "main", newer than <dir>/seen
pub fn mark_seen(dir: &Path, now_s: u64) -> Result<(), DiagError>;
```

- The hook (Fact 33: it runs before unwinding or abort, on any thread). A static `AtomicBool` guards against re-entry. It formats the payload (a `&str` or `String` downcast, else "a panic without a message"), the location, the thread name (`"<unnamed>"` if none), `Backtrace::force_capture()` (Fact 34) and `LOGGER.try_tail(100)` (never `lock()`: the panicking thread may hold the lock). It writes `crashes/crash-<unix-seconds>-<pid>.txt` (redacted through `redact::line`, so registered secrets are scrubbed too) through `write_report`, keeps the 10 newest, then calls the previous hook (taken with `take_hook`) so terminals still see stderr. Every write error is ignored, the hook calls no `log::` macro, and nothing in it can panic (no indexing, no `unwrap`). The hook writes a plain file; it never starts a process or opens a socket.
- **Which panics are crashes (2nd pass change).** Panics on task threads (`ui/tasks.rs`) and `par_map` chunks (`jobs.rs`) are survived. The app already tells the user (`TaskPanicked`) or redoes the work, so a "stopped" card for them would be false. eframe runs the UI on the main thread, so a panic there ends the window. The next-start card is shown only for reports whose thread is `main` (`pending_stops`). All reports are listed by `diagnostics` and `crash.list`.
- Next start: `OpenStationApp::new` calls `pending_stops` (not in smoke runs). If there are any, a card over the viewport, in the same style as the recovery offer: "OpenStation stopped because of an error on <date>. A report was saved." Buttons: "Save diagnostics…", "Show the report" (a read-only text window), "OK" (calls `mark_seen`). It is shown together with the autosave recovery offer when both apply.
- Background-task panics: extend the `TaskPanicked` text to say a report was saved and that Help, Save diagnostics includes it (`ui/tasks.rs:124`, `i18n.rs:2104`).
- Engine commands: `crash.list` (rows: date, thread, first line, location) and `crash.show` (param `name`, Text, required; returns the report text; refuses names with a path separator). Both `edits: false`, `kind: CmdKind::Read` (ENG-1), read from `app.diag`.
- Rejected: a native message box in the hook. A message box from a panicking UI thread can deadlock with the event loop and differs per OS; the next-start card is portable.
- Not covered: stack overflow and allocation failure abort the process without a panic, so no report is written (2nd pass). The recovery offer still appears. The malformed-input tests (C) are what find deep recursion.

### C. Panic sweep, malformed-input tests and actionable errors (REL-a3a … c, REL-a4a, REL-a4b)

Method, in this order (each step's numbers go into `docs/progress.md`):

1. **Exact census (REL-a4a).** Run once `cargo clippy --workspace --target x86_64-pc-windows-msvc --offline -- -A clippy::all -W clippy::indexing_slicing -W clippy::string_slice -W clippy::arithmetic_side_effects -W clippy::cast_possible_truncation 2>&1 | Out-File <scratch>\census.txt`, into a scratch folder and not the repository. Count per lint and per file. This replaces the heuristic counts. They are not committed as permanent lints, because thousands of sites in geometry math are guarded by construction.
2. **Classify by reach from user data.** A "user path" is reachable from (a) a file or archive the user opens, imports or drops; (b) text the user types (RAPID editor, Command line, number fields with arithmetic, rename templates); (c) network input (local API, MCP, provider responses, and controller responses once M6 lands); (d) settings and data files in the config folder. The modules on those paths: `station-model/src/{import.rs, step/*, sat/*}`, `backup/src/{tar.rs, irc5.rs, cfg.rs, package.rs}`, `openstation-app/src/{archive.rs, jsonio.rs, settings.rs, recent.rs, process.rs, imported.rs, imported/*, calc.rs, rename.rs, api.rs, api/refs.rs, server.rs, mcpserve.rs, assistant.rs, codeassist.rs, codesync.rs}`, `mcp/src/*`, `ai-core/src/{sse.rs, chat.rs, usage.rs, http.rs, providers/*}`, and `rapid-core` (fuzzed by M1-a2b). Re-read the list when REL-a4a starts and add the parser modules later briefs created (controller-comms, OAuth/cloud response parsers, extension manifests).
3. **Fix and lock those modules (REL-a4a).** In each listed parser module, replace indexing and slicing with `get`, `split_at_checked` or iterators wherever the index comes from input. Use `checked_*`/`saturating_*` for counts and offsets read from files. Add a module-level `#![deny(clippy::indexing_slicing, clippy::string_slice)]`, with `#[allow]` and a one-line invariant comment on any site that is provably safe. Leave geometry and kinematics modules alone unless the harness finds a panic there. `step/triangulate.rs` is geometry *on* a user path: fix it only where the harness finds something. `settings.rs` is locked only after REL-a5 has added its `welcome` line (F10).
4. **Malformed-input harness (REL-a3a, REL-a3b).** For every entry point listed under What exists, a test runs it on:
   - empty input;
   - truncations of a valid seed;
   - seeded byte mutations (flip, insert, delete, duplicate a range, insert a format token);
   - hostile numbers (counts and lengths `0`, `u32::MAX`, negative, `NaN`, `1e400`);
   - deep nesting (JSON 10,000 `[`; STEP 10,000 nested lists);
   - a 64 MiB zero buffer where the API takes bytes (tar).

   The oracle, for all entry points: no panic, and the call finishes within 2 s per input in debug, both through `fuzzkit::guard::run_guarded(f, Duration::from_secs(2))` (`Outcome::{Done, Panicked, TimedOut}`; on `Panicked` or `TimedOut` the test fails and names the input). For `Result`-returning entry points, every `Err` message names the format, and for our own parsers also where (line, entity, entry or byte offset): "actionable" per `conventions.md:15`. For lenient and `Option` entry points, the result is a value (no panic) and a known-good field stays as it was where the mutation did not touch it.

   **Sizes (2nd pass change):** in `cargo test`, at most 16 truncations and 32 mutations per seed, with small seeds, so the normal suite stays fast (debug STEP/SAT import of the plate is slow). The time-boxed examples below do the large runs. Tests run in debug, so overflow panics (Fact 35) are caught. A stack overflow kills the test binary, and that counts as a found crash.

   Seeds come from existing generators: `step::sample`, `sat::sample`, `e2e/samples/plasma-plate.*`, `station_model::export` (STL/OBJ from a cube), a 30-line hand-written glTF in the test, `backup::tar::testkit::archive`, `write_sample_backup` (folder and cfg), `archive::save_text(&AppState::demo())`, `Settings::to_text`, a chat JSON, a JSON-RPC `initialize` line, an SSE frame, and a command line `simulate entry=main`.
   - **Shared engine (D12, lead note L1).** The generic engine is the dev-only crate `crates/fuzzkit` that M1-a2a creates: modules `rng` (`SplitMix64`), `bytes` (byte and line mutators, `decode_lossy_latin1`), `ddmin`, `guard` (`guard::run_guarded`), `pool`, `crash`, `cli`; no dependencies, `publish = false`, dev-dependency only, never in the shipped binary. It is not under `rapid-core/tests/fuzz/`, which holds only the RAPID oracle, dictionary and mutators (M1-a2b); nothing in this brief reads or copies from there. Every REL-a3 package (a3a, a3b, a3c) therefore depends on M1-a2a. REL-a3a adds the truncation and hostile-number generators to `fuzzkit::bytes`, as m1-toolchain plans, with their unit tests, and adds `fuzzkit` as a dev-dependency of station-model and backup; REL-a3b adds it to mcp, ai-core and openstation-app (F22: one Cargo.toml at a time). Each format's seeds and oracle stay in its own crate's `tests/malformed.rs`; no format knowledge goes into fuzzkit.
   - Time-boxed runs: an example per crate (`cargo run --release -p station-model --example import_fuzz -- --secs 60 --format step|sat|stl|obj|gltf` and `-p backup --example backup_fuzz -- --secs 60 --format tar|irc5|cfg`) built on `fuzzkit::{pool, cli, crash}` (child workers, so an abort or stack overflow is caught as a crash and does not end the run; fuzzkit's pool takes a caller-built `Command`, so no `Command::new` enters a scanned `src/`). Each prints fuzzkit's common final line `<name>: seed=… secs=… execs=… … crashes=… hangs=…`.
   - **cargo-fuzz for nightly CI (REL-a3c; D12, pending the user's OK for libfuzzer-sys's licence "(MIT OR Apache-2.0) AND NCSA").** `crates/station-model/fuzz/` (targets `import_step`, `import_sat`, `import_stl`, `import_obj`, `import_gltf`) and `crates/backup/fuzz/` (`tar_parse`, `irc5_from_tar`, `cfg_parse`). Each is its own workspace (`[workspace] members = ["."]`) like M1-a3's `crates/rapid-core/fuzz/`; they are not matched by `crates/*`. The app's `.ostation`/JSON parsers stay on the stable harness, because fuzzing the app crate under nightly would compile eframe and wgpu for nothing. They are never built on the development PC (Fact 32: nightly and a C++ compiler); they run only in the nightly workflow on ubuntu-latest and are [UNVERIFIED] until a quoted run. Fallback if declined: no fuzz workspaces; the stable examples run nightly instead.
5. **Actionable error messages (REL-a4b, U10).** The charter box covers every error path, so the audit goes beyond parsers:
   - **Engine command errors.** A test `every_engine_error_is_actionable` in `tests/error_texts.rs` walks every spec in `api::all()` (or `SPECS`) on a demo `AppAutomation` with in-memory settings and runs it four ways: no parameters, an unknown parameter, a value of the wrong kind for its first parameter, and a name that does not exist for its first object-taking parameter. Commands whose `kind` is `CmdKind::File` or `CmdKind::Controller` (ENG-1), and commands that would open a window, are run only with arguments that fail before any file, controller or dialog is touched (the test's table says how per command). Every `Err` text must: be non-empty; name the command, the parameter or the value it refers to; contain no Rust debug artefacts (`Some(`, `None`, `Ok(`, `Err(`, `{:?}`-style `\"`, `panicked`, `unwrap`, `index out of bounds`); and not be a bare "invalid" or "error" without what was expected. An example `examples/error_texts.rs` dumps every distinct text into a scratch file for one review by eye; texts that pass the test but do not say what to do are rewritten. Able to fail: a unit check feeds the checker `"Err(Io(..))"` and an empty text.
   - **Background-task failures.** Every task kind in `ui/tasks.rs` that can end with an error shows the task's name and the cause; test `task_failure_texts_name_the_task_and_the_cause` over the task-failure formatter.
   - **Window error paths.** List the sites in `ui/` that show an error (status line, cards, dialogs, i18n strings whose names contain `Error`, `Failed` or `Cannot`) in progress.md with a verdict each; fix the texts that only say "failed". Test `error_strings_carry_their_cause` in the i18n tests: an error string with no placeholder must be in an explicit, reviewed list of fixed sentences (each already says what to do).
   - REL-a4b lands after M8-ev1 has merged its `IN_ENGINE` change into `api::run` (wave 24 note), so its test reads the final command list.

### D. Sample station and first run (REL-a5)

- **The sample (2nd pass change):** PlasmaCut-01's blessed station file from M4-d1, `e2e/northstar/plasmacut-01/station.ostation` (IRB 4600-40/2.55, the verified robot; plate from `e2e/samples/plasma-plate.step`). `.ostation` stores meshes inline (`archive.rs:134,164-172`), so the file is self-contained. PickAndPlace-01 joins as a second sample when its blessed `station.ostation` exists (a later M5 scenario); it is then one more `SampleId` and one more `Choice` value, with the same tests.
- **Bundled by embedding, opened as an untitled station.** In the `samples.rs` that M4-d1 creates: `pub const PLASMACUT_01: &str = include_str!("../../../e2e/northstar/plasmacut-01/station.ostation");`, `pub enum SampleId { PlasmaCut01, Demo, Cell }` and `pub fn open_sample(id: SampleId) -> Result<AppState, String>`. That function calls `archive::load_text` for `plasmacut-01`, returns `AppState::demo()` for `demo`, and for `cell` writes and opens the sample backup the way `ui/cell.rs:1005-1014` does today. The embedded file is used instead of calling `samples::plasmacut_01()` at open time because the builder imports `e2e/samples/plasma-plate.step` by a repository path that an installed copy does not have, and because loading is faster than replaying the engine (the load path M2-b6 measures for station load); M4-d1's `northstar_station_files_match_their_builders` keeps the file equal to the builder, so both give the same station. The file carries the `.ostation` version M4-d1 writes (allocated at integration, D19); `embedded_sample_loads_and_builds_clean` proves this build reads it. The station opens **without a file path**, titled "PlasmaCut-01 (sample)". Save then behaves as Save as and asks where. No file is written at open, so no work folder is needed and nothing can overwrite the user's edits.
- **Welcome card** (`ui/welcome.rs`) shows over the viewport at start when the setting `welcome = on` (default on; it turns off after the first sample run or with the checkbox), and from Help, Welcome. It has a title, one line saying what OpenStation does, three large buttons - **Open the sample station**, **New station**, **Open…** - up to five recent files, and "Show this at start". After the sample opens, a one-line hint strip under the ribbon says "Press Run (F5) to simulate the cutting program.", and the Home Simulate button is outlined in the accent colour until the first run finishes. Then the strip says "Done: <cycle time>. Next: change a speed in Paths and run again, or open the Code tab." Everything is keyboard-reachable: buttons in Tab order, Enter activates, Esc closes.
- **Engine commands** (names owned here, D28):

  | Command | Params | edits | `kind` (`CmdKind`, ENG-1) | Does |
  |---|---|---|---|---|
  | `sample.open` | `name` (`Choice(&["plasmacut-01", "demo", "cell"])`, default `plasmacut-01`) | true | `File` (replaces the station) | opens a bundled sample as an untitled station |
  | `welcome` | `show` (Bool, required) | false | `Setting` | sets the preference and, in a window, shows or hides the card |

  `CmdKind::File` makes MCP and the assistant always ask before `sample.open` and keeps it off trial copies; `CmdKind::Setting` keeps `welcome` out of `agent::is_reading` (both through ENG-1's derived rules, no name list). Because `sample.open` replaces the station like `open` and `station.new`, REL-a5 also adds it to `agent::destructive`, the replace-or-delete hint that ENG-1 does not derive from the kind. The existing `Command::OpenSample` (sample cell) and `--sample-cell` then run `sample.open name=cell`, which fills today's engine gap. A new `Command::OpenSampleStation` (default shortcut: next free, e.g. Ctrl+Shift+F1, checked against the keymap's duplicate test) and the card's buttons call these commands. M8-ev2's proposed `open sample=true` is not added (C17).
- **Runs go through the one station-run entry point (D20).** `simulate` after `sample.open` reaches `program::run_station` (M4-d1), so the E2E below and the window take the same path.
- **E2E SC-M0-02** (`e2e/scenarios/SC-M0-02-first-run-sample-to-simulation.md`; test `sc_m0_02_first_run_opens_the_sample_and_simulates` in `crates/openstation-app/tests/first_run.rs`; hook and engine; settings in memory; no file written):
  - GIVEN a fresh `AppAutomation` with in-memory settings
  - WHEN `sample.open` and then `simulate`
  - THEN the station has the sample's robot model, the plate part and its paths
  - AND the station has no file path
  - AND `program.check` reports no errors
  - AND `last_sim` has no errors and a cycle time > 0, and for PlasmaCut-01 the I/O trace contains the arc signal changes that `e2e/northstar/plasmacut-01/expected.json` names (through `sim.expect path=`, M4-d1; not checked for `demo`, which has no I/O)
  - AND `sample.open name=nope` fails with a message that lists the three names.

  The window half (the card opens the sample, F5 runs it) is driven through `ui::testkit::Headless` (M2-a5, S12) with a `--demo-menu welcome` script: test `sc_m0_02_welcome_card_opens_the_sample_in_the_window`. If M2-a5's harness could not be built, that half is screenshot-verified (`--demo-menu welcome`, added to `DEMO_MENUS` in `ui/context.rs:463`) and written down as such in the scenario file and progress.md.
- The 30-minute claim gets a checklist in `docs/USER_GUIDE.md` ("Trying OpenStation for the first time"), run by a person once a CI-built installer exists. The box stays open until then.

### E. Coverage (REL-a6a … d)

REL-a6a measures; REL-a6b, c, d raise one crate each. Measure with M1-a5's `scripts/coverage.ps1 -Crate <c>` (it must exist first) for kine, virtual-controller and backup when no other agent is building (instrumented builds), and read the CI `coverage` job's numbers (REL-b3) beside them. For each crate under 85 %: read the per-function or line report, list uncovered functions by file, and add unit tests for behaviour that matters (error branches, guards, rare motion cases). No tests are written only to execute lines. The M3-a/M3-c packages (kine), M4-a/b/c (virtual-controller) and M7-a (backup) add code and tests in those crates, so measure after they merge and again before release. If one crate needs more than about 1,500 new lines of tests, its package is split again by module, each part ending green. The CI gate is in REL-b3 and is never lowered without the user.

### F. Accessibility basics (REL-a7)

- **Visible focus:** a helper in `ui/kit.rs`, `pub fn focus_ring(ui: &egui::Ui, resp: &egui::Response)`. When `resp.has_focus()`, it strokes `resp.rect.expand(2.0)` with `ui.visuals().selection.stroke` widened to 2 px. Call it at each custom widget, or route their colours through `ui.style().interact(&resp)` (Fact 42). Check through `ui::testkit::Headless` (S12): press Tab N times with scripted key events and assert the focused widget's ring shape is in the frame's output; screenshots (`--demo-menu focus`, ribbon and tree) in dark, light and contrast for the look.
- **Keyboard path for every primary action (2nd pass change):** there is no keyboard menu navigation, so the path is a default shortcut. The primary actions are the core loop: New station, Open, Open sample station, Import part, Save, Create target, Teach, New path, Path from edges (tool P), Simulate, Stop, Export program, Export backup, Undo/Redo, Move window, Preferences, Assistant, Save diagnostics, Welcome. Test `every_primary_action_has_a_default_shortcut` in `ui/keys.rs` tests: each listed `Command` has an entry in the default keymap (`keys.rs:196-271`), and no two commands share a key. Today the gaps are Open sample station, Stop, Export program (`Command::ExportPackage`), Save diagnostics and Welcome. Stop is a new `Command::StopSimulation` that runs the engine command `sim.stop` (D28's name for the Simulations manager's stop; if no package has added it when REL-a7 lands, REL-a7 adds `sim.stop run=` - `run` optional, default the active run, `kind: CmdKind::Edit` - and M8-ev2 reuses it). Pick free keys and record them in the F1 window groups (`keys.rs:640-678`). The Command line (Ctrl+`) is a second keyboard path to every engine command; USER_GUIDE says so. Adding F10/Alt menu-bar navigation is not proposed: egui 0.38 support for it was not checked.
- **No colour-only status:** the audit list is reach colours on targets and in the tree (add the existing reach text "out of reach", "near limit"), event-log warnings (prefix "Warning:"), build/check state (text plus icon), simulation errors, change-card states, the TCP speed heat map (a legend with numbers) and the collision highlight (m3-collision already puts a text label beside the contact tint). Each fix is a label or icon next to the colour. Check the `contrast` theme too.

### G. Installers (REL-b1a, REL-b1b, REL-b2)

The recommended tool chain (Question 2): an **NSIS** per-user `.exe` on Windows, an **hdiutil** dmg on macOS, and an **appimagetool** AppImage plus a **dpkg-deb** deb on Linux, each driven by a small script we own. The build tools are not linked into OpenStation. The NSIS installer stub that wraps our files carries NSIS code (zlib licence) and, with `SetCompressor lzma`, the LZMA decompressor (CPL 1.0 with the linking exception, Fact 9). Use `SetCompressor /SOLID lzma` unless the user prefers zlib (Question 2).
- Rejected: WiX/MSI. It is MS-RL, asks a fee for revenue-generating use of its binaries since v6 (Facts 5-7), needs a .NET SDK, and per-user MSIs are more involved; quality.md accepts NSIS (Fact 2). Also rejected: cargo-packager (Fact 21), one more tool that itself fetches NSIS/WiX and hides the scripts, and cargo-dist for the same reason.
- What builds where: the Windows installer builds on the development PC without admin (NSIS zip, Fact 11; [UNVERIFIED] until makensis runs there) and on `windows-latest` in the release workflow (download the pinned zip; NSIS is not on the image, Fact 8). The dmg builds only on `macos-latest` (hdiutil); the AppImage and deb only on `ubuntu-latest`.

Windows - the program (REL-b1a):
- **No console window:** `main.rs` gets `#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]` (Fact 36; debug builds keep the console for developers).
- **Attaching to a terminal (2nd pass change):** first thing in `main`, on Windows only, call `osconsole::attach_parent_if_no_stdout()`. If `GetStdHandle(STD_OUTPUT_HANDLE)` is null, it calls `AttachConsole(ATTACH_PARENT_PROCESS)` and ignores ERROR_INVALID_HANDLE (started from Explorer or a shortcut: no parent console) and ERROR_ACCESS_DENIED (already attached). Inherited pipes (MCP clients, the launcher's captured smoke runs) are not null, so they are left alone (Fact 38), and Rust's stdout then writes to whatever handle is current (Fact 39). A GUI run started from a terminal attaches too, which is harmless (the window prints nothing).
- `windows-sys` feature `Win32_System_Console` is added to the existing dependency (`openstation-app/Cargo.toml:43`; one line in decisions.md; F22: merged alone). The calls live in a new `osconsole.rs` with an item-level `#[allow(unsafe_code)]` on the inner Windows module as `osclip.rs:39` does, a `// SAFETY:` comment, and the test `attach_never_crashes_and_reports_a_known_outcome` (in the test process, which already has handles, it returns `AlreadyHasStdout`; calling `AttachConsole` directly returns false with ERROR_ACCESS_DENIED or ERROR_INVALID_HANDLE, and both are accepted). No process or socket is involved, so netguard does not apply.
- **Icon:** `examples/make_icons.rs` draws the mark with the existing vector painter and writes PNGs 16/24/32/48/64/128/256/512 through `shot.rs`'s PNG writer, plus `openstation.ico` (an ICO directory with PNG-compressed entries) into `packaging/icons/`. The generated files are committed. The window icon is set with `ViewportBuilder::with_icon(IconData { rgba, width: 256, height: 256 })` (Fact 43) from raw RGBA bytes that the same example writes as `packaging/icons/icon_256.rgba` (`include_bytes!`), so no PNG decoder is needed. Shortcuts use the `.ico`. **Optional (2nd pass):** the exe's own icon in Explorer does not need a C toolchain. The example can also write `openstation.res`, and LLD accepts `.res` inputs (Fact 45), passed through a `build.rs` `cargo:rustc-link-arg-bins=…res` on Windows only. The RES layout and `link.exe` on CI are [UNVERIFIED]; skip it if they do not work out.

Windows - notices and installer (REL-b1b):
- **Licences:** `LICENSE-MIT` and `LICENSE-APACHE` exist at the root with the copyright holder "The OpenStation Authors" (N2); REL-b1b only ships them. Add `scripts/notices.py` (Python standard library only):
  - It reads `cargo metadata --format-version 1 --locked --filter-platform <triple>`.
  - It walks `resolve.nodes` from `openstation-app` along **normal** edges only (`deps[].dep_kinds[].kind == null`) and skips proc-macro packages (`targets[].kind` contains `proc-macro`) and what only they pull in. Build scripts, dev-dependencies (fuzzkit among them) and macros are not in the exe (2nd pass).
  - It writes `THIRD-PARTY-NOTICES.txt` with name, version, licence expression and the text of each package's `LICENSE*`/`COPYING*`/`NOTICE*`/`LICENCE*` files from the folder of its `manifest_path`. A package without such a file is listed and the script fails. Workspace members are listed once under OpenStation's own licence.
  - It fails when a package's licence expression cannot be met from the allowed list plus the user-approved exceptions in `packaging/licence-exceptions.txt` (one SPDX id per line with the ADR that approved it).
  - On today's tree it will report `epaint_default_fonts`, `yoke`, `zerofrom` and `unicode-properties` (licence census above) until Question 12 is answered. An expression that offers an allowed licence as an alternative passes (`self_cell`, `adler2`).
- **Script** `packaging/windows/openstation.nsi`:
  - `Unicode true` (also the default, Fact 12). `!define VERSION` is passed as `/DVERSION=…`. `Name "OpenStation ${VERSION}"`. `OutFile "OpenStation-${VERSION}-windows-x64-setup.exe"`.
  - `RequestExecutionLevel user` (Fact 10). `InstallDir "$LOCALAPPDATA\Programs\OpenStation"` (Fact 12). `SetCompressor /SOLID lzma`.
  - MUI2 pages: Welcome, License (`LICENSE-MIT` plus a note that Apache-2.0 is the alternative), Directory, InstFiles, Finish with "Start OpenStation".
  - Section: `openstation-app.exe`, `openstation.ico`, `USER_GUIDE.md`, `CHANGELOG.md`, `LICENSE-*`, `THIRD-PARTY-NOTICES.txt`, `WriteUninstaller`, the Start-menu shortcut `$SMPROGRAMS\OpenStation.lnk` (icon from the `.ico`), and an optional desktop shortcut (a component, off by default).
  - Uninstall entry under `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\OpenStation` with DisplayName, DisplayVersion, Publisher (proposed: the copyright holder "The OpenStation Authors"; Question 8), InstallLocation, DisplayIcon, UninstallString (quoted), NoModify=1, NoRepair=1, and EstimatedSize **in KB** (Facts 12, 14).
  - The uninstaller removes the program files, shortcuts and key. It leaves the config folder (user data) and says so on its last page.
- **Launcher command `installer [--yes]`, in both launchers (F18):**
  - `openstation.cmd installer` (`scripts/openstation.ps1`): it builds the optimized app (`Invoke-BuildApp` with `--release`) with `OPENSTATION_COMMIT` set and runs `scripts/notices.py`; it fetches `nsis-3.13.zip` into `%LOCALAPPDATA%\openstation-tools\nsis-3.13` with the pinned SHA-256 (`Save-Download`, `Test-Sha256`, asking first through `Test-Confirmed` like the xwin download), runs makensis through `Invoke-Live`, writes `dist/OpenStation-<version>-windows-x64-setup.exe` and prints its SHA-256.
  - `openstation.sh installer`: prints that the Windows installer is built by `openstation.cmd installer` and that the dmg, AppImage and deb are built by the scripts under `packaging/` in the release workflow, and exits 0. It is in the sh's `case` list and help, so REL-c5's parity test sees the same command set.
  - Add `installer` to `$known` (`openstation.ps1:1337`), both help texts and `doctor` (ps1 row "installer tool: NSIS 3.13 present / not fetched"; sh row "installer: built in CI on this system"). Both scripts stay ASCII only.
- **Check (corrected, 2nd pass), on the development PC and as steps of the release workflow's Windows job:**
  1. Install into a scratch folder with `setup.exe /S /D=<absolute scratch path>` (`/D` last, no quotes, Fact 13) and wait for the process.
  2. Start `openstation-app.exe --smoke` from there and check the marker.
  3. Run `--version` from cmd.exe and from PowerShell.
  4. Run an MCP `initialize` over pipes against the installed exe.
  5. Uninstall with `"<scratch>\uninstall.exe" /S _?=<scratch>` so it runs in place and the wait is real (without `_?=` it copies itself to TEMP and returns at once, Fact 13). Then delete the left-behind `uninstall.exe` and confirm the folder and the HKCU key are gone.

  Users see SmartScreen's warning for an unsigned, unknown download (Fact 15). The README install section says how to continue; take the wording from the real dialog on the first install, not from memory.

macOS and Linux (REL-b2, built and verified in the release workflow only; depends on REL-c so the program builds there):
- `packaging/macos/make-dmg.sh <version>`:
  - `cargo build --release --locked`.
  - Build `OpenStation.app/Contents/{Info.plist, MacOS/openstation-app, Resources/OpenStation.icns}` (`iconutil -c icns` from an `.iconset` of the PNGs, [UNVERIFIED]). Info.plist keys: CFBundleName, CFBundleIdentifier (Question 8), CFBundleVersion, CFBundleShortVersionString, CFBundleExecutable, CFBundleIconFile, LSMinimumSystemVersion, NSHighResolutionCapable.
  - `codesign -s - --force OpenStation.app` (ad hoc; see Assumptions).
  - A staging folder with the app and an `Applications` symlink, then `hdiutil create -volname "OpenStation <version>" -srcfolder staging -ov -format UDZO OpenStation-<version>-macos-arm64.dmg` (Fact 17).
  - The dmg is unsigned and not notarized; the README explains Privacy & Security, Open Anyway (Fact 16). arm64 only unless the user wants Intel (Question 10).
- `packaging/linux/make-appimage.sh <version>`:
  - AppDir root: `AppRun` (a shell script that execs `usr/bin/openstation-app "$@"` relative to its own folder), `openstation.desktop` (`Type=Application`, `Name=OpenStation`, `Exec=openstation-app`, `Icon=openstation`, `Categories=Development;Engineering;`, Fact 20), `openstation.png` (the name matches `Icon=`, Fact 18), `.DirIcon`.
  - Below: `usr/bin/openstation-app` and `usr/share/doc/openstation/*`.
  - Run appimagetool from a pinned release with its SHA-256 recorded in the script, with `--runtime-file` pinned too, so the build does not fetch "latest" (Fact 18). FUSE on the runner: see Assumptions.
- `packaging/linux/make-deb.sh <version>`:
  - Tree: `usr/bin/openstation-app`, `usr/share/applications/openstation.desktop`, `usr/share/icons/hicolor/<n>x<n>/apps/openstation.png`, `usr/share/doc/openstation/{copyright, changelog.gz}`.
  - `DEBIAN/control`: Package `openstation`, Version, Architecture `amd64` (required, Fact 19), Maintainer and Description (recommended), Depends (see Assumptions; with D8, which is pending, also `curl` and `libsecret-tools`, as xplat asks; with D8's fallback those two are left out), Section `science` (Fact 19).
  - `dpkg-deb --build --root-owner-group <tree> <file>.deb`, checked with `dpkg-deb --info` (Fact 19). Run `lintian` if present and report the result without gating.
- Each script ends by running the packaged program's `--version`, and on Linux the AppImage's `--smoke` under xvfb.

### H. CI jobs (REL-b3; REL-a3c adds the fuzz rows)

Files: `.github/workflows/ci.yml` (extend), `nightly.yml` (created by M1-a3; extend), a new `release.yml`. Every workflow gets `permissions: contents: read` at the top, raised only where needed (Fact 27). Use the current action majors: `actions/checkout@v7`, `actions/upload-artifact@v7`, `actions/download-artifact@v8` (Fact 26). Use `--locked` everywhere. REL-b3 merges after the other workflow packages of its wave (never two workflow packages in one wave) and keeps their jobs and steps: M1-a5's `bench`, M1-a3's `stable-fuzz`/`fuzz`, REL-a3c's matrix rows, m8-live's Windows step, REL-c6's non-Windows checks.

1. **ci.yml `check`** (exists, ubuntu/windows/macos): the steps are unchanged; only the action majors move. One added step on ubuntu-latest: `python3 scripts/release-check.py --no-tag` (path dependencies without `version`, CHANGELOG has `[Unreleased]`) and `python3 scripts/release-check.py --self-test` and `python3 scripts/notices.py --self-test`, so a stale version key or a broken script fails on the push that adds it, not at release time.
2. **ci.yml `e2e-smoke`** (exists, three OSes): add `--smoke-shot <file>` and an artifact upload of the screenshot, with a unique name per OS (Fact 26).
3. **ci.yml `coverage`** (ubuntu-latest): `taiki-e/install-action@cargo-llvm-cov` (Fact 28) and `rustup component add llvm-tools-preview`. For each of rapid-core, kine, virtual-controller and backup run `cargo llvm-cov --locked -p <crate> --summary-only --fail-under-lines 85 --ignore-filename-regex 'crates[/\\](program-ir|station-model|…every other workspace crate…)[/\\]'`. List the other crate folders explicitly (the new crates included: `controller-api`, `controller-comms`, `netguard`, `codec`, `fuzzkit` as they exist) and do not use look-ahead: which regex dialect the pattern reaches (llvm-cov's own) was not checked. A crate's number then counts only its own `src/` (tests, examples and benches are excluded by default, Fact 28). Write the summary into `$GITHUB_STEP_SUMMARY`. It runs on push to main and on PRs. Until REL-a6b … d reach 85 % the job is red for the crate concerned; it is never disabled or lowered (CLAUDE.md).
4. **ci.yml `bench`**: created by M1-a5 in the shape this brief specified (base and head in one job on one runner, skip when the base has no `parse_bench`, `bench_gate` on the 95 % lower bound above +20 %, then `parse_budget` above 100 ms). REL-b3 leaves it as is. A stronger optional gate (Question 6) is instruction counts with Gungraun on Linux (Fact 31), a new dev-dependency that is not proposed by default.
5. **nightly.yml** (created by M1-a3: `schedule: cron: '17 3 * * *'` plus `workflow_dispatch`; the delays and the 60-day disabling of Fact 24 are noted in the file):
   - Job `stable-fuzz` (M1-a3; ubuntu-latest and windows-latest): REL-a3c adds the examples `import_fuzz` (each format) and `backup_fuzz` (each format), 60 s each, with a unique artifact name per system and target on failure.
   - Job `fuzz` (M1-a3, only if libfuzzer-sys is approved; ubuntu-latest, `dtolnay/rust-toolchain@nightly`, `cargo install cargo-fuzz --locked`): REL-a3c adds the matrix rows `station-model:{import_step,import_sat,import_stl,import_obj,import_gltf}` and `backup:{tar_parse,irc5_from_tar,cfg_parse}`, each with `working-directory: crates/<crate>`, a scratch corpus seeded from the crate's samples (so libFuzzer's write-back never lands in a tracked folder) and `cargo +nightly fuzz run <t> <corpus> -- -max_total_time=60 -timeout=2`; on failure, upload `fuzz/artifacts/<t>/` with a unique name per target.
   - Job `full` (REL-b3): the whole test suite in release (`cargo test --workspace --release --locked`) on all three OSes (it catches release-only behaviour such as wrapping arithmetic).
6. **release.yml** (`on: push: tags: ['v*']` (Fact 25) plus `workflow_dispatch` for a dry run that only uploads artifacts):
   - Job `verify` (ubuntu): `scripts/release-check.py --tag "$GITHUB_REF_NAME"` checks that the tag without `v` equals the workspace version (`cargo metadata --no-deps`), that `CHANGELOG.md` has `## [<version>] - <date>`, that `docs/USER_GUIDE.md` names the version on its first lines, and that no path dependency carries a `version`. It writes that CHANGELOG section to `notes.md`.
   - Job `windows` (the runner has MSVC, so not the launcher's xwin path): `packaging/windows/build.ps1` builds with cargo (`OPENSTATION_COMMIT` set), runs `notices.py`, fetches the pinned NSIS zip and runs makensis; then the install / smoke / `--version` / MCP-over-pipes / uninstall check of Approach G runs on the runner. Jobs `macos` (`make-dmg.sh`) and `linux` (`make-appimage.sh`, `make-deb.sh`, under xvfb for the smoke). Each uploads its installer plus a `.sha256`, with unique artifact names.
   - Job `publish` (`needs` all of them, `permissions: contents: write`): `actions/download-artifact@v8` with `merge-multiple: true` into `dist/` (Fact 26), then `gh release create "$GITHUB_REF_NAME" --verify-tag --draft --notes-file notes.md dist/*` with `GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}` (Fact 27; `gh` is on the image, Fact 23). It is a draft, so the user reads it and publishes it.
7. Pushes to branches run `ci.yml`. Nothing needs secrets beyond `GITHUB_TOKEN`. The workflow files cannot be run or schema-checked on the development PC (no YAML parser in the standard library; nothing is installed globally); each job is [UNVERIFIED] until its first run is quoted with the run URL in progress.md, and a `workflow_dispatch` run of `nightly.yml` and of `release.yml` (dry run) is started right after merge for that purpose.

### I. Versioning (REL-b4)

- The first public version is **0.1.0** (Fact 46: 0.y.z is initial development; Question 7). The tag is `v0.1.0`; the `v` is a tag prefix and not part of the version (Fact 46).
- Remove `version = "0.0.1"` from every path dependency (`openstation-app/Cargo.toml` 10, `virtual-controller/Cargo.toml` 3, and any the new crates `controller-api`, `netguard`, `codec`, `fuzzkit` have brought by then). Nothing is published, and a stale key fails the build at the first bump (Fact 48). REL-b4 runs after those crates exist (F22) so it removes every stale key at once; `scripts/release-check.py --no-tag` in CI's `check` job keeps new ones out afterwards.
- **The commit in the build (2nd pass change):** the app reads `option_env!("OPENSTATION_COMMIT")`. CI release jobs and the launchers' `pack` and `installer` set it (`git rev-parse --short HEAD`; both `openstation.ps1` and `openstation.sh`, F18). Everyday `build`/`run`/`check` do **not** set it, because a value that changes with every commit could force the app crate to rebuild (speed-first rule; see Assumptions). `--version` prints `openstation 0.1.0 (abc1234)`, or `openstation 0.1.0 (dev)` when unset. About and the diagnostics bundle show the same string, built by one function `diag::version_line()` (in `src/version.rs` if REL-b4 lands before REL-a1; REL-a1 then re-exports it from `diag`).
- Release procedure in a new `docs/RELEASING.md`:
  1. Bump `[workspace.package] version`.
  2. Move `[Unreleased]` into `## [0.1.0] - YYYY-MM-DD` (Fact 47) and start a fresh empty `[Unreleased]`.
  3. Update the user guide's version line and its "Installing" section.
  4. Run `openstation.cmd check`, `smoke` and `installer`.
  5. Commit. CLAUDE.md requires `M<milestone>: <what>`; release work has no milestone, so use `M0: release 0.1.0`, since M0 owns CI and packaging. The user can say otherwise.
  6. Tag `v0.1.0` and push the tag to the GitHub repository.
  7. Check the draft release's assets, then publish.
- The charter box "CHANGELOG, version tag, installers, and user guide are current" is ticked only after a tagged CI run has produced the three installers and the draft release.

### J. The first publication to GitHub (REL-b5, with the user)

The project's GitHub repository exists and will be public (N1). The user decided that the history is published as one clean commit; the steps follow the publication note in `docs/progress.md` ("the history before publication is never pushed") and use the no-reply address (Fact 50). Because CI only exists once something is pushed, REL-b5 is the enabler of every CI check in this plan and is best done first, as soon as the user says go; the critic's wave list placed it last only because it predates N1.
1. **Privacy scan of what will be pushed** (`git ls-files` plus untracked files that would be added; nothing is read from `RobotStudioExampleFiles/`, whose contents are never opened):
   - Nothing under `RobotStudioExampleFiles/` is tracked (`git ls-files RobotStudioExampleFiles` prints nothing; the folder is ignored by `.gitignore`).
   - No archives: `crates.zip` is covered by `.gitignore:17` `/*.zip`; the `.gitignore` change is part of the commit.
   - Pattern scan of tracked text: absolute user-folder paths (`<drive>:\Users\`, `/Users/`, `/home/`), e-mail addresses other than no-reply ones, and the redacted cell identifiers named in decisions.md's redaction note.
   - String scan for personal identifiers the owner lists (account and organisation names, machine names), kept in a local file outside the repository and never committed.
   - Verbatim quotes of the owner's chat messages in docs (N1): the scan lists quoted passages attributed to the user in `docs/` for a review by eye; they are paraphrased before the commit.
   - Report counts only.
2. **One commit:**
   - `git branch private-history main` (stays local, never pushed).
   - `git checkout --orphan public main` (Fact 49).
   - `git -c user.name="<name the user chooses>" -c user.email="<ID+USERNAME@users.noreply.github.com>" commit -m "M0: initial public commit (OpenStation 0.1.0-dev)"` (Fact 50).
   - Check that `git log --format='%an %ae %cn %ce'` shows only that identity, then set the same identity in the repository's local config for later commits.
3. `git remote add origin <the repository URL the user gives>`; `git push -u origin public:main`. Never `--all`, never `--tags`.
4. **First CI run - expected outcome:**
   - May turn green: M0 "build && test green on all three OSes" and "Blank application window opens on all three OSes" (if `check` and `e2e-smoke` pass everywhere), and whatever CI checks other packages have already added by then (M1's `bench`, nightly fuzz).
   - Stays open after the first run: release box 1 until a tagged installer build plus the fresh-user trial; release box 2 until REL-a8 is done and every scenario passes on three OSes.
   - Likely first failures and their owners: macOS/Linux compile gaps (WinHTTP, Credential Manager, `osclip` - REL-c; D9 allows `rustup target add` so REL-c1 can check them before pushing), tests that assume Windows paths or `\r\n`, the macOS smoke without a usable GPU, and Linux packages missing for `xvfb`.
   - Each failure becomes a progress.md entry and a fix commit. No job is disabled to get green.

### K. Every feature has a green E2E scenario (REL-a8a, REL-a8b; U9)

- **Source of truth:** the roadmap's feature-to-scenario table (Fact 4a). The audit checks it against what is built, not the other way round.
- **Audit inputs (REL-a8a):** (1) the scope bullets and acceptance boxes of every milestone file M0-M8 (each user-facing feature named there); (2) the CHANGELOG's feature lines; (3) the `Command` enum in `ui/shell.rs` and the engine command list (`api::all()`) as a cross-check that no built feature is forgotten (M8-ev1's engine-coverage audit answers "has a command"; this audit answers "has a scenario"); (4) the "Still unmapped" paragraph, whose M2 part m2-display-snap closes with SC-M2-13 … SC-M2-19 (REL-a8 reads those rows, it does not redo them).
- **Output:** one table row per built feature, each with at least one scenario id whose test drives the feature through the engine or hook, and its window half through `ui::testkit::Headless` where M2-a5's harness reaches it (screenshot-only halves stay named as such in the Status column). A list of features with no scenario goes into progress.md and becomes REL-a8b's work.
- **Enforcement test** `crates/openstation-app/tests/scenario_map.rs` (reads files only; no shell, no window):
  - `every_mapped_scenario_has_a_file_and_a_test`: each SC id in the table has `e2e/scenarios/<id>-*.md` and a test function whose name starts with `sc_<m>_<nn>_` in some `crates/*/tests/*.rs`.
  - `every_scenario_file_is_mapped`: each `e2e/scenarios/SC-*.md` id appears in the table.
  - `no_feature_row_without_a_scenario`: every row's Scenario ID cell holds at least one id of the form `SC-M<d>-<dd>`.
  - `owed_scenarios_shrink_to_none`: an explicit `OWED` array in the test names the features REL-a8a found without a scenario; REL-a8b removes entries as it writes their scenarios, and the box is ticked only when `OWED` is empty and the "Still unmapped" paragraph is gone.
  - Able to fail: a unit check runs the table parser on a snippet whose id has no file and expects one finding.
- **Missing scenarios (REL-a8b):** written per the testing.md format, ids taken at integration (the next free id of their milestone; D30 lists the ids already taken), in batches of at most about 1,500 new lines, each batch its own green state.
- **"Green on all three OSes":** the scenarios run in CI's `check` job on ubuntu, windows and macos; the charter box is ticked only on a quoted run of that job with `OWED` empty.

## Work packages

Common rules for every package: tests for the touched crates, `cargo clippy` (`--all-targets -- -D warnings`) and `cargo fmt --check`; before pushing, clippy of the touched crates for `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` (D9, check-only); app packages also run `openstation.cmd smoke` and `doctor`. CI's `check` job then runs fmt, clippy, build and every test named below on ubuntu-latest, windows-latest and macos-latest, and the package quotes that run for its commit. Registry files (`api/commands.rs` SPECS, `i18n.rs`, `tests/e2e_scenarios.rs`, `tests/api_engine.rs`, `DEMO_MENUS`, `agent.rs` lists, menu and keymap entries) are append-only (F7, F9); structural files (`hook.rs` F4, `ui.rs` F5, `agent.rs` structure F6, `settings.rs` F10, `main.rs` F19, `ui/tasks.rs` and `ui/controller.rs` F20, launcher scripts F18, Cargo.toml F22) are serial.

Order and waves (critic section 5, adjusted for N1): **REL-b5 first, with the user** (it makes CI available) · REL-b4 in wave 13 (after the new crates exist) · wave 22: REL-a1 → REL-a2 → REL-b1a → REL-b1b · wave 23: REL-a5 → REL-a7 · wave 24: REL-a3a (small crates) beside REL-a3b → REL-a4a → REL-a4b (after M8-ev1) · REL-a3c with or after REL-a3a · wave 25: REL-a6a → REL-a6b, REL-a6c, REL-a6d (heavy instrumented builds, run alone) · REL-a8a after M8-ev1 … ev3 and every feature package, then REL-a8b · wave 26: REL-b2 → REL-b3 (with REL-c6).

### REL-a1 - Log file, diagnostics bundle, log commands (M) - builds the app
- **Depends on:** the user's answer on D17 (`log` facade; fallback in Approach A); ENG-1 (`CmdKind` and `Spec::kind`); M8-3c3 (`Redactor::scrub`, the extended `SECRET_KEYS`, `AiSettings::with_store`, `secret_leaks.rs`) and M8-3c1 after it (netguard with `Purpose::Spawn`: the opener's guard and its row in `network_sites.rs`), in the secrets order of lead note L9 (M8-3b-2, M8-3a4, M8-3c3, M8-3c1); M8-3b-1 (`ai_core::timefmt`); REL-c4's `system.info` is used when present (the System section omits its rows otherwise).
- **Files:** `openstation-app/Cargo.toml` (`log = "0.4"`); new `src/diag.rs` and `src/diag/{log.rs,bundle.rs,redact.rs}`; `src/hook.rs` (`AppAutomation::diag`); `src/api/diagcmds.rs` plus entries in `api/commands.rs` `SPECS` and `mod diagcmds;` in `api.rs`; `src/api.rs` (`SECRET_KEYS` `pub(crate)`, `authorization` and `x-api-key` appended); `src/main.rs` (init per mode); `src/ui/controller.rs` (`log_status` also calls `log::info!/warn!`); `src/ui/tasks.rs`; `src/ui/shell.rs` and `ui/keys.rs` (Help items, `Command::SaveDiagnostics`, `Command::OpenLogFolder`); `src/settings.rs` (`log_level`); `src/i18n.rs`; `tests/network_sites.rs` (allow-list row for `diag::open_folder`); `tests/secret_leaks.rs` (the `diagnostics.save` step).
- **Steps:** per Approach A.
- **Tests:**
  - `diag::log`: `ring_keeps_the_newest_lines`, `log_file_stops_at_its_cap_with_a_last_line`, `only_ten_run_logs_are_kept`, `external_targets_filtered_to_warn`, `utc_text_formats_known_instants` (0 = `1970-01-01 00:00:00.000`, 2026-12-21 = day 20808 as in `usage.rs:565`, a leap day 2028-02-29).
  - `diag::redact`: `registered_secrets_are_scrubbed_first` (a value registered with `Redactor` and not under any key name), `home_folder_becomes_tilde`, `secret_arguments_are_masked`, `bearer_tokens_are_masked`.
  - `diag::bundle`: `bundle_has_versions_station_counts_and_log_tail`, `names_only_when_asked`, `no_full_paths_in_bundle`, `bundle_reports_the_assistant_switch_and_network_counts`, `bundle_never_reads_the_key_store` (AI settings built with `AiSettings::with_store(Some(tmp), Arc::new(counting))`, where `counting` is a test `SecretStore` that wraps `MemoryStore::default()` and counts reads; the count stays 0).
  - `diagcmds`: `diagnostics_commands_have_their_kinds` (`diagnostics` is `CmdKind::Read`, `diagnostics.save` is `CmdKind::File`, `log.level` and `log.folder` are `CmdKind::Setting`).
  - `agent`: `diagnostics_save_always_asks` (through `CmdKind::File` and ENG-1's derived rule; no name list is touched).
  - `network_sites::every_network_site_is_guarded` passes with the new site listed.
- **E2E SC-M0-03** (`e2e/scenarios/SC-M0-03-diagnostics-and-crash-report.md`, test `sc_m0_03_diagnostics_bundle_is_complete_and_redacted` in `tests/diagnostics.rs`, scratch config folder in `app.diag`, AI settings through `with_store`):
  - GIVEN the demo station with a simulation run and an engine call carrying `key=sk-planted-123`
  - WHEN `diagnostics` and `diagnostics.save path=<scratch>/d.txt`
  - THEN the file holds the version line, the robot and the counts, the simulation line and the last log lines
  - AND it contains neither the home-folder path nor `sk-planted-123`.

  The test fails if redaction or the sections are missing.
- **Engine:** `diagnostics names= lines=` (`CmdKind::Read`), `diagnostics.save path= names= lines=` (`CmdKind::File`), `log.level level=` (`CmdKind::Setting`), `log.folder` (`CmdKind::Setting`).
- **CI:** all tests above in `check` on the three systems; `secret_leaks.rs` as M8-3c3 runs it.
- **Docs:** decisions.md ADR "log facade, own logger" (or the fallback) plus the dependency line; conventions.md:20 updated after the user's answer; USER_GUIDE "Getting help: diagnostics"; CHANGELOG; roadmap mapping row SC-M0-03.

### REL-a2 - Crash reports (S) - builds the app
- **Depends on:** REL-a1.
- **Files:** `src/diag/crash.rs`, `src/main.rs` (install first), `src/ui.rs` and a new `src/ui/crashcard.rs`, `src/ui/tasks.rs`, `src/api/diagcmds.rs` (`crash.list`, `crash.show name=`), `api/commands.rs` (SPECS), `i18n.rs`.
- **Tests,** in `tests/crash_hook.rs` (its own test binary, so the global hook disturbs no other tests):
  - `a_panic_on_another_thread_writes_one_report`: install to scratch, spawn a thread named `worker` that panics with a known message, join, then read the file for the message, the location `crash_hook.rs`, the version, the thread `worker` and at least one backtrace line.
  - `hook_survives_a_locked_log`: hold the logger's ring lock while panicking on another thread; a report is still written.

  Unit tests in `diag::crash`, through `write_report`, no hook:
  - `only_ten_reports_are_kept`;
  - `only_main_thread_reports_are_pending_stops`;
  - `pending_until_marked_seen`;
  - `crash_show_refuses_paths`;
  - REL-a1's `diagnostics_commands_have_their_kinds` gains `crash.list` and `crash.show` (both `CmdKind::Read`).
- **SC-M0-03 also covers** (test `sc_m0_03_task_panics_are_reported_not_offered_as_stops` in `tests/diagnostics.rs`):
  - WHEN a background task panics THEN a report exists, `crash.list` shows it with its thread, and it is not offered as a stop;
  - WHEN a `main`-thread report written with `write_report` is in the folder THEN `pending_stops` returns it once and not after `mark_seen`.
- **Engine:** `crash.list` (`CmdKind::Read`), `crash.show name=` (`CmdKind::Read`).
- **Release check:** build release and start it with `--crash-test`. This is a hidden, documented flag that panics on the first frame. It needs `#[allow(clippy::panic)]` with a decisions.md entry, and it must work in release because that is what users run. Confirm that the report is written and has function names (see Assumptions). The nightly `full` job (release tests) runs `crash_hook.rs` on the three systems.
- **CI:** `crash_hook.rs` and the unit tests in `check` on the three systems.
- **Docs:** USER_GUIDE, CHANGELOG, progress.

### REL-a3a - Malformed-input harness: generators, station-model and backup (M) - small crates only
- **Depends on:** M1-a2a (`crates/fuzzkit`, the generic engine: `rng`, `bytes`, `ddmin`, `guard::run_guarded`, `pool`, `crash`, `cli`; lead note L1).
- **Files:** `crates/fuzzkit/src/bytes.rs` (truncation and hostile-number generators with unit tests `truncations_are_prefixes_and_capped`, `hostile_numbers_cover_the_edges`), `station-model/Cargo.toml` and `backup/Cargo.toml` (`[dev-dependencies] fuzzkit`), `station-model/tests/malformed.rs`, `backup/tests/malformed.rs`, examples `station-model/examples/import_fuzz.rs` and `backup/examples/backup_fuzz.rs`; fixes in the owning crate.
- **Tests:** named `<format>_never_panics_on_truncations`, `<format>_never_panics_on_mutations`, `<format>_hostile_counts_are_handled` and (`Result` entry points only) `<format>_errors_say_where`, for step, part21, sat, stl, obj, gltf, tar, irc5, cfg, backinfo.
- **Each panic found:** fix it in the owning crate, keep the input under `tests/corpus/malformed/<format>/` with a comment, and add a regression test. If the fixes grow past about 1,500 new lines, split them into a follow-up package with its own green state.
- **Runs:** run each example for 60 s on the development PC and quote the summary lines.
- **CI:** the tests in `check` on the three systems; the examples nightly through REL-a3c.
- **E2E:** none (a developer tool). User-visible error texts that the fixes improve are asserted in unit tests.
- **Docs:** progress (counts, run lines), CHANGELOG (fixes).

### REL-a3b - Malformed-input harness: app, mcp, ai-core (M) - builds the app
- **Depends on:** M1-a2a (`fuzzkit`, L1) and REL-a3a (its truncation and hostile-number generators in `fuzzkit::bytes`).
- **Files:** `openstation-app/tests/malformed_files.rs` (archive, jsonio, settings, recent, processes, chats, `Call::parse`, `ImportedCell::open` on a broken backup folder), `mcp/tests/malformed.rs` (JSON-RPC lines, `sign::open`), `ai-core/tests/malformed.rs` (SSE frames, provider JSON, the usage ledger, URL parse), plus the parser entry points later briefs added that exist when this package runs; the three crates' `Cargo.toml` (`[dev-dependencies] fuzzkit`, one at a time); fixes in the owning crate. AI settings in tests through `AiSettings::with_store(Some(tmp), Arc::new(MemoryStore::default()))` or `keys_in_memory()` (D16, M8-3c3); no test of this package reaches the OS key store or a socket. (The opt-in tests of the real store behind `OPENSTATION_TEST_CREDENTIALS=1`, lead note L10, belong to the secret-store packages, not here.)
- **Tests:** as REL-a3a, for ostation, json, settings, recent, processes, chats, usage, command, jsonrpc, signed_state, sse, url.
- **CI:** in `check` on the three systems.
- **Docs:** progress, CHANGELOG (fixes).

### REL-a3c - cargo-fuzz workspaces and nightly rows for station-model and backup (S) - builds nothing locally
- **Depends on:** M1-a2a (`fuzzkit`, L1), REL-a3a (examples), M1-a3 (it creates `nightly.yml` with `stable-fuzz` and, if approved, `fuzz`; REL-a3c only adds rows and never recreates the file); the user's OK for libfuzzer-sys's licence (D12) for the cargo-fuzz half.
- **Files:** if approved, `crates/station-model/fuzz/` and `crates/backup/fuzz/` (`Cargo.toml` with `[workspace] members = ["."]`, `fuzz_targets/*.rs`, `.gitignore` for `corpus/`, `artifacts/`, `target/`, `Cargo.lock`, `README.md`); `.github/workflows/nightly.yml` (rows in `stable-fuzz` and, if approved, `fuzz`, per Approach H.5).
- **Steps:** confirm the root workspace still builds and `cargo metadata --offline --format-version 1 --no-deps` at the root does not list the fuzz packages; after merge start `nightly.yml` with `workflow_dispatch` and quote each new job's final lines and the run URL.
- **CI:** nightly on ubuntu-latest (`fuzz`) and ubuntu-latest plus windows-latest (`stable-fuzz`). [UNVERIFIED] until that quote.
- **Docs:** decisions.md dependency line for libfuzzer-sys in these workspaces (if approved), progress.

### REL-a3d - import errors without raw dumps (S) - small crates only (added by the lead 2026-12-24)
- **What the nightly cargo-fuzz job found** (run 51513292585, target `import_stl`, the first run of the station-model targets): for a damaged ASCII STL the import error is `invalid Stl file: invalid facet header: [...]` followed by a debug print of the file's own tokens, escape sequences and brackets included. The other four targets (`import_step`, `import_sat`, `import_obj`, `import_gltf`) and both backup targets ran their 60 s clean. The oracle caught it only because the input happened to hold the text `Str(`; any damaged facet header gives such a dump.
- **Rule broken:** an error a user reads is a sentence, never a raw dump (docs/conventions.md; REL-a3a's "errors say where").
- **The job:**
  1. The STL reader's errors become OpenStation's own sentences: what is wrong (for example "a facet does not start with 'facet normal'", "the file ends inside a facet", "the triangle count in the header does not fit the file's length") and that the file is an STL file. Nothing from a third-party error's text reaches the user unless it is known to be a plain sentence. Look at the OBJ and glTF branches for the same pattern (a third-party error passed through) and treat them alike; REL-a3a put guards in front of those readers, which stay.
  2. The oracle (the harness's rule for error texts, shared by the tests, the examples and the fuzz targets) refuses escaped dumps in general: a message that holds `\u{`, `\0`, `["` or `", "`, or that is longer than a few hundred characters, is a finding. Run the 60 s stable example again afterwards and fix what the stricter rule finds.
  3. The crashing input of the run (106 bytes; the lead provides the file) goes under `tests/corpus/malformed/stl/` with a regression test.
- **Tests:** the regression input; `stl_errors_are_sentences` over the truncation and mutation sets of REL-a3a (no message with a dump, each names STL); the same check for OBJ and glTF; the oracle's own tests for the new refusals.
- **CI:** the integrator starts the nightly `fuzz` job for station-model by hand and quotes the five targets' lines.
- **Depends on:** REL-a3a, REL-a3c.

### REL-a4a - Panic-site census and parser-module lock-down (M) - builds the app
- **Depends on:** REL-a3a and REL-a3b (the harness proves the fixes); REL-a5 (settings.rs gets its `welcome` line before it is locked, F10).
- **Files:** the modules listed in Approach C step 2.
- **Steps:** C1-C3. Quote the census numbers before and after.
- **Tests:** each fixed site gets a unit test with the input that reached it, and `cargo clippy --workspace --all-targets -- -D warnings` passes with the module-level denies.
- **CI:** clippy with the denies in `check` on the three systems.
- **Docs:** progress (census table); decisions.md (which modules deny `indexing_slicing`, and why not workspace-wide).

### REL-a4b - Actionable error messages everywhere (M) - builds the app
- **Depends on:** REL-a4a; M8-ev1 (its `IN_ENGINE` change in `api::run` merged first, wave 24 note).
- **Files:** new `tests/error_texts.rs`, `examples/error_texts.rs`, the error texts it finds (`api/*.rs`, `ui/tasks.rs`, `i18n.rs`, the owning crates' error `Display` impls).
- **Steps:** Approach C step 5. Review the dumped texts once by eye; list the window error sites with a verdict each in progress.md.
- **Tests:** `every_engine_error_is_actionable`, `task_failure_texts_name_the_task_and_the_cause`, `error_strings_carry_their_cause`, and the checker's own unit check (it rejects `"Err(Io(..))"` and an empty text).
- **CI:** in `check` on the three systems.
- **Docs:** progress (the count of texts reviewed and rewritten), CHANGELOG.

### REL-a5 - Bundled sample and first run (M) - builds the app
- **Depends on:** M4-d1 (`samples.rs`, `e2e/northstar/plasmacut-01/station.ostation`, `run_station`, `sim.expect`); ENG-1 (`CmdKind`); REL-a1 (log lines for the run); M2-a5 (`ui::testkit::Headless`, for the window half).
- **Files:** `src/samples.rs` (add `PLASMACUT_01`, `SampleId`, `open_sample`), `src/ui/welcome.rs`, `src/ui.rs` (show at start; not in smoke runs unless `--demo-menu welcome`), `src/ui/cell.rs` (`open_sample_cell` through `sample.open name=cell`), `src/ui/ribbon.rs` (accent outline on Simulate while the hint is active), `src/ui/shell.rs` (`Command::OpenSampleStation`, `Command::Welcome`), `src/ui/keys.rs` (default keys), `src/settings.rs` (`welcome = on|off`), `src/api/commands.rs` (`sample.open name=`, `welcome show=`), `src/agent.rs` (`sample.open` appended to `agent::destructive` only), `i18n.rs`, `ui/context.rs` (`DEMO_MENUS` += `welcome`), `tests/first_run.rs`.
- **Tests:** `samples::embedded_sample_loads_and_builds_clean`, `sample_opens_without_a_file_path`, `sample_cell_still_opens_through_the_engine`, `welcome_setting_round_trips`, `sample_commands_have_their_kinds` (`sample.open` is `CmdKind::File`, `welcome` is `CmdKind::Setting`), `sample_open_always_asks_in_mcp` (through the kind; it also carries the destructive hint), and the two SC-M0-02 tests.
- **E2E:** SC-M0-02 as in Approach D.
- **Screenshots:** `--demo-menu welcome`, and after `sample.open` plus F5 with `--demo-sim 0.6`.
- **Engine:** `sample.open name=` (`CmdKind::File`; in `agent::destructive`), `welcome show=` (`CmdKind::Setting`).
- **CI:** all tests in `check` on the three systems (the Headless half too, once M2-a5's harness runs there).
- **Docs:** USER_GUIDE's first section "Trying OpenStation for the first time" (with the person-run checklist), README quick start, CHANGELOG, roadmap row SC-M0-02.

### REL-a6a - Coverage measurement of the four crates (S) - small crates only
- **Depends on:** M1-a5 (`scripts/coverage.ps1`); runs after the M3-a, M3-c, M4-a, M4-b, M4-c and M7-a packages; REL-b3's `coverage` job for the CI numbers. Since 2026-12-24 (lead note L36) it no longer waits for REL-b3: the lead measured the three crates at commit `a216e74` (kine 98.48 %, backup 95.70 %, virtual-controller 93.06 % of lines, each above the gate), so this package records that measurement with its command lines, explains the "functions have mismatched data" warning (Fact 29) and says whether REL-a6b, c and d have anything left to do; the CI job's numbers are added by REL-b3, and virtual-controller is measured again after M4-c5.
- **Files:** none in the crates; progress.md.
- **Steps:** run the script for kine, virtual-controller and backup (rapid-core is M1's), each a separate instrumented build when no other agent is building; check the "mismatched data" warning first (Fact 29). Record the four numbers with their command lines and the CI job's numbers, and size REL-a6b … d from the uncovered-function lists.
- **CI:** the `coverage` job on ubuntu-latest.
- **Docs:** progress; a testing.md note pointing to the script and the job.

### REL-a6b / REL-a6c / REL-a6d - Coverage to 85 % in kine / virtual-controller / backup (S-M each, size from REL-a6a) - small crates only
- **Depends on:** REL-a6a. Each is one crate; they may run beside each other (different crates) but not beside a package that edits the same crate (F1: exec.rs chain, F2: kine files).
- **Files:** tests in `kine`, `virtual-controller` or `backup` respectively.
- **Tests:** named for behaviour, e.g. `ik_reports_unreachable_with_axis` (kine), `exec_error_handler_retry_limit` (virtual-controller), `restore_rejects_truncated_manifest` (backup).
- **CI:** in `check` on the three systems; the crate's `coverage` step on ubuntu-latest turns green on merge, quoted.
- **Docs:** progress (the new number per crate).

### REL-a7 - Accessibility basics (M) - builds the app
- **Depends on:** REL-a5 (welcome card and its commands); M2-a5 (`ui::testkit::Headless`). It touches many UI files, so it is the only structural UI package in its lane and wave.
- **Files:** `ui/kit.rs` (`focus_ring`), the custom widget sites, `ui/shell.rs` (`Command::StopSimulation`), `api/commands.rs` (`sim.stop` only if absent), `ui/keys.rs` (default keys and the test), status texts in `i18n.rs` for the colour audit, `ui/context.rs` (`--demo-menu focus`, `--demo-menu welcomekeys`).
- **Tests:**
  - `every_primary_action_has_a_default_shortcut`;
  - `focus_ring_drawn_when_focused`: through `ui::testkit::Headless`, Tab to a ribbon button and assert a stroke shape around its rect in the output;
  - `status_texts_say_what_colour_shows`: a unit test over the reach/build/sim status enums; each has a text;
  - `sc_m0_02_keyboard_only_reaches_a_simulated_run`: SC-M0-02 extended with the same path driven only by key events (Tab/Enter on the welcome card, then F5) through `Headless` and a `welcomekeys` demo script. If the harness cannot run, this half is screenshot-verified and recorded honestly as scripted input.

  Each test can fail: the first fails today because Stop, Export program and Open sample station have no keys.
- **Screenshots:** `--demo-menu focus` in dark, light and contrast.
- **Engine:** `sim.stop run=` (`CmdKind::Edit`) only if no package has added it.
- **CI:** in `check` on the three systems.
- **Docs:** USER_GUIDE "Keyboard only", CHANGELOG.

### REL-a8a - Scenario audit and its enforcement test (M) - builds the app (test only)
- **Depends on:** every feature package of the plan, and M8-ev1 … ev3 (the last UI changes); m2-display-snap's SC-M2-13 … SC-M2-19 rows.
- **Files:** `docs/roadmap.md` (the table completed, "Still unmapped" rewritten as the owed list), new `crates/openstation-app/tests/scenario_map.rs`, progress.md (the audit list).
- **Steps:** Approach K.
- **Tests:** `every_mapped_scenario_has_a_file_and_a_test`, `every_scenario_file_is_mapped`, `no_feature_row_without_a_scenario`, `owed_scenarios_shrink_to_none` (with the `OWED` list), and the parser's unit check.
- **CI:** in `check` on the three systems.
- **Docs:** roadmap, progress, testing.md one line naming the enforcement test.

### REL-a8b - The missing E2E scenarios (M per batch; batches from REL-a8a's list) - builds the app
- **Depends on:** REL-a8a.
- **Files:** `e2e/scenarios/SC-*.md` (ids at integration), the scenario tests in `tests/e2e_scenarios.rs` or the feature's own test file (append-only), `scenario_map.rs` (`OWED` entries removed), roadmap rows.
- **Steps:** one batch per milestone group, at most about 1,500 new lines each; every scenario is shown able to fail once (break the feature in a scratch build, see the THEN fail).
- **CI:** in `check` on the three systems; the charter box needs a quoted run with `OWED` empty.
- **Docs:** roadmap, progress, CHANGELOG.

### REL-b1a - Windows program: no console, terminal attach, icon (S) - builds the app
- **Depends on:** REL-b4 (the version line); the user's answers on Questions 9 and 11.
- **Files:** `src/main.rs` (subsystem attribute, attach call, `with_icon` on the `ViewportBuilder`), new `src/osconsole.rs`, `openstation-app/Cargo.toml` (windows-sys feature), `examples/make_icons.rs`, `packaging/icons/*`, optional `build.rs` for the `.res`.
- **Tests:** `osconsole::attach_never_crashes_and_reports_a_known_outcome`.
- **Verification (quote the outputs):** a release build started from cmd.exe and PowerShell with `--version`, `--script` and an MCP `initialize` over pipes; started from Explorer it opens no console.
- **CI:** the unit test in `check` (Windows-specific code compiles out elsewhere; its cross-target clippy runs before pushing); the release workflow's Windows job repeats the pipe check on the installed exe.
- **Docs:** decisions.md (windows-sys feature, subsystem plus attach, icon), CHANGELOG.

### REL-b1b - Notices, NSIS installer, `installer` command (M) - scripts and packaging only (the app is built, not changed)
- **Depends on:** REL-b1a (icons); the user's answers on Questions 2, 8 and 12.
- **Files:** `scripts/notices.py`, `packaging/licence-exceptions.txt`, `packaging/windows/openstation.nsi`, `packaging/windows/build.ps1` (the CI path), `scripts/openstation.ps1` and `openstation.sh` (`installer` command, doctor row, help; F18 both), `.gitignore` (`dist/` artifacts if not already ignored). `LICENSE-MIT` and `LICENSE-APACHE` exist (N2) and are only shipped.
- **Tests:** `notices.py --self-test` with a small canned metadata JSON (normal edge kept, dev/build/proc-macro edges dropped, `A OR B` with one allowed passes, `A AND B` with one disallowed fails). It runs in `installer` and in CI's `check` job (ubuntu).
- **Verification (quote the outputs):** `openstation.cmd installer` prints the setup exe path and hash; the install, smoke, `--version`, MCP-over-pipes and uninstall steps of the Approach G check; the HKCU key and the folder are gone afterwards.
- **E2E:** SC-M0-01's text gains "installed copy" (same flags); no new scenario.
- **CI:** the self-test in `check` (ubuntu); the installer build and its check in the release workflow's Windows job (REL-b3).
- **Docs:** decisions.md (NSIS choice, licence exceptions as approved), README "Install on Windows", USER_GUIDE, CHANGELOG.

### REL-b2 - macOS dmg and Linux AppImage + deb scripts (M) - packaging scripts only, verified in CI
- **Depends on:** REL-b1b (icons, licences, notices) and REL-c1 … REL-c4 (the program builds and runs on macOS/Linux); D8's answer for the deb's Depends.
- **Files:** `packaging/macos/{make-dmg.sh,Info.plist.in}`, `packaging/linux/{make-appimage.sh,make-deb.sh,openstation.desktop,AppRun}`.
- **Steps:** per Approach G. Keep them POSIX `sh` and ASCII. REL-c5's `sh -n` check (Git's sh) can syntax-check them on the development PC; behaviour is verified only by a release-workflow run (`workflow_dispatch` dry run), quoted.
- **CI:** the `macos` and `linux` jobs of `release.yml` (REL-b3).
- **Docs:** README install sections (Gatekeeper, AppImage chmod, deb install), CHANGELOG.

### REL-b3 - CI jobs (M) - workflows and one script, no app code
- **Depends on:** M1-a3 (creates `.github/workflows/nightly.yml` with `stable-fuzz` and, if approved, `fuzz`) and M1-a5 (adds the `bench` job to `ci.yml`), REL-a3c (fuzz rows), REL-b1b, REL-b2; REL-c6 in the same wave, merged one after the other. REL-b3 extends `ci.yml` and `nightly.yml` and never recreates either file (lead note L1). The `coverage` job may be added before REL-a6 is done; it is then red for the crates under 85 % and is reported as such, never disabled.
- **Files:** `.github/workflows/ci.yml` (extended: action majors, the `check` script step, the smoke shot, the `coverage` job; `bench` kept as M1-a5 wrote it), `nightly.yml` (extended: job `full` added; `stable-fuzz` and `fuzz` kept with REL-a3c's rows), new `release.yml`, `scripts/release-check.py`.
- **Steps:** per Approach H; after merge, `workflow_dispatch` runs of `nightly.yml` and of `release.yml` (dry run), quoted.
- **Local validation:** `release-check.py --self-test` with canned CHANGELOG, Cargo.toml and USER_GUIDE text. It must fail on a mismatched tag, a missing dated heading, and a path dependency with a version.
- **CI:** everything in Approach H. Also (REL-b1a's request, lead note L42): the release workflow's Windows job runs `cargo test -p openstation-app --release --test windows_imports` on the program it ships, so the shipped program's imports are the ones REL-b1a checks.
- **Docs:** testing.md (where coverage and fuzz run), quality.md (how the bench gate runs, pointing to M1-a5), progress.

### REL-b4 - Versioning (S) - builds the app
- **Depends on:** the new crates existing (M4-c1 `controller-api`, M8-3c1 `netguard`, M1-a2a `fuzzkit`, `codec` if approved) so every stale version key goes at once (F22).
- **Files:** every `Cargo.toml` with a path-dependency version, `src/version.rs` (`version_line()`; re-exported by `diag` later), `src/main.rs`, the About window, `scripts/openstation.ps1` and `openstation.sh` (`OPENSTATION_COMMIT` in `pack`/`installer` only; F18 both), new `docs/RELEASING.md`, `docs/USER_GUIDE.md` (a version line at the top), `scripts/release-check.py` (`--no-tag` and `--self-test` modes; REL-b3 adds `--tag`).
- **Tests:** `version_line_includes_commit_when_set` and `version_line_says_dev_when_unset` (a format function taking `Option<&str>`), plus the release-check self-test.
- **CI:** the unit tests in `check` on the three systems; `release-check.py --no-tag` and `--self-test` in `check` on ubuntu once REL-b3 adds the step (REL-b4 may add the step itself if it lands first).
- The bump to 0.1.0 itself happens at release time (RELEASING.md), not in this package.
- **Docs:** decisions.md (versioning policy), CHANGELOG.

### REL-b5 - First publication and first CI run (S + the user) - no build
- **Depends on:** the user's go (N1: remote exists, one clean commit decided). Recommended before wave 1, since every CI check in the plan waits for it.
- **Steps:** per Approach J. Report the scan counts, the one-commit identity check, the pushed commit id, and each job's result with links.
- **Docs:** progress (CI results; [UNVERIFIED] items that turned verified), roadmap boxes ticked only with the run's output, the CLAUDE.md status line.

## What runs in CI (N3)

| Check | Where | Systems | Package |
|---|---|---|---|
| Unit and integration tests of this brief (diag, crash hook, first run, malformed inputs, error texts, scenario map, keys, osconsole, version line) | `ci.yml` `check` | ubuntu, windows, macos | REL-a1 … a8, REL-b1a, REL-b4 |
| The same suite in release mode | `nightly.yml` `full` | ubuntu, windows, macos | REL-b3 |
| `--smoke` with a screenshot artifact | `ci.yml` `e2e-smoke` | ubuntu (xvfb), windows, macos | existing; REL-b3 adds the shot |
| `notices.py --self-test`, `release-check.py --self-test` and `--no-tag` | `ci.yml` `check` (one step) | ubuntu | REL-b1b, REL-b4, REL-b3 |
| Line coverage ≥ 85 % for rapid-core, kine, virtual-controller, backup | `ci.yml` `coverage` | ubuntu | REL-b3 (job), REL-a6 (reaching it) |
| Parse benchmark gate and 100 ms budget | `ci.yml` `bench` | ubuntu | M1-a5 |
| Stable fuzz examples, 60 s each (`rapid_fuzz`, `import_fuzz`, `backup_fuzz`) | `nightly.yml` `stable-fuzz` | ubuntu, windows | M1-a3, REL-a3c |
| cargo-fuzz targets (rapid-core, station-model, backup), 60 s each | `nightly.yml` `fuzz` | ubuntu | M1-a3, REL-a3c (if libfuzzer-sys is approved) |
| Windows installer build, install/smoke/`--version`/MCP pipes/uninstall | `release.yml` `windows` | windows | REL-b1a, REL-b1b, REL-b3 |
| dmg, AppImage and deb build with `--version` (AppImage `--smoke` under xvfb) | `release.yml` `macos`, `linux` | macos (arm64), ubuntu | REL-b2, REL-b3 |
| Tag equals version, dated CHANGELOG section, draft release | `release.yml` `verify`, `publish` | ubuntu | REL-b3 |

Not in CI: the cross-target clippy before pushing (D9; development PC), the coverage script (`coverage.ps1`, development PC), the makensis run on the development PC, and the fresh-user trial (a person).

## Risks and what stays [UNVERIFIED]

- The fresh-user 30-minute trial needs a CI-built installer from a tagged run and a person. Until then release box 1 stays open, with what was built recorded.
- Every workflow job is [UNVERIFIED] until its first run is quoted with the run URL (the nightly and release workflows through `workflow_dispatch` right after merge).
- The NSIS installer builds on the development PC only after makensis is allowed to run; the release workflow builds it either way.
- The licence check blocks the release until Question 12 is answered, because four runtime crates are outside the allowed list today.
- REL-a3a may find many panics in STEP/SAT code (dense indexing). Fixing them can exceed M; counts are reported honestly and the fixes split into their own package.
- Coverage may be far below 85 % in kine or virtual-controller. The gate is then a CI failure until it is met, and it is never lowered without the user (CLAUDE.md "Never: skip or weaken an acceptance criterion").
- A GUI-subsystem release exe changes how terminal users see output. If `AttachConsole` misbehaves, the fallback is a second small console binary `openstation-cli` (a decision for the user then).
- Third-party notices: a crate whose licence file is missing from the registry copy cannot be reproduced. `notices.py` lists it and the release waits.
- `tobj` and `gltf` may abort on hostile sizes; pre-checks in our code are the mitigation.
- Stack overflow and allocation failure abort without a crash report (Approach B).
- Logging could leak a path or a secret that redaction misses. The planted-secret test (M8-3c3, extended by REL-a1) scans the log files and the bundle.
- The scenario audit (REL-a8a) may find many owed scenarios; REL-a8b's batches are then sized from the list, and the charter box waits for `OWED` to be empty.
- The error-text test (REL-a4b) is heuristic: it catches debug artefacts and empty or bare texts, not every unhelpful sentence; the one review by eye covers the rest.

## Questions for the user

1. **Logging: the `log` facade with our own logger instead of `tracing`?** (D17, pending.) conventions.md names `tracing`. `log` is already compiled in through eframe and wgpu, so their warnings land in our log, and the logger is about 150 lines; `tracing` would need a subscriber of our own and would miss those warnings. Recommendation: yes, `log`; record an ADR and update conventions.md.
2. **Windows installer: NSIS (per-user `.exe`, no admin) rather than an MSI with WiX?** WiX needs a .NET SDK, is MS-RL, and since v6 asks a fee for revenue-generating use of its binaries. NSIS is zlib-licensed, but its LZMA module is CPL 1.0 with a linking exception, and that module ends up in the installer when LZMA compression is used. Recommendation: NSIS with LZMA (smaller download); say if you prefer zlib compression to keep CPL code out of the installer.
3. **Unsigned installers for the first release** (Windows SmartScreen warning, macOS Open Anyway)? Signing needs a paid certificate (Windows) and an Apple Developer account (notarization). Recommendation: unsigned 0.1.0; the README explains the warnings; revisit if users are blocked.
4. **The dev-only crate `crates/fuzzkit`** (D12; created by M1-a2a) is the plan's generic fuzz engine (lead note L1), and this brief uses it for the malformed-input tests of station-model, backup, mcp, ai-core and the app. The crate itself is asked about once, in m1-toolchain's Question 5; nothing extra is asked here beyond adding it as a dev-dependency of those five crates (no dependencies, `publish = false`, never shipped).
5. **cargo-fuzz targets for station-model and backup in nightly CI.** They need libfuzzer-sys (`(MIT OR Apache-2.0) AND NCSA`, CI-only, separate workspaces, never shipped); the same question as M1's (D12, pending). Recommendation: allow it for CI-only fuzz crates, logged in decisions.md.
6. **Benchmark gate:** criterion base-versus-head in one job (built by M1-a5, no new dependency), or add Gungraun instruction counts on Linux (steadier, a new dev-dependency)? Recommendation: criterion A/B now; Gungraun only if the gate proves flaky.
7. **First version number 0.1.0** for the first public draft release (SemVer 0.y.z = initial development)? Recommendation: yes.
8. **Names for the packages:** the copyright holder is decided ("The OpenStation Authors", N2). Still open: the publisher shown in Add/Remove Programs (proposed: the same "The OpenStation Authors"), the macOS bundle identifier (for example a reverse-DNS id under the GitHub account) and the Debian maintainer line. Recommendation: the GitHub account name and its no-reply address for the last two, so no private e-mail appears.
9. **Release builds without a console window on Windows** (GUI subsystem, attaching to the parent's console when started from a terminal, so `--version`, `--script`, `--serve` and `--mcp` still work)? Recommendation: yes.
10. **macOS: Apple Silicon only, or also Intel?** GitHub's default macOS runner is arm64; Intel needs `macos-15-intel` and a second dmg (or a universal binary). Recommendation: arm64 only for 0.1.0.
11. **The icon:** a simple generated mark (drawn by code, committed as PNG/ICO), or will you supply artwork? Recommendation: generated now, replaceable later.
12. **Licence exceptions for egui's text stack (2nd pass).** The app already ships four crates whose licences are outside MIT / Apache-2.0 / BSD / ISC / Zlib, all through eframe/egui (ADR-005):
    - `epaint_default_fonts` - fonts under OFL-1.1 and the Ubuntu Font Licence 1.0. OFL allows bundling "with any software" provided "each copy contains the above copyright notice and this license";
    - `yoke`, `zerofrom` and `unicode-properties` - Unicode License V3, which needs its notice "with all copies" or "in associated Documentation".

    Approve these three licences (OFL-1.1, Ubuntu-font-1.0, Unicode-3.0) as exceptions, with their texts in THIRD-PARTY-NOTICES.txt? Recommendation: yes, recorded as an ADR. The alternative is replacing egui's fonts and text shaping, which is not realistic.
13. **When to publish (N1):** the first publication (REL-b5) is what makes CI available to every package. May it happen before the plan's first wave, after the privacy scan? Recommendation: yes.

## Reconciliation notes

- D30 / C13: scenario ids changed to SC-M0-02 (first run, `sc_m0_02_…`, `e2e/scenarios/SC-M0-02-first-run-sample-to-simulation.md`) and SC-M0-03 (diagnostics and crash report, `sc_m0_03_…`, `e2e/scenarios/SC-M0-03-diagnostics-and-crash-report.md`); the coordination note about xplat rewritten.
- D17: the `log` design is written as pending the user's OK, with a short fallback paragraph for `tracing`.
- D16 / C24 / S13: `diag::redact` calls `Redactor::scrub` first and uses the one `api::SECRET_KEYS` list (no second list); tests use `AiSettings::with_store`; REL-a1 extends `secret_leaks.rs` so the planted-secret test covers the log files and the bundle.
- D15 / C23 / S17: every new command sets `kind: CmdKind` (Read, File, Setting, Edit); see L2 below.
- D6 / C22: the log-folder opener (`log.folder`, a new command for the existing menu item) goes through netguard and is listed in `network_sites.rs`; the bundle reports the assistant switch and netguard counts; see L8 below for the purpose.
- D12 / C12 / S9: REL-a3 builds on M1-a2a's `fuzzkit` modules (adds the truncation and hostile-number generators); cargo-fuzz workspaces pending the licence OK, CI-only, in REL-a3c extending M1-a3's `nightly.yml`; see L1 below.
- L1 (lead, 2026-12-23): the generic fuzz engine is `crates/fuzzkit` (`rng`, `bytes`, `ddmin`, `guard::run_guarded`, `pool`, `crash`, `cli`), never `rapid-core/tests/fuzz/`; the fuzzkit-declined fallback paragraph in Approach C was removed; REL-a3a, REL-a3b and REL-a3c each depend on M1-a2a; What exists, REL-b3's Depends/Files and Question 4 now say that M1-a3 creates `nightly.yml`, M1-a5 adds `bench` to `ci.yml`, and REL-b3 extends both files without recreating them.
- L2 (lead, 2026-12-23): ENG-1's `pub enum CmdKind { Read, Edit, Setting, File, Controller }` and `kind: CmdKind` on `api::Spec` are used by name; every interim name-list paragraph and `agent.rs` interim edit was removed (Approach A and D tables, What exists, REL-a1/REL-a5 Files and tests, REL-a4b's per-kind table); REL-a1 and REL-a5 depend on ENG-1; new tests `diagnostics_commands_have_their_kinds` (extended by REL-a2) and `sample_commands_have_their_kinds`; `sample.open` still joins `agent::destructive`, a hint ENG-1 does not derive.
- L8 (lead, 2026-12-23): `diag::open_folder` calls `netguard::check(netguard::Purpose::Spawn, netguard::Reach::Spawn { program })`, matching m8-s6-everywhere's site-table row for REL-a1; the assumption about the purpose's name was removed.
- L9 / L10 (lead, 2026-12-23): REL-a1's Depends states the secrets order (M8-3c3 before M8-3c1); REL-a3b's tests use `with_store` / `keys_in_memory()` and leave the opt-in `OPENSTATION_TEST_CREDENTIALS=1` real-store tests to the secret-store packages; the bundle's no-key-store test uses a counting store around `MemoryStore::default()`, matching M8-3c3's `with_store(Option<PathBuf>, Arc<dyn SecretStore>)`.
- D28 / C17: `sample.open`, `welcome`, `diagnostics*`, `log.*`, `crash.*` stated as owned here; Stop runs `sim.stop` (added by REL-a7 only if absent); M8-ev2's `open sample=true` dropped.
- D20: the first-run E2E and the window go through `program::run_station`.
- D19: the embedded sample carries M4-d1's allocated `.ostation` version; no format change here.
- D8: the deb's Depends gains `curl` and `libsecret-tools` under D8, dropped under its fallback.
- D9: every package runs the cross-target clippy before pushing.
- U9: new packages REL-a8a (audit and `scenario_map.rs` enforcement test) and REL-a8b (the missing scenarios in batches); new Approach K.
- U10: REL-a4 split; REL-a4b audits engine command errors, background-task failures and window error paths with three named tests.
- S12: the welcome card, focus ring and keyboard-only path are tested through `ui::testkit::Headless`, screenshots only as fallback.
- S15: `utc_text` uses `ai_core::timefmt` instead of copying `month_of`.
- N1 / N3: "until a remote exists" wording removed; CI named per check in a new table; REL-b5 rewritten for the existing remote and the decided one-commit publication, recommended first; the release workflow's Windows job now runs the install check.
- N2: LICENSE files exist with "The OpenStation Authors"; REL-b1b only ships them; Question 8 narrowed.
- F18: the `installer` command and `OPENSTATION_COMMIT` go into both launchers.
- F10: REL-a4a locks `settings.rs` only after REL-a5.
- F22: REL-b4 runs after the new crates exist; a CI step keeps new path-dependency versions out.
- F4 / F5 / F6 / F19 / F20: structural files named as serial in the common package rules.
- Critic weakest-brief item and size rule: REL-a3 split into a3a/a3b/a3c, REL-a4 into a4a/a4b, REL-a6 into a6a … a6d, REL-b1 into b1a/b1b; each package states whether it builds the app.
- Waves: package placement restated from the critic's list, REL-b5 moved first because of N1.
- M1 brief alignment: the `bench` job (M1-a5) and `nightly.yml` (M1-a3) are created by M1 in this brief's shape; REL-b3 only extends them (confirmed by L1).
- Public repository rules (N1): development-PC details reduced to the allowed phrase, the owner's organisation and the private repository note removed, the privacy scan worded generically and extended to absolute paths and quoted chat.
