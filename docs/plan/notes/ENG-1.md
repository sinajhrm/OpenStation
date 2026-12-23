# ENG-1 — the kind of a command: notes for integration

Package ENG-1 of [../eng-1.md](../eng-1.md). Written 2026-12-23. The integrator moves this content into the shared docs and deletes this file.

## Changelog

Internal. Every engine command now declares what kind of command it is (`Read`, `Edit`, `Setting`, `File` or `Controller`), and the rules for AI clients (file commands always ask, changes are tried on a copy, what counts as reading) follow from that declaration instead of lists of command names. Nothing a user or an AI client sees changes.

## User guide

Nothing user-facing.

## Decisions and assumptions

Entries for `docs/decisions.md` (all follow decision D15 and lead note L2 of the plan):

1. **`api::CmdKind` and `api::Spec::kind`.** `pub enum CmdKind { Read, Edit, Setting, File, Controller }` in `crates/openstation-app/src/api.rs`; `Spec` has the field `pub kind: CmdKind`. It has no default, so a command without a kind does not compile. The type is not named `Kind` (that is the kind of a parameter).

2. **The kinds of today's 99 commands** (set in `api/commands.rs`, with a comment wherever the choice was not obvious):
   - `Read` (11): help, list, get, program.check, measure.list, overview, find, describe, rapid.read, ai.provider.list, ai.chat.list.
   - `Edit` (39): undo, redo, move, place, align, target.create, target.flip, target.spin, target.standoff, target.delete, target.conf, path.new, path.add, path.repeat, path.duplicate, path.reverse, path.delete, path.uncall, plate.program, steps.move, moves.move, rename, paste, path.rename, path.main, path.call, path.orient, path.from-targets, moves.set, moves.delete, shape, workobject.create, object.delete, program.sync, reach.check, autoconf, scale, rapid.write, apply.
   - `Setting` (37): select, select.clear, copy, object.hide, object.show, settings.trace, settings.navigation, view.lines, measure, measure.delete, measure.show, measure.frame, measure.units, frame.work, preview, mcp.serve, mcp.mode, mcp.setup, and every `ai.*` command but the two lists.
   - `File` (8): station.new, open, save, import, export.backup, export.program, export.geometry, measure.export.
   - `Controller` (4): robot.to, simulate, robot.joints, robot.home.

3. **Deviation from the brief: `edits` and the kind agree except for three File commands.** The brief asks for `edits == (kind == Edit)` for every command, and also says that a command with `edits: true` is `Edit` and that the always-ask commands are `File`. `station.new`, `open` and `import` are both: they have `edits: true` and they always ask. They are `File` (so they still ask in every mode and are never tried on a copy) and keep `edits: true` (the window's background-task rule and the wording of `preview`'s refusals read that flag). The rule that is tested is therefore: an `Edit` command has `edits: true`; a `Read`, `Setting` or `Controller` command has `edits: false`; the `File` commands with `edits: true` are exactly `station.new`, `open`, `import`. This matches the rule M8-ev1 plans ("a command with `edits: true` is `Edit`, `File` or `Controller`"). The `edits` field stays; it was not turned into a method.

4. **`agent::always_asks` takes the command, not its name.** It was `always_asks(command: &str)` over a fixed list; it is now `always_asks(spec: &Spec)`, true for `CmdKind::File`. Briefs that write `always_asks(spec.name)` or `always_asks("import.check")` pass the `Spec` instead (`api::find(name)` gives it).

5. **Two new rules in `agent.rs`.** `is_reading(spec)`: the kind is `Read` and the command is offered to AI clients (not `mcp.*` / `ai.*`). `tried_on_copy(spec)`: the kind is `Edit`; the tool call path, the tool descriptions and the change cards use it in place of the `edits` flag. `hidden` and `destructive` are still rules on the name, each with a comment that it is a candidate for a declared flag.

6. **Commands that report but can also change something are not `Read`.** `measure` (keep=true adds a kept measurement), `preview` (it keeps a pending change for `apply`), `copy` (it fills the clipboard), `ai.usage` and `ai.prices` (path= writes a file) are `Setting`; `reach.check` and `autoconf` (apply=true writes configurations) stay `Edit`. A later package that wants a read-only caller to measure or to preview needs a per-call rule (for example "no keep="), not a change of kind.

7. **Commands hidden from AI clients that write a file are `Setting`, not `File`.** `mcp.setup write=`, `ai.chat.export`, `ai.usage path=` and `ai.prices path=` write a file the user names, and `ai.test` / `ai.ask` reach a provider. The brief's test fixes the `File` set to the eight commands that always asked, so these stay out of it; AI clients are never offered them. If a later package offers any of them to AI clients or extensions, their kind has to be looked at again first.

8. **`readOnlyHint` is unchanged, and is wider than `is_reading`.** The MCP tool annotation keeps its old meaning (not an undo step and not a file command), so `select`, `simulate`, `robot.home` and the other `Setting` and `Controller` tools still carry `readOnlyHint: true`. Narrowing it to `is_reading` would change what AI clients are told, which this package must not do. A candidate for the package that reviews the tool list (M8-ev1).

9. **A point for the lead: `simulate` is not reading.** The brief for this package makes `simulate` a `Controller` command, so `is_reading` is false for it. The stage 5 brief (`m8-s5-extras.md`, test `is_reading_matches_the_known_lists`) expects `is_reading` to be true for `simulate`. One of the two has to change before M8-5b1 lands; this package followed its own brief and the rule "when unsure, not Read". The check behind it: with `simulate` marked `Read`, `reading_commands_change_nothing` failed because the run replaced the last simulation and changed the station snapshot (the robot's axes are part of it).

No `// ASSUMPTION:` was added: the package uses no RAPID, RWS, robot or file-format fact.

## Progress

Done:
- `CmdKind` and `Spec::kind`; a kind on each of the 99 commands; `agent::always_asks`, `is_reading` and `tried_on_copy` derived from it; `agent::call`, the tool descriptions and `preview` use them.
- Tests in the app crate (`crates/openstation-app/src/api.rs` and `agent.rs`):
  - `api::tests::every_command_has_a_deliberate_kind`: `edits` agrees with the kind (decision 3), and the kinds the plan names hold.
  - `agent::tests::the_file_commands_are_the_ones_that_always_ask`: the `File` commands are the eight that always asked; each one becomes a file approval in Auto and a report in Plan, and nothing is run or tried.
  - `api::tests::reading_commands_change_nothing`: every `Read` command that needs no value, and today's `Read` commands that need one, run on the demo station after some work; the undo history, the saved-state marker, the station, the selection, the kept measurements, what is hidden, the clipboard, the previews, the last simulation and the settings are as before. The settings are in memory, so no settings file and no key store is touched.
  - `agent::tests::reading_is_the_read_kind_among_the_commands_offered`: which commands are reading, which are tried on a copy, and that a reading command runs at once in Plan.
  - `agent::tests::tools_are_described_as_before_commands_declared_a_kind`: for every tool, the description and the `readOnlyHint` / `idempotentHint` annotations are what the old rules (the `edits` flag and the list of file commands) gave.
- The tests were checked to fail: with `simulate` marked `Read` and `measure.export` marked `Setting`, all five failed with a message naming the command; with `object.show` marked `Read`, `reading_commands_change_nothing` failed on "what is hidden". The kinds were then put back.

Stubbed: nothing.

[UNVERIFIED]: nothing in this package. Not run here: the launcher's `smoke` and `doctor`, and the tests of the other crates (none was changed); both belong to the integration step.

How to run (on Windows, from the repository root):

```
cargo test -p openstation-app --offline --target x86_64-pc-windows-msvc
cargo clippy -p openstation-app --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings
cargo fmt --all --check
```

Results of this session (2026-12-23):

```
unittests src\lib.rs        test result: ok. 268 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.00s
tests\api_engine.rs         test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.09s
tests\assistant_chat.rs     test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s
tests\batch_rename.rs       test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.34s
tests\delete_paste_plate.rs test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.99s
tests\e2e_scenarios.rs      test result: ok. 26 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.43s
tests\lines_measure.rs      test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s
tests\local_api_stop.rs     test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.72s
tests\mcp_station.rs        test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.99s
tests\multi_rename_pattern.rs test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s
```

341 tests of `openstation-app` passed (five of them new); the existing suites `api_engine`, `mcp_station` and `assistant_chat` pass unchanged. Clippy with warnings denied finished without a warning (`Finished dev profile`), and `cargo fmt --all --check` printed nothing.

## Boxes

None.

## Roadmap rows

None (no scenario: nothing user-facing changes).
