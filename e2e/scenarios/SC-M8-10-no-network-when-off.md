# SC-M8-10 — With the assistant and MCP off, OpenStation opens no network connection

**Milestone:** M8, "Everywhere" ("With the assistant and MCP off, OpenStation opens no network connection (tested).")

**Automation:**
- `crates/openstation-app/tests/network_off.rs`: `a_full_session_with_the_assistant_and_mcp_off_opens_no_connection` (one test in a test binary of its own, so no other test can switch anything on).
  - In the test's process, through the engine with settings in memory: the session below, then a provider of every preset, each refused `ai.test` and `ai.ask` with the sentence; the network guard has recorded nothing at all, and `net.report` says "no network attempt in this session".
  - Past the commands, every kind of site called directly: the system's HTTP transport; a chat turn of every wire format (Anthropic, OpenAI Responses and Chat Completions, Gemini, Bedrock Converse), Claude on Amazon Bedrock with a Bedrock key and with AWS signatures, Claude and Gemini on Google Cloud (Google's sign-in), an OAuth sign-in being renewed, a token command, the Azure CLI and the AWS CLI; the local API's listener, MCP's listener and the sign-in listener. Each is refused by the guard and recorded in order with its purpose; nothing is allowed; nothing reaches the test's own listener. Requests are sent only to this computer (a test listener), so a broken guard could not reach anything outside, and credential programs are replaced by one that does not exist.
  - In a child process (the real program, `--script`, a temporary profile, keys in memory): the same session with 80 more `simulate` and `reach.check` pairs after its `reach.check` (so its run outlasts an endpoint listing many times over), `ai.test` as its last line. It ends with exit code 1 and `line 182: ai.test: The assistant is off (Preferences, AI, Use the assistant).`; its own `net.report` said "no network attempt in this session" with every switch off; the report it wrote at exit (`OPENSTATION_NET_REPORT`) is `{"attempts":[]}`.
  - On Windows, while the child runs: `netstat -ano` (TCP and UDP, IPv4 and IPv6, with process ids) read back to back; no row belongs to the child, at least one listing lies wholly within its run, and the test's own listener is found in a listing under the test's process id (the listing is read correctly). The number of listings, their spacing, the longest listing and how many times longer the run was are printed.
- `.github/workflows/ci.yml`, job `check`, the two "App smoke run" steps: the window's smoke run with `OPENSTATION_NET_REPORT` set, on Windows, Linux (under a virtual display) and macOS; the step fails when the report is missing, is not a report (it must begin with `{"attempts":[`) or lists an allowed attempt (spaces in the JSON allowed).
- The window with the endpoint listing (the integration step on the development PC): the launcher's smoke with `OPENSTATION_NET_REPORT` set while `netstat -ano` is read for the program's process id.

## User goal

Use OpenStation without it reaching the network: nothing leaves the computer unless the user switches the assistant, MCP or the local API on.

## Scenario

1. **Defaults.** A new installation: "Use the assistant", MCP for AI applications and the local API are off.
2. **Work.** Build a station with a robot and a table, two targets and a path; check the program, simulate it, check reach, measure between the targets and export the measurements; export the program package; save the station, open it again; open a controller backup, check it and export it.
3. **Providers.** Set up a provider (and any preset); list them; look at the spending.
4. **Ask.** Try `ai.test` (or `ai.ask`): it is refused with "The assistant is off (Preferences, AI, Use the assistant)."
5. **Look.** `net.report` lists every connection, listener and program start of the session.

## Expected

- `ai.test` and `ai.ask` are refused with the sentence above, before anything is sent.
- No TCP or UDP endpoint (IPv4 or IPv6) belongs to the process at any listing.
- The network report lists nothing: no attempt at all during the session.
- A provider request sent straight to the system transport, a sign-in, a credential program and a listener are each refused by the network guard, and the report lists them as refused, none allowed.
- The same in the window: its smoke run's report lists nothing allowed.

## Not covered (honest)

- Commands the session does not run, and the window's own code beyond its smoke run: the graphics driver, file dialogs, accessibility clients.
- Name lookups the system's own service makes (Windows' DNS Client); the session looks up no name, and every site that could is guarded.
- A connection shorter than the time between two listings: the guard's record catches those, the listing may not.
- macOS and Linux: no endpoint listing is built (the brief leaves `ss` and `lsof` out); the guard's record in the process, the report file and the refusals are the evidence there, run in CI. Until a system transport exists there (REL-c2) a provider request is not sent at all on those systems, so the transport's refusal is shown on Windows only.
- The browser opened for a sign-in and the mock sign-in server are not started here (ai-core's own refusal test covers them); the `--mcp` bridge runs only in a process an AI application starts, and the controller connection has its own refusal test (controller-comms, `net_denied.rs`); the application does not reach a controller yet.
