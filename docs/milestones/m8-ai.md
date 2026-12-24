# M8 — AI assistant, MCP server and extensions

**Status:** approved 2026-12-21; **stage 1 built** (station tool layer + MCP server, SC-M8-01) except a Claude Code session using the tools; **stage 2 built** (the assistant: `ai-core`, the Assistant panel, SC-M8-02) except the items noted below and the live provider check; 2026-12-24 (round 5): cost per message and rate limits (M8-2a2), stage 3 sign-in building blocks for AWS and the Azure CLI in `ai-core` with no window yet (M8-3b-2, M8-3b-3, M8-3b-5a, M8-3b-5b, M8-3b-7); 2026-12-24 (round 6): budgets per provider (M8-2a3), fallback models for every provider (M8-2a4a, M8-2a4b, SC-M8-03; scripted providers only), one way to run a program for credentials (M8-3b-5c); 2026-12-24 (round 7): OAuth tokens kept in parts, renewed under a lock, and sign-out, a library checked against the mock sign-in server (M8-3a4); 2026-12-24 (round 8): Amazon Bedrock's Converse format, Claude through InvokeModel and Google Cloud's `:streamRawPredict`, three Bedrock presets (M8-3b-4), Google Application Default Credentials and two Vertex presets (M8-3b-6), libraries checked against scripted streams and a scripted token endpoint, every Bedrock, Google Cloud and Vertex statement [UNVERIFIED]; 2026-12-24 (round 9): the network guard on every connection, listener and program start (crate `netguard`), "Use the assistant" off by default, `ai.enable`, `api.serve`, `net.report` (M8-3c1); keys and tokens scrubbed wherever OpenStation writes text, masked calls, a key store of their own for tests (M8-3c3); deferred tools and tool references on the wire formats, nothing using them yet (M8-2a5a); the MCP server's HTTP reader in `codec::http1` (ENG-2d); malformed-input tests of the app, `mcp` and `ai-core` readers (REL-a3b); 2026-12-24 (round 10): the no-network test, which ticks the Everywhere box "With the assistant and MCP off, OpenStation opens no network connection (tested)" (M8-3c2, SC-M8-10); HTTPS on macOS and Linux through the system's `curl` (REL-c2); time-outs per provider and "cannot reach" errors that say why (M8-2a6a); the sign-in profiles of ChatGPT, OpenRouter, Entra ID and any OIDC server with two presets, a library checked against the mock (M8-3a5); Preferences ▸ Developer and the managed Python's status and install card, the real install [UNVERIFIED] (M8-4a1) · **Depends on:** the command engine (`openstation_app::api`) and the M2–M5 vertical slices · **Blocks:** nothing
**Read with:** [../testing.md](../testing.md) · [../quality.md](../quality.md) (security) · [../references.md](../references.md) (the verification policy covers every provider endpoint, auth flow and the MCP spec) · [../decisions.md](../decisions.md) ADR-013

Goal, three parts sharing one foundation:

1. **An assistant inside OpenStation** that works with any LLM provider and the usual and modern ways of signing in. It has what a harness needs: streaming, tools, context control, compaction, usage budgets and permission modes.
2. **An MCP server for the station.** Other AI apps (Claude Desktop, Claude Code, Cursor, VS Code, Codex …) can build robot programs in it: they understand the station, preview and apply changes, and ask the user when they need input.
3. **Users build their own features inside OpenStation.** Python extensions come first, then a source mode that changes OpenStation itself. Both live in a Developer section switched on in Preferences.

## Decisions taken with the user (2026-12-21)

| Question | Decision |
|---|---|
| How users build features | Extensions first (stage 4), then Source mode (stage 6) |
| Extension language | Python (the user asked for the easiest option for extension authors). Extensions run in their own process and talk to OpenStation through an SDK, so a crash cannot take OpenStation down. |
| Python runtime | Managed by OpenStation: `uv` fetches a private CPython and each extension's libraries. **The user approved the PSF licence** of the runtime (outside the MIT/Apache/BSD/ISC/Zlib list); Preferences can point to another Python. |
| What an MCP client works on | The open window, live; with none open, a headless OpenStation on a file it names |
| Where MCP clients connect from | This computer only: stdio, plus HTTP on 127.0.0.1 with the local-API key |
| MCP behaviour | Fully practical (user, 2026-12-21). A request like "align the program on the table, offset it by N and write the program" must be understood end to end, and the client asks the user when input is needed. |
| Providers | All kinds: direct APIs, company clouds, local models, gateways and any compatible endpoint |
| Secrets | OS credential store (Windows Credential Manager, macOS Keychain, Linux Secret Service); environment variables and a token helper command also work |
| Permissions | Modes Plan / Ask / Auto, **default Ask**. In every mode it always asks before: files outside the work folder, running code it just wrote, anything on a real controller, and going over a budget. The same rules apply to MCP clients and extensions. |
| Data to cloud providers | Sent freely; the user's choice of provider is the decision. A per-chat log of what was sent is kept for transparency. |
| Usage control | Token and money budgets; a dated, editable price table |
| IT policy file | Not needed |
| Placement | New milestone M8, worked now. The offline-first rule gains one exception: network for AI providers only when switched on. |

## How it fits

```
                    ┌──────────────── openstation-app ────────────────┐
 Assistant panel ──►│                                                 │
 MCP clients ──────►│  station tool layer (agent)                     │
   (stdio / HTTP)   │   tools = engine commands + station tools       │
 Extensions ───────►│   permissions (Plan/Ask/Auto) · previews ·      │──► command engine
   (Python process) │   questions · one undo step per change          │    (api, journal)
                    └───────┬───────────────────────┬─────────────────┘
                            │                       │
                    ai-core (new crate)       mcp (new crate)
                    providers, auth, HTTP,    JSON-RPC, MCP server
                    streaming, context,       + client, stdio and
                    compaction, usage         loopback HTTP
```

- **One tool layer for everyone.** The assistant, MCP clients and extensions all reach the station through the same layer, so they all get the same tools, previews, questions, permissions and undo. Every tool is an engine command, or is built from engine commands (the engine rule).
- **New UI-agnostic crates** (ADR-013), with no rendering dependency:
  - `ai-core`: message model, provider wire formats, authentication, the HTTP client, streaming, context accounting, compaction, usage and prices, secrets.
  - `mcp`: JSON-RPC 2.0, both MCP spec generations, server and client, stdio and loopback HTTP transports.
- Dependency direction is unchanged: openstation-app → ai-core, mcp.

## Scope

### 1. The station tool layer: understanding the station

- **Overview** (a tool and a resource):
  - robot (model, tool, base);
  - parts and fixtures: kind, size, position in world and in the work frame, top-face height, CAD holes;
  - work objects and frames;
  - paths: targets, length, work object, speeds;
  - measurements, the selection, and the units (mm, °).
- **Find**: fuzzy search by name, kind, tag and description ("the table" ↔ a part named *Table_1*). When more than one thing fits, it asks instead of guessing.
- **Descriptions and tags** on parts, frames and paths. This is a new optional field, saved in the `.ostation` and edited in Properties, so the AI knows what a part *is*.
- **Describe**: one thing in detail. Planar faces with normals and areas (so "top face" is addressable), edges and loops, holes, frames.
- **Geometric references in arguments**: `part:Table.face:top`, `frame:wobj1`, `point:x,y,z@frame`. These extend the engine's names, so one call can say "align onto the top of the table".
- **Preview, then apply.**
  - Every changing tool has a preview (`dry=true`) that returns what would change. The preview gets an id; `apply id=` applies exactly that preview.
  - In Ask mode the change card appears in the window, with the same see-through 3D previews as the Move window.
- **View**: a PNG of the 3D view (named or computed camera, highlights) returned as an image. A client can check its own work. Headless needs an offscreen render.
- **Questions**: a missing or ambiguous value becomes a question with a small form (choice, number with arithmetic, text, pick in 3D). How it is delivered is in section 2.
- **Workflows**: align a program to a fixture, program a plate, path from edges, check reach and fix configurations, write RAPID. They are MCP *prompts* for clients and *skills* for the assistant.
- **A domain primer**, sent as MCP server instructions and the assistant's system prompt:
  - units and frames (world → work object user/object frame → target);
  - the RAPID basics, verified per references.md;
  - the engine's conventions: preview then apply, ask when ambiguous.

### 2. MCP server (this computer only)

- **Transports.**
  - `openstation-app --mcp` over stdio: the client starts it, as Claude Desktop, Claude Code, Cursor, VS Code and Codex do.
  - `POST /mcp` on 127.0.0.1 next to the local API. It needs the key from `api.txt`, and checks the `Origin` header to stop DNS rebinding.
  - The server is off until switched on in Preferences ▸ AI ▸ MCP.
- **Spec generations** (verify against the spec text at implementation, per references.md):
  - **2026-07-28**, the current one: stateless, the protocol version and client capabilities in each request's `_meta`, `server/discover`, `Mcp-Method`/`Mcp-Name` headers on HTTP, `input_required` results for questions, error codes −32020…−32022.
  - **2025-06-18 / 2025-11-25**, for clients that still use them: `initialize` handshake, sessions over HTTP, `elicitation/create`.
- **Open window, else headless.**
  - With a window running and MCP on, the stdio process forwards to it, so changes appear live, one undo step each.
  - With none, it runs headless on the station or backup file the client names, and saves on request.
- **Questions**, in this order:
  1. the client's own input request, if it supports one;
  2. a question card in the open window;
  3. the question returned as text for the model to ask.
- **Permissions**: the modes apply per client (default Ask).
  - In Ask mode the client's call waits while the change card is shown in the window.
  - Headless, the approval goes through the client's input request. Failing that, the preview id is returned and the client's own tool approval is the consent to `apply`.
- **Tools, resources, prompts.**
  - Tools: every engine command as a typed tool (JSON Schema from its parameters, deterministic order), plus the station tools.
  - Resources: station, paths, modules, selection, primer.
  - Prompts: the workflows.
- **Client setup**: Preferences ▸ AI ▸ MCP ▸ *Add to …* (Claude Code, Claude Desktop, Codex, Cursor, and Microsoft Copilot: GitHub Copilot in VS Code/CLI and Visual Studio, Windows agents) writes that client's config after asking, or shows it to paste.

### 3. The assistant harness

**3.1 Providers and wire formats.** Each endpoint and field is verified against the provider's documentation when it is built.

| Wire format | Providers |
|---|---|
| Anthropic Messages | Anthropic API; Claude on AWS Bedrock, Google Vertex AI, Microsoft Foundry |
| OpenAI Responses | OpenAI; Azure OpenAI / Foundry; Sign in with ChatGPT plan usage |
| OpenAI Chat Completions (compatible) | Ollama, LM Studio, llama.cpp, vLLM, OpenRouter, LiteLLM, Portkey, Mistral, xAI, DeepSeek, Groq, company gateways, any compatible URL |
| Google Gemini | Gemini API; Vertex AI |
| AWS Bedrock Converse / ConverseStream | Every Bedrock model (binary event-stream framing) |

**3.2 Authentication.**
- **Keys and tokens**: API key (any header or query parameter), bearer token, custom headers, and a **token helper command** (its output is the token, cached for a set time; this covers company single sign-on).
- **OAuth 2.0 authorization code + PKCE with a loopback redirect** (RFC 7636 / RFC 8252):
  - **Sign in with ChatGPT** for plan usage. OpenAI documents it for open-source apps; OpenStation is MIT/Apache. Client registration via `dynamic_agent_client`; Responses API only. Eligibility is [UNVERIFIED] until the user signs in.
  - **OpenRouter**.
  - Any OIDC gateway.
  - **Microsoft Entra ID**, with the company's own app registration (tenant and client id).
- **OAuth device code** (RFC 8628): Entra ID and generic.
- **AWS**: Bedrock API key; SigV4 with `~/.aws` profiles; IAM Identity Center (SSO) token cache; `credential_process`.
- **Google**: API key (Gemini); Application Default Credentials (`gcloud auth application-default login`, refresh token) for Vertex AI. Service accounts go through the token helper, so no RSA dependency is needed.
- **Azure**: key, Entra ID, or the Azure CLI token through the helper.
- **Local servers**: no auth.
- Tokens refresh before they expire. A failed sign-in says what to do.
- **Not offered**: signing in with a Claude Free/Pro/Max subscription. Anthropic's rules reserve that for Anthropic's own apps (reported February 2026; verify the official page at implementation). Claude is reached with an API key or through Bedrock, Vertex or Foundry.

**3.3 Conversation, streaming, tools.**
- Many chats, saved per user and linked to the station file. Search, rename, fork from a message, edit and resend, export to Markdown or JSON.
- Streaming with Stop.
- Retries with backoff on 429, 5xx and "overloaded", honouring `Retry-After`; a fallback model; timeouts; offline detection.
- Parallel tool calls. Tool results are capped in size; a longer result returns a handle so the rest can be fetched.
- Images: 3D view captures and pasted pictures. Thinking and effort controls where the model has them.

**3.4 Context control.**
- A live meter split into instructions, tools, station, messages and attachments.
- Attach things with `@name`, `@sel` or `@module:Name`; pin messages or attachments; leave a message out.
- Deferred tool loading: a tool-search tool keeps the ~70 engine tools out of the context until needed.
- Prompt caching where the provider has it (explicit cache breakpoints, or automatic).
- Per-chat instructions. Context window sizes come from a dated, editable model catalogue, or from the provider's models endpoint where it reports them.

**3.5 Compaction.**
- Automatic at a set fill (default 80 %), or manual with a focus ("/compact keep the plate details").
- The summary can use a cheaper model. The last turns and pinned items stay verbatim, and tool call/result pairs are never split.
- A marker shows where compaction happened. The full transcript stays on disk.

**3.6 Usage control.**
- Token and money budgets per chat, day and month, per provider and in total. Warn at 80 %; stop at 100 % and ask before going on.
- Money comes from a **price table shipped with its date and a source link per row**. Prices are verified from the providers' pricing pages when written, and the table is editable. An unknown model shows tokens, with cost "unknown".
- Cost per message (cache reads and writes counted), daily and monthly reports, CSV export, and rate-limit headers shown.

**3.7 Permissions.**
- **Plan** reads and proposes. **Ask** (the default) reads freely and shows every change as a card: Apply, Apply all in this chat, or Skip. **Auto** applies directly, one undo step each.
- The always-ask list holds in every mode.
- Per-tool allow rules can be saved ("always allow `simulate`").

**3.8 Harness extras** (stage 5).
- **Skills**: Markdown files with a description, loaded when relevant. Built in: OpenStation workflows, writing extensions, source mode. The user can add their own, such as "how we program plates".
- **Memory**: user memory and station memory, which the assistant reads and writes, visible and editable.
- **Subagents**: read-only helpers with their own context, returning a summary. They can run in parallel, for example one checks reach while another drafts RAPID.
- **Hooks**: station events (opened, saved, before export, simulation finished, before a tool call) run a command or an extension.
- **MCP client**: the assistant uses other MCP servers' tools (company documents, PDM, Git), namespaced and under the same permissions.
- **Slash commands**: `/compact`, `/clear`, `/model`, `/mode`, `/usage`, `/context`, `/skills`, `/memory`, `/export`.

### 4. Extensions (Developer section, stage 4)

- **What an extension is.** A Python file, or a folder with a `pyproject.toml`, in the profile's `extensions/` folder.
  - Its libraries are declared in the standard inline block (`# /// script` … `dependencies = ["numpy"]`), and `uv` installs them into a cached environment.
  - What it contributes is declared in code with SDK decorators (`@command`, `@panel`, `@on(...)`) and reported when the process starts.
- **SDK** (`sdk/python/openstation`, standard library only).
  - Reading: `station.paths()`, `station.targets(path=…)`, `station.parts()`, `station.get(name)`.
  - Running: `station.run("…")`. Typed calls for **every engine command**, generated from the engine's specs, with editor stubs (`.pyi`).
  - Questions: `ui.ask(...)`. Also progress, cancel and logging.
- **Contributions.**
  - Commands become engine commands (`x.<extension>.<name>`), so the command line, scripts, MCP clients and the assistant can call them.
  - Ribbon buttons, right-click menu items per kind of thing, and panels. Panel fields: number with arithmetic, text, choice, check, pick in 3D (target, part, face, point), table, button.
  - Event handlers.
- **Process.** JSON-RPC over the extension's stdin/stdout.
  - Started on first use and kept warm; restarted after a crash with its traceback shown.
  - Cancel stops a hang. On Windows a Job object ends it with OpenStation.
  - Hot reload when the file is saved.
- **Undo and trying.** A run is **one undo step**. In Ask mode it runs on a copy of the station first; *Keep* puts the copy's result in as one undo step and *Undo* drops it. The card lists what changed and highlights it in 3D.
- **Trust.**
  - Station access is limited by what the extension declares (read, or read and edit), enforced at the API.
  - Python itself can reach files and the network like any program the user runs. This is said plainly in the UI: install only extensions you trust.
  - Code the assistant just wrote never runs without asking.
- **Written by the assistant.** It writes the extension from a request and checks it: compiles it, lints it with `ruff` through uv, and runs its tests on a copy. Then it shows the code and the access it asks for, and installs it after the user's approval.
- **Sharing**: export and import as one `.osext` file. Logs per extension; *Open in editor*; a debugger can attach.
- **Offline PCs**: the managed Python and the libraries in use go into the transfer archive.

### 5. Source mode (Developer section, stage 6)

- Needs the OpenStation sources (repository or transfer archive), the Rust toolchain the launcher installs, and git.
- The assistant reads, searches and edits files in the source tree, following the project's own `CLAUDE.md` and `docs/`.
- It runs allow-listed commands: launcher build/test/clippy/fmt, and git status/diff/branch/commit. Anything else asks.
- Work happens on a branch (`my/<feature>`) and shows as a diff. OpenStation restarts into the new build, saving and reopening the station; *Back to the official build* is one click.
- Updating OpenStation merges the user's branches, with the assistant helping resolve conflicts.
- **Delivered so far (M8-6a1, round 12, the core; engine commands only):** `dev.source.init` sets source mode up for a git checkout as it is, or copies sources without git history (a transfer archive) into a private repository on the branch `official`; each branch `my/<name>` lives in its own git worktree under OpenStation's own folder; the file tools read, search, write and edit inside that worktree only (paths checked by the backup crate's `safe_path::check`, links resolved, `.git` refused); `dev.source.diff` shows the change since the branch started without staging anything; `dev.source.commit` commits it (and completes a merge once no conflict marker is left); `dev.source.delete` removes a branch with its folders; `dev.source.exec` runs another program in the worktree, always asked. Git runs only subcommands that work on this computer, as an argument list, with no prompt; every start passes the network guard. The built-in assistant is offered these commands only while source mode is set up; MCP clients, extensions and local API callers never reach them (`tests/source_mode.rs`, 12 tests).
- **Still to come:** launcher runs in a branch (build, test, lint, fmt, clean, each in its own job with Cancel; the set-up `doctor` check; `exec` off the window's thread and its process tree ended at its deadline) and the "ask once per change" approval hash in use (M8-6a2); restarting into a branch's build and *Back to the official build* (M8-6a3); merging the user's branches on an update, `Merge` and `Fetch` under a `SourceUpdate` permit, and the Preferences ▸ Developer panel for source mode (M8-6a4).

### 6. UI

- **Preferences ▸ AI**:
  - turn the assistant on;
  - providers and accounts (add, sign in, test, remove);
  - models and the model catalogue;
  - budgets and prices;
  - the default permission mode and saved allow rules;
  - MCP (on/off, port shared with the local API, connected clients, *Add to …*);
  - the sent-data log.
- **Preferences ▸ Developer**: turn the Developer section on, the Python runtime (install, update, choose another), extensions, source mode.
- **Assistant**: a dockable section (left, right, bottom or its own window).
  - Header: provider and model, mode, context ring, cost.
  - Messages: Markdown with code blocks (copy; RAPID opens in the Code tab), collapsible tool rows, change cards with 3D preview, question cards, compaction markers.
  - Input: `@` mentions, `/` commands, pasted images, Stop.
  - Footer: usage against budget.
- **Ribbon**: an **AI** tab (Assistant, New chat, Mode, Model, Usage, MCP). A **Developer** tab when it is on (Extensions, New extension, Source mode, Logs). Extension buttons go into the tab and group they name.
- Station, backup and `.ostation` share one window, as everywhere else.

### 7. Engine commands (the engine rule)

- **Assistant**: `ai.ask`, `ai.chat.new|list|open|export|delete`, `ai.model`, `ai.mode`, `ai.compact`, `ai.context`, `ai.usage`, `ai.budget`, `ai.provider.add|list|test|signin|signout|remove`, `ai.prices`.
- **MCP**: `mcp.serve`, `mcp.mode`, `mcp.setup`. The clients that called are listed in Preferences and the status bar.
- **Extensions**: `ext.list|new|install|uninstall|enable|disable|run|reload|export|import`.
- **Developer**: `dev.enable`; source mode `dev.source.init|status|branch|list|read|search|write|edit|diff|commit|delete|abort-merge|exec` (kinds: `status`, `list`, `read`, `search`, `diff` are Read; `init`, `branch`, `write`, `edit`, `commit`, `delete`, `abort-merge`, `exec` are File). None is offered to MCP clients, extensions or the local API; the built-in assistant gets them once source mode is set up (Read in every mode; `branch`, `write`, `edit`, `commit`, `abort-merge` follow the mode; `init`, `delete`, `exec` always ask). M8-6a2 to M8-6a4 add the launcher, restart and update commands.
- Every extension command is an engine command too.

### 8. Security and privacy

- **Secrets** live only in the OS credential store. They never reach settings, logs (authorization headers are redacted), station files, chats, the transfer archive, MCP clients or extensions.
- **No network when off**: with the assistant and MCP off, OpenStation opens no network connection.
- **The network guard (M8-3c1, crate `netguard`, ADR-018 in decisions.md).** Every connection, listener and program start of OpenStation names a purpose and asks one guard first: `ai-provider`, `sign-in`, `token-helper` and `mcp-client` are allowed only while "Use the assistant" is on; `local-api` while the local API or MCP is on (they share one listener on the loopback address); `mcp-http` while MCP is on; `mcp-bridge` in an `--mcp` process; `controller`, `ext-debug` and `source-update` only while a permit for that action of the user lives (`controller`: from connecting until disconnecting; a permit is held for a session or spent by one check); `python-setup` needs the extensions switch and a permit; `spawn` (a program started for any other reason) is always allowed and recorded. A permit never turns a switch on. Refusals are whole sentences (for the providers: "The assistant is off (Preferences, AI, Use the assistant).").
- **The switch.** "Use the assistant" (Preferences > AI providers, the first row; the Assistant panel's "Turn the assistant on"; `ai.enable on=true|false`, also headless; the line `ai_enabled = on|off` in settings.txt) is off for a new installation. A settings file written before the switch existed, beside an `ai.json` with at least one provider, loads as on (the decision is written into the file at once). While it is off, `ai.test`, `ai.ask`, Compact and Go on refuse before any request is built; with the assistant, the local API and MCP all off, OpenStation opens no network connection (the no-network test `tests/network_off.rs`, SC-M8-10, M8-3c2).
- **`net.report`** (kind Read; Command line, `--exec`, and the MCP tool `net_report`) prints the switches in effect and every attempt of the session (the newest 512), allowed or refused: purpose, `connect host:port` / `listen port` / `spawn program` (a program's name, never its arguments), time in UTC. Preferences > AI providers shows the newest 12 under "Network activity this session". `api.serve on= port=` (kind Setting, window only, never offered to AI applications) is the command behind Preferences > Automation.
- **The source-scan rule.** `crates/openstation-app/tests/network_sites.rs` scans every `crates/*/src/**/*.rs` for the calls that reach the network or start a program (`TcpListener::bind`, `TcpStream::connect`, `UdpSocket::bind`, `WinHttpOpen`, `WinHttpConnect`, `ShellExecuteW`, `ToSocketAddrs`, `Command::new`, `process::Command`) and requires each file and call to be listed with its purpose and to ask the guard; a package that adds a site adds its row in the same commit, and a network crate (`reqwest`, `hyper`, `ureq`, `curl`, `socket2`, `mio`) in `Cargo.lock` fails the build.
- **The MCP HTTP endpoint** binds to the loopback address only, needs the key and checks `Origin`.
- **Prompt injection**: tool results from backups, files, RAPID comments and other MCP servers are data. The always-ask list and the modes keep high-impact actions behind the user.
- **Real controllers** (M6, later): always ask, never Auto.
- **Data sent**: freely, by the user's decision. The per-chat sent-data log shows what went where. Each provider is labelled *local* or *cloud*.

### 9. Dependencies (planned; each justified in decisions.md when added)

- `serde` + `serde_json` (MIT/Apache), direct in the new crates: provider and MCP JSON is deep and varied.
- **HTTPS on Windows**: WinHTTP through the existing `windows-sys`, with no new crate. The system proxy (PAC/WPAD), authenticated company proxies and the company's root certificates work as they do in the browser.
- **HTTPS on macOS/Linux**: the system's `curl` program, driven with `curl -q -K -` and its options on standard input (ADR-013 addendum, decision D8, package REL-c2). No TLS crate is added; `ureq` + `rustls` were dropped because they cannot be built or checked without a C compiler.
- **Secrets**: Windows Credential Manager through `windows-sys`; on macOS the login Keychain through the system's `security` program, on Linux the Secret Service through `secret-tool` (ADR-013 addendum part two, decision D8, packages REL-c3a and REL-c3). No crate is added; `keyring` was dropped. Preferences reads the store off the window's thread.
- **Not linked**: `uv` (MIT/Apache), downloaded by OpenStation itself, from GitHub Releases, pinned by version and SHA-256, when the user presses Install or Update in Preferences > Developer (or runs `ext.python action=install yes=true`); the launcher downloads no Python tool, and people who run the prebuilt program from the transfer archive never run the launcher (decision D7; ADR-013 amended, decisions.md, round 10, M8-4a1); the Python runtime (PSF, approved).
- **Avoided**:
  - `tokio` and the `rmcp` SDK: OpenStation runs on std threads (`jobs.rs`), and an own MCP layer keeps both spec generations.
  - Markdown crates: a small renderer is enough.
  - Tokenizer data: counts come from the providers' usage numbers and count endpoints, estimated until the first reply.

## Stages (order: what can be verified without anyone's keys comes first)

1. **Station tool layer + MCP server.** Verifiable on this PC with a scripted client and with Claude Code as a real client.
2. **`ai-core` + the assistant**: Anthropic, OpenAI (Responses and compatible), Gemini; key, helper and OS store; streaming, tools, modes, cards, context meter, compaction, usage.
3. **Authentication breadth and the company clouds**: PKCE loopback (ChatGPT, OpenRouter, OIDC, Entra ID), device code, AWS (SigV4, SSO, Bedrock Converse), Google ADC (Vertex), Azure.
4. **Extensions**: managed Python, SDK, contributions, copy-then-keep, assistant authoring, sharing.
5. **Harness extras**: skills, memory, subagents, hooks, MCP client, chat history.
6. **Source mode.**

Each stage ends shippable, with its own E2E scenarios (SC-M8-xx), DoD, docs and a commit.

## Acceptance (approved by the user 2026-12-21)

**Stage 1: MCP server**
- [x] **Transports and versions.** *(done 2026-12-21, SC-M8-01)* `--mcp` (stdio) and `POST /mcp` (127.0.0.1, key, `Origin` checked) answer both spec generations: 2026-07-28 (`server/discover`, version per request) and 2025-06-18 / 2025-11-25 (`initialize`). An unsupported version gets the spec's error. Conformance tests with a scripted client for each generation, over stdio and HTTP.
- [x] **Tools, resources, prompts.** *(done 2026-12-21; `view` then needed the window. Since 2026-12-24, round 13, M8-2a11: headless `view` is drawn offscreen by the window's renderer, `tests/headless_view.rs::offscreen_view_matches_the_window_picture`, `tests/mcp_station.rs::headless_mcp_view_returns_a_picture`; the picture on CI systems [UNVERIFIED] until a run prints "picture")* Every engine command is a typed tool, in deterministic order. The station tools (overview, find, describe, view, preview/apply, simulate, reach check, RAPID read/check/write), resources and prompts exist.
- [x] **The worked example, through MCP calls only** *(done 2026-12-21: demo station and the sample backup)*, on the sample station and on a backup: "align ‹path› onto the top of ‹part›, offset it +50 mm in Z of that part's frame, and give me the RAPID".
  - Find resolves the part; an ambiguous name becomes a question.
  - The preview shows what moves; apply is one undo step.
  - The RAPID checks clean, the simulation runs and reach is reported.
  - Covered by an E2E test with the scripted client.
- [x] **Questions.** *(done 2026-12-21; earlier answers travel in a signed `requestState`)* A missing or ambiguous value comes back as an input request (`input_required` in 2026-07-28, `elicitation/create` in 2025). A client with neither gets the question in the open window, or as text when there is no window. All three are tested.
- [x] **Window and headless.** *(done 2026-12-21: cards screenshot-verified; live bridge to a window checked with a real `--mcp` process)* With the window open and MCP on, changes appear live, and Ask mode shows the card in the window before applying. With no window, the stdio server runs headless on a named file and saves on request. Both are tested.
- [ ] **Live check** with Claude Code on this PC as the client, with screenshots of the window during the run. *(2026-12-21: with the user's OK, registered in Claude Code's user settings (`claude mcp add --scope user`). The registered command answered a 2026-07-28 client (`server/discover`, 76 tools, approval asked, `overview`). Claude Code's own health check was skipped because the CLI does not trust the project folder. A session using the tools is still to be run.)*
- [x] **Client setup** *(done 2026-12-21: Claude Code (its own command), Claude Desktop, Codex, Cursor (shown only), and a Microsoft Copilot section — GitHub Copilot in VS Code/CLI and in Visual Studio, Windows agents through `odr.exe` with an MCPB manifest (Microsoft 365 Copilot / Copilot Studio not offered: internet servers only); writing into real user files and ODR registration [UNVERIFIED])*: *Add to …* writes the config after asking, or shows it to paste.

**Stage 2: assistant**
- [ ] **Wire formats.** Anthropic Messages, OpenAI Responses and Chat Completions, and Gemini are tested against representative responses from the providers' documentation: text, streaming, parallel tool calls, images, usage including cache, errors, rate limits. Bedrock Converse, Azure and Vertex follow in stage 3. *(2026-12-21: all four built and tested for text, streaming, a tool call, images, usage with cache, and errors; rate limits and retries in the client. Parallel tool calls are tested only for Anthropic (end to end through the session); the other three decoders handle several calls, but no test covers it yet.)* *(2026-12-23, M8-2a1: parallel tool calls are now tested for all four wire formats, from streams built from the documented shapes (`crates/ai-core/tests/fixtures`, `tests/parallel_calls.rs`) and through the assistant (SC-M8-02 `parallel_calls_from_every_wire_format_come_back_in_order`); the Chat Completions decoder no longer merges calls sent without `index`, reads `function.index`, and does not double a repeated name. Live multi-call streams stay [UNVERIFIED]. Still open in this box: rate limits (M8-2a2).)* *(2026-12-24, M8-2a2: rate limits. The Anthropic and OpenAI rate-limit headers are read from every answer as their documentation names them, none for Gemini (`client::tests::rate_limit_headers_are_read_per_kind`), carried with each turn, and a 429 names the limit used up (`turns_carry_their_provider_limits_and_429s_say_what_ran_out`); `Retry-After` as an HTTP date in all three RFC 9110 forms (`retry_after_http_date_is_honoured`, `timefmt::tests::http_dates_in_all_three_forms`); through the assistant, SC-M8-02 `each_answer_shows_its_cost_and_the_limits`. Integration run of round 5: 2 169 passed, 0 failed (Windows); CI run 11 (51513274831) green on Windows, Linux and macOS. Live headers stay [UNVERIFIED]. Every part of the box is now built and tested; it is ticked once its 2026-12-21 parts (text, streaming, a tool call, images, usage with cache, errors) are recorded here with their tests. Stage 3's Azure part: the presets `azure-openai` (OpenAI Responses, `api-key`) and `foundry-claude` (Anthropic Messages, `x-api-key`, no `fallbacks`), M8-3b-7, `auth::azure::tests::azure_openai_v1_request_with_api_key_header`, `foundry_claude_request_has_no_fallbacks_and_takes_x_api_key`; Bedrock Converse (M8-3b-4) and Vertex follow.)* *(2026-12-24, round 8, libraries in `ai-core`, scripted streams only, every Bedrock and Google Cloud statement [UNVERIFIED]: the Bedrock part (M8-3b-4): Amazon Bedrock's Converse format with its event-stream decoder (`providers::bedrock::tests::converse_stream_fixture_becomes_a_turn`, `converse_parallel_tool_calls_come_back_in_order`, `converse_stop_reasons_map`, `converse_exceptions_say_whether_to_retry` and ten more) and Claude through InvokeModel (`bedrock_invoke_body_has_version_no_model_and_breakpoints`, `providers::anthropic::tests::bedrock_invoke_chunks_decode_like_the_anthropic_stream`); the Vertex part (M8-3b-4's `:streamRawPredict` body and M8-3b-6's presets: `auth::google::tests::vertex_claude_url_and_body`, `vertex_gemini_url_reuses_gemini_request`). Neither package claims the box: it is judged once SC-M8-04 (M8-3b-8) drives these formats through the app.)*
- [ ] **Chat.** Streaming with Stop, retries with backoff (`Retry-After` honoured), a fallback model. Tools go through the tool layer. Plan/Ask/Auto with change cards and 3D previews; the always-ask list holds in every mode. *(2026-12-21: done, and screenshot-verified in the window with a scripted provider, except the fallback model: only Anthropic's server-side `fallbacks` is sent. There is no fallback for the other providers yet.)* *(2026-12-23, M8-2a0: a declined turn from any provider is billed and shown as a notice, runs none of its tool calls and never enters the history; a request declined at once goes back to the input box and is left out of summaries; a declined summary keeps the history and is not asked for again until the user writes. Anthropic server-side fallback turns are kept as Anthropic says to send them back (no tool call or thinking from before the handover, the answering model from the `fallback` block, the beta with every request whose history holds one; ten models take `fallbacks: "default"`). Tests: SC-M8-02 `a_refused_turn_runs_no_tool_and_leaves_no_trace`, `a_tool_call_before_a_server_side_handover_is_not_run`, `a_declined_summary_keeps_the_history`, `a_declined_summary_is_not_asked_for_again_every_round`, `a_request_declined_right_after_a_summary_comes_back`. The box stays open: the client-side fallback chain is M8-2a4a / M8-2a4b; a live refusal and handover are [UNVERIFIED].)* *(2026-12-24, M8-2a4a and M8-2a4b: a fallback model for every provider. In `ai-core` a turn runs over a chain of up to three fallback models per provider, moving on after an overload, a rate limit, a quota answer (another provider only), an unreachable provider (another provider at another address only), a missing model or a decline (never for `reasoning_extraction` or `general_harms`, never after a server-side fallback unless the decline names a recommended model, never after other errors or Stop): `client::tests::overload_after_retries_falls_back`, `quota_falls_back_only_to_another_provider`, `refusal_on_openai_falls_back_to_next`, `recommended_model_is_tried_first`. In the assistant: the chain filtered by budgets, request stickiness after an overload, chat stickiness after a decline with **Back to**, `ai.fallback`: SC-M8-03 `tests/assistant_chat.rs::overload_falls_back_for_the_request`, `a_decline_moves_the_chat_to_the_fallback`, `sticky_for_the_request_then_primary_again`, `refusal_switch_sticks_for_the_chat_until_reset`, `over_budget_provider_is_left_out_of_the_chain`, `tests/ui_headless.rs::sc_m8_03_fallback_header_and_preferences_for_every_source`. Integration run of round 6: 2 320 passed, 0 failed (Windows). Scripted providers only; a live refusal, overload and hand-over stay [UNVERIFIED]. Every part of the box is now built; it is ticked once its 2026-12-21 parts (streaming with Stop, retries with backoff and `Retry-After`, tools through the tool layer, Plan/Ask/Auto with change cards and 3D previews, the always-ask list in every mode) are recorded here with their tests.)*
- [ ] **Context.** Meter by part, `@` attachments, pins, leaving a message out, tool search, prompt caching where supported. *(2026-12-21: done except tool search. The small tool set (`command` with `help`) stands in for models with little context. Prompt caching: Anthropic's top-level `cache_control`; OpenAI and Gemini cache by themselves.)* *(2026-12-24, round 9, M8-2a5a, library half of tool search: the wire formats carry deferred tools and found tools. On Anthropic's own API deferred tools go with `defer_loading: true` and found tools as `tool_reference` blocks; every other format and route leaves deferred tools out and names found tools as text; the meter counts deferred tools 0 (`providers::anthropic::tests::tool_reference_blocks_on_anthropics_own_api`, `anthropic_marks_deferred_specs`, `deferred_falls_back_to_neutral_off_anthropic_api`, `crates/ai-core/tests/deferred_tools.rs`, `context::tests::deferred_tools_count_zero_in_the_meter`). Requests are built and checked, nothing is sent; A11 and A12 stay [UNVERIFIED] (M8-live). Still open in this box: tool search itself (the deferred tool mode, `tool_search`, `call_tool`), judged when M8-2a5b's `deferred_tools_are_found_then_called` runs through the assistant.)* *(2026-12-24, round 12, M8-2a5b: tool search itself. A provider's tools can be "found on demand" (`ai.model provider=<id> tools=deferred`, Preferences ▸ AI providers ▸ Tools): requests carry `overview`, `find`, `describe`, `view`, `apply`, `preview`, `tool_search` and `call_tool`, the rest deferred; `tool_search` answers from the chat's deferred tools, `call_tool` runs a found tool through the same tool layer as a direct call; found tools go as `tool_reference` blocks on Anthropic's own API and as text elsewhere and on mixed fallback chains. Tests: SC-M8-02 `tests/assistant_chat.rs::deferred_tools_are_found_then_called`, `deferred_request_marks_every_engine_tool_but_the_core`, `tools_array_bytes_identical_across_rounds`, `call_tool_keeps_hidden_commands_hidden_and_files_asking`, `a_fallback_without_deferred_loading_gets_every_tool_the_chat_called`, `the_meter_counts_a_deferred_tool_once_it_goes_in_full`; `assistant::tests::call_tool_runs_through_the_agent_layer_with_permissions`. Integration run with it: 3 136 passed, 0 failed (Windows); CI run 51616258219 green on Windows, Linux and macOS. Scripted providers only; whether Anthropic accepts the `tool_reference` results as built is settled only by a live call [UNVERIFIED]. The default stays "All" (the brief's Question 1 to the user). Still open in this box: `@module:Name` attachments (M8-2a7); the box is ticked when they are in too and its 2026-12-21 parts are recorded with their tests.)* *(2026-12-24, round 13, M8-2a7: `@module:Name` attachments. `@module:Name` sends a backup's module or the station's program with the question, offered by the `@` completion; a long module is cut with a `read_more` handle (M8-2a6); a missing module is said in the message. `ai.context` and the meter's tip count the station and the attachments apart from the messages. Test: SC-M8-02 `tests/assistant_chat.rs::module_mention_attaches_the_module_text`. Integration run with it: 3 388 passed, 0 failed (Windows); CI: CI run 51654815738 green on Windows and Linux, macOS green in its re-run. Scripted providers only. The package claims no box. Every part of the box is now built; it is ticked once its 2026-12-21 parts (the meter by part, `@` attachments, pins, leaving a message out, prompt caching) are recorded here with their tests.)*
- [x] **Compaction.** Automatic at the set fill and manual with a focus. Tool pairs stay intact; pinned items and the last turns stay verbatim; the full transcript stays on disk. Tested on long synthetic chats with a mock provider. *(done 2026-12-21: a 30-round chat summarized several times with every tool pair intact; manual compaction with a focus; pins and the last two requests with their answers kept word for word.)*
- [ ] **Usage.** Token and money budgets per chat, day and month, per provider and in total. Warn at 80 %, stop at 100 % and ask. A dated, editable price table with sources; cost per message; CSV. *(2026-12-21: done except budgets per provider (the totals only), and a cost shown per message: each turn's cost is in the ledger and its CSV, while the chat shows its total.)* *(2026-12-24, M8-2a2: cost per message. A line under each answer gives its tokens, cost and model, kept with the chat and exported; a server-side fallback turn is billed per model that ran (`usage.iterations`); `ai.usage` gains `days=` and `provider=`. Tests: SC-M8-02 `each_answer_shows_its_cost_and_the_limits`, `tests/ui_headless.rs::sc_m8_02_each_answer_shows_its_cost_in_the_panel_for_every_source`, `assistant::tests::ledger_prices_each_attempt_at_its_model`. Still open in this box: budgets per provider (M8-2a3).)* *(2026-12-24, M8-2a3: budgets per provider. Each provider can have its own limits per chat, day and month in dollars and tokens, counting only its own spending, beside the total; the worse of the two decides and the card names it; Preferences' scope combo with a bar per limit; the spending line under the input; `ai.budget provider= clear=`. Tests: `usage::tests::provider_budget_stops_only_that_provider`, `total_and_provider_worst_wins`, `budgets_json_keeps_each_provider_and_reads_old_files`; `assistant::tests::budgets_round_trip_in_ai_json`; SC-M8-02 `tests/assistant_chat.rs::a_provider_budget_waits_for_go_on`, `tests/ui_headless.rs::sc_m8_02_budget_footer_and_bars_for_every_source`. Integration run of round 6: 2 320 passed, 0 failed (Windows). Every part of the box is now built; it is ticked once its 2026-12-21 parts (budgets per chat, day and month in total, the warning at 80 %, the question at 100 %, the dated, editable price table with sources, the CSV) are recorded here with their tests.)*
- [ ] **Live check** with at least one cloud provider and one local model. [UNVERIFIED] until the user supplies a key and a local server.

**Stage 3: authentication**
- [ ] **Flows.** API key, bearer, custom headers, token helper, authorization code + PKCE loopback (ChatGPT, OpenRouter, OIDC, Entra ID), device code, AWS (Bedrock key, SigV4 profiles, SSO, `credential_process`), Google ADC, Azure CLI. *(2026-12-24, libraries in `ai-core`, no window or command yet and no live call, every AWS and Azure statement [UNVERIFIED]: every provider request goes through one sign-in step, `auth::apply` (M8-3b-2); AWS SigV4 profiles and `credential_process` (M8-3b-5a: `auth::aws::tests::credentials_file_keys_win`, `credential_process_json_version_and_expiry`), SSO (M8-3b-5b: `auth::aws::sso::tests::sso_session_cache_file_name_is_sha1_of_the_session`, `portal_role_credentials_expiration_in_ms`), the Azure CLI (M8-3b-7: `auth::azure::tests::azure_cli_token_and_expires_on`); the AWS event stream Bedrock answers come in (M8-3b-3: `eventstream::tests::aws_published_message_decodes`). Still open: the Bedrock key and Bedrock formats (M8-3b-4), Google ADC (M8-3b-6), the OAuth refresh and the remaining M8-3a flows, the words and Preferences fields and SC-M8-04 (M8-3b-8).)* *(2026-12-24, M8-3a4, a library in `ai-core` checked against the mock sign-in server, no window or command yet: OAuth as a provider's sign-in kind; tokens kept in the credential store in parts, renewed before they run out and once more after a 401, by one chat and one OpenStation program at a time; sign-out with revocation where the server offers it (tests in `crates/ai-core/tests/oauth_tokens.rs`; the two lines below are now done). A live provider renewing or revoking a token and two real programs side by side stay [UNVERIFIED]. Still open in this box: the remaining OAuth flows and the sign-in window and commands (M8-3a5, M8-3a7), the Bedrock key and formats (M8-3b-4), Google ADC (M8-3b-6), the words and Preferences fields and SC-M8-04 (M8-3b-8).)* *(2026-12-24, round 8, libraries in `ai-core`, no window or command yet and no live call, every Google Cloud and Bedrock statement [UNVERIFIED]: Google ADC (M8-3b-6): the `authorized_user` file found on every system, its refresh token exchanged at a scripted Google token endpoint, the quota project, the expired and service-account messages (`auth::google::tests::authorized_user_refresh_form_body`, `adc_file_location_per_system`, `invalid_grant_says_gcloud_login`, `service_account_file_points_to_the_helper`, `a_refused_google_token_is_renewed_once`). M8-3b-4 built the Bedrock formats and the Bedrock key preset (`bedrock-claude-key`) at library level and claims no part of this box. Still open: the remaining OAuth flows and the sign-in window and commands (M8-3a5, M8-3a7), the words and Preferences fields and SC-M8-04 (M8-3b-8), which judges the Bedrock and Google parts through the app.)* *(2026-12-24, round 10, M8-3a5, a library in `ai-core` checked against the mock sign-in server, no window or command yet: the profiles of the authorization code + PKCE loopback flows for Sign in with ChatGPT (first registration with the host id, the issued client id afterwards, the signed identity token, plan use, the model list), OpenRouter (the sign-in ends with a key), Microsoft Entra ID and any OpenID Connect server, with the presets `chatgpt` and `openrouter-signin` (`crates/ai-core/tests/oauth_profiles.rs`, 19 tests, among them `chatgpt_different_client_refused`, `chatgpt_without_plan_scope_blocks_turns_with_message`, `chatgpt_request_omits_every_listed_field`; and the unit test `oauth::profiles::tests::entra_tenant_id_in_upper_case_is_lowered`); an identity token naming other audiences is refused (lead note L18). Every live sign-in stays [UNVERIFIED] (M8-live). Still open in this box: the sign-in window and commands (M8-3a7), the words and Preferences fields and SC-M8-04 (M8-3b-8); the box is ticked only when M8-3a7 and M8-3b are done.)*
  - SigV4 and PKCE are checked against the published test vectors. *(2026-12-23, M8-3a1: the PKCE half, by `oauth::pkce::tests::pkce_matches_rfc7636_appendix_b` (RFC 7636 Appendix B: the 32 octets give the verifier `dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk` and the challenge `E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM`), with `crypto::tests::b64url_rfc4648_vectors` under it. Open: the SigV4 half (M8-3b-2).)* *(2026-12-24, M8-3b-2: the SigV4 half, by `sigv4_vectors::sigv4_official_vectors` in `crates/ai-core/tests/sigv4_vectors.rs`: 16 cases of AWS's published `aws-c-auth` suite (commit `24bae874ee6964b56f1ccc9aac6cae220f699907`, Apache-2.0), the canonical request, string to sign, signature and `Authorization` header each equal to the files. Both halves of this line are done.)*
  - The flows are tested against a mock authorization server. *(2026-12-23, M8-3a2: the browser flow (authorization code + PKCE on a loopback port), by `crates/ai-core/tests/oauth_flows.rs` (`auth_code_pkce_round_trip` and the failure cases) against `MockAuth`. Open: the device code (M8-3a3) and the refresh (M8-3a4) against the same mock.)* *(2026-12-23, M8-3a3: the device code part, by `tests/oauth_flows.rs` (`device_pending_then_tokens`, `device_slow_down_adds_step`, `device_default_interval_is_5s_when_absent`, `device_expired`, `device_denied_and_entra_declined`, `device_cancel`, `device_unknown_error_stops`) against the mock's device routes. M8-3a6 added the RS256 signature check of identity tokens that Sign in with ChatGPT needs (`mock_signed_token_verifies`, `wrong_kid_refetches_once`; RFC 7515 A.2 vector in `oauth::rsa::tests::rfc7515_a2_verifies`); no flow calls it yet (M8-3a5). Still open in this line: the refresh against the same mock (M8-3a4). No real sign-in server has been contacted.)* *(2026-12-24, M8-3b-5b: the cloud half for IAM Identity Center: the SSO OIDC token endpoint and the sign-in portal answered by a scripted in-process transport (`auth::aws::sso::tests::*`). No AWS server has been contacted.)* *(2026-12-24, M8-3a4: the refresh against the same mock: `oauth_tokens::rotated_refresh_token_replaces_old`, `reused_refresh_token_ends_sign_in`, `unauthorized_forces_one_refresh_then_retries`, `signout_revokes_and_clears_keeps_client_id` (`crates/ai-core/tests/oauth_tokens.rs`); the mock gained the `refresh_token` grant, `/revoke` and a chat that needs a bearer token it handed out. Integration run of round 7: 2 427 passed, 0 failed (Windows). Every part of this line is done; no real sign-in server has been contacted.)* *(2026-12-24, round 8, M8-3b-6: the Google token endpoint half, at library level: the ADC refresh against a scripted Google token endpoint (`auth::google::tests::authorized_user_refresh_form_body`, `invalid_grant_says_gcloud_login`, `a_refused_google_token_is_renewed_once`). Judged with SC-M8-04 (M8-3b-8); no Google server has been contacted.)*
  - Tokens refresh before they expire. *(2026-12-24: cloud credentials are renewed before they run out: `credential_process` and AWS CLI credentials 5 minutes before (`auth::aws::tests::role_credentials_refresh_before_expiry`, M8-3b-5a), the IAM Identity Center token 15 minutes before, written back to the AWS cache (`auth::aws::sso::tests::sso_token_near_expiry_is_refreshed_and_written_back`, M8-3b-5b), Azure CLI tokens 5 minutes before (`auth::azure::tests::azure_cli_refreshes_before_expiry`, M8-3b-7). Open: the OAuth refresh (M8-3a4).)* *(2026-12-24, M8-3a4: the OAuth refresh. An access token is renewed when it has run out or is within a tenth of its lifetime of its end (60 to 300 s), inside the one sign-in step: `oauth_tokens::refresh_before_expiry_inside_apply`; once for four turns on four threads sharing one set of helpers (`concurrent_turns_refresh_once`) and once for two token caches sharing one lock folder, as two programs would (`two_caches_one_lock_dir_refresh_once`; tested in one process, two real programs side by side [UNVERIFIED]); all in `crates/ai-core/tests/oauth_tokens.rs`. Integration run of round 7: 2 427 passed, 0 failed (Windows). Every part of this line is done; no live provider has renewed a token.)* *(2026-12-24, round 8, M8-3b-6: Google ADC access tokens are kept until five minutes before they run out and renewed then (`auth::google::tests::adc_token_cached_until_expiry`, `expires_in_as_string`), at library level with a scripted token endpoint; judged with SC-M8-04 (M8-3b-8).)*
- [ ] **No secret leaks.** A test plants a secret and finds it in none of: settings, logs, station files, chats, the transfer archive. *(2026-12-24, round 9, M8-3c3: the fixes and the redaction this box relies on. `ai_core::secrets::Redactor` scrubs every key and token OpenStation hands out from the model's text, thinking, tool arguments, provider errors, saved and exported chats, the usage ledger, the Command line and every printed line; a call's secret arguments show as `••••`; `--exec` and `--serve` no longer print a key; tests use a key store of their own (`AiSettings::with_store`, `OPENSTATION_SECRET_STORE=memory`). Tests: `script_output::script_output_never_shows_a_key`, `serve_log_never_shows_a_key`, `ui_headless::a_key_never_shows_in_the_command_line_for_every_source`, `client::tests::client_scrubs_an_echoed_key_from_text_errors_and_tool_arguments`, `usage::tests::the_ledger_file_holds_no_registered_secret`. Still open: the planted-secret test over settings, logs, station files, chats and the transfer archive (M8-3c4).)*

**Stage 4: extensions**
- [ ] **Setup.** The Developer section is switched on in Preferences. The managed Python installs on first use, and offline from the transfer archive. *(2026-12-24, round 10, M8-4a1: Preferences ▸ Developer with the switch **Python extensions** (`dev.enable`, off by default; with it on the network guard allows `PythonSetup`), the status of the Python for extensions, the first-use install card, `ext.python action=status|install|update|use`, `ext.mode`; uv 0.14.0 pinned by version and SHA-256, Python 3.14 and ruff 0.17.8 through uv, every later uv call offline. Tests: `api_engine::sc_m8_20_developer_switch_and_python_commands`, `ui_headless::sc_m8_20_developer_section_offers_the_install_card_for_every_source`, `settings::tests::developer_switch_sets_the_extensions_flag`, `ext::runtime::tests::*` with a scripted runner (scenario SC-M8-20, M8-4a1 part). Still open: the real install, [UNVERIFIED] until the user gives the go-ahead (a download; `managed_runtime_installs_into_a_temp_folder` returns early without `OPENSTATION_TEST_NETWORK=1`), and the offline route from the transfer archive (M8-4a4).)*
- [ ] **Contributions.** One Python extension adds:
  - a command, callable from the command line, scripts, MCP and the assistant;
  - a ribbon button;
  - a menu item;
  - a panel, including picking in 3D;
  - an event handler.
  It hot-reloads on save. A crash shows the traceback and leaves OpenStation running; Cancel stops a hang.
- [ ] **Undo and trying.** A run is one undo step. In Ask mode it runs on a copy, and Keep/Undo shows what changed.
- [ ] **SDK.** Every engine command is callable from Python with editor stubs. The SDK has its own tests.
- [ ] **Assistant authoring.** The assistant writes, checks and tests an extension, then installs it after approval. Export and import work as one file.

**Stage 5: harness extras**
- [ ] Skills, memory, subagents, hooks, the MCP client, slash commands, and chat history (search, fork, export), each with tests. *(2026-12-24, round 13, M8-5a1: skills. The open Agent Skills format with a lenient front-matter reader, built-in, user and (switched on) other assistants' skills, the `skill` and `skill_read` tools in every tool mode, a skill loaded once per chat and kept through summaries, five built-in skills, `/name` in the panel, Preferences ▸ AI ▸ Skills, `ai.skill.*`; SC-M8-05's skills part, `crates/openstation-app/tests/assistant_extras.rs` (4 tests). CI: CI run 51654815738 green on Windows and Linux, macOS green in its re-run. Still open: memory (M8-5a2), slash commands (M8-5a3), chat history (M8-5a4), subagents (M8-5b1), hooks (M8-5b2), the MCP client in the app (M8-5b4a/b).)* *(2026-12-24, round 14, M8-5b1 and M8-5b2: subagents and hooks. Read-only subagents on copies of the station (the `agent` tool, built-in and user definitions, at most three at once, Stop ends them, one shared ledger, `ai.agent.list`, `ai.agent.run`) and the user's hooks on one event bus (`station.opened`, `station.saved`, `export.before`, `simulation.finished`, `tool.before`, blocking for exports and tool calls; `hook.*`; Preferences ▸ Automation ▸ Hooks); SC-M8-07, `crates/openstation-app/tests/assistant_extras.rs` (among them `sc_m8_07_two_subagents_in_one_turn_summarize_on_copies`, `sc_m8_07_a_blocking_hook_stops_an_export_and_a_run_runs_a_hook`). CI: run 51676050905 green on Windows and Linux, the tests ok on macOS too (the run marked failed by an unrelated macOS flake). Still open: memory (M8-5a2), slash commands (M8-5a3), chat history (M8-5a4), the MCP client in the app (M8-5b4a/b).)*

**Stage 6: source mode**
- [ ] With the sources and the toolchain present, the assistant changes OpenStation's code on a branch, builds, tests and lints it with the launcher, and restarts into it. One click goes back to the official build. *(2026-12-24, round 12, M8-6a1: source mode's core, engine commands only (section 5 above; `tests/source_mode.rs`, 12 tests, and unit tests in `source`). Still open: the launcher runs in a branch (M8-6a2), restarting into a branch's build and back (M8-6a3), updates, merging and the Preferences panel (M8-6a4); the box is ticked only after M8-6a4's real run.)*

**Everywhere**
- [ ] Every feature has its engine command.
- [x] With the assistant and MCP off, OpenStation opens no network connection (tested). *(2026-12-24, round 9, M8-3c1: every connection, listener and program start passes the network guard (`netguard`), refused while its switch is off; the source scan `network_sites::every_network_site_is_guarded` holds every site to it; refusals proven by `ai-core/tests/net_denied.rs` and `controller-comms/tests/net_denied.rs`. The launcher's smoke run with `OPENSTATION_NET_REPORT` set wrote `{"attempts":[]}` at three commits of this round (read by the lead). Still open: the no-network test itself (`tests/network_off.rs`) and the CI smoke step, M8-3c2.)* *(2026-12-24, round 10, M8-3c2: ticked by the lead. The test `a_full_session_with_the_assistant_and_mcp_off_opens_no_connection` in `crates/openstation-app/tests/network_off.rs` (line 772 at integration; its own process) runs one 22-line session (a station built, checked, simulated, measured, exported, saved and opened again, the synthetic sample backup opened, checked and exported, a provider added, the usage and `net.report` read, `ai.test` refused) in the test's process, where the guard records nothing, and in the real program from a script, whose network report must be `{"attempts":[]}`; then calls one site of every kind directly (the system transport, a chat turn for every wire format, the Bedrock and Vertex routes, an expired OAuth token, a token command, the Azure and AWS CLIs, the local API and MCP listeners, the sign-in listener) and finds each refused with its sentence, none allowed; on Windows `netstat -ano` is listed again and again while the program runs and shows no endpoint of its process. Evidence: CI run 51574090562, the test green on Windows, Linux and macOS, and the app smoke run on each system with `network report: {"attempts":[]}` (the new check of CI's `check` job); the window half on the development PC at `858d2ce` (the lead): the launcher's smoke run with `OPENSTATION_NET_REPORT` set while `netstat -ano` was listed again and again for the smoke process: "smoke: window opened and closed cleanly", "smoke run passed"; smoke processes watched: 1, listings while one ran: 7, endpoint rows: 0, the report `{"attempts":[]}`. Scenario SC-M8-10. macOS and Linux have no endpoint listing in the test (the guard's record, the report file and the refusals are the evidence there).)*
- [ ] DoD per CLAUDE.md for every stage.

## Verification limits

- **Real providers**: calls need the user's keys or accounts. Each provider is [UNVERIFIED] live until it has been used once; fixture tests are not live tests. The same goes for Sign in with ChatGPT eligibility, Entra ID with a company tenant, AWS SSO and Vertex.
- **Real MCP clients other than Claude Code** (Claude Desktop, Cursor, VS Code, Codex) are [UNVERIFIED] until tried.
- **macOS/Linux**: the HTTPS transport (curl, REL-c2) is built, tested on Windows against curl.exe, and ran its tests against local servers on Linux and macOS for the first time in CI run 51574090562 (green); a live provider through curl, proxies and Apple's curl with HTTP/2 answers stay [UNVERIFIED]. The secret store there is built (the login Keychain through `security`, the Secret Service through `secret-tool`: REL-c3a and REL-c3, round 12); SC-M8-30 runs through the system's curl with a store in memory, and no real Keychain or Secret Service has been reached by any test [UNVERIFIED] (REL-c6's opt-in CI jobs); its first CI run on Linux and macOS: run 51624704818, green.

## Sources (research 2026-12-21)

- MCP changelog 2026-07-28: https://github.com/modelcontextprotocol/modelcontextprotocol/blob/main/docs/specification/2026-07-28/changelog.mdx
- Sign in with ChatGPT: https://developers.openai.com/siwc/quickstart · https://developers.openai.com/siwc/token-sharing-open-source/sign-in
- Claude subscription sign-in in third-party apps (reported): https://winbuzzer.com/2026/02/19/anthropic-bans-claude-subscription-oauth-in-third-party-apps-xcxwbn/ — confirm on Anthropic's own legal and compliance page before writing the UI text.
