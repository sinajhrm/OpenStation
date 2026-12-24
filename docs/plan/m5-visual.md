# M5 visual programming: text to rows, palette and browser, corpus round trip, north-star built visually - brief

**Packages:** M5-a, M5-b, M5-c (M5-a1 is folded into M1-a1; M5-b1 is palette metadata on M1-a4's signature table) - **Closes:** "Round-trip guarantee holds on the full M1 corpus of paths." and "The north-star demo's program ([../north-star.md](../north-star.md)) can be built entirely visually and is AST-equivalent to its hand-written original." It also covers the scope bullets that are still open: "Bidirectional sync, strict", "Round-trip guarantee ... (golden-tested)", "Program browser (tasks / modules / routines); instruction palette with parameter forms generated from instruction signatures in `rapid-core`", and "per-move property editing (speed, zone, tool, wobj)". - **Researched:** 2026-12-23

**Checked by a second pass 2026-12-23:** 17 facts confirmed, 3 corrected (Facts 8, 10, 14 completed), 0 moved to unverified; 4 facts added (21-24). Code claims re-read: 6 corrected, 11 added (marked "Second pass" below). Design changes: TRAP is written without `()`, `main` gets a third state (absent), the robot tool is not added to a module taken from code, the retry recipe writes the north-star draft's exact shapes, the engine's silent overwrites are closed, backup tool/wobj edits need new operand spans, and the round-trip test station has no tool.

**Reconciled with the plan 2026-12-23:** the span stripper and the signature table now come from M1-a1 and M1-a4 (D31), the `.ostation` version is taken at integration (D19), M5-a2 and M5-b2 are split into packages that each end compiled and tested, and file order, command ownership, command kinds, window tests, golden helper, CI and public-repository wording follow the decisions of record.

Acceptance 1 (SC-M5-02) is already ticked and must stay green.

## What exists

### The station program model (`crates/openstation-app/src/program.rs`)
- `MoveKind` (52-66): `Joint`, `Linear`, `Circular { via }`. `ProgramRow` (69-79) holds a target id, the kind, and the speed and zone as strings. It has **no tool, no work object and no optional arguments**.
- A path has three parallel lists that `order()` (230-249) interleaves by an `at` index: `rows`, `calls: Vec<PathCall>` (calls of other paths, no arguments, 85-91) and `instructions: Vec<PathInstruction>` (93-102). An instruction is free RAPID text written as it is (`push_path`, 934-947: a `;` is added unless the text ends in `;` or starts with `!`).
- `ProgramPath` (128-143): name, the three lists, `in_main`, `process`. It has no routine kind (always `PROC`), no `LOCAL`, no parameters, no local data and no ERROR, BACKWARD or UNDO section.
- `Program` (394-410): module name, robotware, paths, pinned confs, and `speeds` (name to TCP speed in tenths only).
- `generate_source` (694-836) always writes the same fixed layout: `MODULE`, the robot's tool (`ToolDef::rapid_decl`), declared speeds, `TASK PERS wobjdata` (uframe = the object's world pose, oframe = identity), `CONST robtarget` for **only the targets rows use**, in first-use order, then `PROC main()` (calls of the `in_main` paths), then one `PROC` per path, then `ENDMODULE`.
  - It errors with `NoRows` when no path has a move (699-701).
  - The tool is one per program: the robot's tool, else `tool0` (761-768).
  - The work object comes from the target's frame (`push_row`, 1051-1054).
- Line numbers above are today's. Before M5 starts, M4-d1a adds `RunsFrom { Paths, Code }`, `Program::runs`, `station_source`, `RunConfig` and `run_station` to this file (D20; `docs/plan/northstar.md` section 2), and M4-a3a adds the station's `io` model (`state.io: IoModel { signals, rules, .. }`, `docs/plan/m4-signals-interrupts.md`). The coder re-reads the file at the start of M5-a2a.

### Synchronize to RAPID and Code to station
- **Synchronize to RAPID** (`workflow.rs` 504-513) replaces the code with `generate_source`'s output. `RapidCode` (24-39) keeps `text`, `synced_from` and `station_from`. `rapid_status` (517-533) has four states: `NotSynced`, `InSync`, `VisualChanged`, `CodeEdited`. It calls `generate_source` on every call.
- **Code to station** (`codesync.rs`):
  - `sync_from_code` (142-188) builds the text with the backup toolchain (`imported::build_texts`) and takes it all or nothing, as one undo step (`Step::Batch`).
  - It takes fixed work objects (324-376), targets by name (380-445), the tool most moves use (448-513), and every runnable `PROC` except `main` as a path (192-245).
  - `main` becomes ordered `in_main` flags, or, when it moves the robot or calls a path twice, a new path `MainPath` (247-276). That changes the AST.
  - `Taking::steps` (601-652) keeps only moves to declared targets and calls of paths, read from `CellRoutine::order` (`imported.rs` 349, which holds moves and calls only).
  - Everything else is dropped and only named in `CodeSync::notes`. The module docs say so (28-33): "I/O, waits, computed targets (`Offs(...)`), `MoveAbsJ`, calls of routines that are not paths, `IF` and loops - stays in the code".
  - Speeds the code declares are kept by TCP value only (690-718). A computed speed becomes `v200`.
  - A declared zone becomes the **nearest predefined** zone (723-743).
  - The code text itself is kept as written (`station_from`), so the status reads `InSync` until the station changes. The next Synchronize to RAPID then loses everything the model does not hold.
- **Conflicts** (`ui/code.rs` 343-453):
  - Synchronize to RAPID while the status is `CodeEdited`, or To station while it is `VisualChanged`, opens `sync_ask_window` with three choices: use code / use station / cancel.
  - Nothing happens automatically: both directions are buttons. Engine: `program.sync` (`api/commands.rs` 711-717); `rapid.write` with no module makes text the station program through `sync_from_code` (`api/inspect.rs` 645-666).
  - **Second pass: the engine path does not ask.** `program_sync` (`api/commands.rs` 3004-3008) calls `sync_to_rapid()` directly, so it overwrites hand edits in the code with no question; `rapid.write` (`api/inspect.rs` 661) replaces the station program whatever the station changed. Only the window asks. The scope line "never a silent overwrite" is therefore not met for engine, script, local API and MCP callers today; M5-a4 closes it.
  - **Second pass: no "both changed" state.** `rapid_status` (`workflow.rs` 521-532) returns `VisualChanged` as soon as the generated text differs, before it looks at hand edits, so a station edit plus a code edit reads `VisualChanged`, never a conflict.
  - **Second pass:** `codesync::same_code` (844-850) already compares two module texts after `format_source_for`; it is used to add the note "the code holds more than the station" (179-181).
- **Second pass: what `runnable` means.** `CellRoutine::runnable` is "A procedure without required parameters" (`imported.rs` 339-340). A `PROC` with only optional parameters is runnable and is taken as a path today, losing its parameter list. M5-a3 must test `params.is_empty()` on the AST, not `runnable`.
- **Second pass: move spans.** `MoveText` (`imported.rs` 316-330) keeps spans of the whole statement ("The whole instruction, through its `;`", 322-323, filled from the parser's statement span at 2005), the destination, the circle point and the zone. It has **no tool and no work-object span**; `speed_span` / `zone_span` are separate fields (308-309). `set_move_speed` is `imported.rs` 2541, not in `pathedit.rs`.
- **Second pass: a new station is not empty.** `NewStation::default()` (`modeling.rs` 123-133) gives the robot a tool (`ToolDef::default()`), and `AppState::new_station` (183-188) creates "one empty path ready to program". It refuses a RobotWare text that `Target::parse` does not read (193-195), so `"any"` can only be set on `program.robotware` afterwards.

### Backups (the model the station should converge to)
`ImportedCell` (`imported.rs` 1117-1154) keeps every module's text as the source of truth. Every 3D or panel edit is a minimal text patch followed by a rebuild (`imported/pathedit.rs`: `insert_move`, `insert_call(s)`, `insert_lines` at 1830, `set_moves_kind`, `join_as_circle`, ...). Editing the text and pressing Apply rebuilds the 3D view. For backups, text to 3D to text is therefore already the identity.

### Rows in the UI
- The station tree (`ui/work.rs` 651-729) draws calls and instruction rows; an instruction row is one monospace label.
- The path editor grid is `ui/work.rs` 1395 onward (speed and zone per move).
- Instruction rows are created only by edge-path hooks (`edgepath.rs` 1231), process templates (`process.rs`) and the archive loader (`archive.rs` 780).
- No engine command adds an instruction row to a station path. `path.add` (`api/commands.rs` 307-330) takes only `kind=j|l`, so a MoveC cannot be added from the engine.
- `moves.set` exists (`api/commands.rs` 640-651) with `moves`, `speed`, `zone` and `kind=j|l`; M5-a5 adds `tool=` and `wobj=` to it.
- Tree actions and Teach (`path.teach`) and viewport playback (`playback.*`) are M5 scope features that the plan assigns to M2-a7 and M2-a8 (`docs/plan/m2-display-snap.md`, D28). This brief does not build them; it builds on `ui/work.rs` after M2-a7 has changed it.

### Code tab and browser
- `code_modules` (`ui/code.rs` 138-162) returns the backup's modules, or the single station module.
- `code_browser` (614-674) lists modules, each with a symbol outline from `CodeIndex`. There is no task level and no routine kinds or icons.
- `codeassist::insertion` (253-275) has fixed templates for 8 instructions only.

### rapid-core
- The AST (`ast.rs`) carries spans and keeps identifier spelling (`Ident.text`, 13-19), number values (`Expr::Num`) and parentheses (`Expr::Paren`, 580-586). It does **not** hold comments.
- `Stmt` (199-335) covers `Call`, `If`, `While`, `For`, `Test`, `Connect`, `Retry`, `Raise`, and the rest. `RoutineDecl` (174-196) has `locals`, `body`, `backward`, `error: Option<(Vec<Expr>, Vec<Stmt>)>` and `undo`.
- Span stripping for AST comparison exists **only inside a test** today: `tests/format_roundtrip.rs` 23-321, used by `corpus_format_preserves_the_parse` (374-412). M1-a1 makes it public as `rapid_core::ast::normalize` (D31) before M5 starts.
- The formatter works on tokens and preserves the parse (`format.rs` 1-15).
- `rw6_catalog.rs` holds 690 rows of `{key, name, kind, page, option}` (16 onward): **no argument lists**. `Target::builtin` (`target.rs` 429) says whether a name exists for a RobotWare version; `Target::optional_argument` (455) is the per-version table of optional arguments.
- M1-a4 adds the generated argument table from the same manual (`src/target/rw6_signatures.rs`, generated by `tools/gen_rw6_signatures.py`, which also has a `--tsv <file>` review dump and a hand `OVERRIDES` table; `docs/plan/m1-toolchain.md` section 5). Its public API in `rapid_core::target`: the types `BuiltinSignature { name, key, kind, page, params: &'static [SignatureParam] }`, `SignatureParam { name, optional, group, mode, ty, dims }` and `SigMode { In, Var, Pers, Inout, Ref, Switch, Unknown }`; the target-independent `rw6_signature(name, kind) -> Option<&'static BuiltinSignature>` (case-insensitive) and `rw6_signatures() -> &'static [BuiltinSignature]`; and the gated `Target::builtin_signature(&self, name, kind)`, which answers only for RobotWare 6 up to 6.16.04 (the checker uses only that one). It is the single signature source for M5 (D31).
- The only parameter lists in code today are `lower.rs` 54-59: `MOVE_PARAMS`, `MOVEC_PARAMS`, `MOVEABSJ_PARAMS`, `SIGNAL_PARAMS`, `WAIT_SIGNAL_PARAMS` and `WAIT_TIME_PARAMS`. These are names of required parameters only.
- `call_stmt` (912-932) lowers MoveJ/L/C/AbsJ, Set/Reset/InvertDO, WaitDI/WaitDO and WaitTime. Everything else, `SetDO` included, becomes `CallProcedure`.
- **Second pass, parser facts the generator must respect:**
  - A trap is `[LOCAL] TRAP <ident> <routine tail> ENDTRAP` with **no parameter list** (`parser.rs` 1391-1395; every corpus trap is written `TRAP on_sensor`). `TRAP name()` does not parse.
  - A routine body is data declarations first, then statements, then optional `BACKWARD`, `ERROR [(<list>)]`, `UNDO` in that order (`parser.rs` 1280-1304). The error-number list is parenthesised, at least one item, marked "VERIFIED (§7.2)" (1289). Locals therefore never interleave with statements.
  - Call arguments: `Arg::Positional`, `Arg::Named` (`ToPoint := p10`: a required argument written with its name), `Arg::Switch { name, value: Option<Expr> }` for every `\Name` and `\Name := expr`, and `Arg::Conditional` (`ast.rs` 374-411). So `\V:=1200` and `\WObj:=w` are `Switch` with a value.
  - Spans are byte offsets of the source (`parser.rs` 234 builds them from token byte spans; `sp`, 370-375).
  - `Expr::Num` keeps the parsed `f64` (`ast.rs` 504-509), so `4` and `4.0` compare equal after span stripping; `Ident.text` keeps spelling, so `p10` and `P10` do not.

### Corpus
`crates/rapid-core/tests/corpus/valid/` holds 48 files. Seven contain motion instructions: 04-motion-basic, 13-backward-undo, 18-palletize-nested-for, 19-pick-place-cell, 27-backward-handlers, 32-all-sections and 38-whole-cell-demo. Only 04 names targets (`any`, `6.10.01`, `8.3`); the other six have no `! target:` line, so they run for the union only (`tests/common/mod.rs` 43-63). `.gitattributes` checks text out with LF on every system (`* text=auto eol=lf`), so the corpus bytes are the same on the three CI systems.

### North-star
`docs/north-star.md` describes the two programs only in prose. The programs as files are package M4-d1b (`docs/plan/northstar.md`), not written yet. The PlasmaCut-01 plate exists: `station_model::step::sample::plasma_plate`, and `AppState` loads it (`state.rs` 408).

**The M4-d brief drafts both originals** (`docs/plan/northstar.md` section 8) and M4-d1b commits them under `e2e/northstar/<demo>/` (`plasmacut-01/PlasmaCut01.mod`, `pickandplace-01/PickPlace01.mod`), together with a program-less station (`samples::plasmacut_01_bare()`, saved as `e2e/northstar/plasmacut-01/bare.ostation`, bless-checked; PickAndPlace's station files follow in M4-d3). Their shapes, which this brief must produce exactly:
- PlasmaCut01: `PERS tooldata tTorch`, `CONST speeddata vCut := [40, 500, 5000, 1000]` (the generator's `speeddata_literal` writes the same: it copies v100's other three components, and the predefined table is `[N, 500, 5000, 1000]`, `virtual-controller/src/sysdata.rs` 3), `TASK PERS wobjdata wobjTable`, 24 `CONST robtarget` per hole in first-use order (App, centre, E0, E90, E180, E270), then a module-level `VAR num nArcRetries := 0;`, then `main` (only calls `Hole1`..`Hole4`), `Hole1`..`Hole4` (MoveJ, MoveL, call `TorchOn;`, MoveL, two MoveC, call `TorchOff;`, MoveL, all `\WObj:=wobjTable`), `TorchOn` (`nArcRetries := 0; Set doTorchOn; WaitDI diArcOk, 1 \MaxTime:=2;` and the handler `ERROR IF ERRNO = ERR_WAIT_MAXTIME THEN Reset doTorchOn; IF nArcRetries < 1 THEN nArcRetries := nArcRetries + 1; WaitTime 0.5; Set doTorchOn; RETRY; ENDIF ENDIF RAISE;`), `TorchOff` (`Reset doTorchOn; WaitDI diArcOk, 0;`). It uses `Set`, not `SetDO`.
- PickPlace01: an explicit `main` with `CONNECT`, `ISignalDI`, `Reset`, two calls and `IDelete`; a handler of the combined shape `IF ERRNO = ERR_WAIT_MAXTIME AND nFeedRetries < 3 THEN nFeedRetries := nFeedRetries + 1; TPWrite "..."\Num:=nFeedRetries; RETRY; ENDIF RAISE;`; and `TRAP trSensor` whose body is an `IF NOT bExpectPart THEN ... ENDIF`.
- The M4-d brief now uses this brief's ids (SC-M5-08 PlasmaCut, SC-M5-09 PickAndPlace), this brief's strict comparison, and `e2e/northstar/<demo>/build.oscmd` for the build scripts (`docs/plan/northstar.md` section 9).

## What is missing

1. **Rows cannot hold a whole module.** The following are dropped:
   - I/O (`Set`, `SetDO`, ...), waits, procedure calls with arguments, compound statements, `MoveAbsJ`, `Offs(...)` moves and assignments;
   - routine sections: locals, `ERROR`, `BACKWARD`, `UNDO`;
   - `TRAP`, `FUNC`, `PROC`s with parameters, `LOCAL`;
   - module-level data the station does not own (records, aliases, `num`, `intnum`, zonedata, other tooldata, ...);
   - declaration order, storage classes as written (`PERS` against `CONST`, `TASK`, `LOCAL`), literals as written, module attributes and comments;
   - the move arguments `\Conc`, `\ID`, `\V`, `\T`, `\Z`, `\Inpos`, `\Corr`, `\TLoad`, and an explicit `\WObj:=wobj0`;
   - a `main` with its own statements (it is turned into `MainPath`).
2. **No round-trip guarantee and no golden test.** Code to station and then Synchronize to RAPID changes the AST for every corpus path file.
3. **Sync is not strict.** Both directions are manual buttons; editing the text does not update the 3D path until the user presses To station.
4. **No per-row tool or work object.** The property grid has speed and zone only.
5. **No palette metadata.** M1-a4 supplies the argument lists (D31); nothing groups them into a palette, maps parameters to form fields, or reads and writes a call through a form.
6. **Browser:** no task level and no routine list with kinds. A station routine cannot be opened as rows from the browser.
7. **Engine gaps:**
   - adding instruction rows, code rows and handler sections;
   - MoveC in `path.add`;
   - a target at a CAD hole centre (`target.create` takes coordinates only) and a list of holes;
   - the robot tool (`ToolDef` is set only from a window);
   - sync status, mode and wins.
8. **North-star:** no original file exists yet (M4-d1b; its draft text is in `docs/plan/northstar.md` section 8), and no visual tool exists for an ERROR handler with RETRY, for module data such as `VAR num nArcRetries := 0;`, or for an interrupt (CONNECT + ISignalDI + TRAP + IDelete).
9. **Second pass - engine overwrites:** `program.sync` and `rapid.write` overwrite the other side without asking (see What exists).

## Facts

Manual: *Technical reference manual - RAPID Instructions, Functions and Data types*, 3HAC050917-001 rev AC. Opened this session from `https://search.abb.com/library/Download.aspx?DocumentID=3HAC050917-001&LanguageCode=en&DocumentPartId=&Action=Launch` (application/pdf, 1,848 pages; page 1 reads "Document ID: 3HAC050917-001" and "Revision: AC"). PDF page numbers equal the printed page numbers. Quotes are the extracted text; `'\'` is the manual's notation for a backslash.

Second pass: that URL now answers with an HTML page whose frame points at `https://library.e.abb.com/public/c74d669abbda47debfa11262540152d6/3HAC050917%20TRM%20RAPID%20RW%206-en.pdf` (signed query string). The PDF fetched from there is 16,120,263 bytes, SHA-256 `0B027A9D7C569407EDD3C74D0789E0FC97B688672B9E80B261878D775EDA06B1`, every page footer reads "3HAC050917-001 Revision: AC". Every page cited below was re-extracted with pypdf 7.4.2 and the quotes compared.

1. MoveJ arguments - p. 442 - "MoveJ ['\' Conc ','] [ToPoint ':='] < expression (IN) of robtarget > ['\' ID ':=' < expression (IN) of identno >]',' [Speed ':='] < expression (IN) of speeddata > ['\' V ':=' ...] |['\' T ':=' ...]',' [Zone ':='] <expression (IN) of zonedata> ['\' Z ':=' ...] ['\' Inpos ':=' <expression (IN) of stoppointdata>]',' [Tool ':='] <persistent (PERS) of tooldata> ['\' WObj ':=' <persistent (PERS) of wobjdata>] ['\' TLoad ':=' <persistent (PERS) of loaddata>]';'"
2. MoveL - p. 466 - the same as MoveJ, plus "[ '\' Corr ]" after `\WObj` and "[ '\' FollowConveyor ] ';'" after `\TLoad`.
3. MoveC - p. 412 - "MoveC ['\' Conc','] [CirPoint ':='] <expression (IN) of robtarget>',' [ToPoint ':='] <expression (IN) of robtarget>',' ['\' ID ...]',' [Speed ':='] ..." then the MoveL tail without `\FollowConveyor`.
4. MoveAbsJ - p. 404 - "[ToJointPos ':='] <expression (IN) of jointtarget> ['\' ID ...] ['\' NoEoffs]','" then speed, zone and tool as MoveJ.
5. Set, Reset, InvertDO - pp. 694, 613, 287 - "Set [ Signal ':=' ] < variable (VAR) of signaldo > ';'". Reset and InvertDO have the same shape.
6. SetDO - p. 709 - "SetDO ['\' SDelay ':=' <expression (IN) of num>','] |['\'Sync','] [Signal ':='] <variable (VAR) of signaldo>',' [Value ':='] <expression (IN) of dionum>';'"
7. PulseDO - p. 579 - "PulseDO ['\' High] ['\' PLength ':=' <expression (IN) of num>]',' [Signal ':='] <variable (VAR) of signaldo>';'"
8. WaitDI - p. 1040 - "WaitDI [ Signal ':=' ] <variable (VAR) of signaldi>' ,' [ Value ':=' ] <expression (IN) of dionum> ['\'MaxTime' :='<expression (IN) of num>] ['\'TimeFlag':='<variable (VAR) of bool>]", then `\Visualize`, `\Header`, `\Message` | `\MsgArray` (an `array {*} (IN) of string`), `\Wrap`, `\Icon`, `\Image`, `\VisualizeTime`, `\UIActiveSignal` (p. 1040) and, on p. 1041, `\ErrorNumber` (`variable or persistent (INOUT) of errnum`), `\TimeOutSignal`, `\TimeOutGOSignal` (`variable (VAR) of signalgo`) and `\TimeOutGOValue` (`expression (IN) of dnum`). (Second pass: the last two were missing here.) The manual prints these last three as `'\' TimeOutSignal '=' ...` with `'='`, not `':='`; see Assumptions. Its error table: "There is a time-out (parameter \MaxTime) before the signal changes to the right value. ERR_WAIT_MAXTIME".
9. WaitDO - p. 1046 - the WaitDI shape with "<variable (VAR) of signaldo>".
10. WaitTime - p. 1081 - "WaitTime ['\' InPos ','] [ Time ':='] <expression (IN) of num> ';'". WaitUntil - p. 1089 - "WaitUntil ['\' InPos ','] [Cond ':='] <expression (IN) of bool> ['\' MaxTime ...] ['\' TimeFlag ...] ['\' PollRate ...]", then the same visualize and time-out tail as WaitDI. (Second pass: the leading `\InPos` switch was missing.)
11. ISignalDI - p. 324 (syntax) - "ISignalDI [ '\' Single ] | [ '\' SingleSafe ] ',' [ Signal ':=' ] < variable (VAR) of signaldi > ',' [ TriggValue' :=' ] < expression (IN) of dionum > ',' [ Interrupt' :=' ] < variable (VAR) of intnum > ';'". p. 322 example: "VAR intnum sig1int; PROC main() CONNECT sig1int WITH iroutine1; ISignalDI di1,1,sig1int;" and "Orders an interrupt which is to occur each time the digital input signal di1 is set to 1. A call is then made to the iroutine1 trap routine."
12. ISignalDO - p. 327 - the ISignalDI shape with signaldo. ITimer - p. 337 - "[ '\' Single ] | [ '\' SingleSafe ] ',' [ Time ':=' ] < expression (IN) of num >',' [ Interrupt' :=' ] < variable (VAR) of intnum > ';'"
13. CONNECT - p. 164 - "CONNECT <connect target> WITH <trap>';'" and "An interrupt (interrupt identity) cannot be connected to more than one trap routine."
14. RETRY - p. 624 - "The instruction can only exist in a routine's error handler." "If the maximum number of retries (4 retries) is exceeded then the program execution stops with an error message. The maximum number of retries can be configured in System Parameters". Syntax: "RETRY ';'". Same page (second pass): "If the error was created using a RAISE instruction then program execution cannot be restarted with a RETRY instruction. Then the instruction TRYNEXT should be used." A recipe must not offer RETRY for a user error raised in the same routine.
15. RAISE - pp. 580-581 - "RAISE can also be used in the error handler to propagate the current error to the error handler of the calling routine." "If the instruction is present in a routine's error handler then the error is propagated to the error handler of the calling routine. In this case the error number does not have to be specified."
16. Procedure call - p. 553 - "<procedure> [ <argument list> ] ';'". "All mandatory arguments must be included. They must be placed in the same order. They must be of the same data type."
17. Other palette instructions, verbatim syntax blocks read this session:
    - TPWrite p. 885: "[TPText':='] <expression (IN) of string> ['\'Num':=' ...] | ['\'Bool' ...] | ['\'Pos' ...] | ['\'Orient' ...] | ['\'Dnum' ...]";
    - ErrWrite p. 209: "[ '\'W ] | [ '\' I ] ',' [ Header ':=' ] < expression (IN) of string>',' [ Reason ':=' ] ... [ '\'RL2 ...] [ '\'RL3 ...] [ '\'RL4 ...]";
    - ConfJ p. 159 and ConfL p. 162: "[ '\' On] | [ '\' Off]";
    - SingArea p. 735: "[ '\' Wrist ] | ['\' LockAxis4 ] | ['\' Off ]";
    - AccSet p. 28: "[ Acc ':=' ] ... ',' [ Ramp ':=' ] ... [ '\'FinePointRamp ':=' ... ]";
    - VelSet p. 1023: "[ Override ':=' ] ... ',' [ Max ':=' ] ...";
    - Stop p. 821: "[ '\' NoRegain ] '|' [ '\' AllMoveTasks ]";
    - StopMove p. 826: "['\'Quick] ['\'AllMotionTasks]";
    - StartMove p. 797: "['\'AllMotionTasks]";
    - Incr p. 264: "[ Name ':=' ] < variable or persistent (INOUT) of num > | [ Dname' :=' ] < ... of dnum >".
18. The manual has a machine-readable shape - the extracted text of rev AC has 599 lines reading exactly "Syntax". Each is followed by a block in the notation `[Name ':='] <access (MODE) of type>`, with `'\'` for an optional argument and `|` for alternatives. Page breaks put running footers ("RobotWare Base", "Continues on next page") inside some blocks (WaitDI p. 1040-1041), so a generated table needs review. (M1-a4's generator handles these; `docs/plan/m1-toolchain.md` section 5.)
19. (Repository) The formatter round-trip already compares ASTs with spans zeroed - `crates/rapid-core/tests/format_roundtrip.rs` 23-321 and 383-412 - "formatting for {for_target} changed the AST". The kernel statement shapes the parser accepts are logged in decisions.md "M1 parser session" and "M1 verification log - RAPID kernel 3HAC098388-001".
20. (Repository) The older verified signatures (rev J) are logged in decisions.md line 128 ("Instruction signatures (corpus-relevant, all verbatim)"). The rev AC syntax above agrees with them and adds the RW 6 arguments (`\TLoad`, `\FollowConveyor`, `\LockAxis4`, the Wait* time-out arguments).
21. (Second pass) IDelete - p. 255 - "IDelete [ Interrupt ':=' ] < variable (VAR) of intnum > ';'". Needed for PickPlace01's `main`. IDisable p. 256: "IDisable';'".
22. (Second pass) A trap routine has no parameter list. Manual p. 337, ITimer example: "TRAP write_binfile / WriteBin binfile, buffer3, 1; / ENDTRAP". Repository: `parser.rs` 1391-1395 parses `[LOCAL] TRAP <ident>` followed directly by the routine tail.
23. (Second pass, repository) Routine sections and error lists: `parser.rs` 1280-1304, "declarations first, then statements, then the optional BACKWARD / ERROR / UNDO sections in that order" and "VERIFIED (§7.2): optional parenthesised error-number list". Corpus `26-error-filters.mod` uses `ERROR (ERR_WAIT_MAXTIME, ERR_DIVZERO)`.
24. (Second pass) CONNECT then ISignalDI is the manual's own order in the ISignalDI limitations on p. 324 too ("CONNECT sig1int WITH iroutine1; ISignalDI di1, 1, sig1int;"), with the remark "All activation of interrupts is done at the beginning of the program."

## Assumptions / unverified

- **Statement spans include the closing `;`**, and slicing the module text by `Stmt::span()` gives the statement as written. It looks so in `parser.rs` 880-887 (`then_ignore(semi())` inside the mapped span), and the backup editor already relies on it for moves (`MoveText::stmt`, "The whole instruction, through its `;`", `imported.rs` 322-323, deleted and moved by that span in `pathedit.rs`). Not yet relied on for compound statements (`IF ... ENDIF`). The first unit test of M5-a3 checks both.
- **(Second pass) `'='` in the WaitDI / WaitDO / WaitUntil time-out arguments.** The manual prints `['\' TimeOutSignal '=' ...]`, `TimeOutGOSignal '='`, `TimeOutGOValue '='` (pp. 1041, 1046-1047, 1089) where every other optional argument has `':='`. Treated as a misprint: M1-a4's generator reads `'='` as `':='`, and the form writes `\TimeOutSignal:=x`. Not verified; the kernel manual's argument grammar (3HAC050946-001) or a controller would settle it. Until then those three arguments are offered with a note "manual prints '='".
- **(Second pass) `Target::optional_argument` only knows arguments added or removed after RobotWare 6.0** (`ARG_ROWS`, `target.rs` 455-471; it returns `None` when no row judges the argument). `None` therefore means "no version limit known", and the palette keeps the argument (assumption A13, as the checker does). It does not prove that `\Visualize` and the other WaitDI options exist in 6.10.01.
- **(Second pass) Identifiers outside ASCII.** `program::check_ident` and `codesync::module_name_of` (818-831, ASCII letters, digits and `_` only) may refuse the Latin-1 names of corpus `42-latin1-names.mod`. Matters only if all 48 files are required (plan question Q26); the coder runs that file first and fixes the check against the identifier rule the lexer already applies, or reports.
- **Corpus files that do not build with a robot model.** Code to station needs `imported::build_texts` to build clean with the station robot. The corpus README says every valid file "must ... check and lower with zero diagnostics". It was not run with `build_texts` in this research. Any file that fails is a finding for the coder to fix in the take path. It is never skipped without a decisions.md entry and the user's approval.
- **The union-only path files** (13, 18, 19, 27, 32, 38) are taken with `Program::robotware = "any"`. `Target::parse` then fails, and `sync_from_code` builds for the union (`codesync.rs` 147). The round-trip test must not run them for 6.10.01 unless they name that target.
- **Forms exist only where M1-a4's table has a row.** The palette reads rows with `rw6_signature(name, kind)` and offers a form only when the station's target is one `Target::builtin_signature` answers for (RobotWare 6 up to 6.16.04; `docs/plan/m1-toolchain.md` section 5), so the form never claims more than the checker judges. For the union, RobotWare 8 or a skipped block, the palette still lists the instruction name (from `rw6_catalog` / `Target::builtin`) and inserts it as a text row checked by the parser and checker; it never invents a parameter list. If one of the palette instructions of Facts 1-17 and 21 has no generated row, the fix is an `OVERRIDES` entry in `crates/rapid-core/tools/gen_rw6_signatures.py` with page and reason, then a regeneration, never a second hand table or a second PDF script.
- **The task name of a station program is not invented.** The browser shows `ImportedCell::task_name` for a backup. For a station it shows the program module with no task node, until a station has tasks (out of M5).
- **The shape of the north-star originals** is drafted in `docs/plan/northstar.md` section 8 and committed by M4-d1b. Its confs are placeholders to be re-taken from the reach walk, and its text may still change before M4-d1b lands; the tests read the final committed files, never the draft. The user's answer to plan question Q11 fixes the shape.
- **(Second pass) Routine data initialisation.** Whether a routine's `VAR num c := 0;` is set to 0 again at every call is a kernel-manual rule (3HAC050946-001) not read in this pass. The default recipe avoids depending on it (module counter plus a reset row, as the M4-d draft does).
- **Execution** of SetDO, ISignalDI and TRAP by the virtual controller belongs to M4-a2 and M4-b1. AST equivalence (M5-c) does not need it; the north-star *run* does. The palette may write `VelSet`, `AccSet` and `SingArea \Wrist`. Per D24 and lead note L3, the virtual controller accepts `VelSet` (and `PathAccLim`, which is not a palette row) and `SingArea \Wrist`, records each in the run log with a note, and goes on at the defaults (`SingArea \Wrist` runs as `\Off`); it is never a fatal "not supported" error (M3-c3, `docs/plan/m3-tests-motion.md`). The palette's help text for those rows says so: "accepted and noted in the run log; the simulation runs at the default values".
- **Signal names** for the palette's `signaldi`, `signaldo` and `signalgo` fields come from the merged signal list M4-a3a provides (`state.io.setup_for_run(cell)`: EIO.cfg rows for a backup plus the station's own `IoModel::signals`), plus names already used in the program. A typed RAPID identifier is accepted with a note when it is in neither list.

## Approach

### 0. Plan constraints (reconciled)
- **Dependencies on other briefs' packages:** ENG-1 (`CmdKind` and `api::Spec::kind`; run first in the app lane, so every app package here comes after it), M1-a1 (public span stripper `rapid_core::ast::normalize::{strip_spans, normalized}`), M1-a4 (signature table, its public types and the generator's `--tsv` dump and `OVERRIDES`), M2-a5 (`ui::testkit::Headless`), M2-a7 (`ui/work.rs` tree actions, `path.teach`), M2-d3 (robot descriptions, `robot.rs`, IRB 1200), M3-b3 (`robot.rs` `ToolDef::pieces`), M4-a3a (`IoModel`, signal list, `io.signal.*`), M4-a3b (`ui/cell.rs` I/O split into `ui/io.rs`), M4-c5 (`ui/code.rs`, controller host), M4-d1a (`RunsFrom`, `station_source`, `RunConfig`, `run_station`, `program.runs`), M4-d1b (north-star files, `samples.rs`, `bare.ostation`, `tests/northstar.rs`, `sim.expect`), M4-d2 and M4-c3 (canonical log, for one M5-c2 log test), M4-d3 (PickAndPlace station, SC-M5-09 only). M6-c1 follows M5-c in the spine (`docs/completion-plan.md`).
- **Waves:** the wave numbers are computed from the dependencies in `docs/plan/packages.tsv` (`docs/plan/README.md`, "Waves"); this brief fixes only the order. M5-b1 runs in the small-crate lane right after M1-a4. The app packages run in the spine lane after ENG-1 and M4-e, in the order M5-a2a; M5-a2b, M5-a3, M5-a5; M5-a4, M5-b2a, M5-c1; M5-b2b, M5-b3, M5-c2.
- **Shared files, in this order:** `archive.rs` after M2-d3, M3-b4, M4-a3a, M4-d1a (never two archive packages in a wave, F3); `program.rs`, `imported.rs`, `codesync.rs` serial in the spine lane (F11); `robot.rs` M2-d3, M3-b3, then M5-a5 (F12); `ui/work.rs` M2-a7, M2-d3, then M5-a2b, M5-a5, M5-b2b (F20); `ui/code.rs` M4-c5, then M5-a4, M5-b3 (F20); `ui/cell.rs` after M4-a3b (F20); `settings.rs` M5-a4 alone in its wave (F10); `state.rs` serial (F8). `api/commands.rs`, `i18n.rs`, `tests/e2e_scenarios.rs`, `tests/api_engine.rs`, menu and keymap entries are append-only registry files (F7, F9); the glyph test runs after each merge.
- **`.ostation` format version (D19):** M5-a2a re-reads `archive::VERSION` at integration and takes the highest plus one (8 in the proposed order: M2-d3 = 5, M3-b4 = 6, M4-d1a = 7). It writes that version only when a station uses one of the new fields; every other station is written exactly as before, at the lowest version that holds its content (today's rule, `archive.rs` 349-359). The loader's accepted list gains the new number.
- **Command ownership (D28):** this brief owns `program.take`, `program.sync wins=`, `rapid.write wins=`, `program.status`, `settings.sync`, `moves.set tool= wobj=`, `steps.*`, `handler.*`, `interrupt.signal`, `data.add|delete`, `path.add kind=c`, `path.kind`, `instr.list|describe`, `list what=routines|circles`, `code.goto`, `target.create circle=` and `robot.tool name= tcp= r= mass= cog=`. M8-ev2 reuses these names (C17). This brief uses, and does not redefine, `path.teach` (M2-a7), `playback.*` (M2-a8), `io.signal.*` (M4-a3a), `controller.*` (M4-c5), `program.runs` (M4-d1a) and `sim.expect` (M4-d1b).
- **Command kinds (D15, lead note L2):** ENG-1 adds `pub enum CmdKind { Read, Edit, Setting, File, Controller }` and the field `kind: CmdKind` on `api::Spec` (not named `Kind`: that is the parameter-kind enum) before any package of this brief, and derives `agent::is_reading`, try-on-a-copy and the always-ask rules from it. Every command this brief adds sets it: `CmdKind::Read` for `program.status`, `instr.list`, `instr.describe`, `list what=routines|circles` (new `what=` values of the existing `list`, which keeps its kind) and `code.goto`; `CmdKind::Setting` for `settings.sync`; `CmdKind::Edit` for all others. New parameters on existing commands (`moves.set tool= wobj=`, `program.sync wins=`, `rapid.write wins=`, `path.add kind=c via=`, `target.create circle=`) keep the kind ENG-1 gave the command. No package keeps a fallback on `edits` or an interim exclusion list.
- **Network and processes (D6):** M5 opens no socket, listener or child process, so it adds nothing to netguard's site list.
- **Station runs (D20):** M5 adds no run path. Live sync respects `RunsFrom::Code` (section 4), and the one log test in M5-c2 runs through `program::run_station`.
- **Golden files (D18):** `OPENSTATION_BLESS=1` rewrites; the note goes in the commit message. The app's integration tests use `compare_or_bless(path, text)` from `crates/openstation-app/tests/common/bless.rs` (prints the first differing line). If no earlier package created that file, M5-c1 creates it and includes it with `#[path = "common/bless.rs"] mod bless;`.
- **Window tests (S12):** UI-only paths (palette insert, row form, browser click, sync bar) are driven through `ui::testkit::Headless` in `tests/ui_headless.rs` before falling back to screenshots; if M2-a5's harness could not be built, those halves stay screenshot-verified and are written down as such.

### 1. Normalization and the meaning of "AST-identical" (provided by M1-a1)
The stripper is M1-a1's public `rapid_core::ast::normalize` in `crates/rapid-core/src/ast/normalize.rs` (D31, lead note L4; M5-a1 does not exist as a package). M5 uses exactly these two functions from it, as M1-a1 declares them (`docs/plan/m1-toolchain.md` section 2):
```rust
/// Zero every span: two modules that differ only in layout, comments,
/// keyword case and optional commas compare equal afterwards.
pub fn strip_spans(m: &mut Module);
/// Parse `text` for `target` (None: the union) and strip spans; None when the
/// parse gives no module or any error-severity diagnostic.
pub fn normalized(text: &str, target: Option<&Target>) -> Option<Module>;
```
M5 adds no stripper of its own. The formatter round-trip test, the fuzzer oracle, M5-a3, M5-c1, M5-c2 and the north-star comparison all call these; M5-a3 and M5-c1 therefore depend on M1-a1.

**Normalization N = spans zeroed, nothing else.**
- *Allowed differences:* whitespace, line breaks, indentation, blank lines, comments, the case of reserved words (not in the AST), and the optional comma after a switch (`\Conc,` and `\Conc` parse the same: `parser.rs` test `proc_call_switch_args_with_and_without_comma`).
- *Not allowed:* identifier spelling, number values, parentheses, named against positional arguments, argument order, statement order, declaration order, storage classes and prefixes, routine kinds and sections, module attributes.
- This is stricter than "after normalization" needs to be. It is chosen because the model below can meet it, and any looser rule would need a decision. The M4-d brief adopts the same rule (`docs/plan/northstar.md` section 9).

### 2. A lossless station program (App, M5-a2a and M5-a2b)
Keep the station model (targets in the `Station`, `Program` over `TargetId`s): every station tool depends on it. Give it the pieces it lacks. Statements the rows cannot express travel **verbatim** as code rows, and declarations the station owns remember the text they came from.

```rust
// program.rs
pub struct ProgramRow {            // existing fields kept
    pub target: TargetId, pub kind: MoveKind, pub speed: String, pub zone: String,
    pub tool: Option<String>,      // None: the program's tool (robot tool or tool0)
    pub extras: Vec<MoveExtra>,    // optional arguments other than \WObj, as written
    pub wobj0: bool,               // the code writes \WObj:=wobj0 explicitly
    pub comment: Option<String>,   // a comment at the end of the move's line
}
pub struct MoveExtra {
    pub after: u8,                 // how many required arguments precede it (0 = before ToPoint/CirPoint)
    pub after_wobj: bool,          // a tail argument written after \WObj
    pub text: String,              // "\\V:=1200", "\\Conc", "\\TLoad:=part_load"
}
impl ProgramRow { pub fn new(target: TargetId, kind: MoveKind, speed: &str, zone: &str) -> Self; }
```
Add `ProgramRow::new` and replace the struct literals with it (22 lines in `src/` by `git grep -c "ProgramRow {"`, more in `tests/`). `push_row` writes the required arguments in signature order and places each extra by `after` and `after_wobj`, which reproduces the source order exactly.

`PathInstruction.text` becomes the **single representation of every non-move, non-path-call statement**: an instruction, a procedure call with arguments, a compound statement (`IF`, `WHILE`, `FOR`, `TEST`, written with its inner lines), an assignment, or a comment-only line (`! ...`). The palette (section 7) reads and writes this text through a parsed form; it never stores a second copy. Carried text is stored with CRLF turned into LF (the generator writes LF), so generated text and goldens are the same on every system.

```rust
pub enum PathKind { Proc, Trap }
pub struct Handler { pub errors: Vec<String>, pub steps: Vec<String> }   // ERROR (e1, e2) list as written; empty: no list
pub struct ProgramPath {           // existing fields kept, plus:
    pub kind: PathKind,
    pub local: bool,               // LOCAL PROC / LOCAL TRAP
    pub locals: Vec<String>,       // routine data declarations, verbatim, in order
    pub error: Option<Handler>,
    pub backward: Option<Vec<String>>,
    pub undo: Option<Vec<String>>,
}
pub struct Program {               // existing fields kept (M4-d1a's `runs` included), plus:
    pub main: MainDef,
    pub doc: ModuleDoc,
}
pub enum MainDef {                 // three states, not Option
    Generated,                     // today: PROC main() calling the in_main paths, in order (default)
    Explicit(ProgramPath),         // main as written (its own steps, locals, sections); name "main" as spelled
    Absent,                        // the module has no main (system modules; corpus 37, 47, 48)
}
pub struct ModuleDoc {
    pub attributes: Vec<String>,   // MODULE m(SYSMODULE, NOSTEPIN)
    pub layout: Vec<LayoutItem>,   // declaration order taken from code; empty: canonical order
    pub remembered: BTreeMap<DeclKey, Remembered>,
    pub tail: String,              // comments after the last item
}
pub enum LayoutItem {
    Tool, Speed(String), WorkObject(ObjectId), Target(TargetId),
    Main, Path(String), Code(String),   // Code: a declaration carried verbatim (with its leading comments)
}
pub enum DeclKey { Tool, Speed(String), WorkObject(ObjectId), Target(TargetId) }
pub struct Remembered {
    pub text: String,              // the declaration as written
    pub fingerprint: String,       // canonical text of the station values it encodes
    pub lead: String,              // leading comment lines, always written before it
    pub extax: Option<String>,     // a robtarget's written fourth component
}
```

**`main`.** With `MainDef::Explicit(_)`, a path is "called from main" when `main` has a top-level `Call` step of it. Add `Program::in_main(i) -> bool` and route the `.in_main` reads (about 36 lines in `src/`, more in tests; count with `git grep -F ".in_main"`) through it. `set_path_in_main` adds or removes such a call at the end of `main`. A new station keeps `MainDef::Generated` (today's behaviour). The first edit that puts a non-call step into main converts it to `Explicit`. Code to station sets `Explicit` whenever the code has a main (simplest, and exact), `Absent` when it has none. With `Absent`, ticking "called from main" on a path converts to `Explicit` with one call.

**The robot tool in a taken module.** Today `generate_source` always writes the robot's tool (`program.rs` 760-768). With a non-empty `layout`, the robot tool is written only when the layout has `LayoutItem::Tool` or a row uses it (`ProgramRow::tool == None` means the robot tool). Otherwise a module whose code never names the station's tool (a corpus file with no moves; `take_tool` returns early when no move was taken, `codesync.rs` 455-461) would come back with an extra `PERS tooldata`, which changes the AST.

**Remembered declarations.** `fingerprint` is the canonical text `generate_source` would write for the station values the declaration encodes:
- target: name, work object, `fmt_pos`, `fmt_orient`, pinned conf or none;
- work object: name, world pose;
- tool: `ToolDef::rapid_decl`;
- speed: name and value.

At generation, the remembered `text` is written when the current fingerprint equals the stored one; otherwise the canonical text is written, keeping the remembered storage class and prefixes. Unchanged declarations therefore come back byte-identical: no number formatting or quaternion sign can change the AST. Extend `Program::speeds` to `SpeedDef { tcp_tenths: u32, rest: Option<[f64; 3]> }` so an edited declared speed keeps its other three components.

Three precisions:
- **One function computes the fingerprint**, `fn canonical_decl(station, robot, program, key: &DeclKey, confs: &BTreeMap<TargetId, [i32; 4]>) -> Result<String, ProgramError>`, and `generate_source` uses the same function for the canonical text. The written conf comes from `written_target_confs`, which walks the program with the robot (`program.rs` 845-874), so the fingerprint depends on the rows: take must compute the fingerprints **at the very end**, after the new program is in place and after `pin_code_confs` (`codesync.rs` 317, 519-549). A conf that changes later because another target moved correctly rewrites that declaration.
- **`Remembered::lead`** is written before the declaration whether the text is remembered or canonical, so an edited target keeps its comment.
- **A canonical rewrite of a remembered robtarget keeps its written `extax`** (the fourth component) instead of `9E9` six times: the take parses the remembered text's last aggregate once and stores it in `Remembered::extax`. Losing external-axis values on a position edit would be a silent data loss.

**Speeds, one rule.** A `speeddata` the code declares with a value known before the run becomes `LayoutItem::Speed(name)` with remembered text and a `SpeedDef` (so station tools know its TCP speed). A computed or parameter speed stays a `Code` item, and rows keep its name as written. `zonedata`, other `tooldata` and all other data are `Code` items. Every layout item is written even when no row uses it.

**Canonical order with an empty layout (needed by the north-star build):** `MODULE` line with attributes; robot tool (when a row uses it, as today); speeds rows use; work objects; targets rows use, in first-use order; module data `Code` items in creation order; `main` (unless `Absent`); every routine of `program.paths` in its order (procedures and traps alike); `ENDMODULE`. PlasmaCut01's draft follows exactly this order.

**`generate_source` rules.**
- With an empty `layout`: the canonical order above.
- With a layout: emit items in layout order, skipping items that no longer exist. Then insert new items in canonical places: a new target after the last `Target` item (or after the last data item), a new work object before the first `Target`, a new path at the end.
- A `Target` or `WorkObject` in the layout is written **even when no row uses it** (it is in the module; code rows may use it).
- `NoRows` becomes "nothing to write": no main, no path, no layout item.
- Routines are written as `[LOCAL] PROC name()` or `[LOCAL] TRAP name` (**no parentheses for a trap**: Fact 22; `TRAP name()` does not parse), then locals, steps, `BACKWARD`, `ERROR [(list)]` and `UNDO` in the parser's order (Fact 23), then `ENDPROC|ENDTRAP`.
- Multi-line verbatim text is re-indented to the routine's depth (common leading whitespace removed). This is cosmetic: the AST does not see it.

**Names in verbatim text (M5-a2b).** `rename` and the delete commands must treat names inside instruction text, handler steps, locals and `Code` items as uses. Reuse the backup's whole-word rename (lexer tokens, never comments or strings), and update `LayoutItem::Path` names in `rename_path`. Deleting a target a code row still names refuses with the row named, unless `moves=true`.

**Archive (M5-a2a)** (`archive.rs`): the version allocated at integration (section 0; 8 in the proposed order) holds the new fields. Every earlier version still loads, with defaults (`MainDef::Generated`, empty `doc`, no extras, `PathKind::Proc`). A station that uses none of the new fields saves byte for byte as before.

**Clipboard and tree (M5-a2b):** `clipboard.rs` (`path_text`, `rows_text`, `PathStep::Instr` copies) writes extras, tools, kinds and sections; `ui/work.rs` shows traps, an explicit main, handlers and locals as tree nodes (after M2-a7's tree changes).

*Rejected:* making the station program text-backed like `ImportedCell`, so that station edits become text patches. It would give the guarantee for free and unify station and backup, but it rewrites every station tool (edges, plate, process templates, optimizer, reach, repeat) on a 98k-line app. That is a refactor across the app beyond M5's size, so it would need the user's approval (plan question Q26). Record it in decisions.md as the direction if the hybrid proves hard to keep lossless.

### 3. Code to station, statement by statement (App, M5-a3)
Rewrite `Taking` in `codesync.rs` to walk the **AST**: parse the text with `parser::parse_module_for(text, target)` next to the `build_texts` build. Resolve moves through the build by statement start: add `pub fn stmt_span(&self) -> Option<(usize, Span)>` to `CellMove`, exposing the private `MoveText::stmt`.

- **Module level, in order:**
  - a fixed work object the station takes becomes `LayoutItem::WorkObject` with remembered text;
  - a `robtarget` with a static value becomes `LayoutItem::Target` with remembered text;
  - the chosen robot tool becomes `LayoutItem::Tool`; a speed the station keeps becomes `Speed`;
  - `main` becomes `Main` (and `MainDef::Explicit`); a `PROC` whose AST `params` is empty, or a `TRAP`, becomes `Path` (not `CellRoutine::runnable`, which also accepts procedures with optional parameters);
  - everything else becomes `Code(verbatim slice)`: records, aliases, other data, zonedata, other tooldata, `FUNC`, `PROC` with parameters, robot-held or moving work objects, targets that cannot be placed.
- **Comments.** Comment tokens between items (lexer `TokenKind::Comment`, `lexer.rs` 324) attach to the next item's text (`Code` text, or `Remembered::lead`). Comments after the last item go into `ModuleDoc::tail`. In routine bodies, comment-only lines become `! ...` instruction rows, and a comment at the end of a move's line becomes `ProgramRow::comment`. A comment after an instruction row's `;` on the same line extends that row's verbatim slice to the end of the line (else SC-M5-03's "comments are still in the text" fails); comments among the locals attach to the next local's text. A comment inside a move statement (between its arguments) is lost; the take report says so.
- **Statements.** For each top-level statement of a routine body:
  - `Stmt::Call` named MoveJ, MoveL or MoveC becomes a **move row** when all of these hold: the destination (and circle point) are declared targets the station took; speed, zone and tool are plain identifiers; `\WObj` is absent or names the target's frame (`wobj0` with a frameless target sets `wobj0 = true`); no argument is `Named` or `Conditional`; a MoveC's points share a frame; and **every name is written exactly as declared** (target, work object, and the instruction name itself, e.g. `MoveL` not `movel`), because the generator writes the declared spelling and `Ident.text` is compared. A move that fails only the spelling test stays an instruction row. The same rule holds for path calls: a call written `path_a` of a routine declared `Path_A` stays an instruction row (the generator writes the callee's spelling, `program.rs` 927-932).
  - Any other move statement becomes an instruction row (verbatim).
  - A parameterless call of a routine that became a path becomes a call step.
  - Every other statement becomes an instruction row with the verbatim slice.
- **Routine sections.** Locals, `ERROR` (its errno list kept as written), `BACKWARD` and `UNDO` statements go to the path's fields, each statement verbatim. Record `LOCAL` and the routine kind.
- **Speeds and zones are kept as written.** Drop the nearest-predefined substitution (`codesync.rs` 711-743) and the `v200` fallback. Declarations follow the one speed rule of section 2 (static speeddata: `Speed` item; everything else: `Code` item). The row editor's lists offer the predefined names plus the speeddata and zonedata the module declares.
- **Moves inside compound statements.** Today `CellRoutine::order` holds the moves of a routine wherever they are written, so a move inside an `IF` or loop becomes a station row (and the branch is lost). With this design the whole `IF`/`WHILE` is one verbatim code row and its moves are no longer station rows. This is a deliberate change of behaviour (the old one changed the program's meaning); the take report names each such routine, and the user guide says so. Drawing those moves read-only in 3D from the build's `CellMove` poses is allowed but not required for M5.
- **Report.** `CodeSync::notes` names what became code rows ("3 statements of fetch_part are code rows: not drawn in 3D") instead of "stays in the code". Process tags (`ProgramPath::process`) carry over by path name when the move count is unchanged.
- **North-star builders.** M4-d1b's test `northstar_builders_report_what_code_to_station_took` (`tests/northstar.rs`) pins today's take numbers for the two demos (`docs/plan/northstar.md` Fact 14). M5-a3 updates those numbers when the new take reports differently (code rows now counted), with the reason in the commit message.

**Property:** for every module M that builds, `generate_source(take(M))` is AST-identical to M under N, and `take(generate(take(M)))` writes the same text (idempotence).

### 4. Strict live sync (App, M5-a4)
Replace "two buttons" with a state machine; the existing ask window gains one variant.

```rust
pub enum SyncMode { Live, Manual }               // settings.rs, saved; Live by default (plan question Q26)
pub enum RapidStatus { NotSynced, InSync, VisualChanged, CodeEdited, CodeErrors, Conflict }
```
- **Station edit, Live:** after every journal record, if the status before the edit was `InSync` (or `NotSynced` with code present), regenerate the code at once (`sync_to_rapid`). If the code holds hand edits not yet taken (`CodeEdited` or `CodeErrors`), do **not** overwrite: the status becomes `Conflict`.
- **Code edit, Live:** 500 ms after the last keystroke, build the text on a worker thread (`jobs`), using `codesync::plan(text, model, rw) -> Result<CellBuild, String>`. Apply it on the UI thread with `AppState::take_build(&CellBuild)` as one undo step. Takes made within 2 s of each other join the same step: record them with the same `merge` key (`Journal::record(step, label, merge: Some(key))` folds a step into the previous entry with that key, `journal.rs` 124-143; the kept entry restores the state before the first take). Do not use `join_last`. A text that does not build sets `CodeErrors`: the station keeps the last version that built, the problems list shows why, and nothing is asked. The debounce timer lives in `ui/code.rs` (`ctx.request_repaint_after`), with no structural change to `ui.rs` (F5).
- **A station that runs its code as written** (`Program::runs == RunsFrom::Code`, M4-d1a): Live keeps the code-to-station direction (a text that builds is taken), but a station edit never regenerates the code; the status becomes `VisualChanged` and Synchronize to RAPID asks, as M4-d1a specifies. `program.status` names the run source in its sentence.
- **Conflict:** both sides changed since the last sync. The Code tab shows a bar, and the next sync action opens `sync_ask_window` with: use the code (the station takes it), use the station (the code is rewritten; the text edits are lost, said plainly), or cancel. This is the only place one side overwrites the other. It is never silent.
- **Manual mode** keeps today's buttons and questions.
- **The engine asks too.** `program.sync` refuses while the status is `CodeEdited`, `CodeErrors` or `Conflict` unless `wins=station` is given, and `rapid.write` (no module) refuses while the status is `VisualChanged` or `Conflict` unless `wins=code`. The refusal names the status and the parameter. Today both overwrite silently (What exists). This applies to scripts, the local API and MCP callers alike; the MCP tool layer already turns refusals into questions.
- **`rapid_status` gains the both-changed case**: check hand edits before comparing the generated text, and return `Conflict` when both differ.
- **Settings in tests.** `SyncMode` lives in `Settings`, but `AppState` carries the effective mode (`AppState::sync_mode`, a new field in `state.rs`), set from settings by the window. Tests set it on the state; they never load or save the user's settings file. SC-M5-02 keeps passing unchanged in `Manual`, and is also run once in `Live` (its "To station" step is then the debounce's take).
- **Speed:** cache `generate_source` output per program and station revision so that `rapid_status` stops regenerating every frame. Measure take and regenerate for a 200-move module in debug and optimized builds (`--perf-log`) and quote the numbers. Budget: under 50 ms optimized. A slower take stays on the worker.
- **Backups** keep their model: text is the source of truth and Apply rebuilds. Live mode applies an edited module after the same 500 ms when it builds (`ImportedCell::set_module_text`), so both sources behave the same.

### 5. Per-row tool and work object (App, M5-a5)
The path editor grid (`ui/work.rs` 1395 onward) and Properties for selected moves gain **Tool** and **WObj** columns. Tool lists the robot tool, `tool0` and the tooldata the module declares. WObj lists `wobj0` and the station work objects. The engine form is the existing `moves.set` with two new parameters, `tool=` and `wobj=`.
- Changing a move's work object re-parents its target and keeps the world pose (`Step::TargetFrame`). A target shared with moves that stay in another work object refuses, naming them.
- Changing the tool sets `ProgramRow::tool`. 3D preview, reach and teach use that tool's TCP when its tooldata value is known statically (the robot tool, or a carried `PERS tooldata` literal read with the existing `tool_load` / `CellTool::tframe` code). Otherwise they use the robot tool and the row shows a note. The IK goes through the robot's kinematic model as M2-d3 leaves it (built from the station-model robot description, D4); `robot.rs` is edited after M3-b3 (F12).
- Backups: `set_move_tool` and `set_move_wobj` are text patches on the move's operand spans (new in `pathedit.rs`; `set_move_speed` is `imported.rs` 2541). `MoveText` has no tool or work-object span today (`imported.rs` 316-330); add `tool: Option<(usize, Span)>` and `wobj: Option<(usize, Span)>` (the `\WObj` switch's whole span, or `None` when absent: then the patch inserts ` \WObj:=<name>` after the tool operand). For a backup the work-object change behaves like the station's: the robtarget's written values are rewritten so the world pose stays (one patch set, one build), and a robtarget used by moves that stay in another work object refuses, naming them. Changing a backup's `\WObj` without moving the values would move the robot in the world, which the panel must never do silently.

### 6. Palette metadata on the signature table (rapid-core, M5-b1)
M1-a4's generated table (`src/target/rw6_signatures.rs`) is the single data source (D31, lead note L4). M5-b1 uses only M1-a4's public items, `BuiltinSignature`, `SignatureParam`, `SigMode`, `rw6_signature`, `rw6_signatures` and `Target::builtin_signature` (signatures in What exists), and declares no signature, parameter or access type of its own (no `SigParam`, `InstrSig` or `Access`). It adds palette metadata on top, in a new module `crates/rapid-core/src/target/palette.rs`:
```rust
use super::{BuiltinKind, BuiltinSignature, SignatureParam, SigMode, Target};
use crate::ast::{Arg, RoutineDecl};

pub enum Group { Motion, Io, Wait, Interrupt, Flow, Error, Settings, Message }
pub struct PaletteItem {
    pub name: &'static str,
    pub group: Group,
    pub form: Option<&'static BuiltinSignature>,   // None: text row only
}
/// Names filtered by `Target::builtin` (None: the union); `form` is `rw6_signature(name, kind)`
/// when `target.builtin_signature(name, kind)` is Some (RobotWare 6 up to 6.16.04), else None.
pub fn palette(target: Option<&Target>) -> Vec<PaletteItem>;
/// What a form edits: a builtin row of M1-a4's table, or a user PROC read from its declaration.
pub enum FormSig<'a> { Builtin(&'static BuiltinSignature), Proc(&'a RoutineDecl) }
pub enum FieldKind { Target, JointTarget, Speed, Zone, Tool, WorkObject, Signal(SignalKind), DioNum,
                     Number, Bool, Text, IntNum, DeclaredOfType(String), Expression }
pub enum SignalKind { Di, Do, Go }
pub fn field_kind(ty: &str, mode: SigMode, dims: u8) -> FieldKind;     // table below
pub enum FormValue { Absent, Present, Value(String) }                  // per parameter, in order
pub fn read_call(sig: &FormSig<'_>, args: &[Arg], text: &str) -> Option<Vec<FormValue>>;  // None: not form-editable
pub fn write_call(sig: &FormSig<'_>, values: &[FormValue]) -> String;  // "WaitDI diArcOk, 1 \\MaxTime:=2;"
pub struct StatementRow { pub keyword: &'static str, pub page: Option<u16>, pub group: Group }
pub const STATEMENT_ROWS: &[StatementRow];                             // CONNECT, RETRY, RAISE, RETURN, TRYNEXT, EXIT
```
- **The palette set is exactly the instructions of Facts 1-17 and 21** (IDelete and IDisable included: PickPlace01 needs IDelete), each assigned a `Group`. Shapes come from M1-a4's `SignatureParam` fields: `optional` with `mode == SigMode::Switch` is a check box; `optional` with any other mode is a check box plus a field; parameters sharing a `group` number are a radio row (with "none" when they are optional); `dims > 0` (`\MsgArray`) is an array field. Optional arguments that `Target::optional_argument` answers `NotAvailable` for are dropped; `None` keeps the argument (see Assumptions). The page shown is `BuiltinSignature::page`.
- **Statement keywords** (`STATEMENT_ROWS`) are palette rows, not signatures: CONNECT p. 164, RETRY p. 624, RAISE p. 580, TRYNEXT p. 987 and EXIT p. 211 (as the manual's own cross-references give them: "TRYNEXT - Jumps over an instruction which has caused an error on page 987" on p. 624 and "EXIT - Terminates program execution on page 211" on p. 821); RETURN's page was not looked up: the coder reads it from `rw6_catalog.rs` and checks the PDF page, else leaves `page: None`. Their writer emits their own syntax.
- `read_call` refuses `Named` and `Conditional` arguments and unknown switches. Those rows stay text rows.
- A user `PROC` gets a form from its declaration through `FormSig::Proc`: `ParamGroup` gives names, types, access and optional `|` groups (`ast.rs` 137-171). The form code reads each parameter as (name, optional, group, `SigMode`, type, dims) from either source, mapping a declared access to `SigMode` (none to `In`, `VAR` to `Var`, `PERS` to `Pers`, `INOUT` to `Inout`, a `switch` parameter to `Switch`); no `SignatureParam` is built at run time (its fields are `&'static`) and no second parameter type is declared.
- Leave `lower.rs` 54-59 as they are; a test asserts they agree with the table's required names (`MOVE_PARAMS` equals MoveJ's required parameters, and so on).
- **No second script.** M1-a4's `crates/rapid-core/tools/gen_rw6_signatures.py` is the only generator and its `--tsv <file>` dump is the review tool: M5-b1 runs it once over the extracted manual text (kept in a scratch folder outside the repository; the extraction is M1-a4's `tools/extract_pdf_text.py`) and checks every palette instruction's Syntax block, page and parse result in the dump. A palette row the generated table lacks or gets wrong is added as an `OVERRIDES` entry in `gen_rw6_signatures.py` (with page and reason), and `rw6_signatures.rs` is regenerated in the same commit. The generator is not run in CI; its output is committed and reviewed.

**A generic form** needs only the parameter's type, mode and dims (`field_kind`). Each field kind follows from them:

| Type or mode | Field |
|---|---|
| `robtarget` | target picker: list plus Pick in 3D |
| `jointtarget` | declared names |
| `speeddata`, `zonedata` | predefined plus declared names |
| `tooldata` | tools |
| `wobjdata` | work objects |
| `signaldi`, `signaldo`, `signalgo` | signal names (see Assumptions) |
| `dionum` | 0 / 1 |
| `num`, `dnum` | number field with `calc` arithmetic |
| `bool` | TRUE / FALSE |
| `string` | text, quoted on write |
| `intnum` | declared intnum names plus New |
| `identno`, `stoppointdata`, `loaddata`, other types | declared names of that type or a typed expression, checked by parsing |
| `SigMode::Var` / `Pers` / `Inout` / `Ref` | declared names only, never an expression |
| `SigMode::Switch` | check box, no field |
| `SigMode::Unknown` | typed expression, checked by parsing (M1-a4 marks parameters whose mode the manual prints inconsistently) |

### 7. Palette, recipes and rows (App: engine M5-b2a, window M5-b2b)
- **Palette (M5-b2b):** a dock section ("Instructions", Program ribbon, also in the 3D and tree right-click menu "Insert instruction"). It has search, groups and the form. Insert puts the row after the selected step (or move) of the selected path, or in a chosen section (body, error, backward, undo). The same palette works on backup routines: `ImportedCell::insert_lines` after a move, one build. Every window action runs an engine command (`steps.add`, `steps.edit`, `handler.retry`, ...).
- **Editing a row (M5-b2b):** clicking an instruction row opens its form when `read_call` accepts the text. Otherwise it opens a one-row code editor (parse plus check, problems shown, Enter applies). Compound rows show their inner lines as read-only children in the tree.
- **Recipe "Retry on error"** (path right-click, palette group Error; engine `handler.retry`, M5-b2a). The recipe writes **exactly the two shapes of the north-star draft** (`docs/plan/northstar.md` section 8), so that acceptance 3 can be met by the recipe and not by typed code. Fields: errors `E` (default `ERR_WAIT_MAXTIME`, Fact 8; several are joined `ERRNO = E1 OR ERRNO = E2`), counter name `C`, retries `N` (1-4, warning above 4 per Fact 14), rows on every error `F` (palette rows, may be empty), rows before retrying `B`, and counter scope `module` (default) or `local`.
  - Counter: `module` adds the module data item `VAR num C := 0;` (a `Code` item placed after the targets) and the body row `C := 0;` as the path's **first** step; `local` adds the routine local `VAR num C := 0;` instead and no reset row (that relies on routine data being initialised at every call: see Assumptions).
  - Shape "nested" (used when `F` is not empty; PlasmaCut01 `TorchOn`):
    ```
    ERROR
        IF ERRNO = E THEN
            F...
            IF C < N THEN
                C := C + 1;
                B...
                RETRY;
            ENDIF
        ENDIF
        RAISE;
    ```
  - Shape "combined" (used when `F` is empty; PickPlace01 `WaitForPart`):
    ```
    ERROR
        IF ERRNO = E AND C < N THEN
            C := C + 1;
            B...
            RETRY;
        ENDIF
        RAISE;
    ```
  - The end is always `RAISE;` (Fact 15: propagates to the caller's handler). `TRYNEXT`/`RETURN` ends and the `ERROR (list)` form are left out of M5 (no acceptance needs them; Fact 14 also says RETRY cannot restart a RAISEd error).
  - It reopens its own exact shapes (AST pattern match on the stripped handler); any other handler is edited row by row. The shapes are OpenStation's choice, logged in decisions.md together with M4-d1b's program text.
- **Recipe "Interrupt on a signal"** (engine `interrupt.signal`, M5-b2a). Fields: signal, value 0/1, `\Single`, intnum name, trap name, the path and step where it is armed, optionally the path and step where it is deleted (`IDelete <n>;`, Fact 21), and the trap's rows (default `TPWrite "<text>";`). It writes `VAR intnum <n>;` as a `Code` item, the rows `CONNECT <n> WITH <trap>;` and `ISignalDI [\Single,] <sig>, <v>, <n>;` (the order of Facts 11 and 24), and a `PathKind::Trap` path. Each piece is an ordinary row afterwards.
- **Module data.** The north-star programs declare module data (`VAR num nArcRetries := 0;`, `VAR bool bExpectPart := FALSE;`). Add `data.add decl=<one declaration>` (parsed as one module data declaration, refused otherwise; becomes a `Code` item) and `data.delete names=`. The recipes call the same function.
- **MoveC from the UI and the engine:** `path.add kind=c via=<targets>`: with `kind=c`, `via` is required and must list as many targets as `target`, paired in order. Backups already have `join_as_circle`.
- **Engine text values.** RAPID text in `args=` / `text=` / `decl=` contains `"`, `;` and spaces; the command line splits on spaces and `;` outside double quotes and doubles a quote inside quotes (`api.rs` 83-105, 175-213). Scripts therefore write `steps.code path=TorchOn text="TPWrite ""Arc lost"";"`. One test (`steps_code_with_a_string_literal`) covers it.

### 8. Program browser (App, M5-b3)
The Code tab browser becomes the program browser:
- task node (`task_name`, backups only); modules; for each module, Routines (icons PROC, FUNC, TRAP; a "rows" badge on routines that are station paths or backup routines with moves) and a collapsed Data group;
- clicking a path routine selects it in the trees and the path editor; clicking any other routine jumps to it in the code (`code.goto name=`; headless it returns module, line and column).

The station shows its one module with `main`, paths, traps and carried routines. The same widget serves both modes, per the one-window rule.

### 9. The corpus round trip (App tests, M5-c1)
**What counts as "the M1 corpus of paths":** the valid corpus files that contain at least one motion instruction (MoveJ, MoveL, MoveC, MoveAbsJ): 04, 13, 18, 19, 27, 32, 38. Each runs once per `! target:` line (the union when it has none).

The test also runs on **all 48 valid files**, because the model carries everything verbatim. The box is ticked when the seven pass; plan question Q26 asks whether to require all 48.

Test `crates/openstation-app/tests/roundtrip_corpus.rs`, for each file and target:
1. Read the files from `PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../rapid-core/tests/corpus/valid")`, sorted; decode as UTF-8, else byte for byte as ISO-8859-1, exactly as `rapid-core/examples/rapid_check.rs` does. `rapid-core/tests/common/mod.rs` belongs to another crate's test target and cannot be imported; copy its 20-line `targets()` rule (`! target: <v>` lines, `any` = union, none = union only) into the new test file.
2. Make a new station with the IRB 4600 (`AppState::new_station(&NewStation { tool: None, ..NewStation::default() })`; the default spec puts a tool on the robot, `modeling.rs` 123-133, which a module without moves would never remove; no user settings).
3. Set `program.robotware` to the target, or `"any"` for the union (only `sync_from_code`'s `Target::parse(..).ok()` reads it, `codesync.rs` 147; `new_station` itself refuses `"any"`).
4. `sync_from_code(text)` must succeed, and the station must have taken something: per file, the expected numbers of paths, move rows, instruction rows and code items are pinned in the golden summary.
5. Write the text with `generate_source`.
6. `normalized(original) == normalized(generated)` (M1-a1's function). On failure, print both texts and the first differing declaration.
7. Idempotence: `sync_from_code(generated)` on the same station, then `generate_source`; the text must be byte-identical to the first generated text.
8. Golden: the generated text must equal `tests/golden/roundtrip/<file>.<target>.mod`, and the summary must equal `tests/golden/roundtrip/summary.txt`, both through `compare_or_bless` (section 0; `OPENSTATION_BLESS=1` rewrites, the note goes in the commit message).
9. The test must be able to fail: a unit test in the same file feeds one hand-made module through a deliberately lossy path (a `Program` with one `ProgramRow` speed changed after the take) and asserts the comparison reports the difference with the first differing declaration named.

### 10. North-star built visually (App, M5-c2)
How each construct of both programs is created, today and after M5:

| Construct | Today | After M5 (visual tool and engine command) |
|---|---|---|
| Robot, table, plate (STEP), wobjTable | New station; `import`; `workobject.create`, 3-point work object, Align | unchanged |
| Tool `tTorch` / gripper tooldata | Robot tab window only | the same window, plus `robot.tool name= tcp= r= mass= cog=` |
| Pierce targets at CAD hole centres | 3D snap "circle centre" by click; `plate.program` makes whole programs | plus `target.create circle=<part>:<k>` (exact `CircleFeature::centre`, an `f64` `DVec3` in the mesh frame, `station-model/src/mesh.rs` 160-175, placed by the part's pose, so it equals the CAD centre bit for bit) and `list what=circles part=` (index, world centre, radius, axis). A through-hole has **two** circles (top and bottom rim); the list shows both and the pierce uses the top one, so the command takes a circle index, not a hole index |
| Approach and exit points | copy + `paste d=0,0,-50 frame=own`; `target.standoff` | unchanged |
| MoveJ / MoveL | `path.add kind=j|l`, path from targets | unchanged; per-row tool/wobj via `moves.set tool= wobj=` |
| Full circle with two MoveC | Edges tool / `plate.program` (`max_arc` splits arcs); no engine MoveC | plus `path.add kind=c via=` |
| Set / Reset (PlasmaCut01 uses `Set doTorchOn`, not SetDO) | edge-path hook text only | palette; `steps.add path=TorchOn instr=Set args=doTorchOn` |
| WaitDI with \MaxTime | hook text only | palette form (MaxTime check box plus number) |
| Routines without moves (`TorchOn`, `TorchOff`) | `path.new` (a path with no moves is allowed; the program as a whole needs one move) | unchanged; rows from the palette |
| Module data `VAR num nArcRetries := 0;` | none | `data.add`, or the retry recipe with counter scope `module` |
| Counter reset `nArcRetries := 0;` | none | written by the retry recipe |
| ERROR handler with RETRY | none | "Retry on error" recipe (nested shape); `handler.retry` |
| TRAP, CONNECT, ISignalDI, IDelete | none | "Interrupt on a signal" recipe; `interrupt.signal` |
| Procedure calls | `path.call`, drag and drop | unchanged; `main` explicit when needed |
| Names as in the original | `rename` (many at once) | unchanged |
| Confs as in the original | reach check Apply pins confs | unchanged |

Each demo has a script of engine commands (`e2e/northstar/plasmacut-01/build.oscmd`, run with `--script` and by the test). It starts from M4-d1b's `e2e/northstar/plasmacut-01/bare.ostation` (built by `samples::plasmacut_01_bare()`: robot, fixtures, plate, `io` signals and rules; no code, tool or work object) and ends with `program.sync`. The test compares `normalized(generated)` with `normalized(PlasmaCut01.mod)`, M4-d1b's committed original, using M1-a1's `rapid_core::ast::normalize::normalized`. The UI runs the same commands (house rule), and a `--demo-menu` screenshot run shows the palette and recipes for the record.

**Logs.** The canonical log carries `where` = `Module:line:col` (`docs/plan/m4-services.md` section 2), so an AST-equal but differently laid out module does not give a byte-identical log. M5-c2 therefore never promises byte-equal logs; its one log test (`plasmacut_built_station_runs_like_the_original`, after M4-d2 and M4-c3) runs both stations through `program::run_station` and compares the canonical logs with the `where` field removed (kind, routine, time and text). This also answers the M4-d brief's request for a paths-against-code run comparison once the lossless model exists (`docs/plan/northstar.md` section 2).

**Coordination with M4-d1b (plan question Q11):** the originals must be written in a shape these tools produce:
- paths without parameters;
- approach points as declared targets (no `Offs`);
- the declaration order `generate_source` writes for a new station (section 2, "Canonical order");
- confs as OpenStation's reach check writes them;
- handler and interrupt statements in the recipes' shapes.

The M4-d draft (`docs/plan/northstar.md` section 8) already meets all five for **PlasmaCut01**, checked line by line against this brief: generator order (tool, `vCut`, `wobjTable`, the 24 targets in first-use order, then `nArcRetries`, `main`, `Hole1`..`Hole4`, `TorchOn`, `TorchOff`), no `Offs`, no parameters, confs to be re-taken from the reach walk, the handler in the recipe's nested shape. **PickPlace01** meets them except one row: its trap body `IF NOT bExpectPart THEN ... ENDIF` has no form or recipe, so it can be built only as a code row (`steps.code`). Whether a typed code row counts as "built visually" is part of plan question Q11.

## Work packages

Order: M5-b1 (small-crate lane, right after M1-a4), then in the spine lane M5-a2a, M5-a2b, M5-a3, M5-a5, M5-a4, M5-b2a, M5-b2b, M5-b3, M5-c1, M5-c2. M5-a1 does not exist as a package: the stripper is M1-a1's (D31, lead note L4). Every app package comes after ENG-1 in the app lane and sets `CmdKind` on each command it adds (section 0). Per the plan's working rule 6 (`docs/plan/README.md`), a package does not edit the shared docs itself: it writes `docs/plan/notes/<package id>.md` with the changelog entry, the user-guide text, the decisions (format version, recipe shapes, sync rules), the progress entry with quoted output, the boxes it claims and the roadmap row including its scenarios for the feature table (REL-a8 audits it); the integration step moves them into the docs. Scenario files in `e2e/scenarios/` are written by the package itself. Every package ends with `cargo test` for the crates it touches, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check` and, for app packages, launcher `openstation.cmd smoke` and `doctor`.

**M5-b1 - Palette metadata on M1-a4's signature table (M). rapid-core only, does not build the app.** Depends on M1-a4.
- Files: `crates/rapid-core/src/target/palette.rs` (new), `target.rs` (`pub mod palette;`); only when the review finds a missing or wrong palette row: `crates/rapid-core/tools/gen_rw6_signatures.py` (`OVERRIDES` entries) and the regenerated `src/target/rw6_signatures.rs`. No type in `palette.rs` is named `SigParam`, `InstrSig` or `Access`, and no new script is added.
- Steps:
  1. Run `gen_rw6_signatures.py --tsv <scratch file>` on the extracted manual text and review the Syntax block, page and parse of every palette instruction (Facts 1-17 and 21); record the reviewed list in the package's notes file (`docs/plan/notes/M5-b1.md`).
  2. For each palette instruction with no row or a wrong row: an `OVERRIDES` entry with page and reason, regenerate, and re-run M1-a4's tests (`movel_signature_matches_page_466` and the others stay green).
  3. `Group` for the palette set; `palette(target)` over `rw6_signature` gated by `Target::builtin_signature`; `field_kind(ty, mode, dims)`; `FormSig`; `read_call` / `write_call`; `STATEMENT_ROWS`; user `PROC` forms through `FormSig::Proc`; tests.
- Tests: `every_palette_instruction_has_a_signature_row_for_6_10_01` (each name has `rw6_signature(name, BuiltinKind::Instruction)` and `Target::builtin_signature` answers for 6.10.01), `every_palette_item_names_its_page`, `move_params_agree_with_lowering`, `waitdi_form_has_maxtime_and_timeflag`, `setdo_sdelay_and_sync_are_alternatives` (same `SignatureParam::group`), `idelete_takes_one_var_intnum` (`SigMode::Var`, `ty == "intnum"`), `waituntil_starts_with_inpos_switch` (`SigMode::Switch`), `read_then_write_reproduces_the_statement` (proptest over generated values for each palette signature: `parse(write_call(v))` gives back `v`), `named_or_conditional_arguments_are_not_form_editable`, `rw6_drops_arguments_added_later` (via `optional_argument`), `palette_without_rw6_target_offers_text_rows_only` (union and 8.3: every `form` is None), `user_proc_declaration_gives_a_form` (`FormSig::Proc` with `VAR`, `PERS`, `INOUT`, a switch and an optional `|` group).
- Runs in CI: all of the above in the `check` job on Windows, Linux and macOS. The generator and the `--tsv` review run locally only (the manual is not in the repository).
- No E2E (library only). Engine commands: none (they come with M5-b2a).

**M5-a2a - Lossless program model, generator and archive (L). Builds the app.** Depends on M4-d1a and M4-d1b (program.rs and archive.rs as M4-d leaves them), M1-a1, and ENG-1 through the app lane.
- Files: `program.rs`, `paths.rs`, `program_ops.rs`, `archive.rs`, `reach.rs` (rows only), `journal.rs` (unchanged `Step::Program`).
- Steps:
  1. Add `ProgramRow::new` and replace the struct literals (count them with `git grep "ProgramRow {"`).
  2. Add the new fields with defaults (`PathKind`, sections, `MainDef`, `ModuleDoc`, `Remembered`, `SpeedDef`).
  3. Write `canonical_decl` and `generate_source` with layout and remembered declarations.
  4. Add `Program::in_main(i)` and the explicit main.
  5. Archive: the next free version (section 0), written only when a new field is used; every earlier version loads.
- Tests: `generate_follows_layout_and_appends_new_items`, `remembered_declaration_written_verbatim_until_changed`, `edited_target_rewritten_keeping_pers_storage`, `extras_written_in_source_order`, `explicit_main_keeps_its_statements`, `trap_and_handlers_written_in_kernel_order`, `trap_written_without_parentheses` (the generated text parses and the trap's line is `TRAP name`), `absent_main_writes_no_main`, `layout_without_tool_item_writes_no_robot_tool`, `edited_target_keeps_extax_and_lead_comment`, `canonical_order_puts_module_data_after_targets` (a station with one module data item writes tool, speed, work object, targets, the data, main, paths in that order), `older_station_versions_load_with_defaults`, `station_without_new_fields_saves_its_old_bytes`, `lossless_fields_round_trip_and_take_the_new_version`.
- No E2E yet (SC-M5-03 comes with M5-a3, which first lets text fill the model).

**M5-a2b - Names in carried text, clipboard and tree nodes (M). Builds the app.** Depends on M5-a2a, M2-a7 (`ui/work.rs`).
- Files: `rename.rs`, `program_ops.rs` (delete checks), `clipboard.rs`, `ui/work.rs` (tree rows for traps, an explicit main, handlers and locals), `i18n.rs`.
- Steps: whole-word rename into instruction text, handler steps, locals and `Code` items; `LayoutItem::Path` rename; delete refusals naming the code row; clipboard copies of extras, tools, kinds and sections; tree nodes.
- Also here (lead note L45): a call of a trap routine from another path is refused as `path.main` refuses one (M5-a2a guards only `main`): `path.call` with a trap as the callee, a call dropped onto a path in the tree, and a pasted call of a trap refuse with the checker's reason ("is a trap routine — it runs via CONNECT and interrupts, not by calling it") and change nothing, also for the other items named with it. Test `calling_a_trap_routine_is_refused` (engine command, tree drop through the command, paste).
- Tests: `rename_reaches_names_in_code_rows`, `rename_skips_comments_and_strings`, `delete_target_named_by_a_code_row_refuses`, `copy_paste_keeps_extras_tool_and_sections`. Window half: `tests/ui_headless.rs::tree_shows_trap_and_handler_nodes` (S12), else screenshot-verified.
- No new scenario.

**M5-a3 - Code to station by statements (M). Builds the app.** Depends on M5-a2a and M1-a1 (`rapid_core::ast::normalize::normalized` for the AST-identical tests and SC-M5-03; lead note L4).
- Files: `codesync.rs`, `imported.rs` (`CellMove::stmt_span`), `i18n.rs` (report texts), `tests/northstar.rs` (take numbers, section 3).
- Steps: implement section 3 and remove the lossy substitutions.
- Tests: `statement_span_includes_semicolon` (a move and an `IF ... ENDIF`), `io_waits_calls_become_instruction_rows`, `compound_statement_is_one_row_verbatim`, `declared_zone_kept_by_name`, `comments_survive_take_and_write` (including a comment after an instruction's `;` and one among locals), `handlers_locals_local_and_trap_taken`, `take_generate_is_ast_identical_for_demo_and_corpus_04`, `take_is_idempotent`, `proc_with_optional_params_is_a_code_item`, `differently_spelt_names_stay_code_rows` (`movel p10` and `MoveL P10` against `p10`), `module_without_moves_keeps_no_robot_tool`, `engine_takes_record_one_merged_undo_step`, `crlf_text_is_carried_as_lf`. The existing `codesync` tests are updated: `main_with_its_own_moves_becomes_a_path...` now expects an explicit main.
- E2E **SC-M5-03 "A whole module becomes rows and comes back the same"**:
  - GIVEN a new station with the IRB 4600-40/2.55 and an empty program.
  - WHEN `rapid.write` puts a module with a tooldata, a work object, four targets, a LOCAL PROC with a local num and an ERROR handler with RETRY, a TRAP (written `TRAP name`, no parentheses), Set, WaitDI \MaxTime, WaitTime, a procedure call with arguments, a WHILE loop and comments; then `program.sync`.
  - THEN the station has the targets in the work object; the paths have the expected numbers of move rows (drawn in 3D) and instruction rows; the trap is a trap path; the written code is AST-identical to the module; the comments are still in the text.
  - Test `sc_m5_03_whole_module_to_rows_and_back` in `tests/e2e_scenarios.rs`, scenario file `e2e/scenarios/SC-M5-03-whole-module-rows.md`. (Every new scenario SC-M5-03..09 gets its `.md` file beside the test.)

**M5-a5 - Per-row tool and work object (M). Builds the app.** Depends on M5-a2a, M3-b3 (`robot.rs`, F12). `moves.set` keeps the `CmdKind::Edit` ENG-1 gave it.
- Files: `ui/work.rs`, `ui/selectview.rs` (Properties for moves), `api/commands.rs` (`moves.set tool= wobj=`), `imported.rs` (`MoveText::tool`, `MoveText::wobj`), `imported/pathedit.rs` (`set_move_tool`, `set_move_wobj`), `reach.rs` and `robot.rs` (the row's tool for IK).
- Tests: `move_tool_written_and_used_for_reach`, `move_wobj_reparents_target_keeping_world_pose`, `shared_target_in_two_wobjs_refuses`, `backup_move_tool_patch_is_minimal`, `backup_move_wobj_keeps_world_pose`.
- E2E **SC-M5-05 "Tool and work object per move"**:
  - GIVEN the SC-M5-02 station with a second tooldata declared in the code and a second work object.
  - WHEN `moves.set moves=Path_10:3 tool=tGun2` and `moves.set moves=Path_10:4 wobj=Wobj_2` run.
  - THEN the code's moves 3 and 4 read `tGun2` and `\WObj:=Wobj_2`; target 4 keeps its world pose; the grid shows both; undo restores both in one step each; a backup routine gets the same two edits as minimal patches (the tool operand replaced; `\WObj` inserted or replaced and the robtarget's values rewritten so its world pose is unchanged to 1e-6 mm, one build); a `moves.set ... wobj=` on a robtarget shared with a move that stays refuses and names that move.
  - Test `sc_m5_05_tool_and_wobj_per_move`; scenario file `e2e/scenarios/SC-M5-05-tool-wobj-per-move.md`.

**M5-a4 - Strict live sync (M). Builds the app.** Depends on M5-a3, M4-c5 (`ui/code.rs`), M4-d1a (`RunsFrom`) and M4-d1b (spine order), ENG-1 (`CmdKind`).
- Files: `workflow.rs` (`RapidStatus`, revision cache), `codesync.rs` (`plan`, `take_build`), `settings.rs` (`SyncMode`), `state.rs` (`AppState::sync_mode`), `ui/code.rs` (debounce, worker, bar, ask variant), `ui/tasks.rs`, `api/commands.rs`.
- Engine (D28 owner; M8-ev2 reuses these names):
  - `program.sync [wins=station]` (existing, `CmdKind::Edit`) refuses while the status is `CodeEdited`, `CodeErrors` or `Conflict` without `wins`;
  - `program.take [wins=code]` (new, `CmdKind::Edit`) takes the current code;
  - `rapid.write text= [wins=code]` (existing, kind unchanged; no module) refuses while the status is `VisualChanged` or `Conflict` without `wins`;
  - `program.status` (new, `CmdKind::Read`) returns one of the six states with a sentence that also names the run source;
  - `settings.sync mode=live|manual` (new, `CmdKind::Setting`; sets the window's setting and `AppState::sync_mode`; headless runs change only the state).
- Tests: `station_edit_rewrites_code_when_in_sync`, `station_edit_with_untaken_code_edits_is_a_conflict`, `code_that_does_not_build_leaves_station_and_sets_code_errors`, `takes_while_typing_join_one_undo_step`, `status_does_not_regenerate_every_frame` (revision cache hit count), `engine_sync_refuses_over_hand_edits_without_wins`, `rapid_write_refuses_over_station_changes_without_wins`, `both_changed_reads_conflict`, `sc_m5_02_passes_in_live_mode`, `code_run_station_edit_does_not_rewrite_code`. Window half: `tests/ui_headless.rs::conflict_bar_and_question_appear` (S12), else screenshot-verified.
- Measurement (local, optimized and debug, quoted in the package's notes file for progress.md): take and regenerate of a 200-move module.
- E2E **SC-M5-04 "Code and station stay in step; only a conflict asks"**:
  - GIVEN the SC-M5-02 station synced, Live mode.
  - WHEN the code's speed of move 3 is changed and the debounce elapses (the test calls the take the debounce would).
  - THEN the grid reads v50 with no button pressed; moving target 2 with `move` rewrites the code's robtarget at once.
  - WHEN the code is broken (`ENDPROC` misspelt) and a target is moved.
  - THEN the status is `Conflict` and the station kept the last good version; `program.sync` refuses without `wins`; `program.sync wins=station` rewrites the code.
  - Test `sc_m5_04_live_sync_and_conflict_prompt`; scenario file `e2e/scenarios/SC-M5-04-live-sync-conflict.md`. The test sets `AppState::sync_mode = Live` directly; it does not touch the settings file.

**M5-b2a - Rows, recipes and module data through the engine (M). Builds the app.** Depends on M5-b1, M5-a3, M4-a3a (signal list, `io.signal.*`), M4-a3b (I/O tab split of `ui/cell.rs`, spine order), ENG-1 (`CmdKind`).
- Files: `paths.rs` (insert into a section), `program_ops.rs`, `imported/pathedit.rs` (handler insert as a routine text splice, one build), `api/commands.rs` plus a new `api/palette.rs`, `i18n.rs`.
- Engine (`CmdKind` per section 0: the two `instr.*` commands `Read`, every other new command `Edit`):
  - `instr.list [filter=] [group=]` (`CmdKind::Read`);
  - `instr.describe name=` (`CmdKind::Read`; the form as JSON from M1-a4's `BuiltinSignature` via `palette.rs`: each `SignatureParam`'s name, `ty`, `SigMode`, optional flag, alternatives sharing a `group`, and the row's `page`);
  - `steps.add path= instr= args= [step=|before=|after=] [section=body|error|backward|undo]`: args as RAPID writes them, checked against the signature;
  - `steps.code path= text= [step=...] [section=]`: one or more statements, parsed;
  - `steps.edit path= step= args=|text=`;
  - `steps.delete path= steps=` (one undo step);
  - `handler.retry path= errors= retries= counter= scope=module|local first= before=` (`first` and `before`: RAPID rows, `;`-separated inside quotes; the shape follows from `first`: section 7);
  - `handler.clear path= section=error|backward|undo`;
  - `interrupt.signal signal= value= trap= int= path= step= single= log= [delete-path= delete-step=]`;
  - `data.add decl=`, `data.delete names=` (module data `Code` items);
  - `path.add kind=c via=` (`via` paired with `target`);
  - `path.kind path= kind=proc|trap`.
  - All take lists where it makes sense (several paths get the same handler in one step); a one-thing command refuses lists. Each works on station paths and backup routines.
- Tests: `steps_add_writes_the_signature_shape`, `steps_add_refuses_missing_required_argument`, `handler_retry_text_and_reopen`, `interrupt_signal_writes_three_pieces`, `palette_on_backup_inserts_lines_one_build`, `handler_retry_nested_shape_equals_plasmacut_torchon` (the recipe with `first="Reset doTorchOn"`, `before="WaitTime 0.5; Set doTorchOn"`, `retries=1`, `counter=nArcRetries` on a path holding `Set doTorchOn; WaitDI diArcOk, 1 \MaxTime:=2;` gives, after stripping spans, the same routine and the same module data item as the `TorchOn` text of the committed `e2e/northstar/plasmacut-01/PlasmaCut01.mod`), `handler_retry_combined_shape_equals_pickplace_waitforpart` (against the committed `PickPlace01.mod`), `data_add_refuses_two_declarations`, `path_add_kind_c_needs_paired_via`, `steps_code_with_a_string_literal`, `signal_field_offers_station_io_signals`.
- E2E **SC-M5-06 "Instructions from forms, in station and backup"**:
  - GIVEN the SC-M5-02 station and the sample backup (`write_sample_backup`).
  - WHEN `instr.describe name=WaitDI`, then `steps.add instr=SetDO args="doTorchOn, 1"` and `steps.add instr=WaitDI args="diArcOk, 1 \MaxTime:=2"` after move 2 in both, then `handler.retry` with retries 1, then `interrupt.signal`.
  - THEN the form lists Signal (VAR signaldi), Value (dionum), MaxTime (num, optional), TimeFlag (VAR bool, optional) with page 1040; both programs build clean for 6.10.01 with the rows in place; the tree shows the rows and the handler; the station code is AST-identical after take and write.
  - Test `sc_m5_06_palette_forms_station_and_backup`; scenario file `e2e/scenarios/SC-M5-06-palette-forms.md`.

**M5-b2b - Palette window, row forms and menus (M). Builds the app.** Depends on M5-b2a, M2-a5 (harness).
- Files: `ui/palette.rs` (new), `ui/dock.rs`, `ui/ribbon.rs`, `ui/objmenu.rs`, `ui/work.rs`, `ui/cell.rs`, `ui/context.rs` (`DEMO_MENUS`: a `palette` demo), `i18n.rs`.
- Steps: dock section with search, groups and the generated form (field kinds of section 6); Insert through `steps.add`; row click opens form or one-row editor through `steps.edit`; recipe windows through `handler.retry` and `interrupt.signal`; ribbon and right-click entries; `--demo-menu palette` screenshot run.
- Tests: `objmenu::tests::insert_instruction_maps_to_steps_add`, `tests/ui_headless.rs::palette_insert_runs_steps_add`, `tests/ui_headless.rs::row_click_opens_form_or_code_editor` (S12; else screenshot-verified and written down). Glyph test stays green.
- No new scenario; SC-M5-06's scenario file gains a window half naming these harness tests.

**M5-b3 - Program browser (S). Builds the app.** Depends on M5-a2a, M4-c5 (`ui/code.rs`), M5-a4 (`ui/code.rs`, F20).
- Files: `ui/code.rs` (browser), `ui/browser.rs`, `codeassist.rs` (routine kinds), `api/commands.rs` (`list what=routines`, a new value of the existing `list`, which keeps its kind; `code.goto name=`, new, `CmdKind::Read`).
- Tests: `routines_listed_with_kinds_station_and_backup`, `clicking_a_path_routine_selects_the_path` (`tests/ui_headless.rs`, S12), `code_goto_returns_module_line_column`.
- E2E: included in SC-M5-06 THEN (`list what=routines` names main PROC, Path_10 PROC with rows, the trap TRAP; the backup lists its task, modules and routines).

**M5-c1 - Corpus round trip (M). Builds the app (tests only).** Depends on M5-a3, M1-a1.
- Files: `crates/openstation-app/tests/roundtrip_corpus.rs`, `tests/common/bless.rs` (if absent), `tests/golden/roundtrip/*`, `e2e/scenarios/SC-M5-07-corpus-round-trip.md`; fixes in `codesync.rs` / `program.rs` for files that fail.
- Tests: `corpus_paths_round_trip_ast_identical` (the 7 files), `whole_valid_corpus_round_trips` (48 files), `round_trip_is_idempotent`, `round_trip_goldens_match`, `lossy_program_is_reported` (section 9 step 9).
- E2E **SC-M5-07 "The corpus of paths survives text to 3D to text"**:
  - GIVEN each valid corpus file with motion instructions, for each target it names.
  - WHEN it is taken into an empty IRB 4600 station and written back.
  - THEN the written module is AST-identical with spans stripped; taking it again writes the same text; the text equals the reviewed golden.
  - Closes acceptance 2.

**M5-c2 - North-star built visually (M). Builds the app.** Depends on M5-b2a, M5-a5, M5-c1, M4-d1a and M4-d1b (originals, `bare.ostation`), M4-d2 and M4-c3 (for the log test only), and, for SC-M5-09 only, M2-d3 (IRB 1200) and M4-d3 (PickAndPlace station).
- Files: `api/commands.rs` (`target.create circle=` and `list what=circles`, new parameter values of existing commands that keep their kinds; `robot.tool name= tcp= r= mass= cog=`, new, `CmdKind::Edit`; D28 owner), `e2e/northstar/plasmacut-01/build.oscmd`, `e2e/northstar/pickandplace-01/build.oscmd`, `tests/e2e_scenarios.rs`, `e2e/scenarios/SC-M5-08-plasmacut-built-visually.md`, `e2e/scenarios/SC-M5-09-pickandplace-built-visually.md`.
- Tests: `target_create_circle_is_the_exact_centre` (bit-equal to the world image of `CircleFeature::centre`), `robot_tool_command_sets_tooldef`, `list_circles_shows_top_and_bottom_rims`, `plasmacut_built_station_runs_like_the_original` (canonical logs through `run_station`, `where` removed; section 10).
- E2E **SC-M5-08 "PlasmaCut-01 built with the visual tools equals its original"**:
  - GIVEN `e2e/northstar/plasmacut-01/bare.ostation` (M4-d1b's `samples::plasmacut_01_bare()`: no program, tool or work object).
  - WHEN the build script runs: `robot.tool` for `tTorch`, the work object, pierce targets by `target.create circle=` (top rims), approach and edge targets by offsets in `wobjTable`, `rename`, `path.new` for `Hole1`..`Hole4`, `TorchOn`, `TorchOff` in that order, moves with MoveJ, MoveL and two MoveC (`path.add kind=c via=`), `vCut` as a program speed, calls `TorchOn`/`TorchOff`, `steps.add instr=Set`, `instr=WaitDI args="diArcOk, 1 \MaxTime:=2"`, `instr=Reset`, `handler.retry` (nested shape), the reach check's confs, `program.sync`. No `steps.code` call is allowed in this script (the test asserts the script text has none).
  - THEN each pierce target equals its CAD centre exactly; `normalized(generated) == normalized(PlasmaCut01.mod)` under the strict N of section 1; `rapid_check --robotware 6.10.01` is clean on the generated text.
  - Test `sc_m5_08_plasmacut_built_visually_equals_original`.
- E2E **SC-M5-09** is the same for PickAndPlace-01, with the interrupt recipe and two work objects (test `sc_m5_09_pickandplace_built_visually_equals_original`). It is written when M2-d3 and M4-d3 deliver the IRB 1200 station.
- Closes acceptance 3, per plan question Q11.

## Checks in CI

CI runs on every push and pull request on Windows, Linux and macOS (`.github/workflows/ci.yml`: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build`, `cargo test --workspace --locked`, and the `--smoke` window run).
- **In CI on all three systems:** M5-b1's rapid-core tests (proptest included); every app unit and integration test of this brief: `tests/roundtrip_corpus.rs` with its goldens (LF checkouts on every system, carried text stored as LF, so the goldens are the same), SC-M5-03..08 in `tests/e2e_scenarios.rs`, the `tests/api_engine.rs` additions, and the `tests/ui_headless.rs` window tests if M2-a5's harness runs there; fmt and clippy.
- **Not in CI:** the `--demo-menu` screenshot runs and any screenshot-verified window half (local Windows, recorded in the package's notes file for progress.md); the live-sync timing measurement (local, optimized and debug, quoted); launcher `smoke` and `doctor` (local); SC-M5-09 until the IRB 1200 station exists; a person using the palette with the mouse.
- The SC-M5-08 start file holds the plate mesh; M4-d1b's station-file comparison handles last-bit mesh rounding on macOS/Linux (`docs/plan/northstar.md` N10). SC-M5-08 compares programs and exact circle centres, which are stored exactly, so it does not depend on mesh rounding.

## Risks and what stays [UNVERIFIED]

- **Size.** M5-a2a touches every place that builds a `ProgramRow` or reads `in_main` (about 22 and 36 lines in `src/` alone, plus tests) and the archive. A slip loses data silently. The older-version load test, the old-bytes test and the round-trip property are the guard; run the whole suite after each step.
- **Verbatim text versus later station edits.** A code row that names a target the user then moves still uses the target correctly (by name). A code row that hard-codes coordinates does not follow it. Say so in the row's hover text.
- **Moves inside code rows** (loops, `Offs`, handler moves) are not drawn in 3D and are not reach-checked. The take report names them. Offs rows and loop rows as structured rows are later work.
- **Live sync cost** on large modules is unmeasured. The budget is stated; if it fails, the take stays on the worker and the UI shows "taking...".
- **The north-star comparison** depends on M4-d1b writing the originals in the shape of section 10. If M4-d1b writes loops or parameterized routines, acceptance 3 needs those rows (a much larger package) or a different original. This is plan question Q11.
- **Settled with the M4-d brief:** scenario ids (SC-M5-08/09 for the visual builds), the strict comparison (spans only), the script folder `e2e/northstar/<demo>/build.oscmd`, the program-less start station `bare.ostation`, and no byte-equal log promise. `RunsFrom::Code` stays a user feature for code that does not build into rows; M5-a4 respects it.
- **Live take of half-typed text.** A text that builds but is not what the user means (a PROC being renamed) is taken: the path disappears and returns under the new name, losing station-only data (process tag, edge-path origin). Undo (merged takes) restores it; the take report names removed paths. Measure how often this bites in a manual check before making Live the default.
- **[UNVERIFIED]:**
  - a person using the palette and recipes with the mouse (scripted runs, harness tests and screenshots only);
  - every corpus file building through `build_texts` (not run in this research);
  - the palette's instruction set on RobotWare 7/8 (only rev AC, RW 6, was read; forms are offered for RobotWare 6 targets only);
  - the simulated behaviour of SetDO, ISignalDI and TRAP (M4-a2, M4-b1);
  - the `'='` spelling of the Wait* time-out arguments (Assumptions);
  - whether routine data (`VAR num c := 0;` inside a PROC) is initialised again at every call. The retry recipe's default (module counter plus reset row) does not depend on it; the `scope=local` option does, and its help text says so until the kernel manual's rule is quoted.

## Questions for the user

These are merged into the plan's questions (critic review section 8); the plan ids are given.

1. **(Plan Q11) The north-star originals: may M4-d1b write them in the shape the visual tools produce?** That means paths without parameters, approach points as declared targets rather than `Offs`, the generator's declaration order, confs from OpenStation's reach check, and the handler and interrupt in the recipes' shapes. The M4-d draft already does this, and this brief's retry recipe writes that draft's two handler shapes exactly. Recommendation: yes. North-star.md fixes the behaviour, not the code style, and this keeps acceptance 3 achievable without loop and parameter rows. Blocking for M5-c2 and for M4-d1b's program text.
2. **(Plan Q26) Live sync by default?** Editing the code updates the station half a second after typing stops, and station edits rewrite the code; only a real conflict asks. Manual stays available in Preferences. Recommendation: Live by default. Not blocking (the setting exists either way).
3. **(Plan Q26) "The full M1 corpus of paths":** tick the box on the 7 valid files with motion instructions, or require all 48 valid files? Recommendation: require all 48. The model carries everything verbatim, so the stronger claim costs little, and a failure there is a real loss of code. Not blocking for M5-a. The 41 files without motion add their own risks (Latin-1 names in 42, a `VIEWONLY` system module in 37, three files with no `main`), so expect fixes in the take path before all 48 pass; the 7 motion files stay the gate for the box until the user answers.
4. **(Plan Q11) Acceptance 3 covers which program?** PlasmaCut-01 alone (the plasma-cutting demo on the IRB 4600-40/2.55, whose robot data is on file), or PickAndPlace-01 as well (needs the IRB 1200 of M2-d3)? Recommendation: PlasmaCut-01 closes the box; PickAndPlace-01 joins as SC-M5-09 when the IRB 1200 station exists. Not blocking until M5-c2. PickAndPlace-01's trap body (`IF NOT bExpectPart THEN ... ENDIF`) can only be entered as a typed code row, since M5 has no structured IF rows; if PickAndPlace-01 must count, say whether one typed row is acceptable as "visual" or whether IF rows join M5 (a larger package).
5. **(Plan Q26) Should the station program become text-backed like a backup?** Every station edit would become a text patch: one model for station and backup, and the guarantee by construction. That is a refactor across the app beyond M5. Recommendation: no for M5 (the hybrid above); revisit after M5 if keeping the hybrid lossless proves costly. Not blocking.

## Reconciliation notes

- D31 / C10 / F21: M5-a1 removed as a package; the stripper is M1-a1's public `rapid_core::ast::normalize` (`strip_spans`, `normalized`); section 1 says what M5 needs from it.
- D31 / C11 / F21: M5-b1 rewritten as palette metadata (`target/palette.rs`) on M1-a4's `BuiltinSignature` / `SignatureParam`; the hand table, its `SigParam`/`InstrSig` types and `tools/syntax_blocks.py` are gone; missing rows go through M1-a4's `OVERRIDES`; forms only for RobotWare 6 targets; M5-b1 runs right after M1-a4.
- D19 / C9 / F3: the `.ostation` version is taken at integration (max + 1, 8 in the proposed order), written only when a new field is used; tests for old versions and old bytes.
- D18 / S14 / C26: goldens through `compare_or_bless` in `tests/common/bless.rs`, `OPENSTATION_BLESS=1`, note in the commit message.
- D15 / S17 / C23: every new command declares its `CmdKind` (Read, Setting, Edit) on `api::Spec`.
- D28 / C17: this brief's command names listed as owned (`program.take`, `program.sync wins=`, `rapid.write wins=`, `robot.tool name= tcp= r= mass= cog=`, ...); `path.teach`, `playback.*`, `io.signal.*`, `controller.*`, `sim.expect`, `program.runs` used, not redefined.
- D20 / C25: live sync respects `RunsFrom::Code`; the one log test runs through `program::run_station`.
- D24: palette help notes for VelSet and `SingArea \Wrist` (wording settled by lead note L3, below).
- D6 / C22: stated that M5 adds no network or process site.
- D4 / F12: per-row tool IK uses the kine model built from M2-d3's description; `robot.rs` after M3-b3.
- S12: window halves through `ui::testkit::Headless` (`tests/ui_headless.rs`), screenshots only as fallback.
- F5, F7, F8, F9, F10, F11, F20: section 0 lists the order on shared files; `AppState::sync_mode` named as a `state.rs` change; the debounce stays out of `ui.rs`.
- Waves: numbers come from `packages.tsv`; the brief fixes the order only; dependencies use the other briefs' current ids (ENG-1, M1-a1, M1-a4, M2-a5, M2-a7, M2-d3, M3-b3, M4-a3a, M4-a3b, M4-c3, M4-c5, M4-d1a, M4-d1b, M4-d2, M4-d3).
- Package sizes: M5-a2 split into M5-a2a (model, generator, archive) and M5-a2b (names, clipboard, tree); M5-b2 split into M5-b2a (engine) and M5-b2b (window); each ends compiled and tested; each states whether it builds the app.
- Northstar coordination: start file `bare.ostation`, scripts in `e2e/northstar/<demo>/build.oscmd`, recipe tests read the committed `.mod` files, no byte-equal log promise, M5-a3 updates the north-star builder's take numbers.
- M4-a3a signal list: palette signal fields read the merged `IoModel` / EIO.cfg list.
- N1 / N3: CI section added (three systems, what runs and what stays local); the owner-specific wording in the questions and the remark about the shared build folder were made neutral; questions mapped to plan Q11 and Q26.
- CRLF: carried text stored as LF so goldens agree on all CI systems (new test `crlf_text_is_carried_as_lf`).
- Lead note L4 (signatures): M5-b1 uses only M1-a4's public `BuiltinSignature` (`params: &'static [SignatureParam]`), `SignatureParam`, `SigMode`, `rw6_signature`, `rw6_signatures` and `Target::builtin_signature`; `PaletteItem::form` is `Option<&'static BuiltinSignature>`, `field_kind` takes `(ty, SigMode, dims)`, user PROC forms go through `FormSig::Proc` (no run-time `SignatureParam`, no `SigParam` / `InstrSig` / `Access` type); M5-b1's first step reviews the palette rows with `gen_rw6_signatures.py --tsv`, and missing rows become `OVERRIDES` in that script with a regeneration; no second PDF script.
- Lead note L4 (stripper): M5-a1 does not exist as a package; section 1 quotes M1-a1's exact `strip_spans` / `normalized` doc text; M5-a3 now depends on M1-a1 (M5-c1 already did), and the SC-M5-08 comparison names `rapid_core::ast::normalize::normalized`.
- Lead note L2 (command kinds): every app package comes after ENG-1; section 0 names `CmdKind` and `api::Spec::kind`, gives each new command its `CmdKind::Read|Setting|Edit`, states that new parameters on existing commands keep ENG-1's kind, and the old "set `edits` until the field exists" fallback is removed; M5-a4, M5-b2a, M5-b3 and M5-c2 list the kinds of the commands they add.
- Lead note L3 (VelSet, PathAccLim, SingArea \Wrist): the Assumptions text now says the virtual controller accepts them, records a note in the run log and runs at the defaults (`\Wrist` as `\Off`), never a fatal "not supported" error (M3-c3); the palette help text for those rows says so.
- Lead note L11: nothing to change here (this brief never edited docs/testing.md; goldens use `OPENSTATION_BLESS=1` as before).
- Plan README working rule 6: packages write `docs/plan/notes/<package id>.md` instead of editing roadmap, progress, CHANGELOG, decisions and the user guide; the measurement and screenshot records go to that notes file.
- Package ids of the M4 split: M4-d1 is now M4-d1a (`RunsFrom`, `run_station`, `program.runs`) and M4-d1b (north-star files, `bare.ostation`, `tests/northstar.rs`, `sim.expect`); M4-a3 is now M4-a3a (`IoModel`, signal list, `io.signal.*`) and M4-a3b (`ui/cell.rs` I/O split); dependencies, shared-file order and prose updated to match `northstar.md`, `m4-signals-interrupts.md` and `packages.tsv`.
