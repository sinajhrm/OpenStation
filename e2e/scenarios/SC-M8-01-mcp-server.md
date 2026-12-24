# SC-M8-01 — AI applications work in the station over MCP

**Milestone:** M8 stage 1 (station tool layer + MCP server)

**Automation:**
- `crates/mcp`: 16 unit tests.
  - JSON-RPC parsing.
  - The 2025 handshake: version agreement, `elicitation/create` through the client.
  - 2026-07-28 requests: `server/discover`, `input_required`, signed `requestState` across rounds, unsupported version, missing capabilities, method not found.
  - The stdio transport, with a question answered between lines.
  - HTTP: key, `Origin`, header agreement incl. base64 names, 2025 sessions, 202/404/405.
  - SHA-256 / HMAC-SHA-256 against FIPS 180-4 and RFC 4231 vectors; base64 against RFC 4648 vectors.
- `crates/openstation-app/tests/mcp_station.rs`: 9 tests.
  - The worked example on the demo station.
  - Questions in every way.
  - Resources and prompts.
  - A backup's routine onto a part.
  - The window's local-API port over real sockets (HTTP and the line bridge).
  - The real program as a stdio server (`--mcp --headless`).
  - `headless_mcp_view_returns_a_picture`: the real program's `view` under `--mcp --headless` (M8-2a11).
  - `net_report` is a tool, the network switches are not.
  - Every tool schema.
- `crates/openstation-app/tests/headless_view.rs`: `offscreen_view_matches_the_window_picture` (M8-2a11): `view view=iso` of a headless OpenStation against the 3D region of a real window's screenshot (`--demo-menu viewref`, `tests/data/view-iso-sample.png`), within OpenStation's tolerances.
- Unit tests in `agent.rs`, `agent/changes.rs`, `agent/fuzzy.rs`, `faces.rs`, `api/inspect.rs`, `mcpserve.rs`, and `shot.rs` (compressed PNG read back).
- Screenshots: `--demo-menu aicard`, `--demo-menu aiask --theme light`, `--preferences-ai`.
- A live bridge check (a local script, not in the repository): a window started with `--mcp-window --api 0 --api-file …`, and a real `openstation-app --mcp --api-file …` process forwarding a 2025 client's lines to it (`find`, then `view` returning a PNG of the 3D view).

## User goal

Ask an AI application (Claude Code, Claude Desktop, VS Code, Codex, Cursor …) to "align the program on the table, offset it 50 mm and give me the RAPID". The application must:
- understand the station;
- ask when something is unclear;
- show the change before it is made;
- change the station that is open, one undo step at a time.

## Scenario

1. **Switch on.** Preferences ▸ AI applications: tick *Let AI applications on this computer work in OpenStation*, and keep *Ask*. Click **Claude Code** under *Add OpenStation to* and copy the command it shows (`claude mcp add --transport stdio --scope user openstation -- "…openstation-app.exe" --mcp`). The **Microsoft Copilot** row offers GitHub Copilot (VS Code, CLI), Visual Studio, and Windows agents (`odr.exe mcp add` with OpenStation's manifest). Microsoft 365 Copilot and Copilot Studio are not offered: they reach only internet servers. Screenshot: `--demo-menu aisetup`.
2. **Connect.** The AI application starts `openstation-app --mcp`. Because the window has MCP on, the process forwards to the window: "working in the open window". The status bar shows *MCP on*, then *MCP: <client>*.
3. **Look.** The client calls:
   - `overview`: the robot; `Table — fixture, 800.0 × 600.0 × 720.0 mm … top face centre (1600.0, 0.0, 720.0)`; work objects, paths, targets.
   - `find text="the table"`: best is fixture Table.
   - `describe name=Table`: its faces and the frames `Table.top`, `Table.+x` ….
4. **A name it gets wrong.** `align paths=Path_10 to=tabel.top from=wobj_plate offset=50` becomes a question: "There is nothing named "tabel" in the station. Which did you mean?", with Table offered first.
   - A client that can ask shows it itself (2026: `input_required`; 2025: `elicitation/create`).
   - Otherwise the question card appears in the window.
5. **The change waits.** Once Table is picked, the change is tried on a copy. The window shows the **AI request** card:
   - "Claude Code wants to: `align …`";
   - "4 targets move by (150.0, 100.0, 40.0) mm: Target_10, …";
   - where they end up, drawn in the 3D view;
   - **Apply** / **Skip**, and a box to stop asking for this client until OpenStation closes.

   A headless OpenStation asks through the client instead. If the client cannot ask either, it returns a preview, and the client calls `apply id=p1` once the user agrees.
6. **Apply.** The targets move. The command shows in the Command line. Undo takes it back in one step.
7. **Check and show.** The client calls `program_check` ("builds"), `simulate` ("ran main: … s of robot time"), `reach_check`, `rapid_read` (the module), and `view` (a PNG of the 3D view, at most 1 024 px, compressed).
8. **Plan and Auto.**
   - Plan: the same call says "Plan mode: not applied … It would:" and nothing changes.
   - Auto: it applies at once.
   - `open`, `save`, `import`, `station_new` and the exports ask in every mode.
9. **A backup.** Open a backup (asked first), add a box (`shape`), then `align paths=Seam_1 to=Box.top orientation=false offset=50`. The routine's first target lands 50 mm above the box's top face centre, in one patch set and one build, and `simulate entry=Seam_1` runs.
10. **Without the window.** A headless `--mcp --headless` session's `view` returns a picture: the 3D view drawn offscreen by the window's renderer (the same size, 1 024 x 640 px, and within OpenStation's tolerances of the window's own picture of the same station and camera). The station's camera does not move. A computer with no graphics adapter answers "No graphics adapter for an offscreen picture on this computer; overview and describe still work."

## Expected

- **Tools.** Every engine command is a tool (`mcp.*` excepted, so a client cannot change its own permissions), plus `view`, in a fixed order. Each has a JSON Schema with a description per argument, an output schema and honest hints (read-only, destructive).
- **Both spec generations, on stdio and HTTP.**
  - 2025 clients `initialize` and get their version, or the newest 2025 one.
  - 2026-07-28 requests stand alone. A wrong version gets −32022; HTTP headers that disagree with the body get −32020 / 400.
- **Questions.** A missing value or a misspelt name becomes a question for the user, never a guess. Earlier answers come back signed. A cancelled question changes nothing.
- **Every change.** It is tried on a copy before anything changes, applied only as the mode allows, and is one undo step.
- **Not reachable.** A client cannot reach the station without the key (401), from another site's page (403), or while MCP is off (503). Any other HTTP request on the port is refused (404).

## Not covered (honest)

- A live session with Claude Code, Claude Desktop, VS Code, Codex or Cursor themselves [UNVERIFIED]. Claude Code needs the user's OK to add the server to its settings. The others are untried.
- *Write its settings* for Claude Desktop, VS Code and Codex: writing into the user's real files was not run (the JSON merge and the Codex section are unit-tested). Cursor's format could not be checked against its documentation, so it is shown, not written.
- Windows agents: `odr.exe` is not on this PC, so registration is untried [UNVERIFIED]. Visual Studio's `.mcp.json` entry follows Microsoft's example [UNVERIFIED in Visual Studio].
- `view` without a window on the CI systems: until a CI run there prints "picture", a system whose runner gives no graphics adapter answers the no-adapter sentence and the picture is [UNVERIFIED] there. The picture's egui overlays (the window's labels, gizmo, triad) are not in it: it is the 3D scene only.
- Questions to a 2025 client over HTTP are not carried (no server stream). The window asks, or the text fallback does.
- macOS/Linux [UNVERIFIED].
