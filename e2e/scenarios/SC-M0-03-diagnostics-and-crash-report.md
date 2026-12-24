# SC-M0-03 — Diagnostics bundle and log (crash report to follow)

**Milestone:** release work under M0 (quality bar: "Diagnostics-bundle export (log tail + station summary + versions) for support"). Package REL-a1 writes the diagnostics half; REL-a2 adds the crash-report half to this scenario.

**Automation:**
- `crates/openstation-app/tests/diagnostics.rs` (the one test binary that installs the process's logger, in memory; the diagnostics folder is a scratch folder; the AI settings use `AiSettings::with_store` with a memory store):
  - `sc_m0_03_diagnostics_bundle_is_complete_and_redacted`: GIVEN the demo station with a simulation run and an engine call carrying `key=sk-planted-123` (and status lines naming a file under the home folder, a file on a drive outside every known folder, and a target with its coordinates), WHEN `diagnostics`, `diagnostics.save path=<scratch>/d.txt` and the same with `names=true`, THEN the file holds the version line, the robot and the station's counts, the simulation line and the last log lines (the run's start and end, the call by its outline, its failure; without `names=true` the routine shows as `‹…›` and the status lines and the failure's details as "left out"; with it the call masked with why it failed and the status lines with base names and `#` for numbers), AND neither file contains the home folder, the outside folder's names, the coordinate or `sk-planted-123`.
- `crates/openstation-app/tests/ui_headless.rs` (the window without a window): `sc_m0_03_log_detail_and_diagnostics_in_the_window_for_every_source` — with the demo station and with the synthetic backup open: a real click on Preferences' **Log detail** "debug" runs `log.level level=debug` and the bundle says "log detail: debug"; File > **Open the log folder**, clicked, runs `log.folder` (a verification window keeps its log in memory: it names no folder and starts nothing); File shows **Save diagnostics…**; `diagnostics.save` writes the same sections for both sources.
- `crates/openstation-app/tests/script_output.rs`: `script_output_never_shows_a_key` ends its `--exec` run (log detail debug) with `diagnostics.save`; the bundle holds the call by its outline `ai.key (provider, key)` and no file of the temporary profile holds the planted key. `serve_log_never_shows_a_key`: `--serve` writes its run's log file under the profile's settings folder; the failed call is there by its outline and, in its details, masked, and neither the planted key nor the local API's key is in any log file.
- Unit tests: `diag::log` (`ring_keeps_the_newest_lines`, `log_file_stops_at_its_cap_with_a_last_line`, `only_ten_run_logs_are_kept`, `external_targets_filtered_to_warn`), `diag::tests::utc_text_formats_known_instants`, `diag::redact` (`registered_secrets_are_scrubbed_first`, `home_folder_becomes_tilde`, `paths_become_base_names`, `secret_arguments_are_masked`, `bearer_tokens_are_masked`), `diag::bundle` (`bundle_has_versions_station_counts_and_log_tail`, `names_only_when_asked`, `named_log_text_only_when_asked`, `no_full_paths_in_bundle`, `bundle_reports_the_assistant_switch_and_network_counts`, `bundle_never_reads_the_key_store`, `headless_bundle_reads_settings_and_logs_of_its_folder_only`), `api::diagcmds` (`diagnostics_commands_have_their_kinds`, `diagnostics_save_always_asks`, `the_commands_work_without_a_window_and_check_their_values`), `settings::tests::the_log_level_is_kept_between_runs`; `network_sites::every_network_site_is_guarded` with the log-folder opener listed.

## User goal

When something goes wrong, give support what it needs to help (versions, system, settings, what was open, what the program logged) without giving away keys, folder names or the station's contents, and only when the user decides to.

## Scenario

1. **The log.** Every run of the window, `--serve` and `--mcp` writes its own log file in the settings folder's `logs` folder (`openstation-<date>-<time>-<process>.log`, the ten newest kept, each at most 5 MiB). Smoke runs, `--script` / `--exec` and tests keep it in memory. Lines: `YYYY-MM-DD HH:MM:SS.mmm LEVEL target: message` in UTC: the start (version, build, system), status-bar lines, every engine command by its outline (its argument names, at detail debug) and every failure (the outline, and the call masked with why in `api.detail`), background tasks, the start and end of simulations, MCP sessions, assistant requests and how they ended (never their words), and the warnings of the graphics libraries. Every path is cut to its base name (below the home, settings or temporary folder: `~/…/name`).
2. **How much.** Preferences, **Log detail**: error, warn, info (default), debug, trace or off; or `log.level level=debug`; or the variable `OPENSTATION_LOG=debug` for one run.
3. **Look at the bundle.** `diagnostics` (or `diagnostics names=true lines=1000`) shows the bundle: versions; system and graphics adapter; settings (theme, size, mouse, the local API, MCP, "Use the assistant", what AI clients may do, the log detail, how many AI providers); the network guard's switches and counts; what is open (counts, the program's build, the last simulation); crash reports; the last lines of this run's log and of the run before.
4. **Save it.** File > **Save diagnostics…** proposes `openstation-diagnostics-<date>-<time>.txt`, or `diagnostics.save path=…`. An AI client is always asked before it writes the file.
5. **Find the log.** File > **Open the log folder** (`log.folder`) shows the folder in the file manager; without a window `log.folder` names it as `<config>/logs`.

## Expected

- **Nothing secret.** Every line, in the log and in the bundle, loses every key and token registered in the run, the values of secret arguments (`key=`, `token=`, `authorization:`, `x-api-key:` …) and bearer tokens; the settings, temporary and home folders become `<config>`, `<temp>` and `~`.
- **Nothing of the station unless asked.** Counts only; names of parts, paths, routines, modules and the file only with `names=true`; never a full path or a coordinate. In the log sections, the status bar's lines and the details of failed commands are "left out" and routines and task labels show as `‹…›` unless `names=true`; with it they show with every number as `#`.
- **Nothing sent.** The bundle is a file on this computer, made when the user asks; no command sends it.
- **The same window for every source.** The Preferences row, the menu entries and the bundle's sections are the same with a station and with an opened backup.

## Not covered (honest)

- The crash-report half (a crash report written by a panic hook, `crash.list`, `crash.show`, the next-start card) is REL-a2's; the bundle's crash section counts the report files that exist and shows the newest one's time only.
- The real Windows file manager opening the log folder is not clicked in a test (a verification window keeps its log in memory); `diag::open_folder` is covered by the network-site scan only.
- The window's log file under the real settings folder and the graphics adapter line are only seen in a normal run of the program, not in a test.
- macOS/Linux: the tests are pure Rust and run in CI there; not run on this PC.
