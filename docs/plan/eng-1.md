# The kind of a command — brief

**Packages:** ENG-1 · **Closes:** nothing by itself; it is the base for decision D15 in [README.md](README.md) · **Written:** 2026-12-23

## What exists

- `crates/openstation-app/src/api.rs`: `pub struct Spec { name, summary, params, edits: bool, run }`. `edits` says the command changes the station or backup (one undo step). The commands are declared in `crates/openstation-app/src/api/commands.rs` (about 100 `Spec` values) and reached through `api::specs()`.
- `crates/openstation-app/src/api.rs` already has `pub enum Kind` for the kind of a *parameter* (Number, Integer, …). The new type must not take that name.
- `crates/openstation-app/src/agent.rs` decides how a tool call is treated from the command's *name*:
  - `hidden(command)`: `mcp.*` and `ai.*` are not offered to AI clients;
  - `always_asks(command)`: a fixed list (`open`, `save`, `import`, `station.new`, `export.backup`, `export.program`, `export.geometry`, `measure.export`) that asks in every mode and is not tried on a copy;
  - `destructive(command)`: names containing `delete` or `uncall`, plus `open` and `station.new`.
- Several briefs add commands and need to say what kind each is: read-only helpers for subagents, saved allow rules, extension access (read, or read and edit), and "anything on a real controller always asks".

## What is missing

A declared kind per command, so that these rules come from the command's own declaration instead of name lists that every new command has to remember to join.

## Approach

1. In `api.rs` add:

   ```rust
   /// What a command does, for permissions and for trying a change on a copy.
   #[derive(Debug, Clone, Copy, PartialEq, Eq)]
   pub enum CmdKind {
       /// Reads the station, the backup or the view; changes nothing.
       Read,
       /// Changes the station or the backup (one undo step).
       Edit,
       /// Changes a setting, the view or the selection; not part of the station file's undo history.
       Setting,
       /// Reads or writes a file, or replaces the station: asks in every mode, never tried on a copy.
       File,
       /// Acts on a controller (virtual or real).
       Controller,
   }
   ```

   and the field `pub kind: CmdKind` on `Spec`.
2. Set `kind` deliberately on every command in `commands.rs`. Rules: a command with `edits: true` is `Edit`; the commands in today's `always_asks` list are `File`; `select`, `select.clear`, `settings.*`, `view.*`, `measure.units`, `measure.frame`, `mcp.*` and the `ai.*` commands that only change preferences or the open chat are `Setting`; `simulate`, `robot.joints`, `robot.home`, `robot.to` and other commands that drive the virtual controller or the robot without changing the saved station are `Controller` when they move or run it and `Read` when they only report; everything that only reports is `Read`. Where a command does not fit, choose the stricter kind and say why in a comment.
3. Keep `edits` as it is (it drives the undo step); add a test that `edits == (kind == CmdKind::Edit)` for every command, or remove `edits` in favour of a method `Spec::edits()` if that turns out cleaner and every use compiles. Either way no behaviour changes.
4. In `agent.rs` derive from the kind: `always_asks` is `kind == File`; a new `pub fn is_reading(spec) -> bool` is `kind == Read` and the command is not hidden; the try-on-a-copy rule and the change cards use `Edit`. `hidden` stays as it is in this package (the `mcp.` and `ai.` prefixes); later packages may make it a declared flag.
5. `destructive` stays name-based in this package; note in a comment that it is a candidate for a declared flag.

## Work package ENG-1 (app, S)

Files: `crates/openstation-app/src/api.rs`, `api/commands.rs`, every other `api/*.rs` that declares a `Spec`, `agent.rs`, and the tests below.

Tests (in the app crate):
- `every_command_has_a_deliberate_kind`: for every spec, `edits` agrees with `kind == Edit`.
- `the_file_commands_are_the_ones_that_always_ask`: the set of `File` commands equals the list `always_asks` had before this package (written out in the test), so the behaviour is unchanged.
- `reading_commands_change_nothing`: run each `Read` command that needs no argument on the demo station through `api::run` and assert the station's undo history and saved-state marker are unchanged.
- The existing suites `api_engine`, `mcp_station` and `assistant_chat` must pass unchanged: this package changes no behaviour a user or an AI client can see.

No scenario file: nothing user-facing changes. Engine commands: none added. Docs: one line in the changelog notes ("internal").

## Risks

- A wrong kind is a permission mistake waiting to happen. When unsure between `Read` and anything else, do not choose `Read`.
- Later packages add commands in the same file; this package lands first in the app lane so they set `kind` from the start.
