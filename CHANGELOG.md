# Changelog

All notable changes to OpenStation are documented here.
Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versioning: SemVer once releases begin.

## [Unreleased]

### Added
- **A sample station inside the program, and a welcome card (M0, release).** The sample station PlasmaCut-01 (an IRB 4600 that cuts four holes in a plate, with its torch signals and its program run as written) ships inside the program: File > Open sample > PlasmaCut-01 (Ctrl+Shift+F1), the welcome card's **Open the sample station**, or the engine command `sample.open`. It opens as a station saved nowhere: the title and the menu bar say "PlasmaCut-01 (sample)" and Save asks where, so nothing is written to your folders until you save. File > Open sample also offers the demo station and the sample cell (`sample.open name=demo|cell`). It asks first when there is unsaved work, as File > Open does; an AI application is always asked first.
  - **A welcome card on the first start:** what OpenStation does, Open the sample station, New station, Open…, up to five recent files, and "Show this at start". Help, Welcome (in the File menu) shows it again; `welcome show=true|false` sets the preference (refused without a window: a script never changes your preferences).
  - After the sample opens, a strip under the ribbon says "Press Run (F5) to simulate the cutting program." and the Run buttons are outlined until the first run ends; then the strip gives the cycle time and what to try next, and the card no longer opens at start.
- **The north-star demos run headless, complete (M4).** PlasmaCut-01's run is pinned: its execution log and its report are golden files (`e2e/northstar/plasmacut-01/golden/run.log`, `golden/report.json`), and `expected.json` holds the nominal cycle time of the first verified run (15.770688 s).
  - Two variants show what the program does when the arc does not answer: `e2e/northstar/plasmacut-01/variants/arc-retry.oscmd` (hole 3's arc answers late once; the error handler strikes again and `RETRY` succeeds) and `arc-fails.oscmd` (hole 3's arc never answers; the run stops with `ERR_WAIT_MAXTIME`). Each is a station file, a script and an expectations file; `openstation-app --script <the script>` from the repository folder runs one and checks it with `sim.expect` (exit code 0 when every expectation holds; for `arc-fails`, that the run stopped with the timeout's error).
  - **The second demo, PickAndPlace-01,** under `e2e/northstar/pickandplace-01/`: the station (an IRB 1200-7/0.7, a bench with a pick nest and a place nest, a photo-eye, the program run as written), the same without program or work objects, the expectations, the script `run.oscmd` and the golden log and report of its run. `openstation-app --script e2e/northstar/pickandplace-01/run.oscmd` runs it headless and checks it: the first wait for the part times out once with `ERR_WAIT_MAXTIME`, the error handler retries, the part comes, the gripper closes, and the photo-eye's interrupt reports one unexpected object while the robot carries the part. Its program's configurations are now those of OpenStation's reach walk on the IRB 1200 (they were placeholders). Everything in both demos is synthetic.
- **Subagents for the assistant (M8).** The assistant can ask read-only helpers to look into something while it goes on: its new tool `agent` (`kind`, `task`) starts a subagent that works on a copy of the station in a context of its own, in Plan mode, with only reading tools (and `simulate` / `reach.check` on its copy), never a file, never another subagent; it answers with a summary that ends "worked on a copy; changed nothing". Several `agent` calls of one turn run at the same time (at most three at once; more wait). Three come with OpenStation: `explore`, `reach-check`, `rapid-draft`; your own are Markdown files in the `agents` folder beside your settings (front matter `name`, `description`, `tools`, `model`, `maxTurns`); one that lists a tool which changes anything is refused, with the reason.
  - In the Assistant panel each subagent is a row of its own: one header line with its kind and task cut with "…" to the panel's width (the whole title on hover), a spinner while it works, its tool calls under the header when opened, its answer drawn as Markdown (a RAPID draft is a code block with Copy and Open in Code tab). The chat's Stop ends its subagents.
  - Every chat, its subagents and its summaries record into one ledger, so a chat's budget covers its subagents; a subagent's requests are lines of its chat's sent-data log.
  - New commands: `ai.agent.list`, `ai.agent.run kind= task= [provider=]` (in the window its row joins the open chat, which waits for it; otherwise it runs at once on a copy and prints the answer).
  - A chat closed while one of its subagents still worked shows that row as not finished ("the chat was closed before it finished") when it is opened again.
- **Hooks (M8).** OpenStation commands of your own that run when something happens: after a station, station file or backup is opened (`station.opened`), after a save (`station.saved`), after a run is kept (`simulation.finished`), before an export (`export.before`) and before an AI client's tool call (`tool.before`). A hook marked `blocks` stops the export or the tool call when one of its commands fails; `program.check strict=true` (new) fails when the program does not build, so `export.before: program.check strict=true` refuses to export a broken program. What a hook ran shows in the Command line as `hook <name>: <command> - <said>`.
  - New commands: `hook.add name= event= run= [when=] [blocks=]`, `hook.list`, `hook.remove`, `hook.enable`, `hook.disable`, `hook.test` (tries a hook on a copy of the station). Never offered to AI clients.
  - Preferences ▸ Automation ▸ Hooks: the hooks (on/off, Test, Edit, Remove) and a form to add one, every change a `hook.*` command.
  - A script, `--exec`, the local API or an AI client without the window whose command fails is still told what the hooks ran (their lines follow the refusal).
- **Models lists, model and effort, cheaper summaries (M8).** The assistant reads each provider's models list: `ai.models provider=<id> refresh=true` (Anthropic page by page, OpenAI and compatible servers, Gemini), off the window's thread, kept with the time it was read in `ai-models.json` beside `ai.json`. `ai.models` lists each model with its context window, output limit, effort levels and whether it reads pictures.
  - The Assistant panel's header has a **Model** picker (from the provider's list, with **Read the list of models**) and an **Effort** control (*default* and the levels the provider reported); a change takes over in the open chat at its next request. `ai.model effort=default` takes the provider's own effort back.
  - Preferences ▸ AI providers: a **Models** section per provider (when the list was read, **Read again**, a model picker, the models, the window chats use), **Summaries by** (a cheaper model for summaries) and the price table with its sources on hover. The AI ribbon tab gains **Models**.
  - `ai.budget summary=provider:model` (or a model of the chat's provider; `none` or empty clears) sends a chat's summaries to a cheaper model; when its provider is gone or over its budget, or the provider refuses the summary model's request, the chat's own model summarizes and the transcript says so. `x:model` with no provider `x` set up is kept as a model of the chat's provider, and `ai.budget`'s answer says so (a misspelt provider shows at once).
- **Station file format version 8 (M5).** A station program can now hold a whole RAPID module: statements carried as written, routine data, ERROR / BACKWARD / UNDO sections, trap routines, a `main` with statements of its own or no `main`, module attributes, the order of the module's declarations and the declarations as the code wrote them, a move's own tool and optional arguments. Version 8 is written only for a station whose program holds one of these; every other station keeps its version and its exact bytes. An older OpenStation refuses a version 8 file with "station format version 8 is not supported by this build" instead of dropping what it holds. Nothing in the window or a command fills these places yet (Code to station by statements comes later); today only a call of a path placed after an instruction (below) leads to version 8.
- **Internal work of round 14 of the completion plan** (nothing a user sees, unless said):
  - `tests/northstar.rs` holds both north-star demos headless with every assertion (golden log and report under `fuzzkit::golden`, final joints, the repeat on one application, in another and in a separate process, the variants, the I/O order of PickAndPlace-01 at 25 to 100 % speed); `samples::{Variant, plasmacut_01_variant, pickandplace_01, pickandplace_01_bare}`; scenario SC-M4-04 and SC-M4-01 complete;
  - `program.rs`: `ProgramRow::new` and the row's `tool`, `extras` (`MoveExtra`), `wobj0`, `comment`; `PathCall::after`; `PathKind`, `Handler`, a path's `kind`, `local`, `locals`, `error`, `backward`, `undo`; `SpeedDef`; `MainDef`, `ModuleDoc`, `LayoutItem`, `DeclKey`, `Remembered`; `Program::in_main`, `main_calls`, `main_calls_of`, `set_in_main`, `make_main_explicit`, `remove_path`, `path_renamed`, `routines`, `routine` (`MAIN_ROUTINE`), `uses_lossless_fields`; `canonical_decl`, `remember`, `carried`; the generator rewritten over them;
  - one event bus inside OpenStation (`events.rs`) that extensions will follow as well; `hooks.rs`; `api::run_hooked`;
  - `assistant::agents` (the shared ledger `SharedLedger`, definitions, the helper runner), `agent::helper_may_run` beside `is_reading`; scenario SC-M8-07 (subagents and hooks);
  - ai-core: `providers::models` (`models_request`, `parse_models`, `Client::models`); `assistant::models`;
  - `samples::{SampleId, SAMPLE_NAMES, open_sample, sample_cell_dir}`; the sample cell is written into a folder of its own and renamed into place; scenario SC-M0-02 (`tests/first_run.rs`);
  - CI requires the headless view's picture on Windows, Linux and macOS (`OPENSTATION_TEST_GPU=1`);
  - controller-comms' test `silent_controller_times_out_message` waits for the failed connect's logout before it reads the mock's log (it failed once on a slow macOS runner; no behaviour changes).
- **The Controller tab drives the virtual controller (M4).** Load, Start, Stop (it goes on from where it stopped), Restart, Step into, Step over, Step out, Next move, PP to Main and a routine list for the program pointer, the operating mode (Auto, Manual, Manual 100 %), the motors, the speed override (a slider and 25, 50, 75, 100 %) and the pace (0.1x to 4x, Max). Every button runs its `controller.*` command, shown in the Command line. The tab shows the controller's own state: running or why it stopped, the program pointer, the motion pointer and the virtual time. The same tab for a station, an opened backup and a station file that links one.
  - **A live run in the 3D view.** Start runs the program against the clock and the robot moves where the controller has it. A run that ends is the last run, listed in the Simulations manager (as "Controller: main"), and the robot stands where it ended. A program still running when another station or backup is opened is stopped.
  - **Watch:** a card shows program data and their values as RAPID text while the program runs; names are typed there or chosen with Watch in the Code tab's right-click menu.
  - **Execution log card:** its length, Copy, Export… and its SHA-256 (shown while the log is still the one hashed). Copy shows the command and its sentence in the Command line, not the log's rows.
  - **The Code tab marks the pointers:** a yellow arrow on the program pointer's line, a small robot on the motion pointer's line; right-click a line and choose "Move the program pointer here". No marks are drawn while the Code tab shows text that is not the loaded program. The menu item is refused, with a sentence, when the text shown differs from the open program; when the text is the open program but not the loaded one, the program is loaded again first.
  - **A station's Run tab has a speed override**, as an opened backup's has: Simulate main (Program ▸ Simulate) runs at it. A run of one path runs at 100 %.
  - **`controller.pp line=`** without `to=` moves the program pointer into the routine that holds the line (`module=` names the module when more than one could).
  - The ribbon's Controller group shows the controller's state and has a Step button; its Stop pauses the run played back when no program runs.
- **A station can run its RAPID code as written (M4).** `program.runs from=code` (back with `from=paths`), or the row **Runs the RAPID code as written** at the top of Program ▸ RAPID: the station then runs its code with everything the paths cannot hold (I/O, waits, error handlers, interrupts, routines that are not paths). Simulate, the `simulate` command, a path's own run, `program.check` and the controller the `controller.*` commands host all take the text from there. One undo step; saved in the station file (format version 7, written only for such a station, so an older OpenStation refuses it instead of running its paths). With a backup open the row is shown on and greyed out: a backup always runs its own code.
  - `simulate log=<file>` writes the run's execution log, `simulate report=<file>` a JSON report (entry, speed, cycle time, final joints in radians and degrees, the I/O trace with each change's source, the log's SHA-256, the error). Both are written also when the program stops with an error; a missing folder is made. `simulate allow_failure=true`: a program that stops with an error does not fail the command ("ran main: the program stopped with … after … s"), so a script goes on.
- **The north-star demo as files, and a check of a run (M4).** `e2e/northstar/plasmacut-01/` holds the PlasmaCut-01 demo: the program `PlasmaCut01.mod`, the station `station.ostation` (and `bare.ostation`, the same without program, tool or work object), the expectations `expected.json` and the script `run.oscmd`; `e2e/northstar/pickandplace-01/PickPlace01.mod` is PickAndPlace-01's program (its station follows). Everything in them is synthetic.
  - **`sim.expect path=<expected.json>`** checks the last run (a station's or an opened backup's) against an expectations file: the build for a RobotWare, the error (none, or one holding a text), the final pose on a target in its written configuration, the complete I/O trace in order with each change's source, the delays of scripted inputs, the cycle time's bounds, texts of the execution log in order, never or exactly n times, cuts lying on CAD hole edges, pierce targets on CAD hole centres bit for bit. It fails with every finding, one per line; without a run it says to simulate first. An AI application is asked before it reads the file.
  - `openstation-app --script e2e/northstar/plasmacut-01/run.oscmd` (from the repository folder) runs PlasmaCut-01 without a window and checks it; exit code 0 when every expectation holds.
- **The I/O tab shows what became of every interrupt (M4).** Its Last run card already listed the trap routines among the signal changes; it now also lists, at their times, the interrupts that waited in the queue (interrupts disabled with IDisable, or a trap routine running) and those dropped because their interrupt slept (ISleep), with a line that counts both. `io.trace` gives the same lines, and its message counts them ("8 signal changes, 2 trap routine runs, 1 interrupt queued and 1 interrupt ignored while asleep in the last run (6.283 s)"). The same for a station and an opened backup.
  - `ISignalDI` and `ISignalDO` count as uses of their signal in the signal table, and a signal of the wrong type for them is reported, for a station's code and a backup's task alike (this worked since the I/O tab came; it is now tested).
- **Long answers of a tool, and a provider that cannot be reached (M8).** A tool's answer longer than 16 000 characters goes to the model cut, ending with a note that names a handle and where to read on ("... cut: 24000 more characters. Call read_more with handle=r1 and from=16000 to read on."); the model reads on with the assistant's new tool `read_more`, and the whole answer is kept with the chat (up to 2 MB a chat, the oldest dropped first). `ai.result id=<chat> handle=r1 path=<file>` writes a kept answer to a file. Chats begun before this version get their answers whole, as before.
  - A provider that cannot be reached is said in words, with its host and what to do: "Cannot reach api.anthropic.com: the name does not resolve. Check the network connection or the proxy; providers on this computer still work." (the panel, the status bar and `ai.provider.test`). When a provider on this computer is set up (Ollama, LM Studio), the panel offers **Ask ollama instead**, which sends the same request there, to the model it names, in the same chat (`ai.fallback use=ollama model=<the model offered>`).
  - `ai.provider.add … timeout=<seconds>`: how long a provider's answer may keep a turn waiting (1 to 3600; 0 or none: 300 s, 600 s for a provider on this computer). `ai.provider.list` shows it.
- **`view` works without the window (M8).** A headless OpenStation (`openstation-app --mcp --headless`, `--serve`, `ai.ask` in a script) draws the 3D view offscreen with the window's own renderer and returns the picture the window returns (1 024 x 640 px, compressed PNG): the 3D scene, without the window's labels and handles. The station's camera does not move. On a computer without a graphics adapter `view` says "No graphics adapter for an offscreen picture on this computer; overview and describe still work."
- **Changes without asking, and what was sent (M8).** The assistant's change card has **Apply**, **Apply all in this chat** and **Skip**, and a check **Always allow <command>** for a change a rule can cover. Apply all applies the change, every change of the assistant waiting, and the rest of the chat's changes without asking until the chat ends (`ai.allow all=true`); files still ask.
  - `ai.allow name=<command>` (or its tool name) lets the assistant make that change without a card in Ask mode; `remove=true` takes it back; `ai.allow` lists the rules. Only changes tried on a copy can be allowed: a command that works with files, acts on the controller or changes a setting is refused with the reason. Preferences ▸ AI providers lists the rules under **Allowed without asking**, each with **Remove**.
  - **The sent-data log:** each request to a provider writes one line beside the chat (`ai-chats/<chat>.sent.jsonl`, at most 5 MB a chat): when, the provider and model, the host, the size in bytes, how many messages and tools, and what the request adds (each message's text cut at 2 000 characters, pictures by their size only); never a key, a header or the address's path or query. `ai.sent` lists it (`path=` writes CSV or the JSON lines); a message's right-click menu has **What was sent in this chat**; Preferences ▸ AI providers ▸ **Sent data** shows the open chat's log (**This chat**) or lists every kept chat that sent something (**Kept chats**).
  - `ai.context` lists how full a chat's context is: the instructions, the tools loaded and found on demand, the station, the messages, the pictures, the attachments, the window, when it is compacted and the provider's last count. The context meter's tip names the station and the attachments beside the messages (its parts add up to the total).
  - `@module:Name` sends that module's RAPID with the question (a backup's module, or the station's program); `@mod` in the input offers the modules. A long module is cut like a long tool answer, with a `read_more` handle; a module that does not exist is said in the message, and the question still goes.
- **Skills for the assistant (M8).** A skill is a folder with a `SKILL.md` (the open Agent Skills format: front matter with `name` and `description`, then instructions). The assistant gets the names and descriptions of the skills switched on, in its new tool `skill`, and loads a skill's instructions when a task fits; a loaded skill stays in the chat (also through a summary, word for word) and is never loaded twice. Five skills come with OpenStation (`openstation-align-program`, `openstation-plate`, `openstation-reach`, `openstation-write-program`, `openstation-backup`); your own go in the `skills` folder beside your settings; other assistants' skills on this computer (`~/.agents/skills`, `~/.claude/skills`) only when you switch them on. Skills in a station's folder are never read. Skill scripts never run, and a skill's `allowed-tools` approves nothing.
  - Preferences ▸ AI ▸ **Skills**: every skill with where it comes from, on or off, what could not be read (in red); New skill, Open folder, Reload, and "Also use skills from other assistants on this computer".
  - In the Assistant panel, type `/` to use a skill yourself (`/openstation-reach Path_10`): its instructions go with your message.
  - New commands: `ai.skill.list`, `ai.skill.show`, `ai.skill.new`, `ai.skill.enable`, `ai.skill.disable`, `ai.skill.reload` (`others=true|false`), `ai.skill.use` (the window), `ai.skill.folder`.
- **Internal work of round 13 of the completion plan** (nothing a user sees, unless said):
  - `openstation_app::io::{InterruptCounts, interrupt_counts}`; the app's golden traces of the virtual controller are held by `fuzzkit::golden` like the virtual controller's own (exactly on the machine that wrote them, closely elsewhere); three new traces with trap routines (`sensor_trap` during a move, `disable_window`, `timer`); scenario SC-M4-03;
  - `program::{RunsFrom, station_source, build_station, RunConfig, run_station, prepare_station_run, station_options, station_entry}`: one entry for every station run; `agent::names_files` asks AI clients about a call that names a file in a file argument;
  - `samples.rs` builds the north-star stations through the engine and `expect.rs` checks a run against an expectations file; `tests/northstar.rs` holds the station files to their builders (exactly, or within 1e-4 mm on mesh coordinates on another system); scenario SC-M4-01's first part;
  - `HostView::{pace, starts}`, `ControllerHandle::{pace, starts}`, `take_ended_run`; the Controller tab's window tests in `tests/controller_services.rs` and `--demo-menu controller`;
  - the station's part of a frame of the 3D view (`render::frame::station_frame`) is one function the window and the offscreen picture share; `--demo-menu viewref` draws the 3D scene alone for the reference picture; CI's Linux test job installs `mesa-vulkan-drivers` and a step prints "picture" or "no adapter" for the offscreen picture on each system;
  - ai-core: `context::Breakdown` gains `station`, `attachments` and `deferred`; `SecretStore::get_fresh` (default `get`; `Cached` asks its store);
  - the assistant's extra tools are answered by one router before the tool layer (`assistant/extras.rs`); the front-matter reader `assistant/frontmatter.rs`; scenario SC-M8-05's skills part (`tests/assistant_extras.rs`);
  - ai-core's curl test no longer waits for ever for a client that a stopped curl never brought (it hung CI's Windows job); `tests/http_local.rs` drops its silent server instead of joining it;
  - CI time limits: the Test step stops after 30 minutes, the job after 75.
- **The controller is there to act on (M4).** New engine commands, the same for a station's program and an opened backup's task, from the Command line, scripts (`--exec`, `--script`), the local API and AI applications (MCP): `controller.load`, `controller.restart`, `controller.start` (also `step=into|over|out|motion`, `cycle=once|forever`), `controller.stop` (`mode=stop|instr|cycle|qstop`), `controller.pp` (to main, to a routine, to a line), `controller.speed`, `controller.motors`, `controller.opmode`, `controller.pace`, `controller.state`, `controller.watch`, `controller.execlog` (also its SHA-256), `controller.execlog.export` and `controller.wait`. A program can be run one step at a time, stopped half way and started again, its program pointer moved, its speed override changed while it runs, its data read as RAPID literals, and what it did read as a log with a virtual time on every line. The Controller tab in the window follows with M4-c6.
  - **A script acts at exact times.** Without a window nothing runs between two commands: `controller.wait until=<seconds>` lets the program run to that virtual time, to the microsecond, and stops it there. The same commands at the same times give the same log, byte for byte.
  - **`simulate speed=<1..100>`** runs a station's or a backup's program at a speed override of its own (station runs took none before).
  - A run through the controller is kept like any other: when it ends it is the last run, and playback, `io.trace`, the Run tabs and a backup's insights read it.
  - **A program that runs in cycles keeps its interrupts from one cycle to the next** (`controller.start cycle=forever`): a connection made once serves every cycle, and interrupts are permitted again at each cycle; the motion settings (AccSet and the like) start anew at each cycle. `controller.wait` without a time is refused for such a program unless a stop at the end of the cycle was asked for (it would never come back), and `controller.pace` takes at most 1000 robot seconds per second (`max` is for faster).
  - **Run insights:** "Slower than their speed data" judges each move by the speed override it was planned with, so moves of a fly-by chain planned before a change of the override are no longer listed as slow for running at the speed they were planned at. The time per routine no longer counts a trap routine's wait twice when it falls inside a move of the routine it interrupted. The insights of a backup run made on the controller name the speed override the run started with.
  - Scenarios SC-M4-20 and SC-M4-21.
- **The assistant finds OpenStation's commands on demand (M8).** A third tool mode, "found on demand" (`ai.model provider=<id> tools=deferred`, or Preferences ▸ AI providers ▸ the provider's **Tools**): new chats with that provider send only `overview`, `find`, `describe`, `view`, `apply`, `preview` and two new tools, `tool_search` and `call_tool`; the model finds every other command by a few words ("put paths onto a frame" finds `align`) and calls it, on Anthropic's own API by its own name, elsewhere through `call_tool`. Far fewer tokens per request, and the tools sent stay the same for the whole chat.
  - A command found this way runs exactly like one called directly: commands hidden from AI clients stay unknown, changes are tried on a copy and follow Plan / Ask / Auto, files always ask.
  - The context meter's tooltip says how many tools are found on demand (they count nothing until found); it counts the tools the requests actually send, so a tool sent in full to a provider without deferred loading counts.
  - A chat on Anthropic's own API whose fallback models include another provider gets found tools as text and runs them through `call_tool`, so a fallback can always take the chat over.
  - The default stays "All" for providers without a choice (the open question about the default).
- **Instructions for each chat (M8).** Each chat can have its own instructions ("answer in millimetres"): **Instructions** in the Assistant panel's header, or `ai.instructions text="…"` (`ai.instructions` alone shows them, `text=""` takes them away). They go with the chat's first message, and a later change goes with the next message as a note; the system prompt never changes, so the provider's prompt cache stays valid. They are kept with the chat, kept word for word through summaries and written into the Markdown export; a line under the header shows them.
  - New documented command names `ai.chat.new` (the same as `ai.new`) and `ai.provider.test` (the same as `ai.test`); the older names still work, `help` lists the documented name first, and the panel and Preferences run the documented names.
- **Pictures with a question, Markdown answers, folded tool rows (M8).** Drop a PNG, JPEG, GIF or WebP file on the window, or use the buttons under the Assistant's input: **3D view** (a picture of the 3D view as you see it), **Paste picture** (the clipboard's picture; Windows) or **Picture…** (choose files). Ctrl+V in the input attaches the clipboard's picture when it holds a picture and no text. Each picture waits as a chip until the next message (a click takes it out); the message then shows "[1 picture]". From the Command line: `ai.ask text="…" images="a.png;b.jpg"`; the panel itself sends `ai.ask … attached=true`. Limits: at most 8000 pixels on a side, 3.75 MB and ten pictures with one message; a pasted picture is first made smaller to at most 1 600 visual tokens, and smaller again when it is still over 3.75 MB. A declined question gives its pictures back with its words.
  - Answers are shown as Markdown: headings, lists, bold, `code`, code blocks with **Copy**, and **Open in Code tab** on a RAPID block. A long answer is laid out once, not on every frame.
  - Each tool call is one line ("+ find  1 match …") until you click it; a second click folds it again.
- **Source mode, its core (M8 stage 6).** Thirteen new engine commands `dev.source.init|status|branch|list|read|search|write|edit|diff|commit|delete|abort-merge|exec`. `dev.source.init root=` sets source mode up for OpenStation's own sources (a git checkout as it is; a folder without git history, such as a transfer archive, copied into a private repository on the branch `official`); `dev.source.branch name=` makes a branch `my/<name>` in a folder of its own (a git worktree); the file tools read, search, write and edit files inside that folder only; `dev.source.diff` shows the branch's change since it started, new files included; `dev.source.commit` commits it (and completes a merge whose conflicts are resolved); `dev.source.delete` removes a branch with its folder, build folder and builds; `dev.source.exec` runs another program in the branch's folder.
  - The built-in assistant is offered these commands only while source mode is set up; MCP clients, extensions and programs using the local API (also the one the window runs, Preferences ▸ Automation) never reach them. Reading commands run in every mode and change nothing (the diff stages into a copy of git's index, so a merge's conflicts stay conflicts); writing, editing, making a branch, committing and aborting a merge follow the mode (Plan proposes, Ask shows the change's lines on a card, Auto applies); `init`, `delete` and `exec` always ask.
  - Nothing in source mode uses the network: git runs only subcommands that work on this computer, with no prompt, and each program start passes the network guard.
  - The approval card of a command that works with files now also shows what the command would change when that says more than the command itself (source mode's change lines); other file commands' cards are as before.
- **Every station load is timed (M2).** `perf.report` lists the last station opened, with its phases: in the window until every mesh is drawn (`read`, `parse`, `meshes`, `build`, `cell` for reopening a linked controller backup, `swap` for putting the station in place, `upload`); without a window (`open` in a script, the local API, MCP headless) until it is built.
  - The performance check (`openstation.cmd perf`, `--perf-check`) then opens three generated stations through the window's Open (the demo station, the demo station linked to the synthetic sample backup, and the demo station with an indexed torus of the size asked for, at most 1 000 000 triangles whatever `--triangles` says; the summary says so when it is capped) and prints one line per station with its load time and its own verdict (under 1 s). `--perf-out` lists them under `"stations"`. A station over 1 s is reported and the exit code stays the glTF run's; a station that could not be written or opened fails the check.
- **Windows: no console window, and OpenStation's own icon.** The optimized program opens no console window when it is started from Explorer, a shortcut or the Start menu. Started from a terminal it still prints there: `--version`, `--script`, `--exec`, `--serve`, `--smoke` and `--perf-check` write to the terminal that started them, and output redirected to a file or a pipe (MCP clients, scripts, CI) arrives as before; in PowerShell, pipe the output (`| Out-Host`) to wait for the program and get its exit code. The debug build keeps its console.
  - OpenStation has its own icon (a robot arm with a target, drawn by the program's own code) in the title bar, the taskbar and Alt+Tab, in place of the UI library's default icon. The icon files for shortcuts and installers (`packaging/icons/`: PNGs from 16 to 512 pixels and `openstation.ico`) are generated by `cargo run -p openstation-app --example make_icons`.
  - Programs OpenStation starts from the window on Windows (a token command for an AI provider, the agent registry's `odr.exe`) no longer flash a console window.
- **Internal work of round 12 of the completion plan** (nothing a user sees, unless said):
  - SC-M2-20's CPU half, `tests/e2e_scenarios.rs::sc_m2_20_a_frame_costs_the_same_for_a_small_and_a_large_part`: two headless windows hold a generated torus each, one with four times the triangles of the other; in every display mode, with the part selected or not and the view turning or still, the test counts what a frame hands over, builds and walks, and checks that the larger part's median frame costs at most 1.6 times the smaller one's, the two measured in turn in the same run; it runs in CI on all three systems. Four small test helpers in `ui::testkit::Headless`. With it the M2 box on a 1M-triangle glTF is ticked: M2 is complete;
  - end-to-end test SC-M8-30 (`tests/system_https.rs`): the assistant through the system's `curl` with its key in a store in memory, against a scripted provider on this computer (a streamed answer, Stop during a stream, a refused key), with one shared fake provider for the app's tests;
  - `virtual_controller::controller::{VirtualController, ProgramBuilder, BuiltProgram, Pace}` implements `controller_api::RobotController`; the machine gained `watch`, `set_run_forever` / `StopMode::Cycle` / `stops_at_cycle_end`, `set_signal` (`IoSource::Forced`), `set_program_stops` (a stop at `Break`), `signals`, `note_action`; its limits on instructions and virtual time count for each run of the program; `ExecMark` gained `speed_override`; `AppAutomation::simulate_with`, `AppAutomation::last_exec_log_text`, `program::{run_options, station_run_options, run_with_options}`, `controller_host`, `vcbuild`; the app depends on `controller-api`;
  - the alias `Mesh::display_edges_shared` is gone (it had no caller left);
  - `tests/windows_imports.rs` reads the program's subsystem (console in a debug build, GUI in an optimized one) and checks that `main.rs` asks for the GUI subsystem in optimized Windows builds only; `windows-sys` gains the feature `Win32_System_Console`;
  - osclip's clipboard round-trip test writes the system clipboard only with `OPENSTATION_TEST_CLIPBOARD=1`, in a step of its own in CI's Windows job;
  - code changed for the clippy of Rust 1.101.0 (one closure for `bool::then`, six closures passed by reference), with no behaviour change.
- **Simulated I/O for a station and for an opened backup (M4).** Every run, in the window and without one, uses the I/O set up with what is open: the signal list (a station's own; a backup's `EIO.cfg` signals with their types and start values, plus signals you add), scripted inputs ("at 2 s set diReady to 1", "0.2 s after doTorch becomes 1 set diArcOk to 1, from the 2nd time on") and the automatic answer to waits. It is saved in the station file's new optional `io` section (no new format version; files without I/O keep their bytes) and goes into station backups.
  - New engine commands `io.signals [problems=true]`, `io.signal.add|edit|delete`, `io.at`, `io.react`, `io.rules`, `io.rule.delete`, `io.answer`, `io.trace` and `io.value`, the same for a station and a backup, from the Command line, scripts, `--exec`, the local API and AI applications. Each change is one undo step on every listed signal and applies from the next run.
  - `io.signals` checks `SetDO`, `PulseDO`, `SetAO`, `SetGO`, `ISignalDI` and `ISignalDO` against the signal types too, not only `Set`, `Reset`, `InvertDO`, `WaitDI` and `WaitDO`; `problems=true` lists only what the next run would refuse.
  - **Simulation ▸ I/O is one tab for a station and an opened backup** (it was a backup-only list of `EIO.cfg` signals): the signal list (type, start value, value at the playback time, where each comes from, what uses it, problems), the scripted inputs, the automatic answer and the last run's I/O trace with its trap routines. Signals are added, given a start value or a type, and deleted from the tab, several at once (ticked analog signals of the station also get **Set limits**, group signals **Set width**); timed inputs and reactions are added with a one-line editor each and deleted together. Every button runs an `io.*` command, one undo step, shown in the Command line. The Controller tab's **I/O** button opens the tab for a station too.
  - The test hook's `SetSignal` sets the value a signal starts with in the next run (it was "unsupported"); its `Signal` probe reads that value for a signal the last run never drove.
  - Verification scene `--demo-menu io` (with `--sample-cell` for a backup).
  - Internal: golden traces of four I/O programs (handshake, timeout and retry, pulses, polled waits) and scenario SC-M4-02.
- **Every station run is checked for collisions, and contacts are shown (M3).** When a station's program has run (Simulate, Simulate path, F5, a typed `simulate`), its collision check starts by itself in the background, fills the Collisions card and writes each collision to the Controller tab's event log ("Collision at 0.760 s: tTool - Wall", near misses with their distance, and a summary line). The status bar keeps the run's sentence unless something was found. `simulate collisions=false` runs without it; the engine's `simulate` (scripts, `--exec`, MCP without a window) checks in the call and adds "1 collision in 50 positions" to its message; an AI application's `simulate` in the open window gets the same answer after the check has run in the background. An opened backup's runs are checked with the Collisions button (`collision.check`), as before.
  - **Contact highlight:** while playback shows a moment of a contact found by the check, both bodies are tinted toward a new red line colour (View ▸ Lines and Preferences ▸ 3D lines: "Collisions", one per colour set; the colour-blind set uses its vermillion), a cross marks the contact and a label names both bodies ("Collision: tTool - Wall"), so the highlight never rests on colour alone.
  - **Live highlight** (`collision.live on=true`, the "Live highlight" tick in the Collisions card, kept with your preferences): while you jog the robot or a run plays, the pose shown is checked in the background and the bodies in contact are tinted and labelled the same way. It writes nothing to the event log.
  - **Collision matrix editor** (Simulation ▸ Collision matrix, or the button in the Collisions card; station and opened backup): a grid of the robot's base, links and tool and every part the check holds; a ticked box is a pair the check looks at, its tooltip says why a pair is not checked (next to each other on the arm, touching at the all-zero pose, or turned off by you); a click on a name turns all of that body's pairs off (on when none is checked); Reset to defaults. Every click is one `collision.matrix` command, one undo step.
  - **Right-click on several selected bodies** (parts, or the robot's links and tool, in the trees): "Collisions: ignore between these" and "Collisions: check between these", one `collision.matrix` step for every pair among them.
  - Known: until package M3-b4c, a robot without a tool is checked with a thin 50 mm stub on its flange in a station too, so every run of the demo station (which has no tool) reports collisions of the stub with the plate that are not there. (No longer so since round 12: see "Changed".)
- **Station backups from the File menu (M7).** File ▸ Back up station…, Restore station backup… and Verify station backup… run `backup.create`, `backup.restore` and `backup.verify`, the same three entries for a station, an opened controller backup and a station opened from its file. Restore asks for the backup, then for a folder: a new or empty folder is restored into at once; over a folder OpenStation restored before it asks Replace / Choose another folder / Cancel; any other folder with content (or a file) only offers Choose another folder / Cancel; a folder that cannot be read says so, with the reason, and offers no Replace either. Unsaved work is asked about before the restored station takes its place; work done while the restore runs is never replaced (the restored station is then left unopened and the status bar says where it is).
- **Crash reports.** When OpenStation stops on an internal error (the window, `--serve` or `--mcp`), it first writes a report `crash-<seconds>-<process>.txt` into the `crashes` folder beside your settings: the message, where it happened, the thread, the version and build, a backtrace and the log's last 100 lines, with keys, tokens, secret arguments and folders left out as in the log. The ten newest are kept. A report stays on this computer and is never sent anywhere. Verification runs, `--script` and `--exec` write none.
  - The next start after such a stop shows a card: "OpenStation stopped because of an error on `<date>` UTC. A report was saved…", with Save diagnostics…, Show the report and OK (the card is not shown again for that report).
  - `crash.list` (`pending=true`: only the stops not seen yet) and `crash.show name=` list and show the reports; both only read, also for AI applications over MCP and from `--exec` / `--script`, which read the reports beside your settings.
  - A background task that stops on an internal error now says in the status bar that a crash report was saved. The diagnostics bundle's crash section names the newest report's time, thread, first line (numbers as `#`) and place, and how many reports stopped OpenStation.
  - `--crash-test` stops the window on purpose on its first frame, to check that a report is written (for support). A stack overflow or running out of memory ends the program without a report.
- **One version line.** `openstation-app --version` now prints the same line as the About window, the diagnostics bundle and crash reports: `openstation 0.0.1 (abc1234)`, the commit the program was built from, or `openstation 0.0.1 (dev)` for an everyday build. The About window shows that line under the name, selectable so it can be copied into a report.
  - New `docs/RELEASING.md`: the version policy (one workspace version, SemVer, tags `v<version>`, first public version 0.1.0), the version line and the release steps. New `scripts/release-check.py` (standard-library Python 3.11+, run with `python -I`): `--no-tag` refuses a `version` key on a path dependency in any `Cargo.toml` and a CHANGELOG without `## [Unreleased]`; `--self-test` checks the script itself. CI's `check` job runs both on Linux.
- **Keys can be kept on macOS and Linux.** `ai_core::secrets::system()` now gives the login Keychain on macOS (through the system's `security` program) and the Secret Service on Linux and the other Unix systems (GNOME Keyring, KWallet; through `secret-tool`); until now it gave a store that kept nothing there. Windows still uses Credential Manager; its behaviour does not change. `ai.key` on macOS and Linux already keeps keys this way; the Preferences page's word for "checking the key store" and the install line for Linux come with REL-c3.
  - No key is ever on a command line: `security` gets it as hex in a command on its standard input, `secret-tool` on its standard input exactly as typed, with no line end added.
  - A key-store program that does not answer in 60 s (a locked key ring whose unlock dialog nobody answers) is stopped: "the key store did not answer in 60 s (is it locked?)". No program is left running, however a run ends. Repeated reads are answered from memory.
  - Known until REL-c3: on macOS and Linux a read that fails starts the program again on every frame while Preferences ▸ AI providers is shown; with a locked key ring each such read can wait up to 60 s, so the window can freeze again and again there. (No longer so since round 12: see "Changed", "Preferences never waits for the key store".)
- **Internal work of round 11 of the completion plan** (nothing a user sees, unless said):
  - `virtual-controller`: the run can be acted on (M4-c4; no command or window reaches it yet, M4-c5 and M4-c6 do): a `Machine` can be stopped where it is (also in the middle of a move or a wait) and started again without any change to what the run does or logs, stopped when the running instruction is done, stepped (into, over, out, to the next move; every move a stop point while stepping), its program pointer moved to main, to a routine or to a cursor position, and its speed override changed while it runs; the program pointer, the motion pointer and the robot's joints are read at any observer time, as a snapshot and as events. A move of the program pointer takes back what will not happen (the rest of the path, queued moves, everything logged, traced or set later than its time; delayed outputs dropped, a running pulse ended), runs the UNDO handlers of the aborted routines (the innermost first), disconnects interrupts, and keeps module data and signals. A program that has ended can be started again on its data; each "program ended" line gives the time of its own run. The execution log's records are in the order of execution, and its module comment says what a reader may rely on about their times. New public items in `virtual_controller::machine` and the field `exec::RunReport::overrides`; nothing public removed or changed;
  - the close hold of the golden files gives the number that ends a `TPWrite: ` log line one unit of its sixth significant digit, and compares a whole number against a number with a point in a printed line as numbers; the test that scans the virtual controller's sources for rounded number formats now fails where it would skip code, reports precisions it cannot read, ignores comments, and accepts only the formats the close hold gives slack to;
  - `scripts\coverage.ps1`: the table no longer lists a test-support file that a module under `src` takes in with `#[path = "../tests/..."]`, so the TOTAL row and the `coverage:` line agree (the number itself was already right); the script's header explains llvm-cov's warning "N functions have mismatched data";
  - SC-M2-20's end-to-end test (`tests/e2e_scenarios.rs::sc_m2_20_generated_gltf_imports_with_caches_and_fast_picks`): the generated torus, indexed and unindexed, imported as the window imports it, with counts, bounds, the cached display edges, and picks through the camera against the brute-force loop; testing.md and quality.md say how the 3D view's timing budgets are checked;
  - the `version = "0.0.1"` keys are gone from every path dependency (12 in `openstation-app`, 4 in `virtual-controller`), so the bump to 0.1.0 cannot break the build;
  - `ai-core`: `secrets.rs` is now the folder `secrets/` (every name callers used stays where it was), with `SecretStore::peek`, `Cached`, `Keychain`, `SecretTool` and one bounded runner for the key-store programs; `ai_core::http::send_following`.
- **Collisions in the engine.** Two new commands, the same on a station and on an opened backup, from the Command line, scripts and `--exec`, the local API and AI applications (MCP):
  - `collision.check` checks the last run (the robot's base, links and tool against each other and every visible part) and lists each pair with its contact time ("0.760 s  tTool - Wall  contact at [...] (until ... s)") and "N collisions in M positions"; `what=pose` checks the robot where it stands; `clearance=`, `tip=` and `bodies=` (only pairs with these bodies: names, `*` patterns, `id:<n>`, the groups `robot`, `links`, `tool`, `parts`, `@sel`, `@all`). A hidden part, a part that moves with the arm and a part without a shape are refused by name, with the reason, never reported as clear.
  - `collision.matrix` lists the pairs that are not checked and why (next to each other on the arm, touching at the all-zero pose, turned off by you); `a= [b=] on=true|false` turns every pair between the bodies named on or off, `reset=true` puts every pair back, `clearance=` sets the station's near-miss distance. Each change is one undo step and is saved with the station.
  - In the window every `collision.check` (the Collisions button, a typed check of the run or of the pose, a local API client's line, an AI application's tool call) runs in the background with progress and Cancel; the Command line shows it and, when it is done, what it found; the client gets its answer then.
  - Station files: a station whose collision pairs or clearance differ from the defaults is saved as format version 6 (a `collision` section). Every other station keeps its version and its exact bytes; files of every earlier version still open. An older OpenStation refuses a version-6 file with "station format version 6 is not supported by this build" instead of dropping the settings.
- **OpenStation keeps a log, and a diagnostics bundle for support.** The window, `--serve` and `--mcp` write one file per run into the settings folder's `logs` folder (`openstation-<date>-<time>-<process>.log`, the ten newest kept, at most 5 MiB each); smoke runs, `--script` / `--exec` and tests keep it in memory. It holds the start (version, build, system, graphics adapter), status-bar lines, every engine command by its outline (argument names only, at detail debug) and every failure (with the call masked and why), background tasks, the start and end of simulations, MCP sessions, assistant requests and how they ended (never their words) and the graphics libraries' warnings. Every line loses keys, secret arguments, bearer tokens and the home, settings and temporary folders, and every path is cut to its file's base name, before it is kept.
  - `diagnostics` shows the bundle, `diagnostics.save path=` (File ▸ Save diagnostics…) writes it as a text file: versions, system, settings, network counts, what is open (counts; names only with `names=true`), crash reports, the log's last lines (the status bar's lines, failed commands' details, routines and task labels only with `names=true`, and then with every number as `#`). It is never sent anywhere. An AI application is always asked before `diagnostics.save`.
  - `log.level level=` and Preferences ▸ Log detail choose how much the log keeps (`OPENSTATION_LOG` for one run); `log.folder` (File ▸ Open the log folder) shows the log folder. There is no Help menu: both entries are in the File menu, beside Keyboard shortcuts and About.
  - A background task's label in the status bar now shows a secret argument masked.
- **Preferences ▸ Developer and the managed Python.** The switch **Python extensions** (`dev.enable on=true|false`, off by default; also in scripts). With it on, the network guard allows Python setup, and the section shows the Python for extensions (where it comes from, uv's and ruff's versions, the pinned versions), **Install Python…** / **Update…**, **Use another Python** and the mode of extension runs (Plan / Ask / Auto, `ext.mode`). Extensions themselves do not run yet.
  - Switching the section on with no Python found offers a card that says what is downloaded (uv 0.14.0 from GitHub, about 16 MB on Windows, checked against its pinned SHA-256; then Python 3.14 and ruff 0.17.8 through uv), and into which folder; nothing is downloaded before **Install**. Install runs in the background with progress and Cancel. Nothing goes on PATH or into the Windows registry; every later call of uv is offline. The real download has not been run yet.
  - `ext.python action=status|install|update|use path= yes=`. Install and Update are refused while the Developer section is off, and need `yes=true` without the window (the window asks with the card). None of these commands is offered to AI applications.
- **macOS and Linux reach AI providers over HTTPS** through the system's own `curl` program (`ai_core::curl::Curl`). Until now every request there failed with "AI providers over HTTPS are not built for this system yet". Windows still uses WinHTTP; its behaviour does not change. On Linux `curl` must be installed; without it a request says "curl was not found: install curl to reach AI providers".
  - Through curl, Stop ends a request within a tenth of a second, also while the provider sends nothing (WinHTTP only notices Stop between pieces of the answer).
  - Nothing secret goes on curl's command line: it is always `curl -q -K -`. The address, the headers and the body go through curl's standard input. A body over 1 MiB goes through a private temporary file, which is removed when the request ends.
- **"Cannot reach the provider" says why.** A name that does not resolve, a server that refuses the connection, no answer in time, a connection that was reset, and a secure connection that failed each get their own sentence and what to do about it ("cannot reach api.example.com: the name does not resolve; check the network connection or the proxy; providers on this computer still work"), the same through WinHTTP and through curl (its exit codes 6, 7, 28 and 60). The message names the provider's host only, never the rest of its address.
  - A name that does not resolve is tried again once instead of four times, so the message comes after one wait of about a second instead of four waits of about fifteen seconds in all.
  - Each provider can have its own time-out (`timeout_s` in `ai.json`); without one, each attempt of a turn waits up to 5 minutes for an answer, and up to 10 minutes for a provider on this computer (whose model may run slowly); a request that times out is tried again up to four times. Older `ai.json` files load unchanged. The command to set it (`ai.provider.add timeout=`) and the panel's offer of a local provider come with M8-2a6.
- **A faster 3D view with large parts, and autosave in the background.** A frame no longer walks the selected part's vertices (the scripted-pointer marks are worked out only while a scripted step still aims at one), exact bounds of a part are remembered until it moves, and a new part reaches the graphics card without a copy of its vertices or an edge list. A part only ever shown shaded never builds its edge buffer; the edges are built the first time a frame draws them.
  - Autosave no longer stops the window: the copy of unsaved work is written in the background (the status bar shows "Autosave" with Cancel while it runs) and always whole (written beside the copy and then renamed). A save, or leaving on purpose, while an autosave is still writing can no longer bring the copy back.
- **Internal work of round 10 of the completion plan** (nothing a user sees, unless said):
  - `ai-core`: two new ready-made providers, "ChatGPT plan (Sign in with ChatGPT)" (`chatgpt`) and "OpenRouter, sign in" (`openrouter-signin`); they are listed in Preferences and in `ai.provider.add`, but signing in to them from the window and the engine comes with M8-3a7. Behind them the sign-in profiles Sign in with ChatGPT, OpenRouter's sign-in that ends with a key, Microsoft Entra ID and any OpenID Connect server (`OAuth::chatgpt`, `OAuth::openrouter`, `OAuth::entra`, `OAuth::oidc`, `OAuth::oidc_fixed`), checked against the mock sign-in server only; chats with a ChatGPT plan go out in the shape OpenAI's guide asks for (none of its 16 left-out fields, the tools in one `openstation` namespace, history calls naming it), and the plan's own errors in a stream say what to do (a usage limit with a link to ChatGPT settings, Usage); an identity token that also names other applications as its audience, or another application as `azp`, is refused (lead note L18);
  - `ai-core`: `HttpRequest.timeout_ms`, `http::Reach`, `HttpError::Unreachable`, `TurnError::Offline`, `Provider.timeout_s`; `http::Unavailable`'s text is now "no HTTPS transport here: this request was not sent"; `tests/winhttp_local.rs` is now `tests/http_local.rs` and runs every test through each transport;
  - the rules by which the virtual controller's golden files are held (exactly on the machine that wrote them, closely elsewhere), the record of that machine and blessing now live in `fuzzkit::golden`, so the app's golden traces can use the same helper; the virtual controller's tests are unchanged;
  - a new test proves that with the assistant, MCP and the local API off (the defaults) a whole session opens no network connection (SC-M8-10, `tests/network_off.rs`); CI's app smoke run on Windows, Linux and macOS now also fails when the window's network report is missing or lists an allowed attempt;
  - `station-model`: `Mesh::display_edges()` returns the mesh's shared, cached edge list instead of a copy; `Mesh::display_edges_if_built()` is new;
  - the app: extension declarations (the PEP 723 inline block and `[tool.openstation]`) are read without running any code, and the environment of an extension with libraries is built offline once per block; the `log` facade (already compiled in through the window libraries) is a direct dependency of `openstation-app`.
- **Station backups (M7).** New engine commands `backup.create path=<file> [controller=true]`, `backup.verify path=<file>` and `backup.restore path=<file> to=<folder> [replace=false] [open=true]`. A station backup (`.osbackup`, the station backup format 1 of the `backup` crate) holds the station (each mesh stored once by its SHA-256), its RAPID code, the linked controller backup (the `.tar` byte for byte, or the folder's files, as it was read; unsaved module edits are in the station) and the run settings (the last run's entry, start joints, speed override and warm start), under a SHA-256 manifest. Verify names the byte or the file at fault. Restore checks everything first, then writes the station file and the controller backup into a folder in one step (complete or not at all), and replaces only a folder OpenStation restored before. With `open=true` the restored station opens and the robot stands at the backed-up start joints; the run settings are listed, so the backed-up run can be started the same way. When the restored station cannot be opened, the message says where it was restored as well as why it did not open.
  - The commands ask in every AI mode (`backup.restore` is marked destructive), refuse a list of files or folders, and run on the window's thread (about 0.8 s to create and 1.6 s to restore and open 100 MB of controller files in the optimized build). The File menu entries, with the work in the background, come with M7-a8; until then the Command line, scripts and AI clients run them.
- **"Use the assistant", and one network guard for everything.** Preferences ▸ AI providers starts with the switch **Use the assistant**, off by default; the Assistant panel offers **Turn the assistant on** while it is off, and `ai.enable on=true|false` switches it (also in scripts, `--script` / `--exec`). Whoever already had a provider set up keeps the assistant on. While it is off nothing is sent to an AI provider: `ai.test`, `ai.ask` and the panel's Send, Compact and Go on answer "The assistant is off (Preferences, AI, Use the assistant)."
  - Every connection, listener and program start of OpenStation passes one network guard first (the assistant's providers and sign-ins, credential commands, the local API and MCP listeners, the `--mcp` bridge, the Robot Web Services client). `net.report` lists every attempt of the session, allowed or refused, with the switches; Preferences ▸ AI providers shows the same list under "Network activity this session"; AI applications may read it (MCP tool `net_report`).
  - New command `api.serve on= port=`, the command behind Preferences ▸ Automation's local API switch and port (never offered to AI applications).
- **Keys and tokens never show where OpenStation writes text.** A call's secret arguments (`key`, `token`, `secret`, `password`, `api_key`, `access_token`, `refresh_token`, `id_token`, `client_secret`) show as `••••` in the Command line, in the output of `--script` / `--exec`, in the `--serve` log and in error messages. Every key, token and cloud credential OpenStation hands out is also scrubbed from the model's text, its thinking, tool arguments and provider errors, from saved and exported chats, the usage ledger, the Command line's lines and everything the program prints.
- **Interrupts and TRAP routines run in the virtual controller.** `CONNECT` gives an interrupt variable a new number, `ISignalDI` / `ISignalDO` order it on a digital signal's edge (`low`, `high` or `edge`, with `\Single` / `\SingleSafe`), `ITimer` on a timer (once or every so many seconds) and `IDelete` erases it. When the interrupt comes, its TRAP routine runs at that very virtual time: before the next statement, or in the middle of a `WaitTime`, a wait on a signal or a move of the robot, after which the program goes on where it was. `INTNO` tells the TRAP which interrupt it answers. Before, a run noted "CONNECT noted, but interrupts never fire" and stopped at `ISignalDI` with "not available".
  - While a TRAP runs, further interrupts wait in a queue (at most 30) and run one after the other when it returns. An error that leaves a TRAP, and any `RAISE` in a TRAP, stops the run ("reached the system error handler"), as on a controller. A TRAP that moves the robot while the robot is still on the path the TRAP interrupted stops the run with an honest "not supported" message; when the robot stands still, a TRAP may move it.
  - **Interrupts can be put to sleep and switched off.** `ISleep` puts one interrupt to sleep: what it generates is thrown away (the log says "interrupt 1 ignored: ISleep (t=...)") until `IWatch` wakes it. A `\SingleSafe` interrupt cannot be put to sleep (`ERR_INOISSAFE`), and `ISleep` / `IWatch` on an interrupt that is not connected and ordered raise `ERR_UNKINO`. `IDisable` holds every interrupt that comes in the queue ("interrupt 1 queued (t=...)"), and `IEnable` lets their TRAP routines run one after the other, first in first out, before the next statement. One interrupt more than the queue's 30 ends the run with "interrupt queue full (30) ...", also while interrupts are disabled. Interrupts still waiting when the program ends are dropped, and the log says how many.
  - The run report lists every TRAP that ran (interrupt number, routine, start and end), and the log has lines "TRAP trEye for interrupt 1 (t=...)", "TRAP trEye returned (t=...)" and "interrupt 1 queued (t=...)".
  - `ISignalAI`, `ISignalAO`, `ISignalGI`, `ISignalGO`, `IError`, `IPers` and `IVarValue` now stop a run with a clear "is not supported yet" message that says which interrupt instructions do run, and an interrupt or I/O instruction on a signal passed as a routine parameter says that this is not supported yet (it used to blame AliasIO).
  - Backup and station programs with interrupt instructions used to stop at the first of them; they now run on, and their TRAPs run when their signals change. A TRAP on an input that no scripted input drives never runs.
- **Internal work of round 9 of the completion plan** (nothing a user sees):
  - for tests: `AiSettings::with_store` gives the assistant's settings a key store of their own, and `OPENSTATION_SECRET_STORE=memory` keeps a child process's keys in memory, so no test touches the real credential store; `OPENSTATION_NET_REPORT=<file>` writes the network guard's record of a run as JSON at every exit (`--serve`: after every request);
  - new crate `netguard` (standard library only); `HttpRequest` carries the purpose of its connection, and a refused request is the new `HttpError::Denied`;
  - the assistant's wire formats can carry deferred tools and the result of a tool search: on Anthropic's own API the deferred tools go with `defer_loading: true` and found tools as `tool_reference` blocks; every other format leaves deferred tools out of the request and names found tools as text. Nothing uses it yet (M8-2a5b turns it on);
  - the MCP server on the loopback address reads requests and writes answers through `codec::http1` (a third named rule set, `Rules::LooseLf`, beside `Strict` and `Loose`); no HTTP/1.1 reader outside `codec` is left;
  - malformed-input tests for the app (`tests/malformed_files.rs`), `mcp` and `ai-core` (`tests/malformed.rs`) on top of `fuzzkit`, which gains a format-free oracle for error texts (`fuzzkit::oracle`);
  - `virtual-controller`: new public type `exec::TrapRun`, new field `exec::RunReport::traps`, new variant `execlog::LogKind::Interrupt` (canonical word `interrupt`); nothing public removed or changed.
- **Collisions: the whole robot, between positions, for stations and backups.** Simulation ▸ Collisions (the ribbon button and the Check card) now checks the robot's base, links and tool against each other and against every visible part, fixture and obstacle, not only a line along the tool. The tool has its drawn volume (up to 5 mm short of the TCP; without a tool a thin 50 mm stub on the flange stands for one). Every interval between two positions of the last run is checked, and each row gives the time the contact begins (between positions, never late), the pair of bodies ("12.340 s  IRB4600_link3 - Fence  contact at [...]"), when it ends, and whether it was already touching at the start. The check runs in the background with a progress bar and Cancel in the status bar; the 3D view stays usable.
  - The button now works in an opened backup too (it was greyed out): the same card in the backup's Run tab, with a note that the station's mounted tool (none: the stub) is checked, not the tooldata each RAPID move names, and that the robot stands where the station places it.
  - There is no engine command for the check yet (`collision.check` comes with M3-b4a): until then it runs from the window only, not from the Command line, scripts or AI clients.
- **STEP assemblies import as one part per placed part.** A STEP file that places several parts now becomes one station part per placed part, each at its assembly placement, named after its CAD product ("SplinePlate", "SplinePlate 2", ...). A name already used in the station gets the next free number, so importing an assembly twice gives "SplinePlate 3", "SplinePlate 4", ... and every command that names a part finds exactly one. A file whose one part is placed away from its own origin is one part named after the file, standing at that placement. Parts of one shape share one mesh. The whole import is one undo step, and the new parts are selected together, so a menu, the Move window or a command acts on all of them. This works the same through File ▸ Import, drag and drop, `--open`, the Command line, `--exec` and the MCP tool layer, with the demo station or with a backup open.
  - `import path=... as=one` keeps the old behaviour: the whole file as one part, with a note that its parts were merged.
  - New command `import.check path=...`: reads a part file without importing it and lists the faces read, the faces left out grouped by reason, the notes, and every placed part of an assembly with its assemblies, position and turn. An AI client always asks the user before it runs.
  - The status line after an assembly import: "Imported <file>: N parts from M shapes (T triangles, C exact circles), each at its assembly placement and selected."
  - New synthetic sample `e2e/samples/spline-assembly.step` (written by the project's own generator).
- **Transfer package in the controller layout.** File ▸ Export transfer package… now writes, for a station and with a controller backup open: the program's modules in `RAPID/TASK1/PROGMOD/` exactly as a controller's files hold them (built clean first, CR LF line ends, ISO 8859-1), a program file `<Module>.pgf`, a new `TRANSFER.txt` (the task, then the modules to load, in order) and `station.ostation`, under the SHA-256 manifest. The folder appears complete or not at all. A real controller loading the modules a package lists is not verified yet.
  - New engine command `export.package path=<folder>` (the menu entry runs it); it asks in every AI mode, and refuses a list of folders.
  - `backup::package::transfer_list` reads a package's list after verifying the package (the controller upload of M6 walks it); `backup::package::transfer_text` writes it. `backup::package::create` now writes the whole package in one step and accepts an empty folder.
- **Amazon Bedrock and Google Cloud (Vertex AI) as AI providers.** Five more ready-made providers: "Claude on Amazon Bedrock (AWS sign-in)", "Claude on Amazon Bedrock, API key", "Amazon Bedrock, any model (Converse)", "Claude on Google Cloud (Vertex AI)" and "Gemini on Google Cloud (Vertex AI)". Not yet tried against a live AWS or Google Cloud account.
  - The assistant's library speaks a fifth wire format, Amazon Bedrock's Converse (every model on Bedrock, answered in the AWS event stream), and sends Claude to Amazon Bedrock through InvokeModel (the Anthropic body, explicit cache breakpoints, betas in the body) and to Google Cloud through `:streamRawPredict`.
  - It signs in to Google Cloud with Application Default Credentials: it reads the file `gcloud auth application-default login` writes (or the one `GOOGLE_APPLICATION_CREDENTIALS` names), exchanges its refresh token for an access token at Google's token endpoint, keeps the token until five minutes before it runs out, and sends the quota project when the file names one. It only reads that file.
  - A cloud's model id (`global.anthropic.claude-opus-5-5`, an inference-profile ARN, `…-v1:0`, `…@date`) gets the same thinking settings and the same price as the model it names.
- **Internal work of round 8 of the completion plan** (nothing a user sees):
  - the app's PNG writer, the transfer-package hashes of `backup`, the Base64 of `mcp` and the Base64 helpers in tests take their primitives from the shared `codec` crate; no file, digest or encoded text changes. `backup::sha256` and `mcp::b64` are door modules over `codec`;
  - `ai-core`: `providers::Route` (`standard`, `bedrock-invoke`, `vertex`; written into `ai.json` only when not `standard`), `providers::base_model`, model ids percent-encoded in Bedrock and Google addresses, the sign-in kind `{"type": "adc"}`; a fallback chain entry that answers as an event stream falls back only before any word was shown (new test);
  - the app's collision check is an adapter over `kine::collide` (one undo step for the collision settings, the report kept with the run it belongs to); the old line check, its 2000-position stride and its 50-hit cap are gone.
- **Simulated I/O in the virtual controller.** A run now starts from a signal list (digital, analog and group inputs and outputs, with start values, analog limits and group widths) and from scripted inputs: "at 1.25 s set diReady to 1", or "0.2 s after doTorch becomes 1 set diArcOk to 1", every time, only the n-th time or from the n-th time on. The I/O tab and the engine commands that edit the list and the scripted inputs come later (M4-a3); until then nothing new can be set up from the window.
  - **More RAPID runs.** Programs may now use `SetDO` (with `\SDelay` and `\Sync`), `PulseDO` (with `\High` and `\PLength`), `SetAO`, `SetGO` (with `\SDelay`), `DInput`, `DOutput`, `AInput`, `AOutput`, `GInput`, `GOutput`, signals read directly in expressions (`IF diPart = 1 THEN`), `ErrWrite` and `Break`; before, a run stopped at them with "not available". This also holds for a station's hook instructions and process templates that use them: they used to stop the simulation and now run. A program that writes an input, or gives an instruction a signal of the wrong kind, stops with a message that names both kinds.
  - **Things happen at their own times, also while the robot moves.** A scripted input, a delayed output and the end of a pulse are applied at their exact virtual time, also in the middle of a move; a `WaitDI` / `WaitDO` ends at the instant of the change it waits for. Programs without any of this run exactly as before (to the last bit of every time and sample, on the machine that wrote the golden files).
  - **The I/O trace says where each change came from:** the program, a delayed output, a pulse, a scripted input with its number, or the automatic answer.
- **Waits can time out, and `WaitUntil` runs.** `WaitDI`, `WaitDO` and `WaitUntil` take `\MaxTime`: when the time runs out, the run raises `ERR_WAIT_MAXTIME` for the routine's error handler (a `RETRY` begins the wait again with a fresh `\MaxTime`), or, with `\TimeFlag`, sets the flag TRUE and goes on, or, with `\ErrorNumber`, puts `ERR_WAIT_MAXTIME` in the variable and goes on. `\TimeOutSignal` (and `\TimeOutGOSignal` with `\TimeOutGOValue`) is set to 0 when the wait begins and to 1 (or the value) when it times out. Conditional arguments (`\MaxTime?maxT`) follow the calling routine's optional parameter.
  - `WaitUntil` looks at its condition at once, then every `\PollRate` (0.1 s by default, at least 0.004 s) and once more at its deadline, so it ends at the first poll instant at or after the change (a `WaitDI` ends at the change itself). An error inside the condition goes to the error handler. Before, a run stopped at `WaitUntil` with "not available".
  - The FlexPendant display options of the waits (`\Visualize`, `\Header`, `\Message`, ...) are noted once in the log and do nothing else; `WaitTime \InPos` and `WaitUntil \InPos` are no longer noted as ignored (the robot already stands still at every wait).
- **Teach and the path order as engine commands.** `path.teach path= kind= name= wobj= speed= zone= tool= step=|before=|after=` (an edit) makes a new target where the robot's TCP is now and adds it to one path as a move, one undo step. On a station the target is expressed in the work frame (or the work object named); with a backup open it is a new robtarget with the robot's configuration, written like the move it goes next to (one edit of the backup, one build). The Teach MoveL / Teach MoveJ buttons, the backup's **Teach where the robot is** and Ctrl+T / Ctrl+Shift+T (their key ids `path.teach_l` / `path.teach_j` are unchanged, so rebound keys keep working) now run it, so the Command line shows what they did and scripts, `--exec` and AI clients can teach too. `path.order paths= up=|down=|to=` (an edit) moves station paths earlier or later in the order `main` calls them, every path named at once, one undo step; the path menu's **Earlier in main** / **Later in main** run it.
- **Internal work of round 7 of the completion plan** (nothing a user sees yet):
  - an OAuth sign-in is a sign-in kind of a provider in `ai-core` (`"auth": {"type": "oauth", ...}` in `ai.json`, no secret in it; the provider list shows it as "OAuth sign-in"). Its tokens are kept in the system's credential store, in parts when they are longer than one entry holds; every chat request gets the access token through the one sign-in step, renewed before it runs out, renewed by one chat and one OpenStation program at a time, and renewed once more when the provider refuses it. A sign-out ends the sign-in on the server where the server offers that, and always forgets the tokens on this computer. Signing in and out from the window comes with M8-3a7. Checked against the mock sign-in server only;
  - CI gains a Windows job, `credential-store`, the only place where a test uses the real Windows Credential Manager (a 6 KB value kept in parts);
  - `ExecOptions::simulated_input_s` is gone; `ExecOptions::io: virtual_controller::io::IoSetup` replaces it (`IoSetup::auto_answer_s` is the old value, A30). New public module `virtual_controller::io` (`SignalKind`, `SignalDef`, `UnknownSignals`, `Occurrence`, `Trigger`, `IoRule`, `IoSetup` with `validate`, `IoSource`, `DEFAULT_GROUP_BITS`); `IoEvent` gains `source` (`simulated` stays and equals `source.is_simulated()`); `inspect::Step::Call` gains `signal`. A wait and the robot finishing a path are blocked states of the routine activation; the clock moves only in the machine's time step;
  - M4-a2b changes no public item (the wait state gains its options and a `WaitUntil` kind, all crate-private);
  - the Paths & targets tree's path, move and target menus take every entry's action and its enabled state from one function per menu (`ui/objmenu.rs`), so the trees, the Browser and the 3D view offer the same entries in the same states;
  - scenario SC-M3-15 "Zoned joint moves fly by" runs through the engine (a synthetic backup and the demo station): a z50 zone between two joint moves is cut without stopping, saves time where the axes set the pace and none where the speed data does (v200), and a zone between a joint move and a linear move runs as a stop point with its note once. No change to the program's behaviour;
  - the virtual controller's golden files compare the times of singularity minima again on every machine (the exception in the close hold is gone); the test that runs every golden program with a queued input compares through the golden-file helper (`golden::compare`), not bit for bit.
- **Fallback models for every AI provider.** Each provider can name up to three models to try, in order, when it still cannot answer after its own retries (overloaded, rate limited, out of credit, unreachable, no such model) or when its model declines a request: another model of the same provider, or a model of another provider you set up. Preferences ▸ AI providers has a **Fallback models** list under each provider (add with the provider combo and the model field, **Move up** / **Move down**, remove with ×). `ai.fallback provider=<id> models=<list>` sets it from the Command line (`models=` empty clears it, no `models=` lists it), and `ai.provider.add … fallbacks=<list>` takes the same list. Out of credit and "cannot be reached" move only to another provider; declines of the categories `reasoning_extraction` and `general_harms` never move on. Presets come with no fallback. Checked against scripted providers only; not yet tried with a live provider.
  - **What the chat does.** A notice says which model could not answer, why, and which one is asked instead (its prompt cache starts cold). After an overload, a rate limit, the network or a missing model, the rest of that request stays on the model that answered and the next message tries the chat's own provider first. After a decline, the fallback gets the conversation without the declined turn (nothing of it runs), and the whole chat stays on the model that answered: the panel's header says, for example, "Answering with gpt-6.2-sol (openai) after a decline" with a **Back to anthropic** button (`ai.fallback reset=true`). The choice is kept with the chat.
  - **Budgets and costs.** A fallback whose provider is over its budget is left out before the request starts, and the chat says so once per request. The budget card and the spending line measure against the provider that serves the next request. The line under an answer says "fallback from claude-opus-5-5: could not answer" (or ": declined"); every attempt is one ledger entry at its own model's price.
  - Removing a provider also removes it from the other providers' fallback lists.
- **Budgets per AI provider.** Besides the limits for all providers together, each provider can have its own limits per chat, day and month, in dollars and in tokens; a provider's own limits count only what that provider spent. Before each request the assistant checks both the total and the limits of the provider that will answer; the one nearer its end decides, and the **Budget reached** card names it ("anthropic today: $1.02 of $1.00", or "today: …" for the total).
  - **Preferences ▸ AI providers ▸ Budget** has a combo to pick whose limits to edit (**All providers** or one provider; a provider with limits of its own shows "(own limits)"), the dollar and token limits of that choice (the token fields are new in the window), and a bar under them for every limit set, showing how much of it is used.
  - **A line under the assistant's input** shows today's spending against the day's limit and what the open chat cost, for example "Today $0.42 of $5.00 · this chat $0.12". When the chat's provider has a day limit of its own, that one is shown ("anthropic today $0.42 of $1.00"). The line turns to the warning colour at 80 % of any limit and to the error colour at 100 %.
  - **`ai.budget`** gains `provider=<id>` (that provider's own limits; an unknown id is refused with a pointer to `ai.provider.list`) and `clear=true` (removes every limit of the scope first). **`ai.usage`** lists each provider's own budget state below the total's. Removing a provider removes its own limits too.
- **Playback of the last run as commands.** New engine commands, the same for a station's run and an opened backup's: `playback.seek t=<s>` or `at=<0..1>` shows the robot at that moment of the run and pauses; `playback.play [rate=]` plays it in the 3D view (in the window only; elsewhere it is refused and points to `playback.seek`); `playback.pause`; `playback.rewind`. Scripts, the local API and AI clients can now look at any moment of a run. They change nothing in the station and are not undo steps.
  - The window's Play/Pause and Rewind (buttons, shortcuts, the Simulations card's Resume), the Run panels' slider and the closest-approach **Go** buttons run through these commands, so the Command line shows them. A slider drag moves the robot live and records one `playback.seek` where it is let go.
  - Without a run, Play/Pause and Rewind now say so in the status bar ("simulate first") instead of doing nothing.
- **Internal work of round 6 of the completion plan** (nothing a user sees yet):
  - the station backup format 1 (`.osbackup`) exists in the backup crate (`backup::osbackup`: `create`, `open`, `open_file`), with a strict tar reader under it (`TarArchive::parse_strict`): one uncompressed tar with `OSBACKUP.txt` first and a SHA-256 manifest last, the same bytes for the same station (no time stamps). Any single changed byte in a station backup is refused with a message that names the region and the byte offset or the file. The format is frozen at version 1, pinned byte for byte by a hand-written fixture. Nothing in the window or the engine uses it yet; the commands `backup.create|verify|restore` come with M7-a5. A new nightly cargo-fuzz target, `osbackup_open`;
  - one restore engine in the backup crate (`backup::restore`): a folder appears complete or stays exactly as it was, at every step, with a journal that undoes or finishes an interrupted restore the next time; a restored package folder carries a marker file, and only a marked folder may be replaced later. Writing a controller backup into a folder uses it now (see Changed); restoring a transfer package uses it in the library, which the window does not offer yet;
  - `ai-core` runs one turn over a chain of models (`Client::turn_chain`, `FallbackReason`, `Event::Fallback`), and a provider in `ai.json` keeps up to three fallback models (`"fallbacks": [{"provider": "openai", "model": "gpt-6.2-sol"}, {"model": "claude-sonnet-5-6"}]`); files without the key load with none. The assistant uses it (above);
  - the sign-in sources that run a program (`credential_process`, the AWS CLI, the Azure CLI) share one way of running it, in `ai-core/src/auth/process.rs`: started directly (never through `cmd /C` or `sh -c`), stdin closed, at most 64 KiB of each output read, stopped and waited for after a minute, when it prints too much or when Stop is pressed, and what it prints never appears in a message. The messages read the same for every source: "`<program>` did not finish within 60 seconds and was stopped", "`<program>` printed more than 64 KiB to its standard output and was stopped", "`<program>` was stopped";
  - the station holds its meshes shared (`Arc`), so undo snapshots, trial copies and background edits no longer copy every vertex; the shared triangle tree answers ray queries (`Bvh::ray_nearest`) exactly as testing every triangle would;
  - the face adjacency the face snaps use is built with one sort into compressed lists instead of a hash map and one list per triangle;
  - new in the code: `station_model::import::{ImportTiming, import_file_timed}`, `Mesh::prewarm`, `Mesh::display_edges_shared`, `Station::mesh_arc`, `AppState::prewarm_in_background`, `hook::Playback`, `ai_core::usage::Budgets`, `ai_core::providers::FallbackTarget`, `backup::safe_path::shown`.
- **Each answer in the Assistant panel shows what it cost.** A small line under every answer gives its tokens, its cost and the model that wrote it, for example "21.4k in, 18.2k cached, 180 out, $0.0928, claude-opus-5-5". An answer that only calls a tool shows the line alone. Hovering it shows the tokens written to the cache, how long the answer took and, when a fallback model took over, each model's attempt. The line is kept with the chat and goes into the Markdown export in italics. It looks the same with a station or a controller backup open.
  - **Rate limits.** OpenAI's and Anthropic's rate-limit headers are read from every answer. Hovering the provider in the panel header shows what is left; `ai.usage` lists each provider's last limits. When the provider answers 429 and its headers show which limit ran out, the notice and the error name it. Gemini documents no such headers, so none are shown for it.
  - **`ai.usage`** gains `days=` (one row per day for the last n days, 7 if not given, at most 400) and `provider=` (only that provider's spending and limits).
  - **Price table:** Claude Opus 5.6 and Claude Sonnet 5.6 added (1M context, 128K output).
- **The station's target RobotWare can be changed after the station was made.** Controller tab ▸ Virtual controller card: the RobotWare field with Apply (Enter applies too). Under its rows the card lists what this build verifies for the version in force (language rules, ABB's instructions and functions, options; ADR-009). One undo step; saved with the station.
  - New engine command `station.robotware version=` (an edit): changes the station's target RobotWare and answers with the verification lines as rows. `station.new` takes an optional `robotware=`.
  - With a controller backup open the card shows the backup's RobotWare (from its index) with the line "From the backup …" and the verification lines for it; it has no field there, and `station.robotware` is refused.
  - RobotWare versions are kept as the manuals write releases (`6.16.3` is stored as `6.16.03`), by New station and by the new command.
  - The RAPID tab drops a Check result made for another RobotWare, so it never says "Builds clean for RobotWare X" for a version it was not checked against.
- **An opened controller backup places its robot where the backup puts the base.** The robot base is read from the backup's `SYSPAR/MOC.cfg` (the `ROBOT` entry's `base_frame_pos_x|y|z` in metres and `base_frame_orient_u0..u3`, u0 the scalar; `base_frame_x|y|z` also read). Every world position (3D view, targets, reach checks, the virtual controller, the TCP trace, the optimizer, edge paths) follows that base. A note in the Backup panel says where the base came from: placed from MOC.cfg with its position and turn, or the world origin because MOC.cfg is missing, defines no robot, sets no base frame (the default) or gives values that cannot be used (the attribute is named). Several robots, a base moved by another unit and base-frame settings OpenStation does not read each get a note too. Read from ABB's manuals; no real MOC.cfg with a moved base has been read yet (assumption A-moc).
- **Two ready-made providers for Microsoft Foundry:** **Azure OpenAI (Microsoft Foundry)** (`azure-openai`, OpenAI Responses at `https://<resource>.openai.azure.com/openai/v1`, key in the `api-key` header) and **Claude in Microsoft Foundry** (`foundry-claude`, Anthropic Messages at `https://<resource>.services.ai.azure.com/anthropic`, key in `x-api-key`). The model is the name of your deployment. They come after the eight existing presets and carry the example resource name `my-resource`, which you replace with `url=`; the `resource=` word and the Preferences fields come later. Not yet tried against a live Azure service.
  - A provider can sign in with the Azure CLI (`{"type": "azure-cli", "resource": "https://ai.azure.com"}` in `ai.json`): OpenStation asks `az account get-access-token` for a token, sends it as `Authorization: Bearer`, keeps it until five minutes before it runs out, and asks again after the provider refuses it (once per turn). The CLI is started directly (never through a shell) and is stopped after 60 seconds, when it prints more than 64 KiB, or when Stop is pressed (the turn then ends as stopped, not as a sign-in error). What it prints never reaches a message or a log.
- **A performance check of the 3D view.** New commands `perf.model` (writes a generated test torus as a `.glb` of about the triangles asked for, indexed or not; works without a window), `perf.orbit` (in the window: turns the 3D view by a scripted drag in each display mode with vsync off and records every frame interval; Esc stops it; everything is put back afterwards) and `perf.report` (what this run measured: the last import's load time and its phases, the last pick, the last orbit).
  - **`openstation.cmd perf` / `./openstation.sh perf`** build the optimized program and run the new `--perf-check` for the indexed and the unindexed 1M-triangle torus: load time, per-mode p50/p95/p99/max frame interval, the empty-scene floor, the graphics adapter and a PASS / FAIL line with an exit code. It needs a real GPU and is not a CI step.
- **Nightly fuzzing covers the part and backup readers** (developer tooling, CI). The cargo-fuzz job runs five libFuzzer targets for station-model (`import_step`, `import_sat`, `import_stl`, `import_obj`, `import_gltf`) and two for backup (`irc5_from_tar`, `cfg_parse`), 60 s each on Linux, from their own workspaces `crates/station-model/fuzz/` and `crates/backup/fuzz/`. The stable-fuzz job also runs `import_fuzz` and `backup_fuzz` for 60 s each on Linux. The targets reuse the malformed-input harness's readers, oracle, seeds and token lists.
- **Internal work of round 5 of the completion plan** (nothing a user sees yet):
  - `ai-core` signs requests with AWS Signature Version 4 (`ai_core::auth::sigv4`, checked against AWS's published test suite), and every provider request now goes through one sign-in step, `ai_core::auth::apply`, on the finished request just before it is sent. A provider set up by hand in the settings file with AWS sign-in (`{"type": "aws", "source": ..., "region": ..., "service": ...}`) is signed with the keys of the environment or a key pair kept in the credential store. When a provider refuses a cached token (401, or 403 from AWS), OpenStation drops it, signs in again and sends the request once more; a key the user keeps or sets is never tried again. Verification runs (`--script`, tests) read no environment variable and no home folder and run no program of the user's for signing in;
  - `ai-core` finds AWS keys the way the AWS tools do: the environment, a profile of the shared `config` and `credentials` files (static keys or a `credential_process` program), the AWS CLI (`aws configure export-credentials`, for roles, `aws login` profiles and anything else the CLI resolves), or a key pair in the credential store; and IAM Identity Center (single sign-on) profiles: the token `aws sso login` left in the AWS cache folder is read, renewed shortly before it runs out (sessions with an `[sso-session]` section; the legacy form is never renewed) and written back so the AWS CLI goes on with it, and the sign-in portal is asked for the role credentials. When that sign-in has run out, OpenStation says to run `aws sso login --profile <name>`; the AWS profile list shows such profiles as `sso-session <name>` or `sso (legacy)`. Credentials a program or the portal gives are kept until five minutes before they run out. A program run for credentials is started without a shell, stopped after a minute and may print at most 64 KiB; what it prints never appears in an error message. No preset, command or Preferences field reaches any of this yet, and no live AWS call has been made;
  - `ai-core` reads the AWS binary event stream (`application/vnd.amazon.eventstream`, the framing Amazon Bedrock streams answers in), and the client picks the framing per provider; no provider uses it yet;
  - the virtual controller runs a program as a machine with an explicit stack, one instruction at a time, as far as an observer's clock allows (`virtual_controller::machine::Machine`, `advance_to_us`, `advance_to_end`); `exec::execute` runs a machine to the end and returns the report it always returned, to the last bit of every trajectory sample (pinned by 99 golden files written by the engine as it was). Logic now waits for the robot: a signal set after a chain of zoned moves is set when the observer reaches the robot's arrival, however the time is cut. New: `exec::execute_shared`; `cargo run --release -p virtual-controller --example exec_timing` times whole runs of the golden programs. The bodies of `TPWrite`, `Stop`, `ResetRetryCount` and `BookErrNo` moved into `rapid_sys.rs`; no message changed;
  - every run of the virtual controller writes an execution log (`RunReport::exec_log`): one record per executed statement and one per line of the report log, each with its virtual time in integer microseconds, its routine and its source range; `ExecLog::canonical_text` prints the same bytes for the same program and options however its time was cut, and `SourceMap` turns byte offsets into module, line and column. `ExecOptions::max_exec_records` (default 1 000 000) caps the statement records. The report log (`RunReport::log`) is unchanged. The engine commands and the window come later;
  - `--perf-log` names three more parts of the 3D view's frame (`vp.marks`, `vp.exact_bounds`, `vp.scene_radius`) and writes every import's load line;
  - new in the code: `station_model::gltf_sample` (the generated torus), `backup::safe_path`, `backup::cfg::robot_base_frames`, `openstation_app::fsutil::write_atomic`, `fuzzkit::libfuzzer`.
- **Zones between joint moves are flown.** A `MoveJ` or `MoveAbsJ` with a zone that is followed by another `MoveJ` or `MoveAbsJ` no longer stops at its point. The robot rounds the corner: it leaves the first move where the TCP enters the zone (`pzone_tcp`, after `\Z`) around the point, and is on the second move where the TCP leaves the zone again. The point itself is not attained. The move's log line ends in ", fly-by", as for linear moves, and the one-time note "fly-by zones on joint moves run as stop points (A18)" is gone.
  - A zone between a joint move and a linear or circular move still runs as a stop point (either order). The log says so once: "note: a zone between a joint move and a linear or circular move runs as a stop point (OpenStation does not blend mixed corners)".
  - What plays a queued joint move: a stop point, a linear or circular move, an instruction with an observable effect (a signal, a wait, `TPWrite` ...), another tool, the 50th queued move, or the end of the program. Assignments, calls into the module and the motion settings (`AccSet` ...) between two zoned joint moves keep the corner; a new `AccSet` holds from the next move, and the corner uses the smaller of the two accelerations.
  - A zone that has nothing to round (the TCP does not move on one of the two moves, for example a move that only turns the tool about its TCP) is run as a stop point, and that move's log line says ", zone run as a stop point".
- **Error handlers catch runtime faults.** A division by zero (`/`, `DIV`, `MOD`), `DIV`/`MOD` on a number that is not an integer, an array index outside the array, an optional parameter that was not passed (read, or written by an assignment), and a function that ends without `RETURN` no longer stop the run: they raise `ERR_DIVZERO`, `ERR_NOTINTVAL`, `ERR_OUTOFBND`, `ERR_NOTPRES` and `ERR_FNCNORET`, and an `ERROR` handler can catch them, read `ERRNO`, `RETRY` or `TRYNEXT`. Without a handler the run ends with, for example, "unhandled error ERR_DIVZERO (division by zero)".
  - **The `ERR_*` names work in programs.** All 182 error constants of the RAPID manual (and the kernel's `ERR_MAXINTVAL`) can be read in expressions and in `ERROR (...)` filters, so `IF ERRNO = ERR_WAIT_MAXTIME THEN` and `ERROR (ERR_DIVZERO)` behave as on a controller. Their numbers are OpenStation's own (1001 and up); a program that prints the number sees OpenStation's number. `high`, `low` and `edge` read as 1, 0 and 2. Data declared as `errnum` or `dionum` without a value (`VAR errnum lastErr;`, also arrays and routine data) reads 0, as a `num` does.
  - **`BookErrNo` and `ResetRetryCount`** are run. `RAISE n` accepts 1 to 90 and numbers booked with `BookErrNo`; any other number raises `ERR_ILLRAISE`.
  - **New log line** for every handled error: "error ERR_DIVZERO handled in main (t=0.000 s)". The message of a handler that reaches its end names the constant ("error ERR_DIVZERO not recovered: ...").
  - **Not yet:** error recovery with long jump; reading `LONG_JMP_ALL_ERR` stops the run with "error recovery with long jump (LONG_JMP_ALL_ERR) is not supported yet". `TRYNEXT` after an error in the condition of an `IF`, `ELSEIF`, `WHILE`, `FOR` or `TEST` statement stops the run with a message that says so (see Fixed).
- **STEP assemblies are put together.** Before, every part of an assembly file was drawn in its own coordinates, piled up at the origin, with a note that placements were not applied. Now OpenStation follows the file's product structure: each part goes where the assembly places it (placements by transformation and by mapped items, sub-assemblies inside assemblies), a part used several times is read once, and each part is read in its own units, so an inch part inside a millimetre assembly comes in at the right size and place. How exact a part's spline faces must be now follows the accuracy stated for that part, not the loosest number anywhere in the file. Until one station part per leaf arrives, the placed parts still come in as one station part, with the note "N parts merged with their assembly placements". Files with one part read exactly as before (checked bit for bit). The import names what it could not place (a part with no placement, a shape kept in another file, a transformation operator, a loop, nesting deeper than 32 levels, more than 100 000 parts and sub-assemblies, shells no part uses, shown as "Unplaced shapes").
- **Internal work of round 4 of the completion plan** (nothing a user sees yet):
  - nightly fuzzing in CI (`.github/workflows/nightly.yml`, every night and by hand): OpenStation's own RAPID fuzzer runs 60 s on Linux and Windows (`stable-fuzz`), and three cargo-fuzz (libFuzzer) targets for the RAPID lexer and parser, `lex`, `parse` and `roundtrip`, run 60 s each on Linux under AddressSanitizer and LeakSanitizer (`fuzz`). The cargo-fuzz targets live in their own workspace, `crates/rapid-core/fuzz/`, and reuse the stable fuzzer's invariants and dictionary;
  - golden trajectory fixtures for the motion planners: eight cases planned with kine's public planners and compared, sample by sample, with committed files in `crates/kine/tests/golden/` (the TCP pose of every sample within 0.01 mm and 0.01°, the sample times within 1e-9 s, the same `confdata` where it is defined). First fixtures, blessed once with `OPENSTATION_BLESS=1` on the planner as it is after the joint fly-by and the near-reversal fix: `movej-sync`, `movej-override-stretched`, `movej-flyby-z50`, `movel-reorient`, `movec-quarter`, `blended-corner-z50`, `blended-line-arc-z20`, `fine-junction`;
  - the planner's property test (`crates/kine/tests/motion_limits.rs`) no longer leaves any region out of its angular-acceleration check, and the two cases that showed the near-reversal defect are regression tests;
  - the core of the new collision check, in `kine::collide`: a scene of the robot's bodies (base, links, tool, each a union of convex pieces) and the station's parts (triangle meshes); a matrix of the pairs that are checked, with the default exclusions (neighbours on the arm, and robot bodies that touch at the all-zero pose) and their reasons; the check of one pose; and the check of a whole run, which finds the time each pair first comes into contact between the run's samples (never late, except for events it marks approximate), the time it leaves, near misses within a clearance, and can be run in chunks on several threads with the same result as in one pass. The window and the commands come later;
  - `controller-comms` can follow a controller and stand behind the controller services trait: a WebSocket client (RFC 6455) for a subscription's events, with the handshake's answer checked and masked server frames refused; the event stream with the state resources and the program pointer in one subscription, signals on request (at most 64), and reading the state twice a second instead when the WebSocket cannot be opened or is lost; `Link`, one connection kept by a worker thread so that no caller waits on the network longer than the time it names, with a keep-alive every 20 quiet seconds and a logout at the end; `Link::stop_now`, a stop that goes out at once on a connection of its own, whatever the worker is doing; and `RwsController`, a real controller as a `controller_api::RobotController`, with OpenStation's own checks before a start (automatic mode, motors on, a speed cap) and with what a real controller does not offer switched off. Nothing is reachable from the window yet, and nothing has been run against a real controller;
  - the mock RWS controller can have any controller that implements the controller services trait standing behind it (`MockOptions::backend`); loads, the program pointer, start and stop, the speed ratio, the motors and signal writes go to that controller, and its state and events come back over the documented RWS documents and WebSocket events, each event carrying the controller's virtual time in an OpenStation-only `os-vtime` span that the client reads into `Event::vtime` and `RwsController` into `ControllerState::virtual_time_s`. A real controller never sends the span;
  - `codec::http1`, one HTTP/1.1 reader (message head, body framing, bodies by length and in chunks, an answer writer for local servers), with two named sets of rules; the Robot Web Services transport, its mock controller, the WebSocket handshake, the sign-in's loopback listener and the mock sign-in server read through it in place of two readers of their own, and every message a user can see is word for word what it was;
  - a test enforces the licence rule on every build: every crate OpenStation is built from, on Windows, Linux and macOS, must carry a licence on the project's list or one the owner accepted, and the fonts compiled into the program are pinned by their SHA-256. The rule and its exceptions are written down in `packaging/licence-policy.txt`;
  - a test checks that the Windows program imports only DLLs that Windows itself ships, whichever build chain made it (`crates/openstation-app/tests/windows_imports.rs`); `.cargo/config.toml` describes the experimental target `x86_64-pc-windows-gnullvm` (no build setting changed: every build still uses `x86_64-pc-windows-msvc`);
  - malformed-input tests for STEP, Part 21, SAT, STL, OBJ, glTF, tar, controller backups (as `.tar` and as a folder), `*.cfg`, `backinfo.txt` and transfer packages (verify, restore), and two time-boxed fuzzers (`import_fuzz`, `backup_fuzz`); fuzzkit gained generators for truncations, hostile numbers and deep nesting;
  - a regression check against two STEP parts exported by commercial CAD systems (public NIST test files), run when the files are present in `e2e/external/`;
  - a test that counts live heap allocations over 200 runs of parse, check and lowering (`crates/rapid-core/tests/parse_no_leak.rs`);
  - new in the code: `kine::motion::{JointLeg, JointChain, plan_joint_chain}`, `virtual_controller::faults::Fault` and the field `ExecOptions::max_retries` (a full struct literal of `ExecOptions` without `..ExecOptions::default()` no longer compiles; the app's one such literal is changed), `station_model::step::assembly`.
- **STEP import reads faces on B-spline surfaces.** Before, each of them was skipped and listed, which on parts with free-form or blended faces left holes in the part. A face is drawn on its exact surface: its edges are the same points its neighbours use, so the part stays closed, and the inside is refined until the triangles are within 0.05 mm of the surface. Rational and non-rational surfaces, written as one record or as a multi-record instance, with listed knots or a default-knot kind, are read.
  - A surface that closes on itself (a tube, a ring) and a surface that runs into a point (the tip of a cone, a three-sided blend) are read from the surface's own data; the file's "closed" flags are not trusted.
  - A face whose boundary does not lie on its surface is left out with the distance ("its boundary lies 1.000 mm off its surface") instead of being bent to fit. How far off still counts as "on" follows the accuracy the file states for itself.
  - Faces on swept or offset surfaces are still left out and listed, and assemblies are still read without the placement of their sub-parts.
- **Closest approaches in both Run tabs.** The section an opened backup's Run tab had (peak speeds, axis 5 nearest 0°, joint-limit margins) is now in the station's Run tab too (Simulation, under Last run), drawn by the same code. Both gained two rows, each with **Go**: how near the wrist centre came to the axis-1 line (the shoulder singularity) and how near the arm came to stretched straight or folded flat (the elbow singularity), in linear and circular moves. Under them, **Moves near a singularity: n of m** lists every MoveL/MoveC whose closest approach is under 2° (wrist), 50 mm (shoulder) or 2° (elbow), with its closest value and Go. The limits are OpenStation's choice.
- **New command `motion.singularities`** (`wrist=` degrees, `shoulder=` mm, `elbow=` degrees; defaults 2, 50, 2): lists the linear and circular moves of the last run, of the station or of the open backup, that came under the limits, one row per move and kind in time order (`t=4.022 s  MoveL pM313B  wrist: axis 5 0.43° from 0° or 180°`), with a summary line ("2 of 4 linear or circular moves came near a singularity in the last run (limits: wrist 2°, shoulder 50 mm, elbow 2°)"). Without a run it says "no simulation has run yet — run simulate first"; for a backup edited since its run it lists the run as it ran and says so. A negative or non-numeric limit is refused naming the argument. AI clients run it at once in every mode (it only reads).
- **Open recent through the engine.** New commands `recent.list` (the files opened or saved last, newest first, numbered), `recent.open n=` (opens the n-th as File ▸ Open recent does: a station or backup replaces what is open, a part file is imported; a file that is gone is taken off the list and named) and `recent.clear`. File ▸ Open recent and its Clear the list now run them, so they show in the Command line. `open`, `save` and `import` run as commands (Command line, scripts, the local API, AI clients) now put their file on top of Open recent, as the window's own Open, Save and Import already did.
  - AI clients are asked before any of the three runs, in every mode: the recent paths can name customers or projects.
- **OpenStation's own RAPID fuzzer** (developer tooling, stable Rust): `cargo run --release -p rapid-core --example rapid_fuzz -- --secs 60` mutates the test corpus (bytes, lines, tokens, statements spliced from the corpus, nesting up to 600 levels) and runs every input through the lexer, parser, checker, formatter, lowering and task merge in worker processes, checking six invariants; a crash is shrunk and saved with a description. `cargo test` runs a fixed-seed in-process version and replays the regressions in `crates/rapid-core/tests/corpus/fuzz/`.
- **New end-to-end scenarios:** SC-M2-15 (Hide, Show only and Show everything through the engine; the 3D right-click menu's Hide and the hover highlight in the window with real pointer events), SC-M2-16 (File ▸ Open recent and the `recent.*` commands), SC-M3-10 (a short stretch near the wrist singularity slows only its own move in a blended chain), SC-M3-11 (a large tool turn starts at the edge of the reorientation zone), SC-M3-12 (`AccSet`, `\T` and `\V` change a backup run, and the settings are back at their defaults in the next run), SC-M3-13 (singularities reported per move, in the run log, in both Run tabs and by `motion.singularities`).
- **Internal work of round 3 of the completion plan** (nothing a user sees yet):
  - new crate `codec` (standard library only): SHA-256, HMAC-SHA-256, SHA-1, MD5, CRC-32, Adler-32, hex and Base64 (standard and URL-safe), pinned by the published test vectors; `ai-core`, `controller-comms` and `mcp` use it in place of their own copies (ADR-016);
  - `controller-comms`: a mock controller, `MockController`, a small Robot Web Services server on 127.0.0.1 that signs clients in with HTTP digest, hands out the session cookies, serves the RobotWare 6 resources the client uses with the manual's example documents (identity, panel, execution, tasks, modules, program pointer, file upload, mastership, remote access in manual mode, signals, event log, joints, base frame, subscriptions with events on a WebSocket, logout), keeps a small state machine and fails on purpose when told to (wrong password, silence, refused upload or load, mastership held, no free session, a dropped WebSocket); it does not run RAPID;
  - `controller-comms`: a typed RWS client for RobotWare 6, `Rws`, for everything OpenStation needs from a controller, one request at a time (identity and version, panel, tasks, modules and pointers, upload and load under mastership with remote access in manual mode, program pointer, start and stop, speed and motors, signals, event log, axes and base frame, subscriptions, logout); every refusal is the controller's own return code, name, description and message, and what OpenStation will not send is refused before any request with a sentence that says why. Nothing has been run against a real controller;
  - `ai-core`: sign-in with a code typed on another device (the OAuth 2.0 device authorization grant, RFC 8628), polling as the server asks, slowing down on `slow_down`, stopping on a refusal, an expired code, any other error or Stop; and the RS256 signature check of an identity token against the keys a sign-in server publishes, with the RSA arithmetic written in the crate (no RSA crate). The mock sign-in server gained the device routes, signs its identity tokens and publishes its key. The buttons and the device-code card come with M8-3a7;
  - one triangle tree (BVH) per mesh in `station-model`, built on first use and cached on the mesh, with a box query and a nearest-first query; and `kine::collide`, the geometry the collision check will be built on (convex shapes, a GJK distance query with upper and lower bounds and nearest points, triangle-mesh parts tested through the mesh's shared tree, a closedness flag and an inside test);
  - a property test for the motion planner (`crates/kine/tests/motion_limits.rs`): random chains of two to five `MoveL` / `MoveC` moves with fly-by zones and stop points, checked sample by sample against the programmed speeds, the axis speed limits, the planning accelerations and where the path starts, ends, stops and flies by. It found that at a fly-by point where the path turns nearly straight back (169° to 179°) the tool's angular acceleration can reach about 1.9 times the planning value (about 1 random path in 2 900); recorded as known open and to be fixed in the planner (M3-c10);
  - a test harness that drives the real window without a window or a GPU (`ui::testkit::Headless`), with real pointer events through the real menus; tests now cover the right-click Hide, the hover highlight, the File ▸ Open recent menu, both Run tabs' Closest approaches, and that a display change reaches the next frame's draw list;
  - three motion scenarios run the M3 motion work through the application headless (SC-M3-10, SC-M3-11, SC-M3-12); no behaviour changed;
  - `RunInsights::closest`, `Simulation::{new, path_stats}`, `PathStats::{shoulder, elbow}` and the module `singularities` in the app.
- **The virtual controller runs the motion-setting instructions.** Until now `AccSet`, `VelSet`, `PathAccLim`, `SingArea`, `ConfJ` and `ConfL` each ended the run with "procedure '...' is not available in the virtual controller yet".
  - `AccSet Acc, Ramp [\FinePointRamp]`: `Acc` scales the acceleration and deceleration of the linear, circular and joint moves after it. Below 20 it is used as 20, as the manual says; above 100 it is used as 100. `Ramp` and `\FinePointRamp` are read, checked and kept, but do not change the run (OpenStation has no jerk limit); the log says so once.
  - `ConfJ \Off`: a `MoveJ` goes to the nearest solution that keeps the arm's current configuration, not to the configuration written in the target. `ConfJ \On` (the default) is as before.
  - `ConfL \On | \Off` is read and kept. It changes nothing: the virtual controller does not supervise the configuration of linear and circular moves.
  - `VelSet`, `PathAccLim`, `SingArea \Wrist` and `SingArea \LockAxis4` are read, checked and kept, the log notes each once, and the run goes on as if they were at their defaults. `SingArea \Off`, `SingArea` without an argument and `PathAccLim FALSE, FALSE` ask for the default and get no note.
  - These six instructions do not break a blend: between two zoned moves the corner stays a fly-by point, and a new `AccSet` applies from the next move.
  - The settings are back at their defaults whenever a run starts.
- **`\V`, `\T` and `\Z` in a move instruction are used.** `\V` replaces the TCP speed of the speed data, `\T` gives the time of the whole move, `\Z` replaces the TCP zone radius of the zone data. Before, each was passed over with the note "motion option \V is ignored (v1)". Other options (`\Conc`, `\ID`, `\TLoad`, `\Inpos` ...) keep that note.
  - A wrong argument ends the run with a message that names it, for example `AccSet \FinePointRamp must be above 0 and at most 100 (percent), got 0`, `PathAccLim AccLim: expected a bool, got a num`, `SingArea has no argument \Elbow (it takes one of \Wrist, \LockAxis4 or \Off)`, `\V must be a TCP speed above 0 mm/s, got -5`, `a move takes \V or \T, not both`.
  - These instructions take effect where RAPID runs as written (a backup's routine, a module in the Code tab). A station's own program is generated from its paths and does not carry them.
- **The run log says which linear and circular moves come near a singularity, and how near.** A `MoveL` or `MoveC` that comes closer than 2° to the wrist singularity (axis 5 at 0°), 50 mm to the shoulder singularity (the wrist centre on the axis-1 line) or 2° to the elbow singularity (the arm stretched straight or folded flat) gets one note per kind right after its own log line, for example `note: MoveL p20: near the wrist singularity (axis 5 at 0.5°) at t=3.412 s`, `note: MoveL p40: near the shoulder singularity (wrist centre 31 mm from axis 1) at t=7.020 s`, `note: MoveL p50: near the elbow singularity (arm nearly stretched, 1.4° from straight) at t=9.100 s`. Joint moves are not reported: interpolating the axes passes a singular posture without trouble. The limits are OpenStation's choice.
- **Every robot of the catalog in the window.** File ▸ New station offers the ABB IRB 1200-7/0.7 and IRB 1200-5/0.9 and the IRB 4600-60/2.05, -45/2.05, -40/2.55 and -20/2.50, each listed with its payload and reach. Each robot is drawn with its own approximate shape, moves within its own axis limits and gets a table it can reach when "Add a table" is ticked.
  - The robot's Properties card and the New station window say that the robot's shape is an approximation drawn from the product specification's dimensions, not ABB CAD.
  - New engine command `robot.models`: one row per robot with its id, name, payload, reach, controller, the product specification its numbers come from, `shape approximate`, and `current` on the robot in use. With a backup open whose robot is none of them, no row is marked current and the message names the backup's robot. `station.new` takes `robot=` (an id or a name from `robot.models`).
  - Station files (`.ostation`) remember the robot. A station with a robot other than the IRB 4600-40/2.55 is saved as format version 5; stations with the IRB 4600-40/2.55 are saved exactly as before (version 3, or 4 with calls). A file naming a robot this build does not carry is refused with a sentence that lists the robots it does carry.
  - Controller backups whose robot line names a catalog robot (for example `IRB 1200-7/0.7`) open with that robot in 3D and simulate with its kinematics. A backup naming another robot still opens and still refuses to simulate; the message now lists every robot OpenStation models.
  - Opening a station whose linked backup has another robot keeps the station's robot and says so.
  - The Controller tab names the robot of the open station or backup; for a backup whose robot OpenStation does not model it shows the backup's own robot line with "(not modelled; the virtual controller cannot run it)" instead of the stand-in's name. A program package (.tar) names the station's robot in its index.
- **Place a target by command.** New `target.snap at=x,y,z`: looks along `dir=` (default straight down) through the point and puts a target on the first visible surface, snapped as the Place tool snaps (`mode=` for this target only, `name=`, `wobj=` on a station). With a backup open it adds the target to a routine as a move (`path=`, `before=`/`after=`), written like the move next to it. One undo step.
- **Snap mode by command.** New `snap.mode mode=vertex|edge|face|circle|free`. The snap bar, the ribbon's snap buttons and the Geometry tab's Snap list now go through it, so a change of snap mode shows in the Command line.
- **Assistant: a declined request.** When a provider declines a request (a safety refusal), nothing the declined answer asked for is run, and the declined answer is never sent back to the provider. The panel shows a notice with the provider's category and the start of what the model had written. If it was the first answer to the request, the words go back into the input box to be rephrased; in the middle of a tool loop the work so far stays.
  - A declined summary no longer replaces the chat's history, and it is not asked for again in every round after it (only after the user's next message or Compact).
  - When the context is full as you send, your message is not summarized away: it follows the summary word for word, so it can still be given back if its answer is declined.
  - OpenAI and Gemini: a turn that ends in a refusal (content filter, a `refusal` part, a blocked finish) counts as declined even when it also holds a tool call; the call is not run.
  - Anthropic: a turn that a server-side fallback model took over partway is kept as Anthropic says to send it back. A tool call from before the handover is not run. The turn is kept under the model that answered. The server-side fallback beta goes with every request whose history holds a handover.
- **New end-to-end scenarios:** SC-M2-13 (display modes per object and globally, and three targets by three snap modes, through the test hook), SC-M2-14 (STL, OBJ and glTF parts imported in millimetres with Z up, with three small sample files written for it in `e2e/samples/`), SC-M2-21 (a station with an IRB 1200 from the catalog), SC-M1-01 (the builtin argument check through the app: in a station `rapid.write` refuses a module whose `MoveL` puts `\ID` before its target, naming the rule and "syntax p. 466", and keeps the program; in an opened backup the text is kept and `program.check` reports the same error until the line is corrected). Two tool calls in one turn are now tested on every wire format (OpenAI Responses, Chat Completions and Gemini besides Anthropic), from the decoder through the assistant and back to the provider.
- **The test hook speaks the M2 vocabulary.** The automation API can set display modes (per object and globally), set the snap mode, place a target where a ray meets a surface, and report how an object is displayed and what is drawn for it.
- **Internal work of round 2 of the completion plan** (nothing a user sees yet):
  - new crate `controller-api` (standard library only): the `RobotController` trait (load a program, program pointer to main / to a routine / to a cursor, start / stop / step, speed override, motors, operating mode, signals, variable watch, state snapshots and events) and the words it speaks in; the virtual controller and the Robot Web Services client will both implement it (ADR-015);
  - new development-only crate `fuzzkit` (standard library only, never in the shipped program): reproducible random numbers, byte and line mutators, a delta-debugging minimiser, guarded runs, a pool of worker processes that reports crashes, aborts and hangs, crash files and the common command line of OpenStation's fuzzers (ADR-014); the RAPID fuzzer (M1-a2b) and the release malformed-input tests (REL-a3) build on it;
  - `ai-core`: the parts every OAuth sign-in shares (`ai_core::oauth`: random bytes from the operating system, the PKCE proof key, one constructor for sign-in requests, reading a token endpoint's answer, the checks on an identity token's claims), form posts, query parsing and whole-answer fetching in `ai_core::http`, and a whole browser sign-in (authorization code with PKCE and a loopback redirect, discovery, `state` and RFC 9207 `iss` checks) with a mock sign-in server, a plain-HTTP transport for this computer and a browser stand-in for tests; `HttpRequest::redacted()` now also hides sign-in codes, tokens and hints in an address and in a form body;
  - `mcp`: the MCP client over Streamable HTTP (`mcp::HttpConn`), for 2026-07-28 and 2025 servers (headers, sessions, event streams, resumption, `x-mcp-header`); the application supplies the HTTP sender;
  - `rapid_core::target::palette`: the metadata the instruction palette will be built from (29 instructions in eight groups plus the statement keywords CONNECT, RETRY, RAISE, RETURN, TRYNEXT and EXIT; a call read into a form and written back in the manual's layout), from the RobotWare 6 signature table or a procedure's own declaration only; for other RobotWare releases ("any RobotWare", RobotWare 7/8, RobotWare 6 after 6.16.04) it lists the names as text rows only;
  - `virtual_controller::motion_settings`, `kine::motion::JointMove::plan_scaled`, singularity distances in `kine::ik` (and the field `IkSolutions::elbow_singular`) and per-move minima in `kine::path` (`SegmentClosest`, `PathPlan::closest`, `path::joints_at`) and `RunReport::closest` (`virtual_controller::exec::MoveClosest`); `PathPlan::passed_wrist_singularity` (and `LinearPlan::passed_wrist_singularity`, which copies it) now means that some segment came within 2° of the wrist singularity;
  - developer tooling: `cargo run --release -p rapid-core --example parse_budget` (median of 30 parses of the generated 5,000-line module against the 100 ms budget; exit 1 over budget, exit 2 for a debug build, which it refuses to judge), `--example bench_gate` (the 20 % regression gate on criterion's comparison; exit 2 on a comparison it cannot judge, never a pass), the CI job `bench` (ubuntu-latest, pull requests and pushes to `main`: benchmarks the base commit and the new commit on the same runner, runs the gate, then the budget check, and writes both result lines into the job summary), and `scripts/coverage.ps1` (local line coverage of one crate on Windows; exit 1 below the minimum, 85 % by default);
  - the whole workspace checked with clippy (warnings denied) for Linux (`x86_64-unknown-linux-gnu`) and macOS on Apple silicon (`aarch64-apple-darwin`) from the Windows development PC: both clean, no code change needed (an early run, before the macOS and Linux transport and key-store code exists).
- **Arguments of ABB's own instructions and functions are checked** (RobotWare 6 targets up to 6.16.04). Each call is held against the parameter list that the RobotWare 6 instructions manual (3HAC050917-001 rev AC) gives in the section's Syntax block:
  - how many required arguments there are, the names of named arguments, optional arguments the builtin does not have, a value given to a switch, and two arguments that exclude each other (`\V` and `\T`);
  - the order: `MoveL \ID:=11, p20, …` is out of order, because `\ID` follows the target;
  - a constant or a computed value where the builtin changes its argument (`Incr 5;`), and a literal or simply typed argument of the wrong type (`Abs("a")`).

  Every such message is an error and ends with the manual page ("syntax p. 466"), so a finding can be looked up; an opened backup with one does not build. Not judged: "any RobotWare", RobotWare 5, 7 and 8, RobotWare 6 releases after 6.16.04, a name the module declares itself, and the 88 builtins whose Syntax block could not be read with confidence (listed with a reason at the top of `crates/rapid-core/src/target/rw6_signatures.rs`). The 500 signatures are one public table in `rapid_core::target`, generated by `crates/rapid-core/tools/gen_rw6_signatures.py`; `manual_examples.py` runs the manual's own examples against it. New corpus files 109 to 116, one slip per rule.
- **Display modes everywhere.**
  - The View tab's ribbon and a new **View** menu in the menu bar list all six choices for how every part is drawn: As set, Shaded, Shaded + edges, Wireframe, Vertices, Bounding box. Before, only three could be chosen.
  - New commands `display.set`, `display.global`, `display.list` and `display.show-only`; `object.show` takes `objects=`. AI clients' display changes are previewed and approved like any other change. Dragging the Opacity slider or the colour picker ends as one `display.set` line in the Command line.
  - `objects=` takes `id:<n>` for exactly one object, whatever it is called (two imported parts can have the same name). `display.list` shows the id of every object whose name is not its alone.
- **More STEP parts read whole: edges on B-spline curves, polylines and surface curves.** Faces bounded by B-spline curves (rational or not, written as one record or as a multi-record instance), polylines, intersection curves and bounded surface curves are read. Before, every face that touched such an edge was skipped, which on some exporters' files meant most of a part that otherwise has only planes and cylinders.
  - A round edge written as a B-spline curve instead of a circle is drawn round but gives no centre to snap to, and the import says so ("8 round edges are B-spline curves; their centres are not snap points").
  - An edge whose two vertices contradict its direction flag on a curve that does not close is skipped with its number ("edge #40 runs against its curve #33") instead of being drawn the wrong way.
  - A face or edge on a multi-record spline that is still not read is named by its kind ("surface RATIONAL_B_SPLINE_SURFACE is not supported"). Faces on B-spline surfaces are still skipped and listed.
- **Reorientation zones.** A zone now has its two sizes, as in RAPID: the TCP zone (`pzone_tcp`) and the reorientation zone (`pzone_ori` in mm, `zone_ori` in degrees). For z50 that is 50 mm, and 75 mm or 7.5°, whichever gives the smaller zone on the move in question; on a circular move the degrees count the turn the tool really makes along the arc. Until now only `pzone_tcp` was read.
  - Through a fly-by point the tool keeps to each move's own reorientation until the TCP enters the reorientation zone, turns smoothly into the next move's orientation inside it, and is on the next move's own reorientation when the TCP leaves the zone.
  - `zonedata` you declare yourself is used with its own `pzone_ori` and `zone_ori`; a `pzone_ori` smaller than `pzone_tcp` is raised to it, as the manual says.
  - A very short move (under 1 mm) that turns the tool a lot between two fly-by points shrinks the TCP zones at its ends, down to a stop point when nothing is left to blend.
  - How the tool turns inside the zone is OpenStation's own model (the manual gives the zone's size, not the turn).
- **Internal work of wave 1 of the completion plan** (nothing a user sees yet):
  - every engine command declares its kind (`Read`, `Edit`, `Setting`, `File`, `Controller`), and the rules for AI clients (file commands always ask, changes are tried on a copy, what counts as reading) follow from it instead of lists of names;
  - `rapid_core::ast::normalize`, the one span stripper, and tests over the whole RAPID corpus: every diagnostic of every stage checked for its span and caret, the invalid files' diagnostics pinned in one reviewed snapshot, the round trip over valid and invalid files;
  - the robot catalog `station_model::robots`: six ABB robots as data (IRB 1200-7/0.7 and -5/0.9; IRB 4600-60/2.05, -45/2.05, -40/2.55 and -20/2.50), each number with its product-specification page; the kinematic model built from an entry; inverse kinematics on axes whose range goes beyond ±180° (the IRB 1200's axis 3); approximate link shells made of convex pieces (the window uses them once M2-d3 lands);
  - an acceptance proptest: inverse kinematics honours the requested configuration on every catalogue robot;
  - the spline math core for STEP (knots, basis functions, rational evaluation, closure, nearest point);
  - `controller-comms`, the first code towards a real controller: the RWS error messages, a reader for RWS answers, form and path spelling, HTTP/1.1 with digest sign-in and cookies, every socket opened in one file behind a check the application hands in; nothing connects from the window yet;
  - `ai-core`: hashes, dates as text and form encoding for the coming sign-ins;
  - `mcp`: the client side of MCP over stdio (find the server's spec generation, list and call its tools, pass its questions to the user, give a call up on time-out or Stop).
- **The repository is public-ready.** Licence texts (`LICENSE-MIT`, `LICENSE-APACHE`), a README that describes the program, and the plan for everything that is left: `docs/completion-plan.md` with a researched brief per area in `docs/plan/`.
- **The built-in assistant (M8 stage 2).** OpenStation's own AI assistant works in the open station with the provider you choose.
  - Providers: Anthropic (key, or the Claude Console sign-in through `ant`), OpenAI, Google Gemini, Ollama and LM Studio on this computer, OpenRouter, or any OpenAI-compatible server. Set them up in Preferences ▸ AI providers, with **Test**.
  - Keys are kept in Windows Credential Manager, never in settings, chats or logs, and show as `••••` in the Command line.
  - The **Assistant panel** (Ctrl+L, the new **AI** ribbon tab):
    - answers stream in, and **Stop** ends them at once;
    - Plan / Ask / Auto, where Ask shows the same change card as AI applications, with the 3D preview;
    - `@name` describes a thing to the assistant; messages can be pinned or left out of summaries;
    - a context meter and **Compact**; automatic summaries between tool rounds keep the pinned notes and the last turns word for word;
    - the chat's cost, and budgets per chat / day / month (warn at 80 %, ask at 100 %);
    - kept chats, which can be opened again and exported.
  - Every action is an engine command too: `ai.ask`, `ai.new`, `ai.stop`, `ai.compact`, `ai.pin`, `ai.mode`, `ai.continue`, `ai.chat.list|open|export|delete`, `ai.provider.add|list|remove|use`, `ai.key`, `ai.model`, `ai.test`, `ai.usage`, `ai.budget`, `ai.prices`. Without a window, `ai.ask` runs a whole exchange.
  - New crate `ai-core`: the four wire formats, HTTPS through Windows' WinHTTP (system proxy, company certificates), retries that honour `Retry-After`, and a dated, editable price table. No new third-party crate.
- **AI applications work in the station (MCP, M8 stage 1).** Claude Code, Claude Desktop, VS Code (GitHub Copilot), Codex, Cursor and other MCP clients connect to OpenStation:
  - by `openstation-app --mcp` (stdio), which works in the open window when it takes MCP, or in a headless OpenStation otherwise;
  - by `POST /mcp` on the local API's port, with its key.

  MCP 2026-07-28 and the 2025 specs (2025-11-25, 2025-06-18, 2025-03-26) are both answered. SC-M8-01.
- **What the applications get.**
  - Every OpenStation command as a tool, with a schema.
  - `view`: a picture of the 3D view.
  - Resources (the station, one thing described, RAPID).
  - Prompts: put a program on a fixture, program a plate, check reach, write a program.
  - A guide to units, frames and moving programs.
- **The user stays in charge.**
  - Every change is tried on a copy first, then applied as the mode allows. In **Ask** (the default) an **AI request** card waits in the 3D view, saying what moves and drawing where things end up. **Plan** only proposes; **Auto** applies.
  - Opening, saving, importing and exports always ask.
  - Misspelt names ("tabel" → Table) and missing values become questions: in the application, or in a card in OpenStation.
- Preferences ▸ **AI applications (MCP)**: on/off, Plan / Ask / Auto, who called lately, and **Add OpenStation to** each application (shows the command or settings entry; writes Claude Desktop's, VS Code's and Codex's settings after a confirming click).
- Commands for describing the station:
  - `overview`: robot, parts with sizes and top faces, work objects, paths, targets, selection.
  - `find`: names like a word, best first.
  - `describe`: a part's faces, face frames and holes; a path's moves; a target's users.
  - `rapid.read` and `rapid.write`.
- **Faces of parts as frames**: `Table.top`, `.bottom`, `.+x`, `.-x`, `.+y`, `.-y`, `.center`, `.largest`, in `align to=`, `place frame=` and `move frame=`.
- `preview command="…"` says what a command would change, without changing anything; `apply id=…` makes it if the station is as it was.
- Preferences ▸ AI applications ▸ **Microsoft Copilot**:
  - GitHub Copilot in VS Code and its CLI (`~/.copilot/mcp-config.json`);
  - GitHub Copilot in Visual Studio (`%USERPROFILE%\.mcp.json`);
  - Windows agents: OpenStation's MCPB manifest, with the answers Windows asks for, registered with `odr.exe mcp add`;
  - Microsoft 365 Copilot and Copilot Studio are not offered: they reach only internet servers.

  Same with `mcp.setup client=github-copilot|visual-studio|windows`.
- `mcp.serve`, `mcp.mode`, `mcp.setup`. New flags: `--mcp`, `--headless`, `--api-file` for `--mcp`, and `--mcp-window` / `--preferences-ai` for verification.
- Pictures of the 3D view sent to AI applications are compressed PNGs (a new deflate writer): about 10× smaller.
- **Rename in place, in every tree** — click a row, then click its name
  again after a moment (or F2): the name becomes a field with all of it
  selected. Enter or a click elsewhere renames, Esc leaves it, **Tab**
  renames and opens the next row of the same kind (Shift+Tab: the one
  before), so a path's moves or a work object's targets are renamed one
  after another; what is wrong with the name shows in red while typing. A
  double-click never starts it. Station paths (also as calls), moves,
  targets, work objects; the Browser's parts, work objects, targets; a
  backup's routines (also as calls), moves, targets, work objects. A move
  is renamed by its target's name (a move instruction has none of its
  own). SC-M7-18.
- **Rename many at once** — the Rename window (F2 with several selected,
  **Rename 3…** in menus and Properties): a template with tokens
  `{name}` `{num}` `{n}` `{n:3}` `{path}` `{wobj}`, a counter (from, by,
  digits), presets, text before and after, find and replace (capitals
  ignored unless asked); **their targets** — the targets the paths' moves
  go to, numbered again in each path (`{path}_{n}` from 10 by 10) — with
  or without the paths themselves (**Rename targets…** in a path's menu,
  **Rename its target(s)…** for moves, **Rename its targets…** for a work
  object); a live preview of every old and new name with what is wrong;
  one undo step, a backup's in one edit and one build (1 200 targets in
  0.12 s optimized, about a second in the debug build); names can swap.
- `rename` takes lists, `*` patterns, `@sel`, moves (`Path:1-3`),
  `path:P` / `wobj:W`, `to=A,B,C`, `template=` `prefix=` `suffix=`
  `find=` `replace=` `case=` `start=` `step=` `digits=`, `targets=`
  `tstart=` `tstep=` `tdigits=` `each=`, and `dry=true` (every old and new
  name, nothing changed).
- **A measuring tool** — D (Geometry ▸ Measure, right-click ▸ Measure):
  distance with its X/Y/Z parts and plane lengths, chain (closed: perimeter
  and area), angle, exact CAD hole from one click on its rim or a circle
  through three points, a point's coordinates, frame to frame (position
  and turn), clearance from the TCP or a target to a part's surface. Read
  in the station's work frame by default, or World, robot base, TCP, any
  work object, target or part (Pick in 3D); along one axis only (X/Y/Z);
  mm, cm, m, in, ft, µm and degrees/radians switched with U and V. Drawn
  live with labelled X/Y/Z legs; kept measurements (Enter) follow what
  they measure, are saved with the station and export to CSV. **Scale by
  measuring**: parts, work objects, targets and paths to a length or by a
  factor along a frame's axes about a fixed point, one undo step (a
  backup's targets in one edit). Commands `measure`, `measure.list`,
  `measure.delete`, `measure.show`, `measure.frame`, `measure.units`,
  `measure.export`, `frame.work`, `scale`. E2E **SC-M7-17**.
- **Clear 3D lines you choose** — every line is now drawn wide and smooth
  with a thin outline (they were one-pixel hairlines); the selected path,
  target or frame is drawn bold over the rest. View ▸ Lines: Thin / Normal /
  Bold / Heavy, colour sets (Standard, Vivid, Colour-blind safe, Print),
  Outline, Behind solids. Preferences ▸ 3D lines: each pen's width and
  what shows behind parts, each line's colour. Command `view.lines`.
- **The station's work frame** — one frame for teaching targets and
  reading measurements (Paths & targets ▸ In frame, Measure ▸ Make work
  frame, `frame.work`), saved with the station.
- **One Rename for every name** — Rename… (F2, Edit ▸ Rename, every
  path/routine/target/work object/part menu, the Properties card) renames
  with every use following: calls, moves, every module of a backup
  (whole words; comments and strings kept). One undo step; command
  `rename`. E2E **SC-M7-16**.
- **Patterns with copies left out** — Repeat path draws the A × B pattern
  from above; a click on a copy leaves it out (crossed) or brings it back,
  Keep all / Invert; only kept copies are previewed and made
  (`path.repeat … skip=`).
- **Mouse modes** — Preferences ▸ Mouse: Standard, Middle button turns
  (SolidWorks style), Ctrl and Ctrl+Shift with the left button, Middle
  button turns with Shift+middle panning, Alt with the mouse buttons;
  turn about the point under the pointer (marked while turning), zoom
  toward the pointer, wheel direction (`settings.navigation`).
- **Commands take lists** — `path.call to=A,B,C`, `path.add
  target=p1,p2,p3` (`before=` / `after=` / `step=`), new `steps.move`
  and `moves.move` (move or `copy=yes`), `copy paths=A,B` of a backup.
- **Stop really stops a simulation** — the virtual controller takes a
  stop flag and reports its virtual time: Simulations ▸ Stop / Stop all
  end a backup's computation at its next instruction, each row shows the
  robot time reached; the station's Simulate runs in the background with
  that time and Cancel. E2E **SC-M7-15**.
- **The OpenStation API for other programs on this computer** — Edit ▸
  Preferences ▸ Automation (off by default; 127.0.0.1, port 47815, a key
  in `api.txt` beside the settings): Python or any program sends the
  Command line's commands to the open window and gets JSON answers.
  **Copy a Python example**; `scripts/openstation_client.py`;
  `openstation-app --serve` without a window.
- **The transfer archive** — after every successful build (and
  `openstation.cmd pack`) `dist/OpenStation-transfer.zip` holds the
  sources, launchers, docs, scripts and the ready Windows program, with
  `TRANSFER.md` saying how to run it on Windows, Linux or macOS
  (`openstation.sh` writes a `.tar.gz`); `--offline-sources` adds every
  Rust library for computers without internet.
- **The Windows program needs nothing installed** — the C runtime is
  linked in (`.cargo/config.toml`), so `openstation-app.exe` runs on any
  64-bit Windows 10/11 PC.
- **Delete asks what goes with it** — a path main or other paths call:
  remove its calls, delete the path, delete its own targets (each a
  tick; shared targets stay); targets that moves use: with those moves,
  or only the unused ones. One undo step; a backup's in one edit.
  Commands `path.delete … calls= targets=`, `path.uncall`,
  `target.delete … moves=`. E2E **SC-M7-14**.
- **What uses what** — a path's menu: Select its targets; a target's:
  Select paths using it, Select moves using it (`select targets=path:…`,
  `select paths=using:…`, `select moves=using:…`).
- **The Paste window** — parts, targets, paths with their targets, moves,
  a backup's targets or routine: new or shared targets; where it was,
  from one frame onto another (copy from one plate, paste onto the
  next; new targets go into the work object), or moved by an offset in a
  frame. Ctrl+V, Enter. Commands `copy`, `paste`. Several selected
  paths, backup targets and routines can be copied now.
- **Program a plate: Align the targets** (optional) — tool X as the
  template, along the path, a world direction, toward or away from the
  robot; turns about the tool's Y, X and Z; before the reach check, one
  undo step. Command `plate.program` (part, face, template, alignment).
- **`--perf-log file`** — every frame's parts timed; slow frames written.

- **The OpenStation API** — every change to a station or an opened
  backup as a command with a text form (`moves.set moves=Seam_1:2-5
  speed=v500`, `target.spin targets=@sel deg=90`, `path.repeat …`,
  `align …`, `list`, `get`, `help`; ~50 commands, names with wildcards,
  `@sel`, `path:…`, `wobj:…`; arithmetic in values; one undo step each).
  The **Command line** panel (Ctrl+`, View ▸ Commands) shows what the
  windows ran and runs what you type (Tab completes, `run path=…` runs a
  file); **`--script file.oscmd`** and **`--exec "…"`** run commands
  without a window; Rust uses `openstation_app::api::run`. E2E
  **SC-M7-13**.
- **One right-click menu per kind of thing** — path, move, target, work
  object, part, module — the same in the station's tree, a backup's tree,
  the Browser and 3D, acting on every selected thing of its kind.
- **Work in the background with a progress bar and Cancel** — edits of a
  backup's many targets or moves, Repeat, Duplicate, opening a backup,
  importing a part; the window stays usable.
- **Repeat path (nest / multiply) for a backup's routines**, with
  see-through copies in 3D before creating them (station paths too).
- **Duplicate path asks** — to new targets (copies at the same places) or
  to the same targets (shared); station and backup.
- **Batch properties of several targets** — Flip Z, Spin, Along tool Z,
  and one configuration for all of a backup's targets ("(mixed)" shown).
- **Arithmetic in every number field** — `100+25`, `(400-12)/2`,
  `sqrt(2)*50`, `90°`, trigonometry in degrees.
- **Select like a file list in every tree** — Shift+click selects a range
  of rows (moves, targets, paths, a backup's routines, moves and targets),
  Ctrl+click adds or removes one, Ctrl+Shift+click adds a range; the 3D
  view highlights them and Properties works on all of them. E2E
  **SC-M7-12**.
- **Properties of everything selected** — speed, zone and MoveJ/MoveL of
  every selected move (and every move of the selected paths or routines)
  at once, "(mixed)" where they differ; paths: called from main, reverse
  each, simulate, delete. Station and backup alike, one undo step.
- **The Move window** (Ctrl+M; Home ▸ Freehand, Geometry ▸ Move…, Edit,
  right-click menus, Properties) — one window for typed offsets in any
  frame, the pose in that frame, nudge and turn steps, tool-axis flip /
  turn / standoff, and Align to a frame (now its second tab, able to move
  "the selection"). It follows the selection and shows see-through copies
  of where things go before anything moves: for typed values, a typed
  pose, and the button under the pointer.
- **See-through robot for configurations** — point at a configuration in
  a backup target's chooser, an Auto-configure row, or a reach check's
  Give … button: the robot is drawn standing that way before you show or
  write it.
- **Plate preview** — while Program a plate waits for its click, the face
  under the pointer shows its outline and numbered holes, how many and how
  thick.
- **Simulations manager** (Simulation tab, station and backup) — the run
  playing (play, pause, stop), earlier runs to play again, up to three
  backup runs computed at once each with Stop, and Pause all / Resume /
  Stop all.
- **Trace setting** (Simulations card, Edit ▸ Preferences) — the tool's
  trace Stays, Fades after N seconds, or stays Until cleared; Clear trace.
- **Program a plate with one click** (`process.rs`, `ui/process.rs`; Home ▸
  **Plate**, Ctrl+Shift+K, a part's right-click **Program this plate**) —
  choose a process template, click the plate's face: OpenStation finds the
  outline and every hole on that face, measures the thickness and makes the
  whole program — holes first, each loop started nearest where the last
  ended, leads on the scrap side, outline clockwise / holes
  counter-clockwise, speed and zone per section, the cut speed from the
  template's thickness table (a custom `speeddata` when it is not a
  predefined one), the template's I/O at its hook points, configurations
  pinned from the reach check. The click stays armed: the next plate is
  the next click. With a controller backup open it becomes a routine of
  the backup. E2E **SC-M2-12**.
- **Process templates** — a library (`processes.json` beside the
  settings) of templates: speed and zone for Approach, Lead-in, Process,
  Lead-out, Depart; leads, overlap, approach/depart; directions; holes
  first; I/O and instructions at the hook points; cut speed by thickness.
  New / Duplicate / Delete / Save; **Apply to its paths** gives every path
  made with a template its changed speeds (one undo step). Paths remember
  their template (`.ostation` 4 key `process`). The shipped plasma example's
  numbers are placeholders (assumption A40).
- **Speed for this section** — right-click a move in the Paths & targets
  tree: every move between the instructions or calls around it (I/O,
  waits, calls) takes the speed; the rest of the path keeps its own. The
  same menu sets one move's type, speed and zone.
- **Offset targets in a chosen frame** (`ui/offset.rs`, `align.rs`) — the
  Properties card of a target (station or backup, one or many) shows its
  pose **relative to** the frame you choose — its work object, the world,
  its own axes, another target, a work object or a part — and offsets it by
  typed X/Y/Z mm and Rx/Ry/Rz ° in that frame (Apply, Opposite, Clear, step
  buttons), one undo step.
- **Orthographic view** — View ▸ Orthographic (key 5, the 3D right-click
  Views menu): parallel projection with the same scale at the target, so
  switching does not jump; clicks pick through parallel rays (tested).
- **Multi-edge single path with per-edge settings & module instruction hooks**
  (`edgepath.rs`, `program.rs`, `archive.rs`, `ui/edges.rs`) — select
  multiple straight or circular edges (or face loops) in the **Edges** tool
  and generate **one combined path** (station `ProgramPath` or backup
  `PROC`). Each picked edge appears in an ordered **Picked edges** list
  (`#1`, `#2`, … with sequence pills in 3D, reorder Up/Down, Delete, and
  **Apply to all**) and keeps its own **Lead-in**, **Lead-out**,
  **Overlap**, **Approach**, **Depart**, **Direction**, **Orientation**,
  **Approximation**, **Offsets**, and **Speeds/Zones**. Each edge also has a
  **Module instructions & calls** editor allowing procedure calls picked from
  any module in the backup (or station paths) or custom RAPID statements to
  be injected at 7 exact hook points: **Before approach**, **After
  approach**, **Before lead-in**, **After lead-in**, **Before lead-out**,
  **After lead-out**, and **After depart** (`PathInstruction` persisted in
  `.ostation` v4 and built cleanly by the M1 toolchain). E2E **SC-M2-11**.
- **Polished icon-driven left tree view** (`ui/tree.rs`, `ui/work.rs`,
  `ui/cell.rs`, `ui/browser.rs`) — full-width 22 px rows with crisp painted
  vector icons (`Program`, `Path`, `Call`, `J`/`L`/`C` motion pills, amber
  instruction chevron, RGB 3-axis WorkObject triad, reach-tinted Target
  crosshairs, `Module`, `Robot`, `Part`), subtle vertical hierarchy guide
  lines, right-aligned count / length / speed-zone badges, compact backup
  status card, and drag help moved into a `?` tooltip button. E2E
  **SC-M2-11**.
- **Dockable workbench sections with independent OS windows & fixed-width
  panes** (`ui/dock.rs`, `ui.rs`, `ui/ribbon.rs`) — fixed the bug where the
  left pane drifted/moved on its own when resizing the main window by
  storing explicit user-dragged dock sizes (`left_width`, `right_width`,
  `bottom_height`) with custom splitters that never mutate on window resize.
  Every workbench section (**Paths & targets**, **Station**, **Properties**,
  **Geometry**, **Program**, **Simulation**, **Robot**, **Controller**) can
  now be docked to **Left**, **Right**, or **Bottom**, or **undocked into
  its own independent native OS window** (with one-click re-dock buttons and
  **View ▸ Panels ▸ Reset layout**). E2E **SC-M2-11**.
- **Hierarchical collapsible Paths & targets tree** (`ui/tree.rs`, `ui/work.rs`,
  `ui/cell.rs`, `ui/browser.rs`, `program_ops.rs`) — rebuilt the Paths &
  targets and Station browsers so paths, called sub-paths/routines, and work
  objects nest cleanly under their parent containers (`main (Program)` →
  called paths → nested `PathCall` children → moves, plus `Other paths` in
  station mode; `Call tree` nesting called routines recursively under their
  parent procedure or `By module` view in backup mode; collapsible work
  objects under `Targets` in both modes). Empty paths, empty routines, empty
  work objects, and empty sections **omit the disclosure triangle** while
  keeping aligned columns. Every tree now has a live **search filter** and
  **Expand all (`+`) / Collapse all (`−`)** toolbar buttons, and path/routine
  headers display **path length badges** (`mm` / `m`). E2E **SC-M2-10**.
- **OLP target orientation, standoff & bulk editing tools** (`program_ops.rs`,
  `imported.rs`, `imported/pathedit.rs`, `ui/browser.rs`, `ui/selectview.rs`) —
  - Single-target and multi-target **Flip Z (180°)**, **Spin around local
    tool Z** (`-90°`, `-15°`, `+15°`, `+90°`, or custom angle), and **Local
    tool-Z standoff shift** (mm, along each target's own Z axis) for both
    station and backup targets in one undo step.
  - **Orient along path** in the Path right-click menu: aligns each target's
    local `+X` along the path travel tangent while preserving its tool `+Z`
    normal (one undo step).
  - **Create path from selected targets** in the multi-selection Properties
    panel, with an optional **Sort by nearest neighbor** greedy ordering.
  - **Bulk move editing** (set speed, zone, and `MoveJ` / `MoveL` across
    multi-selected station or backup moves in one undo step) and **bulk 3D
    shape display mode** on multi-selected shapes. E2E **SC-M2-10**.
- **View ribbon Overlays, Reach envelope & Follow robot** (`ui/ribbon.rs`,
  `ui.rs`, `ui/work.rs`, `ui/cell.rs`) — added an **Overlays** group to the
  **View** ribbon tab with toggles for **Targets**, **Paths**, **Work
  objects**, **Grid**, **Reach envelope** (wireframe sphere at the robot's
  verified shoulder height `d1` and maximum wrist reach from `kine::model`),
  and **Follow robot** (automatically IK-moves the robot to any target or
  move clicked in the browser or 3D view). E2E **SC-M2-10**.
- **3D drag-box (marquee) selection & selection modes** — drag a rectangle
  over the 3D view with **Box select (`B`)** or **Ctrl+left-drag** in the
  Select tool to select multiple targets, path moves, or 3D shapes at once
  (left-to-right selects items enclosed in the box; right-to-left selects
  items crossing it; **Shift** adds, **Alt** removes; **Ctrl+click**
  toggles individual items in 3D or the Station browser). A floating
  **Selection bar** at the top of the 3D view (and **Edit ▸ Select:** /
  status-bar chip / **`M`**) sets the **Selection mode** (**All**, **3D
  shapes**, **Targets**, **Paths**) so clicking, hovering and box-selecting
  only pick that kind of entity; station program path moves are now
  clickable and box-selectable in 3D too. Selected items highlight together
  in 3D and the Browser, and the Properties panel shows a multi-selection
  view with bulk **Move by offset** (one undo step), **Fit selected**,
  **Copy**, **Hide**, and **Delete**. E2E **SC-M2-09**.
- **Station file (`.ostation`) separated from robot program / backup
  (`.tar`)** — **File ▸ Save station (`Ctrl+S`)**, **Save station as…
  (`Ctrl+Shift+S`)**, the quick-access Save button and **Home ▸ Station ▸
  Save** now always save the `.ostation` station file, even when a
  controller backup is open, instead of jumping to `.tar` export mode.
  Exporting the robot's program or controller backup (`.tar`, folder or
  `.mod` modules) is kept as a distinct action (**File ▸ Export robot
  backup…** / **Export program (.tar)…** and **Home ▸ Program ▸ Export**).
  When saving a station with an opened backup, `.ostation` stores an
  optional `"backup"` block (backup origin path and any edited modules) so
  reopening the `.ostation` restores both the 3D station geometry and the
  backup with its unsaved edits (and gracefully loads the 3D station with a
  note if the backup moved). E2E **SC-M2-09**.
- **Code to station** — the station takes the program's RAPID code (the
  module on the virtual controller, edited in the Code tab) in one undo
  step: Code ▸ To station, Controller ▸ Synchronize ▸ To station, Program
  ▸ RAPID ▸ Synchronize to station, Ctrl+Shift+U. Work objects are moved or
  added (`uframe ∘ oframe`), targets moved, put in their work object or
  added, the tool most moves use becomes the robot's tool (its mass and
  centre of gravity from `tload`), every procedure without parameters
  becomes a path (MoveJ / MoveL / MoveC and calls of other paths, in
  written order) and `main`'s calls decide which paths it calls and in what
  order (`main` with moves of its own gets a path of its own that it calls).
  The configurations the code writes are kept (pinned) where the station
  would write others, so Synchronize to RAPID writes them back the same.
  What a station program cannot hold — I/O, waits, computed targets,
  MoveAbsJ, calls of other routines, IF and loops — stays in the code and
  is listed in a report under the editor; speed and zone data the code
  declares are taken as the nearest predefined (by TCP speed, by zone
  radius from the controller's table). Code that does not build is refused
  with its first error. Code and station then show as in sync (the
  station file keeps which code it was taken from). With a backup open, To
  station applies the edited modules.
- **Align to a frame** — Geometry ▸ Align, Ctrl+Shift+G, and the
  right-click menus of parts, station paths and backup routines: carry a
  frame of a part (its origin, the centre of its box, or a corner, edge
  middle, face centre or hole centre picked in 3D with its own, the
  surface's or the world's axes) or of a path (its first target, its work
  object, any of its targets, a picked point) onto the world, a target, a
  work object, a part, a backup's target or work object, or a point picked
  in 3D. Position, orientation or both; Flip Z (a part set onto a target
  stands on it), turn about Z, offset along Z. The 3D view shows both
  frames and where the part (its box) or the path (its line) lands before
  Apply; one undo step. A station path moves as one body (its targets keep
  their work objects; targets other paths share move with it, and the
  status says how many).
- **Where a click will snap** — while placing targets, measuring, placing
  point to point or picking a frame to align, the point under the pointer
  is snapped as the click would snap it and drawn before the click: the
  face's outline, the corner (Vertex), the edge (Edge midpoint) or the
  hole rim (Circle centre) taken, the snapped point with the frame a target
  gets there (Z into the surface), and a label with the mode, the part and
  the coordinates. A bar at the top of the 3D view says what is being
  picked and shows the snap mode; click a mode there to change it. E2E
  **SC-M7-11**.
- **Copy, cut, paste, duplicate everywhere** — Ctrl+C / Ctrl+X / Ctrl+V /
  Ctrl+D (Edit menu, Home ▸ Clipboard, right-click menus) for parts and
  other station objects, targets, whole paths and moves (Ctrl+click,
  Shift+click, Ctrl+A pick several); pasted copies get `_2`, `_3` names
  and one undo step; paths and parts pasted into another station bring
  their targets and geometry. With a backup open, moves, routines and
  targets copy and paste as RAPID text (refused when the program would
  not build). Copies also reach the **Windows clipboard** as RAPID text,
  and RAPID copied in another program pastes into a backup's path; text
  fields copy and paste with other programs.
- **Calls between paths and drag and drop in the program trees** — a path
  can call other paths (RAPID procedure calls, shown in the tree as
  `→ Path_20`, refused when they would loop, kept through rename, delete,
  reverse and save). Drag a path onto a path to call it, moves to move them
  (Ctrl copies), a target to add a move; the same in an opened backup's
  Program tree (a routine onto a routine adds a call, moves move between
  routines, a target adds a move); the path editor reorders by dragging.
- **Reach and configuration check with every simulation** — each move is
  walked the way the robot moves: reached as planned, only in an earlier
  target's configuration, a linear move that cannot be followed (with the
  configuration to give the stretch's start target, every configuration
  there tried), or out of reach (with the tool turn that reaches it).
  Apply writes the suggested configurations (pinned on the targets, used
  by the RAPID and the simulation). The controller's ConfL rule for 6-axis
  robots (axes 1, 4, 6 within 180°, no cfx change) is checked as the
  manual states it. With a backup open the Run tab checks every routine
  the run goes through and writes suggested robconfs in one step. Also
  Home ▸ Reach check and Simulation ▸ Reach check.
- **View ribbon tab** — the themes as pictures (Dark, Light, High
  contrast), accent colours, interface size, Browser / Properties panels,
  a gradient or plain 3D background, display modes and views; a theme
  button and Preferences at the right of the menu row.
- **Unsaved work** — `*` in the title, a Save / Don't save / Cancel
  question before quit, new, open and close, an autosave copy every two
  minutes and its recovery after a crash.
- **File dialogs for every file** — Export geometry (STL / OBJ) of the
  selected or all visible parts; Code ▸ Open module… / Save module as…;
  Save view image asks where; the backup Export tab writes through Save
  and folder dialogs; the Export window and Open path window choose paths
  with dialogs.
- Station files gain format version 4 (paths' calls, given
  configurations), written only when used; older builds refuse such files
  instead of dropping data. E2E **SC-M7-10**.
- **Ribbon interface** — the window works like an end-user CAD/robot
  application: a menu row (File, quick-access Save / Undo / Redo) over five
  ribbon tabs of large and small icon buttons in captioned groups; hover a
  button for what it does and its shortcut; a narrow window scrolls the
  ribbon sideways. Each tab brings up the panels that go with it.
  - **Home** — Build station (New station, Open, Import geometry, Robot
    tool), Path programming (Target, Teach, Path, AutoPath, Repeat path,
    Work object from 3 points, Optimize, and Auto-configure with a backup
    open), Freehand (Select, Move, Rotate, Place target, World/Local,
    Snap), Program (Synchronize to RAPID, Export .tar, Run).
  - **Geometry** — Create (Box, Cylinder, Cone, Sphere, work object from 3
    points, Import geometry), Modify (Move, Rotate, Scale, Place by points,
    Delete, Hide, Show everything), Snap modes, **Measure distance**, View
    (Fit, display modes, views).
  - **Simulation** — Run, Run path, Play/Pause, Rewind; **Tool
    collisions**, Optimize; Speed colours, **Save view image**; a
    Simulation panel (run, check, last run with playback and log).
  - **Controller** — OpenStation's virtual controller: Restart, Motors
    on/off, Auto/Manual (Manual caps the speed override at 25 %), Start /
    Stop, **program pointer** (PP to Main or any routine), **speed
    override**, Open backup, Export .tar, an **event log** with times,
    I/O.
  - **Code** — every module of the program in an editor with RAPID colours
    and line numbers, and **IntelliSense**: typing a name (or Ctrl+Space)
    lists the routines, functions, traps and data declared in *any* module
    of the task, each with the module and line it comes from, then RAPID's
    instructions, functions, data types and predefined data from the
    RobotWare 6 manual; Enter/Tab inserts (Move instructions as templates
    with the first argument selected). **Go to definition** (F12) across
    modules, **Find** (Ctrl+F), **Format**, **Check** (build without
    applying; problems listed, click to go there), **Apply** (one undo
    step per changed module), **Run code**, and each module's outline in
    the Browser.
- Painted vector icons (`ui/icons.rs`): no icon font, no image files.
- `rapid_core::target::rw6_catalog()` — the RobotWare 6 catalogue as data
  (name, kind, manual page, option) for the editor.
- `openstation_app::codeassist` (symbol index, completion, definitions,
  colouring) and `openstation_app::collision` (the tool's body against
  parts, fixtures and obstacles along a run).
- Verification flags: `--ribbon home|geometry|simulation|controller|code`,
  `--demo-menu complete|measure|collisions`.
- **Changed:** the Edit / View / Tools / Path / Simulation menus and the
  toolbar gave way to the ribbon; File keeps Preferences, Keyboard
  shortcuts and About. Every command keeps its shortcut.
- **Orientation optimizer** (Program ▸ Optimize, Path ▸ Optimize tool
  orientation…, Ctrl+Shift+M) — RobotMaster's way of making a cutting or
  welding path robot-friendly: every target of a path at every turn of the
  tool about its own axis (±180° in 5° steps), inverse kinematics chained
  along the path per turn, each cell rated clear / near a joint limit /
  near the wrist singularity (|A5| < 10°) / not reached. The **turn map**
  shows it (points across, turns down), with the targets as written and
  the optimized profile drawn over it; click to pin a point's turn. The
  optimizer picks the smoothest safe turn per point by dynamic programming
  (no configuration flips over 45°). A verdict compares "as written" with
  "optimized", a chart shows the six axes along the path between their
  limits, and **Apply turns** writes it in one undo step — for a backup
  routine, each robtarget's orientation and configuration (robconf)
  together (`openstation_app::optimize`; E2E SC-M7-08). Works on station
  paths and on an opened backup's routines.
- **Work object from 3 points** (Path menu, Ctrl+Shift+W): origin, a point
  on X, a point in the XY plane — typed or taken from the robot's TCP
  ("Use TCP") — make a station work object, or a `TASK PERS wobjdata` in an
  opened backup (`workflow::frame_from_points`).
- **A more modern look:** toolbar in rounded groups with the accent **Run**
  button; segmented tab bars; titled cards; flat controls with rounder
  corners, softer outlines, shadows on windows and menus, roomier spacing
  (all three themes).
- **Export program (.tar) with no backup needed.** File ▸ Export program
  (.tar)… (Ctrl+E) now writes a program package of its own by default: the
  RAPID module in the controller's folder layout
  (`RAPID/TASK1/PROGMOD/<Module>.mod`), a program file (`<Module>.pgf`) to
  load it on the FlexPendant, an index so OpenStation opens it again, and
  a README. It is the program only, not a system backup, and says so.
  Writing into your controller's backup stays available as the second
  choice (`AppState::write_program_tar`; E2E SC-M2-08).
- **Tidier window.** One **+ Add** menu in the Browser (New path, Create
  target, Path from edges, Repeat path); move lists one aligned line per
  move in the Browser and the Paths tab, with Move up / Move down / Remove
  under the list and the selected move's settings in a labelled form below
  (no more rows of combo boxes running off the panel); the toolbar keeps
  Fit and puts Fit selected and the views in one **View** menu, shows the
  step sizes only while Snap is on, and keeps Run/Play at the right.
- **The robot's tool.** Define it when creating a station (File ▸ New
  station) or later in the Robot tab: name, TCP and its turn in the flange
  frame, mass, centre of gravity. It is drawn on the flange, saved in the
  station file, written into RAPID as `PERS tooldata` and used by every
  move; the robot reaches targets, teaches, plans paths from edges and
  simulates with its TCP. "Use the bare flange (tool0)" takes it off. One
  undo step each (`robot::ToolDef`, `RobotInstance::set_tool`).
- **New station starts empty:** the robot (with its tool), no table unless
  ticked, and the Geometry tab open to make or import parts.
- **Create target…** (Path menu, Browser, Ctrl+Shift+A): name, reference
  (world or a work object), position and orientation, "Use the robot's
  TCP", and optionally a MoveJ/MoveL to it in the selected path. With a
  backup open it adds a move to a new robtarget in the selected routine.
- **Repeat path (nest)…** (Ctrl+Shift+P, right-click a path): A × B copies
  at relative offsets (world or work-object axes), a turn per step, as
  separate paths or all in one; new targets for each copy; one undo step
  (`AppState::pattern_path`).
- **Synchronize to RAPID** (Ctrl+Shift+Y): the visual program becomes the
  RAPID code shown in Program ▸ RAPID, editable; a status line says when
  the visual program changed since. Saved in the station file.
- **Export to controller backup (.tar)…** (File, Ctrl+E): writes the RAPID
  code into a copy of your controller's backup (folder or .tar) as the
  task's program — the module with `main` is replaced, the other program
  modules leave, system modules and configuration stay — after building
  the whole task; a change report is written beside it
  (`AppState::write_into_backup`; E2E SC-M2-08).
- **AutoPath options** (From edges): start and end offset; Circular
  (MoveC), Linear (chords within a tolerance, a minimum distance) or
  Constant (a point every N mm) approximation.
- A backup read from a folder can now also be written as a `.tar`.
- **Edit an opened backup's paths like a station's.** Program ▸ **Paths**
  tab: a routine's moves listed as written (`Offs(pStart,0,0,80)` too);
  Move up / Move down / Remove; change a move between MoveJ and MoveL
  (a MoveC splits into two moves through the same targets; two moves join
  into a MoveC); send a move to another target or circle point; speed and
  zone; **Add move** to any declared target; **Teach where the robot is**
  (a new `CONST robtarget` with the TCP's whole pose in the chosen tool
  and work object and the robot's configuration); **Add call**; **+ Path**
  (a new empty procedure); **Reverse**; one speed or zone for every move;
  **move or turn the whole path** about its centre in world or work-object
  axes. The **Place tool (T)** adds a target on a part to the selected
  path. Select a path alone and drag it with **Move (W) / Rotate (E)**.
  Right-click menus on modules, paths and moves in the Browser. Every
  edit is a minimal patch of the module text, one undo step, refused with
  nothing changed if the program would stop building
  (`ImportedCell::{insert_move, delete_moves, shift_move, set_move_kind,
  join_as_circle, set_move_target, transform_targets, reverse_routine,
  set_routine_motion, add_path, delete_routine, insert_call}`,
  `openstation_app::cellpaths`; E2E SC-M7-07).
- **Themes.** Dark, Light and High contrast, six accent colours and an
  interface size (80–160 %): View ▸ Theme, Edit ▸ **Preferences…**
  (Ctrl+,), Ctrl+Shift+L for the next theme. Kept per user between runs
  (`openstation_app::settings`; verification runs keep them in memory).
- **Keyboard shortcuts you can change.** Help ▸ Keyboard shortcuts (F1):
  Change, press the keys (Esc cancels, Backspace clears), Reset, Reset
  all; a key taken from another command says so. New shortcuts: New path
  Ctrl+Shift+N, Teach MoveL Ctrl+T, Teach MoveJ Ctrl+Shift+T,
  previous/next move Page Up/Page Down, move it up/down Alt+Up/Alt+Down,
  Delete removes the selected move, Reverse Ctrl+Shift+R, Move the robot
  to the target Ctrl+J, Simulate this path Ctrl+F5, Hide H, Show
  everything Shift+H, Browser Ctrl+B, Properties Ctrl+Shift+B,
  Preferences Ctrl+,. Menus and tooltips show the keys in force.
- **A tidier window.** A **Path** menu; the backup panel's tabs grouped
  like the station's (Properties · Program [Paths · From edges · RAPID] ·
  Geometry · Simulation [Run · I/O] · Robot · Backup); the backup's
  Browser header shortened, details and view options folded away.
- **File ▸ New station… (Ctrl+N).** Name the station, choose the robot
  (the models whose data this build carries: the ABB IRB 4600-40/2.55),
  the RobotWare release, where the base stands and whether to add a table.
  You get the robot, the table and an empty path, ready to program, and
  every feature works the same as in the demo station or with a backup
  open. The name shows in the title and is saved in the `.ostation`.
- **Programs with several paths.** Each path is a RAPID procedure that
  `main` calls in order.
  - **Browser ▸ Paths & targets** lists every path with its moves, and
    every target under its work object. Right-click a path to simulate it
    alone, rename, reverse, leave it out of `main`, set one speed or zone
    for all of its moves, reorder it or delete it (with its unused
    targets); right-click a target to add it to a path.
  - **Program ▸ Paths** edits a path's moves in place (type, target,
    speed, zone, order) and adds moves to any target.
  - **Teach MoveJ / Teach MoveL** makes a target where the robot's flange
    is, in the chosen work object, and adds the move.
  - Every change is one undo step.
- **Geometry tab: make and place parts.**
  - Create a box, cylinder, cone or sphere, as a part, fixture or
    obstacle, at a position or centred on top of the selected part. Round
    rims are exact circles, as in a STEP part.
  - Create a work object.
  - Move by or rotate by exact amounts, along world or the part's own
    axes.
  - **Align** with another part per axis: sides, centres, beside, on top
    or under, with presets. Round parts align by their true round. The
    part offered first is the one the selection stands on.
  - **Place point to point**, optionally turning the part so the two
    clicked faces meet.
- **Paths from part edges (Edges tool, P).**
  - One click picks the whole loop around a face, such as a plate outline
    or a hole rim. Shift+click adds or removes loops; Ctrl+click takes a
    single edge.
  - Choose the direction (counter-clockwise, clockwise, as picked,
    reversed) and start at the click.
  - Lead-in and lead-out as a line or an arc, outside or inside; overlap;
    approach and depart heights; speeds and zones along the edges and for
    travel; the tool's turn (fixed or following the path); the work
    object.
  - A live preview in 3D shows arrows, stop points and red rings where the
    robot cannot reach, with a move count, the length and a reach check.
  - **Create path** makes the targets and moves (MoveC along exact arcs)
    as one undo step.
  - With a controller backup open, **Add to the backup** writes a new
    procedure into the module you choose, with its own robtargets and the
    backup's tool and work object (by default the ones its moves use
    most). The program is rebuilt first, and an addition that would not
    build is refused. E2E SC-M2-07, SC-M7-06.
- **Right-click menu in the 3D view.** A right-click selects what is
  under the pointer (a right-drag still pans) and offers what fits it:
  Move / Rotate / Scale, Fit selected, the part's own display mode,
  **Hide**, **Show only this**, Delete for a part; **Move the robot
  here** for a station target; Fit all, the views, Import part and Place
  target on empty space; **Show everything** whenever something is
  hidden. Entries show their shortcuts and run the same commands.
- **Hover highlight.** The part or station target under the pointer is
  tinted blue (a target gets a larger triad) and its name follows the
  pointer, so you see what a click will pick.
- **File ▸ Open recent.** The last ten backups, stations and parts you
  opened, saved or imported, newest first, kept between runs in your
  settings folder (`%APPDATA%\OpenStation\recent.txt` on Windows). A
  file that has gone is dropped when you pick it; **Clear the list**
  empties it. Verification runs (`--smoke`, `--smoke-shot`) never touch
  the saved list.
- **SAT parts (ACIS text, what AutoCAD exports) import as exact CAD**,
  like STEP: File ▸ Import part, drag-drop or `--open part.sat`. Real
  edges, exact hole circles for the Circle-centre snap and the backup's
  CAD-holes check, the file's own unit. SAT version 7 (`700`, what the
  AutoCAD export tried so far writes) is read: planes, cylinders and cones bounded by lines,
  circles and ellipses. Other faces are skipped and listed, other
  versions refused with the reason, never approximated. E2E SC-M2-06.
- **Auto-configure a routine** (Tools ▸ Auto-configure routine, Ctrl+K,
  or the routine's section in Properties). OpenStation walks the
  routine's moves the way the robot runs them: MoveJ to the written
  configuration, MoveL/MoveC keeping the posture, MoveAbsJ from its
  axes. It previews every target the robot reaches in another
  configuration than the written one, with what differs (arm, axis 1,
  wrist), where it is reached from, and why a row is not writable. It
  pre-selects only safe proposals and writes the rows you keep in one
  undo step (only the robconf changes). Rows the robot model itself may
  get wrong are flagged and not pre-selected. E2E SC-M7-05.
- **Drag things in 3D with a transform gizmo.** Pick a tool — Select (Q),
  Move (W), Rotate (E), Scale (R), Place target (T) — and the selection
  gets handles: arrows and plane squares to move, rings to rotate, boxes
  to scale. Works on station parts, station targets, and an opened
  backup's targets and work objects (those are previewed while dragging
  and patched into the RAPID text on release, so the program stays
  buildable and the change report lists them). Snap to steps (10 mm /
  15° by default, S toggles, Ctrl inverts while dragging), World/Local
  axes (X), a live readout next to the pointer, Esc cancels a drag.
  Scaling bakes a new mesh and keeps exact CAD hole circles where they
  stay round. E2E SC-M2-05.
- **Undo / Redo everywhere** (Ctrl+Z, Ctrl+Y / Ctrl+Shift+Z): moves,
  rotations, scales, imports, placed and deleted targets and parts, and
  every backup edit, in one history in the order they happened. A
  backup's own text history gained Redo.
- **A cleaner, industry-style window**: menu bar (File, Edit, View, Tools,
  Simulation, Help) with native Open / Save / folder dialogs, a toolbar
  (tools, axes, snapping, undo, views, Run), a status bar (message,
  selection, tool, snap), a Browser on the left (backup: Program / Station
  tabs; station: robot, parts, work objects, targets, with visibility and
  right-click Fit / Delete) and Properties on the right (placement, size
  and scale with unit presets, display; target editor). Keyboard
  shortcuts for everything; F1 lists them. Camera: right- or middle-drag
  pans, the wheel zooms toward the pointer, the corner axis triad snaps
  the view. Delete key removes a part or an unused target.
- Dev flags `--tool`, `--shortcuts`, `--demo-drag` (scripted mouse drag
  before `--smoke-shot`).
- **Configuration chooser** for opened controller backups: the selected
  target's Edit tab lists every way the robot can stand there
  (`[cf1, cf4, cf6, cfx]` with axis values; whole turns of axes 4/6 on
  request), marks the programmed one, the one a MoveJ uses, and the one
  the robot **arrives in** on the MoveL/MoveC into the target (followed
  from the previous point with the executor's interpolation), and flags A5
  near 0° and axes near a limit (OpenStation's 10° thresholds). **Show**
  puts the robot in that configuration; **Use** writes it into the
  target's robconf as a one-aggregate patch (one undo step, in the change
  report). A linear approach that arrives in a configuration other than
  the programmed one gets a warning when the arm configuration differs
  (§1.55 `ConfL`), and a note when only the axis quadrants differ by one
  — real programs that run show that against the model; the
  controller's tolerance is not modeled. `ImportedCell::{conf_options,
  set_target_conf}`; E2E SC-M7-04.
- **Station targets can be moved after placing**: the jog panel's
  selected target has world position/rotation fields, Apply/Reset and
  ±X/Y/Z nudges, is highlighted in 3D, and stays in its work object
  (`Station::set_target_world_pose`; the hook's `SetEntityPose` accepts a
  station target by name). E2E SC-M2-04.
- **The station program's path is drawn before simulating** (MoveJ grey,
  MoveL cyan, MoveC violet along the executor's arc), from the robot's
  flange through each row's target; it follows target and row edits at
  once.
- `--sample-cell` opens the synthetic sample backup at startup.
- **CAD holes** for opened controller backups. The program's targets
  are checked against the exact hole circles of the visible CAD parts
  (`holes`: on a centre ≤ 0.01 mm / near a centre: in the hole's plane
  and inside half its radius / on a rim within 0.5 mm; OpenStation's
  tolerances, labeled) — in the Edit tab's **CAD holes** section and on
  the selected target. **Snap** moves a near target, or all of them
  in one undo step, onto the exact centre as a minimal patch of its
  position literal, orientation untouched
  (`ImportedCell::move_targets_to`, `AppState::{hole_matches,
  snap_targets_to_holes}`, `Station::world_circles`). 3D: a magenta halo,
  the way to the centre and a flag through the hole for near targets, a
  green halo for targets on a centre. **Put on work object…** in a
  part's placement editor (`AppState::align_object_to_frame`); **+ STEP
  plate** also with a backup open. E2E SC-M7-03 (snap → export → reload:
  one line of Seams.mod changes). `--open` repeats (a backup, then parts
  into it); dev flag `--place x,y,z`.
- Exact-CAD STEP import (ADR-010 decision 1; no new dependency):
  `station_model::step` reads ISO 10303-21 files (`part21`: lexer and
  parser for simple, complex and typed instances) and their B-rep —
  planes, cylinders, cones, spheres and tori bounded by lines, circles,
  ellipses and seam/surface curves; units from the file (SI prefixes,
  conversion-based units such as inch) — into a watertight display mesh
  tessellated per face in parameter space (0.05 mm chord tolerance,
  Lawson flips in the surface metric, then refinement of interior edges
  only), plus the part's real edges (`Mesh::outline`, drawn instead of
  triangle edges) and its circular edges kept exact in f64
  (`CircleFeature`: centre, axis, radius, sweep). Faces of other kinds
  are skipped and reported, never approximated; assembly placements are
  noted. Assumption A35 for the STEP conventions verified only in
  summary. `.step`/`.stp` join the drop-in import formats and `--open`.
- **Circle centre** snap (`SnapMode::CircleCentre`): a click near a hole
  places the target exactly on the CAD hole centre in the clicked face,
  tool Z into the hole (E2E SC-M2-03, bit-exact through the hook).
- **+ STEP plate** toolbar button (synthetic 300 × 200 × 10 mm plate,
  four Ø30 holes, through the same reader; committed as
  `e2e/samples/plasma-plate.step`, kept equal to its generator by a
  test). Placement editor under Objects (position, rotation about Z;
  `AppState::set_object_pose`); imported parts open selected; **Fit
  selected** frames the selection; `--select` also takes an object name.
- `.ostation` keeps a part's CAD edges and exact circles (optional
  `outline` and `circles` mesh fields; files without them load as
  before).
- I/O check — the backup's `SYSPAR/EIO.cfg` is read (`backup::cfg`, a
  read-only configuration-file reader; assumption A33 for the syntax)
  and the program's signal instructions (`Set`, `Reset`, `InvertDO`,
  `WaitDI`, `WaitDO`) are checked against it: signals missing from
  EIO.cfg, and signals of another type than the instruction takes
  (assumption A34) (`ImportedCell::{io, io_issues}`,
  `CellBuild::signal_uses`). New **I/O** tab: every signal with type,
  device, the instructions that use it, and its value at the playback
  time (simulator-answered inputs marked); problems open their module
  in the RAPID tab. Dev flag `--tab`.
- Run insights, part 2 — **Slower than their speed data**: MoveL/MoveC
  that took more than twice what their speed data allows (path length
  over v_tcp or reorientation over v_ori, override applied) and ≥ 0.5 s
  longer, the most time lost first, each with **Go**
  (`imported::slow_moves`; `CellMove::speed_data`). **Start from**:
  the robot's pose now, or **where a cycle ends** (warm start: run once,
  measure the second run — `RunSettings::warm_start`, `RunStart`), with
  a one-click "Run again from where a cycle ends" beside a slow-move
  warning. Dev flag `--warm-start`.
- Run insights — the Run tab's **Closest approaches**: peak TCP speed
  overall and in MoveL/MoveC, axis 5's nearest approach to 0° in
  MoveL/MoveC (wrist singularity), and every axis's smallest margin to
  its limits, each with **Go** (jump playback there, show the running
  line). **Color the TCP path by speed** draws the trace as a speed heat
  map. Speeds count only motion of one tool: the flange-to-tool jump at
  the first move and tool changes are not speeds
  (`imported::{PathStats, tcp_speeds}`). Dev flag `--speed-colors`;
  `ui::Startup` bundles the startup flags.
- Controller backups, part 4 — in the application: open a backup folder
  or `.tar` from the toolbar's **Backup:** box, by drag and drop, or with
  `--open`; **Sample cell** opens a synthetic one. The left panel shows
  the backup (task, RobotWare, robot, build state, notes), the program
  tree (modules → routines → moves), work objects, a filterable target
  list colored by reach, and located diagnostics. The 3D view draws work
  objects, targets (reach-colored, with the approach axis), every move's
  path (MoveJ/MoveL/MoveC colored, arcs as run), the selected move and
  target, the move under the program pointer, and the active tool on the
  flange; clicking a target or a path selects it. The right panel's
  tabs: **Run** (entry routine, speed override, simulated-input response
  time, background simulation, reach check, cycle/path/wait statistics,
  per-output on-time and processed length, time per routine, playback
  with rate and the running RAPID line, execution log), **Edit** (move
  speed/zone; target pose in work object or world, nudge, "Move robot
  here" with the programmed configuration; work-object user frame; shift
  every target of a routine; undo/revert), **RAPID** (per-module text
  editor with its diagnostics), **Export** (write the backup or only the
  changed modules, change report preview). The viewport overlay shows
  virtual time and the running line. A patch edit that would stop the
  program from building is now rolled back and refused.
- Controller backups, part 3 — the imported cell
  (`openstation_app::imported`): open a RobotWare 6 backup (folder or
  `.tar`), build its motion task for the backup's RobotWare, and get its
  work objects, tools, targets and per-routine moves in world
  coordinates (circular moves sampled on the executed arc). Edit targets
  (local or world, or offset a selection), work-object frames, and a
  move's speed or zone: each edit patches only the changed numbers in
  the original text, is checked, and can be undone. Run any runnable
  procedure on the virtual controller (on another thread if wanted) with
  cycle time, path length, per-signal on-time and processed length, time
  per routine and a located program pointer. A pre-flight rates every
  target's reach in its programmed configuration. Export writes the
  backup again (mirroring folder or `.tar`) with only the edited modules
  replaced, refuses when an edited module gains an error, and writes a
  change report beside it naming what is not verified (A29, A30, A32).
  The automation hook opens a backup through `load_station`, edits
  targets through `SetEntityPose` and simulates any procedure (E2E
  SC-M7-02); `examples/cell_report` summarizes a backup with counts only.
  Also: `virtual_controller::exec::evaluate_static`, and static operand
  values in `inspect::outline`.
- Controller backups, part 2 — running a whole task:
  `rapid_core::task` links the modules of one task into a single image
  (type definitions, then data, then routines, each copied verbatim) with
  a map from every position back to the original file, so a `main` in
  one module can call procedures and use targets declared in others.
  The virtual controller gains: `MoveJ` honoring the target's programmed
  robot configuration (`kine::ik::solve_with_conf`; 3HAC050917-001 §1.54);
  optional simulated cell inputs so a `WaitDI` on a signal the program
  does not drive is answered after a stated response time, flagged as
  simulated (assumption A30); execution marks (start/end time and source
  range of every executed motion, signal change and wait); and
  `inspect::outline`, a static listing of a program's data and of each
  routine's motions, calls, signal changes and waits.
- Controller backups, part 1 (`backup` crate): `irc5` reads a RobotWare 6
  backup from an extracted folder or the `.tar` RobotStudio writes —
  index (`BACKINFO/backinfo.txt`: RobotWare version, robot type, tasks
  and their module lists) and every file — and re-emits it with chosen
  files replaced and every other byte unchanged; `tar` is an own reader
  and in-place patcher for classic tar archives (V7 and ustar) that
  rewrites only a replaced file's data, size and checksum, preserving the
  header field layout. Guards: path traversal, size and file-count caps,
  damaged headers, never overwriting an existing destination, staged
  writes. `examples/backup_info` summarizes a backup without printing the
  system id and can prove the unchanged round trip.
- One-command setup and run on every platform: `openstation.cmd` (Windows,
  double-clickable; implemented in `scripts/openstation.ps1`) and
  `openstation.sh` (Linux/macOS; hands over to PowerShell under Git Bash).
  With no arguments they set up whatever is missing, build, and start the
  app; `setup`, `run`, `build`, `test`, `check`, `smoke`, `doctor` and
  `help` do one thing each. Setup proves the toolchain with a link probe (a
  tiny program compiled and linked with the real build configuration),
  installs Rust through rustup, and on Windows offers Visual Studio Build
  Tools (winget) or the no-admin kit from ADR-005 (pinned, checksum-verified
  xwin + rust-lld) — asking before each install and never accepting a
  license on the user's behalf. The app is started in
  `Documents/OpenStation` so saved stations stay out of the checkout.
  Verified on Windows; install branches and Linux/macOS runs are marked
  `[UNVERIFIED]` in `docs/progress.md`.
- Real motion model (M3+M4, manual-verified): trapezoidal speed profiles
  on every move; corner-zone fly-by on linear and circular moves
  (3HAC050917-001 §3.102 semantics — blending starts at the zone radius,
  the programmed point is never attained); `MoveC` circular interpolation
  (§1.145: exact circumcircle through the three points, path-relative
  reorientation, the circle point's orientation only picks the
  reorientation direction, collinear points fall back to linear, the
  0.1 mm minimums and "restrict placing" limits are warned about); the
  executor queues cartesian moves (look-ahead 50) and plans them as one
  blended path, while I/O, waits, fine zones, tool changes and program
  end flush the queue in order; the run report carries a sampled TCP
  trace; the IRB 4600-40/2.55 model stores its verified 49 m/s² maximum
  TCP acceleration (working values are logged assumptions A24–A28).
- MoveC programming end-to-end: the Program panel's rows now choose
  MoveJ / MoveL / MoveC with a circle-point picker (argument order as in
  RAPID: circle point, then destination); generation emits `MoveC` and
  refuses — by name — a circle point outside the destination's work
  object (one `\WObj` covers both robtargets); the demo program is three
  rows ending in a half-circle arc blended into via a z10 corner.
- RAPID text tab: the Program panel gains Rows / RAPID tabs. The RAPID
  tab is an editable module text (prefilled from the rows) with
  "Generate from rows", "Check" (full parse / check / lower against the
  station's RobotWare, diagnostics under the editor) and "Simulate text"
  (runs the text as written — things the rows cannot express yet, like
  `Set`/`WaitTime`, simulate from here). `.ostation` rows store the move
  kind (`movej`/`movel`/`movec` + circle point); older files with the
  `linear` flag still load.
- TCP trace in the viewport: after a simulation the tool path is drawn
  in world space — traversed portion bright, remainder dim — and follows
  playback. Dev flag `--demo-sim [fraction]` simulates at startup and
  parks playback, so smoke screenshots capture the trace headless.
- The robot looks like a robot: new `Mesh::capped_cylinder` primitive
  (watertight capped cylinder / cone frustum, sanitized degenerate
  input) and IRB 4600 link shells rebuilt from cylinders, frustums and
  boxes at the verified anchor dimensions (pedestal, turret, axis
  housings, tapered lower arm, elbow riser, upper-arm tube, wrist yoke
  with tilting drum, flange disc). Still marked approximation, not CAD.
- M2+M7 slice: stations save and load, programs export as verifiable
  packages (user-approved vertical slice):
  - `.ostation` station archive (format 1, plain JSON): objects, meshes,
    targets, display settings, the robot (model, base, joints) and the
    program rows. Save → load → save is byte-identical, and a simulation
    run after loading equals the run before saving. Toolbar "Save
    station"; drop a `.ostation` file into the window to load it.
  - New `backup` crate: SHA-256 (FIPS 180-4, pinned by NIST test
    vectors, no external dependency) and package create / verify /
    restore — a sorted `MANIFEST.sha256`, tamper detection that names
    the changed file, and an atomic restore that never leaves a
    half-written destination.
  - Toolbar "Export package": writes `RAPID/TASK1/PROGMOD/<module>.mod`
    plus `station.ostation` under the manifest. The label states it is
    NOT a RobotWare `.backup` (that needs M6 controller comms).
  - E2E scenario suite (`e2e/scenarios/SC-M2-02 … SC-M7-01`): the real
    application driven headless through the automation hook — archive
    round-trip, jog limits, deterministic simulation, package
    export → verify → restore → identical execution log.
- M5 slice: visual programming, first loop. A Program panel edits move
  rows (MoveJ / MoveL × target × speed × zone); the generated RAPID
  module is checked by the real M1 toolchain against the station's
  target RobotWare (6.10.01), lowered, and run on the M4 virtual
  controller; the sampled trajectory animates the viewport robot
  (Play / Pause, cycle time, generated source and diagnostics shown in
  the panel). The demo program ends on its last target with a flange
  error under 0.1 mm.
- M4 slice: the virtual controller executes programs. New IR
  interpreter in `virtual-controller`: expressions per the RAPID kernel
  operator table, routine calls (optional / switch parameters, INOUT
  write-back), the kernel §7.1 error model (ERRNO, RETRY / TRYNEXT /
  RAISE, system error handler on handler fall-through), digital /
  analog I/O with a virtual-time trace, and motion executed through the
  real kinematics (`kine`) with per-axis limit checks. Honest limits
  are logged as assumptions A18–A23 in `docs/decisions.md` (zones run
  as fine; MoveC refuses; no acceleration model).
- M3 slice: a robot stands in the station. New `kine` crate: IRB
  4600-40/2.55 model data (from the ABB product specification),
  forward kinematics, closed-form inverse kinematics with confdata and
  singularity flags, joint and linear motion planning. The app gains a
  Robot panel: per-axis jog sliders with real limits, Home, and
  "Move to" any target via IK.
- M2: the 3D station window is live. The application now opens on a real
  scene instead of a blank window:
  - wgpu scene renderer inside the egui pass: shaded (flat-shaded via
    screen-space normals), shaded + edges, wireframe, vertices, and
    bounding-box display modes; per-object colour and opacity; floor grid
    with world axes; coordinate triads for work objects and targets.
  - Display Modes panel: a global override plus per-object mode,
    visibility, opacity and colour. All UI text goes through the new
    i18n string table.
  - Camera: orbit (drag), pan (middle- or Shift-drag), zoom (scroll),
    view-cube buttons (Front/Back/Left/Right/Top/Bottom/Isometric) and Fit.
  - Click to select (ray pick); "Place targets" tool snaps new targets to
    vertex / edge midpoint / face origin / free point.
  - Drag-and-drop import of `.gltf` / `.glb` / `.stl` / `.obj` files.
  - A built-in demo station (table, plate, work object, one target) so the
    first window is never empty.
  - Automation hook now drives the real state headless: `Select`,
    `SetEntityPose`, `EntityList` and `EntityPose` work; everything later
    still answers with the milestone that delivers it.
  - Developer flags: `--smoke-shot <file.png>` saves a screenshot of the
    live window (dependency-free PNG writer) and exits; `--demo-mode
    <mode>` presets the global display override for verification shots.
- M1: RAPID checks for a chosen target RobotWare (ADR-009). A target is a
  RobotWare version, such as 6.10.01 or 8.3, with its installed options if
  known. The toolchain then applies that release's reserved words,
  language rules, instructions, functions, data types and optional
  arguments, from cited tables built from ABB's RobotWare 6 and 8 manuals.
  - Something the release lacks is an error that names the release that
    adds it, for example "the function StrFormat is not supported by
    RobotWare 6.10.01 (IRC5): RobotWare 6 adds it in 6.11 (…, p. 23)".
  - Something the manuals on file cannot confirm is a warning naming the
    missing manual. Options are only ever warnings.
  - Developer tool: `rapid_check --robotware <version> [--option <name>]…`.
    Without `--robotware`, programs are checked for "any RobotWare", as
    before.
- M1 (developer tools): `crates/rapid-core/tools/`, the scripts that build
  the RobotWare 6 instruction catalog (690 sections) from ABB's manual and
  diff two RAPID kernel manuals. They are not used by the build.
- M1 (developer tool): the `rapid-core` example `rapid_check`. It parses, checks
  and lowers the RAPID files given on the command line, and verifies that
  formatting is idempotent and leaves the IR unchanged:
  `cargo run --release -p rapid-core --example rapid_check -- <files>`.
  It validated a real RobotWare 6.10 production program
  (8 files, 2,259 lines, 0 diagnostics).
- M2: geometry core. `station-model` gains validated triangle meshes,
  glTF 2.0 / STL / OBJ import into the station convention (millimetres,
  Z up), and the station scene graph (object kinds, poses, parenting,
  per-object display modes / visibility / opacity / colour, a global display
  override, targets). New `viewport` crate (ADR-007): orbit camera with
  view-cube presets and fit-to-selection, picking rays, ray picking, and
  vertex / edge-midpoint / face-origin / free snapping that follows real
  face outlines rather than hidden triangulation.
- M0: Cargo workspace with the eight library-crate skeletons from `docs/architecture.md`
  (`program-ir`, `rapid-core`, `station-model`, `kine`, `virtual-controller`,
  `controller-comms`, `backup`, `automation-api`), each compiling with a doc-comment contract
  and smoke tests.
- M0: `automation-api` — v0 design of the application-automation facade (the permanent
  E2E test hook): station load, scripted station ops, program build, simulation,
  state probes for assertions.
- M0: GitHub Actions CI matrix (build + test + clippy `-D warnings` + fmt) on
  Windows, macOS, and Ubuntu.
- M0: ADR-001 UI/3D stack evaluation written to `docs/decisions.md` — awaiting user approval
  (no GUI code until then).
- M1: RAPID lexer in `rapid-core` — total (no panics on any input), lossless
  (byte-for-byte round-trip), spans on every token — with a 13-file starter corpus and
  property-based tests (ADR-003; open lexical assumptions logged in `docs/decisions.md`).
- M1: RAPID parser in `rapid-core` (chumsky 0.14): spanned AST for modules,
  declarations, routines (parameter groups, BACKWARD/ERROR/UNDO sections) and
  all manual-verified statements; expressions with the RAPID operator-priority
  table (assumption A7, `docs/decisions.md`); structured diagnostics with
  `file:line:col` + caret rendering; statement/declaration error recovery;
  total on any input (depth guard + fixed-stack parse thread, no panics).
  Corpus grown to 21 files including the first parse-level invalid cases.
- M1: criterion parse benchmark (`benches/parse_bench.rs`): a generated
  5,023-line module parses in ≈ 21 ms locally (release) against the 100 ms
  M1 budget.
- M1: checker learns RAPID's alias data types — the complete 29-entry table
  from the manual (dionum, errnum, intnum, …, errstr) resolves before every
  type comparison, so base-type initializers and assignments check clean
  while cross-type mistakes still error.
- M1: corpus grown 21 → 63 files, meeting the milestone's 60-file floor
  (now asserted by a test): 24 new valid programs (realistic cells,
  optional-parameter groups, nested records, GOTO state machines, lowercase
  keywords, comment-attachment torture, …) and 18 new negative cases, one
  per pipeline stage (parse / check / lower), including late-binding
  `%name%` calls as a diagnosed-unsupported construct. 21 further
  instruction/function signatures verified verbatim against the manual.
- M1: `program-ir` v1 + RAPID lowering (ADR-006): language-neutral IR with
  flat, pc-indexed instruction bodies (`Jump`/`JumpIfNot` + fallthrough),
  first-class neutral motion / signal-I/O / wait / interrupt-bind
  instructions (verified signatures; wrong shapes are errors, never silent),
  symbolic `External` references for link-time names, a structural validator
  and a deterministic text dump. `rapid-core::lower` compiles checked modules
  to it: manual-verified FOR scaffold, single-evaluation TEST (A10),
  section-local GOTO backpatching (A12), by-value IN parameters (A11);
  recovered parses are refused with diagnostics. Whole valid corpus lowers to
  validator-clean IR, pinned by a hand-reviewed golden dump.
- M1: formatter v1 (`rapid-core::format`): deterministic, idempotent,
  comment-preserving pretty-printer over the lossless token stream; the M1
  round-trip property (format → reparse → identical AST modulo spans) holds
  over the whole corpus, with hand-reviewed golden snapshots pinning layout.
- M1: semantic checker v1 (`rapid-core::check`): duplicate names per scope,
  GOTO/label resolution, same-module call checks (routine kind, arity,
  switch names, VAR/PERS/INOUT writability), assignment-to-CONST,
  CONNECT-to-TRAP, trivially-known type checks, and `CONST num` folding
  (division by zero, variable references, cycles). Unknown names are
  tolerated by design (single-module scope policy A9 in `docs/decisions.md`);
  the valid corpus now parses and checks clean.
- M0: `openstation-app` — the application shell on the approved ADR-001 stack
  (eframe/egui + wgpu): blank OpenStation window, `--smoke` self-test flag,
  `--version`, and the app-side `AutomationHook` implementation (honest
  not-yet-supported answers until features land). CI gains an `e2e-smoke` job
  (SC-M0-01) that launches the real app on all three OSes.

### Fixed
- **The execution log names the right place after a trap routine returns.** An event that happens after a trap routine has returned, while the program still waits or the robot still moves (the input of a scripted rule, the end of a pulse the trap routine started), was given the trap routine and its `TRAP` line as its place. It now belongs to the place the trap routine interrupted: the wait or the move (in the Controller tab's log, `controller.execlog`, `simulate log=` and the north-star golden logs). Nothing else changes: what is written, its time and its order stay as they were, and so does every RAPID behaviour.
- **`ai.provider.remove` forgets the provider's own key, whatever letter case the call gave.** Before, `ai.provider.remove id=Work` for a provider set up as `work` left its key behind in a store whose names are case-sensitive (the Keychain, the Secret Service, the store in memory).
- **The I/O tab's signal table:** the Now column keeps one width for the whole run, so a value that grows while the playback moves ("1 (answered)") no longer runs into the From column; the table's sideways scroll bar is solid.
- **A program the window starts no longer holds a local API client's connection open** (Windows): the connection was copied into the program, which kept it open until it ended and then reset it.
- **A key typed into the Command line by mistake no longer reaches the log** when the reach card's **Recheck** (or anything else) adds a sentence to the refusal in the status bar; Recheck now shows the check's own sentence.
- **A name or typed value that holds `‹` or `›` can no longer end its name span early** in a diagnostics bundle made without names; the name of a file saved with `diagnostics.save` is left out of such a bundle too.
- **Simulate path logs the start of its run**, as every other run of the window does.
- **The window's own handling of `open`, `recent.open`, `simulate` and the assistant's commands gives the engine's refusals first** (a misspelt argument is no longer ignored: `simulate colisions=false` used to run with the collision check) and writes the engine's log lines; a menu command refused while a backup edit runs, and a background edit whose result went stale, are logged too.
- **A command typed in other letters** (`Collision.Matrix`, `IO.Answer`) with a backup open is no longer run on a copy of the backup that is then thrown away.
- **An AI application's changes are asked about as they should be:** changes to the simulated I/O (`io.signal.add`, `io.at`, `io.answer` …), to the RobotWare the program is checked for, to which paths `main` calls or what a path calls, and the configurations `reach.check apply=true` pins to a station's targets are now shown on the change card in Ask mode and refused in Plan mode, instead of running at once.
- **The automatic answer set while a background backup edit runs** is kept when the edit ends.
- **A read by an AI application or the local API** (`io.trace`, `io.value` …) no longer drops the station's last run, its playback and its collision report.
- **A failing station backup command sent by the local API or an AI application** no longer drops the lines typed in the Command line meanwhile.
- **The collision check after a station run:** an AI application's run made while a check runs waits and is then checked; a run asked for with `collisions=false` drops a check still waiting for an earlier run; a run that stops on a program error is checked everywhere (engine, window, AI applications), and the error says what the check found; `simulate speed=…` typed in the window is checked in the background, never inside the call.
- **A uv download over its size limit** says "larger than … MB" instead of "stopped".
- **The download for the managed Python can work on macOS and Linux.** GitHub answers the release address of uv with a redirect to another host, and only Windows' transport followed it, so installing the managed Python could not succeed off Windows. Now no transport follows a redirect by itself on any system; the download follows up to 5 redirects itself, one request per hop, so the network guard checks and records every host the file really comes from (`net.report` shows them). The real download has still not been run on any system.
- **`backup.restore open=true` builds the restored station once** (it was loaded twice: once for the restore's notes, once to open it).
- **Text typed by mistake no longer reaches the log.** A line the engine refuses because its first word is no command, or because a word of it is no argument of the command (a key pasted into the Command line alone, a key with `key=` forgotten, a number, a part's name), put that word into the log, and so into the diagnostics bundle even without `names=true`. The log now keeps only what the engine knows of such a line (`(unknown command)`, `ai.key (provider, ?)`) and a fixed sentence in place of its refusal; the status bar still shows the refusal with the word, so the person who typed it sees what was wrong. With a backup open such a line is refused at once and starts no background task named after it.
- **In the window, `collision.check` with a misspelt argument is refused as everywhere else** ("collision.check has no argument wht= (it takes what, clearance, tip, bodies)") before the window's own "Run the program first: the check follows the last run." A collision check and the install of Python for extensions, started in the window, now leave the same log lines as every other command (the call, and its failure with the reason).
- **A key typed in a script or sent to `--serve` is no longer printed.** `--exec "ai.key provider=… key=…"` (and a script with that line) printed the key, and `--serve` printed the raw line of every request; both now show `key=••••`.
- **A function that calls itself very deep can no longer crash OpenStation.** A RAPID function called inside an expression that calls itself (or other functions) down to the call depth limit of 128 now always ends the run with "call depth exceeded 128 — unbounded recursion?", in debug and optimized builds and on small thread stacks; before, it could end the whole program with a stack overflow. A recursion that returns before the limit computes its value as before. Runs are otherwise unchanged (same log, times and trace).
- **A usage ledger, a saved chat or a provider's answer with a token count at the top of its range no longer stops the program** (the sums stop at the top instead of overflowing).
- **One damaged byte in the usage ledger or in the recent files list no longer empties the whole file:** only that line is left out. A recent files list of many thousand lines, or assistant settings with many thousand per-provider budgets, no longer take seconds to read.
- **Error messages about a station file, a JSON file, a typed command, a provider address or an AWS event stream** show the piece of input they are about in quotes, without control characters, and a long piece by its start and its length; a huge number is written in exponent form. A bad provider address now says why it cannot be read and never shows a key that was in it.
- **The Command line refuses `""` as a command name or as an argument;** a command whose name or argument name holds a space is written back in quotes, so it reads back the same.
- **An answer that broke off after its first words is no longer asked for again or handed to another model.** When a provider's stream ended with its last piece unfinished, the assistant took the words of that piece as not shown: it sent the same request up to five times, showing the same words each time, and with fallback models set another model then answered under them. Now the turn ends there with "the answer ended before it was complete".
- **Internal: the golden files' comparison on other machines is stricter with printed numbers** (nothing a user sees). A value a program printed or the length of a wait is held like every other number (0.002 plus 0.1 %); only the numbers the engine rounds for a reader may differ by one of their last printed place. A golden file whose test is switched off is now reported instead of skipped.
- **A damaged STL, OBJ or glTF file is refused with a sentence that says what is wrong and where,** never with the reading library's raw text. A broken ASCII STL now reads, for example, `invalid Stl file: line 2 of the ASCII STL file: expected 'facet normal' and three numbers, or 'endsolid'`, where it used to print the file's own bytes as an escaped list; a short binary STL says how many triangles its header states, how many bytes they take and where the file ends (inside a triangle, or after the last whole one). OBJ errors name the line of a bad `v`, `vn` or `vt` statement or of a line that is not text; glTF errors give the JSON line and column, the buffer or the validation path, never the file's quoted strings, and a binary glTF cut short says which header it ends in (the file's, the JSON chunk's or a BIN chunk's). Found by the nightly fuzz job.
- **STEP, SAT and Part 21 messages stay short:** very large numbers are shown as `1e308`, not as 309 digits; long or unprintable words from the file are described ("a word of 412 characters") instead of quoted; and when no face is readable, the reasons are listed up to a readable length followed by "and N other reasons".
- **Typed RAPID is kept when a command changes nothing.** With a controller backup open, a command typed in the Command line that changes nothing (`select`, a view) cleared RAPID typed in the text tab (or a move form filled in) but not applied. Only a command that edits resets those fields now; Play/Pause, Rewind, the slider and the Go buttons, which now run as commands, keep them too.
- **A package restore restores the bytes it checked** (backup library). It used to check the package against its manifest and then copy the files again, so a file changed in between was restored unchecked; now each file is read once, checked, and those bytes are written.
- **Internal: the virtual controller's golden files hold on every system** (nothing a user sees). They pinned every number of a run to the last bit, which is true only on the machine that wrote them: 52 tests failed in CI on Windows and Linux. Now that machine holds them exactly (it is recorded by a fingerprint of its floating-point library), and every other machine and an optimized build compare text and whole numbers as they are and other numbers within 0.002 plus 0.1 % of their size; each sampled trace has a summary (lowest, highest and travel per axis) that other machines compare instead of its fingerprint. No golden number changed: the 99 files gained their summary lines and nothing else. CI prints how far each system's numbers are from the files.
- **STEP round faces no longer have a straight chord cut across them.** A round face that goes all the way round its axis (a fillet ring, a sphere zone, a sphere cap) is opened up along a line for meshing, and that line was drawn as one straight segment: on a public NIST test part's fillet it ran 1.29 mm inside the surface, on a hemisphere 2.9 mm, on a sphere zone 5 mm. Every triangle and edge of sphere and torus faces now lies within 0.05 mm of the true surface; on a very large sphere or torus (a turn radius above about 330 mm), where OpenStation's smallest step of 2 degrees already leaves more than 0.05 mm, within 4/3 of what that step leaves (about 0.10 mm at 500 mm, 0.35 mm at 1 700 mm). A spline face closed round its axis is followed as before by its edges' chords (within 0.05 mm) and its triangles' middles within 4/3 of that.
- **A MoveAbsJ end pose drawn for a backup, and the start of a MoveL that auto-configure follows from a MoveAbsJ, now include the robot base.** Both ignored it and were wrong on any cell whose base is not at the world origin.
- **Writing a backup or restoring a package never reuses or deletes what was already there.** Exports and restores stage into a fresh sibling (`.<name>.partial-<pid>-<n>`, or `.<name>.ostmp-<pid>-<n>` for whole-file writes). Before, a `<name>.partial` that already existed was written into and then deleted on failure (folder export, `.tar` export) or deleted up front (package restore).
- **Writing a controller backup as a `.tar` into a folder that does not exist yet** creates the missing parent folders first, as a package restore does (it used to fail with "not found"; a folder export already did so).
- **Package verification no longer follows links.** A symbolic link or junction anywhere on a listed path, as the manifest or as the label `PACKAGE.txt` is refused ("... is a link; packages hold plain files only"), so a restore never copies what a linked label points at.
- **The RAPID parser no longer loses memory on every parse.** Every parse (each build of each module, each check in the editor) kept about 2 KB of memory until the program was closed: the parser's grammar held itself alive. Found by the nightly fuzzing job; fixed, and a new test counts live allocations over 200 runs of parse, check and lowering.
- **The tool's angular acceleration at a sharp reversal.** At a fly-by point where the path turns nearly straight back (by more than 150°), the tool's angular acceleration now stays within the planning value. It could reach up to 1.94 times that value there (about 1 random path in 2 900 of the planner's property test). With a low programmed reorientation speed the tool could also turn up to 4 % faster than programmed at such a point; that is held now too. Paths with such a point take a few milliseconds longer; every other path is planned exactly as before.
- **STEP cone faces through the tip read cleanly.** A cone face whose boundary runs through the cone's tip (two half cones meeting along lines to the tip, or a seam line up to it, as CAD exporters write countersinks and drill points) used to put the tip at a random place in the face's parameter plane: the face's triangles overlapped (the import said "N face(s) have degenerate boundaries; their shading may show overlapping triangles"), and a cone with a seam line to its tip had cracks. Zero-area triangles at a cone's tip are no longer kept.
- **A broken part file can no longer crash or hang the import** in these cases, all found by the new malformed-input tests: a glTF buffer whose file name does not decode to UTF-8 (a crash in every build); a glTF primitive whose POSITION names a missing accessor (a crash in every build); a GLB with a broken header length, accessors with count 0, wrong element types, strides or out-of-range offsets; an OBJ face index far outside its lists; a SAT loop whose coedges run in a circle (now refused at once instead of after a million steps); STEP or SAT geometry placed absurdly far away (radius or coordinate around 1e308), which made the import run forever.
- **`TRYNEXT` never runs a branch whose condition failed.** When the error happened in the condition of an `IF`, `ELSEIF`, `WHILE`, `FOR` (its bounds) or `TEST` (its subject), `TRYNEXT` now stops the run with "TRYNEXT after an error in the condition of an IF, WHILE, FOR or TEST statement is not supported yet (the next instruction would run a branch whose condition was never evaluated)". `RETRY` of such a condition works.
- An assignment to an optional parameter that was not passed no longer makes it present: it raises `ERR_NOTPRES`.
- **Deep RAPID nesting no longer ends the program** (found by the fuzzer). Lowering a module nested about 500 levels deep (inside the parser's 512-level guard) overflowed a 2 MiB thread stack in a debug build. Checking and lowering now run on their own large-stack thread, like the parser, whatever thread calls them.
- **The RAPID formatter keeps a space between a dot and a number** (found by the fuzzer). It wrote `p. 2` as `p.2`, which reads back as the name `p` and the number `.2`; a dot now keeps a space next to any number, broken numbers such as `2P` included.
- **The RAPID formatter keeps the line end after a string with no closing quote** (found by the fuzzer). It joined the next line onto the string, where it reads back as part of the string, so formatting a second time changed the text again.
- **STEP edges that do not fit their curve are refused with the distance.** An edge on a B-spline curve or polyline whose end point is not on that curve is refused ("edge #40 has a vertex 2.000 mm off its curve #33"), and so is a closed edge on a curve that does not close ("edge #40 is closed, but the ends of its curve #33 are 1.000 mm apart"). Before, such an edge was drawn with stray chords. A closed edge may start anywhere on a curve that closes to within the file's accuracy.
- **The same STEP file always gives the same triangles.** Curved faces could come out slightly different from one import to the next.
- **`open` and `recent.open` run in the window refuse a file that fails to load at once**, with the status bar's sentence, as they do without a window. They answered as if it had worked. (A file read in the background still answers at once; its own failure shows in the status bar when the read ends.)
- A file whose name holds `{}` no longer garbles the import error sentence in the status bar or the `import` command (the reason used to land inside the file name).
- Assistant: servers that speak the OpenAI Chat Completions format (Ollama, LM Studio, gateways) no longer merge two tool calls into one when they send each call whole in its own chunk without an `index`; an `index` given inside `function` (the call shape of Ollama's own API) is read; a tool's name is no longer doubled when the server repeats the whole name in every piece.
- **Vertex and Edge midpoint snaps take the face the preview outlines.** A click now takes a corner or an edge of that face. Before, the click looked only at the one triangle under the pointer, so Edge midpoint could land on the middle of a diagonal that exists only because the face is drawn as triangles, and Vertex could land on a point inside the face, while the preview showed the whole face. This holds wherever a point is picked in 3D: the Place tool (station and backup), Measure, Place point to point and Align's Pick in 3D.
- **The caret line of a RAPID diagnostic** (`rapid_check`, `Diagnostic::render`) stands under the right character on tab-indented lines (the pad repeats the line's tabs), and is as wide as the characters it underlines, not their bytes (`"Ω"` is underlined by `^`, not `^~`).
- The message for `\Break` / `\Continue` read with RobotWare 8 reserved words no longer changes when the program is formatted: it names the word (`'\Continue' cannot name an argument …`) instead of quoting the letters as written, which the formatter upper-cases.
- A slower move after a faster one no longer carries speed into its start.
- Dev flag: `--demo-menu hide` right-clicked a move of the demo path instead of the plate and never finished; it now picks parts only.
- **Select its targets** now selects all of them (Properties shows the
  batch section for every target, as a box selection does); it focused
  only the first.
- **Dragging several paths** onto a path calls all of them (it called
  one); several targets dragged onto a path or move all become moves;
  several moves or steps all move (Ctrl copies). Station and backup, one
  undo step.
- `robot.to` with a list naming several targets is refused instead of
  taking the first.
- **Turning many of a backup's targets about their own axes froze the
  window**: each target was written and the program rebuilt on its own
  (6.7 s for 100 targets in an optimized build). Now one write and one
  build for all (71 ms for 100), in the background with a progress bar.
- **Align could not pick a target or a work object in 3D** — only a point
  on a part's surface. It now takes the target's or work object's own
  frame under the pointer (the station's and a backup's).
- **Repeat path was gone with a backup open** (the ribbon slot showed
  Configure instead); it is back in both modes, in the ribbon and every
  path's right-click menu.
- A backup's batch speed/zone/type edit from Properties skipped the undo
  history's bookkeeping; it now goes through the same edit as the menus.
- A script saved with a byte-order mark (Notepad, PowerShell) failed on
  its first line.
- **Shift+click did not select a range in the trees**; only Ctrl worked,
  on some rows. Every tree now selects like a file list (see Added).
- Three symbols that showed as empty boxes (two arrows in MoveC rows, a
  cross); the glyph test now checks every string in the interface's code.
- **Paths & targets tree rows could not be expanded or collapsed** (the
  pointer showed the move cursor): the drag handle over each row took the
  click. Rows now click and drag on one response — a click on the triangle
  (or a double click) expands or collapses, a click selects, a drag moves.
- **Floating bars over windows**: the 3D view's Selection and snap bars
  drew over open windows; they are now in the windows' layer.
- **A controller backup opened in a different-looking window**: the
  panel's tabs were in another order with an extra Backup tab and it opened
  on Simulation; the Browser's tab was "Program" with modules first and
  their routines folded away; a banner sat over the 3D view; Sync to RAPID
  left the ribbon and an Auto-configure column pushed Export .tar off a
  1280-pixel window. Now a backup uses the station's window: Properties,
  Geometry, Program, Simulation, Robot in that order (its writing back is
  Program ▸ Backup, its I/O Simulation ▸ I/O), opening on Properties; the
  Browser's **Paths & targets** lists every routine as a path with its
  numbered moves (open when the task is small) and the targets under their
  work objects, the modules after them; the 3D view has no banner; the
  ribbon has the same groups and width.
- **Some interface texts showed a box instead of a character**: the
  interface font has no `▸`, `→` or `●`. Menu paths in messages now read
  `Program > RAPID`, a call loop reads `Path_10 > Weave > Path_10`, and
  the backup's target list paints its reach dot. A test now checks every
  character of the interface texts against the bundled fonts.
- **Scripted verification runs** (`--demo-menu` with pointer steps) no
  longer lose their pointer to the real mouse when the window opens under
  it.
- **The Geometry tab fits a 1280-pixel window again** with Align added:
  its View group keeps Fit (display modes and views are on the View tab and
  the 3D view's right-click menu).
- **Copy and paste with other programs did not work**: the app was built
  without a system clipboard, so text copied in OpenStation stayed inside
  it and text copied elsewhere could not be pasted into its fields. On
  Windows OpenStation now uses the Windows clipboard.
- **The ribbon's Home tab no longer runs off a 1280-pixel window** and
  keeps one height with a backup open; the side panels' tabs stay on one
  line (a smaller size when the panel is narrow); Undo and Redo have their
  own icons.
- **`openstation.cmd` failed to build ("could not find `curves` in
  `station_model`" and 11 more) after source files were put back with
  older dates.** Cargo decides what to compile again by file dates, so a
  file restored with a date older than the last build (unzipped, restored
  from OneDrive or a backup, copied with its dates) looked unchanged and
  the build kept the old compiled code. The Windows launcher now records a
  SHA-256 of every file under `crates\` after each build attempt (per
  profile, in the build folder) and, before the next one, compiles again
  every package with a file whose content changed while its date did not
  move past that record (`cargo clean -p`), saying which files and
  packages. `doctor` reports such files (row `sources`). Source files are
  never changed. `openstation.sh` has no such guard yet.
- **The robot now takes a station target's orientation, not only its
  position.** A station target was stored with Z out of the surface and
  the robot put its flange on the target turned 180° about X, so the
  robot's frame was flipped against the target's (Y and Z reversed).
  A target is now the tool frame itself, as a RAPID robtarget is: the
  TCP lands on its position and orientation, X on X, Y on Y, Z on Z
  (`robot::flange_pose_for_target`). Station files are version 3; files
  of versions 1 and 2 load with their targets turned, so they generate
  the same RAPID as before. Backups were already right.
- Reversing a path keeps each target's zone with the target, so a stop
  point stays a stop point.
- **Targets placed by clicking now give a tool that points into the
  surface.** Before, the program wrote a placed target's tool frame turned
  over, pointing out of the part. Targets placed in older saved stations
  keep their old orientation: place them again.
- Short lists inside a long side panel (the Run tab's routine times and
  log, the export report, and others) could collapse to a sliver near the
  bottom of the panel. They now keep their height.
- Arrows in the backup change report and edit log ("→") showed as empty
  boxes: the UI font has no arrow glyph. They now read "to".
- Text that pointed at panels that no longer exist ("under Objects",
  "Place targets") names the Browser, Properties and the tools instead.
- The target pose editor (backup Edit tab) hid its Z field at the side
  panel's default width, and its width pushed every later label past the
  panel's edge (egui widens a layout to its widest child inside a
  sideways-scrolling area). Labels now sit above X/Y/Z fields, panel text
  wraps at the visible width, and the station-mode panel defaults to
  340 px.
- `kine::ik::quadrant`: an angle a hair below a quadrant boundary
  (floating-point noise, e.g. axis 4 at −1e-12 rad for a tool pointing
  straight down) counts as on the boundary, so `cf4`/`cf6` no longer read
  −1 for an axis at 0°.
- In a narrow window (640 px) the right panel slid over the 3D view and
  the status line ran into the drop hint: the right panel now scrolls
  sideways within its width, both side panels are capped at a share of
  the window, and the status line truncates (the drop hint shows from
  1100 px).
- The 3D view could stop drawing station meshes (the robot vanished after
  opening a backup): when egui discarded a layout pass, the one-time mesh
  upload went to a paint callback that never ran. The viewport now skips
  passes egui will discard.

### Changed
- **Preferences is a window of pages (M0).** The settings were one long column in a narrow window; Preferences now lists its pages on the left (Appearance, 3D view, Mouse and keyboard, Measuring, Automation, AI providers, Skills and memory, AI applications, Developer) under a search box that finds a page by the names of its settings, and shows one page at a time with its settings in groups, in a larger window that can be resized. The buttons that lead to a setting (the assistant's Providers, Models and AI applications, View ▸ Lines ▸ More…, the verification scenes) open its page. Group names that repeated their page were renamed (Local API, Extensions, Units and decimals, Assistant and providers, Connection (MCP), Skills, Memory).
- **File > Open sample cell and `--sample-cell` run `sample.open name=cell`** (they had no engine command before). The File menu's "Sample cell" row is now in the File > Open sample submenu.
- **File > Export geometry, the program package of Program > Export and the backup's Write backup run through the engine** (`export.geometry`, `export.program`, `export.backup`), as the Command line does; `export.backup` typed in the Command line now also fills the Export tab's change report.
- **A call of a path keeps its place among the instructions around it.** A call dropped, moved or pasted after an instruction of the same path (with no move between them) used to jump in front of the instructions at that place, in the tree and in the RAPID; it now stays where it was put. A station with such a call is saved as format version 8.
  - Reverse: the calls and instructions that run at one target run there the other way round as one sequence (a call and an instruction at one place used to keep "calls first").
  - An instruction row that ends in a comment (`Set do1 ! on`) gets its `;` before the comment (it was added after the comment), and a row that is a whole `IF … ENDIF`, `WHILE … ENDWHILE`, `FOR … ENDFOR` or `TEST … ENDTEST` gets none (one was added after its last word). A row of several lines is written with every line at the routine's depth.
  - `path.main` (the "called from main" tick) refuses a trap routine with the reason ("main cannot call trSensor: a trap routine runs via CONNECT and interrupts, not by calling it") and changes nothing, also for the other paths named with it. Deleting a path with its calls, and removing the calls of a path, count every call a `main` as written makes of it. Both can show only with a version 8 file written by hand until Code to station reads statements.
- **A chat's context window prefers what the provider reported for its model** over the price table (the provider's own `context_window` setting still comes first).
- **Keeping or forgetting an AI provider's key no longer holds the window:** **Keep the key** and **Remove** in Preferences ▸ AI providers, and `ai.key` / `ai.provider.remove` typed in the Command line or sent by the local API, ask the key store in the background (on macOS and Linux a locked key ring can wait up to 60 s for its unlock dialog). The provider's row says "keeping the key in the key store…" (or "forgetting …") meanwhile; the status bar shows the task with Cancel, which works until the key store is asked. One key-store write at a time, after any read of the store still running; the commands after it wait for it. Without the window they work as before.
  - macOS and Linux: with two OpenStation programs open, a sign-in that one of them renewed or ended is the one the other reads (it no longer renews with a record it remembered, which failed with refresh-token rotation and asked to sign in again).
- **An AI application's call that names a file** in an argument that takes one (`simulate log=` / `report=`, `perf.orbit out=`) asks the user first in every mode, as the File commands do; the same call without the file keeps its old rule.
- With a station that runs its code, **Synchronize to RAPID asks** before it writes the code again from the paths.
- A build failure of a run says "the program's RAPID does not build (n error(s))" (it said "generated", which is wrong for code as written). The diagnostics bundle's program row describes what the station runs and ends with "; runs its RAPID code as written" or "; runs the code its paths generate". A `simulate` whose `log=` or `report=` file cannot be written fails with the run's sentence and the collision check's result in front of the write error.
- **`view`:** a side that is not one (`view view=diagonal`) is refused with the sides there are, where the window took a picture as it is; the tool's list of sides holds `bottom` too (the window has View ▸ Bottom); its description no longer says it needs the window. The window's log says the colour format it draws into ("graphics: window colour format …").
- **The Assistant's code blocks keep their lines** and scroll sideways in a narrow panel, instead of wrapping.
- **`--tab`** shows the same tab for a station as for a backup (`export` is a backup's only).
- **A station's robot without a tool is checked without a stand-in tool.** The collision check no longer puts a 50 mm stub on the flange of a station robot that has no tool mounted: its TCP is then the flange, so the stub sat inside the part at every target on a part and reported collisions that are not there (the demo station that opens at start reported 3 on every run). The base and the links are checked, nothing beyond the flange, and, as for a tool's tip, the last 5 mm before the flange's face (where the TCP is) are left out (`tip=` sets it; a tip that would leave nothing of the last link is refused). The demo's run now reports no collision, so the status bar keeps the run's sentence and the panel you were on stays.
  - An opened backup keeps the stub while no station tool is mounted (also a station file that links a backup): its moves name `tooldata` the check does not read.
  - On a station whose robot has no tool, `bodies=tool`, `tool0`, `a=tool` and the like are refused with the reason ("tool0 names no collision body here: no tool is mounted on the station's robot, so the collision check has no tool body (the TCP is the flange): ..."), never answered "clear". The Collision matrix shows no Tool row there; `collision.matrix` lists no pair of the tool (a pair set while a tool was mounted comes back with the tool).
  - `--demo-menu io` runs a plain `simulate` again: its collision check runs and finds nothing, and the I/O tab stays.
- **Preferences never waits for the key store.** The AI providers page reads whether a key is kept on a thread of its own, on every system. While the store is being read the row says "checking the key store"; if it cannot be read (no `secret-tool`, a locked key ring) it says "the key store could not be read; it is asked again when Preferences opens or a key is kept", with the store's reason on hover. A failed read is asked again only when Preferences opens again or a key is kept or forgotten, never on a frame by itself. On macOS and Linux each read starts a program (`security`, `secret-tool`), which may wait for the key ring's unlock dialog; Windows takes the same path with Credential Manager.
  - With "Use the assistant" on, the kept keys are read once at start, in the background, so the Keychain and Secret Service stores remember them before Preferences or a chat asks.
  - The key field's tip names the store of each system: Credential Manager on Windows, the Keychain on macOS, the Secret Service on Linux.
- **A request to an AI provider is never sent on to where a redirect points** (on Windows it was, with its key header). A provider address that answers with a redirect now ends the turn with "the provider's address redirects to `<host>`; nothing was sent there; correct the provider's address in Preferences (HTTP 302)", and no fallback model is asked. Sign-in requests on Windows no longer follow a redirect either, as they never did through curl on macOS and Linux.
- **A backup's runs now carry its `EIO.cfg` signals with their types** (and `-Default` start values): a program that writes an input, or uses a signal of another type than the instruction takes, now stops with the virtual controller's error where it ran before; `io.signals problems=true` lists such signals beforehand. Names missing from `EIO.cfg` still run, with a note in the log.
- **The automatic answer to waits is changed in the I/O tab only.** The Run tab (a station's and a backup's alike) shows it on one line with **Change in I/O**; a backup's Run tab no longer has its own check box and seconds field, which put back the value the backup was opened with over a change made in the I/O tab, and over its undo.
- **In the window, `backup.create`, `backup.verify` and `backup.restore` run in the background** with progress and Cancel in the status bar, wherever they come from (menu, Command line, local API, AI applications); commands queued after one wait for it. Cancel before anything is written leaves nothing written; Cancel after a restore wrote its folder keeps the folder and does not open it. Scripts, `--exec` and MCP without a window run them as before.
- **The launchers' `pack` builds the optimized app first**, with the git commit in it, and then writes the transfer archive, so the packed program names its commit (`openstation.cmd pack`, `sh openstation.sh pack`). When that build fails (for example because OpenStation is running from the optimized build, which Windows will not let the build replace) or cargo is missing, `pack` says so and still writes the archive, with the sources only. The automatic packing after a build builds nothing and leaves the commit out. Everyday builds never carry the commit, so a new commit never makes them compile the app again; the first everyday build after a `pack` compiles the app crate once.
- **The assistant is off for a new installation** until "Use the assistant" is switched on (Preferences ▸ AI providers, the Assistant panel or `ai.enable`). A settings file written before the switch existed, beside at least one provider set up, starts with the assistant on.
- **The transfer package carries a station backup.** `export.package` (File ▸ Export transfer package…) now writes `station.osbackup` in place of `station.ostation` (label "format 3"): with a backup open, the controller backup itself goes with it; `backup.restore` restores it.
- **Collisions report contact times, not sample times.** The Collisions hint no longer says "The robot's arm is not checked."; times are the moments a contact begins, not the times of the samples; the 2000-position stride of the old check is gone. A part the old line missed can now be reported (the tool's body grazing a block it passes beside).
- **AI applications and the assistant give one file at a time.** The tool layer refuses a list of several files for any file argument (open, import, save, the exports) instead of joining it into one odd name; a list of one is that file. In the command text of `export.package`, `path=` given twice is refused, and so is a value that reads as several absolute paths joined with commas.
- **Closest approaches give the first moment of a held minimum.** In the Run tabs' list, `motion.singularities` and the run report, when a move stays at its closest distance to a singularity for a while (for example the wrist centre keeping its distance from axis 1 through a vertical MoveL), the time shown is now the first moment that distance is reached. Before, it was the time of whichever sample happened to round lowest, which could be anywhere in that stretch and differed between a debug and an optimized build by up to 0.37 s. Distances are unchanged.
- **Earlier in main / Later in main act on every selected path** (they were disabled for several), and **Reverse** and **Called from main** on several station paths are one undo step (they were one step per path).
- **The "would wait forever" error says how to give the signal a value** (a scripted input, or the automatic answer). `InvertDO` now marks the time it changed its signal, like `Set` and `Reset`.
- **A backup's `WaitDI x, 1 \MaxTime:=t` with `t` below the response time (0.5 s unless changed) now times out** where the automatic answer used to end it: with an error handler that is the program's own recovery, without one the run ends with "unhandled error ERR_WAIT_MAXTIME". A wait whose `\MaxTime` is longer than the response time is answered as before.
- **Faster with large parts.** A mesh's bounding box is computed once when the mesh is made instead of on every frame (the scene radius, the Properties size row, the bounding-box display mode, the Move and Align windows and every pick read it); the edges drawn in the edge display modes are found by sorting instead of hashing and are kept with the mesh; a pick on a part of more than 2 048 triangles walks the part's triangle tree instead of testing every triangle, and finds exactly the same point as before. With the generated 1M-triangle torus on the optimized build the 3D view's median frame went from 12.4-13.9 ms to 7.7-8.2 ms (indexed) and from 62.6-71.3 ms to 36.3-36.9 ms (unindexed); its import from 0.364 s to 0.254 s (indexed) and 0.921 s to 0.656 s (unindexed). These figures were taken with more background load (other builds) during the "before" runs than during the "after" runs, so part of the gain may be the lighter load; they are not the acceptance check of the 1M-triangle budget.
- **glTF files without vertex indices are welded exactly on import:** vertices with exactly the same coordinates (bit for bit) become one vertex, so neighbouring triangles share their edges. Such a file now has as few vertices as an indexed one (the generated unindexed test torus welds back to its n² vertices: 60 000 become 10 000 at 20 000 triangles in the tests, and by the same rule 3 007 584 become 501 264 at 1M), the wireframe draws each shared edge once, and the face snaps see whole faces instead of single triangles. Nothing is moved or rounded; files with indices are kept exactly as written.
  - glTF vertices are transformed and copied once on import instead of twice (the node's matrix and the unit and axis conversion composed), so glTF coordinates can differ from before in the last bits of `f32`.
  - A large part's display edges and pick tree start building on a background thread right after an import and after opening a station (one thread for all the parts of an opened station), so the window no longer builds them itself on the first pick or edge display; a pick that comes before the build is done waits only for the rest of it.
  - `perf.report` shows the import's reader phases: read, parse, weld, convert, then add and draw.
- **Writing a controller backup into a folder goes through one restore engine:** the destination folder appears complete or stays exactly as it was, at every step. Every file is written, synced and read back before the folder is moved into place. The destination may now be an empty folder (before, any existing folder was refused); a folder with content is still refused, and the written folder holds the backup's files only. If a program holds a file open in a folder that must be moved, the write stops after a few short retries and says so.
  - In the backup library, restoring a transfer package works the same way: an empty folder may be chosen, a restored folder carries a small marker file, `.openstation-restore`, and only a folder with that marker may later be replaced by a restore. A restore interrupted by a crash or a power loss is undone or finished the next time OpenStation restores into the same folder, going by a journal beside it. Folders an interrupted restore left behind are named, never deleted on their own.
- **STEP parts with fillets and other round faces (tori, spheres) import much faster and with far fewer triangles.** A fillet of a public NIST test part that came out as 58 936 triangles (stopped by the triangle budget) is now 2 968; the whole part reads in 0.18 s instead of 1.2 s (debug build) and 29 ms instead of 206 ms (optimized build). Cylinder, cone and plane faces are meshed as before. B-spline faces keep their refinement rule (a chord test per edge), but a closed B-spline face whose cut line is curved now gets points along that line. Every plane, cylinder, cone and B-spline face of the two NIST parts is unchanged bit for bit.
- **Writing a controller backup into a folder, and verifying or restoring a transfer package, check every path before anything is written:** no `..`, drive letters or leading `/`, no `:` (Windows alternate data streams), no characters Windows forbids (`\ < > " | ? *`, NUL, control characters), no name ending in a period or space, no reserved device names (CON, PRN, AUX, NUL, COM1-9, LPT1-9, also with an extension and with the superscript digits 1-3), no two names that differ only in upper and lower case, no name that would have to be a file and a folder at once, paths at most 240 bytes and 32 levels deep. A refused path is named with the reason, and nothing is written. Writing as a `.tar` is not affected.
  - Package verification reads plain files only, with caps of 1 GiB per file and in total and 50 000 files.
  - Reading a controller backup folder counts the bytes really read (not the size the file system reports) and counts folders toward the 50 000-entry cap; a `.tar` given as bytes is capped at 1 GiB and at 50 000 members.
  - A refused file name or a bad manifest line longer than 96 characters is shown by its start and its length, so the message stays short (a path 10 000 folders deep used to give a sentence of 20 000 characters). The malformed-input harness (developer tooling) now takes a package refusal that names the entry (`entry "<name>" is not a safe file name here (why)`) as saying where, and refuses any package error longer than 600 characters; with the older wordings only, two of its package tests failed once the new checks were in.
- **Opening a `.ostation` larger than 1 GiB is refused** with a message instead of being read into memory. The program package `.tar` (Export program) is written through a new atomic file write.
- **Spending per model that ran.** When Anthropic's server-side fallback hands a turn to another model, the turn is now one ledger entry per model, each at that model's own prices (from `usage.iterations`). Before, the whole turn was priced at the model that answered.
- **`Retry-After` as a date is honoured.** A `Retry-After` that holds an HTTP date (any of the three forms HTTP allows) is now honoured, at most a minute, like the seconds form. A date that is already past by this computer's clock (a clock running ahead) is not read as "now": OpenStation waits its own 1, 2, 4, 8 s instead of sending every retry at once.
- **Pin needs text.** An answer that only called a tool has no Copy or Pin in its menu, and `ai.pin` refuses an empty note.
- **Cycle times change for every program with a zone between two joint moves.** Where the axes are the limit (fast moves, large turns of the wrist), not stopping usually saves time; an example from the tests: three `MoveJ` at v1000 with a z50 at the middle point take 1.549 s against 1.588 s with a stop point there. Where the programmed speed is the limit, the time stays: a joint move takes the straight line between its end points over the TCP speed (assumption A20), with a stop point at its end and with a fly-by point, so the zone changes the path only. A zone can also cost time: a large zone between a fast joint move and a much slower one (the fast move passes its half of the zone at the slower move's pace), and a corner whose two halves differ much in joint travel. Programs without a zone between two joint moves move exactly as before, sample for sample; only the notes in their logs can differ.
- **A joint move that cannot be planned is named.** The error reads `<MoveJ or MoveAbsJ> <target>: motion inputs must be finite with positive speeds` and points at that instruction (it was `joint move: ...`). In a chain of zoned joint moves it is the move whose own numbers the planner cannot take, not the first move of the chain. The one way a program reaches it today: speed data above 0 but so low that the time of the move is not a finite number.
- **The retry limit is the manual's.** At most 4 `RETRY`s in a row (was 64 per handler); the fifth raises `ERR_EXCRTYMAX` at the instruction that failed, which a handler can end with `TRYNEXT` or `RAISE`; a `RETRY` while handling `ERR_EXCRTYMAX` stops the run. The counter starts again when the retried instruction completes, at `TRYNEXT`, at a `RETURN` from the handler and with `ResetRetryCount`.
- **Errors inside an error handler stop the run**, as the manual says ("error ERR_DIVZERO (division by zero) inside the error handler of main reached the system error handler ..."). A `RAISE` with a number inside a handler stops the run too. A `RAISE` without a number still passes the handled error to the caller.
- **`TPWrite` prints as a controller does**: no space before the `\Num` (or other optional) value, and numbers in the standard RAPID format with 6 significant digits: `TPWrite "No of produced parts="\Num:=5;` prints "No of produced parts=5", `\Num:=1/3` prints "0.333333"; halves round away from zero (`\Num:=1234.125` prints "1234.13"). Conditional optional arguments such as `\Num ? p` are now honoured.
- **Broken part files are refused with a message that names the format and where**: the line, byte, entry, mesh, accessor, face or loop (or the face at fault is skipped). Error texts of the tar, SAT and Part 21 readers no longer show internal debug forms.
- **Run times of RAPID code that uses `AccSet`, `\V`, `\T` or `\Z` change**, now that the virtual controller follows them (see Added). A `\T` time is divided by the run's speed override (OpenStation's choice). A move timed beyond the run's time limit is refused before it is planned.
- The old one-time run-log note "path passes the wrist singularity (axis 5 near 0°)" is gone. It fired only when axis 5 was within about 1e-8 rad of 0°, so in practice almost never; the new singularity notes fire per move and per kind. A run that starts a `MoveL` with axis 5 at 0° (the home posture) now gets a per-move wrist note.
- **Import errors name the file.** The `import` command answers a file it cannot read with the same sentence the window shows, `Import of <path> failed: <reason>` (for example `invalid Stl file: ...` or `cannot read the file: ...`), instead of the reason alone. Its help line lists glTF beside STEP, SAT, STL and OBJ.
- The message when a click or a command finds no surface reads "No surface there to put a target on (a hidden part is not hit)."
- The IRB 4600-40/2.55 is drawn with the generated link shapes of the catalog instead of the hand-placed ones.
- Anthropic: ten models now take `fallbacks: "default"` (was five), matched by exact name. An earlier assistant turn goes back to the API exactly as it came (thinking with its signature), also when the chat has since moved to another Claude model.
- **Linear and circular moves slow down only where something holds them back.** A short pass near a singularity, a tight corner or a sharp turn of the tool slows that stretch; the rest of the path keeps its programmed speed. Before, one axis at its speed limit slowed the whole blended chain by one factor.
  - Tight corners and small arcs run slower than programmed, so that turning plus braking stays within the planning acceleration (OpenStation's model, A-M3-1). A 90° z10 corner runs at about 280 mm/s.
  - The tool's angular acceleration stays within the planning value, also where the path speeds up or brakes while the turning rate changes. Corners between moves that turn the tool at different rates no longer dip in speed.
  - A zone on a point where the path turns straight back on itself is now a stop at the zone's edge (it used to reverse at full speed), and the run log says "zone run as a stop point" for that move in place of "fly-by". When two such zones would take all of the move between them, both points run as stop points (A-M3-13).
  - Run log: a move that an axis speed limit held back ends with ", held back by joint speed +0.84 s" (the time it cost that move). The old ", joint-speed limited x1.23" on the last move of a chain is gone. When the whole path still had to be slowed for an axis (a pass very close to the wrist singularity, or a jump to another arm configuration), every move of the chain carries the note with its own share.
- **Cycle times of blended runs change.** They are mostly shorter where a chain used to be stretched as a whole, and longer through tight corners at high speed. With reorientation there is no more dip at such corners, and a little more time where the path accelerates inside a reorientation zone. Measured by the package over 998 random blended paths, the reorientation step alone took the total path time from 22 120.9 s to 21 834.9 s (measured before its last fix for arcs, not measured again). Results that pinned the exact time of a blended run will differ.
- **`zonedata` must carry its reorientation sizes.** A fly-by zone value with fewer than five components, or with a negative `pzone_ori` or `zone_ori`, now stops the run with a message that names the component (for example `zone: zonedata.pzone_ori must be a non-negative radius in mm, got -40`). Before, two components were enough.
- **Display changes can be undone, and they act on every selected part.** A part's display mode, Hide / Show, opacity and colour are undo steps (one step for everything selected) and count as unsaved work, since they are saved in the station file; the global mode stays a setting of the view. Right-click **Display**, **Hide** and **Show only**, Properties ▸ Display and the Browser's Visible box act on every selected part when the part clicked is one of them (they changed only one before). Where the selected parts differ, Properties shows **(mixed)** for the mode and a half-ticked Visible box. `object.hide` and `object.show` are undo steps.
- The local API's port now also speaks HTTP for MCP (`POST /mcp`). Any other HTTP request there is refused with an HTTP status (404) instead of a JSON line. As before, nothing reaches the window.
- `--serve` also serves MCP, with the headless rules.
- Renaming one thing goes through the same checks as many: a name RAPID
  reserves (`ENDPROC`), the name of a RAPID instruction, function or data
  type (`MoveL`; OpenStation's choice), `main` for a path and names in
  use are refused everywhere (before, a station path could be renamed to
  `MoveL`). The small Rename window is now the Rename window above; the
  path tree's own unused rename field is gone.
- Picking a backup's work object in the tree makes it the one thing
  selected (the earlier selection is cleared), so F2 and the slow click
  rename it and nothing else.
- **Ribbon** — Geometry ▸ Measure is one large Measure button (the kinds
  are in the Measure window and the 3D right-click ▸ Measure menu); the
  Geometry tab's View group left (it is on the View tab); View ▸ 3D view
  has a Gradient toggle and Fit instead of Gradient / Plain. The
  "In frame" of teaching is the station's work frame, kept in the station
  file.
- **Tidier Properties** — one card per thing: kind, name and Rename… on
  top, a short table (placement, size, scale with a Units menu; a backup
  target's declared in / used by / frame · tool / configuration / reach /
  hole), then its actions; less used sections start closed. The 3D
  view's part menu has one Program a plate (on the face clicked) and no
  repeated entries. Preferences scrolls when taller than the window;
  theme and trace choices sit in rows.
- **Speed** — `openstation.cmd` / `openstation.sh` start the app from an
  optimized build (`--debug` for the quick-to-compile one): 7–10× faster
  at everything. Deleting, reversing and deleting with calls are one
  edit and one build for any number of a backup's targets, moves and
  routines (50 targets: 22.8 s → 0.46 s unoptimized, 2.7 s → 0.055 s
  optimized). Every command that edits an opened backup runs in the
  background with a progress bar (not a fixed list any more). The
  orientation optimizer's turn map and the reach pre-check use every
  core. A plate program plans its path once, not twice.
- `object.delete` of several parts is one undo step.
- Ribbon Home: Path programming makes paths (… Plate, Repeat path, Work
  object, Optimize); Program runs and checks them (Run, Export, To RAPID,
  Reach check, Configure) — the same buttons with a backup open.
- The trees' and the 3D view's right-click menus are the per-kind menus
  (nothing was removed; the paths' and moves' items gained Type of every
  move, Move…, Repeat…, Optimize…, Auto-configure, Duplicate…).
- The Repeat path window opens beside the 3D view, so its preview stays
  visible.
- The target Position & offset card, the multi-selection's offset grid and
  tool buttons, and a backup target's pose fields and nudges are replaced
  by the Move window (Properties shows the pose read-only and the Move
  button). The Align window is the Move window's second tab.
- The backup ribbon's Auto-configure button reads **Configure** so the
  ribbon fits.
- The robconf written into a station program's robtargets is now the
  configuration the robot arrives in when the program is walked from home
  in the order it runs (joint moves to the nearest, linear moves followed),
  or the one given to the target; before it was chained through the
  targets in the order they were declared. The written program and the
  reach check agree.
- The backup Export tab, the Export window and the Open path window pick
  paths with file dialogs instead of typed paths (Open path still accepts a
  pasted path).
- The backup's "Edit" tab is now "Properties" and shows a station part's
  or target's properties when one is selected; the robot's joint panel
  moved to a "Robot" tab; the old Display panel's settings moved to the
  View and Tools menus and the toolbar. The drop hint moved from the
  status bar to the empty Properties panel.
- The TCP trace skips samples closer than 2 mm to the last drawn point, so
  hour-long runs stay cheap to draw; the drop hint names backups too.
- M1: with a RobotWare 5 or 6 target, a program may use `Break` as the
  breakpoint instruction and `continue` as a name, as those releases allow.
  RobotWare 7/8 targets, and "any RobotWare", still reserve BREAK and
  CONTINUE. The `\TLoad`
  argument is now verified against the RobotWare 6 manual. The corpus
  (100 files) states the RobotWare releases each file is written for.
- M1: the RAPID toolchain is verified against ABB's *RAPID kernel* manual
  (3HAC098388-001 rev C, RobotWare 8.3). Every language rule now cites its
  section, and the decision log records what was confirmed, what was
  corrected and what stays open.
  - **Lexer:** the manual's exact 59 reserved words (`BREAK` and `CONTINUE`
    added; `TASK` is no longer reserved), accented ISO 8859-1 letters in
    names, prefixed integers (`0x1F`, `0o17`, `0b101`, `0d42`), and clear
    errors for out-of-range numbers and numbers that run into a name.
  - **Parser:** BREAK / CONTINUE, ALIAS types, TASK data, named arguments
    (`Signal := do1`), conditional arguments (`\Speed ? speed`), and the
    32-character name limit. A missing ENDIF, DO, TO, ':' or ENDPROC is
    now reported where it belongs, for example "missing ENDIF — an IF …
    THEN block ends with ENDIF (kernel §4.16) — found 'ENDPROC'".
  - **Checker:** new manual-cited rules for module and declaration order,
    persistent and constant initializers, loop-only BREAK / CONTINUE,
    handler-only RETRY / TRYNEXT, GOTO into a block, read-only FOR
    variables, CONNECT targets and argument access modes. Fewer false
    alarms: a dnum takes plain numeric literals, types declared in other
    modules are no longer compared, and a bad ALIAS is reported once
    instead of at every use.
  - **IR (ADR-008):** conditional arguments, alias types, and a documented
    AND / OR short-circuit contract for the future interpreter. BREAK and
    CONTINUE lower to jumps.
  - **Corpus:** 63 → 89 files. Each invalid file now states the error it
    must produce, and the test fails if the file is rejected for any other
    reason.
- M1: string-literal lexing corrected against the official manual
  (3HAC16581-1 rev J §3.57): `\\` embeds a backslash and a lone backslash is
  now a lexer error with an actionable message; `\xx` hex-byte escapes
  accepted (assumption A6). Motion/I-O/interrupt instruction signatures used
  by the corpus verified against the same manual.
