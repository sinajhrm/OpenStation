# M8 live checks: Claude Code as a real MCP client, a cloud provider and a local model - brief

**Packages:** M8-live (split below into M8-live-1, M8-live-2a, M8-live-2b, M8-live-3) - **Closes:** in `docs/milestones/m8-ai.md`, stage 1 "[ ] **Live check** with Claude Code on this PC as the client, with screenshots of the window during the run." and stage 2 "[ ] **Live check** with at least one cloud provider and one local model." - **Researched:** 2026-12-23 (no web in this pass: the Claude Code facts come from a documentation read done for the plan the same day; everything that must be confirmed at run time is listed under Assumptions)

**Reconciled with the plan 2026-12-23:** new brief written for the critic's uncovered items U1 and U2, already in line with the decisions of record (netguard purposes, `Spec.kind`, in-memory secrets through `with_store`, command ownership, scenario id SC-M8-14, CI now available, public-repository wording).

Read with: `docs/milestones/m8-ai.md` (stage 1 and 2 acceptance, sections 2, 3.3-3.7, 7, 8); `e2e/scenarios/SC-M8-01-mcp-server.md` and `SC-M8-02-assistant.md`; `docs/testing.md` before writing tests; `docs/plan/m8-s2.md` (assumptions A2, A11 that a live call settles); `docs/plan/m8-s5-extras.md` (A-S5-4); `docs/plan/m8-s6-everywhere.md` (netguard rules for `--api` / `--serve`, M8-ev2's `view.image`).

Which package closes which box: M8-live-2b closes the stage 1 box (with M8-live-1 and M8-live-2a in place); M8-live-3 closes the stage 2 box, and only when both a cloud provider and a local model have been run live.

## What exists

The app (crates/openstation-app):

- `main.rs`: `--mcp` (stdio; forwards to the open window when it takes MCP, else serves headless, main.rs:115-141), `--headless` (never the window), `--api-file <path>` (the window's connection file), `--mcp-window` (MCP on in this window for this run, main.rs:63-64, 410-411), `--api <port>` (local API for this run, main.rs:175-188; port 0 is accepted and means any free port, server.rs:158-171), `--smoke-shot <png>`, `--open`, `--sample-cell`, `--serve [port]` (headless local API + MCP, main.rs:142-164, 424-467).
- `mcpserve.rs::run_stdio` (mcpserve.rs:123-163): tries the bridge first; when the window does not answer it logs "the window did not answer ...; serving headless" and **serves headless silently** (mcpserve.rs:129-137). `window_api` reads `port` and `token` from the given file, else from the default `api.txt` beside the user's settings (mcpserve.rs:167-180). So an `openstation-app --mcp` started **without** `--api-file` while the user's own OpenStation runs with MCP on bridges into the user's own window.
- `server.rs::Server::start(port, file, wake)` (server.rs:164-213): binds 127.0.0.1, port 0 = any free port, writes `port = ...`, `token = ...`, `pid = ...` into `file` when given, removes the file on drop (server.rs:275-282).
- `ui.rs` startup (ui.rs:860-881): with `--api`, the server file is `file.or_else(crate::server::default_file)` (ui.rs:868), i.e. **without `--api-file` a verification window overwrites the user's real `api.txt`**. Verification runs (`smoke != Off`) keep settings, Open recent and process templates in memory (ui.rs:502-523), start no recovery/autosave (ui.rs:639-645), and simulate at once (ui.rs:1374-1385). `Settings::in_memory()` carries `AiSettings::in_memory()` (settings.rs:315, 342), whose keys live in memory only (assistant.rs:568-579).
- The `--smoke-shot` settling rule (ui.rs:2237-2285): with `--api` the shot is taken 1.5 s after the last client command, or at 30 s at the latest (ui.rs:2257-2260), then the window closes. A model's thinking pauses are longer than 1.5 s and a session is longer than 30 s, so `--smoke-shot` cannot record a live session.
- `ui/aiwin.rs`: each MCP job increments `api_served` and `api_last_t` (aiwin.rs:184-186); in Ask mode a change becomes a **change card** (Apply / Skip, plus a "trust this client until OpenStation closes" box, aiwin.rs:377-427), a question the client cannot ask becomes a **question card** (Answer / Cancel, aiwin.rs:428-479); `view` takes a picture of the 3D view (aiwin.rs:272-331). The MCP mode is `settings.ai_mode()` (aiwin.rs:192), set by `mcp.mode` (aiwin.rs:573).
- `agent.rs::hidden` (agent.rs:64-68): every `mcp.*` and `ai.*` command is kept away from AI clients, so a client can neither change its own mode nor approve its own cards. The local API (server.rs, a program with the key) can run them.
- `ui/console.rs::serve_api` (console.rs:248-281): local-API commands run in the window as typed ones (`run_call`, the window's in-memory settings in a verification run).
- `ui/context.rs::DemoPointer` (context.rs:537-665): scripted pointer events through eframe's input hook, waiting for named marks the UI lays out (`MARK_*`); today only built from `--demo-menu` at startup.
- "Save view image" (ribbon `Act::Screenshot`, ui/simview.rs:152-195) opens a Save dialog; it has **no engine command** yet. M8-ev2's table (m8-s6-everywhere.md:314) plans `view.image path=` ("window only; headless refuses as `view` does").
- `scripts/openstation_client.py`: the local-API client (Python, standard library). The harness below talks the same line protocol from PowerShell, so Python is not needed.
- Presets: `ollama` at `http://localhost:11434/v1` with model `qwen3`, `lmstudio` at `http://localhost:1234/v1` with model `local-model`, both Chat Completions, no auth, compact tool set (ai-core providers/mod.rs:342-359, 379-383); cloud presets `anthropic`, `anthropic-console` (token through Anthropic's `ant` CLI), `openai`, `gemini`, `openrouter`, `custom` (mod.rs:302-377).
- Engine: `ai.test` (commands.rs:1252), `ai.ask`, `ai.mode`, `ai.new`, `ai.stop`, `ai.continue`, `ai.compact`, `ai.chat.export id= path=`, `ai.usage path=`, `ai.budget chat_usd= ... chat_tokens= ...` (commands.rs:1262-1383).

Earlier live attempt (recorded in the stage 1 box): OpenStation was registered in the user's Claude Code at user scope with the user's OK (`claude mcp add --scope user`); the registered command answered a 2026-07-28 client (`server/discover`, 76 tools, approval asked, `overview`); Claude Code's own health check was skipped because the CLI did not trust the project folder; no Claude Code session using the tools was run. The user-scope entry has no `--api-file`, so if it were loaded in a run it would bridge into the user's own window (see above). The procedure below never loads it.

## What is missing

| Need | State |
|---|---|
| A window that stays open for a whole client session, serves MCP, keeps everything in memory and takes numbered screenshots | M: `--smoke-shot` closes after 1.5 s of quiet or 30 s |
| A connection file and port that cannot collide with the user's running OpenStation | P: `--api 0 --api-file <file>` works, but forgetting `--api-file` overwrites the user's `api.txt` (ui.rs:868) |
| An `--mcp` that fails loudly when the window is not there | M: silent headless fallback (mcpserve.rs:129-137) |
| Setting the MCP mode for a run | D: `mcp.mode` through the local API (hidden from AI clients, which is right) |
| Approving a change card without a person, honestly | M: no runtime click; `DemoPointer` is startup-only |
| A picture of the view by command | M: `view.image` planned by M8-ev2 |
| A harness that starts the window, runs Claude Code in print mode restricted to OpenStation's tools with a spending cap, collects the transcript and screenshots, and stops only what it started | M |
| A stage 2 run procedure where the key never passes through the harness, a transcript or a log | M |
| Evidence rules for a public repository | M |

## Facts

Claude Code documentation (read for the plan on 2026-12-23; pages: https://code.claude.com/docs/en/cli-reference.md, https://code.claude.com/docs/en/headless.md, https://code.claude.com/docs/en/mcp.md, https://code.claude.com/docs/en/permissions.md):

1. `--mcp-config <file-or-json>`: "Load MCP servers from JSON files or strings" (CLI reference); the headless page names it as the way to load servers in `-p` mode. File shape shown by the docs: `{"mcpServers": {"<name>": {"command": "...", "args": [...], "env": {...}}}}`; the key is the server name. No standalone `--mcp-config` file example with `"type"` is given.
2. `--strict-mcp-config`: "Skip the MCP servers configured in places such as `.mcp.json`, `~/.claude.json`, or a plugin, and load the ones you pass with `--mcp-config`." (CLI reference). Without it, "`claude -p` discovers and loads them as an interactive session would" (headless page), user-scope servers included.
3. Tool names: `mcp__<server>__<tool>`; "To match every tool from an MCP server, write `mcp__<server>__*`." (permissions page, MCP section).
4. `--permission-mode dontAsk`: "Claude Code denies every call that would otherwise prompt... Actions covered by your `--allowedTools` entries or `permissions.allow` rules also run" (headless page); read-only built-in actions still run without prompting ("file reads in your working directories and the read-only command set").
5. `--model`: "Sets the model for the current session with a model alias such as `sonnet`, `opus`, `haiku`, or `fable`, or a model's full name"; `--max-turns`: "Limit the number of agentic turns (print mode only). No limit by default" (CLI reference).
6. Output: `--output-format text|json|stream-json`; `stream-json` is newline-delimited events and is used with `--verbose` in the docs' examples; the `system/init` event lists `mcp_servers` (each with `name` and `status`) and `mcp_server_errors`; tool calls appear as `tool_use` and `tool_result` blocks; `json` gives "structured JSON with result, session ID, and metadata", check `is_error`; exit code 0 on success (headless page). The docs give no full stream-json sample.
7. Folder trust: "Claude Code shows the trust dialog in interactive terminal sessions, but not in `claude -p` or SDK sessions." and "If you omit `--bare`, `claude -p` runs the hooks in a project's `.claude/settings.json` and connects the MCP servers in its `.mcp.json`, even in a folder you've never trusted." (permissions and headless pages). So the earlier "the CLI does not trust the project folder" obstacle does not arise in print mode, and the working folder must hold no project settings.
8. Questions from an MCP server in print mode: "`claude -p` runs and Agent SDK sessions: Claude Code asks the server to cancel the task, without running your `Elicitation` hooks or calling the Agent SDK's `onElicitation` callback." (MCP page). With `--permission-prompts none`: "Any MCP elicitation request that no Elicitation hook answers is cancelled." (permissions/headless page).
9. Startup wait: with `--mcp-config` and `-p`, Claude Code waits for pending servers up to `MCP_TIMEOUT` (30 s default) before the first turn (headless page).
10. The CLI's own `--help` output, read on the development PC on 2026-12-23 for the plan, additionally lists `--tools <tools...>` (`""` for none), `--disallowedTools`, `--permission-prompts <host|none>`, `--max-budget-usd <amount>`, `--no-session-persistence`, `--setting-sources <sources>`, `--model`, `--output-format text|json|stream-json`, `--verbose`. The CLI used is the binary bundled with the Claude Code extension for VS Code, under `%USERPROFILE%\.vscode\extensions\anthropic.claude-code-<version>-<platform>\resources\native-binary\claude.exe`.

OpenStation (code read 2026-12-23): items in "What exists" with file:line references.

MCP protocol (spec text already verified for stage 1, docs/milestones/m8-ai.md section 2 and SC-M8-01): a missing or ambiguous value becomes an input request (`input_required` in 2026-07-28, `elicitation/create` in 2025) when the client can ask; a question card in the window when it cannot; "A cancelled question changes nothing" (SC-M8-01 Expected).

## Assumptions / unverified

- A-L1. Which MCP spec generation Claude Code speaks, and whether it declares that it can answer input requests, was not read. If it declares it, a question goes to the client and print mode cancels it (Fact 8); the window's question card does not appear. The harness records what happened; the question card is not a pass criterion of the live run (it is covered by SC-M8-01's scripted tests).
- A-L2. The stream-json field names beyond those in Fact 6 (where the tool name, input, result and cost sit) are not documented in a sample. The checker matches any JSON object with `"type": "tool_use"` and a `name` field, and any `tool_result` that follows; the first real transcript is read by hand and the field names written into SC-M8-14 and the harness comments.
- A-L3. Whether `system/init` lists the session's tools is not documented. The harness uses it when present (abort if a tool outside `mcp__openstation__*` is offered, beyond any the CLI cannot remove); in any case the transcript check refuses a run with a `tool_use` outside `mcp__openstation__*`.
- A-L4. `--tools ""` is documented in `--help` only (Fact 10): whether it also removes MCP tools is unknown. The harness passes `--tools ""` together with `--allowedTools "mcp__openstation__*"`; if the init event or the first run shows no OpenStation tools, it retries once without `--tools ""` but with `--disallowedTools` naming `Bash Edit Write Read Glob Grep WebFetch WebSearch NotebookEdit Agent TaskStop`, and records which form ran.
- A-L5. How `--max-budget-usd` behaves when Claude Code is signed in with a subscription rather than API billing was not read. The cap is passed either way; with a subscription the run counts against the plan's usage limits instead.
- A-L6. Claude Code's time limit for one MCP tool call was not read. A change card makes the call wait (milestone section 2: "In Ask mode the client's call waits while the change card is shown in the window"); the harness approves within a few seconds, so the limit is not approached.
- A-L7. Whether Claude Code passes an MCP image result (`view` returns a PNG) to the model was not read; the transcript shows it.
- A-L8. Claude Code may update its own state files during any run (as it does when used normally). The harness changes none of its settings, registrations or permissions, loads no user-scope MCP server (Fact 2), saves no session (`--no-session-persistence`), and runs in an empty working folder.
- A-L9. Local model servers that install per user on Windows without admin rights, to be confirmed on their download pages at run time: Ollama (its Windows installer is believed to install per user), LM Studio (per-user installer believed), llama.cpp's `llama-server.exe` from a release archive (portable, no installation). Each must offer an OpenAI-compatible Chat Completions endpoint with tool calls; confirm on its documentation at run time.
- A-L10. A small tool-capable model for a typical office PC (16 GB of memory, no GPU relied on): candidates are a Qwen3 model of about 4-8 billion parameters at 4-bit quantization (the `ollama` preset already names `qwen3`). Tool-call support and the memory need must be confirmed on the model card at run time; generation will be slow on a CPU, so the local flows use short prompts and the compact tool set (the preset's default).
- A-L11. Whether the `windows-latest` CI runner can take window screenshots (wgpu without a GPU) is unknown; the existing `e2e-smoke` job opens the window there (ci.yml:69-71), screenshots are [UNVERIFIED] there until the first run.
- A-L12. A live model is not deterministic: a session may skip a requested step. A run that misses a criterion may be repeated at most twice; every run is kept and reported ("run 2 of 2"), none is dropped silently.

## Approach

### 0. Principles

- **Nothing of the user's is touched.** The verification window keeps settings, recent files, process templates and keys in memory; its connection file and every output live in a run folder outside the repository; it listens on a free port; Claude Code loads only the run's MCP config; the harness stops only processes it started. Never open `RobotStudioExampleFiles/`: the runs use the built-in demo station and the synthetic sample backup only.
- **Honest evidence.** A pass needs the transcript's tool calls, the station changed as asked (checked by the harness against a dry run), and screenshots taken during the run. Who approved each change card (a scripted click, the user, or Auto mode) is stated with the result.
- **Consent first.** Stage 1 uses the user's Claude Code login and costs money or plan usage; stage 2 uses the user's key or account and a local server the user installs. Neither runs without the user's OK in the session.
- **Public repository.** Raw transcripts, the run folder and screenshots stay on the PC (they hold paths and account details). `docs/progress.md` quotes only lines from the harness's scrubbed `evidence.md`.

### 1. Verification mode (M8-live-1)

`openstation-app --verify <dir> [--verify-idle <s>] [--verify-max <s>] [--open <file> | --sample-cell]`:

- A new `SmokeMode::Verify(Box<VerifyRun>)` in ui.rs, so every existing `smoke == SmokeMode::Off` guard applies unchanged: settings, Open recent and process templates in memory, no recovery or autosave, no unsaved-work question, simulation at once.
- Implies the local API on port 0 with the connection file `<dir>/api.txt` (never `default_file()`), and MCP on for the run (`mcp_forced = true`), exactly as `--api 0 --api-file <dir>/api.txt --mcp-window` but without the way to forget `--api-file`. Netguard (D6, M8-3c1): `--verify` sets the run's policy like `--api` with `--mcp-window` (`local_api = true`, `mcp = true`; m8-s6-everywhere.md:142); the assistant flag only through `ai.enable on=true` in a stage 2 run (in memory). No new network site: the purposes used are the existing `LocalApi`/`McpHttp` (server.rs), `McpBridge` (the `--mcp` process) and, in stage 2, `AiProvider`. `tests/network_sites.rs` needs no new entry.
- Assistant settings in a verification run: `AiSettings::with_store(Some(<dir>/profile), keys_in_memory())` (D16), so chats, the ledger and the sent-data log are written into the run folder while keys stay in process memory and die with it. Fallback if that API has not landed when this package is built: `AiSettings::in_memory()` and evidence by `ai.chat.export` / `ai.usage path=`.
- Stays open until `verify.stop`, or `--verify-idle` seconds (default 300) without a local-API command, MCP job or card change, or `--verify-max` seconds (default 1800). Writes `<dir>/window-summary.json` on close: `{"reason": "stopped|idle|max", "served": n, "cards": {"shown": n, "applied": n, "skipped": n, "answered": n, "cancelled": n}, "shots": [file names], "clients": [{"name", "calls"}], "version": "..."}`.
- **Numbered whole-window screenshots**, taken two frames after: each served MCP job (`NNN-<tool>.png`), a card appearing (`NNN-<tool>-card.png`), a card resolved (`NNN-<tool>-applied|skipped|answered|cancelled.png`), and on `verify.shot name=<label>` (`NNN-<label>.png`). One screenshot in flight at a time (`request_screenshot`, as `drive_smoke` does, ui.rs:2270-2276), the rest queued; files go to `<dir>/shots/`. Whole window, not the 3D crop, so cards, the Command line, the status bar's MCP chip and the Assistant panel show.
- **Secret scan on close**: before writing the summary, every file under `<dir>` is searched for each secret value the run holds (`ai_core::secrets::Redactor`, D16); `<dir>/secret-scan.txt` gets only counts ("files scanned: N, secrets known: K, hits: H, files with hits: ..."), never a value.

Engine commands (house rule: every feature ships its command; all four are refused outside a verification run with "only in a verification run (--verify)", hidden from AI clients by adding `verify.` to `agent::hidden`, and given the `Setting` kind of `api::Spec` (D15), so `is_reading`, hooks, subagents and extensions never treat them as reads):

| Command | What it does |
|---|---|
| `verify.status` | rows `served=`, `cards_waiting=`, `card=<tool or none>`, `assistant=<phase>`, `idle_s=`, `shots=` |
| `verify.shot name=<label>` | queue a whole-window screenshot; `label` restricted to `[A-Za-z0-9_-]{1,40}`; no path parameter |
| `verify.click mark=<mark>` | a scripted pointer click (move, press, release) on a mark the last frame laid out: `ai-card-apply`, `ai-card-skip`, `ai-card-answer`, `ai-card-cancel`; refused when the mark is not on screen. Never ticks the card's "trust this client" box |
| `verify.stop` | secret scan, summary, close |

`verify.click` builds a `DemoPointer` at run time (`DemoPointer::click(mark)`, new constructor next to `for_menu`, context.rs:584) and the card's buttons record their rects as marks (`self.marks`, the mechanism `--demo-menu` already uses). So the click goes through egui's real input path and the card's own button handler, the same code a person's click runs.

`view.image path=` (the 3D view as a PNG, the ribbon's Save view image without its dialog): the name and signature are M8-ev2's (m8-s6-everywhere.md:314; D28: the owner's name, no second name). M8-ev2 lands in wave 24, before this brief's wave; M8-live-1 reuses it. If M8-live-1 is ever brought forward before M8-ev2, it adds `view.image` exactly as M8-ev2's table defines it (window only, headless refuses as `view` does, `File` kind so AI clients are always asked) and M8-ev2 then only rewires the ribbon button.

`--mcp --window-only` (new, the opposite of `--headless`): never serve headless; if the window named by `--api-file` does not answer or has MCP off, print the reason to stderr and exit 1. The harness always uses it, so a session can never silently run on an empty headless station.

### 2. The stage 1 harness (M8-live-2a) and the session (M8-live-2b)

`scripts/live/live-check.ps1 -Stage mcp` (PowerShell 5.1, ASCII only, see the memory note on PowerShell encoding; one file with functions, plus `scripts/live/fake-mcp-client.ps1` for the self-test and `scripts/live/prompts/stage1.txt`):

1. **Run folder** `%LOCALAPPDATA%\OpenStation-live\<yyyyMMdd-HHmmss>-mcp\` with `cwd\` (empty: Claude Code's working folder, so no project `CLAUDE.md`, `.mcp.json` or `.claude\` is read, Fact 7), `shots\`, `profile\`.
2. **Executables.** `-Exe` default: the optimized `openstation-app.exe` the launcher built in the verification target folder (never the folder the user's running OpenStation holds). `-ClaudeExe` default: the newest `anthropic.claude-code-*` folder under `%USERPROFILE%\.vscode\extensions`, newest by the version number parsed from the folder name (not by date), `resources\native-binary\claude.exe` inside; else `claude` on `PATH`. Nothing hard-coded. `claude --version` goes into `evidence.md`.
3. **Window.** `Start-Process -PassThru` `<Exe> --verify <run> --verify-idle 300`; wait (at most 30 s) for `<run>\api.txt`; read `port` and `token`; talk to it with a small `System.Net.Sockets.TcpClient` line client (the protocol of server.rs:6-13: `token <key>` first, one command per line, one JSON line back). The token never leaves the run folder and never enters a log.
4. **Mode and reference.** Through the local API: `mcp.mode mode=ask` (or `auto`, `-Approve auto`); the targets of `Path_10` before (`list` of its targets, written to `before.txt`); the reference change `align paths=Path_10 to=Table.top from=wobj_plate offset=50 dry=true`, whose rows (what would move and by how much) go to `reference.txt`. The dry run changes nothing (preview, agent rule).
5. **MCP config for this run only**, `<run>\mcp-config.json`: `{"mcpServers": {"openstation": {"command": "<Exe>", "args": ["--mcp", "--window-only", "--api-file", "<run>\\api.txt"]}}}` (Fact 1).
6. **Claude Code in print mode**, started with `Start-Process -PassThru -WorkingDirectory <run>\cwd`, stdout to `<run>\transcript.jsonl`, stderr to `<run>\claude-stderr.txt`:
   `claude.exe -p <prompt> --strict-mcp-config --mcp-config <run>\mcp-config.json --tools "" --allowedTools "mcp__openstation__*" --permission-mode dontAsk --max-budget-usd <BudgetUsd> --max-turns 40 --model <Model> --output-format stream-json --verbose --no-session-persistence`
   (Facts 1-6, 10; A-L4 for the `--tools ""` fallback). Defaults: `-Model sonnet`, `-BudgetUsd 2`. `--strict-mcp-config` keeps the user-scope `openstation` registration out of the run, so it can never bridge into the user's own window.
7. **Approving cards** (Ask mode): every second the harness polls `verify.status`; when `cards_waiting` > 0 it waits 1 s (so the card's screenshot is taken), sends `verify.click mark=ai-card-apply`, and logs which card it approved. `-Approve person` instead waits for the user to click (attended run); `-Approve auto` sets Auto mode and never clicks. A question card (only when the client cannot ask, A-L1) is answered with `ai-card-answer` (the form's defaults; the first choice is the best match, SC-M8-01 step 4).
8. **End.** When `claude.exe` exits (or after `-TimeoutMin`, default 20, when the harness stops it): `verify.shot name=final`, `view.image path=<run>\view-final.png`, the targets of `Path_10` after (`after.txt`), `verify.stop`; wait 10 s for the window to exit, else `Stop-Process -Id <its PID>`. Child processes: while Claude Code runs, the harness records every descendant of its PID every 2 s (`Get-CimInstance Win32_Process`, `ParentProcessId`, with each process's start time); at the end it stops only recorded PIDs that still run **with the same start time** (no PID reuse), never a process by name, never the user's OpenStation.
9. **Check and evidence** (also callable alone: `-CheckOnly <run>`), written to `<run>\verdict.txt` and `<run>\evidence.md`:
   - the init event shows `openstation` connected (Fact 6; A-L2);
   - every `tool_use` name starts with `mcp__openstation__` (A-L3), and the set includes `overview` or `find`, an `align` (dry or applied) or `preview`/`apply`, `reach_check`, `rapid_read`, and `view`;
   - `window-summary.json`: `served` >= the number of OpenStation tool calls in the transcript; in Ask mode `cards.shown` >= 1 and `cards.applied` >= 1;
   - the station changed as asked: each target in `after.txt` equals its `before.txt` position plus the movement in `reference.txt`, within 0.01 mm;
   - at least one `*-card.png` (Ask) and the `final.png` exist and are non-empty PNGs;
   - the result event has `is_error` false (Fact 6), and its cost field when present (A-L2).
   `evidence.md` is scrubbed: the values of `%USERPROFILE%`, `%LOCALAPPDATA%`, `%APPDATA%`, the user and machine names replaced by those placeholders; session ids, uuids, the working folder and any account fields dropped; tool names, tool inputs, the first 300 characters of each result and the model's text kept.
10. **Looking at the screenshots.** The agent running M8-live-2b opens the shots (the Read tool shows images) and writes one line per shot used as evidence (what the card or result shows), as the project does for "screenshot-verified" rows.

The prompt (`scripts/live/prompts/stage1.txt`, the milestone's worked example made unambiguous enough for an unattended check; written for this plan, not anyone's message):

> You are connected to OpenStation, a robot programming workbench, through its MCP tools. Use only those tools. In the open station: look at the station, find the table, then align the path Path_10 from its work object wobj_plate onto the top face of the table, offset +50 mm in Z of the table's frame. Preview the change before applying it, then apply it. Then check that the program builds, simulate main, check reach, read the RAPID module that holds Path_10 and show it to me, and take a picture of the 3D view. Finish with a short summary of what changed.

Optional second session (`-Session backup`, same harness, `--sample-cell` window): SC-M8-01 step 9 on the synthetic sample backup (add a box, align routine `Seam_1` onto its top with `orientation=false offset=50`, `simulate entry=Seam_1`). Not needed for the box.

**What is honest to report about Ask mode.** Print mode cancels MCP input requests (Fact 8), but the change card is the window's own approval, not an MCP input request, so it still appears. The three ways and their wording:
- Ask with a scripted click (default, unattended): "Ask mode: the change card appeared for Claude Code's live `align` call (screenshot NNN) and was applied by a scripted pointer click on the card's Apply button (`verify.click`), not by a person."
- Ask with the user clicking (`-Approve person`, attended): "applied by the user".
- Auto (`-Approve auto`): "Auto mode: no card; the change was applied directly". This alone does not show the card live.
The recommendation is the scripted click as the box's evidence, and an attended run when the user is present.

**Cost and consent.** The session uses the Claude Code login on the development PC: API billing up to the cap (`--max-budget-usd`, default $2), or the plan's usage limits with a subscription (A-L5). One session is expected to take some tens of tool calls; at most three runs (A-L12). The user's OK is asked in the session before M8-live-2b runs, naming the model, the cap and the number of runs.

### 3. The stage 2 runs (M8-live-3)

`scripts/live/live-check.ps1 -Stage assistant -Provider <id>` (attended: the user is present to enter a key or start a local server):

1. Window: `<Exe> --verify <run> --verify-idle 1800` (keys in memory only; chats, ledger and sent log in `<run>\profile`, D16). Through the local API: `ai.enable on=true` (D6, M8-3c1's command; in memory), `ai.mode mode=ask`.
2. **The key never passes through the harness.** For a cloud provider the harness prints "Add your provider in the OpenStation window: Preferences, AI providers, pick the preset, paste the key, Keep the key, Test" and polls `ai.provider.list` (keys shown masked) until the provider exists, then runs `ai.provider.test provider=<id>` (the documented name, alias added by M8-2a8, U7; `ai.test` until then). The key lives only in the verification process (memory store); it is never typed into a command line by the harness, never in a transcript the harness writes, and the secret scan at `verify.stop` reports the hits count for the whole run folder. The `anthropic-console` preset (token from Anthropic's `ant` CLI) is an equal choice: the token then never reaches the window's settings either.
3. **Local model.** The user installs a server (A-L9) and pulls a model (A-L10); downloads are the user's decision and happen outside OpenStation. The harness runs `ai.provider.add preset=ollama` (or `lmstudio`, or `custom` with the server's address and `Auth` none for `llama-server`), sets the model with `ai.model`, and runs `ai.provider.test`.
4. **Flows repeated live per provider** (SC-M8-02's flows; each ends with a `verify.shot`):
   - F1 streamed answer: `ai.new`, `ai.ask text="What is in this station? Two sentences."`; a shot one second after the ask while the answer streams, and one when it ends.
   - F2 a tool round in Ask with a card: `ai.ask text="Put @Path_10 on the table, 50 mm above its top, then check its reach."`; on `cards_waiting` the card is shot and approved with `verify.click mark=ai-card-apply` (or by the user); the targets are checked against the same dry-run reference as stage 1.
   - F3 Stop: `ai.ask text="Describe every target of every path, one paragraph each."`, `ai.stop` after 2 s; the transcript ends with the stop notice and `verify.status` shows the assistant idle; then `ai.ask text="Go on in one sentence."` answers.
   - F4 a budget stop: `ai.budget chat_usd=0.0001` (cloud) or `ai.budget chat_tokens=1` (local, unpriced), `ai.ask ...`; the budget card is shot; `ai.continue` lets it go on; then the limit is removed (`0`).
   - F5 compaction: `ai.compact focus="the offsets"`; the marker is shot; one more `ai.ask` answers.
   Evidence per provider: `ai.chat.export id=<chat> path=<run>\chat-<provider>.md`, `ai.usage path=<run>\usage-<provider>.csv`, the sent-data log (`ai.sent`, M8-2a7, when landed), the shots, `window-summary.json`, `secret-scan.txt` (hits must be 0).
5. **Assumptions other briefs left to the live check** (each run only when the feature exists and the provider fits; each settles the assumption for that provider only):
   - m8-s2 A11 (text beside `tool_reference` blocks): with an Anthropic provider on `api.anthropic.com` and deferred tools (M8-2a5), F2 shows whether the documented design (only `tool_reference` blocks) works live; the "text beside" question stays open unless M8-2a5's own opt-in probe is run.
   - m8-s2 A2 (OpenAI client `tool_search` with `store: false`): only if M8-2a5 step 6 is built and the provider is OpenAI.
   - m8-s5 A-S5-4 (switching model inside a chat with preserved thinking): only if stage 5's `/model` exists and the provider has a second model.
6. **The box.** Ticked only when one cloud provider and one local model have both passed F1-F5, with quoted evidence. When only one is available, the box stays open with a note: "(<date>: live with <cloud provider> - F1-F5 passed, evidence in progress.md; local model not run: <reason>)" or the reverse. Dropping either half would change the acceptance criterion and needs the user's decision.

### 4. CI (N1, N3)

- `check` job (ubuntu, windows, macos; ci.yml:11-39): M8-live-1's unit and integration tests run with `cargo test --workspace` on all three systems; `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --check` cover the new code; cross-target clippy for Linux and macOS can be run before pushing (D9).
- `e2e-smoke` job: one step appended for `windows-latest` only (the harness uses Windows process queries): `powershell -NoProfile -ExecutionPolicy Bypass -File scripts/live/live-check.ps1 -SelfTest -Exe target/debug/openstation-app.exe`, the stage 1 harness with `fake-mcp-client.ps1` in place of Claude Code. Appended in coordination with REL-b / REL-c6, which own ci.yml. [UNVERIFIED] until its first CI run is green (A-L11 for screenshots).
- The live runs (Claude Code, cloud provider, local model) never run in CI: they need the user's accounts, money and consent. Their results are quoted in `docs/progress.md` from the local run.

## Work packages

Order: M8-live-1 > M8-live-2a > M8-live-2b > M8-live-3. Wave: 26 (completion plan's waves; the runs need a person). M8-live-1 and M8-live-2a may land in any earlier wave where the M8 lane touches neither `ui.rs` nor `ui/aiwin.rs` (F5, F17), if the project lead wants the stage 1 box earlier: stage 1 is built and nothing else blocks it. Each package ends with: tests run and quoted, clippy `-D warnings` and fmt clean, `docs/progress.md`, `docs/decisions.md`, CHANGELOG, milestone notes, the SC-M8-14 file, and launcher `smoke` / `doctor` (build in the verification target folder, never the one the user's running app holds).

### M8-live-1 - Verification mode, `verify.*` commands, `--mcp --window-only` (M; builds the app)
- Depends on: M2-a5 (`ui::testkit::Headless`, S12), M8-3c1 (netguard run policy), M8-3c3 (`AiSettings::with_store`, `keys_in_memory`, `Redactor`; D16), M8-ev2 (`view.image`; else built here to its table). Fallbacks for each are in Approach 1.
- Files: `main.rs` (`--verify`, `--verify-idle`, `--verify-max`, `--window-only`; doc comment), `ui.rs` (`SmokeMode::Verify`, startup: server on port 0 with `<dir>/api.txt`, `mcp_forced`, assistant settings, `drive_smoke` arm; F5: structural, alone in its lane that wave), `ui/verify.rs` (new: `VerifyRun`, idle/max clock, shot queue and names, summary, secret scan, the four commands' window side), `ui/aiwin.rs` (marks on the card buttons; tell `VerifyRun` about jobs and card outcomes; F17), `ui/context.rs` (`DemoPointer::click(mark)`), `mcpserve.rs` (`run_stdio(.., window_only: bool, ..)`: error instead of headless; F19), `api/commands.rs` (four `verify.*` specs, `Setting` kind; append-only, F7), `api/verifycmds.rs` (new: the headless refusal), `agent.rs` (`hidden` += `verify.`; append-only list, F6), `i18n.rs`, `tests/api_engine.rs`, `tests/mcp_station.rs`, `docs/USER_GUIDE.md` (Command line reference: `verify.*`, "verification runs"), `docs/testing.md` (one paragraph: verification runs and SC-M8-14).
- Unit tests (`ui/verify.rs`): `idle_limit_closes_after_quiet` (clock injected), `max_limit_closes_even_when_busy`, `shot_names_are_numbered_and_safe` (`../x` and spaces refused), `summary_json_has_counters_and_reason`, `secret_scan_counts_without_printing` (a memory-store key planted in one file: hits 1; the report does not contain the key).
- Engine tests (`tests/api_engine.rs`): `verify_commands_refuse_outside_a_verification_run`, `verify_commands_are_hidden_from_ai_clients` (`agent::tools()` lists no `verify_*`; `agent::spec_of("verify_click")` is `None`).
- Window test (`ui::testkit::Headless`): `a_card_from_an_mcp_job_is_queued_for_a_shot_then_applied_by_verify_click` (GIVEN a verification run in a temp folder, Ask mode, WHEN an MCP `align` job arrives, THEN a card waits, a shot named `001-align-card` is queued, `verify.click mark=ai-card-apply` applies it through the card's button: the targets moved, the summary counts one applied card, the trust box stayed unticked).
- Integration (`tests/mcp_station.rs`, real binary): `mcp_window_only_never_serves_headless` (api file pointing at a closed port: exit code 1, the reason on stderr, no answer on stdout).
- CI: all of the above in the `check` job on ubuntu, windows and macos.
- Docs: decisions.md entry "M8 live check: verification mode; `verify.*` hidden from AI clients, refused outside `--verify`; a scripted click goes through the card's real button and is reported as such".

### M8-live-2a - Stage 1 harness and its self-test (S; builds the app only to run the self-test, no app code)
- Depends on: M8-live-1.
- Files: `scripts/live/live-check.ps1` (Approach 2, steps 1-10; `-Stage mcp|assistant`, `-SelfTest`, `-CheckOnly`, `-Approve click|person|auto`, `-Model`, `-BudgetUsd`, `-TimeoutMin`, `-Exe`, `-ClaudeExe`, `-Session demo|backup`), `scripts/live/fake-mcp-client.ps1` (a scripted MCP client started in place of Claude Code: reads the run's MCP config, starts the server command with redirected stdin/stdout, speaks the 2025 `initialize`, `tools/list`, then `tools/call` for `overview`, `find`, `align` (Ask: waits for the card), `reach_check`, `rapid_read`, `view`, and writes one `{"type":"tool_use","name":"mcp__openstation__<tool>"}` line and one `tool_result` line per call, so the checker runs unchanged), `scripts/live/prompts/stage1.txt`, `e2e/scenarios/SC-M8-14-live-check.md` (new), `.github/workflows/ci.yml` (one step in `e2e-smoke`, windows only; coordinate with REL-b / REL-c6).
- Not in the launcher scripts (`openstation.ps1` / `openstation.sh` are untouched, so REL-c5's parity test is not affected; F18).
- Test: `live-check.ps1 -SelfTest` run locally against the launcher's build and quoted: verdict PASS, `served` >= 6, at least one `*-card.png`, every shot a non-empty PNG, targets moved as the dry run said, no process left that the harness started, the user's `%APPDATA%\OpenStation\api.txt` unchanged (its hash before and after, when the file exists). The same in CI on `windows-latest`.
- Scenario SC-M8-14 (GIVEN a verification window and a client restricted to OpenStation's tools, WHEN the client runs the worked example, THEN the tool calls are in the transcript, the card is shown and applied as reported, the station changed as the dry run predicted, screenshots exist, nothing outside the run folder changed). The self-test is its automated part; the live run its manual part.

### M8-live-2b - The Claude Code session (S; builds the app (optimized, launcher) to run it; needs the user's consent)
- Depends on: M8-live-2a. Needs the user's OK (consent, model, cap, runs: Questions 1-2).
- Steps: ask for consent; build the optimized exe through the launcher; `live-check.ps1 -Stage mcp -Approve click -Model <alias> -BudgetUsd <cap>`; read the transcript and shots; confirm A-L2/A-L3/A-L4/A-L7 field names and write them into SC-M8-14 and the harness comments; if the user is present, one `-Approve person` run.
- Pass: the verdict of Approach 2 step 9, plus the agent's per-shot lines. On failure: record the run honestly, fix what is OpenStation's in a separate package, never tick the box.
- Docs: tick the stage 1 box with a dated note quoting `evidence.md` (tool calls, approval wording, screenshot lines, cost); SC-M8-01 "Not covered" updated (Claude Code live done; other clients still [UNVERIFIED]); A-L1 recorded (what Claude Code did with a question, if one came); progress.md "how to run what exists" with the harness command (without any personal path); CHANGELOG.

### M8-live-3 - Cloud provider and local model runs (M; builds the app (optimized) to run them; with the user)
- Depends on: M8-live-2b (harness proven), M8-2a8 (`ai.provider.test` alias; `ai.test` otherwise), M8-3c1 (`ai.enable`), M8-3c3 (memory key store). Uses M8-2a7's `ai.sent` when landed. Needs the user: a provider and key (or an `ant` sign-in), a local server and model (Questions 3-4).
- Files: `scripts/live/live-check.ps1` (`-Stage assistant`: Approach 3 steps 1-5), `scripts/live/prompts/stage2-*.txt`, SC-M8-14 (stage 2 section), SC-M8-02 "Not covered".
- Test: `live-check.ps1 -Stage assistant -SelfTest` is not possible without a provider; the harness's command sequence is dry-checked with `-WhatIf` (prints the commands it would send, sends none) and that output is quoted. The live runs are the test.
- Pass per provider: F1-F5 as in Approach 3, `secret-scan.txt` hits 0, the chat export and usage CSV present.
- Docs: the stage 2 box ticked only with both halves (Approach 3 step 6); m8-s2 A2/A11 and m8-s5 A-S5-4 updated where the run settled them (in progress.md and decisions.md; the briefs themselves are plans); CHANGELOG.

## Risks and what stays [UNVERIFIED]

- Claude Code's stream-json details, `--tools ""` semantics, the budget cap under a subscription, its tool-call time limit and its handling of MCP questions and images (A-L1 to A-L7) are confirmed only by the first run; the harness is written to cope with each unknown and to record it.
- A scripted click proves the card and its Apply button work for a live client's call; it does not prove a person saw it. The wording in Approach 2 keeps that distinction; an attended run removes it.
- Model nondeterminism (A-L12): a session can skip a step; at most three runs, all reported.
- The CI self-test depends on window screenshots on a GPU-less runner (A-L11).
- Other MCP clients (Claude Desktop, Cursor, VS Code, Codex) stay [UNVERIFIED] live (milestone verification limits); this brief covers Claude Code only.
- Local model quality on a CPU may make F2 fail for reasons that are the model's, not OpenStation's (no tool call, wrong arguments). The evidence then says so; a larger model or another server may be tried with the user.
- The run folder holds the raw transcript and screenshots with local paths and account details: it is never committed, and only scrubbed lines are quoted.

## Questions for the user

1. **Consent for the Claude Code session** (M8-live-2b): it uses the Claude Code login on this PC, model `sonnet` (or another alias), a spending cap of $2 per run, at most three runs. Recommendation: yes, with these defaults.
2. **Who approves the change card in the live session:** a scripted click on the card's Apply button (unattended, reported as such), the user clicking (attended), or Auto mode (no card)? Recommendation: a scripted click for the recorded run, plus one attended run if you are available.
3. **Cloud provider for stage 2:** which provider, and will you type its key into the verification window yourself (kept in memory for that run only), or sign in with Anthropic's `ant` CLI? A budget for the run (recommendation: $1)?
4. **Local model:** which server may be installed for your user (Ollama, LM Studio or a portable llama.cpp server), and which model (recommendation: a small Qwen3 model at 4-bit, after checking its card for tool calls)? Will you install it, or may the agent download it with your OK?
5. **Screenshots in the public repository:** keep them on this PC only (recommendation; progress.md describes them), or commit a few of the demo station under `docs/`?
6. **Timing:** run the stage 1 check earlier than wave 26 (it depends only on stage 1 and M8-live-1/2a)? Recommendation: yes, if the project lead agrees.

## Reconciliation notes

- U1: this brief is the stage 1 live check's plan: procedure, how the folder-trust prompt is avoided (print mode shows none; empty working folder; `--strict-mcp-config`), which screenshots, which tools the session must use (overview/find, align preview/apply with the card, reach_check, rapid_read, view), what is quoted in progress.md.
- U2: stage 2 plan: local servers without admin rights as run-time assumptions, the SC-M8-02 flows re-run live (F1-F5), the key entered by the user into an in-memory window, what settles m8-s2 A2/A11 and m8-s5 A-S5-4, box wording when only one half is available.
- N1: written for a public repository: no personal paths (`%USERPROFILE%`, `%LOCALAPPDATA%`, `%APPDATA%`), no machine details, raw transcripts and run folders never committed, only scrubbed evidence quoted; the CLI path pattern carries no version or user name.
- N3: CI section added: Rust tests on ubuntu/windows/macos in `check`, the harness self-test on windows in `e2e-smoke`, live runs never in CI.
- D6 / C22: netguard named: `--verify` sets the run policy like `--api` + `--mcp-window`; purposes used are `LocalApi`, `McpHttp`, `McpBridge`, `AiProvider`; no new network site; `ai.enable` for stage 2.
- D13: no child process is started by the app in this brief; the harness's own process bookkeeping is PowerShell-side and stops only recorded PIDs with matching start times.
- D15 / C23 / S17: the `verify.*` commands carry the `Setting` kind and are hidden from AI clients.
- D16 / C6 / S13: verification runs use `AiSettings::with_store(Some(<dir>/profile), keys_in_memory())`; the secret scan uses `ai_core::secrets::Redactor`.
- D28 / C17: `view.image path=` is M8-ev2's name and is reused, not renamed; `ai.context`, `controller.*`, `playback.*` are not touched.
- D29 / U7: stage 2 uses `ai.provider.test` (alias from M8-2a8); chat history commands are not extended here (M8-5a4 owns them); only the existing `ai.chat.export` is used.
- D30: scenario id SC-M8-14 (free; not in D30's list of taken ids).
- S12: the window test uses M2-a5's `ui::testkit::Headless`.
- F5, F6, F7, F17, F19: file overlaps named in the package (ui.rs structural; agent.rs, commands.rs append-only; aiwin.rs in the M8 lane; main.rs and mcpserve.rs serial).
- F18: the harness lives in `scripts/live/`, not in the launcher scripts, so the launcher parity test is untouched.
- Waves (section 5 of the critic's review): M8-live in wave 26 with other person-dependent work; earlier placement possible for M8-live-1/2a/2b with the project lead's OK.
