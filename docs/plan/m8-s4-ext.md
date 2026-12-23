# M8 stage 4: Python extensions - brief

**Packages:** M8-4a, M8-4b, M8-4c (split below into M8-4a1, M8-4a2-1, M8-4a2-2, M8-4a3, M8-4a4, M8-4b1-1, M8-4b1-2, M8-4b2, M8-4b3, M8-4c1, M8-4c2; where another brief says "M8-4a2" it means M8-4a2-1 and M8-4a2-2 together, "M8-4b1" means M8-4b1-1 and M8-4b1-2) - **Closes:** the stage 4 boxes in `docs/milestones/m8-ai.md`: "**Setup.** The Developer section is switched on in Preferences. The managed Python installs on first use, and offline from the transfer archive."; "**Contributions.** One Python extension adds: a command, callable from the command line, scripts, MCP and the assistant; a ribbon button; a menu item; a panel, including picking in 3D; an event handler. It hot-reloads on save. A crash shows the traceback and leaves OpenStation running; Cancel stops a hang."; "**Undo and trying.** A run is one undo step. In Ask mode it runs on a copy, and Keep/Undo shows what changed."; "**SDK.** Every engine command is callable from Python with editor stubs. The SDK has its own tests."; "**Assistant authoring.** The assistant writes, checks and tests an extension, then installs it after approval. Export and import work as one file." - **Researched:** 2026-12-23

**Checked by a second pass 2026-12-23:** 27 facts confirmed, 2 corrected (15: the "previously installed" sentence belongs to `uv tool run`; 13: an unclosed block is ignored, not an error), 0 moved to unverified; 3 former assumptions are now sourced facts (script environments live in the cache, `uv python find` prints the path, ruff's exit codes), 7 facts added (30-36). Design changes made by the second pass: one job object per extension process (not one per OpenStation), the extension is started with the base interpreter plus its environment's site-packages (no venv redirector, no relocation break), uv is told to use the system certificates and never the registry, tool-name collisions are refused, `Next::Extension` is specified exactly, the preview of an `x.*` run keeps its copy, Plan mode exists for extension runs, compile checks write no `.pyc`, extensions cannot call `undo`/`redo`/`apply`, "installs on first use" has a defined trigger. Code references corrected: `frame_at` is ui/align.rs:718, `snap_hit` is `AppState::snap_hit` (state.rs:673), the work object / part / module menus are free functions with parameters, every place that matches `agent::Next` is listed.

**Reconciled with the plan 2026-12-23:** OpenStation itself fetches the pinned uv and uses the network only on Install/Update/library approval (D7), every spawn and download goes through `netguard` (D6), the job object is the shared `procjob.rs` (D13), events come from M8-5b2's `events.rs` (D14), extension access derives from the `Spec` kind (D15), the milestone's debugger line is a step of M8-4c2 (U5), scenario ids SC-M8-20..22 are final (D30), the two largest packages are split, and the brief states which checks run in CI on which system (N1, N3).

Read with: `docs/milestones/m8-ai.md` sections 4, 6, 7 and the stage 4 acceptance; `docs/decisions.md` lines 3145-3202 (ADR-013) and 3204-3240 (stage 1: tool layer, copies, always-ask list); `docs/plan/m8-s6-everywhere.md` section 1 (netguard) and section 4 "Environment of every launcher run" (`procjob.rs`); `docs/plan/m8-s5-extras.md` "Hooks (M8-5b2)" (`events.rs`) and "One read-only rule" (`agent::is_reading`); `docs/testing.md` before writing tests; `docs/conventions.md` for `unsafe` (the job object is FFI).

## What exists

Engine (`crates/openstation-app/src/api.rs`, `api/commands.rs`):
- `Call {name, args: Vec<(String,String)>}` with `new`, `with`, `get`, `parse`, `to_text`, `masked` (api.rs:38-146). `Call::parse` takes any first word without `=` as the name, so `x.grid-tools.make-grid` parses today (api.rs:89-105). `Kind` enum of argument kinds; `Choice` holds `&'static [&'static str]` (api.rs:337-363). `Param {key, kind, required, help}` all `&'static` (api.rs:385-395). `Spec {name, summary, params, edits, run: Handler}` (api.rs:421-431). `Ctx {app: &mut AppAutomation, settings: Option<&mut Settings>}` (api.rs:328-333). `Outcome {message, rows, reloaded}`; `reloaded` makes the window call `reset_after_load` (api.rs:305-313, ui/console.rs:131-134, ui.rs:914-926).
- The command table is one static slice, 99 specs: `commands::SPECS` (commands.rs:34). `api::specs()` returns it and `api::find(name)` searches it ignoring case (api.rs:545-553). `api::run` refuses unknown names (with "did you mean"), unknown keys and missing required values, then calls the handler (api.rs:560-604). `run_script` (api.rs:612-620), `help(name)` and `complete(line)` read only the static table (api.rs:624-695). Test `every_command_is_documented_and_unique` enforces names of lowercase letters, `.` and `-` only (no digits) (api.rs:723-742).
- Nothing in the engine can hold a command defined at run time. `ui/console.rs:204` and `ui/tasks.rs:83` call `api::find` directly.

Tool layer (`crates/openstation-app/src/agent.rs`, `agent/changes.rs`):
- `tool_name(command)` turns `.` and `-` into `_` (agent.rs:60-62), so two different command names can map to one tool name (`x.grid-tools.make-grid` and `x.grid.tools-make-grid` both give `x_grid_tools_make_grid`). `hidden()` keeps `mcp.*` and `ai.*` from AI clients (agent.rs:66-68); `always_asks()` is a fixed `match` of file commands (agent.rs:73-85); `spec_of(tool)` and `tools()` read `api::specs()` (agent.rs:95-99, 225-233) and return `&'static Spec`; `to_call(spec, args)` (agent.rs:252-274); `param_schema` maps `Kind` to JSON Schema (agent.rs:133-146).
- `call()` (agent.rs:336-428): missing required values become questions; `always_asks` goes to `file_command`; reads return `Next::Run`; edits are tried on a copy with `try_on_copy` (agent.rs:618-630: `AppAutomation::new(app.state.scratch())`, copies `clip`, `templates`, `previews`, runs with `settings: None`, then `before.diff(&Snapshot::take(&copy.state))` gives `Changes {rows, poses}`), then `decide` (agent.rs:431-516): Plan replies with the rows, Auto returns `Next::Run`, Ask returns `Next::Approve` with a window, an `approve` question through the client, or a stored preview for `apply`.
- `store_preview` keeps `Preview {id, call, fingerprint, rows}` for `apply`, at most 32 (agent.rs:592-612).
- `Next` is matched in four places today, all of which must handle a new variant: `ui/aiwin.rs:205-228` (window: MCP clients and the assistant), `mcpserve.rs:50-71` (headless MCP `Headless::call_tool`, which also calls the static `agent::tools()` at mcpserve.rs:41-43), `mcpserve.rs:918-921`, `assistant/session.rs:672-685` (`run_tool_headless`). Packages landing before this stage (M8-5b1 subagents, M6-c1 session routing) may add more: grep `Next::` when coding.

State, copies and undo:
- `AppAutomation {state, last_sim, clip, templates, previews}` (hook.rs:31-46). `AppState::scratch()` clones station, selection, robot, program, cell (backup), journal, rapid, measures, and keeps `uid`, `saved_generation`, `target_seq`; caches start empty (state.rs:166-192).
- `Journal` (journal.rs): `record` drops the station redo entries but keeps `CellRedo` ones (`redo.retain(|e| e.step == Step::CellRedo)`, line 129); `join_last(n, label)` turns the last n station steps into one `Step::Batch` but gives up when any is `CellUndo`/`CellRedo` (lines 147-165); `undo_len()` (193); `sync_cell` compares the backup's `undo_depth`/`redo_depth` with the count of top-level `CellUndo`/`CellRedo` entries and pushes or drops top-level entries (206-240); `drop_last` removes the last n top-level entries equal to a step (256-265); `apply_step(Step::Batch)` applies all or nothing and returns the reversed inverses (377-393); `AppState::undo`/`redo` sync before and after (410-460). `generation()` changes with every change (187-189).
- The backup joins its own edits: `ImportedCell::history_len`, `join_edits_since(from)`, `discard_edits_since(from)` (imported.rs:2888-2902; history has no size cap), used for many-routine paste (commands.rs:2710-2727) and plate programs (process.rs:924-928, 974-976). `ImportedCell::revision()` (imported.rs:1376), `undo_depth`/`redo_depth` (imported.rs:2773-2781).

Background work (`jobs.rs`, `ui/tasks.rs`):
- `jobs::Progress` with phase, done/total, `cancel()`/`cancelled()` (jobs.rs:9-72).
- `OpenStationApp::spawn_task(label, edits_backup, work)`; the work returns a `Finish` closure run on the window thread (tasks.rs:91-108); `poll_tasks` (111-131). `run_call_maybe_background` runs backup edits on a copy of the cell only and swaps it in when `cell.revision()` is unchanged, else "stale" (tasks.rs:136-226); `in_background(name)` uses `api::find` and the `ON_THE_WINDOW` list (62-87). `Tasks::backup_busy()` makes other backup edits wait (43-49). The status bar shows tasks with Cancel (229-254).
- The window uploads meshes incrementally: `sent_meshes` counts the meshes the renderer holds and new mesh ids are sent each frame (ui.rs:2193-2211); `reset_after_load` clears the simulation, camera fit and meshes (ui.rs:914-926).

JSON-RPC: `mcp::rpc` parses one message into `Incoming::{Request, Notification, Response}` and builds `result`, `error`, `request`, `notification` (crates/mcp/src/rpc.rs:9-119); `mcp::code` holds the standard error codes (mcp/lib.rs:50-69). `mcp::stdio` shows newline-delimited framing with `MAX_MESSAGE = 32 MiB` (stdio.rs:20, 72-77). It is server-shaped; the extension side needs a client-shaped loop, but `rpc` fits as is.

Window pieces:
- Ribbon: `RibbonTab` is a fixed enum of 7 tabs with `ALL: [Self; 7]` (ribbon.rs:20-60); buttons are painted `Icon`s (icons.rs:11) through `big`/`small` (ribbon.rs:96, 135) inside `group(ui, caption, ...)` (ribbon.rs:233); actions are an `Act` enum (ribbon.rs:64).
- Right-click menus (objmenu.rs): `path_menu(ui, &PathMenu<'_>)` (73, 145), `move_menu(ui, &MoveMenu<'_>)` (314, 330), `target_menu(ui, &TargetMenu)` (414, 430; no lifetime), and free functions with parameters `wobj_menu(ui, key, station, name)` (566), `part_menu(ui, keys, names, id)` (615), `module_menu(ui, index, file)` (664). All return `Option<MenuAct>`; `MenuAct::Call(Call)` exists (22-24); `run_menu` runs it (918-921).
- Dock: `DockPanel` fixed enum of 9 sections with `ALL: [Self; 9]` (dock.rs:12-45).
- 3D clicks go through a chain in `ui.rs:1587-1601`: `plate_click`, `align_click`, `measure_click`, `place_click`, edges, then the tool. Picking helpers: `frame_at(pixel, vp) -> Option<FrameChoice>` (ui/align.rs:718), `AppState::hit_at(pixel, size) -> Option<SceneHit>` (state.rs:636), `AppState::snap_hit(&mut self, &SceneHit) -> Option<Snap>` (state.rs:673), `faces::face_frame(station, id, Side)` (faces.rs:188) and `faces::faces` (faces.rs:228); `Side` names are `top`, `bottom`, `+x`, `-x`, `+y`, `-y`, `center`, `largest` (faces.rs:22-78).
- Cards and question forms for AI clients: `ui/aiwin.rs` (`mcp_cards`, aiwin.rs:346); the assistant panel `ui/assistant.rs`.

Settings: `Settings` struct with `api_server`, `mcp_server`, `ai_mode` (settings.rs:258-295); the store is `settings.txt` next to `recent::default_store()` (settings.rs:327-329), which is `%APPDATA%\OpenStation` on Windows, `~/Library/Application Support/OpenStation` on macOS (recent.rs:27-40). There is no local (non-roaming) data folder helper yet.

HTTP: `ai_core::http::{HttpRequest {method, url, headers, body}, Transport::send(&req, sink: &mut dyn FnMut(&[u8]) -> bool, cancel: &AtomicBool)}` streams any method's body in chunks (ai-core/src/http.rs:15-24, 108-120); `system()` is WinHTTP on Windows and `Unsupported` elsewhere today (http.rs:1-9, 197). The WinHTTP session uses the automatic proxy and sets no redirect option (winhttp.rs:60-120), so WinHTTP's defaults apply (fact 25). The cancel flag is an `AtomicBool`, so the runtime installer passes a flag it sets from `Progress::cancelled()`.

Hashes and archives: `backup::sha256::{digest, hex_digest}` (backup/src/sha256.rs:30, 61); `TarArchive::parse(bytes)` (backup/src/tar.rs:144) and `backup::tar::build(members)` (tar.rs:395) for plain tar. There is no inflate (only a test-only one in shot.rs) and no zip reader.

Launcher: `scripts/openstation.ps1` pins tool versions with SHA-256 (`$XwinVersion`, `$XwinTarSha256`, lines 29-31), downloads with `Save-Download` (214) and checks with `Test-Sha256` (228), unpacks with `%SystemRoot%\System32\tar.exe` (787-789), and writes `dist\OpenStation-transfer.zip` in `Invoke-Pack` (1087-1196) with .NET `ZipFile`, the exe at `OpenStation/bin/windows-x64/` (1167); TRANSFER.md text in `Get-TransferNotes` (1041-1074). `pack --offline-sources` adds `vendor/` (86).

Dependencies: `openstation-app` already depends on `ai-core`, `mcp`, `backup`, `serde_json`; windows-sys 0.61.2 (Cargo.lock:4067) with features `Win32_Foundation`, `Win32_System_DataExchange`, `Win32_System_Memory`, `Win32_System_Ole` (crates/openstation-app/Cargo.toml:43). Test precedent for opt-in network: `OPENSTATION_TEST_NETWORK=1` (ai-core/tests/winhttp_local.rs:159-164).

CI: `.github/workflows/ci.yml` runs `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build` and `cargo test --workspace --locked` on `ubuntu-latest`, `windows-latest` and `macos-latest`, plus a `--smoke` run on each (N1, N3). It sets up no Python today.

Landed by earlier waves before this stage starts (not in the code today; this brief builds on their designs): `netguard` with `Purpose`, `Reach`, `Policy.extensions`, `check`, `permit_once`, `attempts` and the source scan `tests/network_sites.rs` (M8-3c1, wave 9; D6); the macOS/Linux HTTPS transport through the system `curl` (REL-c2, wave 10; D8, pending the user's OK); `AppAutomation::trial_copy()` (M2-a3, wave 3); `events.rs` with `EventKind` and `agent::is_reading` (M8-5b2, wave 15, before M8-4a2-1); the `dev.*` hiding rule (M8-6a1, wave 14); `api::Spec`'s command kind (D15) if its owner has landed it, else the interim rule below.

Nothing of stage 4 exists: no `ext` module, no `sdk/` folder, no Developer setting, ribbon tab or dock section, no `ext.*`/`dev.enable` commands, no job-object module. ADR-013 and the milestone (section 9) say the launcher downloads uv "like the build tools"; D7 settles that OpenStation itself does it, and M8-4a1 records the ADR-013 amendment.

The development PC is Windows, with no C compiler and no admin rights. A common Windows setup reaches Python through the Microsoft Store `python` alias; M8-4a2-1's first step tries that setup.

## What is missing

Against milestone sections 4, 6, 7 and the stage 4 boxes:
- Managed runtime: getting `uv`, installing a private CPython into an OpenStation folder, finding an interpreter (managed, Preferences path, `OPENSTATION_PYTHON`), per-extension environments from the inline block, offline use from the transfer archive, `ext.python`; the "first use" trigger.
- The extension process: start, handshake reporting contributions, the run loop with callbacks (`station.call`, reads, `ui.ask`, progress, log), cancel with a kill after a grace time, crash with traceback, restart, one Windows job object per extension, hot reload by polling modification times.
- Engine: commands defined at run time (`x.<extension>.<name>`) seen by `run`, `run_script`, `help`, completion, the console, tasks, the tool layer (MCP in the window and headless, the assistant).
- SDK `sdk/python/openstation` (standard library only): decorators, `station` reads, `station.run`, typed calls for every engine command generated from the specs, `.pyi` stubs and `py.typed`, its own tests.
- Contributions in the window: ribbon buttons in a named tab and group, right-click items per kind, panels with fields (number with arithmetic, text, choice, check, pick in 3D, table, button), event handlers; a Developer ribbon tab; an Extensions dock section.
- Runs: one undo step across station and backup edits; Plan/Ask/Auto for runs, Ask on a copy with a Keep / Undo card listing what changed with 3D highlights; access declared (read, or read and edit) and enforced at the API; the trust text.
- Authoring by the assistant: write a draft, compile-check, lint with ruff through uv, test on a copy, show code and access, install after approval; `.osext` export/import; logs; Open in editor; a debugger can attach (milestone section 4, U5).
- Preferences > Developer; `ext.list|new|install|uninstall|enable|disable|run|reload|export|import`, `dev.enable`, plus the helpers this design needs (`ext.python`, `ext.check`, `ext.test`, `ext.open`, `ext.log`, `ext.mode`, `ext.guide`, `ext.stubs`, `ext.debug`).
- E2E scenarios and docs.

## Facts

1. uv's standalone binaries are published on GitHub Releases. - https://docs.astral.sh/uv/getting-started/installation/ - "uv release artifacts can be downloaded directly from GitHub Releases." "Each release page includes binaries for all supported platforms".
2. The current uv release is 0.14.0 ("Released on 2026-12-17"); asset names: `uv-x86_64-pc-windows-msvc.zip`, `uv-aarch64-apple-darwin.tar.gz`, `uv-x86_64-apple-darwin.tar.gz`, `uv-x86_64-unknown-linux-gnu.tar.gz`, `uv-x86_64-unknown-linux-musl.tar.gz`, each with a `<asset>.sha256` file. - https://github.com/astral-sh/uv/releases/latest (read 2026-12-23, twice). PyPI's `uv` project also reports 0.14.0 (https://pypi.org/pypi/uv/json).
3. Published SHA-256 values for 0.14.0, fetched 2026-12-23 from `https://github.com/astral-sh/uv/releases/download/0.14.0/<asset>.sha256` (each file is `<hex>  <asset>`): `uv-x86_64-pc-windows-msvc.zip` = `4599e5fcab7f4eb1c1524c2ead0a95f825971b5d32015cdc22477193b4b7e27f`; `uv-aarch64-apple-darwin.tar.gz` = `9f29a3f22aff771cb5695eb5e3f77e359177e6d09ea0278b0aa3928ec6b63fb1`; `uv-x86_64-apple-darwin.tar.gz` = `07fdb9ee2c47f75a690aa112499a47795d16f4d4c6003e1fb039d129a7f75f45`; `uv-x86_64-unknown-linux-gnu.tar.gz` = `5ef099434875a9c9178db4c6d058b829f9b0619aaf9258ee38dec848acc216b9`. The second pass downloaded the Windows zip (15 809 813 bytes), its SHA-256 matched, and `tar.exe -tvf` listed exactly `uv.exe` (33 031 472 bytes), `uvw.exe`, `uvx.exe` at the archive root.
4. uv is MIT or Apache-2.0. - https://github.com/astral-sh/uv (README, License) - "uv is licensed under either of ... Apache License, Version 2.0 ... MIT license ... at your option."
5. `uv python install` downloads CPython builds from python-build-standalone into a chosen folder. - https://docs.astral.sh/uv/reference/cli/ (`uv python install`) - "CPython distributions are downloaded from the Astral python-build-standalone project." "The available Python versions are bundled with each uv release." "--install-dir, -i ... The directory to store the Python installation in. If provided, UV_PYTHON_INSTALL_DIR will need to be set for subsequent operations for uv to discover the Python installation."
6. Installing can read the builds from a local folder. - same page, `--mirror` - "Set the URL to use as the source for downloading Python installations. The provided URL will replace https://github.com/astral-sh/python-build-standalone/releases/download in, e.g., .../20240713/cpython-3.12.4%2B20240713-aarch64-apple-darwin-install_only.tar.gz. Distributions can be read from a local directory by using the file:// URL scheme."
7. `uv python install` can leave PATH and the registry alone. - same page - "--no-bin Do not install a Python executable into the bin directory. This can also be set with UV_PYTHON_INSTALL_BIN=0." "--no-registry Do not register the Python installation in the Windows registry. This can also be set with UV_PYTHON_INSTALL_REGISTRY=0."
8. Environment variables. - https://docs.astral.sh/uv/reference/environment/ - `UV_PYTHON_INSTALL_DIR`: "Specifies the directory for storing managed Python installations." `UV_CACHE_DIR`: "If set, uv will use this directory for caching instead of the default cache directory." `UV_OFFLINE`: "If set, uv will disable network access." `UV_TOOL_DIR`: "Specifies the directory where uv stores managed tools." `UV_TOOL_BIN_DIR`: "Specifies the "bin" directory for installing tool executables." `UV_NO_CONFIG`: "uv will not read any configuration files from the current directory, parent directories, or user configuration directories." `UV_MANAGED_PYTHON`: "Require use of uv-managed Python versions." `UV_NO_PROGRESS`: "Disables all progress output."
9. Offline mode uses only local data. - https://docs.astral.sh/uv/reference/cli/ (`--offline`) - "Disable network access [env: UV_OFFLINE=]" "When disabled, uv will only use locally cached data and locally available files."
10. A script with inline metadata runs in its own environment. - https://docs.astral.sh/uv/reference/cli/ (`uv run`) - "If the script contains inline dependency metadata, it will be installed into an isolated, ephemeral environment."
11. A script's environment can be built and found without running the script, and `uv python find` prints the interpreter path. - same page - `uv sync`: "--script script Sync the environment for a Python script, rather than the current project. If provided, uv will sync the dependencies based on the script's inline metadata table, in adherence with PEP 723." `uv python find`: "Search for a Python installation. Displays the path to the Python executable." and "--script script Find the environment for a Python script, rather than the current project". `uv sync --python`: "The Python interpreter to use for the project environment."
12. A folder project gets a `.venv`. - same page, `uv sync` - "If the project virtual environment (.venv) does not exist, it will be created."
13. Inline block format (PEP 723 as specified). - https://packaging.python.org/en/latest/specifications/inline-script-metadata/ - regex `(?m)^# /// (?P<type>[a-zA-Z0-9-]+)$\s(?P<content>(^#(| .*)$\s)+)^# ///$`; "Every line between these two lines (`# /// TYPE` and `# ///`) MUST be a comment starting with `#`." "If there are characters after the `#` then the first character MUST be a space." "When there are multiple comment blocks of the same `TYPE` defined, tools MUST produce an error." "Block MUST end with the line `# ///`." Unclosed blocks must be ignored (per the spec page; corrected by the second pass: the first pass treated a missing `# ///` as an error). The `script` type "MAY include the top-level fields `dependencies` and `requires-python`," and may include a `[tool]` table.
14. uv's guide example and rule. - https://docs.astral.sh/uv/guides/scripts/ (also `docs/guides/scripts.md` at tag 0.14.0) - block `# /// script` / `# dependencies = [` / `#   "requests<3",` / `#   "rich",` / `# ]` / `# ///`; "The `dependencies` field must be provided even if empty." The same guide shows a `[tool.uv]` table inside the block (`exclude-newer = "2023-10-16T00:00:00Z"`), so other tables carry values OpenStation's subset reader must skip, not parse.
15. `uv tool install` puts tools in the tools folder; `uv tool run` takes an exact version and prefers the installed tool. - https://docs.astral.sh/uv/reference/cli/ - `uv tool install`: "Packages are installed into an isolated virtual environment in the uv tools directory." `uv tool run`: "The name of the command can include an exact version in the format <package>@<version>" and "If the tool was previously installed, i.e., via uv tool install, the installed version will be used unless a version is requested or the --isolated flag is used." (Corrected: the first pass attributed the last sentence to `uv tool install`. Consequence: lint with `uv tool run ruff ...` WITHOUT `@version`, otherwise uv may want the network.) Pinned install syntax: https://docs.astral.sh/uv/concepts/tools/ (`docs/concepts/tools.md` at 0.14.0, lines 82 and 114) shows both `uv tool install ruff==0.5.0` and `uv tool install ruff@0.6.0`.
16. Concurrent uv commands are safe; the cache must not be edited by hand. - https://docs.astral.sh/uv/concepts/cache/ - "It's safe to run multiple uv commands concurrently, even against the same virtual environment." "it's _never_ safe to modify the cache directly".
17. ruff: latest 0.17.8 (uploaded 2026-12-17), licence MIT; the Windows wheel is `ruff-0.17.8-py3-none-win_amd64.whl`. - https://pypi.org/pypi/ruff/json - `license_expression` "MIT". Machine-readable output: https://docs.astral.sh/ruff/settings/ - output-format values include "`"json"` (machine-readable)". CLI flags: https://docs.astral.sh/ruff/configuration/ - "--no-cache Disable cache reads", "--isolated Ignore all configuration files".
18. python-build-standalone licensing and Windows floor. - https://gregoryszorc.com/docs/python-build-standalone/main/running.html - "Most licenses are fairly permissive." "Notable exceptions to this are GDBM and readline, which are both licensed under GPL Version 3." "We build CPython against libedit - as opposed to readline - to avoid this GPL dependency." "the archive contains copies of license texts." "CPython 3.14 and newer: Windows 10 or newer."
19. Windows ships `tar.exe`, which extracts `.zip`. - https://learn.microsoft.com/en-us/windows/tar/ - "**tar** is a command-line archiving tool that's included with Windows. It lets you create, list, and extract archive files — including `.tar`, `.tar.gz`, `.zip`, and `.7z`". Verified on the development PC on the real uv zip (fact 3).
20. Kill-on-close job objects. - https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_basic_limit_information - "JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE 0x00002000 Causes all processes associated with the job to terminate when the last handle to the job is closed. This limit requires use of a JOBOBJECT_EXTENDED_LIMIT_INFORMATION structure."
21. Children follow the job. - https://learn.microsoft.com/en-us/windows/win32/api/jobapi2/nf-jobapi2-assignprocesstojobobject - "By default, all child processes are associated with the immediate job and every job in the parent job chain." The process handle "must have the PROCESS_SET_QUOTA and PROCESS_TERMINATE access rights." "If the process is already associated with a job, the job specified by hJob must be empty or it must be in the hierarchy of nested jobs to which the process already belongs". "A process can be associated with more than one job starting in Windows 8".
22. windows-sys 0.61.2 (the locked version, in the local registry cache) declares `CreateJobObjectW` behind `Win32_Security`, `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` behind `Win32_System_Threading`, and `AssignProcessToJobObject`, `SetInformationJobObject`, `TerminateJobObject`, `JobObjectExtendedLimitInformation` (= 9), `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (= 8192) in `Win32::System::JobObjects` - `$CARGO_HOME/registry/src/index.crates.io-*/windows-sys-0.61.2/src/Windows/Win32/System/JobObjects/mod.rs` lines 1-15, 112-122, 421, 481 (re-read by the second pass).
23. No console window for a console child; breakaway needs permission. - https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags - "CREATE_NO_WINDOW 0x08000000 The process is a console application that is being run without a console window." "CREATE_BREAKAWAY_FROM_JOB ... If the calling process is associated with a job, the job must set the JOB_OBJECT_LIMIT_BREAKAWAY_OK limit." Rust: https://doc.rust-lang.org/std/os/windows/process/trait.CommandExt.html - `fn creation_flags(&mut self, flags: u32) -> &mut Command` "Sets the process creation flags to be passed to `CreateProcess`."
24. Pipes must be drained concurrently. - https://doc.rust-lang.org/std/process/struct.Stdio.html (`Stdio::piped`) - "Writing more than a pipe buffer's worth of input to stdin without also reading stdout and stderr at the same time may cause a deadlock."
25. WinHTTP follows HTTPS redirects by default (GitHub release downloads redirect). - https://learn.microsoft.com/en-us/windows/win32/winhttp/option-flags - WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP: "All redirects are followed, except those that originate from a secure (https) URL to an unsecure (http) URL. This is the default setting." WINHTTP_OPTION_MAX_HTTP_AUTOMATIC_REDIRECTS: "the default is 10".
26. Stubs and `py.typed`. - https://typing.python.org/en/latest/spec/distributing.html - "Package maintainers who wish to support type checking of their code MUST add a marker file named `py.typed`"; "it is preferred that the `*.pyi` stubs are alongside the corresponding `*.py` files". Resolution order starts with "Stubs or Python source manually put in the beginning of the path."
27. Editors find a folder package through `extraPaths`. - https://raw.githubusercontent.com/microsoft/pyright/main/docs/configuration.md - "By default, the file is called "pyrightconfig.json" and is located within the root directory of your project." `extraPaths`: "Additional search paths that will be used when searching for modules imported by files." `pythonVersion`: "Specifies the version of Python that will be used to execute the source code." "... any pyright settings in a VS Code settings.json will be ignored."
28. Python hard keywords (for argument names such as `from`). - https://docs.python.org/3/reference/lexical_analysis.html (3.15 docs) - "False await else import pass None break except in raise True class finally is return and continue for lambda try as def from nonlocal while assert del global not with async elif if or yield". Soft keywords `match`, `case`, `_`, `type`, `lazy` ("Changed in version 3.15: lazy is now a" soft keyword) are allowed as names.
29. Engine argument keys that are Python keywords today: `from` only (commands.rs:200, 550, 605); no key contains `-`, `.` or `:`; command names whose segment is a keyword: `import`; command names with `-`: `path.from-targets`; names that are both a command and a prefix: `select` / `select.clear`, `measure` / `measure.*`. - this repository (all 99 names listed by Grep).
30. Script environments live in the cache; moving the Python install breaks environments. - https://docs.astral.sh/uv/reference/storage/ (`docs/reference/storage.md` at tag 0.14.0) - "When running scripts with inline metadata, uv creates a dedicated virtual environment for each script in the cache directory." "Changing where Python is installed will not be automatically reflected in existing virtual environments; they will keep referring to the old location, and will need to be updated manually (e.g. by re-creating them)." "For optimal performance, the cache directory needs to be on the same filesystem as virtual environments."
31. uv-managed Pythons are portable; versions are frozen per uv release. - https://docs.astral.sh/uv/concepts/python-versions/ (`docs/concepts/python-versions.md` at 0.14.0) - "The uv Python distributions are self-contained, highly-portable, and performant." "The available Python versions are frozen for each uv release." "The GIL-enabled build of Python will still be preferred, e.g., when performing an installation with `uv python install 3.14`." Discovery checks "Managed Python installations in the `UV_PYTHON_INSTALL_DIR`", "A Python interpreter on the `PATH`", and "On Windows, the Python interpreters in the Windows registry and Microsoft Store Python interpreters".
32. Keep uv away from the registry and Store Pythons, and give it the system certificates. - https://docs.astral.sh/uv/reference/environment/ - `UV_PYTHON_NO_REGISTRY` (added in 0.11.8): "Disable use of the Windows registry for Python discovery and registration. When set, uv will not discover Python interpreters from the Windows registry or Microsoft Store locations". `UV_SYSTEM_CERTS` (0.11.0): "Set to 1 to use the system certificate store or 0 to use the bundled Mozilla roots." `HTTPS_PROXY`: "Proxy for HTTPS requests." `UV_PYTHON_CACHE_DIR` (0.7.0): "Specifies the directory for caching the archives of managed Python installations before installation."
33. ruff exit codes. - https://docs.astral.sh/ruff/linter/ ("Exit codes") - "0 if no violations were found, or if all present violations were fixed automatically. 1 if violations were found. 2 if Ruff terminates abnormally due to invalid configuration, invalid CLI options, or an internal error."
34. Python flags for the host process. - https://docs.python.org/3/using/cmdline.html - `-I`: "Run Python in isolated mode. This also implies -E, -P and -s options. In isolated mode, Python does not prepend the potentially unsafe path sys._path0 to sys.path, and ignores all PYTHON* environment variables". `-B`: "Python won't try to write .pyc files on the import of source modules." `-u`: "Force the stdout and stderr streams to be unbuffered." `-X utf8` "enables the Python UTF-8 Mode."
35. `py_compile` writes a `.pyc`; the built-in `compile()` only raises. - https://docs.python.org/3/library/py_compile.html - "Compile a source file to byte-code and write out the byte-code cache file." https://docs.python.org/3/library/functions.html (`compile`) - "This function raises SyntaxError if the compiled source is invalid". So `ext.check` uses `compile()` (no files written), not `python -m py_compile`.
36. On Windows a venv's `python.exe` is a redirector, not the interpreter. - https://docs.python.org/3/library/venv.html - "Changed in version 3.7.2: Windows now uses redirector scripts for python[w].exe instead of copying the actual binaries." (Whether uv's own venvs do the same, and whether the redirector starts a second process, is not documented: see Assumptions. The design avoids depending on it.)

## Assumptions / unverified

- **`uv sync --script` reuses the environment while the block and the Python stay the same.** Fact 30 says where it lives; reuse is not stated. OpenStation keeps its own hash of the block and skips `uv sync` when nothing changed, so reuse by uv only affects speed. Measure in M8-4a1 (two runs, timed).
- **The environment's site-packages path.** The host computes it with `sysconfig.get_path("purelib", vars={"base": env, "platbase": env})` from the folder `uv python find --script` points into (`<env>\Scripts\python.exe` on Windows, `<env>/bin/python` elsewhere). That uv's script environments use the standard venv layout is not stated on the pages read; verify in M8-4a1 by listing one.
- **A copied runtime folder works on another computer with `UV_OFFLINE=1`.** Fact 31 ("highly-portable") supports moving the installs; fact 30 says environments keep pointing at the old install. Because OpenStation starts the base interpreter and only adds the environment's site-packages (Approach), a stale `home` in `pyvenv.cfg` does not matter for running; `uv sync` after a move may still rebuild (offline from cached wheels). Verify in M8-4a4 as written there. Fallback: carry the python-build-standalone archive (kept in `UV_PYTHON_CACHE_DIR`, fact 32) and install with `--mirror file://...` (fact 6); whether uv's cached archive is laid out as the mirror expects (`<build>/<file>`) is unverified.
- **The managed Python version.** OpenStation choice: request `3.14` (fact 18: Windows 10 or newer; fact 31: GIL build preferred). Which patch uv 0.14.0 installs is not known until `uv python list` runs. ASSUMPTION in code and decisions.md (question 3).
- **Spawning the WindowsApps `python.exe` alias from Rust with piped stdio, and whether the process it starts lands in our job.** Untried. First step of M8-4a2-1. Tests resolve the real interpreter first (`python -c "import sys; print(sys.executable)"`) and spawn that path.
- **uv's own venvs on Windows**: whether `python.exe` in a uv environment is a redirector that starts a second process (fact 36 is about the stdlib `venv`). Not relied on: OpenStation never starts an environment's `python.exe`.
- **uv behind a company proxy.** uv reads `HTTPS_PROXY` (fact 32), not WinHTTP's automatic proxy (PAC/WPAD) or proxy sign-in, which OpenStation's own downloads use. `UV_SYSTEM_CERTS=1` covers company root certificates. A network that needs PAC or an authenticated proxy will fail `uv python install` while OpenStation's own uv download succeeds. Not testable here (no such proxy). The install card shows uv's stderr and names `HTTPS_PROXY`.
- **uv exit codes and messages** for "needs network while offline": not read. Treat any non-zero exit as failure and show uv's stderr.
- **macOS / Linux**: no job objects; the host exits when its stdin closes (designed below). OpenStation's own uv download there goes through REL-c2's system-`curl` transport behind `ai_core::http::system()` (D8, pending the user's OK; fallback: ADR-013's `ureq` + rustls, built and tested only in CI). Paths, `tar -xzf` for uv's archive, and the launcher's `.tar.gz` are checked only by CI runs on `ubuntu-latest` and `macos-latest` (see "Checks in CI"); [UNVERIFIED] until a CI run's output is quoted.
- **Bundled library licences inside the CPython build** other than PSF (OpenSSL, SQLite, zlib, libffi, Tcl/Tk, ...): not read one by one; where the texts sit in the archive is not stated (fact 18). A transfer archive that carries the runtime must keep them. Question 1.
- **The debugger (`debugpy`)**: a third-party package, not researched for this brief. M8-4c2's debug step relies on two calls, `debugpy.listen((host, port))` and `debugpy.wait_for_client()`; both are `// ASSUMPTION:` lines in `_host.py` and a decisions.md entry until the coder reads debugpy's README at the version an extension pins and records it in references.md. Whether VS Code attaches to it from an `extensions` folder is checked by hand once (network needed to install `debugpy` into the extension's environment).
- **Open in editor**: `explorer.exe <file>` opening the file with its associated program on Windows, `open` / `xdg-open` elsewhere: common behaviour, not verified from a manual. A configurable editor command covers it.
- **Provider tool-name limits.** `tool_name` already maps to letters, digits and `_` (decisions.md 3216). Extension command names are capped at 64 characters as an OpenStation choice; no provider's limit was read for this brief.
- **Windows long paths** in the transfer zip: uv's cache holds deep paths; Explorer's zip extraction may fail past 260 characters. Not tried; M8-4a4 extracts with `tar.exe` and records the longest path.

## Approach

### Folders (all injectable through one struct so tests never touch the user's folders)

```rust
pub struct ExtPaths {
    pub extensions: PathBuf, // <profile>/extensions        (%APPDATA%\OpenStation\extensions)
    pub runtime: PathBuf,    // <local>/python              (%LOCALAPPDATA%\OpenStation\python)
    pub logs: PathBuf,       // <local>/extension-logs
    pub sdk: PathBuf,        // <local>/sdk/<openstation version>
}
impl ExtPaths { pub fn default_for_user() -> Option<Self>; pub fn temp(root: &Path) -> Self; }
```
`runtime/` holds `uv.exe` (`uv` elsewhere), `installs/` (`UV_PYTHON_INSTALL_DIR`), `cache/` (`UV_CACHE_DIR`; script environments live here, fact 30, on the same filesystem as the installs), `python-cache/` (`UV_PYTHON_CACHE_DIR`, the downloaded CPython archive kept for the offline fallback), `tools/` (`UV_TOOL_DIR`), `tool-bin/` (`UV_TOOL_BIN_DIR`), `runtime.json` (uv version, Python request, ruff version, installed-at), `envs.json` (per extension: block hash, environment folder). Runtime and logs are under the non-roaming folder because they are large (`LOCALAPPDATA` on Windows, `~/Library/Caches/OpenStation` / `$XDG_DATA_HOME/openstation` elsewhere, [UNVERIFIED] off Windows until CI). `ExtPaths::temp(root)` is what every test uses; no test reads `default_for_user()`.

Every uv child gets exactly: `UV_PYTHON_INSTALL_DIR`, `UV_CACHE_DIR`, `UV_PYTHON_CACHE_DIR`, `UV_TOOL_DIR`, `UV_TOOL_BIN_DIR`, `UV_NO_CONFIG=1`, `UV_NO_PROGRESS=1`, `UV_PYTHON_INSTALL_BIN=0`, `UV_PYTHON_INSTALL_REGISTRY=0`, `UV_PYTHON_NO_REGISTRY=1`, `UV_SYSTEM_CERTS=1`, `UV_MANAGED_PYTHON=1` (when using the managed runtime), and `UV_OFFLINE=1` on every routine call (facts 7, 8, 32). Only the explicit actions "Install Python", "Update", "Install this extension's libraries" run without `UV_OFFLINE`, each started by the user's click or approval (D7). `CREATE_NO_WINDOW` on Windows (fact 23). One function builds this: `fn uv_command(paths: &ExtPaths, uv: &Path, online: bool, managed: bool) -> Command`; the test `uv_environment_is_contained` inspects `Command::get_envs()`.

### Network and processes (netguard, D6 and D7)

Every place in this stage that downloads, listens or starts a program calls `netguard::check(purpose, reach)` immediately before the OS call and returns the `Denied` sentence as its error; each site is added, with its purpose, to the allow-list table of `tests/network_sites.rs` in the package that adds it.

| Site (file) | Reach | Purpose | Allowed when |
|---|---|---|---|
| uv download (`ext/runtime.rs`, through `ai_core::http::system()`) | `Connect` (the transport checks) | `PythonSetup`, set as `HttpRequest.purpose` (the default `AiProvider` would be refused while the assistant is off) | `Policy.extensions` (the Developer switch) and only inside an explicit Install/Update |
| `uv` with `online = true` (`ext/runtime.rs`) | `Spawn { program: "uv" }` | `PythonSetup` | same as above, plus the user's library approval |
| `uv` offline, `tar.exe`, the extension host `python`, `_check.py`, `uv tool run ruff` (`ext/runtime.rs`, `ext/conn.rs`, `api/extcmds.rs`) | `Spawn` | the local-spawn purpose D6 names `Spawn` (no network; recorded, always allowed) | always (recorded for `net.report`) |
| editor command for `ext.open` (`ext/open.rs`) | `Spawn` | `Spawn` | always |
| extension host started for debugging (`ext/host.rs`, M8-4c2) | `Listen { port }` on 127.0.0.1 (the listener is the Python child's) | `ExtDebug`, with `netguard::permit_once` from the user's Debug action | a live permit |

- `Settings::net_policy()` (M8-3c1's one mapping) gains `extensions = dev_enabled`; M8-4a1 adds that line and the test `developer_switch_sets_the_extensions_flag`.
- `Purpose::Spawn` and `Purpose::ExtDebug`: M8-3c1's enum (m8-s6-everywhere section 1) lists neither today. The first package here that needs one adds the variant to `netguard` (one enum line and one rule line each: `Spawn` always allowed and recorded; `ExtDebug` needs a permit like `Controller`), unless M8-3c1 already has it under that name. Question 4.
- Routine starts never reach the network: a dedicated test binary `tests/ext_offline.rs` (one `#[test]`, because it asserts an absence on netguard's global attempt list, the rule m8-s6-everywhere gives for such tests) starts an extension, runs a command, a check and a test and asserts that `netguard::attempts()` holds no `PythonSetup` entry and every recorded `uv` spawn carried `UV_OFFLINE`.
- Fallback if the user declines the `netguard` crate (D6): the same calls go to the `ai-core` module that replaces it (`ai_core::netguard::check`), with the same purposes.

### The runtime manager (`src/ext/runtime.rs`)

```rust
pub enum Interpreter { Managed(PathBuf), Chosen(PathBuf), Env(PathBuf) } // path to the BASE python(.exe)
pub struct EnvSite { pub base: Interpreter, pub site_packages: Option<PathBuf> }
pub struct Runtime { paths: ExtPaths, uv: Option<PathBuf> }
impl Runtime {
    pub fn status(&self) -> RuntimeStatus;                 // uv?, python?, ruff?, versions, offline source found?
    pub fn install(&self, http: &dyn ai_core::http::Transport, p: &Progress) -> Result<(), ExtError>;
    pub fn adopt_offline(&self, from: &Path, p: &Progress) -> Result<(), ExtError>; // copy a carried runtime
    pub fn base_python(&self, settings: &Settings) -> Option<Interpreter>;
    pub fn env_for(&self, ext: &ExtSource, online: bool, p: &Progress) -> Result<EnvSite, ExtError>;
    pub fn ruff(&self) -> Option<Command>;                 // `uv tool run ruff` offline, or OPENSTATION_RUFF
}
```
- `install` (D7: OpenStation itself fetches uv, not the launcher): (1) GET the pinned uv asset for this platform through `ai_core::http::system()` with `purpose: Purpose::PythonSetup` (WinHTTP follows the GitHub redirect, fact 25; on macOS/Linux REL-c2's curl transport; pass an `AtomicBool` set when `Progress::cancelled()`) into `runtime/download/`, check SHA-256 with `backup::sha256` against the pinned table (fact 3), refuse on mismatch (if D11's `codec` crate exists by then, `codec::sha256` instead; no new copy either way); (2) unpack with `%SystemRoot%\System32\tar.exe -xf <zip> -C <dir>` (fact 19; `tar -xzf` elsewhere; the zip holds `uv.exe` at its root, fact 3) and move `uv.exe` into `runtime/`; (3) `uv python install 3.14 --no-bin --no-registry` (variables above, network allowed); (4) `uv tool install ruff==0.17.8` (so linting works offline later, fact 15); (5) write `runtime.json`. Each step is a phase on the `Progress`; cancel stops between steps and kills a running uv child. Rejected: writing our own inflate + zip reader (about 350 lines for a single file Windows can unpack); having only the launcher fetch uv (people running the prebuilt exe from the transfer archive never run the launcher).
- **First use** (the acceptance's "installs on first use"): when the Developer section is switched on, or an extension is about to start, and `base_python` finds nothing, the window shows one install card (what is downloaded, from where, about how large, "Install" / "Not now"); Install runs `install` as a background task. Nothing is downloaded before that click (D7). Headless: `ext.python action=install yes=true`, else the error names that command.
- `base_python` order: `OPENSTATION_PYTHON` (tests and power users) > Preferences "Use another Python" path > managed (`uv python find 3.14` with the variables, fact 11) > none.
- `env_for(ext)`: no inline block and no `pyproject.toml`, or a block with `dependencies = []` -> `EnvSite {base, site_packages: None}`. Single file with dependencies -> if `hash(block) != envs.json[ext]` or the remembered environment folder is gone: `uv sync --script <file> --python <base path>` (offline unless `online`), then `uv python find --script <file>` and derive the environment folder from the printed path; remember `{hash, env}`. Folder with `pyproject.toml` -> `uv sync --project <folder> --python <base path>` and `<folder>/.venv`. An offline sync that fails for missing packages shows the "Install this extension's libraries" card (the only route to `online = true`). The host process is always started with the BASE interpreter; the environment only contributes its site-packages (below). A chosen Python without uv can only run extensions without dependencies; otherwise the error says so.
- Offline source: `adopt_offline` looks for a `python/` folder next to the program in a transfer archive (`<exe>/../../python` for `bin/windows-x64/openstation-app.exe`) or at the source checkout root, and copies it into `runtime/` (background task with progress). After adoption every call is offline and `envs.json` entries are re-checked (environment folder exists) before use.

### The inline block and the extension's declaration (`src/ext/source.rs`)

OpenStation reads the PEP 723 block itself (fact 13: same regex semantics, error on two `script` blocks, an unclosed block is ignored) and a small TOML subset: within the top level and `[tool.openstation]` only, basic strings, arrays of strings (one line or several), `#` comments. Lines of any other table (`[tool.uv]`, ...) are skipped without parsing (fact 14). It needs: `dependencies` (shown in the trust card), `requires-python` (shown), and

```toml
# [tool.openstation]
# access = "edit"            # "read" (default) or "edit"
# title = "Hole patterns"
# version = "1.0"
# description = "Grids and circles of targets on a face"
```
Unknown keys under `[tool.openstation]` are an error. Access is read without running any code, so the trust card is honest before the first start. Folder extensions put the same table in `pyproject.toml` and name their entry: `entry = "main.py"`.

```rust
pub struct ExtSource { pub name: String, pub path: PathBuf, pub folder: bool, pub block: Option<String>,
                       pub deps: Vec<String>, pub access: Access, pub title: String, pub version: String,
                       pub description: String, pub hash: String /* sha256 of all files */ }
pub enum Access { Read, Edit }
pub fn scan(dir: &Path) -> Vec<Result<ExtSource, (PathBuf, String)>>;
```
Extension names: the file stem (or folder name) with `_` turned into `-`; must match `[a-z]+(-[a-z]+)*` (engine names are lowercase letters, `.` and `-` only, api.rs:729-731); anything else is listed with the reason and not loaded. Drafts live in `extensions/.drafts/`, removed ones in `extensions/.removed/`; both are skipped by `scan`.

### The process and protocol (`src/ext/conn.rs`, `src/ext/host.rs`)

Start: `<base interpreter> -I -B -X utf8 -u <sdk>/openstation/_host.py --ext <path> --name <name> [--site <site-packages>]` with stdin/stdout/stderr piped, working folder = the extension's folder, `CREATE_NO_WINDOW` (facts 23, 34), after `netguard::check(Purpose::Spawn, ..)`. `-I` keeps planted modules in the current folder and `PYTHON*` variables out; `_host.py` puts the SDK folder and (for a folder extension) the extension's folder on `sys.path` itself and calls `site.addsitedir(<site-packages>)` when given (so `.pth` files work). `-B`: no `__pycache__` next to the SDK. Why the base interpreter and not the environment's `python.exe`: on Windows that file is a redirector (fact 36), which could start the real interpreter as a second process before the job assignment below, and environments keep pointing at the install they were made from (fact 30), which breaks a moved runtime. Rejected alternative: `CREATE_SUSPENDED` plus a Toolhelp thread walk to resume after assignment (more `unsafe`, more features).

**The process-tree helper `crates/openstation-app/src/procjob.rs` (D13).** One module for the whole app, created by M8-4a2-1 (the first lander in the waves) and reused unchanged by M8-5b4 (stdio MCP servers) and M8-6a2 (source-mode launcher runs). It is the app's second `unsafe` module after `osclip`: `#[allow(unsafe_code)]` on the module (the workspace denies `unsafe_code`), a `// SAFETY:` note on every block, one decisions.md entry.

```rust
pub struct ProcJob { /* Windows: the job HANDLE; elsewhere: nothing */ }
impl ProcJob {
    /// A new kill-on-close job with `child` assigned to it (one job per child process).
    pub fn attach(child: &std::process::Child) -> std::io::Result<ProcJob>;
    /// Ends the child and every process it started (TerminateJobObject).
    pub fn terminate(&self) -> std::io::Result<()>;
    /// Whether this OpenStation process is itself inside a job (IsProcessInJob), for M8-6a3's breakaway check.
    pub fn current_in_job() -> bool;
}
impl Drop for ProcJob { /* CloseHandle: kill-on-close ends the tree */ }
```
Windows: `CreateJobObjectW(null, null)`, `SetInformationJobObject(job, JobObjectExtendedLimitInformation, &JOBOBJECT_EXTENDED_LIMIT_INFORMATION{ BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, ..}, size)`, then `AssignProcessToJobObject(job, child.as_raw_handle())` right after `spawn` (std's handle has full access; fact 21; a new job is empty, so this also works when OpenStation itself runs inside a job, as it does under a terminal or a CI runner). Each extension connection owns its `ProcJob`: killing one extension (cancel, reload, uninstall) is `terminate` on its own job, which ends its children too and no other extension. When OpenStation ends for any reason its handles close and Windows ends every extension and its children (facts 20, 21); children cannot break away because the job does not set `JOB_OBJECT_LIMIT_BREAKAWAY_OK` (fact 23). The short window between spawn and assignment is acceptable: the interpreter is the real one (not a redirector) and the host starts no children before the handshake. Features added to the app's existing windows-sys 0.61 dependency (no new dependency): `Win32_Security` (`CreateJobObjectW`), `Win32_System_JobObjects`, `Win32_System_Threading` (fact 22). Other systems: `attach` returns an empty guard and `terminate` is `Ok(())`; the caller kills its `Child`, and the host's stdin reader calls `os._exit(0)` on end of input, so a closed OpenStation ends it. Killing a whole process group on Unix is left to M8-6a2 if it needs it.

Threads per process (fact 24): one reader of stdout (lines -> `mcp::rpc::parse` -> `mpsc::Sender<Incoming>`), one reader of stderr (into a ring of the last 2 000 lines plus `logs/<name>.log`, rotated at 1 MB; each line passes through `ai_core::secrets::Redactor::scrub` before it is written or shown, D16), and writes from whoever holds the connection's `Mutex`. Lines are UTF-8 JSON, one message per line, at most 32 MiB (same limit as `mcp::stdio`). One run at a time per extension process (the host serves requests one at a time); a second run of the same extension waits or is refused with "<name> is busy".

Messages (JSON-RPC 2.0; `run` is OpenStation's id for one run; every call from the extension must carry the `run` it serves):

| Direction | Method | Params | Result |
|---|---|---|---|
| OS -> ext | `initialize` | `{protocol: 1, openstation, name, path, access, mode}` | `{sdk: "1", contributions}` (below) |
| OS -> ext | `command.run` | `{run, command, args: {key: value}}` | `{message, rows?}` |
| OS -> ext | `panel.button` | `{run, panel, button, values}` | `{message, rows?}` |
| OS -> ext | `event` | `{run, event, data}` | `{}` |
| OS -> ext | `test.run` | `{run, test}` | `{ok, message}` |
| OS -> ext | `$/cancel` (notification) | `{run}` | - |
| OS -> ext | `shutdown` | `{}` | `{}` then exit 0 |
| ext -> OS | `station.call` | `{run, command, args}` | `{ok, message, rows, changes}` |
| ext -> OS | `station.read` | `{run, what, name?, path?}` | JSON (below) |
| ext -> OS | `ui.ask` | `{run, title, fields: [field]}` | `{values}` or error `cancelled` |
| ext -> OS | `progress` (notification) | `{run, done, total, phase}` | - |
| ext -> OS | `log` (notification) | `{level, message}` | - |
| ext -> OS | `ui.notify` (notification) | `{run, message}` | - |

This protocol is OpenStation's own (not MCP); only the JSON-RPC 2.0 envelope is shared. Errors use `mcp::code` plus `error.data.kind` in `cancelled | access | no-window | failed | unknown-run`. Args sent to Python are typed: numbers through `calc::eval`, integers through `calc::eval_int`, booleans as `Args::flag_or` reads them, `Vec3` as `[x, y, z]`, target/path/move/object lists resolved by the engine's own reference reader to a list of names (so `@sel` means the selection at the time of the call), text as is. `station.call` args from Python become `Call` values with the same `value_text` rules as `agent::to_call` (lists joined with commas).

`station.read` returns plain JSON built by a new `ext::reads` from `AppState` (station and backup alike): `paths` -> `[{name, moves, length_mm, wobj}]`; `targets` (optional `path`) -> `[{name, wobj, pose}]`; `parts` -> `[{name, kind, size_mm: [x,y,z], pose, top_z}]`; `get` (`name`, which also accepts face frames such as `Table.top`) -> `{name, kind, pose}`; `selection` -> `{targets, paths, moves, parts}`; `overview` -> the `overview` command's text. `pose` = `{xyz: [mm], quat: [w,x,y,z]}` in world.

Contributions reported by `initialize` (validated by OpenStation; a bad entry is listed in the log and skipped):
```json
{"title": "...", "commands": [{"name": "make-grid", "summary": "...", "edits": true,
   "params": [{"key": "part", "kind": "objects", "required": true, "help": "..."},
              {"key": "count", "kind": "integer", "required": false, "help": "...", "default": 4},
              {"key": "mode", "kind": "choice", "choices": ["grid", "circle"], "help": "..."}],
   "ribbon": {"tab": "home", "group": "Holes", "label": "Grid", "icon": "target"},
   "menus": ["part", "target"]}],
 "panels": [{"id": "pattern", "title": "Hole pattern", "fields": [{"key": "count", "kind": "number",
   "label": "Count", "default": 4}, {"key": "face", "kind": "pick", "pick": "face", "label": "Face"},
   {"key": "rows", "kind": "table", "columns": ["x", "y"]}, {"key": "make", "kind": "button", "label": "Make"}]}],
 "events": [{"event": "selection", "edits": false}],
 "tests": ["grid_on_table"]}
```
Kinds of `params`: `number integer bool text vec3 choice targets paths moves objects frame file` (the engine's `Kind`). Command names: lowercase letters and `-`, the full `x.<ext>.<name>` at most 64 characters, and its `tool_name` must differ from every other command's (static and extension), else the command is refused with "same tool name as <other>". Param keys: `[a-z][a-z0-9_]*`, not a Python keyword (fact 28). Ribbon tabs: `home geometry simulation controller code ai view developer`. Icons: a fixed list of names mapped to existing `Icon`s plus a new `Icon::Extension` (default). Menu kinds: `path move target wobj part module`. Field kinds: `number text choice check pick table button`; `pick` in `target part face point`. Events: the SDK names in the table under "Events" below.

Run loop (`ext::drive`), on whatever thread runs the call:
```rust
pub trait ExtUi { fn ask(&self, title: &str, fields: &[Value], cancel: &Progress) -> Result<Value, ExtError>;
                  fn notify(&self, text: &str); }
pub fn drive(host: &ExtHost, ext: &str, request: Request, app: &mut AppAutomation,
             ui: &dyn ExtUi, progress: &Progress, access: Access) -> Result<RunReply, ExtError>;
```
It sends the request, then loops on `recv_timeout(50 ms)`: our response -> done; `station.call` -> the access check, then `api::run` on `app` (the run's copy, `settings: None`), reply; `station.read` -> `ext::reads`; `ui.ask` -> `ui.ask`; `progress` -> `progress.set_*`; `progress.cancelled()` -> send `$/cancel` once, wait 3 s, then `ProcJob::terminate` on that extension's job (`Child::kill` elsewhere) and return `Cancelled`; the channel closes (process ended) -> `Crashed {traceback}` from the stderr lines written since the run started (at most 80). A crashed or killed process is started again on the next use; three crashes within 60 s mark the extension "stopped after crashes" until its file changes. Headless `ExtUi` (no window) answers `ask` with error `no-window`.

What an extension may call (`ext::allow`), derived from the command kind of `api::Spec` (D15: Read, Edit, Setting, File, Controller):
- **Read**: always.
- **Edit**: only with `access = edit` (else `access` error: "<name> declared read access").
- **File**: a question card in the window ("<name> wants to run `save path=...`: Allow / Don't"); refused without a window.
- **Setting** and **Controller**: refused ("extensions cannot change settings" / "extensions cannot drive a controller"); an extension never changes the user's preferences or starts a controller.
- By name, whatever the kind: never `ai.*`, `mcp.*`, `ext.*`, `dev.*`, `hook.*`, `x.*` (no recursion into extension processes, no raising its own rights); never `undo`, `redo`, `apply`, `preview` (a run is one undo step; it cannot walk the user's history).
- Interim rule while `Spec` has no kind yet (D15 not landed): Read = `agent::is_reading(spec)` (M8-5b2); Edit = `spec.edits`; File = `agent::always_asks(name)`; every other `edits: false` command (settings, `controller.*`, view settings) is refused. The test `extension_access_follows_the_command_kind` runs against whichever of the two exists.

Extension commands themselves get a kind too (`DynSpec::kind()`): Edit when the contribution says `edits: true`, else Read. `agent::is_reading` returns false for every `x.*` name whatever its kind (its Python can reach files and the network), so `tool.before` hooks and subagents never run an extension command; M8-2a7's saved allow rules treat `x.*` as Edit.

Hot reload: when the Developer section is on, the window checks every second the modification time of each loaded extension's files (a folder: its `*.py` and `pyproject.toml`, at most 500 files). A change that stays the same for 300 ms -> when that extension is idle: `shutdown` (500 ms), terminate its job if needed, start, `initialize`, replace its registry entry; the status bar says "Reloaded <name>: N commands". An import error keeps the extension listed as broken, its buttons greyed with the error as tooltip, the traceback in its log. A changed block hash rebuilds the environment first (offline).

### Commands defined at run time (`api` + `ext::registry`)

```rust
pub struct ExtRegistry { exts: Vec<LoadedExt> }      // in Arc<RwLock<_>>, inside ExtHost
pub struct DynParam { pub key: String, pub kind: DynKind, pub required: bool, pub help: String,
                      pub default: Option<Value> }   // DynKind = Kind with owned Choice words
pub struct DynSpec { pub name: String, pub summary: String, pub params: Vec<DynParam>, pub edits: bool,
                     pub ext: String }
pub enum SpecRef<'a> { Static(&'static Spec), Dyn(&'a DynSpec) }  // name(), summary(), params() -> Vec<ParamView>, edits(), kind()
pub fn api::lookup<'a>(name: &str, ext: Option<&'a ExtRegistry>) -> Option<SpecRef<'a>>;
pub fn api::all(ext: Option<&ExtRegistry>) -> Vec<SpecRef<'_>>;   // static first, then extensions by name
```
- `AppAutomation` gains `pub ext: Option<Arc<ExtHost>>` (`ExtHost` = registry + connections + runtime + paths). `AppAutomation::trial_copy()` (M2-a3) clones the `Arc`, so `try_on_copy`, `run_on_copy` and background tasks all get the same host through one constructor. `api::help` and `api::complete` gain an `Option<&ExtRegistry>` argument (callers pass `app.ext`'s registry).
- `api::run`: when `find` fails and the name starts with `x.`, look it up in the registry, check keys and required values as for static specs (same messages), then call `ext::run_command(ctx, dyn_spec, call)`; with no window this drives the process synchronously (headless `--exec`, `--script`, headless MCP, tests; on a copy kept at once from M8-4b1-2 on). `run_script` gets this for free.
- `help`, `complete`, console name check (console.rs:204), `tasks::in_background` (tasks.rs:83), `agent::spec_of`, `agent::tools`, `agent::call`, `agent::to_call` use `lookup`/`all` (`spec_of` returns `SpecRef`). `agent::tools` becomes `tools(ext: Option<&ExtRegistry>)`; `mcpserve::Headless::tools` passes its app's registry. The extension command's tool description ends with "(extension <ext>, <access>)". M8-ev1's coverage audit (wave 24) reads `api::all()`, so `SpecRef` lands first (critic F6).
- **`Next::Extension { call: Call }`** (new variant). `agent::call` returns it for an `x.*` call after the argument checks and missing-value questions, and before `try_on_copy`/`decide`, **only when `env.window`**. The window then runs `run_on_copy` as a background task and applies the client's mode to the result: Plan -> reply with the change rows, drop the copy; Auto -> `keep`, reply with what it did; Ask -> the Keep / Undo card; the tool reply waits for the user like `Next::Approve` does. Without a window `agent::call` runs `run_on_copy` synchronously and decides: Plan -> rows; Auto -> keep; Ask -> `approve` question through the client, or a stored preview. Every `Next` match site at landing time (four today: aiwin.rs, mcpserve.rs twice, session.rs) gains the arm; headless sites treat it as unreachable with a plain error reply.
- **Previews of `x.*` runs keep their copy**: `Preview` gains `copy: Option<Box<RunResult>>`; `apply` of such a preview checks the fingerprint and `keep`s the copy instead of running the extension a second time.
- Hidden from AI clients: `dev.enable` and the `dev.*` rule M8-6a1 already sets (hidden from MCP clients and extensions), plus `ext.python`, `ext.mode`, `ext.enable`, `ext.disable`, `ext.uninstall`, `ext.stubs`, `ext.debug`. `agent::always_asks` adds `ext.test`, `ext.install`, `ext.import`, `ext.export`, `ext.open`; once `Spec` has its kind these are kind File (`ext.test` and `ext.install` additionally ask in every mode because they run code just written). Kinds of the other `ext.*` commands: `ext.list`, `ext.log`, `ext.guide`, `ext.check` Read; `ext.new`, `ext.reload`, `ext.run` Edit; `ext.python`, `ext.mode`, `ext.enable`, `ext.disable`, `ext.uninstall`, `ext.stubs`, `ext.debug`, `dev.enable` Setting (hidden anyway).

### One undo step, modes, Keep / Undo (`src/ext/run.rs`, `ui/ext.rs`)

Every extension run (a command, a panel button, an edit-capable event handler, a test) works on a copy, in the window on a background task and headless on the calling thread:

```rust
pub struct RunResult { pub outcome: Result<RunReply, ExtError>, pub copy: AppState,
                       pub base: Base /* fingerprint, journal generation, cell revision */,
                       pub changes: agent::Changes, pub label: String }
pub fn run_on_copy(app: &AppAutomation, req: Request, ui: &dyn ExtUi, p: &Progress) -> RunResult;
pub fn keep(live: &mut AppAutomation, r: RunResult) -> Result<Vec<String>, String>;
```
- `run_on_copy`: `copy = app.trial_copy()` (M2-a3: state scratch, `clip`, `templates`, the `ext` Arc, empty hooks so a copy never fires hooks), marks `(journal.undo_len(), cell.history_len())`, drives the run, then groups everything the run did into one undo step labelled "<ext>: <command>": backup edits with `cell.join_edits_since(mark)` then `journal.sync_cell`, station steps and the one backup step with a new `Journal::join_since(undo_mark, label)`. `Snapshot::take` before and after gives `changes` (agent/changes.rs, the same rows and poses the MCP cards use). The copy reports backup progress through `cell.set_progress` like tasks.rs:169.
- `Journal::join_since` must allow a `CellUndo` inside a `Step::Batch`: `sync_cell` counts `CellUndo`/`CellRedo` recursively inside batches, `drop_last` removes a nested one (dropping an emptied batch), `record`'s `redo.retain` also keeps a batch that contains `CellRedo`, and `apply_step` already applies batches in order (journal.rs:377-393). This journal change is its own package (M8-4b1-1), needs the user's OK (question 2) and its tests must pass before anything else lands on journal.rs (critic F8).
- `keep`: when `live`'s fingerprint, journal generation and cell revision equal `base`, the copy's `station`, `program`, `cell`, `journal`, `robot`, `selection`, `target_seq`, `measures`, `rapid` take the live ones' places; otherwise nothing is kept and the message says the station changed meanwhile. `keep` does NOT set `Outcome::reloaded` (that would reset the camera and the simulation, ui.rs:914-926): the copy's meshes extend the live list (keep refuses when the live station changed), so the incremental upload (ui.rs:2193-2211) sends the new ones. While a run is going, other edit commands in the window are refused with the busy message (`Tasks::station_busy`, alongside `backup_busy`).
- Modes for runs the user starts (ribbon, menu, panel, Command line, scripts in the window): `ext.mode` Plan, Ask (default) or Auto, kept in settings (the milestone's "same rules apply to ... extensions"). Plan shows the card without Keep. Auto keeps at once. Ask shows a card: the run's message, the change rows, see-through 3D highlights of the moved and new things (the change card's overlay), **Keep** (one undo step) and **Undo** (drop the copy). A run that changed nothing shows its message only. MCP clients and the assistant use their own mode (above).
- Cancel during a run, or a crash, drops the copy: the station is as it was.
- Headless runs (`--exec`, `--script`, the local API without a window) have nobody to ask: they keep at once and say so in the outcome, as `ai.ask` scripts do.

### The SDK (`sdk/python/openstation`, standard library only, Python >= 3.10)

Files: `__init__.py` (public names), `_rpc.py` (framing; a reader thread routes responses by id, sets the cancel flag on `$/cancel`, queues requests; `os._exit(0)` on end of input), `_host.py` (entry: saves the real stdout for the protocol and points `sys.stdout` at stderr so `print` goes to the log; `site.addsitedir(--site)`; imports the extension with `importlib.util.spec_from_file_location`; answers `initialize`; serves requests one at a time; `--debug-port` from M8-4c2), `_check.py` (compile check: `compile(source, path, "exec")` and the block, prints JSON `{line, col, message}`; never imports or runs the file), `_registry.py` (decorators), `station.py`, `ui.py`, `fields.py`, `types.py`, `commands.py` + `commands.pyi` (generated), `py.typed`, `GUIDE.md` (the text `ext.guide` returns).

```python
# /// script
# requires-python = ">=3.10"
# dependencies = []
# [tool.openstation]
# access = "edit"
# title = "Hole patterns"
# ///
from typing import Annotated, Literal
from openstation import command, panel, on, test, station, cmd, ui, Objects, Number, Pick, Button

@command(ribbon=("home", "Holes", "Grid", "target"), menus=["part"])
def make_grid(part: Annotated[Objects, "the plate"], count: Annotated[int, "holes per side"] = 4,
              pitch: Annotated[float, "mm between holes"] = 50.0, mode: Literal["grid", "circle"] = "grid"):
    """Targets in a grid on a part's top face."""
    top = station.get(f"{part[0]}.top")
    for i in range(count):
        ui.progress(i, count, "targets")
        cmd.target.create(name=f"H{i+1}", at=(...))
    return f"{count} targets on {part[0]}"

@panel("Hole pattern")
class Pattern:
    count = Number(4, label="Count")
    face = Pick("face", label="Face")
    @Button("Make")
    def make(self, values): ...

@on("selection")
def show(data): ui.notify(f"{len(data['targets'])} targets selected")

@test
def grid_on_table():
    make_grid(["Table"], count=2)
    assert len(station.targets()) >= 4
```
(`cmd.target.create`'s real keys come from the generated table; the example's `at=` is illustrative. The coder writes GUIDE.md examples only with keys `generate()` produced.)
- `@command` reads the signature: annotation -> kind (`int`, `float`, `bool`, `str`, `Literal[...]` -> choice, the SDK's `Targets`, `Paths`, `Moves`, `Objects`, `Frame`, `Vec3`, `File`), no default -> required, `Annotated[..., "help"]` -> help, the docstring's first line -> summary, the function name with `_` -> `-` -> command name (digits refused, as engine names). `edits` defaults to `True` when the declared access is `edit`, overridable `@command(edits=False)`.
- `station.run("target.flip targets=@sel")` and typed `cmd.target.flip(targets=["T1", "T2"])` both send `station.call`; a refused command raises `openstation.CommandError(message)`; `Cancelled` and `AccessDenied` are raised from any SDK call after a cancel or a refused edit; `ui.ask(title, fields)` returns a dict; `ui.progress(done, total, phase)`; `log.info/warn/error`; `openstation.cancelled()`.
- **Typed calls for every engine command, generated** by `ext::stubs::generate(&[SpecRef]) -> (String, String)` from the static specs minus the hidden prefixes (`ai.`, `mcp.`, `ext.`, `dev.`, `hook.`, `x.`) and minus the commands an extension may not call (`undo`, `redo`, `apply`, `preview`, and every Setting or Controller kind command once `Spec` has its kind), so "every engine command" means every command an extension may call; the GUIDE says which are left out and why. `commands.py` holds a table `SPECS = {"target.flip": (("targets", "targets", False), ...), ...}` and namespace classes (`cmd.target.flip`, `cmd.path.from_targets` for `path.from-targets`, top-level `cmd.list()`; a namespace whose prefix is also a command is callable: `cmd.select(...)` and `cmd.select.clear()`, `cmd.measure(...)` and `cmd.measure.list()`); keyword-only arguments; Python keywords get a trailing `_` (`from_`, `cmd.import_()`; facts 28, 29); calls with unknown keys raise `TypeError` before anything is sent. `commands.pyi` gives the exact signatures: `Number -> float`, `Integer -> int`, `Bool -> bool`, `Text -> str`, `Vec3 -> tuple[float, float, float] | str`, `Choice -> Literal[...]`, lists -> `str | Sequence[str]`, `Frame -> str`, `File -> str | os.PathLike[str]`, all returning `Result(ok, message, rows, changes)`. Both files are checked in; a Rust unit test compares them with `generate()` through the test crate's `compare_or_bless(path, text)` helper (D18: `OPENSTATION_BLESS=1` rewrites them; otherwise it prints the first differing line and says "run `openstation-app --exec ext.stubs` or set OPENSTATION_BLESS=1 to regenerate").
- The SDK files are also embedded in the exe (`include_str!`) and written to `ExtPaths.sdk` when that folder is missing or its version differs, so the prebuilt program works alone. OpenStation writes `extensions/pyrightconfig.json` with `{"extraPaths": ["<sdk folder>"], "pythonVersion": "3.14"}` so VS Code (Pylance) and pyright find the stubs when the `extensions` folder is opened (facts 26, 27).
- SDK tests: `sdk/python/tests/test_*.py` (unittest): decorator output and validation errors, signature-to-kind mapping, framing over in-memory pipes, response routing with a request in between, cancel flag, keyword escaping, every generated call builds the right message, `print` lands on stderr, `_check.py` reports a syntax error's line and column and writes no file, event names map to the bus ids. Run: `python -I -m unittest discover -s sdk/python/tests -t sdk/python` with any Python >= 3.10. A Rust test `ext_sdk_python.rs` runs the same command with the Python found by `OPENSTATION_PYTHON` or `python` on PATH and quotes the summary line.

### Authoring by the assistant (`api/extcmds.rs`, `ui/ext.rs`)

Flow, each step an engine command the assistant calls as a tool:
1. `ext.guide` (read): the SDK guide and the rules (access, one undo step, no files without asking).
2. `ext.new name=<n> code=<text> access=read|edit` -> writes `extensions/.drafts/<n>.py` (OpenStation's own folder; runs nothing). `code=` is meant for tool calls (JSON carries newlines); on the Command line and in scripts, where a line ends a command, use `file=<path>` to copy a file in. Without either it writes the template (the user's New extension button). The console and cards show `code=` shortened (like `masked`).
3. `ext.check name=<n> draft=true` (read, runs no extension code): `<base python> -I -B <sdk>/openstation/_check.py <file>` (fact 35: `compile()` raises and writes nothing), the block and `[tool.openstation]` validated by `source.rs`, then `uv tool run ruff check --isolated --no-cache --output-format json <file>` with `UV_OFFLINE=1` (fact 15: the installed ruff is used because no version is requested; facts 17, 33: exit 0 clean, 1 findings, 2 failure; parse the JSON either way). `OPENSTATION_RUFF` overrides the command; without ruff a row says "lint skipped: ruff is not installed". Rows: `line:col code message`.
4. `ext.test name=<n> draft=true` (always asks, in every mode, because it runs code just written): the card shows the code, the access and the dependencies; on Allow the draft starts in a test process against a copy of the station and each `@test` runs; rows pass/fail with tracebacks; the copy is dropped.
5. `ext.install name=<n>` (always asks): the trust card (code, access, dependencies, "Python can reach your files and the network like any program you run. Install only extensions you trust."), then the draft moves into `extensions/`, its environment is built (network only if dependencies are missing and the user approves the libraries on the card, D7), it starts, and its commands appear.
Code the assistant wrote never runs before step 4's or 5's approval; `_check.py` and ruff do not execute it.

### Sharing, logs, editor, debugger

- `.osext` = plain tar (`backup::tar::build`): `manifest.json` `{format: 1, name, version, access, title, files: [{path, sha256}], openstation}` plus the extension's files under `ext/`. `ext.import path=` reads with `TarArchive::parse`, refuses absolute paths, `..`, more than 500 files or 50 MB, a hash mismatch, or a bad name, then shows the same trust card as install. Export never includes `.venv`, `__pycache__` or logs. The import reader is a malformed-input surface: REL-a3's malformed-input tests may add it as a target (D12).
- `ext.log name= lines=` (read) and a Logs view in the Extensions dock section; `ext.open name=` runs the editor command from Preferences (default: `code` when on PATH, else `explorer.exe <file>` / `open` / `xdg-open`).
- **A debugger can attach (U5).** `ext.debug name=<n> port=<p>` (default port 5678 as an OpenStation choice, refused below 1024; hidden from AI clients; also a "Start with debugger" item in the Extensions section): the user's action takes `netguard::permit_once(Purpose::ExtDebug)`, records `Reach::Listen { port }`, and restarts that extension's host with `--debug-port <p>`. `_host.py` then imports `debugpy` from the extension's own environment (the extension must list `debugpy` in its `dependencies`; OpenStation ships no debugger), listens on `127.0.0.1` only, waits up to 60 s for a client, and continues; without `debugpy` the start fails with "add debugpy to this extension's dependencies to debug it". The status bar shows "<name> waits for a debugger on 127.0.0.1:<p>". The next normal reload drops the debug flag. Both debugpy calls are `// ASSUMPTION:` lines (Assumptions).
- Transfer archive: `openstation.cmd pack --with-python` adds the runtime folder as `OpenStation/python/` (installs, cache, python-cache, tools, `uv.exe`, licence texts as installed) and a TRANSFER.md line; `--with-extensions` adds `extensions/` (the user's own code is never added without that flag). Both flags off by default (question 1).

### Window

- Preferences > Developer: the switch (`dev.enable`); the trust text; Python runtime (status, Install / Update / Use another Python / Use the Python carried with this program); mode Plan/Ask/Auto; the editor command; the extension list (state, access, commands; Enable/Disable, Reload, Open, Log, Debug, Export, Remove, Import...); a "Source mode (stage 6)" row, disabled until M8-6a's packages fill it.
- Ribbon: a **Developer** tab (only when on): Extensions, New extension, Reload all, Logs, Source mode (disabled). `RibbonTab::ALL` becomes a list filtered by the setting. Extension buttons go into the tab they name, in groups named by them, after the built-in groups. Every button runs `Call::new("x.<ext>.<cmd>")` through the engine.
- Menus: one shared helper `ext_menu_items(ui, kind, names, items: &[ExtItem]) -> Option<MenuAct>` called at the end of each of the six menu functions (the struct menus get an `ext: &'a [ExtItem]` field; `wobj_menu`, `part_menu`, `module_menu` get one more parameter); it lists the items for that kind under an "Extensions" heading; choosing one is `MenuAct::Call(Call::new("x.<ext>.<cmd>").with(<its first param of that kind>, <all selected names joined by commas>))`, so it acts on every selected item.
- Dock: `DockPanel::Extensions` (10th section): one card per panel (fields drawn with the kit; number fields evaluate arithmetic with `calc::eval` before sending; table rows add/remove; Pick arms a pick), then Logs. Values are kept per panel in the window. Panel buttons run through a `panel.button` request on a copy like commands (one undo step); the engine form is `ext.run line="panel <ext> <panel> <button>"` so scripts can press them too.
- Picking in 3D: `ext_click(pixel, vp)` joins the click chain in ui.rs:1587-1601 before `place_click`; `target` -> `frame_at` target name; `part` -> `hit_at` object of kind Part/Fixture; `face` -> `{part, point, normal, side}` where `side` is the `faces::Side` name (`top`, `bottom`, `+x`, `-x`, `+y`, `-y`) when the hit lies on that face frame's plane (same tolerance as faces.rs), else null; `point` -> `snap_hit` point. The same pick serves `ui.ask` fields of kind pick.
- **Events (D14, critic C20).** Extensions subscribe to the one event bus `crates/openstation-app/src/events.rs` that M8-5b2 creates; there is no second event list. M8-5b2's `EventKind` covers the hook events and, per C20, also `Selection` and `Changed`. The SDK's short names map onto it, and `@on(...)` also accepts the bus id itself:

  | SDK name | `EventKind` | data sent to Python |
  |---|---|---|
  | `opened` | `StationOpened` (`station.opened`) | `path`, `source` |
  | `saved` | `StationSaved` (`station.saved`) | `path` |
  | `simulated` | `SimulationFinished` (`simulation.finished`) | `ok`, `cycle_s`, `moves` |
  | `selection` | `Selection` | `{targets, paths, moves, parts}` |
  | `changed` | `Changed` (after a user's edit command) | `command` |

  `export.before` and `tool.before` stay hook-only in stage 4 (an extension cannot block). The window dispatches bus events to extensions after the hooks (`selection` at most every 250 ms and only when idle); events raised inside an extension run's copy are not dispatched (the copy has no hooks and the window does not dispatch from it), so there are no loops. A handler declared `edits=true` runs like a command (copy, mode, one undo step). The GUIDE lists this table. If M8-5b2 names the two added kinds differently, only the table's middle column changes.
- Station, backup and `.ostation` share this one window; every test that edits runs once on the demo station and once with a backup open.
- Every string in `i18n.rs`; no "→", "▸", curly quotes or "²" in them.

### Checks in CI (N1, N3)

- `cargo fmt --check`, `cargo clippy -D warnings` and `cargo test --workspace` already run in `.github/workflows/ci.yml` on `windows-latest`, `ubuntu-latest` and `macos-latest`: every Rust unit test of this stage runs there on all three, except the `#[cfg(windows)]` job-object tests (`windows-latest` only).
- Python-gated tests (`tests/ext_runtime.rs`, `tests/ext_offline.rs`, `tests/ext_sdk_python.rs`, `tests/ext_authoring.rs`): M8-4a2-1 adds one step to `ci.yml` that provides a Python >= 3.10 (for example the `actions/setup-python` action) and sets `OPENSTATION_PYTHON` on all three systems; CI never sets `OPENSTATION_TEST_SKIP_PYTHON`. `ci.yml` is REL-b's file: one added step, no other `ci.yml` change in the same wave.
- Network-gated tests (`managed_runtime_installs_into_a_temp_folder`, then `adopted_runtime_runs_offline` on the runtime it just made): a separate CI job with `OPENSTATION_TEST_NETWORK=1` (manual or scheduled, not every push, because it downloads uv, CPython and ruff) on `windows-latest`, and on `ubuntu-latest` / `macos-latest` once REL-c2's curl transport has landed. Added by M8-4a4.
- Not in CI: the launcher's `smoke` and `doctor`, screenshots (`--demo-menu ext`, `extpanel`), the manual install into the real folder, the VS Code debugger attach. Those run on the development PC.
- Before pushing, `cfg(not(windows))` code of `procjob.rs` and `ext/` is checked with cross-target clippy (`x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`, D9).
- A box that depends on a CI run is ticked only with that run's output quoted in progress.md; until then it is [UNVERIFIED].

## Work packages

Order and waves (critic section 5): M8-4a1 (wave 12) -> M8-4a2-1 -> M8-4a2-2 (wave 15, after M8-5b2 in the same lane) -> M8-4a3 -> M8-4b1-1 -> M8-4b1-2 (wave 16) -> M8-4b2 -> M8-4b3 (wave 17) -> M8-4a4 -> M8-4c2 -> M8-4c1 (wave 18). All are App packages (they build `openstation-app`) and run in the A2 lane, one at a time. Each ends with clippy `-D warnings`, `fmt --check`, the launcher's `smoke` and `doctor`, docs and a commit `M8: ...`; CI runs as stated above.

Prerequisites from other briefs: M8-3c1 (`netguard`, wave 9), M2-a3 (`trial_copy`, wave 3), M8-6a1 (`dev.*` hiding, wave 14), M8-5b2 (`events.rs`, `is_reading`, wave 15); REL-c2 (curl transport, wave 10) only for the non-Windows download.

**M8-4a1 - Developer switch and the managed runtime (M).** Depends on M8-3c1.
- Files: `src/ext.rs` (module root, `ExtPaths`, `ExtError`), `src/ext/runtime.rs`, `src/ext/source.rs` (block + TOML subset), `src/settings.rs` (`dev_enabled`, `ext_mode`, `python_path`, `editor`, `ext_disabled`; `net_policy()` maps `dev_enabled` to `Policy.extensions`), `src/api/extcmds.rs`, specs in `api/commands.rs`, `src/ui/ext.rs` (Preferences > Developer first cut, the first-use install card), `src/i18n.rs`, `tests/network_sites.rs` (rows for `ext/runtime.rs`), `crates/netguard` (the `Spawn` variant, if M8-3c1 lacks it).
- Steps: pinned table `UV_VERSION = "0.14.0"` with per-asset SHA-256 (fact 3, all four values), `PYTHON_REQUEST = "3.14"` and `RUFF_VERSION = "0.17.8"` as `// ASSUMPTION:` consts logged in decisions.md; `uv_command`; download through `ai_core::http::system()` with `Purpose::PythonSetup`; `tar.exe` unpack; `uv python install`, `uv tool install`; `base_python`; `env_for` with the block hash; status; netguard checks at every spawn.
- Engine: `dev.enable on=true|false` (Setting); `ext.python action=status|install|update|use path=` (install/update need the window or `yes=true` headless; they are the only network actions, D7); `ext.mode mode=plan|ask|auto` (Setting).
- Tests (unit): `inline_block_reads_like_pep_723` (the spec's regex cases, two `script` blocks -> error, `#` alone, an unclosed block -> ignored, a `[tool.uv]` table with a date value skipped), `openstation_table_and_access` (unknown key -> error, default read), `extension_names_follow_engine_rules`, `uv_assets_and_hashes_per_platform`, `uv_environment_is_contained` (every variable of the list set, `UV_OFFLINE` except for install, `UV_PYTHON_NO_REGISTRY` and `UV_SYSTEM_CERTS` always), `python_lookup_order` (env var > chosen > managed > none, with temp folders), `uv_download_uses_the_python_setup_purpose` (the built `HttpRequest` has `purpose == PythonSetup`), `developer_switch_sets_the_extensions_flag`. Integration, only when `OPENSTATION_TEST_NETWORK=1` (precedent: ai-core): `managed_runtime_installs_into_a_temp_folder` (downloads uv, checks the hash, installs Python and ruff into a temp `ExtPaths`, runs `python -c "print(1)"`, then `uv sync --script` twice on a one-dependency script and records both times, and lists the environment's layout).
- Verify by hand once with the user's OK (network): Preferences > Developer > Install Python into the real folder; record times and sizes in progress.md.
- Docs: decisions.md entry (uv pinned, OpenStation fetches it as an amendment of ADR-013's launcher line (D7), tar.exe, folders, network only on explicit action, PythonSetup purpose, why the base interpreter), architecture.md network sentence, references.md (uv, PEP 723 sources).
- Closes: part of Setup (Developer switch, installs on first use).

**M8-4a2-1 - The extension process, protocol and run loop (M).** Depends on M8-4a1, M8-5b2 (`is_reading` for the interim access rule).
- Files: `src/procjob.rs` (D13; `#[allow(unsafe_code)]`, `#[cfg(windows)]` body), `src/ext/conn.rs` (spawn, pipes, threads, framing via `mcp::rpc`, redacted log), `src/ext/host.rs` (`ExtHost`, start/stop/restart, crash policy), `src/ext/registry.rs` (`DynSpec`, `ExtRegistry`, validation of contributions incl. tool-name collisions with static and extension commands), `src/ext/drive.rs` (run loop, `ExtUi`, `ext::allow` by kind, `ext::reads`), `src/hook.rs` (`AppAutomation.ext`; `trial_copy` clones it), `src/api/extcmds.rs`, `Cargo.toml` (windows-sys features `Win32_Security`, `Win32_System_JobObjects`, `Win32_System_Threading`), `.github/workflows/ci.yml` (the Python step), `tests/network_sites.rs` (row for `ext/conn.rs`). A minimal `sdk/python/openstation/_host.py` + `_rpc.py` + `_registry.py` arrive here (the full SDK in M8-4a3). Headless entry points (`--exec`, `--script`, `--mcp` headless, `--serve`) start an `ExtHost` when the Developer section is on in the settings they read.
- First step: spawn the WindowsApps `python` alias with piped stdio from a test and read a line back; then the same with the path it prints as `sys.executable`; record which one stays inside a job (`IsProcessInJob` is in the same module, fact 22 line 8). If the alias fails, require `OPENSTATION_PYTHON` to name a real `python.exe` and note it.
- Engine: `ext.list`, `ext.enable name=`, `ext.disable name=`, `ext.reload name=|@all`, `ext.run line=<x.... text | panel ext panel button>` (drives the run on the live automation here; on a copy from M8-4b1-2 on), `ext.log name= lines=`.
- Tests (Rust unit, no Python): `framing_handles_split_and_long_lines`, `responses_route_by_id_with_callbacks_between` (an in-memory fake peer over `Read`/`Write`), `contributions_validate` (bad names, digits, keys that are Python keywords, kinds, tabs, icons, duplicate commands, two commands with the same tool name, a name over 64 characters), `extensions_cannot_call_hidden_or_recurse` (also `undo`, `redo`, `apply`, `hook.*`), `read_access_refuses_edits`, `extension_access_follows_the_command_kind` (Setting and Controller refused, File asks, against `Spec.kind` or the interim rule). Windows (`windows-latest` in CI): `job_object_kills_the_child_on_close` (spawn `python -c "import time; time.sleep(60)"` into a `ProcJob`, drop it, the child is gone), `job_object_kills_grandchildren` (the child starts `python -c "import time; time.sleep(60)"` itself and prints its pid; after dropping the guard both pids are gone), `killing_one_extension_leaves_the_other` (two jobs; terminate one; the other answers). Integration (`tests/ext_runtime.rs`, Python gate below): handshake reports contributions; `--exec "ext.run line=x.demo.hello"` headless; crash -> traceback text in the error and the next call starts it again; a hang + cancel -> killed within 4 s; three crashes -> stopped; a secret registered with the Redactor and printed by the extension appears masked in its log. `tests/ext_offline.rs` (one `#[test]`): `routine_starts_are_offline`.
- Python for tests: the tests use `OPENSTATION_PYTHON` or `python` on PATH and a temp `ExtPaths`; with neither they fail with a message naming `OPENSTATION_PYTHON`, unless `OPENSTATION_TEST_SKIP_PYTHON=1` is set (then they print that they did not run, and progress.md must say so). Record this gate in decisions.md (it is not `#[ignore]`). CI provides a Python on all three systems.
- Docs: decisions.md entry for `procjob.rs` (second `unsafe` module, features, one job per child, reused by M8-5b4 and M8-6a2).
- Closes: part of Contributions (a crash shows the traceback and leaves OpenStation running; Cancel stops a hang).

**M8-4a2-2 - Commands defined at run time in the engine and the tool layer (M).** Depends on M8-4a2-1, M8-6a1 (`dev.*` hiding rule in `agent.rs`).
- Files: `src/api.rs` (`SpecRef`, `lookup`, `all`, dispatch of `x.*`, `help`/`complete` signatures), `src/agent.rs` (`spec_of`, `tools(ext)`, hidden/always-asks additions, `is_reading` false for `x.*`, `Next::Extension`), `src/mcpserve.rs`, `src/assistant/session.rs`, `src/ui/aiwin.rs` (the new arm), `src/ui/console.rs`, `src/ui/tasks.rs`.
- Engine: `x.<ext>.<name>` callable from `api::run`, `run_script`, the Command line, `--exec`, MCP (window and headless) and the assistant.
- Tests: `dynamic_commands_in_help_complete_and_tools` (`help`, `complete("x.gr")`, `agent::tools(Some(reg))` lists `x_grid_tools_make_grid` with its schema, `agent::tools(None)` does not), `next_extension_only_with_a_window` (window env -> `Next::Extension`; headless env -> a reply after a synchronous run), `extension_commands_are_never_reading`, `every_next_match_handles_extension` (each match site answers an `x.*` call without panicking). Integration (`tests/ext_runtime.rs`): `--exec "x.demo.hello"` headless by its own name; a headless MCP `tools/call` of `x_demo_hello`.
- Closes: part of Contributions (a command callable from the command line, scripts, MCP and the assistant).

**M8-4a3 - The SDK with typed calls and stubs (M).** Depends on M8-4a2-2.
- Files: everything under `sdk/python/openstation/` listed above, `sdk/python/tests/`, `src/ext/stubs.rs` (generator), `src/ext/sdkfiles.rs` (embedded copy + writing `ExtPaths.sdk` + `pyrightconfig.json`), `tests/ext_sdk_python.rs`.
- Engine: `ext.stubs path=` (writes `commands.py` and `commands.pyi`), `ext.guide`.
- Tests: Rust `generated_sdk_is_current` (compares the checked-in files with `generate()` through `compare_or_bless`, D18), `keywords_are_escaped` (`from` -> `from_`, `import` -> `import_`), `every_callable_command_has_a_python_call` (count equals `api::specs()` minus hidden minus the refused ones; fails when a new static command is added without regenerating). Python: the suite above (about 25 tests). Rust `ext_sdk_python.rs` runs the suite and quotes its summary line; it fails if the suite reports any failure or error. Runs in CI on all three systems.
- Docs: `sdk/python/openstation/GUIDE.md` (with the event table), docs/USER_GUIDE.md "Extensions" section.
- Closes: the SDK box.

**M8-4b1-1 - Journal: a backup step inside one undo batch (S).** Depends on M8-4a2-2 (ordering only). Needs the user's OK (question 2). Its tests must pass before anything else lands on journal.rs (critic F8).
- Files: `src/journal.rs` (`join_since`, recursive counting in `sync_cell`, nested `drop_last`, `record`'s retain).
- Tests: `journal_joins_station_and_backup_steps` (a station part move and a backup target edit joined with `join_since`; undo restores both, redo again, the backup's own undo afterwards), `station_edit_after_undoing_a_mixed_batch` (the redo is dropped as a whole, no bare `CellRedo` is re-added by `sync_cell`), `sync_cell_counts_nested_backup_steps`, and the existing journal and backup-edit tests unchanged.
- Closes: nothing alone (prerequisite of the Undo box).

**M8-4b1-2 - Runs on a copy, modes, Keep / Undo (M).** Depends on M8-4b1-1.
- Files: `src/ext/run.rs` (`run_on_copy` on `trial_copy`, `keep`), `src/agent.rs` (`Preview.copy`, `apply` keeps it), `src/ui/ext.rs` (run card with Keep / Undo and the 3D overlay; question cards for `ui.ask` and for File-kind commands an extension asks for), `src/ui/tasks.rs` (`station_busy`, extension runs as tasks with Cancel), `src/ui/aiwin.rs` (Plan/Ask/Auto for `Next::Extension`), `src/api.rs` and `src/api/extcmds.rs` (headless runs on a copy kept at once).
- Engine: the mode from `ext.mode` applies to `x.*` run from the window (ribbon, menus, panels, Command line). Headless runs keep at once and say so.
- Tests: `keep_refuses_after_a_change_meanwhile`, `keep_does_not_reset_the_view` (`Outcome.reloaded` false, camera unchanged), `cancel_and_crash_leave_the_station_unchanged`, `plan_mode_client_gets_changes_only`, `ask_card_lists_moves_and_new_things` (the `Changes` rows), `apply_of_an_extension_preview_runs_it_once` (a counter file written by the extension shows one run), `read_extension_cannot_edit_even_through_scripts`, `a_run_that_edits_station_and_backup_is_one_undo_step`.
- E2E: SC-M8-21 steps 5-7.
- Closes: the Undo and trying box.

**M8-4b2 - Ribbon buttons, menu items, events, hot reload, Developer tab (M).** Depends on M8-4b1-2, M8-5b2 (`events.rs`).
- Files: `src/ui/ribbon.rs` (`RibbonTab::Developer`, filtered tabs, extension groups), `src/ui/icons.rs` (`Icon::Extension`, the name table), `src/ui/objmenu.rs` (`ext_menu_items` + the six menus and their callers in tree, Browser, 3D context) for `ExtItem`s, `src/ext/watch.rs` (mtime polling with debounce), `src/ext/events.rs` (SDK name to `EventKind` mapping; dispatch from the bus), `src/ui/ext.rs` (event dispatch with throttle), `src/ui/dock.rs` (`DockPanel::Extensions` with the extension list and Logs; panels come in M8-4b3), `src/ext/open.rs` and `tests/network_sites.rs` (row for the editor spawn).
- Engine: `ext.new name= access= file=` (template or a copied file, opens nothing), `ext.open name=`.
- Tests: `ribbon_entries_go_to_named_tab_and_group`, `menu_items_pass_every_selected_name`, `sdk_event_names_map_to_the_bus`, `events_are_throttled_and_not_raised_by_extension_runs`, `reload_on_save_replaces_commands` (write the file, bump the mtime, poll, the new command exists and the old one is gone), `import_error_keeps_extension_listed_broken`.
- Screenshots: `--demo-menu ext` (Developer tab with an extension's button, the Extensions section), once with the demo station and once with a backup open.
- Closes: part of Contributions (ribbon button, menu item, event handler, hot reload).

**M8-4b3 - Panels with fields and picking in 3D (M).** Depends on M8-4b2.
- Files: `src/ui/ext.rs` (panel cards, field widgets, table editor), `src/ui/extpick.rs` (`ext_click`, face side detection), `src/ui.rs` (click chain; the only structural `ui.rs` change of this stage), `src/ext/drive.rs` (`ui.ask` with pick fields through the window).
- Tests: `number_fields_take_arithmetic` (`100/3`), `pick_kinds_return_their_values` on the demo station (synthetic pixels from the camera, like the measure tests: a target, the table, the table's top face with `side = "top"`, a point), `panel_button_runs_as_one_undo_step`, `ask_with_pick_from_a_running_command`. Where M2-a5's headless harness (`ui::testkit::Headless`, critic S12) can drive the panel, use it before falling back to screenshots.
- E2E: SC-M8-21 complete; screenshots `--demo-menu extpanel` (panel with a picked face highlighted).
- Closes: the Contributions box (with M8-4a2-1, M8-4a2-2, M8-4b2).

**M8-4a4 - Offline from the transfer archive (S).** Depends on M8-4a1 (and the manual install of M8-4a1).
- Files: `scripts/openstation.ps1` (`pack --with-python`, `--with-extensions`, TRANSFER.md lines), `openstation.sh` (same flags, `.tar.gz`; both scripts in the same package, critic F18), `src/ext/runtime.rs` (`adopt_offline`, discovery next to the program), `src/ui/ext.rs` ("Use the Python carried with this program"), `.github/workflows/ci.yml` (the network-gated job).
- Verification (development PC, after M8-4a1's install): copy `runtime/` to a scratch folder, point `ExtPaths.runtime` at it, set `UV_OFFLINE=1`, start an extension that depends on a package already in the cache (base interpreter from the copy + the copied environment's site-packages); then build the archive with `--with-python`, unpack it in a scratch folder with `tar.exe -xf`, record the longest path, run the program from `bin/windows-x64/`, adopt the runtime, run the same extension with `UV_OFFLINE=1` enforced by OpenStation; then change its block (add a dependency already cached) and check `uv sync --script` succeeds offline from the copy. Record what was run. If any step fails, switch to the `--mirror file://` route (fact 6) with the archive kept in `python-cache/` and record what uv needed.
- Tests: `carried_runtime_is_found_next_to_the_program`, `adopted_runtime_runs_offline` (opt-in, needs the populated runtime: `OPENSTATION_TEST_RUNTIME=<folder>`; the CI network job sets it to the runtime it just installed).
- Closes: the rest of Setup (offline from the transfer archive).

**M8-4c2 - `.osext` export/import, logs, Open in editor, debugger (M).** Depends on M8-4b2.
- Files: `src/ext/osext.rs`, `src/api/extcmds.rs`, `src/ui/ext.rs` (Export/Import in Preferences and the Developer tab, trust card on import; "Start with debugger"), `src/ext/host.rs` (`--debug-port` restart), `sdk/python/openstation/_host.py` (debug start), `crates/netguard` (the `ExtDebug` variant, if M8-3c1 lacks it), `tests/network_sites.rs`.
- Engine: `ext.export name= path=`, `ext.import path=` (trust card; headless needs `yes=true`), `ext.uninstall name=` (moves to `.removed/`), `ext.debug name= port=`.
- Tests: `osext_round_trip_keeps_files_and_hashes`, `osext_import_refuses_escapes_bombs_and_bad_hashes` (absolute path, `..`, 501 files, 51 MB, changed byte), `export_leaves_out_venv_and_caches`, `debug_start_passes_a_loopback_port_to_debugpy` (a fake `debugpy.py` in a temp site-packages records its call arguments to a file: host `127.0.0.1`, the given port, then the wait), `debug_refused_without_debugpy`, `debug_needs_a_permit` (without `permit_once` the start is refused with the guard's sentence).
- By hand once (network for `debugpy`, with the user's OK): VS Code attaches to an extension on the development PC and stops at a breakpoint; screenshot in progress.md; [UNVERIFIED] until then.
- Closes: part of Assistant authoring (export and import as one file); the milestone's section 4 line on logs, editor and debugger.

**M8-4c1 - The assistant writes, checks, tests and installs an extension (M).** Depends on M8-4a3, M8-4b1-2, M8-4c2 (install path shared); uses the stage 2 assistant as it is.
- Files: `src/api/extcmds.rs` (`ext.new code=`, `ext.check`, `ext.test`, `ext.install`), `src/ui/ext.rs` (code view in the cards: monospace, line numbers, scroll; access and dependencies), `src/agent.rs` (always-asks additions take effect), `src/agent/primer.md` (two lines: extensions exist, call `ext.guide` first), `tests/network_sites.rs` (rows for the `_check.py` and ruff spawns).
- Tests (`tests/ext_authoring.rs`, scripted provider as in `tests/assistant_chat.rs`, Python gate as M8-4a2-1): `assistant_drafts_checks_tests_and_installs` (scripted turns: `ext.guide`, `ext.new code=...`, `ext.check` -> clean, `ext.test` -> approval card -> Allow -> pass, `ext.install` -> trust card -> Install, then `x.<name>.<cmd>` through the tool layer changes the station by one undo step); `draft_code_never_runs_without_approval` (the draft writes a marker file at import; Skip on `ext.test` and `ext.install` leaves no marker, no process started and nothing installed; `ext.check` leaves no marker and no `__pycache__`); `check_reports_syntax_errors_with_lines`; `lint_skipped_row_without_ruff` (`OPENSTATION_RUFF` pointing at a missing file).
- Closes: the Assistant authoring box (with M8-4c2).

### E2E scenarios (SC-M8-20..22, fixed by D30)

```
SCENARIO SC-M8-20: Developer section, managed Python and the SDK
  GIVEN  a temp profile with the Developer section off and no runtime
  WHEN   dev.enable on=true; ext.python action=status; (opt-in network) ext.python action=install yes=true;
         the SDK suite runs; ext.stubs writes the stubs
  THEN   status names what is missing and the first-use card is offered in the window; with network, uv's hash
         matches the pinned one, Python 3.14 and ruff are in the temp runtime and nothing outside it changed (no
         registry entry, nothing on PATH); the SDK suite passes; the stubs equal the checked-in ones
  TAGS:  M8 extensions runtime sdk
```
```
SCENARIO SC-M8-21: One extension adds a command, a button, a menu item, a panel with picking and an event handler
  GIVEN  the demo station, the Developer section on, a test Python, extensions/grid-tools.py (access edit) with
         @command make-grid (ribbon home/Holes, menu part), @panel with a face pick and a button, @on("selection")
  WHEN   1 `x.grid-tools.make-grid part=Table count=2` from the Command line, a script and an MCP client;
         2 the ribbon button; 3 the part menu on Table; 4 the panel: pick Table's top face, press Make;
         5 select two targets; 6 Ask mode run, Keep, then another run, Undo; 7 one Ctrl+Z;
         8 save the file with a second command; 9 a command that raises; 10 a command that loops, Cancel;
         11 steps 1 and 6 again with a backup open
  THEN   each run adds 4 targets in one undo step; the menu run acts on every selected part; the pick gives
         side "top"; the handler's notification appears; Ask shows the rows and highlights before Keep and Undo
         drops them; one Ctrl+Z removes a whole run; the second command exists within 2 s of the save; the raise
         shows the traceback and OpenStation keeps running; Cancel ends the loop within 4 s with the station
         unchanged; with OpenStation's process ended the extension process is gone (job object); with a backup
         open the same runs work in the same window
  TAGS:  M8 extensions contributions undo
```
```
SCENARIO SC-M8-22: The assistant writes an extension; export and import as one file
  GIVEN  the demo station, a scripted provider, the Developer section on, a test Python
  WHEN   the assistant drafts, checks, asks to test (Allow), asks to install (Install); then ext.export, ext.uninstall,
         ext.import of the .osext (Install)
  THEN   no extension code ran before Allow (no marker file); check rows are clean; tests pass on a copy and the
         station is unchanged by them; after install the new command changes the station in one undo step; the
         import restores the same files with the same hashes and the same commands
  TAGS:  M8 extensions authoring sharing
```

### Docs to update (each package as it lands)

`docs/milestones/m8-ai.md` (tick boxes with what was verified), `docs/decisions.md` (stage 4 entry: folders, pins as ASSUMPTIONS, OpenStation fetches uv (ADR-013 amendment, D7), tar.exe, network on explicit action and the netguard purposes, base interpreter + site-packages, `procjob.rs` (D13), protocol, access rules by command kind, Python test gate, `.osext` format, debugpy assumptions), `docs/architecture.md` (network sentence; `sdk/python`; `procjob.rs`), `docs/references.md` (uv, PEP 723, typing spec, job objects, debugpy once read), `docs/USER_GUIDE.md`, `docs/roadmap.md` (feature to scenario ids), `docs/progress.md`, `CHANGELOG.md`, `e2e/scenarios/README.md`.

## Risks and what stays [UNVERIFIED]

- uv's reuse of script environments, the environment layout, and a copied runtime working offline (Assumptions): each has a verification step and a fallback; the CI network job checks install and offline adoption on `windows-latest`; until a run is quoted, "offline from the transfer archive" stays unticked.
- uv behind a PAC or authenticated company proxy: uv does not use WinHTTP; [UNVERIFIED], the install card shows uv's error and `HTTPS_PROXY`.
- Mixed station-and-backup undo batches touch `Journal::sync_cell`, which every backup edit goes through. M8-4b1-1's tests must pass before anything else lands on it; ask before changing its semantics beyond nesting (question 2).
- Swapping a copy in after a long run is cheap, but `scratch()` clones meshes and the backup; measure a no-op extension command round trip (window, debug and optimized) and record it; target under 150 ms warm, process start under 1 s without `uv sync`.
- Python's own reach: an extension can read files and use the network; the access rule covers only the station. Said in the trust text, not enforced; netguard sees only the spawn, not what the Python child does.
- `ruff` and Python installation need network once: verified by the CI network job and, on the development PC, only after the user agrees to the download.
- macOS/Linux behaviour (no job object, curl transport from REL-c2, paths, launcher): checked by CI runs on `ubuntu-latest` and `macos-latest`; [UNVERIFIED] until a run is quoted; the Windows-only `unsafe` is behind `#[cfg(windows)]`.
- The debugger attach relies on debugpy calls not yet read from its documentation (Assumptions); the automated test uses a fake module, the real attach is a manual check.
- Live use with Claude Code calling an `x.*` tool: [UNVERIFIED] until M8-live.
- MCP clients are not told when extension tools change (`notifications/tools/list_changed` is not sent); they see new tools on their next listing. Open item, outside the acceptance boxes.

## Questions for the user

Settled since the research (D7): network only on Install / Update / library approval with routine starts forced offline, and OpenStation itself (not the launcher) downloads the pinned, hash-checked uv.

1. **Carrying the runtime in the transfer archive.** With `--with-python` the archive carries CPython with its bundled libraries (their licence texts included) and the cached Python packages of your extensions; your extensions themselves only with `--with-extensions`. You approved the PSF licence; are the bundled libraries' licences (mostly permissive, the GPL ones excluded by the build) acceptable for that archive? Recommendation: yes, flags off by default (the runtime is large and the archive is rebuilt after every app build). (Asked as part of the critic's Q7.)
2. **Undo across station and backup.** One undo step for a run that changes both the station and the opened backup needs the journal to hold a backup step inside a batch (journal.rs, used by every backup edit since M7). Approve this change inside openstation-app? Recommendation: yes, with the new tests first (M8-4b1-1). (The critic's Q14.)
   Fallback if declined: M8-4b1-1 is dropped and a run that changes both the station and the backup leaves two undo steps (station, then backup), labelled with the same run name; the Undo box then cannot be ticked for that case and the box is reported as open for it, not reworded.
3. **The managed Python version.** Pin `3.14` (newest stable line uv offers by our pin, Windows 10 or newer)? Recommendation: 3.14, with Preferences able to choose another Python. (Part of the critic's Q7.)
4. **For the project lead: two netguard purposes.** This stage needs a recorded, always-allowed local-spawn purpose (`Spawn`, named in D6) and a permit-based `ExtDebug` purpose for the debugger listener. M8-3c1's enum lists neither; may the first package here that needs one add it to `netguard` (one variant and one rule line each)?

## Reconciliation notes

- D6 (netguard, pending): new section "Network and processes" with every site, its `Reach` and purpose; `PythonSetup` on the uv download request and online uv runs; `Settings::net_policy` maps the Developer switch to `Policy.extensions`; `tests/ext_offline.rs`; fallback module in ai-core in one line.
- D7: questions 1 and 2 removed as settled; `install`, first use and library approval rewritten as the only network actions; M8-4a1 records the ADR-013 amendment.
- D8 (pending): macOS/Linux download through REL-c2's curl transport, fallback ureq; Assumptions and Risks reworded.
- D9: cross-target clippy for `cfg(not(windows))` code before pushing.
- D11: uv hash check keeps the existing `backup::sha256` (no new copy); `codec::sha256` if that crate exists.
- D12: `.osext` import named as a malformed-input target for REL-a3.
- D13 / C21 / S10: `src/ext/job.rs` replaced by the shared `crates/openstation-app/src/procjob.rs` with a concrete API, created by M8-4a2-1, reused by M8-5b4 and M8-6a2; windows-sys features kept at three (fact 22).
- D14 / C20 / S11: the stage's own event list removed; extensions subscribe to M8-5b2's `events.rs`; SDK-name mapping table; `sdk_event_names_map_to_the_bus` test; M8-4b2 depends on M8-5b2.
- D15 / C23 / S17: `ext::allow` derived from the command kind (Read, Edit, File, Setting, Controller) with an interim rule; kinds given to every `ext.*` command and to extension commands; `x.*` never `is_reading`.
- D16 / S13: extension log lines pass through `Redactor::scrub`; integration check added.
- D18 / S14: `generated_sdk_is_current` uses `compare_or_bless` with `OPENSTATION_BLESS=1`.
- D28: `ext.*` and `dev.enable` stay this brief's; `dev.*` hiding follows M8-6a1's rule; no other owner's name reused.
- D30: scenario ids SC-M8-20..22 marked final; "renumber" note removed.
- U5: debugger step added to M8-4c2 (`ext.debug`, debugpy from the extension's own dependencies, 127.0.0.1, `ExtDebug` permit, fake-module tests, one manual attach).
- N1: development-PC details, a Python version on that PC, "this PC" wording and a registry path under a home folder neutralised.
- N1 / N3: new section "Checks in CI" (which tests run on which runner, Python step in ci.yml, network-gated job); [UNVERIFIED] items now name CI as the way to verify.
- F4: `AppAutomation.ext` added once, `run_on_copy` and copies use M2-a3's `trial_copy()`.
- F6: `SpecRef` lands in M8-4a2-2 before M8-ev1's audit reads `api::all()`.
- F8: journal nesting split out as M8-4b1-1, needs the user's OK, tests first.
- F17 / F19 / F20 / F22: assistant session, mcpserve.rs, ui/tasks.rs and Cargo.toml edits placed in M8-4a2-1/-2 and M8-4b1-2 in the A2 lane waves 15-16.
- F18: M8-4a4 edits both launcher scripts in one package.
- F5: the click-chain change in M8-4b3 is this stage's only structural `ui.rs` edit.
- Waves (critic section 5): order and wave numbers stated; prerequisites from other briefs listed.
- Size rule: M8-4a2 (L) split into M8-4a2-1 and M8-4a2-2, M8-4b1 (L) into M8-4b1-1 and M8-4b1-2; every package names what it closes and that it builds the app.
