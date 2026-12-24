# SC-M8-20 — Developer section, managed Python and the SDK

**Milestone:** M8 stage 4 (Python extensions: the Setup box "The Developer section is switched on in Preferences. The managed Python installs on first use, and offline from the transfer archive." and the SDK box)

This file grows with the stage's packages. Built so far: package M8-4a1 (the Developer switch, the managed runtime, the first-use card). The SDK steps come with M8-4a3, the offline route with M8-4a4.

**Automation (M8-4a1):**
- `crates/openstation-app/tests/api_engine.rs`: `sc_m8_20_developer_switch_and_python_commands` — settings in memory with folders and an environment of the test's own (no Python, no uv): `ext.python` is refused for in-memory settings without them; the status lists "Python: none found", "uv: not installed" and the pins; `ext.python action=install yes=true` is refused while the switch is off with the same sentence the window shows; `dev.enable` turns the setting and the network guard's extensions flag on; `ext.python action=install` without `yes=true` says what it would download, from where and into which folder; `action=update` with nothing installed and an unknown action are refused; no uv file appears and the network guard recorded no Python-setup attempt; `action=use path=` refuses a missing file, takes a file (the status says "chosen in Preferences"), and without a path goes back to OpenStation's own; `ext.mode` keeps plan / ask / auto and refuses other words; `dev.enable on=false` turns the flag off; none of the three commands is offered to AI clients.
- `crates/openstation-app/tests/ui_headless.rs` (the window without a window): `sc_m8_20_developer_section_offers_the_install_card_for_every_source` — with the demo station and with the synthetic backup open: Preferences shows the Developer section; `dev.enable on=true` (the checkbox's command) offers the install card naming uv 0.14.0, with Install; Preferences list "Python: none found" and Install Python…; Not now (clicked with pointer events) closes the card and starts nothing; `ext.python action=install` typed without `yes=true` opens the card again and downloads nothing; switched off, the card goes and Install is refused.
- Unit tests: `ext::source` (`inline_block_reads_like_pep_723`, `openstation_table_and_access`, `extension_names_follow_engine_rules`), `ext::runtime` (`uv_assets_and_hashes_per_platform`, `uv_environment_is_contained`, `uv_download_uses_the_python_setup_purpose`, `install_runs_the_steps_in_order`, `python_lookup_order`, `environment_is_built_once_per_block`, `a_failed_offline_sync_names_the_cache`; a scripted runner and a scripted transport: nothing is started or downloaded), `settings` (`developer_switch_sets_the_extensions_flag`, `developer_settings_round_trip`), `ext` (folders per system, the sandbox), `api::extcmds` (kinds and hiding).
- `crates/openstation-app/tests/network_sites.rs`: the program starts of `ext/runtime.rs` are listed with their purposes (`Spawn`, `PythonSetup`).

## User goal

Switch on Python extensions, get a Python for them without setting one up by hand, and know before anything is downloaded what comes from where and where it goes.

## Scenario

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

1. **Switch on.** Preferences > Developer: tick **Python extensions** (`dev.enable on=true`). The trust text says Python reaches files and the network like any program.
2. **First use.** With no Python found, a card says: OpenStation downloads uv 0.14.0 from GitHub (about 16 MB on Windows), checks it against the SHA-256 it pins, and uv installs Python 3.14 and ruff 0.17.8 into OpenStation's own folder (shown); nothing on PATH or in the registry; behind a proxy uv needs HTTPS_PROXY. **Install** or **Not now**. Nothing is downloaded before Install.
3. **Install.** Install runs `ext.python action=install yes=true` in the background with progress (Downloading uv, Unpacking uv, Installing Python, Installing ruff) and Cancel. Without the window the same command needs `yes=true`.
4. **Status.** `ext.python` (or Preferences) lists the Python extensions start with and where it came from (`OPENSTATION_PYTHON`, chosen in Preferences, managed by OpenStation), uv's and ruff's versions and the pins.
5. **Another Python.** `ext.python action=use path=<python>` (Preferences: Use another Python); `action=use` alone goes back to OpenStation's own.
6. **Mode.** `ext.mode mode=plan|ask|auto` (Preferences: Extension runs).

## Expected

- **Nothing online without the user.** Install and Update are the only actions that reach the network; refused while the Developer section is off; they ask first (the card, or `yes=true`). Every other `uv` call carries `UV_OFFLINE=1`.
- **Contained.** Every folder uv writes to is inside OpenStation's runtime folder; uv reads no configuration file and does not look at the registry or the Microsoft Store's Pythons.
- **The same window for every source.** The section and the card look the same with the demo station and with an opened backup.

## Not covered (honest)

- The real install [UNVERIFIED]: downloading uv, the hash check on the real file, `uv python install 3.14`, `uv tool install ruff==0.17.8`, the two timed `uv sync --script` runs and the environment's layout. The test `managed_runtime_installs_into_a_temp_folder` (`tests/api_engine.rs`) does all of it into a temporary folder, but only with `OPENSTATION_TEST_NETWORK=1`, and has not been run with it yet; the by-hand install into the real folder with the user's OK is still to do.
- The SDK suite and the stubs (M8-4a3); the offline route from the transfer archive (M8-4a4).
- macOS and Linux: the unit and window tests are pure Rust and run in CI there; the uv archive's layout on those systems was not read.
