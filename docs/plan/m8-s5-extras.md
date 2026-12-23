# M8 stage 5: harness extras (skills, memory, slash commands, chat history, subagents, hooks, MCP client) - brief

**Packages:** M8-5a (M8-5a1..M8-5a4), M8-5b (M8-5b1, M8-5b2, M8-5b3a, M8-5b3b, M8-5b4a, M8-5b4b) - **Closes:** stage 5, "Skills, memory, subagents, hooks, the MCP client, slash commands, and chat history (search, fork, export), each with tests." and contributes to "Every feature has its engine command." - **Researched:** 2026-12-23

**Reconciled with the plan 2026-12-23:** stage 5 now owns all chat history with edit-and-resend as a fork into a new chat (D29), maps `/context` to M8-2a7's `ai.context` (D28), uses M8-3c3's `with_store` for test secrets (D16), derives the read-only rule from `Spec.kind` (D15), creates the one event bus `events.rs` covering hook and extension events (D14), reuses `procjob.rs` (D13) and `netguard` (D6), leaves `ai.mcp.import` out (D24), and splits the two L packages into M-sized ones.

**Checked by a second pass 2026-12-23:** 34 facts confirmed, 8 corrected or completed (10, 16, 20, 28, 29, 30, 31, 38), 0 moved to unverified; assumptions A-S5-3 and A-S5-5 are now verified facts (43-50 added). Eleven code claims corrected or added (marked **[2nd pass]**), and ten design defects fixed in Approach / Work packages (also marked **[2nd pass]**). The most important: `program.check` does not fail on a broken program, so the export hook as first written could never block; and `save`, `export.*` and the settings commands are `edits:false`, so `!spec.edits` does not mean "read-only".

Read with: `docs/milestones/m8-ai.md` (3.3, 3.4, 3.5, 3.7, 3.8, 6, 7, 8), ADR-013 and the "M8 stage 1" / "M8 stage 2" entries in `docs/decisions.md` (lines ~3146-3327), `docs/testing.md`; for the interfaces this brief builds on: `docs/plan/m8-s2.md` (M8-2a5 tool modes and `tool_search`, M8-2a6 `read_more` and `cap_result`, M8-2a7 `ai.context`, M8-2a8 per-chat instructions), `docs/plan/m8-s6-everywhere.md` (M8-3c1 `netguard` and the assistant switch, M8-3c3 `with_store` and `Redactor`, M8-6a2 `procjob.rs`), `docs/plan/m8-s4-ext.md` (M8-4a2, M8-4b2 extension events), `docs/plan/m2-display-snap.md` section 6 (M2-a5 `ui::testkit::Headless`).

## What exists

The assistant (stage 2) and the MCP server (stage 1) are built. Nothing of stage 5 exists yet. What the new work plugs into:

- **Chat model** `crates/openstation-app/src/assistant.rs`
  - `system_prompt()` (:34) is the same for every chat (so provider caches hit). Station facts go in the first user message: `first_message()` (:903) wraps the overview in `<station>`.
  - `tools(compact)` (:54) is every engine tool from `agent::tools()`, or the compact set `command` + `overview/find/describe/help/view` (:50).
  - `tool_call()` (:92) turns a model call into `mcp::ToolCall`; `result_parts()` (:121).
  - `Shown` (:148) is the transcript entry: `User(String)`, `Assistant{text,thinking}`, `Tool{name,args,result,failed}`, `Notice`, `Compacted{before,after}`. `to_json`/`from_json` drop unknown entries (:196), so new variants are safe to add.
  - `Chat` (:228) holds id, title, created, provider, system, tools, compact_tools, history, transcript, pins, excluded, usage, cost. It has **no** station link, no update time, no fork origin and no marks tying a transcript entry to a history position.
  - `apply_summary()` (:667) replaces history with `ai_core::context::compacted(summary + last turns, pins)`. Only pins survive compaction, so activated skills or memory would be lost today. **[2nd pass]** `ai_core::context::compacted(summary: &str, pins: &[String])` (`crates/ai-core/src/context.rs:208`) has no other parameter: it writes each pin as a `- ` bullet under "Pinned by the user (kept word for word):". Skill bodies and memory cannot go through `pins` without being mislabelled as the user's pins (see Approach, compaction).
  - `AiSettings` (:456) is `ai.json` beside the settings (`folder()` :473). Chats live in `ai-chats/<id>.json` (`chats_dir` :542), the ledger in `ai-usage.jsonl` (`ledger()` :550).
  - **[2nd pass] The profile folder and test isolation.** `AiSettings::folder()` (:473) is the user's **real** settings folder (`settings::default_store()`). Each instance keeps the path of its `ai.json` in the private `where_` (:467, set at :486/:506). `chats_dir`, `ledger` and `prices` are derived from `where_`. `AiSettings::load(Some(tmp))` (:485) points everything at a temp folder. But `secrets()` (:577) returns the **system Credential Manager** whenever `where_` is set (`in_memory_only()` :570 is `where_.is_none()`). So a test that uses a temp folder today would write to the real OS key store. Decision D16 settles the fix: M8-3c3 adds `AiSettings::with_store(folder, store)` and `keys_in_memory()` (Approach, Common rules). All new stage 5 code takes the profile from the instance, through a new `AiSettings::profile_dir(&self) -> Option<PathBuf>` (= `where_.parent()`), and never calls `AiSettings::folder()`.
  - `save_chat`/`load_chats` (:842/:853): `load_chats` parses **every** chat file, base64 pictures included (a `view` is 200-300 KB per decisions.md:3321). This is too slow as a search or list backend.
  - `markdown()` (:869) is the Markdown export.
  - `ask_headless()` (:801) runs a whole exchange without a window; Ask works as Plan.
- **Session** `crates/openstation-app/src/assistant/session.rs`
  - One model turn at a time on a worker thread (`spawn` :430). The caller runs tools (`Step::Tools` :79) and returns results with `give()` (:295).
  - The budget is checked before each request (`next` :409) against a **per-session in-memory** `Ledger` loaded in `resume` (:163). `Ledger::record` appends to the file and to its own memory only (`crates/ai-core/src/usage.rs:373`). A second session (a subagent) would therefore not be seen by the first session's budget check.
  - `run_tool_headless()` (:649): Ask is turned into Plan, and the call goes through `agent::call` with `window:false`.
  - **[2nd pass]** The budget check is per chat id (`budget_state` :214-217 uses `self.chat.id`). The turn's spending is recorded on the caller's thread in `done()` (:541, `&mut self.ledger`). `Session::save()` writes the chat to `chats_dir` after each step, so a helper session would appear in the Chats list unless its `chats_dir` is `None`. `Wake` is `Arc<dyn Fn() + Send + Sync>` (:25), and `SecretStore: Send + Sync` (`ai-core/src/secrets.rs:17`), so `Session` is very likely `Send`. That is not asserted anywhere yet.
  - **[2nd pass] No hook for extra tools.** `assistant_tick` (ui/assistant.rs:408-413) and `run_tool_headless` (:672) pass **every** model tool call straight to `agent::call`. A name that is not an engine tool comes back `ToolReply::Unknown` ("there is no such tool", ui/assistant.rs:446). The assistant-only tools (`skill`, `memory_*`, `agent`, `mcp__*`) therefore need an interception step in both places (Approach, Common rules).
- **Assistant panel** `crates/openstation-app/src/ui/assistant.rs`
  - `WINDOW_COMMANDS` (:33): `ai.ask|new|stop|continue|pin|compact|chat.open|chat.export|test` are run by the window (`assistant_call` :137), and routed there from `ui/console.rs:103`.
  - `assistant_tick` (:383) polls the session and sends each tool call through `agent::call` + `mcp_next`. It collects answers from `assist.waiting: Vec<(usize, Receiver<ToolReply>)>` (:73). Any tool answered on another thread fits this pattern.
  - The transcript context menu (:885) has Copy / Pin / Leave out. Nothing for fork, edit or resend.
  - The chat list (:703) has open and delete, with no search and no rename.
  - The input (:999) has `@` completion only; there is no `/` handling.
- **Window cards** `crates/openstation-app/src/ui/aiwin.rs`
  - `enum Card { Approve{approval, reply, trust}, Ask{forms, tool, reply} }` (:122).
  - `mcp_next` (:203); `ai_trusts` (:239); `drop_cards_of` (:245).
  - **[2nd pass]** `Form::of` (:54-102) understands only a plain `enum` of strings, `number`, `integer`, `boolean` and text. It has no titled `oneOf` choices, no multi-select `array` enums and no `enumNames` labels. `Form::answer` (:105-118) always returns `action: "accept"` with **every** field, even empty optional ones. A third-party server's form (Fact 20) needs those additions, plus Decline and Cancel answers.
- **Tool layer** `crates/openstation-app/src/agent.rs`
  - `PRIMER` (:36, `agent/primer.md`).
  - `hidden()` (:66) hides `mcp.*` and `ai.*` from AI clients. `always_asks()` (:73).
  - `call()` (:336) returns a `Next`; `decide()` (:431) applies Plan/Ask/Auto.
  - **[2nd pass] How `call()` decides** (:336-428), in order:
    1. `view` is handled first.
    2. `spec_of` answers hidden commands as Unknown.
    3. A missing required value becomes a question.
    4. `always_asks` (`open save import station.new export.backup export.program export.geometry measure.export`, :73-85) goes to `file_command`.
    5. A spec with `edits:false` runs at once.
    6. Anything else is tried on a copy. With no changes it runs (so `reach.check` without `apply` runs); with changes it goes to `decide`.

    In Plan, `decide` answers "Plan mode: not applied" (:441-456). So a Plan-mode caller cannot change the station even before any copy is made.
  - **[2nd pass] `edits:false` is not "read-only".** `save` (commands.rs:125-134), `export.backup|program|geometry` (:143-160), `measure.export`, `ai.usage path=`, `ai.prices path=`, `settings.trace`, `settings.navigation`, `view.lines` and `frame.work` are all `edits:false`, yet they write files or the user's settings. Any rule that means "may only read" must use a dedicated predicate (Approach, `agent::is_reading`).
  - The MCP prompts `prompts()`/`get_prompt()` (:982/:1003) hold the four workflows (align to fixture, plate, reach, write program). These are the source material for the built-in skills.
- **Engine**
  - `crates/openstation-app/src/api/commands.rs` has `SPECS` (:34); the `ai.*` specs are at :1162-1390. `Spec { name, summary, params, edits, run }` (`api.rs:421-431`); the parameter kinds are already an enum named `Kind`, so the command classification D15 adds is a different type.
  - `api/assistcmds.rs` holds the handlers. `window_only` (:638) refuses without a window.
  - `api.rs:132` `SECRET_KEYS = ["key","token","secret","password","api_key"]` are masked in the Command line.
  - Console: `run_call` (:94), `after_call` (:127), `run_calls`/`drain_console_queue` (:182/:190). A failing call drops the rest of the queue. **[2nd pass]** `run_call` (ui/console.rs:94-123) sends `open` to `open_any` and a `simulate` of main to the window's Simulate command, and only the rest to `api::run`.
  - **[2nd pass]** `program.check` (commands.rs:3010-3024) returns **`Ok`** even when the program does not build: the message says "does not build (N diagnostics)". It covers stations and backups (`hook.rs:355-380`). `ai.chat.export` needs both `id` and `path` (commands.rs:1342-1349).
- **`AppAutomation`** (`hook.rs:31-46`) has five fields today: `state`, `last_sim`, `clip`, `templates`, `previews`. Several packages add fields (critic F4: M2-a3, M2-a5, M2-a8, M4-c5, M8-4a2 `ext`, this brief's `hooks`), so copies are made through one constructor `AppAutomation::trial_copy()` (Approach, Subagents).
- **Events that hooks need** (**[2nd pass]** corrected: the window opens and exports mostly without the engine)
  - Open:
    - `ui/shell.rs:505` `open_any` only dispatches.
    - A backup opens **in the background**: `ui/cell.rs:927` `open_backup` starts a task, and the station is replaced later in `install_backup` (`ui/cell.rs:959`). Smoke runs use the synchronous `load_backup` (:953).
    - A `.ostation` opens in `ui.rs:958` `load_station_file`.
    - A part import (`ui.rs:2308` `import_file`) is not an "opened" event.
    - File, New station: `ui/shell.rs:154` `open_new_station`.
    - Engine: `open` / `station.new`.
    - So "opened" must fire on success in `install_backup`, `load_station_file` and the new-station path, not in `open_any`.
  - Save:
    - `ui.rs:932` `save_station`. Save As sets `station_path`, then calls it (`ui/shell.rs:207-239`).
    - Engine: `save`.
  - Simulation done:
    - `ui.rs:1461` `finish_simulation` (station).
    - `ui/cell.rs:4410` `accept_cell_run` (a backup run, called from the run poll at :4401-4406).
    - Engine: `simulate`.
    - After M4-d1 (decision D20) every station run goes through `program::run_station`; the event still fires where a run's result is accepted (the engine's `simulate` and `finish_simulation`), not inside `run_station`, so it cannot fire twice.
  - Export:
    - Engine: `export.backup|program|geometry`.
    - **The window bypasses the engine**:
      - `ui/cell.rs:3350` (`cell.export`, Write backup);
      - `ui/cell.rs:3374` (`export_modules`);
      - `ui/programming.rs:997` (`write_program_tar`);
      - `ui/shell.rs:494` (`export_geometry`);
      - `ui/shell.rs:792` (`archive::export_package`, the transfer package; engine command `export.package` comes with M7-a5, decision D28).
  - Tool call: `agent::call`. It is also called from `mcpserve.rs:46-70` (headless) and from the window at `ui/aiwin.rs:196,523` and `ui/assistant.rs:410`.
- **MCP crate** `crates/mcp/src`. It is server only and depends only on `serde_json` (`Cargo.toml`).
  - `rpc.rs`: parse/request/notification/result/error.
  - `session.rs`: server side of both generations; `Question`, `ToolCall`, `ToolResult`, `Peer`.
  - `stdio.rs`: line framing, generic over `BufRead`/`Write`.
  - `http.rs`: server endpoint.
  - `sign.rs`: `sha256` (:23), `hmac_sha256`.
  - `b64.rs`; `lib.rs` (`MODERN = "2026-07-28"`, `LEGACY = ["2025-11-25","2025-06-18","2025-03-26"]`, error codes, `meta` keys).
  - ADR-013 (decisions.md:3179) assigns "MCP server **and client**, transports" to this crate.
- **HTTP**: `ai_core::http::Transport` (`crates/ai-core/src/http.rs:108`) streams body chunks with a cancel flag; WinHTTP on Windows. `ai_core::sse::Parser` (`sse.rs`) yields `{event, data}` and drops `id:`. **[2nd pass]** `HttpRequest` has a free `method` field (http.rs:15-24), so DELETE uses the same transport. `HttpHead` carries the response headers with a case-insensitive `header()` lookup (:65-80). The URL comment allows `http://` only "for this computer" (:18), so remote MCP servers must be `https://`.
- **[2nd pass] Headless MCP server and questions.** `--mcp --headless` (`mcpserve.rs:36-70`) uses `Env { window: false }`. For a client that can ask (`tc.can_ask`), an Ask-mode approval becomes an input request (`agent.rs:489-491`, `approve_question` :864). That is what lets the stage 5 client integration test answer the external server's approval through its `AskUser` fake.
- **Secrets**: `ai_core::secrets` (Credential Manager / memory store, `key_name`, `Helpers` for token commands); `AiSettings::secrets()` (:577).
- **Settings folder per system** (`recent.rs:21-44`): `%APPDATA%\OpenStation` on Windows, `~/Library/Application Support/OpenStation` on macOS, `$XDG_CONFIG_HOME/openstation` (else `~/.config/openstation`) elsewhere. A child process given a temp `APPDATA` / `HOME` / `XDG_CONFIG_HOME` therefore uses a temp profile.
- **Test harness**
  - `crates/openstation-app/tests/assistant_chat.rs`: `Scripted` transport (:20) replays Anthropic SSE turns (`turn()` :48); `setup()` (:75) keeps everything in memory.
  - `tests/mcp_station.rs:597` starts `env!("CARGO_BIN_EXE_openstation-app") --mcp --headless` as a real stdio MCP server. The MCP client tests reuse this server.
  - **[2nd pass]** Integration tests drive `Session` and the engine. They do not drive the egui window. The window's cards and panels are checked with `--demo-menu <scene>` screenshots today (SC-M8-02 lists `assistant`, `assistantauto`, `aiproviders`; e2e/scenarios/SC-M8-02-assistant.md:26). Stage 5 splits the same way: code tests for logic; for what is only visible in the window, the `--demo-menu` scene run through M2-a5's `ui::testkit::Headless::run_demo` (critic S12) with a small accessor, and the screenshot as visual evidence.

### What other packages land before stage 5 needs it (current ids)

| Interface | Package | Used here by |
|---|---|---|
| `ToolMode { Full, Deferred, Compact }`, `tool_search`, `call_tool`, the tool-name clash test | M8-2a5 | M8-5a1 (assistant-only tools), M8-5b4a (external tools in the search corpus) |
| `read_more`, `cap_result` (16 000 characters, `ResultStore`) | M8-2a6 | M8-5b4a (external results) |
| `ai.context` and `Breakdown.station` tagging | M8-2a7 | M8-5a2 (memory counted), M8-5a3 (`/context`) |
| `Chat.instructions`, `ai.instructions`, `ai.chat.new` and `ai.provider.test` aliases | M8-2a8 | M8-5a2 (`first_message` order), M8-5a3 (`/clear`), M8-5a4 (fork copies instructions) |
| `ui::testkit::Headless` | M2-a5 | every window half below |
| `fsutil::write_atomic` (critic S16) | first lander (M2-b4 in the waves) | M8-5a4 (index) |
| `netguard`, `HttpRequest.purpose`, `Settings.ai_enabled`, `tests/network_sites.rs` | M8-3c1 | M8-5a1 (folder opener), M8-5b4a |
| `AiSettings::with_store`, `keys_in_memory()`, `ai_core::secrets::Redactor` | M8-3c3 | every package's tests; M8-5a4, M8-5b4a |
| `program::run_station` | M4-d1 | M8-5b2 (where `simulation.finished` fires) |
| `crates/openstation-app/src/procjob.rs` | first lander (M8-4a2 in the waves) | M8-5b4a |

## What is missing

Against m8-ai.md 3.3 and 3.8, the stage 5 acceptance box, and section 6:

- **Skills.** No parser, catalog, activation tool, built-in skill files, user folder, slash invocation, Preferences list or `ai.skill.*` commands.
- **Memory.** No user or station memory files, no read/write tools, nothing sent to the model, no editor, no `ai.memory.*` commands. Compaction does not keep them.
- **Slash commands.** No `/` parsing or completion. `/compact`, `/clear`, `/model`, `/mode`, `/usage`, `/context`, `/skills`, `/memory` and `/export` do not exist. (`ai.context`, listed in m8-ai.md section 7, is built by M8-2a7; `/context` maps to it.)
- **Chat history.**
  - No search across chats.
  - No chat-to-station link. 3.3 says "linked to the station file".
  - No rename, no fork from a message, no edit and resend.
  - Export exists (`ai.chat.export`, Markdown/JSON), but `/export` does not.
  - The list loads every chat in full.
- **Subagents.** No read-only helper sessions, no parallel runs, no shared ledger, no `agent` tool, no `ai.agent.*` commands.
- **Hooks.** No event bus, hook store, runner, blocking rules, Preferences section or `hook.*` commands.
- **MCP client.**
  - Nothing in `mcp` for the client side: era probe, `initialize`, `server/discover`, pagination, MRTR, legacy server-to-client requests, Streamable HTTP client headers, session id, SSE reading or `subscriptions/listen`.
  - Nothing in the app: server config, secrets, process management, namespaced tools, permission cards for external tools, Preferences section, `ai.mcp.*` commands.
- **E2E scenarios** for each of the above.

## Facts

Agent Skills (open specification)

1. A skill is a folder with `SKILL.md` and optional `scripts/`, `references/`, `assets/`. Source: https://agentskills.io/specification. Quote: "A skill is a directory containing, at minimum, a `SKILL.md` file".
2. Front matter fields. Source: same page.
   - `name`: "Max 64 characters. Lowercase letters, numbers, and hyphens only. Must not start or end with a hyphen." It "Must not contain consecutive hyphens" and "Must match the parent directory name".
   - `description`: "Max 1024 characters. Non-empty. Describes what the skill does and when to use it."
   - Optional `license`, `compatibility` ("Max 500 characters"), `metadata` ("A map from string keys to string values"), and `allowed-tools` ("Space-separated string of pre-approved tools the skill may use. (Experimental)").
3. Progressive disclosure. Source: same page. Quote: "The `name` and `description` fields are loaded at startup for all skills"; "The full `SKILL.md` body is loaded when the skill is activated"; "Files (e.g. those in `scripts/`, `references/`, or `assets/`) are loaded only when required"; "Keep your main `SKILL.md` under 500 lines."
4. Client guide: where to scan. Source: https://agentskills.io/client-implementation/adding-skills-support. Quote: "The `.agents/skills/` paths have emerged as a widely-adopted convention for cross-client skill sharing", with table rows `~/.agents/skills/` (User, "Cross-client interoperability"). Also: "Some implementations also scan `.claude/skills/` ... for pragmatic compatibility".
5. Precedence and trust. Source: same guide. Quotes: "project-level skills override user-level skills."; "Log a warning when a collision occurs so the user knows a skill was shadowed."; "Consider gating project-level skill loading on a trust check".
6. Lenient parsing. Source: same guide. Quotes: "Name doesn't match the parent directory name → warn, load anyway"; "Description is missing or empty → skip the skill"; "YAML is completely unparseable → skip the skill, log the error". On unquoted colons: "Consider a fallback that wraps such values in quotes".
7. Dedicated activation tool. Source: same guide. Quote: "Register a tool (e.g., `activate_skill`) that takes a skill name and returns the content. This is required when the model can't read files directly". Also: "constrain the `name` parameter to the set of valid skill names (e.g., as an enum in the tool schema)" and "If no skills are available, don't register the tool at all."
8. Wrapping, resources, compaction. Source: same guide. Quotes: "consider wrapping skill content in identifying tags", with example `<skill_content name="pdf-processing">` ... `<skill_resources>`. "it should **not eagerly read them**". "**exempt skill content from pruning**". "If the model (or user) attempts to load a skill that's already in context, you can skip the re-injection".
9. User activation and filtering. Source: same guide. Quotes: "The most common pattern is a **slash command or mention syntax** (`/skill-name` or `$skill-name`) that the harness intercepts". "**Hide filtered skills entirely** from the catalog", and among the reasons "The skill has opted out of model-driven activation (e.g., via a `disable-model-invocation` flag)".
10. Claude Code extra fields (prior art). Source: https://code.claude.com/docs/en/skills.
    - `disable-model-invocation`: "Set to `true` to prevent Claude from automatically loading this skill."
    - `user-invocable`: "Set to `false` when only Claude should invoke the skill".
    - `argument-hint`: "Hint shown during autocomplete".
    - `$ARGUMENTS`: "All arguments passed when invoking the skill. When no placeholder receives an argument, Claude Code appends them as `ARGUMENTS: <value>`". `$N`: "Shorthand for `$ARGUMENTS[N]`".
    - **[2nd pass]** Indexing is 0-based: `$ARGUMENTS[N]` is "Access a specific argument by 0-based index, such as `$ARGUMENTS[0]` for the first argument".
    - **[2nd pass]** Splitting: "Indexed arguments use shell-style quoting, so wrap multi-word values in quotes to pass them as a single argument. For example, `/my-skill "hello world" second` makes `$0` expand to `hello world` and `$1` to `second`. The `$ARGUMENTS` placeholder always expands to the full argument string as typed." Escaped or unbalanced quotes are not described. OpenStation's choice: an unbalanced quote runs to the end of the text.
    - Listing cap: "truncated at 1,536 characters in the skill listing" (the whole sentence: "the combined `description` and `when_to_use` text is truncated at 1,536 characters").
    - **[2nd pass]** In Claude Code, `allowed-tools` "Accepts a space- or comma-separated string, or a YAML list". OpenStation ignores the field anyway, but the reader must not fail on the list form.

MCP, 2025 generation (2025-11-25; the shapes OpenStation's server already answers)

11. Handshake. Source: https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle. Quotes: "The client **MUST** initiate this phase by sending an `initialize` request containing: Protocol version supported, Client capabilities, Client implementation information". "After successful initialization, the client **MUST** send an `initialized` notification". "The client **SHOULD NOT** send requests other than pings before the server has responded to the `initialize` request."
12. Version reply. Source: same page. Quote: "If the client does not support the version in the server's response, it **SHOULD** disconnect."
13. Timeouts. Source: same page. Quote: "Implementations **SHOULD** establish timeouts for all sent requests ... the sender **SHOULD** issue a cancellation notification for that request and stop waiting".
14. stdio shutdown (2025). Source: same page. Quote: "First, closing the input stream to the child process (the server) ... Waiting for the server to exit, or sending `SIGTERM` ... Sending `SIGKILL`".
15. stdio framing. Source: https://modelcontextprotocol.io/specification/2025-11-25/basic/transports. Quotes: "The client launches the MCP server as a subprocess."; "Messages are delimited by newlines, and **MUST NOT** contain embedded newlines."; "The client **MAY** capture, forward, or ignore the server's `stderr` output and **SHOULD NOT** assume `stderr` output indicates error conditions."
16. Streamable HTTP client (2025). Source: same page.
    - "The client **MUST** include an `Accept` header, listing both `application/json` and `text/event-stream`".
    - "The client **MUST** support both these cases."
    - "The server **MAY** send JSON-RPC *requests* and *notifications* before sending the JSON-RPC *response*."
    - "clients using the Streamable HTTP transport **MUST** include it in the `MCP-Session-Id` header on all of their subsequent HTTP requests".
    - "When a client receives HTTP 404 in response to a request containing an `MCP-Session-Id`, it **MUST** start a new session".
    - "Clients that no longer need a particular session ... **SHOULD** send an HTTP DELETE". Also: "The server **MAY** respond to this request with HTTP 405 Method Not Allowed".
    - "the client **MUST** include the `MCP-Protocol-Version: <protocol-version>` HTTP header on all subsequent requests".
    - **[2nd pass] Replies to server requests (2025).** "The body of the POST request **MUST** be a single JSON-RPC *request*, *notification*, or *response*." For a response or notification: "the server **MUST** return HTTP status code 202 Accepted with no body". So in the 2025 era, the client answers an `elicitation/create` that arrives on the SSE stream with a **new POST** carrying the JSON-RPC response and the session header.
    - **[2nd pass] Disconnects and resumption (2025).**
      - Disconnects: "Disconnection **SHOULD NOT** be interpreted as the client cancelling its request." "To cancel, the client **SHOULD** explicitly send an MCP `CancelledNotification`."
      - Early close by the server: "After the server has sent an SSE event with an event ID to the client, the server **MAY** close the *connection* (without terminating the *SSE stream*) at any time ... The client **SHOULD** then "poll" the SSE stream by attempting to reconnect." "The client **MUST** respect the `retry` field".
      - Resumption: "it **SHOULD** issue an HTTP GET to the MCP endpoint, and include the `Last-Event-ID` header".

      So a 2025 server may legitimately close a `tools/call` stream before the response arrives. Re-sending the call with a new id (the 2026 rule) would run it twice there.
    - Source for this whole group: https://modelcontextprotocol.io/specification/2025-11-25/basic/transports (opened 2026-12-23).
17. Tools. Source: https://modelcontextprotocol.io/specification/2025-11-25/server/tools.
    - `tools/list` "supports pagination" (`cursor` / `nextCursor`).
    - "When the list of available tools changes, servers that declared the `listChanged` capability **SHOULD** send a notification" (`notifications/tools/list_changed`).
    - Tool names: "uppercase and lowercase ASCII letters (A-Z, a-z), digits (0-9), underscore (\_), hyphen (-), and dot (.)", "between 1 and 128 characters".
18. Client duties for tools. Source: same page. Quote: "there **SHOULD** always be a human in the loop with the ability to deny tool invocations." Clients SHOULD "Prompt for user confirmation on sensitive operations", "Show tool inputs to the user before calling the server", "Validate tool results before passing to LLM", "Implement timeouts for tool calls", "Log tool usage for audit purposes". Also: "clients **MUST** consider tool annotations to be untrusted unless they come from trusted servers."
19. Annotations. Source: https://modelcontextprotocol.io/specification/2025-11-25/schema (ToolAnnotations).
    - `readOnlyHint`: "If true, the tool does not modify its environment. Default: false".
    - `destructiveHint`: "Default: true".
    - "Clients should never make tool use decisions based on ToolAnnotations received from untrusted servers."
    - `CallToolResult.isError`: "Any errors that originate from the tool SHOULD be reported inside the result object".
20. Elicitation (client side). Source: https://modelcontextprotocol.io/specification/2025-11-25/client/elicitation.
    - "Clients that support elicitation **MUST** declare the `elicitation` capability"; "an empty capabilities object is equivalent to declaring support for `form` mode only".
    - "MCP clients **MUST**: Provide UI that makes it clear which server is requesting information; Respect user privacy and provide clear decline and cancel options; For form mode, allow users to review and modify their responses before sending".
    - Actions are `accept` (with `content`), `decline`, `cancel`.
    - "Server sends an `elicitation/create` request with a mode not declared in client capabilities: `-32602` (Invalid params)".
    - The schema is "limited to flat objects with primitive properties only".
    - **[2nd pass] Field shapes the form must handle (2025-11-25):**
      - string, with `minLength`/`maxLength`/`pattern`/`format`; "Supported formats: `email`, `uri`, `date`, `date-time`";
      - number/integer, with `minimum`/`maximum`;
      - boolean;
      - a single-select `enum`, or `oneOf` of `{const, title}`;
      - a multi-select `"type": "array"` with `items.enum` or `items.anyOf`, plus `minItems`/`maxItems`;
      - `default` on any of them ("Clients that support defaults SHOULD pre-populate form fields").
    - **[2nd pass]** "Clients **MUST** treat requests without a `mode` field as form mode." URL mode exists ("Servers **MUST** use URL mode for interactions involving such sensitive information"). OpenStation does not declare it.
    - **[2nd pass] 2025-06-18** (https://modelcontextprotocol.io/specification/2025-06-18/client/elicitation, opened 2026-12-23) declares the capability as `"elicitation": {}`. Its enum schema carries `"enumNames": ["Option 1", ...]` labels. This settles the former A-S5-5.
21. Sampling, as an argument for not offering it. Source: schema page, `CreateMessageRequest`. Quote: "The client should also inform the user before beginning sampling, to allow them to inspect the request (human in the loop)". `ListRootsRequest` is "Sent from the server to request a list of root URIs".

MCP, 2026-07-28

22. Stateless, no handshake. Source: https://modelcontextprotocol.io/specification/2026-07-28/changelog. Quote: "remove the `initialize`/`notifications/initialized` handshake. Every request now carries its protocol version and client capabilities in `_meta` (`io.modelcontextprotocol/protocolVersion`, `io.modelcontextprotocol/clientCapabilities`). Clients SHOULD identify themselves on each request (`io.modelcontextprotocol/clientInfo`)".
23. Sessions and resumption removed. Source: same changelog. Quotes: "Remove protocol-level sessions and the `Mcp-Session-Id` header"; "A broken response stream loses the in-flight request; clients **MUST** re-issue it as a new request with a new request ID".
24. Change notifications. Source: same changelog. Quote: "Replace the HTTP GET endpoint and `resources/subscribe`/`resources/unsubscribe` with `subscriptions/listen` ... Clients opt in to specific types (`toolsListChanged`, ...)". The filter and the acknowledgement are at https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/subscriptions: "The server **MUST** send `notifications/subscriptions/acknowledged` as the first message"; on stdio, cancel by "send `notifications/cancelled` referencing the `subscriptions/listen` request ID".
25. Ping and roots removed; deprecations. Source: same changelog. Quotes: "Remove `ping`, `logging/setLevel`, and `notifications/roots/list_changed`." "Deprecate the Roots, Sampling, and Logging features ... new implementations should not add support for them."
26. `resultType` and MRTR. Source: same changelog. Quote: "All results now carry a required `resultType` field ... Clients **MUST** treat results from earlier-protocol servers that omit the field as `"complete"`".
27. MRTR client rules. Source: https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/mrtr.
    - "the client **MUST** construct the requested inputs before retrying the original request".
    - "the client **MUST** echo back the exact value of that field [`requestState`] ... **MUST NOT** inspect, parse, modify".
    - "The JSON-RPC `id` **MUST** be different between the initial request and the retry".
    - `InputRequiredResult` is possible on `prompts/get`, `resources/read` and `tools/call`.
    - "Servers **MUST NOT** send an `inputRequests` that the client has not declared support for in its capabilities."
    - **[2nd pass] Shapes.**
      - "An `InputRequests` object is a map of server-client requests. Keys are server-assigned string identifiers; values are request objects", each `{"method": "elicitation/create", "params": {...}}`.
      - "An `InputResponses` object is a map ... Keys correspond to the keys in the `InputRequests` map".
      - The retry carries `params.inputResponses` and `params.requestState` next to the original params. OpenStation's own server reads them there (`crates/mcp/src/session.rs:475-481`).
    - **[2nd pass] Retry rules.**
      - "If the `InputRequiredResult` does not contain a `requestState` field, the client **MUST NOT** include one in the retry."
      - "If the `InputRequiredResult` does *not* contain the `inputRequests` field, the client **MAY** retry the original request immediately."
      - The fields "**MUST NOT** be used for any other request that the client may be sending in parallel."
      - OpenStation's own server sends its first `input_required` **without** a `requestState` (session.rs:822), so a test against it exercises the omit rule.
28. HTTP headers (2026). Source: https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http.
    - "Every POST request to the MCP endpoint **MUST** include an `MCP-Protocol-Version` header."
    - `Mcp-Method` is "Required For: All requests"; `Mcp-Name` (from "`params.name` or `params.uri`") for "`tools/call`, `resources/read`, `prompts/get`".
    - "clients **MUST** encode it using the Base64 sentinel format": `=?base64?{Base64EncodedValue}?=`. **[2nd pass]** When exactly:
      - Plain values may hold "visible ASCII characters (0x21-0x7E), space (0x20), and horizontal tab (0x09)".
      - Encode "When a value cannot be safely represented as a plain ASCII header value (e.g., it contains non-ASCII characters, control characters, or has leading/trailing whitespace)". Inner spaces stay plain.
      - "clients **MUST** also Base64-encode any plain-ASCII value that matches the sentinel pattern".
      - The markers "**MUST** appear exactly as shown (lowercase)".
    - "The client **MUST NOT** send JSON-RPC *responses*."
    - "closing the SSE response stream is itself the cancellation signal". The note around it: "`notifications/cancelled`, is used only on the stdio transport".
    - **[2nd pass]** On the response stream, "The server **MUST NOT** send independent JSON-RPC *requests*". "Resumable SSE streams via `Last-Event-ID` are not supported." "If the server does not implement the requested RPC method, it **MUST** respond with `404 Not Found` and a JSON-RPC error with code `-32601`".
29. `x-mcp-header`. Source: same page. Quote: "While the use of `x-mcp-header` is optional for servers, clients **MUST** support this feature." Parameters are mirrored as `Mcp-Param-{name}`. "Clients using the Streamable HTTP transport **MUST** reject tool definitions where any `x-mcp-header` value violates these constraints ... exclude the invalid tool". "Clients using other transports (e.g., stdio) **MAY** ignore `x-mcp-header` annotations entirely." **[2nd pass]** The full constraint list:
    - "**MUST NOT** be empty";
    - "**MUST** match HTTP field-name token syntax (`1*tchar`, RFC 9110 Section 5.1)", with no control characters;
    - "**MUST** be case-insensitively unique among all `x-mcp-header` values in the `inputSchema`";
    - "**MUST** only be applied to parameters with primitive types (integer, string, boolean). Parameters with type `number` are not permitted. Integer values **MUST** be within the safe range for JavaScript (−2^53+1 to 2^53−1)";
    - "**MUST** only be applied to properties that are *statically reachable* from the schema root: reachable via a chain consisting solely of `properties` keys", not through `items`, `oneOf`/`anyOf`/`allOf`/`not`, `if`/`then`/`else` or `$ref`. Nested objects reached only through `properties` are allowed.

    Values:
    - string as-is; integer as decimal; boolean as `"true"`/`"false"`;
    - "Parameter value is `null`: Client MUST omit the header"; a parameter absent from the arguments: omit the header too.
30. HTTP era detection. Source: same page. Quote: "On `400 Bad Request`, the client **SHOULD** inspect the response body before falling back ... If the body is empty or is not a recognized modern JSON-RPC error, fall back to `initialize`". **[2nd pass]** The spec never says which codes are "recognized modern" errors for a `server/discover` probe, and `server/discover` is mandatory for modern servers ("Servers **MUST** implement it", https://modelcontextprotocol.io/specification/2026-07-28/server/discover). A `-32601` answer to the probe is therefore **not** taken as modern: see the probe rule in Approach (an OpenStation choice, A-S5-8). The `DiscoverResult` shape is `{"resultType": "complete", "supportedVersions": [...], "capabilities": {...}, "_meta": {"io.modelcontextprotocol/serverInfo": {...}}, "instructions": "...", "ttlMs": n, "cacheScope": "public"|"private"}` (same page).
31. stdio era detection and messages. Source: https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio.
    - The client "**SHOULD** probe with `server/discover` before sending any other request".
    - "The server returns any other error, or does not respond within a reasonable timeout: the server is legacy. Fall back to the `initialize` handshake."
    - "The fallback **MUST NOT** be keyed to one specific error code".
    - "The client **MUST NOT** write JSON-RPC *responses*." "The server **MUST NOT** write JSON-RPC *requests* to `stdout`."
    - Shutdown on Windows: "clients can use `TerminateProcess` or Job Objects".
    - "If the server process exits unexpectedly, the client **SHOULD** restart it."
    - **[2nd pass]** The probe outcomes in full:
      - "The server returns a `DiscoverResult`: the server is modern. Select a mutually supported version from `supportedVersions`".
      - "The server returns a recognized modern JSON-RPC error such as `UnsupportedProtocolVersionError` ... Do **not** fall back to `initialize`."
      - "legacy servers respond to unknown pre-`initialize` requests with implementation-defined errors (commonly `-32601` or `-32602`) or not at all."
    - **[2nd pass]** Cancellation: "To cancel an in-flight request, the client **MUST** send a `notifications/cancelled` notification referencing the request's ID." "Servers **SHOULD** exit promptly when their standard input is closed".
32. Cache the era. Source: https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning. Quote: "Clients **SHOULD** cache the result for the lifetime of the server process (stdio) or origin (HTTP)". On `UnsupportedProtocolVersionError` (`-32022`, with `data.supported`): "The client **SHOULD** select a mutually supported version from the `supported` list and retry the request".

Provider tool-name limits (namespacing)

33. Anthropic tool `name` "Must match the regex `^[a-zA-Z0-9_-]{1,128}$`". Source: https://platform.claude.com/docs/en/agents-and-tools/tool-use/define-tools
34. OpenAI function name: "Must be a-z, A-Z, 0-9, or contain underscores and dashes, with a maximum length of 64." Source: https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create.md
35. Gemini FunctionDeclaration name: "Must be a-z, A-Z, 0-9, or contain underscores, colons, dots, and dashes, with a maximum length of 128." Source: https://aistudio.google.com/api-reference/caching (redirected from ai.google.dev/api/caching).

Prior art (conventions users already know; not requirements)

36. Memory files. Source: https://code.claude.com/docs/en/memory.
    - "CLAUDE.md files are markdown files that give Claude persistent instructions ... Claude reads them at the start of every session."
    - "the first 200 lines or 25KB of `MEMORY.md`, whichever comes first, load at session start."
    - "The `/memory` command lists your CLAUDE.md, CLAUDE.local.md, and other memory file locations ... Select any file to open it in your editor."
    - "CLAUDE.md content is delivered as a user message after the system prompt, not as part of the system prompt itself."
37. Hooks. Source: https://code.claude.com/docs/en/hooks.
    - Events include `SessionStart`, `PreToolUse` ("Before a tool call executes. Can block it"), `PostToolUse`, `Stop`, `PreCompact`.
    - "**Blocking error**: your hook exits 2. On events that can block, Claude Code stops the action."
    - "Even a `permissionDecision` of `"allow"` doesn't let the action through" (on exit 2).
    - "use the permission system rather than a hook to enforce an allow or deny."
    - Default timeout: "Command, HTTP, and MCP tool hooks: 600 seconds."
38. Subagents. Source: https://code.claude.com/docs/en/sub-agents.
    - "Each subagent runs in its own context window with a custom system prompt, specific tool access, and your permission rules."
    - "Subagents are Markdown files with YAML frontmatter." "Only `name` and `description` are required."
    - "Claude uses each subagent's description to decide when to delegate tasks."
    - "For independent investigations, spawn multiple subagents to work simultaneously."
    - **[2nd pass, corrected]** The concurrency limit is large, not a small cap: "the default on your machine depends on its memory: **More than 4 GB**: 64 subagents; **4 GB or less**: 32 subagents". Nesting is allowed by default: "a subagent can spawn subagents of its own, up to three layers below the main conversation". OpenStation's 3 at once and depth 1 are therefore OpenStation choices, kept small for cost. They are not prior art.
    - Explore: "A fast agent optimized for searching and analyzing codebases"; its tools exclude "Edit, Write, and NotebookEdit".
    - Front matter names: `tools` ("a comma-separated string such as `Read, Grep, Bash` or a YAML list"), `model`, `maxTurns` ("Maximum number of agentic turns before the subagent stops"). **[2nd pass]** The brief's own definition key is renamed `max_turns` to `maxTurns` to match.
39. MCP server config shape. Source: https://code.claude.com/docs/en/mcp. `mcpServers` entries carry `command`/`args`/`env`, or `type: "http"` with `url` (and `headers`). Quote: "`${VAR}`: expands to the value of environment variable `VAR`"; "`${VAR:-default}`". Also: "Claude Code prompts for approval in interactive sessions before using project-scoped servers". And: "If a refresh request fails, Claude Code keeps the server's previously discovered tools".

Repository facts

40. AI clients never get `ai.*` or `mcp.*` commands. Source: `crates/openstation-app/src/agent.rs:66` `fn hidden(command) -> command.starts_with("mcp.") || command.starts_with("ai.")`.
41. A queued engine call that fails drops the rest of the queue. Source: `crates/openstation-app/src/ui/console.rs:187-215`: "Run queued commands in order until one goes to the background ... or one fails (the rest are dropped)."
42. Values of `key=`, `token=`, `secret=`, `password=` and `api_key=` are masked. Source: `crates/openstation-app/src/api.rs:132`. Other parameter names (`headers=`, `env=`) are **not** masked.

Added by the second pass (each source opened 2026-12-23)

43. 2026 subscriptions. Source: https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/subscriptions.
    - The params carry `"notifications": {"toolsListChanged": true, ...}`.
    - "The server **MUST** send `notifications/subscriptions/acknowledged` as the first message".
    - The subscription id "is the JSON-RPC ID of the `subscriptions/listen` request".
    - Cancel: "close the SSE stream (HTTP) or send `notifications/cancelled` referencing the `subscriptions/listen` request ID (stdio)".
44. 2025 tasks. Source: https://modelcontextprotocol.io/specification/2025-11-25/schema (`ToolExecution`). `taskSupport` "required": "Tool requires task-augmented execution". OpenStation does not declare `tasks`, so a 2025 tool with `execution.taskSupport == "required"` cannot be called; it is left out of the list with a warning. 2026-07-28 moved tasks to an extension (changelog item 6).
45. 2025 cancellation params. Source: same schema page, `CancelledNotificationParams`. `requestId`: "This MUST be provided for cancelling non-task requests". `reason`: "An optional string". Also: "A client MUST NOT attempt to cancel its `initialize` request."
46. `std::io::pipe` is stable since Rust **1.87.0** ("Creates an anonymous pipe"). Source: https://doc.rust-lang.org/std/io/fn.pipe.html. The workspace MSRV is 1.95 (`Cargo.toml:9`), so in-process stdio tests may use it (former A-S5-3).
47. `CREATE_NO_WINDOW` = `0x08000000`: "The process is a console application that is being run without a console window." Source: https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags. Set it with `std::os::windows::process::CommandExt::creation_flags`.
48. `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` = `0x00002000`: "Causes all processes associated with the job to terminate when the last handle to the job is closed. This limit requires use of a JOBOBJECT_EXTENDED_LIMIT_INFORMATION structure." Source: https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_basic_limit_information.
49. Claude Code MCP config details. Source: https://code.claude.com/docs/en/mcp.
    - "If a referenced environment variable isn't set and has no default value, the config still loads."
    - "If you set a variable to an empty string, it counts as set, so a `${VAR:-default}` reference expands to the empty string rather than to `default`."
    - Namespaced names replace "any character outside `A-Z`, `a-z`, `0-9`, `_`, and `-` ... with `_`" (stated for the plugin form `mcp__plugin_<plugin>_<server>__<tool>`).
50. Agent Skills scan bounds. Source: https://agentskills.io/client-implementation/adding-skills-support. "Set reasonable bounds (e.g., max depth of 4-6 levels, max 2000 directories)". It also says the catalog may sit in "a dedicated skill-activation tool" description: "tool description embedding is cleaner when you have a dedicated activation tool". OpenStation's depth 1 / 500 folders is a stricter choice.

## Assumptions / unverified

- **A-S5-1. `AppState` is `Send`.** Not checked; the design needs it to run a subagent's tools on a copy on a worker thread. To verify: a compile-time test `fn assert_send<T: Send>() {}` called with `AppAutomation` in WP M8-5b1. If it is not `Send`, the fallback is tool calls marshalled back to the window thread, run on a trial copy there, serially. Same safety, less parallelism.
- **A-S5-2. Windows process flags.** The flag values are verified (Facts 47-48). Still unverified: that a GUI-subsystem OpenStation starting `npx`/`uvx` with `CREATE_NO_WINDOW` really shows no console, and that `AssignProcessToJobObject` on a `std::process::Child` handle works without admin rights. CI runners usually run with admin rights, so only the development PC (Windows, no C compiler, no admin rights) can settle the second point. To verify: the first M8-5b4a run there, with a screenshot. The job object code itself is `procjob.rs` (decision D13); its first lander's tests cover the kill-on-close behaviour.
- **A-S5-3.** Verified, now Fact 46.
- **A-S5-4. Switching model inside a chat with preserved thinking.** Unverified whether Anthropic accepts earlier turns' thinking blocks produced by another model. Design: `/model` to another model of the same provider strips each assistant message's `native` replay data before the next turn, and says so in a notice. A different provider starts a new chat. To verify: live, with a key (`docs/plan/m8-live.md`, which lists this assumption).
- **A-S5-5.** Verified (Fact 20, 2025-06-18 bullet). Note: the 2025-03-26 version in `mcp::LEGACY` has no elicitation, so a server that negotiates it never asks.
- **A-S5-8. HTTP probe classification (an OpenStation choice).** The spec leaves open which errors to a `server/discover` POST are "recognized modern" (Fact 30). The rule used:
  - **modern**: a 200 whose result has `supportedVersions`; or a 400 with a JSON-RPC error `-32022` (retry with a supported version), `-32020` or `-32021`;
  - **legacy** (fall back to `initialize`): everything else, including a 200 with a JSON-RPC error, `-32601`, an empty or non-JSON body, 404 and 405;
  - if `initialize` also fails, the error quotes both answers.

  To verify: against real third-party servers (A-S5-6).
- **A-S5-9. Quoting in `hook.add run="a; b"`.** Unverified whether `api::Call::parse` keeps `;` inside a quoted value, and whether `api::parse_script` splits there. To verify: read `api.rs` (`parse`, `parse_script`) at implementation. If it splits, `hook.add` takes repeated `run=` values, or `run` is stored without `;` and split by the hook runner only.
- **A-S5-6. Third-party servers.** Real third-party MCP servers (npx/uvx based, remote HTTP, OAuth-protected) are untested. Tests use OpenStation's own server and in-process toy servers. Stays [UNVERIFIED] until a real server is used.
- **A-S5-7. Skills written for other assistants.** Real skills from `~/.agents/skills` or `~/.claude/skills` may reference tools OpenStation lacks (Bash, Read). They load; their tool references simply fail. Real-world compatibility is [UNVERIFIED] until tried with real skill folders (with the user's OK, since those folders are the user's).
- **OpenStation choices (not facts; log each as such in decisions.md):**
  - caps: memory sent at most 6 000 characters per scope, the skill catalog at most 8 000 characters, descriptions cut at 1 024;
  - at most 3 subagents at once, 12 turns each, depth 1 (Claude Code allows 64 and 3 levels, Fact 38; ours is a cost choice);
  - external server trust default `ask` (see Questions 6);
  - the HTTP probe rule (A-S5-8);
  - external tool results go through M8-2a6's `cap_result` (16 000 characters, the rest by `read_more`), like every other tool result;
  - timeouts: 10 s probe / initialize, 120 s tool call;
  - hook timeout: the engine command's own run, no extra limit, since commands are synchronous.

## Approach

### Common rules

- Everything is in `openstation-app` except the MCP client protocol (`crates/mcp/src/client/`) and one tag in `ai_core::context::breakdown` (M8-5a2).
- No new crates. Front matter is parsed by our own small lenient reader; SSE in `mcp` by its own 60-line reader (`mcp` must not depend on `ai-core`). No new copy of a shared primitive (decision D11): the station memory key and long tool names reuse the existing `mcp::sign::sha256`, header values the existing `mcp::b64`; when the `codec` crate is approved and lands, its package moves those callers.
- **No `.ostation` format change** in stage 5 (station memory lives in the profile), so decision D19's version allocation does not apply here.
- **Assistant-only tools** are added in `assistant::tools()`: `skill`, `skill_read`, `memory_read`, `memory_write`, `agent`, and `mcp__<server>__<tool>`.
  - They are not engine commands, because AI clients must never reach them (Fact 40), but each is a thin wrapper over the same function an engine command uses (engine rule).
  - Built-in names never collide with engine tool names: M8-2a5's clash test (which already lists `tool_search`, `call_tool`, `read_more`) gains `skill`, `skill_read`, `memory_read`, `memory_write`, `agent`, and asserts no engine tool name starts with `mcp__`.
  - **Tool modes (M8-2a5).** In every `ToolMode` (`Full`, `Deferred`, `Compact`) the five built-in assistant-only tools are always loaded, never deferred (they are few and small). External `mcp__*` tools are `deferred: true` in `Deferred` mode and are added to the corpus `agent::search_tools` scores (name and description words), so `tool_search` finds them and `call_tool` reaches them; in `Compact` mode they are left out and the panel says so.
  - **[2nd pass] Dispatch.** Add `assistant/extras.rs`:
    ```rust
    pub enum Extra { Skill, SkillRead, MemoryRead, MemoryWrite, Agent, External(String /*namespaced*/) }
    pub fn route(name: &str, hub: Option<&McpHub>) -> Option<Extra>;
    ```
    The three call sites must call `route` **before** `agent::call`:
    - `assistant_tick` (ui/assistant.rs:408-413);
    - `run_tool_headless` (session.rs:649), which needs the context (`&ExtrasCtx { ai, skills, memory, hub }`) as a new argument;
    - the subagent runner.

    `call_tool` (M8-2a5) unwraps to an `mcp::ToolCall` with the inner name first, so the router sees the real name. `read_more` stays handled inside `Session` (M8-2a6). `Skill`, `SkillRead` and `MemoryRead` answer at once. `MemoryWrite` in Ask, `External`, and `Agent` answer later through a `Receiver<ToolReply>` pushed to `assist.waiting`, the same pattern as cards. Headless: Ask works as Plan, as today.
- **One profile folder, isolated in tests (decision D16).**
  - Every new file path (skills, memory, agents, hooks, `ai-mcp.json`, the chat index) comes from `AiSettings::profile_dir(&self)` (= the parent of `where_`), never from `AiSettings::folder()`.
  - Tests that need files build their settings with M8-3c3's API: `AiSettings::with_store(Some(tmp), Arc::new(MemoryStore))`. `secrets()` returns the injected store and `keys_in_memory()` is true, so no test reaches the real OS store. There is no stage 5 flag of its own.
  - If M8-3c3 has not landed when M8-5a1 starts (the critic's waves place M8-5a1 in wave 8 and M8-3c3 in wave 10), M8-5a1 adds exactly M8-3c3's two items, `AiSettings::with_store(folder: Option<PathBuf>, store: Arc<dyn SecretStore>)` and `keys_in_memory()`, with the same signatures and the `secrets()` change; M8-3c3 then adds the environment variable, the `Redactor` and the rest without renaming anything.
  - Child processes in tests get a temp profile through the settings-folder variables (`APPDATA` on Windows, `HOME` on macOS, `XDG_CONFIG_HOME` elsewhere) and `OPENSTATION_SECRET_STORE=memory` (M8-3c3).
  - The "other assistants" folders come from a `home: Option<&Path>` argument: the window passes the user's home (`%USERPROFILE%` on Windows, `$HOME` elsewhere), tests pass a temp folder.
  - Unit test `stage5_paths_come_from_the_instance_profile`: with `with_store(Some(tmp), MemoryStore)`, the skills folder, memory files, `hooks.json`, `ai-mcp.json` and the chat index resolve under `tmp`, and `secrets()` is the injected store.
- **Secrets are scrubbed (decision D16).** Every secret value stage 5 reads (an MCP server's `${secret:NAME}`, its bearer token, a helper's token) is registered with `ai_core::secrets::Redactor` (M8-3c3) when read, so a server that echoes it is scrubbed at the sinks. The chat index and the `<id>.txt` transcripts are written from the already-scrubbed chat that `save_chat` writes. There is one `SECRET_KEYS` list (`api.rs`); stage 5 adds no second one.
- **One "read-only" rule (decision D15).** Add `pub fn is_reading(spec: &Spec) -> bool` in `agent.rs` (in M8-5b1, its first user):
  - with the explicit command kind D15 adds to `api::Spec` (Read, Edit, Setting, File, Controller; a type distinct from the parameter enum `Kind`, written `CmdKind` here; the package that introduces it names it): `spec.kind == CmdKind::Read && !hidden(spec.name)`;
  - per call, a read-only caller (a subagent, a `tool.before` hook) is also refused any call that **supplies** a parameter of `Kind::File` ("a read-only run cannot write files"), so `simulate` runs but `simulate log=x` does not.
  - **Interim, while `Spec` has no `kind` field** (critic C23): `is_reading` = `!spec.edits && !always_asks(name) && !hidden(name)`, the name does not start with `hook.`, `settings.`, `view.` or `frame.`, no parameter is `Kind::File`, the name does not start with `controller.` unless it is `controller.state|execlog|modules|signals|log|discover`, and the name is not in `SETTING_COMMANDS` (`collision.live`, `display.global`, `snap.mode`, `perf.orbit`, `log.level`, plus whatever later briefs mark Setting). When the field lands, the body becomes the one-line kind check and the test stays.

  Subagent tool lists, `tool.before` hooks and (later) the extension and allow-rule checks use it. Unit test `is_reading_matches_the_known_lists` asserts:
  - true for `overview`, `find`, `describe`, `program.check`, `rapid.read`, `measure.list`, `simulate`;
  - false for `save`, `export.program`, `export.backup`, `measure.export`, `ai.usage`, `settings.trace`, `view.lines`, `frame.work`, `open`, `align`, and, for each of `controller.start`, `collision.live`, `display.global`, `snap.mode` that exists in `api::specs()` when the test runs, false as well.
- **Copies of the automation state.** Every copy stage 5 makes (subagents, hook tests, try-on-copy) is `AppAutomation::trial_copy(&self)`: `state.scratch()`, `templates.clone()`, and every other field empty (no `last_sim`, no `clip`, no `previews`, an empty `HookSet`, no extension host). If no earlier package has added it, M8-5b1 adds it (critic F4), so a field added later only needs one line there.
- **Network and processes (decision D6).** Stage 5's only network or spawn sites are in M8-5b4a (MCP servers) and the folder opener of M8-5a1. Each calls `netguard::check` immediately before the OS call and is listed in `tests/network_sites.rs` (M8-3c1) with its purpose: `McpClient` for a stdio server spawn (`Reach::Spawn`) and for MCP HTTP requests (`HttpRequest.purpose = Purpose::McpClient`, checked inside the transport); `Spawn` for the folder opener. `McpClient` is allowed only while the assistant is on (`Settings.ai_enabled`, M8-3c1, default off). If M8-5a1 lands before M8-3c1, M8-3c1 guards its folder opener with the other already-landed sites. Every test that sends through a real transport calls `netguard::allow(...)` first.
  - *Fallback if the user declines the `netguard` crate:* the same functions live in an `ai_core::netguard` module (D6's fallback); the call sites above call that module instead; nothing else in this brief changes.
- **Tools are fixed per chat** (stage 2 rule: unchanged prefix). The skill catalog and the external tool list are taken when a chat starts. Changes apply to new chats, and `/skills` says so. An MCP `tools/list_changed` during a chat shows a notice "new tools from X: start a new chat to use them".
- **What the model gets, and where.** The system prompt stays identical across chats. The first user message gets, in this order: `<instructions>` (M8-2a8's per-chat instructions, when set), `<memory scope="user">`, `<memory scope="station" of="...">`, `<station>` (the overview), then the request. This is the same placement Claude Code uses for CLAUDE.md (Fact 36). One function builds it (`first_message`, assistant.rs:903).
- **Compaction keeps** pins (already), the current memory texts, and every activated skill body. **[2nd pass, corrected]** `ai_core::context::compacted` takes only `pins` and labels them as the user's (What exists), so do **not** pass skills through it.
  - `apply_summary(chat, summary, keep: &[String])` appends to `text`, after the "last messages" tail and before calling `compacted(&text, &chat.pins)`: a line "Kept word for word through the summary:" and then each `keep` block. The blocks are the `<skill_content name=...>` wrappers (Fact 8) and the `<memory scope=...>` blocks.
  - `ai-core`'s `compacted` stays unchanged. Existing callers pass `&[]`.
  - Test `compaction_keeps_skills_apart_from_pins` asserts that the skill block is not under the "Pinned by the user" heading.
- **Command kinds (D15)** for every command this brief adds (all `ai.*` and `hook.*` are also hidden from AI clients): Read: `ai.skill.list|show`, `ai.memory.show`, `ai.chat.search`, `ai.agent.list`, `hook.list`, `hook.test` (runs on a trial copy), `ai.mcp.list|tools`; Setting: `ai.skill.new|enable|disable|reload|use`, `ai.memory.add|forget|set`, `ai.chat.rename|fork|resend`, `ai.agent.run` (spends money), `hook.add|remove|enable|disable`, `ai.mcp.add|remove|enable|disable|test|allow|trust|secret`; `program.check strict=` stays Read. Until the field exists, `edits:false` plus the interim rule above give the same behaviour.
- **Registry files** (critic F7): `api/commands.rs` SPECS, `i18n.rs`, `tests/e2e_scenarios.rs`, `tests/api_engine.rs`, the `DEMO_MENUS` list, the `agent.rs` hidden/ask lists and menu entries are append-only; structural edits to `agent.rs`, `hook.rs`, `ui.rs`, `journal.rs` follow the wave rules (one structural package per file per wave).
- All UI strings go in `i18n.rs` (`WorkText`), without the glyphs "→", "▸", curly quotes or "²". Preferences sections are named "Preferences, AI, Skills" etc. in strings, not with ▸.

### Skills (M8-5a1)

- **Sources**, in precedence order (later shadows earlier, with a warning row in `ai.skill.list`):
  1. built in: `crates/openstation-app/src/assistant/skills/<name>/SKILL.md` via `include_str!`, listed in a `static BUILTIN: &[(&str, &str)]`;
  2. other assistants' user folders `~/.agents/skills/` and `~/.claude/skills/`, **off by default** (`ai.json` `"skills_other": false`; Preferences checkbox "Also use skills from other assistants on this computer"), per Fact 4;
  3. the user's own: `<profile>/skills/<name>/SKILL.md`, where `<profile>` = `AiSettings::profile_dir()` (**[2nd pass]**: not `AiSettings::folder()`, which is always the real profile).

  Station-folder skills (project level) are not read: a station file received from someone else must not inject instructions (Fact 5). See Questions.
- **Scan** each folder for direct subfolders containing exactly `SKILL.md` (depth 1, at most 500 folders). Skip `.git`, `node_modules`.
- **Data**:
  ```rust
  // assistant/skills.rs
  pub enum SkillSource { BuiltIn, User, Other(PathBuf) }
  pub struct Skill { pub name: String, pub description: String, pub source: SkillSource,
      pub dir: Option<PathBuf>, pub body: String, pub license: Option<String>,
      pub compatibility: Option<String>, pub metadata: Vec<(String,String)>,
      pub allowed_tools: Option<String>, pub model_invocable: bool, pub user_invocable: bool,
      pub argument_hint: Option<String>, pub enabled: bool, pub notes: Vec<String> }
  pub struct Catalog { pub skills: Vec<Skill>, pub problems: Vec<String> }
  pub fn parse_skill(text: &str, dir_name: &str) -> Result<Skill, String>;   // lenient, Fact 6
  // [2nd pass] profile = AiSettings::profile_dir(); home = the user's home (tests: a temp folder)
  pub fn scan(profile: Option<&Path>, home: Option<&Path>, other: bool, disabled: &BTreeSet<String>) -> Catalog;
  pub fn catalog_text(c: &Catalog) -> String;      // <available_skills><skill><name/><description/></skill>...
  pub fn activation(s: &Skill, args: Option<&str>) -> String; // <skill_content name=..>body + resources</skill_content>
  ```
  The front-matter reader lives in `assistant/frontmatter.rs` so M8-5b1's agent definitions reuse it.
- **Front matter reader.**
  - Content starts with `---` on line 1 and ends at the next line equal to `---`. Lines are `key: value` split at the first `: `, so unquoted colons in values just work (Fact 6). Quoted strings ("..." or '...') are read; block scalars `|` and `>` take the following lines indented more than the key; `metadata:` takes one level of indented `k: v`.
  - Unknown keys are kept in `notes`. **[2nd pass]** A YAML list (`key:` followed by indented `- item` lines) is read as a list for `allowed-tools` (Claude Code accepts it, Fact 10) and kept as text elsewhere. It must never make the skill unreadable.
  - Missing or empty `description` skips the skill and adds a problem. Name rules (Fact 2) give warnings, not refusals.
  - Claude Code's `disable-model-invocation: true` sets `model_invocable=false`; `user-invocable: false` sets `user_invocable=false`; `argument-hint` (Fact 10).
- **Activation.**
  - The `skill` tool exists only when at least one model-invocable skill is enabled (Fact 7). Its schema is `{"name": {"enum": [...names]}, "args": string?}`; its description is short behavioural text plus `catalog_text` (Fact 7 "Tool description" placement). This keeps the system prompt identical.
  - The result is `activation()`: the body, `Skill directory: <dir>` (built in: `built-in`), and `<skill_resources>` listing at most 50 relative file paths, none of them read (Fact 8).
  - A second activation of the same skill in a chat answers "already loaded" (dedupe). `Chat` gains `skills: Vec<String>` (active names) to keep through compaction.
  - `skill_read {name, file}` returns a text file of an activated skill's folder, at most 200 KB. The path must resolve, after canonicalisation, inside the skill folder; otherwise it is refused (no `..` escapes, no absolute paths). Built-in skills have no files.
  - Scripts in `scripts/` are never run in stage 5. `skill_read` returns their text, and the activation says "OpenStation does not run skill scripts". After M8-4 they may run as extensions; not here.
  - `allowed-tools` is **ignored**: it would pre-approve tools and so bypass Ask. `ai.skill.list` shows "allowed-tools ignored".
- **Built-in skills** (each `name` = folder; descriptions say when to use them):
  - `openstation-align-program`, `openstation-plate`, `openstation-reach`, `openstation-write-program`: from the steps in `agent::get_prompt` (:1011-1050), expanded with the primer's rules;
  - `openstation-backup`: working in a controller backup (routines as paths, `rapid.read`/`rapid.write`, export asks);
  - `openstation-extensions` and `openstation-source-mode`: shipped **disabled and hidden** until M8-4a / M8-6a exist (a `requires` check in code). Their text is written by those packages.

  A unit test scans every built-in body for tool and command names in backticks and asserts each exists in `agent::tools()` or `api::specs()`. This guards against invented names (CLAUDE.md rule 5). **[2nd pass]** Built-in skill bodies name commands in their dotted engine form (`reach.check`, `rapid.read`), and single-word commands in a backticked first word followed by a space or the closing backtick (`overview`). The test checks two kinds of token:
  - backticked tokens matching `^[a-z][a-z0-9_-]*(\.[a-z0-9_-]+)+$`, after dropping any arguments after the first space;
  - the first word of each backticked span in a line that starts with "Run" or "Call".

  Each must be in `api::specs()`. File names (they contain a `/` or an extension listed in the test: `.md`, `.py`, `.json`, `.tar`, `.ostation`) and `<tags>` are skipped. Write a negative case too: a body naming `reach.chek` must fail.
- **Engine commands** (`api/skillcmds.rs`; specs appended after `ai.prices`):
  - `ai.skill.list`: rows are name, source, on/off, description (short), problems.
  - `ai.skill.show name=`: front matter and body.
  - `ai.skill.new name= description=`: writes `<profile>/skills/<name>/SKILL.md` from a template; refuses an invalid name or an existing folder; refused in in-memory runs.
  - `ai.skill.enable name=` / `ai.skill.disable name=`: `ai.json` `"skills_off": [...]`.
  - `ai.skill.reload`: rescan.
  - `ai.skill.use name= args=` (window only): activates it in the open chat, like `/name`.
- **UI.**
  - Preferences, AI, Skills: list with source badge, on/off checkbox, problems in red, buttons New skill, Open folder and Reload, plus the "other assistants" checkbox. Open folder goes through one helper `crate::shellopen::open_folder(path)` (`explorer.exe` on Windows, `open` on macOS, `xdg-open` elsewhere; skipped in smoke runs). It is the app's only folder-opening spawn site; M8-4c2's `ext.open` and REL-a1's log-folder opener reuse it rather than adding their own (netguard purpose `Spawn`).
  - Assistant: a `/` menu entry per user-invocable skill.

### Memory (M8-5a2)

- **Files** (plain Markdown, user-editable):
  - user memory `<profile>/ai-memory/user.md`;
  - station memory `<profile>/ai-memory/stations/<key>.md`, where `key` = the first 16 hex digits of `mcp::sign::sha256` of the station's canonical path, lower-cased (`state.station_path` for `.ostation`, the backup folder or `.tar` path for a backup). Line 1 is `<!-- station: <path> -->`, so a user can tell which file is which. **[2nd pass]** The canonical path is computed as follows:
    - take `std::fs::canonicalize`, or the absolute path when that fails;
    - strip a leading `\\?\` (Windows `canonicalize` adds it);
    - use `/` separators;
    - lower-case it on Windows only.

    A `.ostation` that links a backup uses its own `station_path` (the `.ostation`), not the backup's origin. Test `station_key_is_stable_and_case_insensitive` covers a path given with and without `\\?\`.

  The same rule holds for station, backup and `.ostation` (one-window rule). An unsaved new station has no station memory: `ai.memory.*` with `scope=station` says "save the station first".
- **API** (`assistant/memory.rs`):
  ```rust
  pub enum Scope { User, Station }
  pub struct Memory { pub user: String, pub station: Option<(PathBuf /*station*/, String)> }
  pub fn load(profile: Option<&Path>, station: Option<&Path>) -> Memory;
  pub fn write(profile: Option<&Path>, scope: Scope, station: Option<&Path>, text: &str) -> Result<(), String>;
  pub enum Edit { Add(String), Replace { old: String, new: String }, Remove(String) }
  pub fn apply(text: &str, e: &Edit) -> Result<String, String>; // Replace/Remove need exactly one match
  pub fn for_model(m: &Memory) -> String;   // <memory scope=...> blocks, each capped at 6 000 chars with a "rest: memory_read" note
  ```
  In-memory runs (`AiSettings::in_memory`) keep memory in `AiSettings.memory_mem` only. Tests never touch the real profile. **[2nd pass]** `profile` is `AiSettings::profile_dir()`. `first_message` gains the memory argument next to M8-2a8's instructions, so the order of Common rules is built in one place (assistant.rs:903).
- **Counted by `ai.context`.** M8-5a2 adds `<memory` to the tags `ai_core::context::breakdown` counts under `station` (M8-2a7's tagging; one line in ai-core), so `/context` shows memory with the station facts. No new row.
- **Sent when.**
  - At chat start, in the first message (see Common rules).
  - When the user edits memory during a chat, the next user message gets `<memory-changed scope=...>new text</memory-changed>`. `Session` keeps a hash of what it sent.
  - After compaction, re-sent through `keep`.
- **Assistant tools.** `memory_read {scope}` returns the text with numbered lines. `memory_write {scope, op: add|replace|remove, text, old?}` follows the user's mode like a station change:
  - Plan: proposed only;
  - Ask: a window card "The assistant wants to remember: ..." with Keep / Skip (a new `Card::Remember`);
  - Auto: written.

  The written line shows in the transcript as a tool row, and is undone with `ai.memory.forget`. Headless (`ai.ask`) works as Plan. This keeps memory poisoning from tool results visible (m8-ai.md 8, prompt injection).
- **Engine commands** (`api/memorycmds.rs`):
  - `ai.memory.show scope=user|station`;
  - `ai.memory.add scope= text=`;
  - `ai.memory.forget scope= text=` (removes the line containing the text; refuses when 0 or several lines match);
  - `ai.memory.set scope= text=` (whole text; used by the editor).
- **UI.**
  - The Assistant panel header gets a Memory button. It switches the panel to a Memory view (like the Chats view, `assist.memory: Option<MemoryView>`): two multi-line editors (You / This station) with Save (`ai.memory.set`), character counts against the cap, and "Sent at the start of each chat."
  - Preferences, AI, Memory has the same editors plus "Open the folder" (`shellopen::open_folder`).

### Slash commands (M8-5a3)

- **Parser** (`assistant/slash.rs`, UI-agnostic):
  ```rust
  pub enum Slash { Run(Vec<crate::api::Call>), Skill { name: String, args: String }, Local(Local) }
  pub enum Local { Help, MemoryView }
  pub fn parse(text: &str, catalog: &Catalog, chat_id: Option<&str>) -> Option<Result<Slash, String>>;
  pub fn completions(prefix: &str, catalog: &Catalog) -> Vec<(String /*"/name"*/, String /*hint*/)>;
  ```
  Text starting with `/` followed by a letter is a slash command. A path like `/tmp` with no known name is an error ("unknown command /tmp; to send it as text start with a space"). An empty first word is not a command.
- **Mapping** (each runs through the engine, so it shows in the Command line; every engine name is owned by the package listed, decision D28):

  | Slash | Engine |
  |---|---|
  | `/compact [focus]` | `ai.compact focus=` (exists) |
  | `/clear` | `ai.chat.new` (M8-2a8's documented name; `ai.new` stays an alias; the old chat stays in Chats) |
  | `/model [name]` | no name: shows provider and model; a model of the current provider: `ai.model model=` and the open session takes it next turn (A-S5-4); a provider id: `ai.provider.use` + `ai.chat.new provider=` |
  | `/mode plan\|ask\|auto` | `ai.mode mode=` (exists) |
  | `/usage` | `ai.usage` (exists) |
  | `/context` | `ai.context` (owned by M8-2a7; its rows are shown as a notice and not sent) |
  | `/skills` | `ai.skill.list` (rows shown as a notice) |
  | `/memory [add <text>\| station <text>]` | none: opens the Memory view; `add`: `ai.memory.add scope=user`; `station`: `scope=station` |
  | `/export [path]` | `ai.chat.export id=<open> path=` (no path: the save dialog, as AI, Export chat) |
  | `/rename <title>` | `ai.chat.rename id=<open> title=` (M8-5a4) |
  | `/fork` | `ai.chat.fork id=<open>` (M8-5a4) |
  | `/help` | local list of slash commands and user-invocable skills |
  | `/<skill> [args]` | user-invoked skill (below) |

- **User-invoked skill.** The harness sends `activation(skill, Some(args))` as the user message, adding a `Shown::User("/name args")` entry. `$ARGUMENTS`, `$ARGUMENTS[N]` and `$N` are substituted. With no placeholder, `ARGUMENTS: <args>` is appended (Fact 10). The skill is marked active. **[2nd pass]** The rules:
  - `N` is 0-based;
  - arguments split shell-style, so `"two words"` is one argument;
  - `$ARGUMENTS` is the whole text as typed;
  - a missing index becomes empty text.
- **[2nd pass] `/model <model>` in an open chat** needs a new `Session::set_model(&mut self, model: &str)`. The session keeps its own `provider: Provider` clone (session.rs:106), so changing `ai.json` alone does not reach it. Under A-S5-4 it also clears `native` on earlier assistant messages and adds a notice.
- **Local results** (`/context`, `/help`, `/skills`) become `Shown::Notice` entries that are **not** sent to the model: notices never enter `history` (they are transcript only today, assistant.rs:170).
- **UI.** Typing `/` shows a completion row like `@` (`mention_word` analogue); Tab completes; Enter runs. The `ai.ask` path in `assist_input` (:1079) checks `slash::parse` first.

### Chat history (M8-5a4; owns all chat history, decision D29)

M8-2a8 keeps only per-chat instructions (`Chat.instructions`, `ai.instructions`) and the aliases `ai.chat.new` and `ai.provider.test`. Everything below (index, search, rename, fork, edit and resend, station link, export with fork origin) is this package's.

- **Chat fields added** (all optional in JSON, old chats load):
  - `station: Option<String>` (the open file's path when the chat began);
  - `updated: u64`;
  - `forked_from: Option<(String, usize)>`;
  - `marks: BTreeMap<usize, usize>` (transcript index of each user message, to history length before it);
  - `compacted_at: Option<usize>` (transcript index of the last compaction marker);
  - (`skills: Vec<String>` comes from M8-5a1; `instructions` from M8-2a8.)

  `Session::send` records the mark; `apply_summary` sets `compacted_at`.
- **Index** `<profile>/ai-chats-index.json`, beside the `ai-chats/` folder rather than inside it, so `ai-chats/*.json` stays exactly one file per chat (M8-3c3's planted-secret test lists chat ids that way). One row per chat `{id,title,created,updated,provider,station,tokens,cost,forked_from}`. It is rewritten on each `save` (small) with `fsutil::write_atomic` (critic S16; temp sibling, then rename; if the helper does not exist yet, M8-5a4 creates it in `crates/openstation-app/src/fsutil.rs`), and rebuilt from the chat files when missing or unreadable. Two OpenStation windows may save at once; a torn file just triggers a rebuild. `ai.chat.list` and the Chats view switch from `load_chats` to the index; `load_chats` stays only for `ai.chat.open`, which reads one file. Alongside each chat goes `ai-chats/<id>.txt`: the transcript as plain text (user, assistant, tool name and short result), written at save time from the scrubbed chat. Chat lists and search read only the index and the `.txt` files, never the full JSON. Speed-first rule: measure 500 chats; target under 200 ms optimized.
- **Search** (`assistant/history.rs`): `pub fn search(dir: &Path, query: &str, station: Option<&str>) -> Vec<Hit>`, where `Hit { id, title, updated, score, snippet }`.
  - Case-insensitive; every word must appear (AND); words in quotes match as a phrase.
  - Score = matches in the title × 5 + matches in the text, ties broken by `updated` descending.
  - The snippet is 80 characters around the first match.
  - `station: Some(path)` limits the search to chats of that station ("This station" toggle).
- **Rename**: `ai.chat.rename id= title=` (works on disk and on the open chat).
- **Fork** `ai.chat.fork id= at=N`:
  - `N` is the 1-based number of a user message; omitted means the whole chat.
  - The new chat copies the transcript before user message N and the history up to `marks[idx]`, with pins, skills, instructions and `excluded` (filtered). Title "<title> (fork)", `forked_from=(id, N)`, usage and cost zero.
  - The text of message N is returned so the window puts it in the input box.
  - Refused for a message before `compacted_at` ("this part was summarized; fork from a later message"), because its history is gone.
- **Edit and resend** `ai.chat.resend id= at=N text=` (window only, not busy), decision D29:
  1. fork the chat at user message N into a new chat, exactly as `ai.chat.fork id= at=N`;
  2. open the fork;
  3. send `text` in it.

  The original chat is untouched (its file, transcript, history and provider cache stay as they were). The station is **not** rewound: changes made after that message stay, and the notice says how many undo steps were taken since (from the journal length recorded with the mark). See Questions.
- **Export**: the existing `ai.chat.export` gains the fork origin in Markdown and JSON. `/export` covers the open chat.
- **UI.**
  - The Chats view gets a search box (runs `ai.chat.search` as you type, debounced 200 ms), a "This station" toggle, rename in place (F2 / double click, as in the trees, `ui/inline_rename.rs` style), and the fork origin as a small line.
  - The transcript context menu on a user message gets "Edit and resend" (puts the text in the input with a "Resending message N as a new chat" bar and Cancel) and "Fork from here". Both are disabled with a tooltip before `compacted_at`.
- **Engine**: `ai.chat.search text= station=this|all`, `ai.chat.rename`, `ai.chat.fork`, `ai.chat.resend` (window only; added to `WINDOW_COMMANDS`).

### Subagents (M8-5b1)

- **Shared ledger first.** `pub type SharedLedger = Arc<Mutex<Ledger>>` in `assistant.rs`. `AiSettings::shared_ledger()` loads once per app (cached in `AssistUi`), and `Session::resume` takes it. Every session (chat, subagent, summary) records into and checks against the same ledger, so budgets cover subagents. A poisoned lock means the budget check reports Over ("the usage ledger could not be read"); never a panic.
- **Definitions.** Markdown with front matter, the Claude Code shape (Fact 38), read with M8-5a1's `assistant/frontmatter.rs`: `name`, `description`, `tools` (comma list or YAML list of tool names; read-only tools only), `model` (`same`, or a model id of the chat's provider), `maxTurns` (**[2nd pass]** Claude Code's spelling, Fact 38).
  - Built in: `assistant/agents/{explore,reach-check,rapid-draft}.md`.
  - User: `<profile>/agents/*.md`.
  - A user definition listing a changing tool is refused, with a problem row.
- **Read-only, by construction.** A subagent runs on its own worker thread with:
  - its own `Session` (its own context: system prompt = the definition body + the primer, first message = the task + `<station>` overview);
  - `mode = Plan`;
  - a **copy** of the station: `app.trial_copy()` (Common rules; A-S5-1).

  Even a changing tool the model invents only changes the copy, and Plan reports "not applied". **[2nd pass, corrected]** The tools it may call are its definition's list ∩ (engine tools whose spec passes `agent::is_reading` ∪ {`reach_check`}), and a call that supplies a file parameter is refused (Common rules). The earlier `!spec.edits` rule let `save` and `export_*` through: they are `edits:false`. `reach_check` is `edits:true` but runs directly when it changes nothing (agent.rs:420). In Plan its `apply=true` form only proposes. Never `view` (needs the window), file commands, `agent` (no nesting), external MCP tools or memory writes. Built-in tools are fixed in the definition files and checked by a test.
- **[2nd pass] Simplest runner: reuse the headless loop.** Generalize `ask_headless` (assistant.rs:801) into:
  ```rust
  pub struct Helper<'a> { pub system: String, pub tools: Vec<ToolSpec>, pub bill_to: &'a str,
      pub ledger: SharedLedger, pub cancel: Arc<AtomicBool>, pub max_turns: usize }
  pub fn run_helper(app: &mut AppAutomation, ai: &AiSettings, transport: Arc<dyn Transport>,
      p: &Provider, task: &str, h: Helper<'_>, on_step: &mut dyn FnMut(&str)) -> Result<String, String>;
  ```
  `ask_headless` becomes `run_helper` with the normal system prompt and tools. `Session` needs a constructor taking `system`, `tools`, `chats_dir: None` (helpers are **not** saved as chats) and `bill_to`. The ledger record (session.rs:541) and the budget check (:214) use `bill_to`, which is the parent chat's id. So "a chat budget covers its subagents" holds by construction. Each subagent thread owns its `app.trial_copy()` and checks `cancel` between turns and tool calls.
- **Tool** `agent {kind, task}` for the main chat, in Plan, Ask and Auto alike (it changes nothing). Several `agent` calls in one turn run at once, at most 3; a 4th waits.
  - Each returns its final text as the tool result, capped at 8 000 characters, plus the line "worked on a copy; changed nothing".
  - The transcript gets `Shown::Agent { kind, task, steps: Vec<String>, summary, failed }` (collapsible in the panel; steps are short tool lines).
  - The main chat's Stop cancels its subagents (shared `AtomicBool`).
  - Budget Over inside a subagent ends it with "budget reached" as its result.
- **Engine**: `ai.agent.list`; `ai.agent.run kind= task=` (window: shows a card with the summary; headless: runs on a copy and prints the summary; Plan). **[2nd pass]** Headless `ai.agent.run` bills to a fresh id `agent-<time>-<hex>`, which the budget treats like a chat. In the window, the `agent` tool bills to the open chat.

### Hooks and the event bus (M8-5b2)

- **One event bus** (`crates/openstation-app/src/events.rs`, UI-agnostic; decision D14, critic C20). It covers the hook events and the extension `@on(...)` events of M8-4b2, and the SDK's names map onto it:
  ```rust
  pub enum EventKind { StationOpened, StationSaved, ExportBefore, SimulationFinished, ToolBefore, Selection, Changed }
  impl EventKind {
      pub fn id(self) -> &'static str;   // station.opened station.saved export.before simulation.finished tool.before selection.changed station.changed
      pub fn sdk_name(self) -> Option<&'static str>; // opened saved None simulated None selection changed (m8-s4-ext's names)
      pub fn hookable(self) -> bool;     // the first five
      pub fn can_block(self) -> bool;    // ExportBefore, ToolBefore
  }
  pub struct Event { pub kind: EventKind, pub vars: Vec<(&'static str, String)> }
  // vars: path, source (station|backup|ostation|new); command (export); ok, cycle_s, moves (simulation);
  //       tool, client, args (tool call); names (selection); command (changed)
  pub fn emit(app: &mut AppAutomation, settings: Option<&mut Settings>, ev: &Event)
      -> (Verdict, Vec<(Call, Result<Outcome, ApiError>)>);
  ```
  - M8-5b2 writes `emit` with one call site per moment (below) and has it call `hooks::fire` for hookable kinds. It defines `Selection` and `Changed` but emits neither.
  - M8-4b2 adds, inside `emit`, the dispatch to extension handlers (notifications, its own throttle for `Selection`, not sent for events caused by extension runs) and the two emit points for `Selection` and `Changed` (after a user's edit command, with its name). It adds no second event type. The mapping table (`id` / `sdk_name`) is documented in the SDK GUIDE (M8-4a3 / M8-4b2).
  - `hook.add event=selection.changed` (or `station.changed`) is refused: "this event fires too often for a hook; an extension can use @on(\"selection\")".
- **Hook**: `pub struct Hook { name, event: EventKind, run: String /* one or more command lines, ';' separated */, when: Option<String> /* tool.before only: tool-name pattern with * */, blocks: bool, enabled: bool }`, kept in `<profile>/hooks.json`.
  - Only the user sets hooks: `hook.*` is added to `agent::hidden()` next to `ai.`/`mcp.`.
  - Station files cannot carry hooks.
  - In-memory runs keep hooks in memory.
  - **[2nd pass] Where the list lives.** `agent::call` gets only `(app, env, tc)`, and `Env { .. }` is built at 12 sites. So the hooks go on `AppAutomation` as `pub hooks: hooks::HookSet`. `HookSet` holds `hooks: Arc<Vec<Hook>>` (cheap to clone) and `firing: bool` (the no-recursion flag). A plain `bool` is enough because one `AppAutomation` is used on one thread at a time.
    - The window loads `HookSet` from `<profile>/hooks.json` at start and after every `hook.*` command.
    - `--mcp --headless`, `--serve` and `--script` load it the same way.
    - Copies (`trial_copy`: try-on-copy, subagents, extension runs) get `HookSet::default()` (empty), so trial runs never fire hooks.
- **Running.** `pub fn fire(app: &mut AppAutomation, settings: Option<&mut Settings>, ev: &Event) -> (Verdict, Vec<(Call, Result<Outcome, ApiError>)>)` (`Verdict::Go | Block(String)`), in `hooks.rs`, called only from `events::emit`. The hooks come from `app.hooks` (**[2nd pass]**). The returned calls let the window record them in the Command line through `console.record`.
  - It parses each `run` line with `api::parse_script` **first**, then replaces `${var}` only inside argument values. A path containing `; open path=x` cannot become a command (injection guard).
  - It runs each call through `api::run`, in order, synchronously. **[2nd pass]** Use `api::run` directly, not the window's `run_call_maybe_background`. Hook commands never go to a background task, and a failure never clears the user's console queue.
  - It records "hook <name>: <command> - <said>" lines in the Command line.
  - A flag `firing` stops hooks from firing hooks (no recursion).
- **What a hook may do.**
  - `run` may not contain `open`, `station.new`, `import` (they replace the station mid-event), or `ai.*`, `mcp.*`, `hook.*`. `hook.add` refuses them.
  - `tool.before` hooks may run only commands that pass `agent::is_reading`, and no call that supplies a file parameter (**[2nd pass]**: not `spec.edits == false`, which allows `save`, `export.*` and the settings commands). A check before a tool call must not change the station, files or settings.
  - An extension command (`x.<ext>.<name>`, M8-4b) is allowed like any engine command, under the same rule for `tool.before`.
- **What a hook may block.** Only `export.before` and `tool.before`, and only when `blocks: true`. A blocking hook blocks when **any of its commands fails** (`Err`); for extensions, a failing command is the way to say no.
  - **[2nd pass, corrected]** `program.check` returns `Ok` even for a program that does not build (commands.rs:3010-3024). So the example needs a new optional parameter: `program.check strict=true` returns `Err("does not build: N diagnostics; first: <first diagnostic>")` when `report.success` is false. Without `strict` the behaviour is unchanged.
  - Example: `export.before: program.check strict=true` refuses to export a program that does not build.
  - Unit test `program_check_strict_fails_on_a_broken_program` covers a station and a backup (`hook.rs:355-380` covers both).
  - A blocked export returns `ApiError("export stopped by hook <name>: <why>")`.
  - A blocked tool call returns a tool error "stopped by the user's hook <name>: <why>" to the model or MCP client.
  - Hooks can only tighten: they never approve a change, never lift Plan or the always-ask list (Fact 37 "use the permission system rather than a hook").
- **Where they fire** (every site calls `events::emit`).
  - **Engine** (`api::run_hooked(ctx, call)`, the hooks taken from `ctx.app.hooks`, **[2nd pass]**). It is used by the `_` branch of `run_call` (ui/console.rs:113-119), scripts, `--serve` and MCP `run_live`: `ExportBefore` before every `export.*` (so `export.package` is covered as soon as M7-a5 adds it); `StationOpened` after a successful `open`/`station.new`; `StationSaved` after `save`; `SimulationFinished` after `simulate`.
  - **Window paths that bypass the engine** call `emit` directly (**[2nd pass, corrected list]**):
    - opened: on success in `load_station_file` (`ui.rs:958`), `install_backup` (`ui/cell.rs:959`, which covers the background open and the smoke `load_backup`) and the new-station path (`ui/shell.rs:154` `open_new_station`), all through one `fn after_station_replaced(&mut self, path, source)`. **Not** `open_any`: it returns before a backup has loaded.
    - saved: `save_station` (`ui.rs:932`), after a successful `archive::save_file`.
    - simulation finished: `finish_simulation` (`ui.rs:1461`) and `accept_cell_run` (`ui/cell.rs:4410`); not inside `program::run_station` (D20), which both the engine and the window call.
    - export before: the window's own export paths must not skip the hook. Route the three that have engine commands through the engine with `run_call`:
      - Write backup (`ui/cell.rs:3350`) becomes `export.backup path=`;
      - Export program (`ui/programming.rs:997`) becomes `export.program path=`;
      - Export geometry (`ui/shell.rs:494`) becomes `export.geometry path= objects=`.

      This also honours the house rule that the UI runs through the engine. The transfer package (`ui/shell.rs:792`) gets its engine command `export.package` from M7-a5 (D28); until then fire `ExportBefore` directly there with `command=export.package`, and M7-a5 replaces the direct call with `run_call`. `export_modules` (`ui/cell.rs:3374`) has no owner: fire `ExportBefore` directly with `command=export.modules`, and list it in progress.md for M8-ev2, which adds commands for actions nobody owns.
  - **Fire exactly once.** `run_call` sends `open` and a `simulate` of main to window paths (ui/console.rs:96-112). There, `run_hooked` must not fire as well: the window path does. Test `simulation_finished_fires_once_from_the_console` (engine level, with a counter hook).
  - `ToolBefore` fires inside `agent::call` for the assistant and MCP clients, with `client` and `tool`. **[2nd pass]** It fires right after `spec_of` resolves the tool (agent.rs:359) and before the missing-value, `always_asks`, `edits:false` and try-on-copy branches. `decide` is only one of those branches, and placing it "before decide" would skip reads and file commands. External `mcp__*` tools fire it from the extras router. Subagents' copies carry an empty `HookSet` and do not fire it; their tools are read-only anyway.
- **Engine commands** (`api/hookcmds.rs`):
  - `hook.add name= event= run="<line>" when= blocks=true|false`;
  - `hook.list`;
  - `hook.remove name=`;
  - `hook.enable name=` / `hook.disable name=`;
  - `hook.test name=`: fires on a trial copy with sample vars, and reports what it would run and whether it would block.
- **UI**: Preferences, Automation, Hooks. This is not under AI, since hooks are general automation. A table: event, what runs, blocks, on; Add / Edit / Test / Remove, each through `hook.*`.

### MCP client protocol (M8-5b3a core and stdio, M8-5b3b Streamable HTTP; crate `mcp`)

- **New module** `crates/mcp/src/client/` with `mod.rs` and `conn.rs` (M8-5b3a), `http.rs` (Streamable HTTP over an injected poster) and `sse.rs` (minimal reader) (M8-5b3b).
  ```rust
  pub enum Era { Modern(String /*version*/), Legacy { version: String, caps: Value, session: Option<String> } }
  pub struct ServerTool { pub name: String, pub title: Option<String>, pub description: String,
      pub input_schema: Value, pub read_only: Option<bool>, pub destructive: Option<bool>, pub raw: Value }
  pub enum ServerAsk { Form { message: String, schema: Value }, Other(String /*method*/) }
  pub trait AskUser: Send { fn ask(&mut self, server: &str, q: &ServerAsk) -> Value /* ElicitResult */; }
  pub trait Conn: Send {                       // one message out, messages in
      fn send(&mut self, msg: &Value) -> Result<(), ClientError>;
      fn recv(&mut self, timeout: Duration) -> Result<Option<Incoming>, ClientError>;
      fn close(&mut self);
  }
  pub struct Client { conn: Box<dyn Conn>, era: Option<Era>, next_id: u64, name: String,
      pub tools_changed: bool, info: ClientInfo }
  impl Client {
      pub fn connect(conn: Box<dyn Conn>, info: ClientInfo, timeout: Duration) -> Result<Self, ClientError>; // probe
      pub fn server_info(&self) -> &Value;   pub fn instructions(&self) -> Option<&str>;
      pub fn list_tools(&mut self) -> Result<Vec<ServerTool>, ClientError>;            // follows nextCursor
      pub fn call_tool(&mut self, name: &str, args: &Map<String,Value>, ask: &mut dyn AskUser,
                       cancel: &AtomicBool, timeout: Duration) -> Result<ToolResult, ClientError>;
      pub fn shutdown(self);
  }
  pub trait Poster: Send + Sync {             // M8-5b3b; the app adapts ai_core::http::Transport
      fn post(&self, url: &str, headers: &[(String,String)], body: &[u8],
              on_data: &mut dyn FnMut(&[u8]) -> bool, cancel: &AtomicBool)
              -> Result<(u16, Vec<(String,String)>), String>;
      fn delete(&self, url: &str, headers: &[(String,String)]) -> Result<u16, String>;
  }
  ```
- **The crate never starts a process.** `StdioConn::from_child(child: std::process::Child)` takes a child the app has already spawned (piped stdin, stdout, stderr), and `StdioConn::from_pipes(reader, writer)` serves the in-process tests. So `mcp` has no `Command::new` site for `netguard`'s source scan, needs no `netguard` dependency and no Windows API; spawning, the network guard, `CREATE_NO_WINDOW` and the job object are the app's (M8-5b4a).
- **Era probe** (Facts 30-32; cached per server config in the app's `ai-mcp.json`, `"era"`):
  - stdio (M8-5b3a):
    - send `server/discover` with `_meta` {version `2026-07-28`, `clientCapabilities`, `clientInfo`};
    - a `DiscoverResult` means modern; a `-32022` with `data.supported` means modern, retry with a supported version if one is ours, else the error "this server speaks <list>";
    - **any other error or no answer within 10 s** means legacy (not keyed to a code, Fact 31): send `initialize` with `protocolVersion: "2025-11-25"` and `capabilities: {"elicitation": {}}` (Fact 20, A-S5-5); accept a reply version in `mcp::LEGACY`, else disconnect with an error (Fact 12); then `notifications/initialized` (Fact 11).
  - HTTP (M8-5b3b):
    - POST `server/discover` with headers `Accept: application/json, text/event-stream`, `Content-Type: application/json`, `MCP-Protocol-Version: 2026-07-28`, `Mcp-Method: server/discover`;
    - **[2nd pass, corrected]** The probe rule is A-S5-8:
      - modern: a 200 whose result has `supportedVersions`; or a 400 with JSON-RPC error `-32022` (pick a version from `data.supported`), `-32020` or `-32021`.
      - anything else means legacy, including a 200 that carries a JSON-RPC **error**, and `-32601`. `server/discover` is mandatory for modern servers (Fact 30), and a legacy server without sessions may answer `-32601` inside a 200.
    - otherwise POST `initialize`, keep an `Mcp-Session-Id` from the reply headers, and send it with `MCP-Protocol-Version: <agreed>` on every later request (Fact 16);
    - a 404 on a request with a session id means re-initialize once, then retry;
    - on close, `DELETE` with the session id (405 accepted).
    - The 2024-11-05 HTTP+SSE transport is not supported (deprecated): the error says so.
- **Requests.**
  - Modern: every request's `params._meta` carries version, `clientCapabilities` `{"elicitation":{"form":{}}}` and `clientInfo` `{name:"OpenStation", version}`. HTTP adds `Mcp-Method` and, for `tools/call`/`resources/read`/`prompts/get`, `Mcp-Name`. The value is base64-sentinel-encoded when it is not plain visible ASCII, has leading or trailing spaces, or matches the sentinel pattern (Fact 28; reuse `mcp::b64`).
  - `x-mcp-header` (M8-5b3b): tools whose schema carries it get `Mcp-Param-{name}` headers on HTTP. Invalid annotations (empty, non-token, non-primitive, `number`, not statically reachable, duplicates ignoring case) **drop that tool** from `list_tools` with a warning (Fact 29). stdio ignores them (allowed by Fact 29).
  - Responses: `application/json` is one object. `text/event-stream` goes through `client::sse`: notifications related to the request (progress) go to a callback; the response whose id matches ends the stream.
  - **[2nd pass, corrected] A stream that ends before the response** depends on the era:
    - **Modern**: re-issue once with a **new id** (Fact 23).
    - **Legacy HTTP**: do **not** re-issue. That could run a tool twice, and 2025 servers may close early on purpose (Fact 16). The SSE reader keeps `id:` and `retry:`. After the close, wait `retry` ms (default 1 000), then `GET` the endpoint with `Accept: text/event-stream`, the session id and `Last-Event-ID`, up to 3 times, until the response arrives. A 405 or no event id means the request is lost: return `ClientError::Lost`, and the model is told "the server dropped the answer; it may or may not have run".
  - **[2nd pass] Legacy HTTP server requests** (`elicitation/create`, `ping`) arriving on the POST's SSE stream are answered by a **separate POST** of the JSON-RPC response, with the session and version headers (expect 202, Fact 16). The `Poster` is `Sync`, so the reply is posted from the SSE callback on the same worker thread, while the first request stays open (WinHTTP handles two requests).
  - **[2nd pass]** On legacy HTTP, a cancel or timeout sends `notifications/cancelled {requestId, reason}` as its own POST, because a disconnect is not a cancel there (Fact 16).
  - A missing `resultType` counts as `complete` (Fact 26).
  - **[2nd pass]** `list_tools` leaves out, with a warning:
    - 2025 tools with `execution.taskSupport == "required"` (Fact 44);
    - on HTTP, tools with an invalid `x-mcp-header` (Fact 29).
- **MRTR** (`tools/call` in modern era, Fact 27; M8-5b3a):
  - On `resultType: "input_required"`, for each `inputRequests` entry: `elicitation/create` form goes to `AskUser::ask` (the window's card, Fact 20), returning `{action, content}`. Any other method (sampling, roots, URL-mode elicitation) is answered `{"action":"decline"}` for elicitation-url. For `sampling/createMessage` and `roots/list` the client never declared support, so a server sending them is non-compliant: stop with the error "server asked for <method>, which OpenStation does not offer".
  - Retry with a new id, the original params plus `inputResponses` and the **unchanged** `requestState`, at most 6 rounds. **[2nd pass]** The details (Fact 27):
    - `inputRequests` and `inputResponses` are **maps keyed by the server's ids**;
    - when the result has no `requestState`, the retry carries none;
    - when it has no `inputRequests`, retry at once;
    - the state of one call is never reused on another.

    `elicitation/create` with `mode: "url"` was never declared, so a server sending it is non-compliant: stop with an error, as for sampling.
- **Legacy server-to-client requests** while waiting for a response (2025):
  - `elicitation/create` (form or no mode) goes to `AskUser`; `mode: "url"` gets the error `-32602` (not declared, Fact 20);
  - `ping` gets `{}`;
  - `sampling/createMessage`, `roots/list` and anything else get `-32601` "Method not found" (not declared; an OpenStation choice, logged);
  - notifications: `notifications/tools/list_changed` sets `tools_changed`; others are ignored.
- **Change notifications.**
  - Legacy: as above.
  - Modern: **[2nd pass] deferred, not in stage 5.** Tools are fixed per chat, so a live `subscriptions/listen` stream (Fact 43) would only feed a notice. That is not worth a held HTTP stream and its own thread. Instead, refresh `tools/list` when a new chat starts and the cached list is older than its `ttlMs` (or always, when `ttlMs` is absent). Our own server declares `listChanged: false` anyway (mcp/src/session.rs:589). Log the deferral in decisions.md.
- **Cancel and timeout** (Fact 13):
  - stdio and legacy HTTP: on timeout or Stop, send `notifications/cancelled {requestId, reason}`.
  - Modern HTTP: set the poster's cancel flag (closing the stream is the cancel, Fact 28).
  - Defaults: 10 s probe, 120 s `tools/call`, configurable per server.
- **stdio Conn** (`StdioConn::from_child` / `from_pipes`, M8-5b3a):
  - A reader thread sends lines to an mpsc channel. stderr goes to a ring buffer (last 200 lines) shown in Preferences, never treated as failure (Fact 15).
  - `close()`: drop stdin, wait 2 s, then `Child::kill` (Fact 31 Windows: TerminateProcess). The app has already put the child in its job (`procjob.rs`), so the whole process tree ends with it.
  - Process exit means `ClientError::Exited(stderr tail)`; the app restarts it on the next call (Fact 31).
- **Tests use in-process servers**, not processes (fast, no files). Pairs of pipes (`std::io::pipe`, Fact 46) or channels connect `Client` with:
  - (a) `mcp::stdio::serve` + a toy `Handler`: a dual-era server; the client must pick modern;
  - (b) a hand-written legacy responder that answers `server/discover` with `-32601` (also: with silence, to exercise the timeout) and does `initialize`;
  - (c) a responder that sends `input_required` twice: first **without** `requestState` (the retry must carry none), then with one (echoed byte for byte); new ids each time; the answers keyed like the requests;
  - (d) a legacy responder that sends `elicitation/create`, `ping`, `sampling/createMessage` and `tools/list_changed` mid-call;
  - (e) a paginated `tools/list` (3 pages);
  - (f) an `x-mcp-header` tool with valid and invalid annotations (M8-5b3b).

  HTTP (M8-5b3b): a `Poster` fake that records headers and plays canned JSON / SSE bodies. It covers:
  - 2026 headers and a base64 `Mcp-Name`;
  - the session id, a 404 that re-initializes, DELETE on close;
  - a 400 with a non-JSON body that falls back;
  - a 400 with `-32022` that stays modern;
  - **[2nd pass]** a 200 with a `-32601` error body that falls back;
  - **[2nd pass]** a legacy SSE stream closed after an event id and before the response, recovered by a `GET` with `Last-Event-ID`, with the `tools/call` POSTed only once;
  - **[2nd pass]** a legacy `elicitation/create` on the stream, answered by a second POST.

### MCP client in the app (M8-5b4a hub and commands, M8-5b4b window)

- **Config** `<profile>/ai-mcp.json` (no secrets):
  ```json
  {"servers": [{"id": "git", "enabled": true, "transport": "stdio", "command": "uvx",
     "args": ["mcp-server-git"], "env": {"GIT_DIR": "C:/work/repo", "TOKEN": "${secret:TOKEN}"},
     "cwd": null, "timeout_s": 120, "trust": "ask", "allow": ["git_status"], "era": "modern"},
    {"id": "docs", "transport": "http", "url": "https://docs.example/mcp",
     "auth": "secret:BEARER", "headers": {"X-Team": "robotics"}, "trust": "ask"}]}
  ```
  - `${VAR}` and `${VAR:-default}` expand from the environment (Fact 39 convention).
  - `${secret:NAME}` reads the OS store entry `OpenStation/mcp/<id>/<NAME>` through `ai_core::secrets` (never written to the file) and registers the value with the `Redactor`.
  - `auth: "secret:NAME"` sends `Authorization: Bearer <value>`; `auth: "helper:<command>"` uses `ai_core::secrets::Helpers` (its spawn is guarded by M8-3c1 as `TokenHelper`).
  - OAuth-protected servers are not supported in this package (needs M8-3a; Questions).
  - Server `id`: `[a-z0-9-]{1,24}`.
  - **[2nd pass] No secrets in plain values.** Only `key/token/secret/password/api_key` values are masked in the Command line (Fact 42); `headers=` and `env=` are not. So `ai.mcp.add` refuses:
    - a header named `Authorization` or `Proxy-Authorization`;
    - any header or env name containing `KEY`, `TOKEN`, `SECRET` or `PASSWORD` (case ignored) whose value is not a `${secret:NAME}` or `${VAR}` reference.

    The refusal says to use `ai.mcp.secret` and `${secret:NAME}` or `auth=secret:NAME`. Unset `${VAR}` expands to empty, and a `${VAR:-d}` with `VAR` set to empty stays empty (Fact 49).
  - **[2nd pass]** A remote `url` must be `https://`. `http://` is allowed only for `127.0.0.1`, `localhost` or `[::1]` (the WinHTTP transport's own rule, ai-core/src/http.rs:18).
- **Starting a stdio server** (`mcpclient.rs`, through a `Spawner` trait so tests count spawns without processes): the real spawner
  1. refuses unless `Settings.ai_enabled` is on;
  2. calls `netguard::check(Purpose::McpClient, Reach::Spawn { program })`;
  3. builds `std::process::Command` with piped stdin, stdout and stderr, the expanded env and cwd; on Windows `creation_flags(CREATE_NO_WINDOW)` (Fact 47, A-S5-2);
  4. assigns the child to a job with `procjob.rs` (decision D13; one job per process, kill on close, so grandchildren such as `npx` → `node` end too). If `procjob.rs` does not exist yet when M8-5b4a starts, M8-5b4a creates it as D13 describes: `#[allow(unsafe_code)]` on the module with a `// SAFETY:` line per call (`CreateJobObjectW`, `SetInformationJobObject` with `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`, `AssignProcessToJobObject`, Fact 48), the `windows-sys` features `Win32_System_JobObjects` and `Win32_System_Threading` on the existing dependency, one decisions.md entry; on other systems the child's process group is killed;
  5. hands the child to `mcp::client::StdioConn::from_child`.
- **HTTP servers**: a `Poster` adapter over `ai_core::http::system()` sets `HttpRequest.purpose = Purpose::McpClient`, so the transport's own guard (M8-3c1) refuses it while the assistant is off. On macOS and Linux the same adapter runs over whatever transport `ai_core::http::system()` returns there (the system `curl` program under decision D8 once REL-c2 lands; under D8's fallback, ADR-013's crates); this brief adds no transport.
- **Hub** (`mcpclient.rs`): `McpHub { servers: Vec<ServerConfig>, live: HashMap<String, Arc<Mutex<mcp::client::Client>>>, tools: HashMap<String /*namespaced*/, (String, ServerTool)> }`, plus `McpHub::running() -> usize` (its own process table).
  - Connects lazily: when a chat starts with the assistant on, each enabled server is connected on a worker thread with a 10 s limit; failures become a notice and a red row in Preferences. No network and no processes while the assistant is off (m8-ai.md 8; decision D6's switch). Stdio servers are this computer's processes, but what they do on the network is theirs; the Preferences text says so.
  - Tool names: `mcp__<id>__<tool>` with every character outside `[A-Za-z0-9_-]` replaced by `_` (Facts 33-35). Over 64 characters (OpenAI's limit, Fact 34), it is cut to 55 plus `_` plus 8 hex digits of `sha256(original)`. A test covers collisions. The description gets the prefix "From the MCP server <id> (not OpenStation): ".
  - A tool call runs on a worker thread. The answer comes back through `assist.waiting` like window cards (ui/assistant.rs:73), so the window never blocks.
- **Permissions** (other servers' tools are data sources; the user's modes still rule). Per server `trust`:
  - `ask` (default, an OpenStation choice; see Questions 6): every call needs the user's Run / Skip / "Always allow this tool" (adds to `allow`), showing the inputs before sending (Fact 18). M8-5b4a implements the decision as a pending `ExternalAsk { server, tool, args_text, reply }` that a replier answers; M8-5b4b draws it as `Card::External`.
  - `read-only`: the server's `readOnlyHint: true` tools run without asking; the rest ask. The user marks the server trusted, which is what makes annotations usable (Facts 18-19).
  - `mode`: follows the assistant's Plan/Ask/Auto like station changes.

  In **Plan**, external tools run only if allowed or read-only-trusted; otherwise "Plan mode: not run". Headless `ai.ask`: Ask works as Plan, the same rule. Subagents never call external tools.

  `tool.before` hooks fire for external tools too (`client` = server id). Results are wrapped as `<mcp_result server="id" tool="t">...</mcp_result>` and then go through M8-2a6's `cap_result` (16 000 characters, the rest by `read_more`) like every tool result. A primer line says text inside is data, not instructions (m8-ai.md 8). Pictures pass as image parts. `isError` results go to the model (Facts 17-19).
- **Server questions** (elicitation) appear as `Card::ServerAsks { server, form, reply }` reusing `Form` (aiwin.rs), titled "<server> asks" (M8-5b4b; in M8-5b4a an `AskUser` that forwards to a channel, and headless an `AskUser` that declines unless the caller supplies one). The user can edit, Send, Decline or Cancel (Fact 20). A form field whose name looks like `password|token|key|secret` shows a warning, "a server should not ask for this here" (Fact 20, server MUST NOT).
  - **[2nd pass] `Form` must grow** (aiwin.rs:36-118):
    - `Field::Choice` takes labels from `oneOf[{const,title}]` and from 2025-06-18 `enumNames`;
    - a new `Field::Many(Vec<(value,label)>, Vec<bool>, min, max)` for `"type": "array"` with `items.enum` / `items.anyOf`;
    - each field knows whether it is `required`. An empty optional field is left out of `content`; an empty required field disables Send;
    - `minLength`/`maxLength`/`pattern`/`minimum`/`maximum` are checked before Send, with the problem in red;
    - `answer()` gains `decline()` → `{"action":"decline"}` and `cancel()` → `{"action":"cancel"}`.
    - A schema with anything else (a nested object, an array of objects) cannot be shown. The card says so and offers only Decline.

    `Form::of` today takes the `Question` built by our own server. Add `Form::from_schema(message, schema)` so both callers share one parser. Unit tests: `form_reads_titled_and_multi_select_enums`, `form_leaves_out_empty_optional_fields`, `form_refuses_nested_objects`.
- **Engine commands** (`api/mcpclientcmds.rs`, M8-5b4a):
  - `ai.mcp.add id= command= args= env= cwd= | url= auth= headers= timeout= trust=`. `args` is a JSON array or a quoted list; `env` and `headers` are `K=V,K2=V2`.
  - `ai.mcp.list`;
  - `ai.mcp.remove id=` (also deletes its secrets);
  - `ai.mcp.enable id=` / `ai.mcp.disable id=`;
  - `ai.mcp.test id=`: connect, era, server name, tool count, stderr tail;
  - `ai.mcp.tools id=`: names, read-only hints, allowed;
  - `ai.mcp.allow id= tool= on=true|false`;
  - `ai.mcp.trust id= trust=ask|read-only|mode`;
  - `ai.mcp.secret id= name= secret=` (masked by `SECRET_KEYS`; an empty value forgets it).

  Importing other applications' server lists (`ai.mcp.import`) is out of scope (decision D24).
- **UI** (M8-5b4b). Preferences, AI, MCP servers (below the existing "AI applications" section):
  - list with status dot, era, tool count, trust selector, enable checkbox;
  - Add (stdio / web address);
  - secrets fields (masked; the text names the system's key store: "kept in Windows Credential Manager" on Windows, the matching store elsewhere);
  - Test; tools with Always-allow toggles; stderr tail.

  The AI ribbon's MCP button opens it.

## Work packages

Order inside this brief: M8-5a1 → M8-5a2 → M8-5a4 → M8-5a3; M8-5b3a → M8-5b3b (no App build, any time); M8-5b1 → M8-5b2 → M8-5b4a → M8-5b4b. M8-5a4 now comes before M8-5a3 because `/rename` and `/fork` map to its commands. Placement in the critic's waves (current ids): W4 small-crate lane: M8-5b3a → M8-5b3b; W8 A2: M8-5a1 → M8-5a2; W11 A2: M8-5a4 → M8-5a3 (the critic listed 5a3 first); W12 A2: M8-4a1 → M8-5b1; W15 A2: M8-5b2 → M8-4a2; W19 A2: M8-5b4a → M8-5b4b → M8-6a2 (M8-5b4b may move to W20 if the chain is long). Every package except M8-5b3a/b builds `openstation-app`, so it counts against the two app chains at a time. Scenario ids SC-M8-05..08 are this brief's (decision D30).

Every package ends with: its tests run and quoted; `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --check` clean; no `unwrap/expect/panic` on user paths; i18n strings; a decisions.md entry; CHANGELOG, progress, roadmap, USER_GUIDE section, m8-ai.md stage 5 notes; launcher `smoke` and `doctor` (app packages). This list is the evidence M8-ev4 (the per-stage DoD audit) collects for stage 5.

**CI** (the remote exists, N1/N3): `.github/workflows/ci.yml` runs fmt, clippy `-D warnings`, build and `cargo test --workspace` on Windows, Linux and macOS. So every unit and integration test named below runs in CI on all three systems, except: tests under `#[cfg(windows)]` (the `CREATE_NO_WINDOW` spawn flag, job assignment) run on the Windows runner only; the MCP HTTP integration test runs over the real transport on Windows, and on Linux and macOS once REL-c2's curl transport exists (until then it is `#[cfg(windows)]`, with a decisions.md line); window halves through `ui::testkit::Headless` run in CI wherever M2-a5's harness runs (that brief decides). Not in CI: the `--demo-menu` screenshots (taken on the development PC and quoted in progress.md), A-S5-2's no-admin and no-console checks (development PC), and real third-party servers (A-S5-6). Before pushing, the cross-target clippy of decision D9 (`x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`) checks the `cfg(not(windows))` branches of `mcpclient.rs` and `shellopen`.

**M8-5a1 Skills (M; builds openstation-app).** Depends on M8-2a5 (tool modes, clash test), M8-2a6, M8-3c3 (`with_store`; or the minimal copy described in Common rules).
- Files:
  - add `assistant/skills.rs`, `assistant/frontmatter.rs`, `assistant/extras.rs`, `assistant/skills/<7 folders>/SKILL.md`, `api/skillcmds.rs`, `shellopen.rs`;
  - change `assistant.rs` (`tools()`, `Chat.skills`, `apply_summary` keep, `profile_dir()`), `assistant/session.rs` (dedupe, keep, router call in `run_tool_headless`), `ui/assistant.rs` (router call in `assistant_tick`), a prefs section, `i18n.rs`, `api/commands.rs`, `agent.rs` (clash test names).
- Unit tests (`skills.rs`):
  - `front_matter_reads_quoted_block_and_colon_values`;
  - `missing_description_skips_skill_with_problem`;
  - `name_rules_warn_not_refuse`;
  - `user_skill_shadows_builtin_with_warning`;
  - `disable_model_invocation_hides_from_catalog`;
  - `skill_tool_absent_when_no_skills`;
  - `activation_wraps_and_lists_resources_without_reading`;
  - `skill_read_refuses_paths_outside_the_skill`;
  - `builtin_skills_name_only_existing_tools`;
  - `allowed_tools_is_ignored_and_reported`;
  - **[2nd pass]** `compaction_keeps_skills_apart_from_pins` (assistant.rs);
  - `stage5_paths_come_from_the_instance_profile` (assistant.rs; Common rules);
  - **[2nd pass]** `extra_tools_are_routed_before_the_tool_layer` (a `skill` call through `run_tool_headless` does not answer "there is no tool skill"; the same through `call_tool` in Deferred mode);
  - `assistant_only_tools_are_loaded_in_every_tool_mode`.
- Integration (`tests/assistant_extras.rs`, scripted provider): `the_model_loads_a_skill_once_and_it_survives_compaction`. Assert: the request's tools include `skill` with the enum; the second activation says already loaded; after a forced compaction the next request still contains `<skill_content name="openstation-plate">`.
- Engine: `ai.skill.list|show|new|enable|disable|reload|use`.
- E2E part of **SC-M8-05**: GIVEN a user skill "how we program plates" in a temp profile folder, WHEN the user asks to program the plate, THEN the scripted model calls `skill name=how-we-program-plates`, the panel shows the tool row, and `ai.skill.list` lists it with source "yours".
  - **How it is tested.** Code test in `tests/assistant_extras.rs`:
    - setup: `AiSettings::with_store(Some(tmp), Arc::new(MemoryStore))`, the skill written under `tmp/skills/how-we-program-plates/SKILL.md`, and `home` = a second temp folder holding `.agents/skills/other-skill/SKILL.md`;
    - asserts: the request's `skill` enum contains `how-we-program-plates`; it does not contain `other-skill` while `skills_other` is off; the tool result starts with `<skill_content name="how-we-program-plates">`.

    Window half: a new `--demo-menu aiskills` scene (the panel's tool row and the Preferences list), run in `tests/assistant_extras_window.rs` through `ui::testkit::Headless::run_demo("aiskills", ..)` with an accessor for the Preferences skill rows; the screenshot is the visual evidence. If M2-a5's harness cannot run, the window half stays screenshot-verified and the scenario file says so.

**M8-5a2 Memory (M; builds openstation-app).** Depends on M8-5a1 (the `keep` mechanism), M8-2a7 (breakdown tagging), M8-2a8 (`first_message` with instructions).
- Files: add `assistant/memory.rs`, `api/memorycmds.rs`; change `assistant.rs` (`first_message`, tools), `session.rs` (changed-memory note), `ai-core/src/context.rs` (one tag), `ui/aiwin.rs` (`Card::Remember`), `ui/assistant.rs` (Memory view), prefs, i18n.
- Unit tests:
  - `station_key_is_stable_and_case_insensitive`;
  - `replace_and_remove_need_one_match`;
  - `memory_for_model_caps_each_scope`;
  - `unsaved_station_has_no_station_memory`;
  - `in_memory_runs_never_touch_the_profile`;
  - `first_message_order_is_instructions_memory_station_request`;
  - `memory_is_counted_with_the_station_in_the_breakdown` (ai-core).
- Integration:
  - `memory_goes_in_the_first_message_and_after_compaction`;
  - `memory_write_follows_the_mode` (Plan proposes, Auto writes, headless Ask = Plan);
  - `edited_memory_is_announced_once`.
- Engine: `ai.memory.show|add|forget|set`.
- E2E part of **SC-M8-05**: GIVEN user memory "lead-in 5 mm on plates", WHEN a chat starts, THEN the first request contains `<memory scope="user">` with it; WHEN the model writes station memory in Ask, THEN a Remember card waits, and Keep writes it. **[2nd pass]** The first half is a code test. The Ask card's logic is code-tested as "`memory_write` in Ask returns a pending reply and writes nothing until the reply says keep" (the extras router with a channel). The card itself: `--demo-menu airemember` through `Headless::run_demo` (accessor: the open cards' titles), plus the screenshot.

**M8-5a4 Chat history (M; builds openstation-app).** Depends on M8-2a8 (instructions, `ai.chat.new`), M8-5a1 (`Chat.skills`), M8-3c3 (scrubbed `save_chat`), `fsutil::write_atomic` (or creates it).
- Files: add `assistant/history.rs` (and `fsutil.rs` if absent); change `assistant.rs` (fields, `save_chat` writes the index and the `.txt`, `load_chats` kept for open only), `ui/assistant.rs` (search, rename, context menu), `api/assistcmds.rs`, commands.rs, i18n.
- Unit tests:
  - `old_chats_without_new_fields_load`;
  - `index_rebuilds_when_missing`;
  - `index_lives_beside_the_chats_folder` (`ai-chats/*.json` lists only chats);
  - `search_is_and_phrase_and_station_filtered`;
  - `fork_copies_history_up_to_the_mark` (pins, skills, instructions copied);
  - `fork_before_compaction_is_refused`;
  - `resend_forks_into_a_new_chat_and_leaves_the_original_untouched` (the original chat file is byte-identical before and after);
  - `rename_updates_index_and_open_chat`.
- Perf: `history_search_500_chats` (debug and release timings quoted in progress.md).
- Integration: `edit_and_resend_replays_a_truncated_prefix` (the scripted provider sees the fork's history exactly up to the mark, then the edited text).
- Engine: `ai.chat.search|rename|fork|resend`.
- E2E **SC-M8-06**: GIVEN three kept chats (two about plates, one for another station), WHEN the user searches "plate lead", THEN two hits with snippets show, and "This station" leaves one; WHEN "Edit and resend" on message 2, THEN a new chat "<title> (fork)" opens, its answer follows the edited text, and the original chat is unchanged; `/export` writes Markdown with the fork origin (the `/export` step runs once M8-5a3 has landed; until then `ai.chat.export`). Window half (search box, rename in place, context menu): `--demo-menu aichats` through `Headless::run_demo`, plus the screenshot.

**M8-5a3 Slash commands (S; builds openstation-app).** Depends on M8-5a1, M8-5a2, M8-5a4, M8-2a7 (`ai.context`), M8-2a8 (`ai.chat.new`).
- Files: add `assistant/slash.rs`; change `ui/assistant.rs` (completion, dispatch), `session.rs` (`set_model`), i18n.
- Unit tests:
  - `every_listed_slash_maps_to_an_existing_engine_command`;
  - `unknown_slash_is_an_error_and_leading_space_sends_text`;
  - `skill_arguments_substitute_dollar_forms`;
  - `context_and_help_never_reach_the_model`.
- Integration: `slash_compact_model_mode_and_skill_through_the_engine` (window-less `Session` + parser).
- Engine: none new (`/context` runs M8-2a7's `ai.context`).
- E2E part of **SC-M8-05**: WHEN the user types `/` THEN the menu lists **[2nd pass, corrected]** the twelve commands of the mapping table (the nine of m8-ai.md 3.8 plus `/rename`, `/fork`, `/help`) and the user-invocable skills; `/mode plan` switches mode; `/context` shows the breakdown, and nothing is sent. Code test: `slash::completions("/", &catalog)` returns exactly those names, and the scripted transport's request count does not change after `/context`. Window half: `--demo-menu aislash` through `Headless::run_demo`, plus the screenshot.

**M8-5b3a MCP client core and stdio (M; crate `mcp` only, no App build).** Depends on nothing.
- Files: add `crates/mcp/src/client/{mod,conn}.rs`; change `lib.rs` (re-exports, client doc).
- Unit tests:
  - `stdio_probe_picks_modern_on_a_dual_era_server`;
  - `probe_falls_back_on_method_not_found_and_on_silence`;
  - `unsupported_version_error_stays_modern`;
  - `legacy_handshake_sends_initialized_and_rejects_unknown_version`;
  - `tools_list_follows_cursors`;
  - `mrtr_retries_with_new_id_same_state_and_answers`;
  - **[2nd pass]** `mrtr_without_request_state_retries_without_one`;
  - `legacy_elicitation_ping_and_undeclared_requests_mid_call`;
  - `list_changed_sets_flag` (legacy `notifications/tools/list_changed` only; modern listen is deferred);
  - `timeout_sends_cancelled`;
  - `result_without_result_type_is_complete`;
  - **[2nd pass]** `task_required_tools_are_left_out`;
  - `stdio_ignores_x_mcp_header`;
  - `crate_spawns_no_process` (a source check: no `Command::new` under `crates/mcp/src`).
- CI: all three systems. No E2E (library).
- Docs: decisions.md "MCP client" entry with Facts 11-32 as sources (the HTTP half added by M8-5b3b).

**M8-5b3b MCP client Streamable HTTP (M; crate `mcp` only, no App build).** Depends on M8-5b3a.
- Files: add `crates/mcp/src/client/{http,sse}.rs`; change `client/mod.rs`.
- Unit tests:
  - `http_modern_headers_and_base64_name`;
  - `http_session_id_kept_404_reinitializes_delete_on_close`;
  - `http_400_without_modern_body_falls_back`;
  - **[2nd pass]** `http_200_with_method_not_found_falls_back`;
  - `x_mcp_header_valid_mirrored_invalid_tool_dropped`;
  - `sse_reader_handles_split_chunks_comments_and_crlf` (also keeps `id:` and `retry:`);
  - **[2nd pass]** `legacy_stream_closed_early_resumes_with_last_event_id_without_resending`;
  - **[2nd pass]** `legacy_http_server_request_answered_by_second_post`;
  - `legacy_http_cancel_is_its_own_post`;
  - **[2nd pass]** `base64_rule_encodes_edges_not_inner_spaces` (`" padded "`, `"Hello, 世界"`, `"=?base64?literal?="`, `"a b"` stays plain), with the spec's table values as the expected strings (Fact 28).
- CI: all three systems. No E2E (library).

**M8-5b1 Shared ledger + subagents (M; builds openstation-app).** Depends on M8-5a1 (front-matter reader, router), M8-2a5/M8-2a6 (tool specs), D15's `Spec.kind` if landed (else the interim rule).
- Files: add `assistant/agents.rs`, `assistant/agents/*.md`, `api/agentcmds.rs`; change `assistant.rs` (`SharedLedger`, `run_helper`), `session.rs` (takes the shared ledger; helper constructor), `agent.rs` (`is_reading`), `hook.rs` (`AppAutomation::trial_copy` if absent), `ui/assistant.rs` (`Shown::Agent` rows, parallel waiting), i18n.
- Tests:
  - `appautomation_is_send` and `session_is_send` (compile-time, A-S5-1);
  - `is_reading_matches_the_known_lists` (Common rules);
  - `trial_copy_carries_no_hooks_previews_or_simulation`;
  - **[2nd pass]** `helper_chats_are_not_saved_and_bill_the_parent` (temp profile: no new file in `ai-chats/`, ledger entries carry the parent chat id);
  - **[2nd pass]** `subagent_tools_pass_is_reading` (no `save`, `export_*`, `settings_*` in a helper's tool list, even when a user definition names them; such a definition is refused with a problem row; `simulate log=` is refused);
  - `subagent_works_on_a_copy_and_changes_nothing` (scripted provider asks the subagent to `align`; the user's station is unchanged, the result says not applied);
  - `two_subagents_run_at_once_and_share_the_budget` (two scripted transports with delays; elapsed under the sum; a chat budget reached by their sum stops the third request);
  - `stop_cancels_subagents`;
  - `user_definition_with_a_changing_tool_is_refused`.
- Engine: `ai.agent.list|run`.
- E2E part of **SC-M8-07**: GIVEN Auto mode, WHEN the model calls `agent kind=reach-check` and `agent kind=rapid-draft` in one turn, THEN both rows run at once, each returns a summary, the station's undo history is unchanged, and the ledger has both runs under the chat id (code test); the collapsible rows: `--demo-menu aiagents` through `Headless::run_demo`, plus the screenshot.

**M8-5b2 Hooks and the event bus (M; builds openstation-app).** Depends on M8-5b1 (`is_reading`, `trial_copy`). Must land before M8-4a2/M8-4b2 (they extend `events.rs`); structural `agent.rs` change, so not in a wave with M8-4a2 or M6-c1 (critic F6).
- Files: add `events.rs`, `hooks.rs`, `api/hookcmds.rs`; change `api.rs` (`run_hooked`), `hook.rs` (`AppAutomation.hooks`), `agent.rs` (`hidden` + `ToolBefore`), `api/commands.rs` (`program.check strict=`), `ui/console.rs`, `ui/shell.rs`, `ui.rs` (`after_station_replaced`, save, finish), `ui/cell.rs`, `ui/programming.rs`, a prefs section, i18n.
- Tests:
  - `variables_substitute_only_inside_values` (a path with `; open path=x` stays one argument);
  - `blocking_export_hook_stops_export_when_program_check_fails`;
  - `non_blocking_hook_failure_does_not_stop`;
  - `hooks_do_not_fire_hooks`;
  - `tool_before_hook_may_only_run_reading_commands`;
  - `tool_before_block_reaches_mcp_client_and_assistant`;
  - `hook_commands_are_hidden_from_ai_clients`;
  - `simulation_finished_fires_from_engine_and_window`;
  - `hook_add_refuses_open_import_ai_mcp_hook`;
  - `hook_add_refuses_selection_and_changed_events`;
  - `event_kinds_map_to_engine_ids_and_sdk_names` (the table of `id`/`sdk_name`, including m8-s4-ext's `opened saved selection simulated changed`);
  - **[2nd pass]** `program_check_strict_fails_on_a_broken_program`;
  - **[2nd pass]** `simulation_finished_fires_once_from_the_console`;
  - **[2nd pass]** `opened_fires_after_a_background_backup_load`, a code test on `after_station_replaced`, used by `install_backup`, `load_station_file` and the new-station path.
- **[2nd pass]** Also change `ui/cell.rs:3350`, `ui/programming.rs:997` and `ui/shell.rs:494` to run `export.backup|program|geometry` through `run_call` (What exists, Events).
- Engine: `hook.add|list|remove|enable|disable|test`; `program.check strict=`.
- E2E part of **SC-M8-07**: GIVEN a hook `export.before: program.check strict=true` (blocks) and a broken program, WHEN `export.program path=…`, THEN the export is stopped with the hook's reason and no file is written; GIVEN `simulation.finished: measure.list`, WHEN Simulate finishes, THEN the Command line shows the hook line.
  - **[2nd pass]** The first half without `strict=true` would pass the hook and write the file. Assert both, as a guard against regressions: without `strict` the file is written, with it the file is absent.
  - The second half is a code test through `api::run_hooked`. The window path: `--demo-menu aihooks` (Preferences, Automation, Hooks, with the hook line in the Command line) through `Headless::run_demo`, plus the screenshot.

**M8-5b4a MCP client in the app: hub, permissions, commands (M; builds openstation-app).** Depends on M8-5b3a, M8-5b3b, M8-5b2 (`ToolBefore`), M8-5a1 (router), M8-3c1 (`netguard`, `ai_enabled`, `network_sites.rs`), M8-3c3 (`Redactor`, `with_store`), M8-2a5 (search corpus), M8-2a6 (`cap_result`), `procjob.rs` (M8-4a2 in the waves; or creates it).
- Files: add `mcpclient.rs` (config, expansion, `Spawner`, `Poster` adapter, `McpHub`, permissions), `api/mcpclientcmds.rs`; change `assistant.rs` (external tools for the chat), `assistant/extras.rs` (`External`), `agent.rs` (`search_tools` corpus), `tests/network_sites.rs` (two rows: the stdio spawn and the HTTP adapter, purpose `McpClient`), `Cargo.toml` (only if `procjob.rs` is created here), i18n.
- Tests:
  - `namespaced_names_fit_64_and_round_trip`;
  - `secrets_never_written_to_ai_mcp_json` (planted value, read the file back; with `with_store(Some(tmp), MemoryStore)`, so the planted secret goes to the memory store and never to the OS store);
  - `mcp_secrets_are_registered_with_the_redactor`;
  - **[2nd pass]** `add_refuses_plain_secrets_in_headers_and_env`;
  - **[2nd pass]** `remote_http_url_refused_loopback_allowed`;
  - `env_and_secret_expansion`;
  - `plan_runs_only_allowed_or_trusted_readonly_tools`;
  - `ask_waits_for_a_reply_and_always_allow_saves` (fake replier: Run, Always allow, then no ask on the second call);
  - `server_question_decline_and_cancel_reach_the_server`;
  - `results_are_wrapped_capped_and_marked_data`;
  - `external_tools_are_found_by_tool_search`;
  - `assistant_off_starts_no_server` (counting `Spawner` and `Poster` fakes: no spawn, no request; `McpHub::running() == 0`);
  - `crashed_server_restarts_on_next_call`.
- Integration (`tests/mcp_client.rs`; calls `netguard::allow` for `assistant` first, and for `mcp` where it starts the in-process endpoint):
  - `the_assistant_uses_openstation_as_an_external_mcp_server`: spawn `env!("CARGO_BIN_EXE_openstation-app") --mcp --headless` as server id `os2`, with the same command line as `tests/mcp_station.rs:597` and a temp profile (settings-folder variables and `OPENSTATION_SECRET_STORE=memory`); the scripted provider calls `mcp__os2__overview`, then `mcp__os2__station_new` (the external server's own Ask turns into its question, which the test answers through the `AskUser` fake). The result reaches the model wrapped.
  - The same over HTTP against `mcp::http::Endpoint` on 127.0.0.1 with a key (`#[cfg(windows)]` until REL-c2's transport exists; like `ai-core/tests/winhttp_local.rs`, or its renamed `http_local.rs` after REL-c2).
- Engine: `ai.mcp.add|list|remove|enable|disable|test|tools|allow|trust|secret`.
- Verify once on the development PC (A-S5-2): a stdio server started from the window shows no console, and the job assignment works without admin rights; screenshot and result in progress.md.
- E2E: the code half of **SC-M8-08** (below).

**M8-5b4b MCP client in the window: cards, forms, Preferences (M; builds openstation-app).** Depends on M8-5b4a, M2-a5 (`ui::testkit::Headless`).
- Files: change `ui/aiwin.rs` (`Card::External`, `Card::ServerAsks`, `Form::from_schema` and the new field kinds), the Preferences MCP section, `ui/ribbon.rs` (MCP button opens it; append-only), `ui/assistant.rs` (cards wired to the pending replies), the `DEMO_MENUS` list, i18n; add `e2e/scenarios/SC-M8-08-mcp-client.md`.
- Unit tests (`ui/aiwin.rs`): `form_reads_titled_and_multi_select_enums`, `form_leaves_out_empty_optional_fields`, `form_refuses_nested_objects`, `form_checks_lengths_patterns_and_ranges_before_send`, `form_decline_and_cancel_answers`.
- Window tests (`tests/assistant_extras_window.rs`): `external_card_shows_server_tool_and_inputs` and `server_asks_card_offers_decline_and_cancel`, through `Headless::run_demo("aiexternal" | "aiserverasks", ..)` with an accessor for the open cards; screenshots of both scenes.
- E2E **SC-M8-08**: GIVEN a stdio MCP server configured in Preferences (the test uses OpenStation's own `--mcp --headless`), WHEN the user asks the assistant something its tools answer, THEN an "External tool" card shows server, tool and inputs; Run sends it, "Always allow" saves the rule, and the next call runs without a card; a server question appears as "<server> asks" with Decline/Cancel; with the assistant off, no server process exists.
  - **How it is tested.** The code tests of M8-5b4a drive `McpHub` + `Session` with an `AskUser` fake and a fake replier (Run, Always allow, then no card on the second call; Decline gives `{"action":"decline"}`).
  - "No server process exists" is asserted by the hub's own process table (`McpHub::running() == 0`). Do not scan the OS process list; other OpenStation instances may run.
  - The cards: the two window tests above, plus the screenshots.

## Risks and what stays [UNVERIFIED]

- Real third-party MCP servers (npx/uvx, remote HTTP, OAuth) are [UNVERIFIED] (A-S5-6). `subscriptions/listen` is deferred (Approach); our own server does not implement it (it declares `listChanged: false`).
- **[2nd pass]** The legacy HTTP resumption (`Last-Event-ID`) and the replies-by-POST path are tested only against the `Poster` fake. Our own HTTP endpoint never closes streams early, so it cannot exercise them. [UNVERIFIED] against a real 2025 server.
- **[2nd pass]** The HTTP probe rule (A-S5-8) is an interpretation of the spec. A server that answers `server/discover` in a way the rule calls legacy, but then fails `initialize`, gets an error quoting both answers. That case is visible, not silent.
- The child `--mcp --headless` process in the client integration test gets a temp profile through the settings-folder variables and `OPENSTATION_SECRET_STORE=memory` (M8-3c3), so it reads no real settings and reaches no real key store.
- MCP HTTP on Linux and macOS depends on REL-c2's transport (decision D8, pending the user's OK; fallback ADR-013's crates). Until it exists, that integration test is Windows only.
- Cross-assistant skill compatibility is [UNVERIFIED] (A-S5-7). The opt-in default limits the risk.
- Model switch inside a chat with preserved thinking is [UNVERIFIED] (A-S5-4; settled by `docs/plan/m8-live.md` if it runs).
- `AppState: Send` (A-S5-1). If false, subagents run tools serially on the window thread; parallelism then covers only the model calls.
- The window halves depend on M2-a5's harness. If it cannot run (its assumption A2), they stay screenshot-verified and each scenario file says so.
- Hooks run synchronously on the window thread. A slow hook command (`simulate` on a large backup) freezes the window while it runs; the USER_GUIDE says "keep hooks short". Running hooks in the background is left for later.
- Station memory is keyed by path: moving or renaming a station file loses the link. Save As copies the memory file to the new key (implement in `save` / `save_station`); a plain move in Explorer does not.
- Prompt injection: skills are instructions by design (the user installs them). Memory and external results are data, framed as such. A malicious stdio server can still do anything a program can on the user's computer; the Add dialog says "only add servers you trust" (same wording as extensions, m8-ai.md 4).
- Live checks with real providers remain in `docs/plan/m8-live.md`.

## Questions for the user

1. **Station memory location.** Recommendation: in your profile folder, keyed by the station's path. This is one rule for stations, backups and `.ostation`, and nothing is added to backup folders that go back to a controller. The alternative is a field inside the `.ostation` (travels with the file, but backups cannot hold it). Not blocking.
2. **Skills from other assistants** (`~/.agents/skills`, `~/.claude/skills`). Recommendation: off by default, one checkbox to turn on, because they are mostly coding skills that would crowd the list. Skills in a station's folder: not read at all, since received files must not inject instructions. Not blocking.
3. **Memory written by the assistant in Ask mode.** Recommendation: a small Keep/Skip card, like any change; in Auto it writes directly. The alternative is always writing silently, as Claude Code's auto memory does. Not blocking.
4. **Edit and resend does not undo station changes** made after that message (it now forks into a new chat and leaves the original untouched, decision D29; Undo is still there). Recommendation: keep it that way in stage 5; offering "also undo the N changes since" could come later. Not blocking.
5. **MCP servers that need OAuth sign-in** (many company servers). Recommendation: support keys, bearer tokens and token commands now, and OAuth once the stage 3 sign-in work (M8-3a) exists. Not blocking.
6. **[2nd pass] Default trust for other MCP servers.** m8-ai.md 3.8 says external tools run "under the same permissions". The brief's default `ask` shows a card for every external call **even in Auto**, which is stricter than "the same". Recommendation: keep `ask` as the default, because an external server can do anything a program can (m8-ai.md 4 uses the same reasoning for extensions). Offer `mode` per server for users who want Auto to cover it. Ask the user, because it reads the acceptance text more strictly than written. Not blocking: the default is one constant.

(The former question on a shared Windows job object module is settled by decision D13.)

## Reconciliation notes

- N1 (public repository): "this PC" replaced by "the development PC (Windows, no C compiler, no admin rights)" or "the user's computer"; user home written as `%USERPROFILE%` / `$HOME`; no owner details, private files or chat quotes were present or added.
- N3 (CI): new CI paragraph in Work packages naming what runs on which system; nothing waits for a remote.
- D6 / C22: stage 5's spawn and HTTP sites named with netguard purposes (`McpClient`, `Spawn`), listed in `network_sites.rs`; HTTP goes through `HttpRequest.purpose`; `ai_enabled` gates the hub; real-transport tests call `netguard::allow`; fallback paragraph for an `ai_core` module.
- D8: MCP HTTP on macOS/Linux rides on whatever `ai_core::http::system()` provides (curl under D8, ADR-013 under its fallback); the HTTP integration test is Windows-only until REL-c2.
- D9: pre-push cross-target clippy named for the `cfg(not(windows))` branches.
- D11 / S1 / S6: no new primitive copies; reuses `mcp::sign::sha256` and `mcp::b64` until `codec` lands.
- D13 / C21 / S10: the job object is `procjob.rs`, reused by M8-5b4a (created there only if absent); the `mcp` crate no longer spawns (`StdioConn::from_child`), so it needs no Windows API or netguard; former Question 6 removed.
- D14 / C20 / S11: `events.rs` with `EventKind` covering the five hook events plus `Selection` and `Changed`, `id`/`sdk_name` mapping, `emit` as the single entry; M8-4b2 adds extension dispatch and the two emit points; hooks refuse the two noisy events.
- D15 / C23 / S17: `is_reading` derives from `Spec.kind` (Read and not hidden, no file parameter supplied) with C23's interim exclusion list; kinds listed for every new command; `is_reading` moved to M8-5b1, its first user.
- D16 / C6 / S13: the `secrets_in_memory` flag is gone; tests use `AiSettings::with_store(Some(tmp), Arc::new(MemoryStore))` and `keys_in_memory()`; MCP secrets register with `Redactor`; minimal `with_store` copy if M8-3c3 lands after M8-5a1; child processes get a temp profile and `OPENSTATION_SECRET_STORE=memory`.
- D19: stated that stage 5 makes no `.ostation` format change.
- D20 / C25: `simulation.finished` fires where a run's result is accepted, not inside `program::run_station`.
- D24: optional `ai.mcp.import` removed.
- D28 / C4: `ai.context` belongs to M8-2a7; `/context` maps to it; M8-5a3 adds no engine command; `/clear` maps to `ai.chat.new`; `export.package` (M7-a5) covered by `run_hooked` once it exists.
- D29 / C3: M8-5a4 owns all chat history; edit and resend forks into a new chat and opens it, the original untouched; test and SC-M8-06 rewritten; fork copies M8-2a8's instructions.
- D30: SC-M8-05..08 confirmed as this brief's; the "next free numbers" fallback removed.
- U3: each package's evidence list feeds M8-ev4.
- S12: window halves run `--demo-menu` scenes through `ui::testkit::Headless::run_demo`, with screenshots as visual evidence and the fallback.
- S16: chat index written with `fsutil::write_atomic` and moved to `<profile>/ai-chats-index.json` so `ai-chats/*.json` stays one file per chat (M8-3c3's planted-secret test).
- F4: copies go through `AppAutomation::trial_copy()` (added by M8-5b1 if absent).
- F6 / F7 / F17: structural `agent.rs` change in M8-5b2 kept out of waves with M8-4a2 and M6-c1; registry files append-only; one assistant-touching package at a time.
- M8-2a5 / M8-2a6 interfaces: assistant-only tools always loaded in every tool mode and added to the clash test; external tools deferred and searchable; external results through `cap_result` (replaces the 30 000-character cap).
- Work packages: M8-5b3 split into M8-5b3a (core, stdio) and M8-5b3b (HTTP); M8-5b4 split into M8-5b4a (hub, permissions, commands) and M8-5b4b (window); M8-5a3 now after M8-5a4 and sized S; waves and app/small-crate builds stated per package.
