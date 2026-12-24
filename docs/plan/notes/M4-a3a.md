# M4-a3a notes: the app's I/O model, the `io` section, the `io.*` commands, the facade, golden traces, SC-M4-02

## Changelog

- Simulated I/O can be set up for a station and for an opened backup, and every run uses it: the signal list (a station's own; a backup's EIO.cfg signals plus added ones), scripted inputs ("at 2 s set diReady to 1", "0.2 s after doTorch becomes 1 set diArcOk to 1, from the 2nd time on") and the automatic answer to waits. New engine commands `io.signals [problems=true]`, `io.signal.add|edit|delete`, `io.at`, `io.react`, `io.rules`, `io.rule.delete`, `io.answer`, `io.trace`, `io.value`; each change is one undo step on every listed signal and is saved in the station file's new optional `io` section (no new format version; files without I/O keep their bytes).
- A backup's runs now carry its EIO.cfg signals with their types (and `-Default` start values): a program that writes an input, or uses a signal of another type than the instruction takes, now stops with the virtual controller's error where it ran before; `io.signals problems=true` lists such signals beforehand. Names missing from EIO.cfg still run, with a note in the log.
- `io.signals` also checks `SetDO`, `PulseDO`, `SetAO`, `SetGO`, `ISignalDI` and `ISignalDO` against the signal types, not only `Set`, `Reset`, `InvertDO`, `WaitDI` and `WaitDO`.
- The automation facade: `SetSignal` sets the value a signal starts with in the next run (it was "unsupported"); the `Signal` probe reads that value for a signal the last run never drove.
- Golden traces of four I/O programs (handshake, timeout and retry, pulses, polled waits) and scenario SC-M4-02.

## User guide

Section: Simulation (a new subsection "Simulated I/O", next to the Run tab). There is no I/O tab for the station yet (package M4-a3b); the commands below work in the Command line, scripts, MCP and the local API, the same for a station and an opened backup.

> ### Simulated I/O
>
> A run on the virtual controller needs to know the cell around the robot: which signals exist and how the cell answers the program's outputs. OpenStation keeps this with the station (it is saved in the `.ostation` file) and every run uses it, in the window and without one.
>
> **Signals.** `io.signals` lists them: type, the value each starts with, where it comes from, which instructions use it, and any problem. `io.signals problems=true` lists only the problems: a signal the program uses that is not listed, an instruction on a signal of another type (`WaitDI` on an output, for example), or a scripted input the next run would refuse (one that sets a signal whose type was changed to an output, for example).
> - A station's signals are its own list: `io.signal.add names=doTorch,doLamp type=do`, `io.signal.add names=diArcOk type=di initial=0`. Types: `di`, `do`, `ai`, `ao`, `gi`, `go`; analog signals take `min=` and `max=`, group signals `bits=` (1 to 32, default 23). Once a station has a list, it is the whole set: a program that names another signal does not run. A station without a list takes every name as a digital signal starting at 0.
> - An opened backup's signals are the ones in its `SYSPAR/EIO.cfg`, with their types. Their type is the backup's; `io.signal.edit names=doBeacon initial=1` sets only the value one starts with in OpenStation's runs (EIO.cfg is not changed). You can add signals to them with `io.signal.add`. A name in neither is taken as a digital signal starting at 0, with a note in the run's log.
> - `io.signal.edit names=do* initial=0` and `io.signal.delete names=doA,doB` act on every listed signal (names, `*` patterns, `@all`) in one undo step. Deleting a signal a scripted input uses asks for `rules=true`, which deletes those inputs too.
>
> **Scripted inputs** set inputs, never outputs (outputs are the program's):
> - `io.at t=2 signal=diReady value=1`: at 2 s from the run's start.
> - `io.react when=doTorch becomes=1 after=0.2 signal=diArcOk value=1`: 0.2 s after doTorch changes to 1. `nth=3` answers only the 3rd time, `from=2` from the 2nd time on: a way to make one attempt fail and test the error handler.
> - `io.rules` lists them with their numbers; `io.rule.delete ids=1,3` removes them.
>
> **Automatic answer.** `io.answer s=0.5` answers a wait on a signal that no scripted input sets after 0.5 s (marked as a simulated input in the trace); `io.answer off=true` turns it off, and such a wait then ends the run. A station has it off by default; a backup has it at 0.5 s (the same setting as the Run tab's "answer inputs").
>
> **The last run.** `io.trace` lists every signal change of the last run in time order with where it came from (`program`, `delayed`, `pulse`, `rule <n>`, `answer`) and the trap routines that ran; `io.value signal=diArcOk t=1.8` gives a signal's value at a time of the run.
>
> Every change above is one undo step and applies from the next run.

## Decisions and assumptions

Entries for docs/decisions.md (package M4-a3a). Brief: docs/plan/m4-signals-interrupts.md, section I and package M4-a3a.

1. **The station half of SC-M4-02 runs the station's RAPID code, not `simulate`.** A station's `simulate` (engine, window Simulate, hook) runs the code its paths generate (`program::generate_source`); `rapid.write` on a station turns the RAPID into paths and keeps the text as the station's code, so the scenario's `FOR` loop and error handler exist only in that code. The scenario therefore runs the station's code with the station's I/O as the window's RAPID tab does (`program::simulate_source_with` with `state.io.setup_for_run(None)`) and keeps it as the last run, so `io.trace` and `io.value` read it. Running a station's own code through `simulate` is package M4-d1a's (code-run stations, `run_station`, `station_source`; decision D20); it should switch this half of the test to `simulate entry=main`. The backup half runs through `simulate`, as the brief says.
2. **One source of truth for a backup's automatic answer.** A backup's answer stays `ImportedCell::response_s` (what the Run tab's "answer inputs" setting and station backups' run settings already keep); `io.answer` on a backup changes it as one undo step (new journal step `Step::CellResponse`). `IoModel::answer_s` is a station's only (default off, as before). The `io` section writes a backup's answer only when it differs from 0.5 s: seconds, or `"off"`; loading applies it to the linked backup. When the file links a backup that does not open, the saved answer is left out (it was the backup's; the station's own stays off) with a load note, so it cannot become the station's answer on the next save.
3. **Every backup run carries its EIO.cfg signal list.** `ImportedCell::job` now builds its I/O through `IoModel::setup_for_run` of an empty model: the EIO.cfg rows of the six simulated types with their start values, unknown names accepted (A-M4-U20), the backup's automatic answer. Before, a backup ran with no list (every name digital, starting at 0). Consequence: a program that writes an input, or uses a signal of another type than the instruction takes, now stops with the virtual controller's type error; `io.signals problems=true` lists such uses beforehand. Rows whose EIO.cfg type is none of the six are left out of the run's list (the run takes the name as unknown, with a note) and shown as a problem. A configured start value the signal cannot hold (for example 3 on a digital signal) is not used (the run starts it at 0) and is shown as a problem, so a wrongly read attribute cannot stop a backup from running.
4. **A-M4-U12 (assumption, in code).** `IoSignal::default` reads EIO.cfg's `-Default` attribute; the attribute's spelling is not verified (the system parameters manual on file prints no cfg names; brief U12). `// ASSUMPTION: A-M4-U12` in `imported.rs`. Analog limits and group widths are not read from EIO.cfg (brief U12): EIO.cfg rows have no `min`/`max`/`bits`.
5. **A34 retired.** The signal data types of `Set`, `Reset`, `InvertDO`, `WaitDO` (`signaldo`) and `WaitDI` (`signaldi`) are verified by brief Fact 21 (3HAC050917-001 rev AC pp. 694, 613, 286, 1043, 1037); the `// ASSUMPTION: A34` comment in `imported.rs` is replaced by those sources. `expected_by` also gives `SetDO`, `PulseDO`, `ISignalDO` (`signaldo`), `ISignalDI` (`signaldi`), `SetAO` (`signalao`) and `SetGO` (`signalgo`), the types the virtual controller checks for them (packages M4-a2a and M4-b1a), and `CellBuild::signal_uses` now includes those system procedures (from `inspect::Step::Call::signal`).
6. **Edits are checked item by item, the whole setup at the run.** Each `io.*` edit checks what it adds or changes with the virtual controller's own `IoSetup::validate` (so the sentences are the same as a run's): a start value the signal cannot hold, limits on a digital signal, a rule that sets an output, a negative time, an occurrence of 0. It does not refuse an edit because of other rules (adding the first signal to a station makes its list strict, and an older rule may name a signal not yet added); such a setup is refused by the run, and `io.signals problems=true` names it beforehand: a rule on a name outside a strict station list by its own line, anything else the run's `IoSetup::validate` refuses in the run's own sentence, on the signal that sentence names (or on a line `(scripted inputs)` when it names none).
7. **Undo labels are the command as typed** (masked like the Command line shows it), with no new `i18n.rs` entries: other packages edit `i18n.rs` at the same time, and M4-a3b adds the I/O tab's strings there.
8. **The command module is `api/iocmds.rs`**, after the `*cmds.rs` convention of the other command modules (the brief named `api/io.rs`; the app's model is `src/io.rs`).
9. **Scripted input numbers.** A new rule gets a number above every number in use and above the model's counter, so numbers are not reused while the station is open. The counter is not saved: on load it is the highest saved number plus one (the `io` section keeps the brief's field list). A saved number must be a whole number from 0 to 4294967294 (one below `u32::MAX`, so a number is left for the next rule) and used once; otherwise the file is refused with a sentence naming the field. The next number stops at `u32::MAX` (no overflow), and adding a rule when that number is in use is refused with a sentence naming `io.rule.delete`.
10. **The facade.** `StationOp::SetSignal` runs `io.signal.edit names=<name> initial=<0|1|v>`; a name with `,` or `*`, or one starting with `@` (`@all`), is refused (one signal), an unlisted name gets the command's error, which names `io.signal.add`. The `Signal` probe reads the last run's last value for a signal it drove, else the listed start value, else an error (no run and not listed; or not driven and not listed).
11. **The golden traces** (`crates/openstation-app/tests/m4_signals.rs`, fixtures `tests/fixtures/vc/{handshake,timeout_retry,pulses,waituntil}.{mod,trace}`): the canonical execution log with `Module:line:col` positions, then `-- io trace --` and one `t name value source` line per change with `t` from integer microseconds, then `-- cycle t clean|error --`. Each is compared exactly by a small `compare_or_bless` that writes only under `OPENSTATION_BLESS=1` and names the first differing line; a fixture whose run logs a move is refused (lead note L32), and each fixture is run twice per test and the two texts compared. Written by this package's lane: debug build, virtual controller of main at the package's base commit, Windows.
12. **SC-M4-02's backup module keeps the backup's declarations.** The sample backup's other modules use `tTorch` and `wTable`, declared in its MainModule; the module written there is the scenario's program with those two declarations kept, or the backup would not build.
13. **The `io.*` commands run on the window's thread, also with a backup open.** With a backup open the window sends every changing command to the background on a copy of the backup and puts back only the backup (`ui/tasks.rs`, `in_background`); the I/O model and the undo step would stay in the copy. The `io.*` commands are quick and change `AppState::io` or the backup's automatic answer, not its program, so `in_background` leaves them on the window's thread (the window test in `tests/m4_signals.rs` drives them through the Command line for a station and a backup, undo included).

Public API changes in `openstation-app`: new module `io` (`IoModel`, `RowSource`, `SignalRow`, `SignalLine`, `Use`, `KIND_WORDS`, `kind_of_word`, `word_of_kind`, `fmt_value`, `rule_text`, `source_word`, `uses`, `lines`, `line_text`, `trace_lines`, `value_at`, `to_json`, `from_json`); `AppState::io`, `AppState::set_io`, `AppState::set_cell_response`; `journal::Step::{Io, CellResponse}`; `program::RunControls::io`, `program::simulate_with`, `program::simulate_source_with`, `program::simulate_path_with`; `io::SETUP_LINE`; `io::from_json` takes whether the file links a backup; `ImportedCell::job_with_io`; `IoSignal::default`; `IoSignal` and `IoConfig` no longer derive `Eq` (they hold an `f64`); `api::Kind::Signals`; eleven `io.*` commands.

## Progress

Done:
- `src/io.rs`: `IoModel` in `AppState`, the merged signal list, `setup_for_run` (station: own list, strict when not empty; backup: EIO.cfg rows with start values and overrides, added rows, unknown names accepted, the backup's answer), uses and problems, trace text, value at a time, the `io` section of the station file.
- Every run uses it: the hook's `simulate` (station and backup; the station half tested with a path's hook instructions and a scripted input), the window's station Simulate (at once and in the background), its run of one path (`program::simulate_path_with`), its RAPID tab's Run, and the backup Run tab's runs (background and at once).
- The window's Command line runs the `io.*` commands on the window's thread with a backup open too (decision 13), so their change and undo step are the window's.
- `.ostation`: optional `io` section, no version bump, written only when something is set up; passes through station backups byte for byte (tested).
- Engine: `io.signals`, `io.signal.add`, `io.signal.edit`, `io.signal.delete`, `io.at`, `io.react`, `io.rules`, `io.rule.delete`, `io.answer` (Edit kinds for changes, Read for the rest), `io.trace`, `io.value`; `Kind::Signals` (names, `*`, `@all`, close names on a miss).
- Facade: `SetSignal`, `Signal` probe fallback.
- Golden traces (four, exact on every system), SC-M4-02 scenario file and test.

Stubbed (honest):
- No I/O tab in the window for a station; the backup's existing I/O tab still shows only EIO.cfg and the program's uses (package M4-a3b).
- The tool layer's question for a misspelt signal offers no signal names (`agent::names_for` has no arm for `Kind::Signals`; `agent.rs` is edited by another package now): the command's own error lists the close names.
- The station half of SC-M4-02 runs the station's code through `program::simulate_source_with`, not `simulate entry=main` as the brief writes (decision 1; M4-d1a switches it). The engine's station `simulate` with I/O is tested on its own (`io::tests::station_simulate_carries_the_station_io`: generated code with hook instructions).

[UNVERIFIED]:
- The `-Default` attribute spelling (A-M4-U12): no real EIO.cfg with it was read.
- The golden traces on Linux and macOS: compared exactly by design (sums of the written decimals, no math-library call); first checked by CI after integration.

How to run (results of this lane, Windows, debug build):
- `cargo test -p openstation-app --test m4_signals` gives `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.53s` (the four golden traces, the move guard, SC-M4-02, the window's Command line test).
- `cargo test -p openstation-app --lib -- io:: ui::tasks` gives `test result: ok. 24 passed; 0 failed; 0 ignored; 0 measured; 414 filtered out; finished in 0.08s` (the 18 `io::tests`, the 5 `jsonio::tests` the filter also matches, `ui::tasks::tests::io_commands_stay_on_the_window`).
- `cargo test -p openstation-app` (whole app, after the review fixes): every binary `ok`; the library `test result: ok. 438 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.60s`, `e2e_scenarios` `test result: ok. 46 passed; 0 failed; ...`, `m4_signals` `test result: ok. 7 passed; 0 failed; ...`, `ui_headless` `test result: ok. 20 passed; 0 failed; ...`, 682 tests in all.
- Shown failing on purpose: with the `io.` exception removed from `in_background`, the window test fails with "assertion `left == right` failed: backup / left: 0 / right: 2" (the signals added through the Command line stayed in the background copy). Put back.
- `cargo clippy -p openstation-app --all-targets -- -D warnings`: clean. `cargo fmt --all --check`: clean.
- Shown failing on purpose: a changed line of `handshake.trace` gives "handshake.trace differs at line 19: golden: 0.150001 diGripClosed 1 rule 1 / run: 0.150000 diGripClosed 1 rule 1"; a station list made permissive fails `station_list_refuses_unknown_names_backup_accepts_them` (`left: Accept, right: Refuse`). Both put back.
- The launcher (`smoke`, `doctor`) and the program's `--exec` were not run in this lane (the lane may not use the launcher's shared build folder): [UNVERIFIED] until integration.

## Boxes

none (the brief: these packages close no acceptance box on their own; they are preconditions of M4 box 1, closed by M4-d).

## Roadmap rows

| Feature | Scenario |
|---|---|
| Simulated I/O: signal list (station's own, backup's EIO.cfg plus added rows), scripted inputs (`io.at`, `io.react` with nth/from), automatic answer, `io.*` commands, saved in `.ostation`; `WaitDI \MaxTime` timeout handled by `ERROR`/`RETRY` | SC-M4-02 |
