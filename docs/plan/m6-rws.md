# M6 Robot Web Services client, mock server, Real mode - brief

**Packages:** M6-a1a, M6-a1b, M6-b1, M6-a2, M6-a3, M6-b2, M6-a4, M6-c1a, M6-c1b, M6-c2, M6-c3, M6-c4 (completion-plan rows M6-a, M6-b, M6-c) - **Closes:** "E2E against the mock server: connect, upload a module, set PP to main, start, stream execution state, stop, disconnect." · "Failure injection (bad auth, timeout, rejected upload) produces the specified actionable errors." · "Live checklist document exists and every step is marked `[UNVERIFIED]` (until real hardware says otherwise)." - **Researched:** 2026-12-23

**Checked by a second pass 2026-12-23:** 50 facts confirmed, 7 corrected (13, 15, 21, 28, 39, 47, 52), 1 moved to unverified (the `_rws._sub` discovery query, now R16). 8 facts were added (58-65). The design was changed in five places: it now follows the M4 brief's `controller-api` trait and host (`docs/plan/m4-services.md`); Real-controller commands run off the window thread; Stop never waits behind a long operation; a real action can never be "applied" by an AI client without the user; and the controller store is in memory unless the window gives it a path. Sections marked "(second pass)" are new or rewritten.

**Reconciled with the plan 2026-12-23:** aligned with the decisions of record and the reconciled M4 brief (controller-api with its fallback, netguard's `Controller` purpose, private shared-primitive modules until `codec` is decided, `ai.secrets()`/`with_store` and the Redactor, command kinds, a mock that can be backed by any `RobotController` so the north-star flow over RWS asserts the same I/O trace and timing, upload of M7-a7's transfer package, OmniCore as the later package M6-a4, CI on three systems, public-repository wording) and re-cut into packages that each end compiling and tested.

Sources were read on 2026-12-23. RWS 6 means the *Application Manual - Robot Web Services* **3HAC050973-001 rev M**, released with RobotWare 6.16. Its HTML is at `https://developercenter.robotstudio.com/api/rwsApi/<page>.html`. RWS 2.0 (RobotWare 7 / OmniCore) means the OpenAPI files of **3HAC073675-001 rev L**, released with RobotWare 7.19.1. The Swagger UI is `https://developercenter.robotstudio.com/api/RWS`. The YAML files are at `https://developercenter.robotstudio.com/api/RWS/Swagger_Doc/<Name>.yaml`. Below, "RW6 page X" means `.../api/rwsApi/X.html`, and "RW7 file Y" means `.../Swagger_Doc/Y.yaml`.

## What exists

- `crates/controller-comms/src/lib.rs:1-40` is a compiling skeleton with no dependencies (`Cargo.toml:9`). Its contract (lines 10-21) says: verify endpoints, keep credentials in the OS keyring and out of logs, validate all network input, test against a mock, stay UI-agnostic. No RWS code exists.
- `crates/ai-core/src/http.rs:13-120` has `HttpRequest`, `HttpHead`, `HttpError` and a streaming `Transport` trait, plus `Url::parse` (lines 135-184) and `HttpRequest::redacted()` (lines 47-60).
- `crates/ai-core/src/winhttp.rs:51-270` is a WinHTTP transport.
  - It opens a **new session per request** (lines 68-91) and closes it at the end (lines 266-268), so there is no keep-alive and no cookie reuse.
  - It sets no `WINHTTP_OPTION_SECURITY_FLAGS`, so a self-signed controller certificate is refused.
  - Its timeouts are fixed at 30/30/60/300 s (line 97).
- `crates/ai-core/src/secrets.rs`:
  - `SecretStore` trait (lines 17-33) with `MemoryStore`, `NoStore` and Windows Credential Manager (lines 96-192).
  - Names are `OpenStation/ai/<id>` (line 38).
  - The app picks memory vs system in `crates/openstation-app/src/assistant.rs:577-593` (`AiSettings::secrets_for(memory)`).
- `crates/openstation-app/src/server.rs:157-317` shows the house pattern for a std `TcpListener` server: bind, set nonblocking, an accept-loop thread polling every 40 ms with a stop flag, one thread per client, and bounded line reads (`read_line`, line 320).
- The Controller tab drives only OpenStation's own virtual controller:
  - Ribbon: `ui/ribbon.rs:906-1041`.
  - Panel and state: `ui/controller.rs:1-381`. `VcState` (lines 40-62) holds motors / auto / speed_pct / pp / events. `vc_start` (lines 181-206) caps manual mode at 25 % ("OpenStation's stand-in").
  - The panel text says the real controller is M6 (lines 6-7).
  - These buttons do **not** go through engine commands today.
- Engine: `crates/openstation-app/src/api/commands.rs:34-1400` (`SPECS`). There is **no** `controller.*` command; the nearest is `simulate` (line 726). The Command line masks `key=`, `token=`, `secret=`, `password=` and `api_key=` (decisions.md, M8 stage 2).
- Agent rules (`crates/openstation-app/src/agent.rs`):
  - `hidden()` (lines 66-68) hides `mcp.*` and `ai.*` from AI clients.
  - `always_asks()` (lines 73-85) is a static name list (files).
  - The run path (lines 385-393): always-ask commands go to `file_command` and are never tried on a copy; non-editing commands run at once.
- `AppAutomation` (`hook.rs:31-45`) holds `state`, `last_sim`, `clip`, `templates` and `previews`. `AppState` is cloned by `AppState::scratch` for "tried on a copy" (decisions.md, M8 stage 1), so **a network link must never live in `AppState`**.
- Program text to send:
  - Station: `AppState::rapid: Option<workflow::RapidCode>` (`state.rs:110`; `RapidCode::text`, `workflow.rs:27-29`).
  - Backup: the cell's module texts.
  - `write_program_tar` (used by `export.program`, `commands.rs:1760-1765`) is the program-package writer (A38).
- Settings: `settings.rs:258-357` holds `name = value` lines in `settings.txt`, with `ai.json` beside it and in-memory for verification runs.
- E2E harness pattern: `crates/openstation-app/tests/api_engine.rs:21-39` (`api::run(&mut Ctx{app, settings: None}, &Call::parse(line))`).
- The execution-services trait does not exist yet (plan M4-c). `virtual-controller::exec::ExecOptions` (`exec.rs:56`) has a stop flag and progress.

Added by the second pass (each checked in the code):
- `ai-core::http::Transport` (`http.rs:108-120`) is `Send + Sync`, takes `&self` and streams the body into a sink, with no reply body type. It is not reused: `controller-comms` defines its own `Transport` (Approach).
- `AppAutomation` derives `Default` (`hook.rs:30`), and `AppAutomation::new` (`hook.rs:51-59`) lists every field. A new field needs a `Default` value that means "virtual, nothing connected".
- **Engine commands run on the window thread.** `ui/tasks.rs:136-195` (`run_call_maybe_background`) sends only `edits: true` commands to a background task, and only while a backup is open. A `controller.*` command with `edits: false` would run, and block, on the window thread. The AI runners execute `Next::Run` on whichever thread holds the `AppAutomation`: `mcpserve.rs:52`, `ui/aiwin.rs:208` and `assistant/session.rs:678`.
- **The agent layer has an `apply` path that counts a client's call as consent.** In `decide()` (`agent.rs:431-516`), when there is no window and the client cannot ask, the change is stored as a preview (`store_preview`, line 493). `apply` of that preview then runs at once (`agent.rs:396-401`: "the client's call is the user's consent (headless, Ask mode without questions)"). File commands (`file_command`, `agent.rs:518-530`) go through the same `decide(…, files = true)`. Tool annotations (`agent.rs:187-199`) set `readOnlyHint = !edits && !always_asks(name)` and `openWorldHint: false` for every tool.
- `program.sync` exists (`commands.rs:712`): it writes the station program into `AppState::rapid`. The E2E uses it to have program text to send.
- `AiSettings::secrets_for(true)` (`assistant.rs:583-593`) returns a **process-wide static** `MemoryStore`. Tests running in parallel share it. M8-3c3 (`docs/plan/m8-s6-everywhere.md` section 2) replaces this for tests with `AiSettings::with_store(folder, store)` and `keys_in_memory()`, and callers switch to `ai.secrets()` (D16); M6 uses that API.
- `ai-core/Cargo.toml:19` enables `windows-sys` 0.61 features `Win32_Foundation`, `Win32_Networking_WinHttp` and `Win32_Security_Credentials`. In the local registry, `windows-sys-0.61.2` has `CertFreeCertificateContext` and `CERT_CONTEXT` under feature `Win32_Security_Cryptography`. It also defines `SECURITY_FLAG_IGNORE_UNKNOWN_CA` (256), `WINHTTP_OPTION_SECURITY_FLAGS` (31), `WINHTTP_OPTION_SERVER_CERT_CONTEXT` (78) and `WINHTTP_DISABLE_COOKIES` (1).
- **The M4 brief fixes the trait, the host and the command names that M6 must use** (`docs/plan/m4-services.md`, as reconciled 2026-12-23):
  - Decision D1 (pending the user's OK): a new zero-dependency crate `controller-api` (package M4-c1) holds `RobotController`, `Capabilities`, `ControllerState`, `ControllerEvent`, `SignalState` and `ControllerError`. "`virtual-controller` implements the trait in `controller.rs`; `controller-comms` implements it as `RwsController`". The trait has `signals()` (current values) and `Capabilities::read_signals` (added for D21). Fallback if the user declines: the same items in `virtual_controller::services`, and the RWS adapter in the app (see "Fallback without `controller-api`" below).
  - The app gets one `ControllerHost` (package M4-c5) with a cloneable `ControllerHandle`; `pub enum Hosted { Virtual(VirtualController) }` carries the comment "M6-c1 adds Real(..)". `HostCmd::Call` runs a closure on `&mut dyn RobotController`; `HostCmd::Virtual` runs VC-only calls and is refused with `Unsupported` on anything else. `AppAutomation` gains `controller: Option<ControllerHandle>`; a trial copy gets `None`, and every `controller.*` command on a copy is refused with "controller commands do not run on a trial copy".
  - Commands (M4-c5's table, with a D15 kind each): `controller.load entry=` (Controller), `controller.restart`, `controller.start step= cycle=`, `controller.stop mode=stop|instr|cycle|qstop`, `controller.pp to= module= line= column=`, `controller.speed pct=`, `controller.motors on=`, `controller.opmode`, `controller.pace` (all Controller); `controller.state`, `controller.watch`, `controller.execlog`, `controller.wait` (Read); `controller.execlog.export path=` (File). `controller.mode` and `controller.log` are left to M6 (D28). M4's notes: "M6 adds 'always ask on a real controller' for kind Controller on top (derived from the kind, D15)", and "`controller.load` ... M6-c2 adds `package=` for the transfer layout M7-a7 writes (U8)".
  - The window rework of the Controller tab is M4-c6; M6-c1b adds the Real parts to it.
  - This brief follows those names and that host. It does not invent a second holder.
- `controller-comms/src/lib.rs:5-6` says it is "The only crate in the workspace that talks to a network". That is already untrue (ai-core). Update the sentence when the crate gets code.

Added at reconciliation (2026-12-23):
- CI exists: `.github/workflows/ci.yml` runs `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --locked` and `cargo test --workspace --locked` on `ubuntu-latest`, `windows-latest` and `macos-latest`, plus an app smoke run on each (N1, N3).
- Planned by other briefs and used here: the network guard `netguard` with `Purpose::Controller` (M8-3c1, `docs/plan/m8-s6-everywhere.md` section 1, D6); the Redactor and `with_store` (M8-3c3, D16); `program::station_source` and `program::run_station` (M4-d1, `docs/plan/northstar.md`, D20); the transfer package with `TRANSFER.txt` and `backup::package::transfer_list` (M7-a7, `docs/plan/m7-backup.md` Approach F, U8) and the `export.package` command (M7-a5); the rename of `ai-core/tests/winhttp_local.rs` to `tests/http_local.rs` (REL-c2, `docs/plan/xplat.md`, F16).

## What is missing

- The whole RWS client: HTTP/1.1, digest, cookies, the XHTML reader, typed operations, mastership, RMMP, subscriptions over WebSocket, polling, a worker thread, error types carrying the controller's text.
- RWS 2.0 (OmniCore): the path and header dialect, Basic over HTTPS, certificate handling, a reusable WinHTTP session.
- A mock RWS server in `controller-comms`, usable from its own tests and the app's E2E: digest, state machine, fixtures, failure injection; and a mode in which any `RobotController` (the virtual controller in the app's tests) stands behind it (D21).
- `RwsController`, implementing M4-c's `controller_api::RobotController` inside `controller-comms`, with capability flags for what a real controller lacks; `Hosted::Real` in M4's host.
- One choke point for every socket in `controller-comms`, so that netguard (D6) can guard all of them.
- Engine commands `controller.*`; the agent rules for them; Real / Virtual mode with indicator, confirmation and per-controller reduced speed; credentials in the OS store; the connect and upload dialogs; streamed state in the Controller tab; upload of a transfer package (U8).
- `docs/LIVE_CONTROLLER_CHECKLIST.md`; scenarios SC-M6-01..03; the decisions.md reference log and assumptions; ADR for the ai-core change.

## Facts

RWS 6 (3HAC050973-001 rev M) - general:
1. Format switch and verbs. Index page `https://developercenter.robotstudio.com/api/rwsApi`: "json=1 Returns JSON representation. The default is always XML". Verbs: "GET: Retrieve a resource / PUT: Create or update a resource / POST: Update a resource / DELETE: Delete a resource".
2. Content types. Index: "application/xhtml+xml For XML representation · application/json For JSON representation · application/x-www-form-urlencoded For "form data"".
3. Authentication. Index:
   - "All clients using Robot Web Services must logon with a user name and password. User names and passwords are defined in the robot controller User Authorization System (UAS). The Robot Web Services uses digest as the default authentication method".
   - "the HTTP server on the robot controller responds with a HTTP error "Unauthorized (401)". The requester must then send its credentials … the server also sends a cookie (ABBCX)".
4. Session cookies and limits. Index, Session:
   - "A session is maintained using cookies (-http-session- and ABBCX)."
   - "A single session can accommodate a maximum of three connections, that is two HTTP connections and one Websocket connection."
   - "If the total number of session exceeds 70, then creating a new session will return "Service Unavailable" (503). Also, a total of 5 sessions or 15 connections are allowed per IP address."
   - "A client can initiate an explicit logout by invoking a HTTP GET request to /logout URL."
5. A missing cookie gives 503. Index, Cookie Management: "Failing to send the cookie in the subsequent request will result in "Service Unavailable" (503) error being returned by the controller."
6. Timeouts and rates. Index, System Level Specification:
   - "RequestTimeout is 25 minutes."
   - "InactivityTimeout is 5 minutes. If there is a gap of 5 minutes in between two consecutive requests, then client session will be removed."
   - "it is recommended to make API request at an interval of 50ms or maximum 20 requests per second."
   - "RWS supports less then 100KB data as input parameter, except file operation. Maximum 800MB of file can be uploaded".
7. Keep-alive. Index: "Detecting if a HTTP connection is alive requires the client to request a resource in frequent intervals (recommended 30 seconds)… if a client has created a subscription and if an HTTP connection time out occurs then the client is automatically logged out".
8. Error body. Index, Error handling:
   - "a request of a non-existing IO-signal will return the HTTP error 400 (Bad Request)". The body is `<div class="status"><span class="code">-1073445879</span><span class="msg">rws_resource_iosystem.cpp[645] ERROR: …</span></div>`.
   - "The service /rw/retcode returns a list of all the defined internal error codes … /rw/retcode?code={error-code}".
9. XHTML shape. Index, Representation: `<div class="status"><span class="code">` is "The Robot controller error code"; `<div class="state">` is "the start of the resource state"; list items carry `<a href rel>` links and `<span class="nn">` properties. Paging: "If a list returns a link with a rel=next attribute, then there are more items to retrieve". JSON follows HAL with `_embedded._state` (index example). "Currently form-data and subscription events are not supported in json format."
10. Encoding. Index: "there is no support for other characters on the controller outside the ISO Latin1 character encoding. A character which cannot be encoded from UTF-8 to Latin1 will be set to '?'."
11. Port. Index, Virtual Controller: "The VC (and RC) default socket port is 80, but can be changed to any number."
12. No IPv6. Index, Discovery notes: "RobotWare doesn't support IPv6. If the hostname of the VC or RC resolves to an IPv6 address, a 400 status code is reported with "IPv6 Address not supported"".
13. Discovery. Index: "Robot Web Services uses Bonjour for discovery". The example command is `dns-sd -B _http._tcp,rws`. Its output lists "local. _http._tcp. RobotWebServices_ABB_Testrack" (an RC) and "RobotWebServices_Sys_1035" (a VC). They resolve as "can be reached at ABB_Testrack.local.:80", and in a second example a VC "can be reached at IN-L-…local.:8888", so the port is not always 80. *(Second pass: corrected.)* The manual never spells out the DNS name for the `,rws` subtype. RFC 6763 (https://www.rfc-editor.org/rfc/rfc6763.txt, line 1243) says "Subtype strings are not required to begin with an underscore". So the label could be `rws._sub` or `_rws._sub`: see R16. The instances do appear under plain `_http._tcp.`, which is what the design browses. mDNS uses group 224.0.0.251, UDP port 5353 (RFC 6762; not re-opened by the second pass, so treat it as a lead to check when M6-c4 is built).
14. Subscriptions. Index, Subscriptions:
   - "A single client can create a maximum of two subscriptions (groups)."
   - "For high priority subscription, the limit is 64 resources."
   - Request body: "resources=1&1=/rw/iosystem/signals/Virtual1/Board1/do1;state&1-p=1".
   - "Response to this HTTP request is a list of initial events … along with the location header. The value of the location header is the Websocket address."
   - "The client must send the http-session and the ABBCX cookie as headers, while creating the Websocket connection … the Websocket subprotocol should be configured as robapi2_subscription."
   - Priorities: "2 means "High", priority 1 means "Medium", and priority 0 means "Low"… "High" priority subscription is applicable only for persistent RAPID variables and IO signals." "Medium … maximum delay of 200ms … Low … 5 seconds".
   - Unsubscribe: "HTTP DELETE method is used for unsubscribing and HTTP PUT method is used to update the resources."
15. WebSocket liveness. Index: the WebSocket connection "supports a custom ping/pong protocol". The client must "send a "ping" message on the Websocket connection in frequent intervals (recommended every 30 seconds)", and "The server always responds with a "pong" message". A broken connection shows when the client "fails to send the "ping" message or doesn't receive a "pong" message from the server within 1 second." *(Second pass: the word "custom" and "message" (not "frame") were missing.)* Whether these are RFC 6455 control frames or text messages is not stated (R6). The index also says: "if a client has created a subscription and if an HTTP connection time out occurs then the client is automatically logged out and all subscription related information is removed."
16. Sample default credentials. Every sample call uses `curl --digest -u "Default User":robotics`. The RW6 example `RWPanelSubscriber.py` (page `_r_w_panel_subscriber_8py-example`) has `default='Default User'` "Defaults to default user name" and `default='robotics'` "Defaults to default password". It reads cookies as `resp.cookies['-http-session-']` and `resp.cookies['ABBCX']`, sends them as one `Cookie` header on the WebSocket, and takes `resp.headers['Location']` when `resp.status_code == 201`.
17. Status code table. RW6 page `http_status_codes` lists 200, 201, 202, 204, 301, 304, 400, 401, 403, 404, 405, 410, 415, 500, 501, 503. "POST | Correct | Correct | Correct | Wrong | Bad Request" means a wrong data parameter gives 400.

RWS 6 - operations (each quote from the named page):

18. Controller identity. `ctrl_identity_get_page`: `GET /ctrl/identity` returns `li.ctrl-identity-info` with `ctrl-name`, `ctrl-id` ("available only for RC"), `ctrl-type` ("whether controller is virtual controller or Real Controller", example value "Real Controller"), `ctrl-mac` and `ctrl-level`. "Supported in bootserver mode".
19. RobotWare version. `rwsystem_get_system`: `GET /rw/system` returns `li.sys-system-li` with `rwversion` (example "6.05.0047"), `rwversionname`, `name` and `sysid` (GUID, "valid for both RC and VC"), plus `sys-option-li/option` entries. "major … minor … build … valid only for RC, not VC".
20. Controller state (motors). `panel_ctrlstate_get_page`: `GET /rw/panel/ctrlstate` returns `li.pnl-ctrlstate/span.ctrlstate` "{init | motoron | motoroff | guardstop | emergencystop | emergencystopreset | sysfail}". Set (`panel_ctrlstate_set_page`): `POST /rw/panel/ctrlstate?action=setctrlstate` with "ctrl-state = The controller state {motoron | motoroff} Required"; 204.
21. Operating mode. `panel_opmode_get_page`: `GET /rw/panel/opmode` returns `span.opmode` "{INIT | AUTO_CH | MANF_CH | MANR | MANF | AUTO | UNDEF}" ("MANR : State manual mode & reduced speed … AUTO : State automatic mode"). *(Second pass: corrected.)* The RW6 page documents only the GET. Its example carries one `<a href="?action=show" rel="action"/>` link and no set operation. RW7's `Panel_Service` adds `/rw/panel/opmode/acknowledge`, `/lock`, `/unlock` and `/lock-state`, which OpenStation does not use.
22. Speed ratio. `panel_speedratio_get_page`: `GET /rw/panel/speedratio` returns `span.speedratio` "{0-100}". `panel_speedratio_set_page`: `POST /rw/panel/speedratio?action=setspeedratio` with "speed-ratio = The speed ratio value between 0 and 100"; 204; errors 400/415/403; "Only supported in auto mode."
23. Execution state. `rapid_execution_get_page`: `GET /rw/rapid/execution` returns `li.rap-execution` with "ctrlexecstate Rapid execution state {running | stopped}" and "cycle … { forever | asis | once | oncedone }".
24. Start. `rapid_execution_start_page`: `POST /rw/rapid/execution?action=start`, data "regain={continue | regain | clear} … execmode={continue | stepin | …} … cycle={forever | asis | once} … condition={none | callchain} … stopatbp={disabled | enabled} … alltaskbytsp={true | false}", all Required; "NO_CONTENT(204)". The page names no mastership or mode requirement.
25. Stop. `rapid_execution_stop_page`: `POST /rw/rapid/execution?action=stop`, "stopmode={cycle | instr | stop | qstop} (default: stop)", "usetsp={normal | alltsk} (default: normal)"; 204.
26. Program pointer to main. `rapid_execution_resetpp_page`: `POST /rw/rapid/execution?action=resetpp`, "Data Params None", 204. No mastership note.
27. Tasks. `rapid_tasks_get_page`: `GET /rw/rapid/tasks` returns `li.rap-task-li` with `name`, `type`, `taskstate`, `excstate` ("ready,stopped,started or uninitialized"), `active` and `motiontask`.
28. Program and motion pointers. `rapid_task_pcp_get_page`: `GET /rw/rapid/tasks/{task}/pcp` returns two `li.pcp-info` items. *(Second pass: corrected.)* The item titled "progpointer" has `beginposition` "9,8", `endposition` "9,20", `modulemame` (sic), `routinename`, `changecount` "-1" and `executiontype` "normal". The item titled "motionpointer" has `beginposition` "9,8", **`begposition`** "9,20" (in place of `endposition`), `modulemame`, `routinename` and `executiontype` "-1". The decoder takes the end from `endposition` or `begposition`, and the module from `modulemame` or `modulename`. PP to a routine (`rapid_task_pcp_set_to_routine`): `POST /rw/rapid/tasks/{task}/pcp?action=set-pp-routine` with "module= … Required routine= … Required userlevel= {true | false}"; "Controller needs to be in auto mode."
29. Modules of a task. `rapid_modules_get_page`: `GET /rw/rapid/modules?task={task}` returns `li.rap-module-info-li` with `name` and "type Module type {ProgMod | SysMod}".
30. Load a module. `rapid_task_loadmod_page`: `POST /rw/rapid/tasks/{task}?action=loadmod`, "modulepath = {module_path} Required replace = {true | false} Optional Default value is false"; 204; sample `-d "modulepath=$HOME/mymod.mod"`; "Rapid Mastership Required".
31. Unload. `rapid_task_unloadmod_page`: `POST /rw/rapid/tasks/{task}?action=unloadmod`, "module={modulename}"; 204; errors 400/404; "Rapid Mastership Required".
32. File upload. `fs_file_upload_page`:
   - `PUT /fileservice/{device|environment_variable|directory}/{file}`, "Data Params The file content".
   - Success "HTTP_OK(200), CREATED(201)"; errors "UNAUTHORIZED(401), NOT_FOUND(404), FORBIDDEN(403), BAD_REQUEST(400)".
   - Sample: `curl … -d -X PUT "http://localhost/fileservice/$home/test.txt"`.
   - "If the file exists, the file is overwritten". "Maximum supported file size is less than 800MB."
   - Delete (`fs_file_delete_page`): `DELETE` on the same path; 204.
33. Mastership. `msh_request_page` / `msh_release_page`: `POST /rw/mastership?action=request|release` ("Request mastership on all domains i.e. CFG, Motion and RAPID"); 204; errors 400/404/403. "In manual mode, mastership can be gained after getting RMMP." Per domain (`msh_domain_request_page`): `POST /rw/mastership/{domain}?action=request`. Domains (`msh_resources_page`): "cfg … motion … rapid".
34. RMMP (remote mastership in manual mode):
   - Request (`user_rmmp_grant_request_page`): `POST /users/rmmp` with "privilege={modify|exec} Required", "ACCEPTED(202)".
   - Poll (`user_rmmp_poll_page`): `GET /users/rmmp/poll`, "After 10 seconds, if this resource is not called then the request made for RMMP will be automatically removed … if a local user has not granted or denied". An example body has `span.code -1073445870` and `span.status NO SUCH REQUEST`.
   - State (`user_rmmp_resource_page`): `GET /users/rmmp` gives "privilege {none|pending modify|modify|exec}" and `rmmpheldbyme`.
   - Cancel (`user_rmmp_cance_page`): `POST /users/rmmp?action=cancel`, 204.
35. Register a user. `users_registration_page`: `POST /users` with "username= … application= … location= … ulocale= local or remote user", all Required; 201. "Given username, application and location are used only as free-text information." "User can be registered as local client (ulocale=local) only if the request comes from service port or the TPU port."
36. I/O read. `ios_signal_get_page`: `GET /rw/iosystem/signals/{network}/{unit}/{signal}` returns `li.ios-signal` with `name`, "type Signal type {DO | DI | AO | AI | GI | GO}", `lvalue`, "lstate Signals state {simulated | not simulated}", `pvalue` and `quality`. "…/{signal};state will return only the IO signal value." List: `GET /rw/iosystem/signals` pages with `start`/`limit` (index example).
37. I/O write. `ios_signal_value_page`: `POST /rw/iosystem/signals/{network}/{device}/{signal}?action=set`, "lvalue : logical signal value Required", optional `mode` "{value | invert | pulse | toggle | delay}"; 204. The page also lists `Delay`, `Pulses`, `ActivePulse`, `PassivePulse` and `userlog` ("{true | false}", default false). Its sample is `-d "lvalue=1" -X POST "http://localhost/rw/iosystem/signals/Local/DRV_1/DRV1K1?action=set"`. The page names no mastership requirement. OpenStation sends only `lvalue`.
38. Event log. `elog_domain_get_page`: `GET /rw/elog/{domain-number}` with `lang=`, `resource={count|info|title}`, `order={lifo|fifo}` and `elogseqnum=`. It returns `li.elog-message-li` (title "/rw/elog/0/5") with `msgtype` ("1 State change … 2 Warning … 3 Error"), `code`, `src-name`, `tstamp`, `argc` and `arg1..` (`title`, `desc`, `causes`, `actions` "only when lang parameter is provided"). The example spells the type both `msgtype` and `msg-type`.
39. Subscription responses and events:
   - `rapid_execution_subscribe_page`: `POST /subscription`, "CREATED(201)". The body has `<a href="ws://localhost/poll/4" rel="self"/>`, `<a href="subscription/4" rel="group"/>` and `li.rap-ctrlexecstate-ev` with `ctrlexecstate`. For `/rw/rapid/execution;ctrlexecstate`: "only low priority subscription(-p=0) and medium priority subscription(-p=1) are allowed".
   - Program pointer (`rapid_pcp_subscribe_page`): resource `/rw/rapid/tasks/<taskname>/pcp;programpointerchange`, only `-p=0` or `-p=1`. The sample event is `li.rap-pp-ev` (title "pp") with `module-name`, `routine-name`, `BegPosLine`, `BegPosCol`, `EndPosLine` and `EndPosCol`. *(Second pass: correction.)* The same page's Resources section names the event class **`rap-pcp-ev`**, so the decoder accepts both class names. "On subscription an empty initial event will be generated followed by the current value."
   - Event over the WebSocket (index, the only sample): `<li class="ios-signalstate-ev"> < a href="/rw/iosystem/signals/Virtual/Board1/do1;state" rel="self"> <span class="lvalue">0</span> <span class="lstate">simulated></span> </li>`, which is malformed as printed. The RW7 speed-ratio event sample (`Panel_Service`) is a full XHTML document: `<a href="https://localhost/subscription/1" name="poll">`, `li.pnl-speedratio-ev` with `span.speedratio`. The reader accepts both a bare `li` fragment and a whole document.
   - Panel events (RWPanelSubscriber.py): classes `pnl-ctrlstate-ev`, `pnl-opmode-ev` and `pnl-speedratio-ev`, from resources `/rw/panel/speedratio`, `/rw/panel/ctrlstate` and `/rw/panel/opmode`.
   - Unsubscribe (`subsrv_group_unsub_page`): `DELETE /subscription/{group-id}`, "HTTP_OK (200)". The page's URL line misspells it "/subscripion/{group-id}", but both samples use `/subscription/1`. A single resource is removed with `DELETE /subscription/1/rw/iosystem/signals/Virtual1/Board1/di1;state`.
40. Logout. `root_resource_logout_page`: `GET /logout`, "Logs out the user and removes the associated session by clearing the cookie", 204.
41. Robot joints and base frame:
   - `ms_mechunit_jointtarget_page`: `GET /rw/motionsystem/mechunits/{mechunit}/jointtarget` gives `li.ms-jointtarget` with `rax_1..rax_6` and `eax_a..eax_f`.
   - `ms_mechunit_baseframe_page`: `GET /rw/motionsystem/mechunits/{mechunit}/baseframe` gives `li.ms-mechunit-baseframe` with `x y z q1 q2 q3 q4`. This bears on A32.
42. Return codes (RW6 page `common_return_codes`; name, code, description):
   - `SYS_CTRL_E_INVALIDARG` -1073445879 "An argument specified by the client is not valid for this type of operation."
   - `SYS_CTRL_E_MASTER_REJECT` -1073445859 "The user does not have required mastership for the operation."
   - `SYS_CTRL_E_RESOURCE_HELD` -1073445862 "Requested resource is held by someone else."
   - `SYS_CTRL_E_RESOURCE_NOT_HELD` -1073445880 "The resource is not held by caller."
   - `SYS_CTRL_E_MODE_REJECT` -1073445860 "The operation is not allowed in current operation mode. For example, a remote user may not be allowed to perform the operation in manual mode."
   - `SYS_CTRL_E_EXEC_STATE` -1073442809 "Operation is illegal in current execution state."
   - `SYS_CTRL_E_RAPID_SYNTAX_ERROR` -1073442803 "Operation not allowed due to syntax error(s)."
   - `SYS_CTRL_E_NO_SUCH_REQUEST` -1073445870 "No request active for the given user."
   - `SYS_CTRL_E_NOT_MANUAL_MODE` -1073435895 "Operation is only valid in manual mode."
   - `SYS_CTRL_S_OK` 294912 "Success."
   - Added by the second pass, same page: `SYS_CTRL_S_RAPID_SYNTAX_ERROR` 299008 "Operation completed but with syntax error(s)." (a *success* code, see R17); `SYS_CTRL_E_DENIED` -1073445863 "The request was denied."; `SYS_CTRL_S_PENDING` 294914 "The operation is pending."; `SYS_CTRL_S_GRANTED` 294915 "The operation is granted."; `SYS_CTRL_E_TIMEOUT` -1073445869 "Operation/request timed out on controller."; `SYS_CTRL_E_MAX_LIMIT_REACHED` -1073445871 "The max number of the requested resource has been reached."
43. Manual revision coverage. RW6 page `http_overview_of_this_manual`: "H Released with RobotWare 6.08 · L Released with RobotWare 6.15 · M Released with RobotWare 6.16". No revision is listed for 6.10.

RWS 2.0 (OmniCore, 3HAC073675-001 rev L):

44. HTTPS and self-signed certificates. RW7 file `Introduction`: "Robot Web Services exposes RESTful APIs that leverage the HTTPS protocol". "In case server is configured with self signed certificate, the -k option can be used to disable certificate verification." Servers: "https://127.0.0.1 Localhost VC", "https://192.168.125.1 RC MGMT connection".
45. Versioned media types. Introduction:
   - "For PUT and POST HTTP methods, "Content-Type" HTTP header is also used to specify RWS API version. For all other HTTP methods, "Accept" HTTP header is used".
   - Types: "application/x-www-form-urlencoded;v=2.0", "application/xhtml+xml;v=2.0", "application/hal+json;v=2.0".
   - "In case of wrong or missing Accept header, NOT_ACCEPTABLE(406) is returned. In case of wrong or missing Content-Type header, UNSUPPORTED_MEDIA(415)".
46. Authentication and sessions. Introduction:
   - "Robot Web Services uses **Basic** as the authentication method. After successful authentication, the server also sends cookie (http-session and ABBCX)". "Failing to send the cookie in the subsequent request will result in "Unauthorized" (401)".
   - "A single session can have 10 secure Websocket connections." "a total of 5 sessions are allowed per ip."
   - WebSocket subprotocol: "Sec-WebSocket-Protocol" header: "rws_subscription".
   - Upload: "Maximum 2GB of file can be uploaded".
   - A nonexistent signal now gives "HTTP error 404, NOT_FOUND".
47. Paths become actions-as-paths. RW7 files `RAPID_Service`, `Panel_Service`, `Mastership_Service`, `User_Service`, `Subscription_Service` and `Root_Resource` list the paths below. *(Second pass: corrected.)* `/logout` is in `Root_Resource.yaml`, not in the four files first named. `/rw/mastership/request` and `/rw/mastership/release` act on all domains, and `/rw/mastership/{domain}/request|release` act on one. The RW7 user registration path is `/users/register`, which M6 does not use.
   - `/rw/rapid/execution/start`, `/rw/rapid/execution/stop`, `/rw/rapid/execution/resetpp`;
   - `/rw/rapid/tasks/{task}/loadmod`, `/rw/rapid/tasks/{task}/unloadmod`, `/rw/rapid/tasks/{task}/modules`, `/rw/rapid/tasks/{task}/pcp`, `/rw/rapid/tasks/{task}/pcp/routine`;
   - `/rw/panel/ctrl-state`, `/rw/panel/speedratio`, `/rw/panel/opmode`;
   - `/rw/mastership/request`, `/rw/mastership/{domain}/request`, `/rw/mastership/{domain}/release`;
   - `/users/rmmp`, `/users/rmmp/poll`, `/users/rmmp/cancel`; `/logout`; `/subscription`.
48. RW7 mastership:
   - `RAPID_Service`, start: "This API requires mastership on "edit" domain. In case of explicit mastership, client needs to take the mastership only on "edit" domain before running this API." There is a query parameter `mastership` "{implicit | explicit} by default mastership is explicit", and "The v=2.1 is supported from RW version 7.2. The API with v=2.1 supports mastership as URL parameter." *(Second pass: added, `RAPID_Service.yaml` line 392.)* "If the client explicitly holds mastership on "motion" domain then the API won't execute successfully." So RW7 Start must never be sent while OpenStation holds `motion` mastership. Start's `regain` also accepts `continueconsume` on RW7.
   - resetpp, loadmod and unloadmod: "Mastership is required."
   - pcp/routine: "Controller needs to be in auto mode. Mastership is required."
   - `Mastership_Service`: "Currently, EDIT and MOTION resources are supported in mastership." "In manual mode, mastership can be gained after getting RMMP."
49. RW7 panel. `Panel_Service`:
   - Speed ratio set: "Mastership is required." "Only supported in auto mode".
   - Controller state set: `-d "ctrl-state=motoroff" -X POST "https://localhost/rw/panel/ctrl-state"`, "Should be logged in as local client in manual mode for few state changes".
   - The ctrl-state example returns `li.pnl-ctrlstate title="ctrl-state"`.
50. RW7 upload. `File_Service`: `curl -u "Default User":robotics -H "Content-Type: text/plain;v=2.0" -d -X PUT "https://localhost/fileservice/$home/test.txt"`.
51. RW7 execution subscription. `Subscription_Service`: "Subscribe RAPID Execution - /rw/rapid/execution;ctrlexecstate".

Protocol standards:

52. Digest response. RFC 7616 §3.4.1 (https://www.rfc-editor.org/rfc/rfc7616.txt, lines 576-583): "response = <"> < KD ( H(A1), unq(nonce) ":" nc ":" unq(cnonce) ":" unq(qop) ":" H(A2) ) <">"; "A1 = unq(username) ":" unq(realm) ":" passwd"; "A2 = Method ":" request-uri". Test vector §3.9.1 (lines 995-1004): user "Mufasa", password "Circle of Life", realm "http-auth@example.org", uri "/dir/index.html", nonce "7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v", nc 00000001, cnonce "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ", qop=auth, MD5 give `response="8ca523f5e9506fed4657c9700eebdbec"`. Without qop, RFC 2617 (lines 693-697): "If the "qop" directive is not present … KD ( H(A1), unq(nonce-value) ":" H(A2) )". *(Second pass: re-computed with Python's hashlib, and an addition.)* The same example (lines 977-989) has the server send **two** `WWW-Authenticate: Digest` headers, one with `algorithm=SHA-256` and one with `algorithm=MD5`, each with `qop="auth, auth-int"` (a quoted list) and an `opaque` that the client echoes. With SHA-256 the answer is `response="753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1"` (lines 1019-1029, also re-computed). The `stale` directive (line 363 on): "If stale is true, the client may wish to simply retry the request with a new encrypted response, without reprompting the user".
53. MD5 vectors. RFC 1321 A.5 (lines 1139-1141): `MD5 ("") = d41d8cd98f00b204e9800998ecf8427e`, `MD5 ("abc") = 900150983cd24fb0d6963f7d28e17f72`.
54. SHA-1 vector. RFC 3174 (lines 1005, 1032): TEST1 "abc" gives "A9 99 3E 36 47 06 81 6A BA 3E 25 71 78 50 C2 6C 9C D0 D8 9D".
55. WebSocket handshake. RFC 6455 §1.3 (lines 383-407): concatenate the key with "258EAFA5-E914-47DA-95CA-C5AB0DC85B11", SHA-1, then base64. Key "dGhlIHNhbXBsZSBub25jZQ==" gives "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=". Masking (lines 1492, 1498): "a client MUST mask all frames that it sends to the server"; "A server MUST NOT mask any frames that it sends to the client".
56. Chunked bodies. RFC 9112 §7.1 (lines 1054-1062): "chunked-body = *chunk last-chunk trailer-section CRLF", "chunk-size = 1*HEXDIG", "last-chunk = 1*("0") [ chunk-ext ] CRLF".
57. WinHTTP certificate options. https://learn.microsoft.com/en-us/windows/win32/winhttp/option-flags:
   - "SECURITY_FLAG_IGNORE_UNKNOWN_CA | Allows an invalid certificate authority."
   - "SECURITY_FLAG_IGNORE_CERT_CN_INVALID | Allows an invalid common name in a certificate".
   - "WINHTTP_OPTION_SERVER_CERT_CONTEXT … obtain a duplicated pointer to the CERT CONTEXT for a server certificate received during a negotiated SSL connection. The client must call CertFreeCertificateContext".
   - "WINHTTP_DISABLE_COOKIES | Automatic addition of cookie headers to requests is disabled."
   - "WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET … Instructs the stack to start a WebSocket handshake process with WinHttpSendRequest."
   - The security flags are set through `WINHTTP_OPTION_SECURITY_FLAGS`: "Sets or retrieves an unsigned long integer value that contains the security flags for a handle." `WINHTTP_DISABLE_COOKIES` is a value of `WINHTTP_OPTION_DISABLE_FEATURE`.

Added by the second pass:

58. Mastership domain names are lowercase in paths. `msh_resources_page`: `GET /rw/mastership` lists `li.msh-resource-li` titled "cfg", "motion" and "rapid" with `<a href="cfg" rel="self">` etc. The per-domain samples are `POST /rw/mastership/cfg?action=request` (`msh_domain_request_page`) and `…/cfg?action=release` (`msh_domain_release_page`); 204. The all-domain release is `POST /rw/mastership?action=release` (`msh_release_page`).
59. RW7 mastership in modes. `Mastership_Service.yaml` line 13: "Mashtership is allowed in auto mode, to know about requesting the Mastership in manual mode please refer to Operations on RMMP under User Service." RW7 speed ratio set (`Panel_Service.yaml` line 814): "Mastership is required." It takes the `mastership` query parameter "{implicit | explicit}" but names no domain.
60. curl's default content type. Index: "The cUrl uses the content-type www-form-urlencoded as default for POST and PUT." So the documented `curl -d … -X PUT` upload samples would have sent `application/x-www-form-urlencoded`, if they had been well formed (R5).
61. Form values in the samples are not percent-encoded. Subscribe: `-d "resources=1&1=/rw/rapid/execution;ctrlexecstate&1-p=0"`; loadmod: `-d "modulepath=$HOME/mymod.mod"`; set PP: `-d "module=modulename&routine=routinename&userlevel=true"`. `/`, `;` and `$` are sent literally (curl `-d` does not encode). In the URLs, `$home` is literal too (`"http://localhost/fileservice/$home/test.txt"`).
62. RMMP state. `user_rmmp_resource_page`: `GET /users/rmmp` gives `privilege` "{none|pending modify|modify|exec}" and `rmmpheldbyme` "whether the rmmp request and the current request are mady by same user" (sic). `user_rmmp_poll_page`'s only example is `li.user-rmmp-poll` with `span.code` -1073445870 and `span.status` "NO SUCH REQUEST". No granted or denied status value of the poll is documented.
63. Paging and unknown elements. Index: the link "signals?start=200&amp;limit=200" with rel="next" is "Shall be used when retrieving next 200 items", and a Guidelines bullet says "Skip elements you don't understand". Responses are XHTML in the namespace `http://www.w3.org/1999/xhtml` (`RWPanelSubscriber.py` line 12: `namespace = '{http://www.w3.org/1999/xhtml}'`).
64. Tasks. `rapid_tasks_get_page`: `taskstate` is "empty, initiated, linked, loaded" and `excstate` is "ready, stopped, started, uninitialized". `active`, `motiontask` and `type` are not enumerated; the example values are `On`, `TRUE` and `norm`.
65. A session's resources end with it. Index, Session: when "a session is broken or a client performs logout, any resources such as subscriptions, mastership etc. is released."

## Assumptions / unverified

Number them A41+ at implementation, taking the next free number: other briefs claim A41 first.

- **R1. 6.16 docs hold for 6.10.** The target controller is an IRC5 with RobotWare 6.10 (ADR-009), but the manual covers 6.16 and lists no 6.10 revision (Fact 43). Every RW6 endpoint above is assumed to exist with the same shape on 6.10. Verified only by the live checklist.
- **R2. Mastership for start/resetpp/set-pp on RW6 is not stated** (Facts 24, 26, 28). Design: send without it. On HTTP 403 or `SYS_CTRL_E_MASTER_REJECT` (-1073445859), request `rapid` mastership, retry once, then release. RW7 states it (Fact 48), so RW7 always takes `edit` first.
- **R3. Digest challenge details.** The documentation shows no `WWW-Authenticate` value. The client reads **every** `WWW-Authenticate` header and every challenge in it (RFC 7616's own example sends two, Fact 52). It treats `qop` as a comma list and picks, in order: MD5 with `auth`, then SHA-256 with `auth`, then MD5 without qop (RFC 2617). It echoes `opaque`. It refuses only when nothing usable is offered (`MD5-sess`, `SHA-256-sess`, `auth-int` only, or `userhash=true` only), and the error names what was offered. The mock sends `Digest realm="validusers@robapi.abb", nonce=…, qop="auth", algorithm=MD5`; the realm text is invented.
- **R4. Cookie alone keeps the session.** The client sends cookies on every request and answers a 401 with a new digest exchange. Corroborated by Fact 5. The Python sample (Fact 16) resends credentials too; both work with this design.
- **R5. Upload path spelling and content type.** Fileservice samples use `$home`, while the loadmod sample uses `$HOME` (Facts 30, 32, 50). The client uses each spelling exactly as documented, per endpoint. The RW6 upload sample `curl -d -X PUT` is malformed. The client sends `Content-Type: text/plain` for RW6, which is an OpenStation choice, and `text/plain;v=2.0` for RW7 as documented. Live checklist step.
- **R6. WebSocket ping.** Fact 15 calls it a "custom ping/pong protocol" of "messages" without naming frames. Design: RFC 6455 ping control frames (opcode 0x9) every 25 s. A missing pong within 1 s marks the stream lost, and the client falls back to polling. The client also answers server pings with pongs. Unverified until live. If live shows text messages, the change is in `ws.rs` only.
- **R7. Location host.** The samples show `ws://localhost/poll/4` (Fact 39) because they were run on the controller's own host. The client uses only the path of `Location` and connects to the configured address, never another host.
- **R8. "Default User"/"robotics"** appears in every sample (Fact 16). Whether a given controller still has it depends on its UAS. The connect dialog pre-fills the user name only and never the password.
- **R9. Registering as a remote user** (`POST /users`, Fact 35) before RMMP is done once after login. That RMMP needs it is unverified, but registering is harmless ("free-text information").
- **R10. RW6 module file encoding.** Modules are uploaded as Latin-1 bytes. A character outside Latin-1 refuses the upload with the line and column. This is an OpenStation choice, based on Fact 10's '?' replacement.
- **R11. RW7 `edit` vs `rapid` domain naming.** Taken from Fact 48 only; no RW7 controller is available.
- **R12. Mock fixtures.** RW6 shapes come from the rev M examples (RobotWare 6.16). The identity, version strings and all `msg` texts are invented. RW7 shapes come from rev L (RobotWare 7.19.1). Record this in decisions.md, as references.md requires. The documented `rwversion` example is "6.05.0047" (Fact 19). The mock's default `rwversion` is "6.10.0100", in the same digits-and-dots form; `rwversionname` is "6.10.01.00". Both are invented.

Added by the second pass:
- **R13. Form and path encoding.** The samples send `/`, `;` and `$` literally (Fact 61), and the documentation says nothing about percent-decoding on the controller. OpenStation copies curl `-d`. A form value has only `%`, `&`, `=`, `+`, space, control bytes and non-ASCII bytes percent-encoded; `/ ; $ : , - . _ ~` and letters and digits stay literal. In a path segment, `$` stays literal (RFC 3986 allows sub-delims in `pchar`). Verified only by the live checklist (step 6).
- **R14. How an RMMP grant is detected.** No granted or denied value of `/users/rmmp/poll` is documented (Fact 62). Design: every 2 s, `GET /users/rmmp/poll` (this keeps the request alive: "After 10 seconds, if this resource is not called then the request made for RMMP will be automatically removed"), then `GET /users/rmmp`. `privilege` = `modify` (or `exec`) means granted. Pending is `pending modify`. Back to `none`, or the poll answering `SYS_CTRL_E_NO_SUCH_REQUEST` after it was pending, means denied or expired. Codes `SYS_CTRL_E_DENIED` and `SYS_CTRL_S_GRANTED` (Fact 42) are also understood if they appear. The time limit is the user's Cancel or 120 s, an OpenStation limit.
- **R15. Mock behaviours that the manual does not document**, each marked "OpenStation mock choice" in `mock.rs`: 503 for a third concurrent HTTP connection of one session (Fact 4 gives the limit of three connections, but not the answer when it is exceeded); 403 for `loadmod` without mastership; 400 + `SYS_CTRL_E_EXEC_STATE` for Start with motors off; 403 + `MODE_REJECT` for the speed ratio outside AUTO; Start running for `run_ms`. The mock's tests prove the client handles those answers. They prove nothing about a controller.
- **R16. Discovery query name.** `dns-sd -B _http._tcp,rws` (Fact 13) does not show whether the subtype label is `rws._sub` or `_rws._sub` (RFC 6763 allows both). Design: browse plain `_http._tcp.local` and keep instance names that start with `RobotWebServices_`, the documented sample names. That the prefix is always used is [UNVERIFIED].
- **R17. A load that "succeeds" with syntax errors.** `SYS_CTRL_S_RAPID_SYNTAX_ERROR` 299008 is a success code (Fact 42). How a 204 `loadmod` would report it is not documented. Design: after `loadmod`, list the task's modules (Fact 29) and require the loaded module name. OpenStation already checks the program (M1) before upload, and refuses a module with errors unless the user forces it. [UNVERIFIED] whether RWS 6 ever returns 299008 here.
- **R18. RW7 domain for the speed ratio.** RW7 says "Mastership is required" without naming a domain (Fact 59). Design: `edit`. Only an OmniCore can confirm it.
- **R19. 503 in a running session.** A missing cookie gives 503 on RW6 (Fact 5), and so does a full controller (Fact 4). Design: a 503 after a successful login drops the cookies, signs in again once and repeats the request. A second 503 is `SessionLimit`. A 503 at first login is `SessionLimit` straight away.

Added at reconciliation:
- **R20. Virtual time in mock events (OpenStation mock extension, not RWS).** No RWS event sample carries a time (the samples of Facts 14 and 39 show `lvalue`, `lstate`, `ctrlexecstate`, `speedratio` and pointer positions only), yet D21 asks the north-star flow over RWS to assert the same timing. Design: when the mock is backed by a `RobotController`, each event `li` it sends also carries `<span class="os-vtime">S.UUUUUU</span>` (the backend's `virtual_time_s`, six decimals). The client reads that span when present into `virtual_time_s` and otherwise leaves it `None`. A real controller never sends it, so against a real controller `ControllerState::virtual_time_s` stays `None` and `capabilities().virtual_time` stays `false`. The span is marked `// OpenStation mock extension, not part of RWS` in `mock.rs` and `watch.rs` and logged in decisions.md with R15.
- **R21. Signal path of a backend signal.** `RobotController::signals()` gives names only. The mock serves every backend signal under one network and device, by default `Virtual1/Board1` (the path of the subscription sample in Fact 14). An OpenStation mock choice.

## Approach

### Crate layout (`crates/controller-comms`: no new crate, no third-party dependency; in-workspace path dependencies on `controller-api` (M4-c1, D1) and, once M8-3c1 lands, `netguard` (D6))

```
src/lib.rs          re-exports; crate_version
src/hash.rs         private: md5 (RFC 1321), sha1 (RFC 3174), sha256 (a copy of backup::sha256; controller-comms must not
                    depend on backup or mcp), base64 (RFC 4648 standard alphabet) - shared-primitive candidates (D11)
src/form.rs         form encoding by the curl -d convention (R13); path-segment encoding keeping `$` (R13)
src/net.rs          the only place that resolves names and opens sockets (TcpStream, TcpListener, UdpSocket); the netguard check
src/controller.rs   RwsController: implements controller_api::RobotController over a Link (second pass)
src/xhtml.rs        tolerant RWS XHTML reader -> Doc
src/http.rs         Request/Response, Transport trait, TcpTransport (HTTP/1.1 keep-alive, chunked, timeouts);
                    head and chunked parsing are shared-primitive candidates (D11, S8)
src/digest.rs       challenge parse (several headers, several challenges, quoted qop lists) + Authorization header
                    (RFC 7616 MD5 or SHA-256 with qop=auth, RFC 2617 MD5 without qop; R3)
src/cookies.rs      Set-Cookie -> jar -> Cookie header
src/error.rs        RwsError + retcode table (Fact 42)
src/dialect.rs      Rw6 / Rw7 paths and headers
src/client.rs       Rws: typed operations
src/ws.rs           WebSocket client (RFC 6455) over TcpStream
src/watch.rs        subscriptions + polling fallback -> Event stream
src/link.rs         worker thread owning Rws; Request/Reply channels; snapshots
src/mock.rs         MockController (std TcpListener), fixtures, failure injection
src/mock/backend.rs MockBackend: Scripted (the state machine) or Controller(Box<dyn RobotController + Send>) (D21)
src/discover.rs     mDNS browse (M6-c4, optional and last, D25)
tests/rws6_mock.rs  one test per endpoint + failures
tests/rws7_mock.rs  dialect tests (mock speaks RW7 shapes over plain http)
```

Keep the mock always compiled (about 900 lines, plus about 250 for the controller backend). It is used by the crate's tests, the app's E2E, `--mock-controller` demos and dry runs of the checklist. It is not behind a feature, so there is no build-matrix drift. Its listener goes through `net.rs` like every other socket, so netguard sees it.

### Shared primitives (D11, S1, S2, S4, S6, S7, S8)

The target design is one zero-dependency crate `codec` (pending the user's OK). Until it is decided, `controller-comms` writes what it needs as private modules in its own crate: `hash.rs` (md5, sha1, sha256, base64 standard alphabet) and the HTTP/1.1 head and chunked parsing inside `http.rs`. Each such module or function carries the one-line comment `// Shared-primitive candidate: see docs/completion-plan.md (codec)` and is pinned by the standard test vectors: RFC 1321 (MD5), RFC 3174 (SHA-1), the FIPS 180-4 "abc" example (SHA-256), the RFC 4648 section 10 vectors (base64), and RFC 9112 section 7.1 framing for chunked bodies (Fact 56). When `codec` exists, a later package moves them; if `codec` already exists when M6-a1a starts, depend on it instead and write none of these. Random values (digest cnonce, WebSocket key) keep `RandomState` as designed below (S7), with a decisions.md note; the CSPRNG stays `ai_core::oauth::random`. The mock keeps its own std `TcpListener` server (crate isolation, S8).

### Network guard (D6, C22)

netguard lands in the middle of the program (M8-3c1, wave 9), after M6-a1a to M6-a3 and before M6-a4 and M6-c. So:
- From M6-a1b on, every name resolution and socket of the crate goes through `net.rs`: `pub(crate) fn connect(host: &str, port: u16, timeout: Duration) -> Result<TcpStream, RwsError>` (resolve, IPv4 only, `connect_timeout`), `pub(crate) fn listen_loopback(port: u16) -> std::io::Result<TcpListener>` (the mock), and later `pub(crate) fn udp_multicast() -> Result<UdpSocket, RwsError>` (M6-c4). No other file calls `TcpStream::connect`, `TcpListener::bind`, `UdpSocket::bind` or `ToSocketAddrs`; a unit test in `net.rs` (`only_net_rs_opens_sockets`) scans `src/` for those names, like the app's `network_sites.rs` will.
- Each of these functions starts with a gate call. Before M8-3c1 the gate is a no-op; M8-3c1 replaces it with `netguard::check(netguard::Purpose::Controller, Reach::Connect { host, port })` (or `Reach::Listen { port }` for the mock) and maps `Denied` into `RwsError::Denied { why }` (its `Display` is netguard's plain sentence). `RwsError::Denied` exists from M6-a1a, so M8-3c1 touches only `net.rs` and `Cargo.toml`. The check runs before name resolution, so a refused connect makes no DNS lookup.
- `Purpose::Controller` needs a live permit from an explicit user action (`docs/plan/m8-s6-everywhere.md` section 1). Per C22 it is a session permit, not a one-shot: `controller.connect` takes it and the host keeps it beside `Hosted::Real`; `controller.disconnect` (and a failed connect) drops it. The `--mock-controller` start-up flag takes one for the life of the process; `controller.discover` takes one for its seconds. The exact permit API is M8-3c1's.
- Tests that open sockets through this crate (the mock tests, the app's `controller_rws.rs`) hold a Controller permit for their duration once netguard exists; M8-3c1 adds that line to the tests already landed. A test that asserts a denial lives alone in its own test file (`docs/plan/m8-s6-everywhere.md`: one `#[test]` per denial binary): `crates/controller-comms/tests/net_denied.rs::connect_without_a_permit_is_denied` (added by M8-3c1 or, if it does not, by M6-a4).
- The app's source scan (`crates/openstation-app/tests/network_sites.rs`, M8-3c1) lists `controller-comms/src/net.rs` (TcpStream::connect, TcpListener::bind, ToSocketAddrs; later UdpSocket::bind) with purpose `Controller`, and M6-a4 adds the `WinHttpSession` site in ai-core with purpose `Controller`.
- **Fallback if the user declines the `netguard` crate (D6):** netguard becomes a module in `ai-core`, and `controller-comms` takes a gate from the app instead of depending on it: `Config::gate: Option<Gate>` and `MockOptions::gate`, with `pub type Gate = Arc<dyn Fn(&str, u16) -> Result<(), String> + Send + Sync>`, called by the same three `net.rs` functions. The app passes a closure that calls the ai-core module with purpose Controller and allows it while a connect, a connection, a discovery or `--mock-controller` is active; `HostCmd::Connect` then carries no permit. Nothing else changes.

### HTTP and transport

```rust
pub struct Request { pub method: &'static str, pub target: String /* encoded path+query */,
                     pub headers: Vec<(String, String)>, pub body: Vec<u8> }
pub struct Response { pub status: u16, pub headers: Vec<(String, String)>, pub body: Vec<u8> }
impl Response { pub fn header(&self, name: &str) -> Option<&str>; pub fn headers_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item=&'a str>;
                pub fn set_cookies(&self) -> impl Iterator<Item=&str>; }   // headers_named: every WWW-Authenticate (R3)
impl Request { pub fn redacted(&self) -> String /* method, target, header names; Authorization/Cookie values "••••" */ }

pub enum TransportError { Refused(String), Timeout { phase: Phase, after: Duration }, Io(String), Tls(String), Cancelled }
pub enum Phase { Connect, Send, Head, Body }

pub trait Transport: Send {
    /// One request on a kept connection; reconnects once when a reused connection dies before any answer byte.
    fn send(&mut self, req: &Request, timeout: Duration) -> Result<Response, TransportError>;
    /// "http" or "https" (decides digest vs basic defaults and the Rw6/Rw7 guess).
    fn scheme(&self) -> &'static str;
    /// SHA-256 of the server certificate (DER) when TLS, for pinning.
    fn peer_cert_sha256(&self) -> Option<[u8; 32]> { None }
}
pub struct TcpTransport { addr: SocketAddrV4, host_header: String, conn: Option<BufReader<TcpStream>>, limits: Limits }
pub struct Limits { pub head_bytes: usize /* 64 KiB */, pub headers: usize /* 100 */, pub body_bytes: usize /* 32 MiB */ }
```

- Resolve with `ToSocketAddrs` (inside `net::connect`, after the gate) and keep **IPv4 only** (Fact 12). When only IPv6 resolves, return `RwsError::Ipv6Only { host }`.
- Use `TcpStream::connect_timeout`, `set_read_timeout` and `set_write_timeout` per phase. Send `Host`, `Content-Length` and `Connection: keep-alive`. Read the status line and headers within the limits. Read the body by `Content-Length`, by chunked (RFC 9112 §7.1, Fact 56), or to close.
- Bad framing gives `Protocol("…")`.
- The worker uses one TCP connection for all its HTTP. The session allows two (Fact 4). The second slot is reserved for `Link::stop_now` (Streaming, "Stop never waits").
- **HTTPS is not implemented in this crate.** The app supplies a `Transport` for `https://` (M6-a4). `controller-comms` gets no ai-core, TLS or FFI dependency.

### Authentication and cookies

```rust
pub struct Secret(String);  // Debug/Display print "••••"; bytes overwritten on drop
pub enum Auth { Digest(DigestState), Basic }
pub struct DigestState { realm: String, nonce: String, opaque: Option<String>, qop_auth: bool, nc: u32 }
fn digest_header(user: &str, pass: &Secret, method: &str, uri: &str, st: &mut DigestState, cnonce: &str) -> String;
```

- Send a request. On a 401, read every `WWW-Authenticate` header, choose a challenge as R3 says, compute the header (Fact 52) and resend once. A second 401 gives `RwsError::Auth`.
- The digest `uri` is exactly the request-target that was sent, path plus query, byte for byte (for example `/rw/rapid/execution?action=start`). `nc` is 8 hex digits and counts up per nonce.
- With `stale=true`, take the new nonce and retry once more.
- A 503 follows R19.
- Over `https`, RW7 sends `Authorization: Basic base64(user:pass)` on the first request (Fact 46). Never send Basic over plain `http`; the client refuses that.
- The cnonce is 16 random bytes from `std::collections::hash_map::RandomState` (OS-seeded per process) mixed with time and a counter, then hex. This is not cryptographic-grade but acceptable for digest on a LAN; note it in decisions.md.
- Cookie jar: keep `name=value` from every `Set-Cookie`, ignoring the attributes. Names: RFC 6265 token characters; at most 4 KiB each and 16 cookies. Send them as one `Cookie: a=b; c=d` (Fact 16).

### XHTML reader (`xhtml.rs`)

```rust
pub struct Link { pub href: String, pub rel: String }
pub struct Item { pub class: String, pub title: Option<String>, pub spans: Vec<(String, String)>, pub links: Vec<Link> }
pub struct Doc { pub status: Option<Status>, pub links: Vec<Link>, pub items: Vec<Item> }
pub struct Status { pub code: Option<i64>, pub msg: Option<String> }
pub fn parse(bytes: &[u8]) -> Result<Doc, RwsError>;   // ≤ 8 MiB, ≤ 20 000 items
impl Item { pub fn span(&self, class: &str) -> Option<&str>; }
```

- Read XHTML only: one parser for responses and events. JSON is not offered for events (Fact 9), and the documentation's per-endpoint examples are XHTML.
- The reader is a scanner, not a full XML parser:
  - tags with attributes in single or double quotes;
  - entities `&amp; &lt; &gt; &quot; &apos; &#N; &#xH;`;
  - unknown tags skipped;
  - tolerance for the documented oddities: `< a href` with a space, `simulated></span>`, unclosed `<a …>` (Facts 39, 14).
- `li` items nest (system options inside `sys-options-li`). The reader flattens every `li` into `items` in document order.
- Typed decoders match exact values. An unknown value becomes `Unknown(String)`, not an error ("Skip elements you don't understand", index Guidelines).

### Errors

```rust
pub enum RwsError {
    Refused { addr: String, detail: String },                    // TCP refused / unreachable
    Timeout { addr: String, doing: &'static str, after: Duration },
    Auth { addr: String },                                         // 401 after credentials
    Ipv6Only { host: String },
    SessionLimit { addr: String },                                 // 503
    Controller { status: u16, path: String, code: Option<i64>, name: Option<&'static str>,
                 description: Option<String>, msg: Option<String> }, // non-2xx with div.status
    NotAllowed { reason: NotAllowed },                             // OpenStation's own preconditions
    Protocol(String), Tls(String), Cancelled,
    Denied { why: String },                                        // netguard refused the socket (D6); Display = `why`
}
pub enum NotAllowed { ManualMode(OpMode), MotorsOff(CtrlState), Running, NotLatin1 { line: usize, col: usize }, TooLarge(usize) }
```

`Controller` fills `name` and `description` from the built-in table (Fact 42). When a code is not in the table, it asks the controller once with `GET /rw/retcode?code=N` (Fact 8) and caches the answer.

`Display` texts are the specified actionable messages. The E2E asserts them exactly:

- Auth: `The controller at {addr} refused the user name or password (HTTP 401). Check the user and password in the controller's user list (UAS) and connect again.`
- Timeout: `The controller at {addr} did not answer within {secs} s while {doing}. Check the address, the cable and that the controller is on, then try again.`
- Refused: `Nothing answers at {addr}: {detail}. Check the address and that Robot Web Services is reachable on port {port}.`
- Controller, for upload (path starts `/fileservice/`): `The controller refused the file {file} (HTTP {status}{code_part}). Controller says: {msg}`
- Controller, for loadmod: `The controller refused to load module {module} into {task}: {name} ({code}): {description} Controller says: {msg}`
- Controller, other: `The controller refused {doing} (HTTP {status}): {name} ({code}): {description} Controller says: {msg}`. Parts that are missing are left out.
- SessionLimit: `The controller has no free Robot Web Services session (HTTP 503). Close other RWS clients or wait 5 minutes for idle sessions to end.`
- NotAllowed(ManualMode): `Start refused: the controller is in {opmode} (manual). OpenStation starts a real controller only in automatic mode.`
- NotAllowed(MotorsOff): `Start refused: the motors are off ({ctrlstate}). Turn the motors on first.`

Logs never contain `Authorization`, `Cookie`, `Set-Cookie` values or passwords. `controller-comms` has no logging dependency: the `Link` keeps the last 200 traffic lines (method, target, status, milliseconds, built with `Request::redacted()`) and offers them as `Link::traffic()`. The app writes them to its own log (REL-a1's logger, the `log` facade of D17 if the user approves it), which also passes every line through `ai_core::secrets::Redactor::scrub` (D16, C24). A unit test greps the redacted output for a planted password.

### Dialect

```rust
pub enum Dialect { Rw6, Rw7 }
impl Dialect {
    fn form_type(&self) -> &'static str;            // "application/x-www-form-urlencoded" | "...;v=2.0"
    fn accept(&self) -> Option<&'static str>;       // None | "application/xhtml+xml;v=2.0"
    fn exec_start(&self) -> &'static str;           // "/rw/rapid/execution?action=start" | "/rw/rapid/execution/start"
    fn exec_stop, exec_resetpp, loadmod(task), unloadmod(task), modules(task), pcp(task), pp_routine(task),
       ctrlstate, ctrlstate_set, speedratio_set, mastership_request(domain), mastership_release(domain),
       rmmp_cancel, ws_protocol (robapi2_subscription | rws_subscription), program_domain ("rapid" | "edit")
}
```

- The guess:
  - an explicit `https://` gives Rw7, and `http://` gives Rw6;
  - with no scheme, try `http://host:80` first: a 401 with `Digest` means Rw6, and a refused connection then tries `https://host:443` (Rw7).
- Then `GET /rw/system`. A `rwversion` that starts with `6.` keeps Rw6; `7.` or later uses Rw7. A mismatch with the guess gives `Protocol`.
- Every operation's path comes from Facts 18-41 (Rw6) and 44-51 (Rw7). A Rw7 path that is not in Fact 47 has no entry: the operation answers `NotAllowed`/unsupported. Never invent a path.

### Typed client (`client.rs`)

```rust
pub struct Config { pub address: String, pub user: String, pub password: Secret,
                    pub timeout: Duration /* 10 s */, pub dialect: Option<Dialect>, pub pin: Option<[u8; 32]> }
pub struct Rws { /* transport, dialect, auth, cookies, last_request: Instant, retcodes cache */ }
impl Rws {
    pub fn connect(cfg: Config, transport: Box<dyn Transport>) -> Result<(Rws, Hello), RwsError>; // login + identity + system
    pub fn identity(&mut self) -> Result<Identity, RwsError>;           // Fact 18
    pub fn system(&mut self) -> Result<SystemInfo, RwsError>;           // Fact 19
    pub fn panel(&mut self) -> Result<Panel, RwsError>;                 // ctrlstate+opmode+speedratio, Facts 20-22
    pub fn execution(&mut self) -> Result<Execution, RwsError>;         // Fact 23
    pub fn tasks(&mut self) -> Result<Vec<TaskInfo>, RwsError>;         // Fact 27
    pub fn modules(&mut self, task: &str) -> Result<Vec<ModuleInfo>, RwsError>;  // Fact 29
    pub fn pointers(&mut self, task: &str) -> Result<Pointers, RwsError>;        // Fact 28
    pub fn upload(&mut self, remote: &RemotePath, bytes: &[u8]) -> Result<(), RwsError>;  // Fact 32
    pub fn load_module(&mut self, task: &str, modulepath: &str, replace: bool) -> Result<(), RwsError>; // Fact 30
    pub fn unload_module(&mut self, task: &str, module: &str) -> Result<(), RwsError>;      // Fact 31
    pub fn mastership(&mut self, domain: Domain) -> Result<MastershipGuard<'_>, RwsError>; // Fact 33/48; release on drop
    pub fn register_remote(&mut self, app: &str, location: &str) -> Result<(), RwsError>; // Fact 35
    pub fn rmmp_request(&mut self, p: Privilege) -> Result<(), RwsError>;   // 202, Fact 34
    pub fn rmmp_poll(&mut self) -> Result<RmmpPoll, RwsError>;
    pub fn rmmp_cancel(&mut self) -> Result<(), RwsError>;
    pub fn reset_pp(&mut self) -> Result<(), RwsError>;                     // Fact 26 (+R2)
    pub fn pp_to_routine(&mut self, task: &str, module: &str, routine: &str) -> Result<(), RwsError>; // Fact 28
    pub fn start(&mut self, cycle: Cycle) -> Result<(), RwsError>;          // regain=continue execmode=continue condition=none stopatbp=disabled alltaskbytsp=false
    pub fn stop(&mut self, mode: StopMode) -> Result<(), RwsError>;         // Fact 25
    pub fn set_speed_ratio(&mut self, pct: u8) -> Result<(), RwsError>;     // 0..=100, Fact 22
    pub fn set_motors(&mut self, on: bool) -> Result<(), RwsError>;         // Fact 20
    pub fn signals(&mut self, start: usize, limit: usize) -> Result<SignalPage, RwsError>; // Fact 36, follows rel=next
    pub fn signal(&mut self, path: &SignalPath) -> Result<Signal, RwsError>;
    pub fn set_signal(&mut self, path: &SignalPath, lvalue: &str) -> Result<(), RwsError>; // Fact 37
    pub fn elog(&mut self, domain: u32, since: Option<u64>, lang: Option<&str>) -> Result<Vec<ElogMessage>, RwsError>; // Fact 38
    pub fn joints(&mut self, mechunit: &str) -> Result<[f64; 6], RwsError>;      // Fact 41
    pub fn base_frame(&mut self, mechunit: &str) -> Result<BaseFrame, RwsError>; // Fact 41
    pub fn subscribe(&mut self, res: &[(String, Priority)]) -> Result<Subscription, RwsError>; // Fact 14/39
    pub fn unsubscribe(&mut self, group: &str) -> Result<(), RwsError>;
    pub fn keepalive_if_idle(&mut self) -> Result<(), RwsError>;   // GET /rw/panel/ctrlstate when idle >= 20 s (Fact 7 recommends 30 s;
                                                                   // with a subscription, an HTTP timeout logs the client out, Fact 15)
    pub fn logout(self) -> Result<(), RwsError>;                   // GET /logout (Fact 40)
}
```

- **Input validation** before any request:
  - task, module and routine names are ASCII letters, digits and `_`, starting with a letter, at most 64 characters (the limit is an OpenStation guard);
  - a signal path is three segments without `/`, percent-encoded;
  - `RemotePath` is `$home/<file>` or `$HOME/<file>` with a file name of letters, digits, `_`, `-` and `.` and a `.mod`, `.modx`, `.sys` or `.pgf` extension;
  - form bodies are at most 100 KB (Fact 6);
  - uploads are at most 800 MB for Rw6 and 2 GB for Rw7;
  - speed is 0-100.
- **Response validation:** decoders check ranges (speed 0-100, pointer "line,col" integers) and reject anything else with `Protocol`.
- **Rate:** at least 50 ms between requests (Fact 6), enforced in `Rws`.
- **Upload flow** (`upload_and_load`, a helper in `client.rs`):
  1. check execution is stopped;
  2. `PUT` the file to the fileservice;
  3. take a mastership guard (Rw6 `rapid`, Rw7 `edit`);
  4. optionally unload the named modules;
  5. `loadmod replace=true`;
  6. release.
  - In MANR or MANF, first run RMMP `modify` (Fact 34): request (202), then the R14 loop every 2 s until it is granted, denied, the user cancels (`rmmp_cancel`) or 120 s pass. Denial and timeout are `Controller` errors carrying the poll's `status` text.
  - Mastership: Rw6 takes `rapid` (`POST /rw/mastership/rapid?action=request`, Facts 33 and 58) and releases it in `Drop` and on every error path. Rw7 takes `edit` and never `motion` (Fact 48).
  - 7. After the load, list the modules and require the loaded name (R17).
  - The helper takes bytes, not text. Station and backup module texts are encoded to Latin-1 by the app before the call (R10). The files of a transfer package (M7-a7) are already CRLF and ISO 8859-1 (`docs/plan/m7-backup.md` Approach F) and are sent byte for byte, one `upload_and_load` per listed file in the listed order, each to `$home/<file>` with `modulepath=$HOME/<file>` (the spellings of Facts 30 and 32, R5), never into a sub-folder.

### Streaming (`ws.rs`, `watch.rs`)

- **WebSocket client:**
  - Open a separate `TcpStream` (through `net::connect`) to the configured address with the Location's **path** (R7).
  - Handshake: `GET <path> HTTP/1.1`, `Host`, `Upgrade: websocket`, `Connection: Upgrade`, a random 16-byte base64 `Sec-WebSocket-Key`, `Sec-WebSocket-Version: 13`, `Sec-WebSocket-Protocol: robapi2_subscription`, and `Cookie` (Facts 14, 16).
  - Require `101` and `Sec-WebSocket-Accept` equal to base64(SHA-1(key + GUID)) (Fact 55).
  - Frames: mask client frames; refuse masked server frames; handle text, continuation, ping (answer with a pong), pong and close; reassembled messages may be at most 1 MiB.
  - Ping every 25 s (R6).
- **`Watch`** subscribes, in one group (Facts 14, 39):
  - `/rw/rapid/execution;ctrlexecstate` p=1;
  - `/rw/panel/ctrlstate` p=1, `/rw/panel/opmode` p=1, `/rw/panel/speedratio` p=1;
  - `/rw/rapid/tasks/{task}/pcp;programpointerchange` p=1;
  - optionally a signal list at p=2: the signals the loaded program uses that exist in the controller's signal list, at most 64 ("For high priority subscription, the limit is 64 resources", Fact 14); any beyond 64 are left out with a note in `controller.state`.
- It parses each message with `xhtml::parse` into
  ```rust
  pub struct Event { pub kind: EventKind, pub vtime: Option<f64> /* R20: mock-only `os-vtime` span, else None */ }
  pub enum EventKind { Exec(ExecState), Ctrl(CtrlState), OpMode(OpMode), Speed(u8),
                       ProgramPointer(Pointer), Signal { path: String, lvalue: String }, Lost(String), Polling }
  ```
  The documented empty initial PP event (Fact 39) is skipped. Every message is delivered in order through an unbounded channel; nothing is coalesced on the client side, so a burst of signal events (a backend at full pace) arrives complete.
- **Fallback:** when the WebSocket cannot open or is lost, poll `execution`, `panel` and `pointers` every 500 ms (about 6 requests/s, inside Fact 6), and emit one event of kind `EventKind::Polling`. RW7 polls only in M6. Subscriptions over WinHTTP's WebSocket upgrade (Fact 57) are later work.
- **`Link`** (`link.rs`) is the only thread that owns `Rws`:
  ```rust
  pub enum Ask { State, Modules(String), Upload { name: String, bytes: Vec<u8>, task: String, unload: Vec<String> },
                 PpMain, PpRoutine { task, module, routine }, Start(Cycle), Stop(StopMode), Speed(u8), Motors(bool),
                 Signals, SetSignal { path, value }, Elog { since: Option<u64> }, Joints, BaseFrame,
                 Watch { on: bool, signals: Vec<String> /* paths, at most 64 */ }, RmmpCancel, Disconnect }
  pub struct Link { tx: Sender<(Ask, Sender<Result<Answer, RwsError>>)>, events: Receiver<Event>, snapshot: Arc<Mutex<Snapshot>> }
  pub type TransportFactory = Arc<dyn Fn() -> Box<dyn Transport> + Send + Sync>;   // second pass: two connections (stop_now)
  impl Link { pub fn spawn(cfg: Config, factory: TransportFactory) -> Result<Link, RwsError>;
              pub fn ask(&self, a: Ask, timeout: Duration) -> Result<Answer, RwsError>;
              pub fn snapshot(&self) -> Snapshot; pub fn try_event(&self) -> Option<Event>;
              pub fn traffic(&self) -> Vec<String> /* last 200 redacted lines */; }
  ```
  Disconnect, and the drop of `Link`, release mastership (best effort), unsubscribe and log out (Fact 4: 5 sessions per IP leak otherwise). The thread also runs `keepalive_if_idle`.
- **Stop never waits (second pass, safety).** The worker answers asks one at a time, so a Stop queued behind an upload of a large module, or behind an RMMP wait of up to 120 s, would wait too. The session allows two HTTP connections (Fact 4), and the design keeps the second one free. So:
  ```rust
  impl Link { pub fn stop_now(&self, mode: StopMode, timeout: Duration) -> Result<(), RwsError>; }
  ```
  - `stop_now` sends `POST /rw/rapid/execution?action=stop` (Rw7: `/rw/rapid/execution/stop`) on its **own** `TcpTransport` (the second connection). It runs on the calling thread and shares the session cookies through `Arc<Mutex<CookieJar>>`.
  - It needs no mastership: neither the RW6 nor the RW7 stop page names any (Facts 25, 47).
  - It never touches the worker's queue.
  - Its HTTPS counterpart is a second `Transport` from the same factory: `Link::spawn` takes `factory: Arc<dyn Fn() -> Box<dyn Transport> + Send + Sync>`, not a single transport.
  - `RwsController::stop` and `controller.stop` always use it. `Ask::Stop` is removed.
  - Connection count: the worker's HTTP connection, the stop connection (opened lazily, kept alive) and the WebSocket. That is exactly the documented "two HTTP connections and one Websocket connection" (Fact 4). Nothing else may open a connection in the session.
  - Between its steps, the RMMP loop and the upload flow check a cancel flag set by `stop_now` and by `Link::cancel()`.

### Mock (`mock.rs`)

```rust
pub struct MockController { addr: SocketAddr, state: Arc<Mutex<MockState>>, stop: Arc<AtomicBool> }
pub struct MockOptions { pub dialect: Dialect, pub user: String, pub password: String,
                         pub rwversion: String /* "6.10.0100", form of the documented "6.05.0047" (R12) */,
                         pub ctrl_type: &'static str /* "Virtual Controller" (invented; the documented example is "Real Controller") */,
                         pub opmode: &'static str /* "AUTO" */, pub ctrlstate: &'static str /* "motoron" */,
                         pub run_ms: u64 /* a Start runs this long, then stops (Scripted backend only) */,
                         pub backend: MockBackend /* default Scripted */,
                         pub signal_unit: (String, String) /* default ("Virtual1", "Board1"), R21 */ }
pub enum MockBackend { Scripted, Controller(Box<dyn controller_api::RobotController + Send>) }   // D21
pub enum Fault { BadPassword, Silent { path_prefix: String }, RefuseUpload { status: u16, code: i64, msg: String },
                 RefuseLoad { code: i64, msg: String }, MastershipHeld, SessionsFull, DropWebSocket }
impl MockController {
    pub fn start(o: MockOptions) -> std::io::Result<Self>;   // 127.0.0.1:0, accept loop like server.rs
    pub fn addr(&self) -> SocketAddr; pub fn inject(&self, f: Fault); pub fn clear_faults(&self);
    pub fn log(&self) -> Vec<String>;      // "POST /rw/rapid/execution?action=start 204" (no secrets)
    pub fn files(&self) -> BTreeMap<String, Vec<u8>>; pub fn loaded(&self, task: &str) -> Vec<String>;
    pub fn set_panel(&self, opmode: &str, ctrlstate: &str);
}
```

- **Server behaviour:**
  - Loopback only, one thread per connection, keep-alive.
  - Digest challenge on any request without a valid session cookie (R3). After a valid digest, it sets `-http-session-` and `ABBCX` (Rw6) or checks Basic and sets `http-session` and `ABBCX` (Rw7).
  - It refuses more than 2 HTTP connections per session with 503 (Fact 4).
- **Routes:** every Rw6 path in Facts 18-41, and the Rw7 equivalents of Fact 47 when `dialect = Rw7` (with `;v=2.0` header checks giving 406/415, Fact 45). Bodies are the documented example documents with values filled from `MockState`.
- **State machine:**
  - `files` gets a PUT.
  - `loadmod` needs mastership (403 + `MASTER_REJECT` without it), reads the module name from the file's first `MODULE <name>` line, and refuses a duplicate name unless `replace=true`.
  - `resetpp` sets PP to `main` of the loaded program module (400 + `INVALIDARG` if none). `start` needs `motoron` (400 + `SYS_CTRL_E_EXEC_STATE` otherwise), then runs for `run_ms`, moving PP over main's lines once per 100 ms, then stops. `stop` stops at once.
  - `speedratio` is refused outside AUTO (403 + `MODE_REJECT`).
  - The mock does **not** interpret RAPID. Say so in its docs.
- **Subscriptions:** `POST /subscription` returns 201 with `Location: ws://127.0.0.1:<port>/poll/<n>` and the initial events. The WebSocket sends event documents on each state change.
- **Faults:**
  - `BadPassword`: digest always fails, giving 401.
  - `Silent`: reads the request and never answers, until the stop flag.
  - `RefuseUpload`: e.g. 403, code -1073445879, msg "fileservice: write failed (mock)".
  - `RefuseLoad`: 400 with `SYS_CTRL_E_RAPID_SYNTAX_ERROR` -1073442803 and msg "rapid load: syntax error in module (mock)".
  - `MastershipHeld`: 403 with -1073445862.
  - `SessionsFull`: 503.
  - `DropWebSocket`: closes after the first event.
- **Backed by a `RobotController` (D21, M6-b2).** With `MockBackend::Controller(c)`, the HTTP side, digest, cookies, mastership, sessions, RMMP script and faults stay exactly as above; only the program and run state come from `c`, so the RWS client is exercised over the same wire as against the scripted mock:
  - `PUT /fileservice/...` stores the bytes as before. `loadmod` decodes the stored file as Latin-1, adds or replaces that module in the mock's list of loaded modules of the task, and calls `c.load(&ProgramSource { task, modules })` with all loaded modules. A `ControllerError` of kind `Program` answers 400 with `SYS_CTRL_E_RAPID_SYNTAX_ERROR` and the error's message as `msg`; other kinds answer 400 with `SYS_CTRL_E_INVALIDARG`. Mastership is still required first.
  - `resetpp` calls `c.pp_to_main()`; `set-pp-routine` calls `c.pp_to_routine(Some(module), routine)`; `start` calls `c.start(StartMode::Continue, Once|Forever)` from the `cycle` field; `stop` maps `stop|qstop|instr|cycle` to `StopMode`; `setspeedratio` calls `c.set_speed_override`; `setctrlstate` calls `c.set_motors`; a signal `action=set` calls `c.set_signal(name, lvalue)`.
  - `GET` of execution, ctrlstate, speedratio, pcp and jointtarget answers from `c.state()` (opmode stays the mock's option: the trait cannot set it on a real controller either); `GET /rw/iosystem/signals` lists `c.signals()` under `signal_unit` (R21).
  - A pump thread calls `c.update(elapsed)` every 2 ms with the measured wall time and turns every returned event into the documented event documents on the WebSocket (`rap-ctrlexecstate-ev`, `rap-pcp-ev`, `pnl-speedratio-ev`, `pnl-ctrlstate-ev`, `ios-signalstate-ev` for subscribed signals), each with the `os-vtime` span (R20). Nothing is dropped or coalesced.
  - The pace is the backend's own business: the app's test hands in a `VirtualController` set to `Pace::Max`, so the run's virtual time does not depend on wall time and the trace is deterministic.
  - The mock still does not interpret RAPID itself; the backend does.
  - Because `controller-comms` never depends on `virtual-controller`, the crate's own tests of this mode use a small fake `RobotController` written in the test (`tests/rws6_mock.rs`); the virtual controller behind the mock is exercised only in the app's tests (M6-c2), as `docs/plan/m4-services.md` also says.

### Mapping to the execution-services trait (second pass: rewritten to match `docs/plan/m4-services.md`; reconciled with D1)

Decision D1 (pending the user's OK): M4-c1 creates the zero-dependency crate `controller-api` with `RobotController` (`docs/plan/m4-services.md` section 3). Its ADR draft says "`virtual-controller` and `controller-comms` depend on it and implement it". So **`controller-comms` implements the trait** in `src/controller.rs`. The app does not adapt it, and `controller-comms` never depends on `virtual-controller`.

```rust
pub struct RwsController { link: Link, hello: Hello, task: String /* first motion task, Fact 27 */, state: ControllerState }
impl controller_api::RobotController for RwsController { … }
impl RwsController {                       // RWS-only operations, reached through HostCmd::Real (App)
    pub fn connect(cfg: Config, factory: TransportFactory) -> Result<Self, RwsError>;
    pub fn load_with(&mut self, p: &ProgramSource, unload: &[String], replace: bool, cancel: &AtomicBool) -> controller_api::Result<LoadReport>;
                                           // encodes each module to Latin-1 (R10), then load_files
    pub fn load_files(&mut self, task: &str, files: &[(String /* plain file name */, Vec<u8>)], unload: &[String], replace: bool,
                      cancel: &AtomicBool) -> controller_api::Result<LoadReport>;   // bytes as given (transfer package, U8)
    pub fn tasks(&mut self) -> …; pub fn watch_signals(&mut self, paths: &[String]) -> …;   // at most 64 (Fact 14)
    pub fn modules(&mut self) -> …; pub fn signal_list(&mut self, filter: Option<&str>) -> …; pub fn event_log(&mut self, since: Option<u64>) -> …;
    pub fn base_frame(&mut self) -> …; pub fn speed_ratio(&mut self, pct: u8) -> …; pub fn panel(&self) -> Panel; pub fn link(&self) -> &Link;
    pub fn disconnect(self) -> Result<(), RwsError>;
}
impl From<RwsError> for controller_api::ControllerError   // kind = Auth|Timeout|Connection|Refused|Protocol|InvalidState|Unsupported;
                                                          // message = RwsError's Display; controller_text = msg (+ code name)
```

| Trait method | RWS |
|---|---|
| `identity()` | from `Hello`: `ctrl-name`, `ControllerKind::Real`, `rwversion`, the motion task |
| `capabilities()` | `steps: vec![]` (step is withheld in M6, an OpenStation safety choice); `pp_to_cursor: false`; `pp_to_routine: true`; `motion_pointer: true` (Fact 28); `override_in_manual: false` (Fact 22); `watch_locals: false`; `watch_subscribe: false` (M6); `execution_log: false`; `virtual_time: false`; `motors: true`; `set_operating_mode: false` (no set operation, Fact 21); `set_signals: true` (Fact 37); `read_signals: true` (Fact 36); `run_forever: true` (Fact 24) |
| `load(p)` | `load_with(p, &[], true, never-cancelled)`: each module of `p` is Latin-1 checked, `PUT`, then `loadmod replace=true` under mastership, then verified in the module list |
| `pp_to_main()` | `resetpp` (Fact 26; R2 retry with mastership) |
| `pp_to_routine(module, routine)` | `set-pp-routine` (Fact 28: AUTO only; refused before sending in manual, with the documented reason). `module = None` uses the module that holds the routine, taken from the loaded program; otherwise it is refused with "name the module" |
| `pp_to_cursor` | `Err(Unsupported)` |
| `start(Continue, run)` | the OpenStation preconditions (AUTO, `motoron`, speed at or below the cap), then `regain=continue execmode=continue cycle=once/forever condition=none stopatbp=disabled alltaskbytsp=false` |
| `start(Step(_), _)` | `Err(Unsupported)` |
| `stop(mode)` | `Link::stop_now` (`Stop`→`stop`, `Quick`→`qstop`, `Instruction`→`instr`, `Cycle`→`cycle`) |
| `set_speed_override(pct)` | `speedratio` (AUTO only) |
| `set_motors(on)` | `setctrlstate` |
| `set_operating_mode` | `Err(Unsupported)`, with "the operating mode is the controller's key switch" |
| `set_signal(name, v)` | the signal's `network/device/signal` path from the signal list, then `action=set lvalue=` (an integer for digital and group signals) |
| `signals()` | the paged signal list (Fact 36, following `rel=next`), each as `SignalState { name, kind: type, value: lvalue }`, sorted by name |
| `watch` | `Err(Unsupported)` in M6 |
| `state()` | the cached `ControllerState`: `virtual_time_s` is `None` against a real controller and the last `os-vtime` against a controller-backed mock (R20); `joints_deg` sampled from `jointtarget` every 200 ms while running (drawn on the 3D robot labelled "sampled from the controller") |
| `update(elapsed)` | drains `Link::try_event`, folds events into the cached state, and returns `ControllerEvent::State` / `Message` (new event-log rows) / `Signal { name: last path segment, value, virtual_time_s: event.vtime }` |

What a real controller lacks: simulated inputs, a deterministic virtual-time log, exact traces, and stepping. A pause is `stop mode=stop`, and a resume is Start with `regain=continue`.

**Fallback without `controller-api` (D1, C2).** If the user declines the crate, the trait lives in `virtual_controller::services` (M4-c1's fallback) and `controller-comms` does not implement it, because it must not depend on `virtual-controller`. Then: `src/controller.rs` and its `controller_trait_maps` test move out of M6-a3 into the app as `crates/openstation-app/src/controller_rws.rs` (`RealController` wrapping `controller_comms::Link`, same mapping table) in M6-c1a; `Hosted::Real` holds that `RealController`; the mock's controller backend becomes a small trait of the crate's own, `pub trait MockRunner: Send { fn load(&mut self, task: &str, modules: &[(String, String)]) -> Result<(), (bool /* program error */, String)>; fn pp_to_main, pp_to_routine, start(forever: bool), stop(mode: &str), set_speed(u8), set_motors(bool), set_signal(&str, f64), snapshot() -> MockSnapshot, signals() -> Vec<(String, String, f64)>, update(Duration) -> Vec<MockEvent> }`, and the app's tests adapt `VirtualController` to it in `tests/controller_rws.rs`. Everything else (commands, rules, tests by name, scenarios) stays as written.

### App

- **Holder (rewritten to reuse M4's host, reconciled with the M4 brief).** M4-c5 puts one `ControllerHost` in the app, owning `HostCore { hosted: Hosted, view: HostView }`, with the cloneable `ControllerHandle`, and `AppAutomation::controller: Option<ControllerHandle>` (created on first use; `None` on trial copies). M6-c1a changes these app-internal types in `controller_host.rs`:
  - `Hosted` gains `Real(controller_comms::RwsController)`: the concrete type, not `Box<dyn RobotController>`, so the RWS-only calls stay reachable. M4's `HostCmd::Call` works on both kinds through `&mut dyn RobotController`.
  - It adds `HostCmd::Real(Box<dyn FnOnce(&mut RwsController) -> Result<String, ControllerError> + Send>, Sender<…>)`, refused with `Unsupported` on `Virtual`, symmetrical with M4's `HostCmd::Virtual`.
  - It adds `HostCmd::Connect(Config, TransportFactory, netguard::Permit)` (keeps the `VirtualController` aside for `controller.mode mode=virtual`; the host keeps the permit for the life of the connection, D6, C22) and `HostCmd::Disconnect` (logs out, drops the permit, back to the kept `VirtualController`).
  - `HostView` gains `real: Option<RealView { key, address, ctrl_name, robotware, opmode, ctrlstate, speed_cap, events_source: Ws|Polling }>`.
  - Nothing network-related lives in `AppState`, which `scratch()` clones. A trial copy (F4's `trial_copy()`, try-on-a-copy, subagents, extension runs) has no handle, so M4's refusal "controller commands do not run on a trial copy" also covers Real.
  - `hook.rs` is a serial file (F4): M6-c1a adds one field there (the `ControllerStore` below) and its initialiser, nothing else.
  - **If M4-c5 is built differently from its brief, follow M4-c5's code and keep these four properties:** one host for both kinds, RWS-only calls reachable, a cloneable handle, and nothing in `AppState`.

  New module `crates/openstation-app/src/controller.rs`: `ControllerStore`, the "Real" mode flag and speed cap, and the prepare/execute split below.
  - **`ControllerStore` is in memory by default.** `pub struct ControllerStore { file: Option<PathBuf>, secrets: Arc<dyn SecretStore> }`. `ControllerStore::memory()` has no file and its own fresh `MemoryStore`, so tests never share a store and never reach the real OS store. `AppAutomation::default()`, `new()` and `trial_copy()` use it, so every engine test with `settings: None` and every `--exec` run without a profile never reads or writes the user's files or keys. The window calls `ControllerStore::at(settings_dir, &ai_settings)` once at start-up: it reads and writes `controllers.json` beside `settings.txt` and keeps passwords in `ai_settings.secrets()` (D16), which follows `keys_in_memory()`, so a verification run or `OPENSTATION_SECRET_STORE=memory` keeps them in memory.
  - `controllers.json` holds, per controller key (`sysid`, else `host:port`): address, user, `speed_cap` (default 10), last connected and the RW7 certificate pin (hex).
  - The password goes in that `SecretStore` under `OpenStation/controller/<host:port>/<user>`. Tests that need a file use `ControllerStore::at(tmp, &AiSettings::with_store(Some(tmp), Arc::new(MemoryStore::default())))` (D16, C6).
  - **Redaction (D16, C24).** When `controller.connect` gets or reads a password, it registers the value with `ai_core::secrets::Redactor` (M8-3c3's registry), so chats, the ledger, the console, logs and the diagnostics bundle scrub it. The Redactor does not register values shorter than 8 characters (its rule); for those, the masking of `password=` on the Command line and `Request::redacted()` in `controller-comms` still apply. M8-3c3's planted-secret test covers a planted controller password once this lands.
- **Network calls never run on the window thread (second pass).** Each `controller.*` handler is split in two:
  ```rust
  pub(crate) fn prepare(app: &AppAutomation, call: &Call) -> Result<Prepared, ApiError>;   // fast: validate, read program bytes
                       // (station: program::station_source (D20, M4-d1); backup: module texts; package=: transfer_list + file bytes), Latin-1 check
  pub(crate) fn execute(host: &ControllerHandle, p: Prepared, progress: &Progress) -> Result<Outcome, ApiError>; // network, any thread
  ```
  - `api::run` calls both in a row, so scripts, tests and headless MCP behave as before.
  - In the window, `run_call_maybe_background` (`ui/tasks.rs:136`) gets a branch: a `controller.*` call while the host is `Real` (and always `controller.connect`) runs `prepare` on the window thread, then `execute` in `spawn_task` with a clone of the `ControllerHandle`. The task's Cancel sets `Progress::cancel`, which `execute` forwards to `Link::cancel()` (RMMP wait, upload). A `Finish` closure then logs the outcome to the Command line and the status bar.
  - `controller.stop` skips the queue: it calls `stop_now` straight from the task thread.
  - The three AI runners (`mcpserve.rs:52`, `ui/aiwin.rs:208`, `assistant/session.rs:678`) run `Next::Run` for a `controller.*` call through the same branch whenever they run on the window's thread.
  - The app writes `Link::traffic()` lines to its log (REL-a1) through `Redactor::scrub`.
- **`controller.state wait=` and `controller.wait`** follow M4's rule: refused when the app has a window ("wait is for scripts; the window shows the state live"). `wait` is at most 30 s.
- **HTTPS (M6-a4).** In `ai-core/src/winhttp.rs`, add `pub struct WinHttpSession` that:
  - keeps the session and connect handles (keep-alive);
  - sets `WINHTTP_DISABLE_COOKIES`, because the cookie jar lives in controller-comms;
  - sets per-request timeouts;
  - when `accept_self_signed` is set, applies `SECURITY_FLAG_IGNORE_UNKNOWN_CA | SECURITY_FLAG_IGNORE_CERT_CN_INVALID` (Fact 57);
  - returns the server certificate's SHA-256 from `WINHTTP_OPTION_SERVER_CERT_CONTEXT`. This needs the `windows-sys` feature `Win32_Security_Cryptography`: a feature, not a new crate.
  
  The app wraps it in `impl controller_comms::Transport`. Pinning:
  1. the first request of a session is an unauthenticated `GET /ctrl/identity`, so no credentials go out yet;
  2. compare the certificate hash with the pin;
  3. with no pin, show the fingerprint and ask "Trust this controller's certificate?" (trust on first use);
  4. a changed pin refuses.

  D23 keeps OmniCore (RWS 2.0) in M6's scope as this later package, built from the documented shapes and [UNVERIFIED] until a controller answers. The ai-core change is still cross-crate: ask before M6-a4 starts (Questions). Further rules:
  - **netguard.** `WinHttpSession::open` calls `netguard::check(Purpose::Controller, Reach::Connect { host, port })` before `WinHttpOpen`/`WinHttpConnect`, so the controller session's permit covers it; the session takes the purpose as a parameter rather than using `HttpRequest`'s default `AiProvider`, so a controller connection works while the assistant is off (D6). M6-a4 adds the row to `network_sites.rs`.
  - **macOS and Linux (D8, pending the user's OK).** ai-core's HTTPS there is the system `curl` program (REL-c2). M6-a4 builds the HTTPS transport for Windows only; on macOS and Linux an `https://` controller address is refused before any connection with "OmniCore (HTTPS) controllers are supported on Windows only in this version." Wrapping REL-c2's `Curl` transport for controllers (cookies from the jar as a header, the pin compared after the first response) is left open (Questions). *Fallback if D8 is declined:* ADR-013's ureq + rustls stack is ai-core's transport on those systems; the refusal text stays the same until a package wraps it.
  - **Tests file (F16).** REL-c2 (wave 10) renames `ai-core/tests/winhttp_local.rs` to `tests/http_local.rs` before M6-a4 (wave 13), so M6-a4 writes its test there, `#[cfg(windows)]`. If REL-c2 has not landed, it writes into `winhttp_local.rs` and REL-c2 carries it over.
- **Engine commands** (`crates/openstation-app/src/api/controlcmds.rs`, the file M4-c creates; specs in `commands.rs` under M4's "---- Controller" heading, plus `mod controlcmds;` in `api.rs` if M4-c has not added it). All of them act on the *active* controller, so Virtual uses the M4-c trait and Real uses RWS. Names use only lowercase, `.` and `-`.
  - *Second pass: aligned with M4.* **There is no `controller.upload`.** M4's `controller.load` is the transfer command in both modes (the milestone: "the same controls work in Virtual and Real mode through the trait"). M6 adds Real-only parameters to it: `task`, `unload` (list), `replace` (bool, default true) and, in M6-c2, `package` (U8). These are refused with a clear message on Virtual.
  - M4 owns `controller.opmode`, `controller.execlog`, `controller.execlog.export`, `controller.restart`, `controller.watch`, `controller.pace` and `controller.wait` (D28). On Real they answer the trait's `Unsupported`, with the reason.
  - `controller.mode`, `controller.log` (the real controller's event log) and the connection commands below belong to M6 (D28). `controller.signals`/`controller.signal` act on the active controller; they are not M4-a3's `io.*` commands, which edit the station's signal model.
  - **Kinds (D15, C23, S17).** Each spec carries the command kind of D15 as in the table, and `edits: false`. If the `kind` field has not landed when M6-c1a is coded, follow M4-c5's interim rule: add every name whose kind is not Read to the read-only rule's exclusions (C23) and convert when the field lands.

  | Command | Params | Kind (D15) | Notes |
  |---|---|---|---|
  | `controller.connect` | `address` (req, `host[:port]` or `http(s)://…`), `user`, `password` (masked), `save` (bool), `timeout` (s) | Controller | Takes the netguard Controller permit, logs in, reads identity, system and panel; stays in Virtual. Hidden from AI. |
  | `controller.disconnect` | - | Controller | Releases, unsubscribes, logs out, drops the permit; back to Virtual. |
  | `controller.mode` | `mode` (req, `virtual`/`real`), `confirm` (bool), `speed` (1-100) | Controller | Real needs `confirm=true`, sets the speed ratio to `speed` or the remembered cap when in AUTO, and remembers it. Hidden from AI. |
  | `controller.state` (M4; M6 adds `wait`) | `wait` (s, collect streamed events for this long) | Read | Rows: identity, RobotWare, mode, motors, exec, speed, PP, tasks, events. |
  | `controller.modules` | `task` (default: the first motion task) | Read | |
  | `controller.load` (M4's command; M6 adds parameters) | M4's `entry`; M6 adds `modules` (list of backup module names; default: the station program, or every program module of the opened backup's task), `task` (default: the first motion task, Fact 27), `unload` (list), `replace` (bool, default true); M6-c2 adds `package` (File parameter: a transfer-package folder) | Controller | Real: Latin-1 check in `prepare`, then `RwsController::load_with` (or `load_files` for `package=`), then PP to `entry` if given. |
  | `controller.pp` (M4) | `to` (`main` default, or a routine), `module`; M4's `line`/`column` refused on Real | Controller | Uses `reset_pp` / `pp_to_routine`. |
  | `controller.start` (M4) | `cycle` (`once`/`forever`); M4's `step` refused on Real | Controller | Before Start in Real: refuse unless AUTO and `motoron`; if the speed ratio is above the cap, lower it first and log that. |
  | `controller.stop` (M4) | `mode` (`stop`/`cycle`/`instr`/`qstop`) | Controller | Always through `stop_now` on Real. |
  | `controller.speed` (M4; M6 adds `remember`) | `pct` (req), `remember` (bool) | Controller | Real: AUTO only (Fact 22); becomes the new cap only with `remember=true`. |
  | `controller.motors` (M4) | `on` (req, bool) | Controller | |
  | `controller.signals` | `filter` | Read | The active controller's signals (`RobotController::signals()`). |
  | `controller.signal` | `names` (list), `value` (req) | Controller | Writes every named signal (one command, all names: house rule). |
  | `controller.log` | `since` | Read | Event log rows of a real controller (Fact 38); on Virtual, the virtual controller's messages. |
  | `controller.forget` | `address`, `user` | Setting | Deletes the kept password and settings. Hidden from AI. |
  | `controller.discover` | `seconds` (1-10, default 2) | Read | M6-c4 (optional, last). Takes a one-off Controller permit. Hidden from AI: it sends packets onto the LAN, which netguard allows only on an explicit user action. |

- **Transfer package upload (U8, M6-c2).** `controller.load package=<folder>` uploads the layout M7-a7 writes (`docs/plan/m7-backup.md` Approach F; both briefs name the same files: `TRANSFER.txt`, `RAPID/TASK1/PROGMOD/<file>`, `station.osbackup`, `MANIFEST.sha256`):
  - `prepare`: refuse on Virtual ("a transfer package is for a real controller; on the virtual controller use controller.load"); call `backup::package::transfer_list(dir)`, which verifies the package first and returns `(task, relative path)` in load order; read each file's bytes; check each file name is one `RemotePath` accepts (M7-a7 already refuses others at export).
  - Refuse when the package's task is not in the controller's task list (Fact 27), naming the task.
  - Refuse when `station.osbackup`'s `OSBACKUP.txt` has a `robotware:` line whose major.minor is newer than the controller's `rwversion` (the restore-to-an-older-RobotWare refusal that `docs/plan/m7-backup.md` Approach F assigns to the M6 transfer; read through M7-a2's `.osbackup` reader). A package without that line is not refused.
  - `execute`: `RwsController::load_files(task, files, unload, replace, cancel)`: one `upload_and_load` per file in the listed order (byte for byte to `$home/<file>`, then `loadmod modulepath=$HOME/<file>` under mastership, then the module-list check, R17); the first failure stops the walk and names the file.
  - The parameter is a File parameter, so the agent layer's "files always ask" rule applies as well as `asks_on_real`.

- **Agent rules** (`agent.rs`):
  - `hidden()` also hides `controller.connect`, `controller.mode`, `controller.forget` and `controller.discover`: an AI never handles passwords, enters Real mode or probes the network.
  - New `pub fn asks_on_real(spec: &Spec) -> bool`, derived from the kind (D15): `spec.kind == Controller`. That is every `controller.*` action, including `controller.stop` (the user can always press Stop in the window, but an AI does not act on a real controller unasked), and none of the Read ones (`state`, `modules`, `signals`, `log`, `discover`, M4's `execlog`, `watch`, `wait`). Interim form before the `kind` field: the same set by name (`controller.` minus those eight).
  - The same kind keeps controller actions out of `is_reading` (so `tool.before` hooks, subagents and read-access extensions cannot run them), out of try-on-a-copy and out of saved allow rules (M8-2a7): an allow rule never covers a real-controller action.
  - In the run path (`agent.rs:385`): `if always_asks(spec.name) || (asks_on_real(spec) && host_is_real(app))`, route to the confirmation flow (generalise `file_command` with a card text "acts on the real controller {name}") in **every mode, Plan refusing**. Controller commands are never tried on a copy.
  - **No preview, no `apply` (second pass).** For a real-controller action, `decide()` must not reach `store_preview` (`agent.rs:493`). When there is no window (`!env.window`) and the client cannot ask (`!tc.can_ask`), it answers `ok: false` with "This acts on the real controller {name}: the user must approve it in the OpenStation window or in an AI application that can ask. Nothing was done." Otherwise the headless `apply` rule (`agent.rs:396-401`, a client's call counts as consent) would let an AI client approve its own Start.
  - An elicitation answer (`tc.accepted("approve")`) and the window's Approve card remain the two ways to approve.
  - **Re-check at run time.** `Approval` (and the elicitation round trip) records the controller key. When the approved call runs, a host that is no longer Real with the same key refuses with "the controller changed since you approved".
  - **Tool annotations** (`agent.rs:187-199`): for every `controller.*` that `asks_on_real`, `readOnlyHint: false`, `idempotentHint: false` and `openWorldHint: true` (it acts on a machine outside OpenStation). `destructiveHint: true` for `controller.start`, `controller.motors`, `controller.load` and `controller.signal`.
  - Tool descriptions add: "On a real controller the user is always asked first."
  - The assistant and extensions use the same layer (ADR-013), so the rule covers all three.
- **Window (M6-c1b, on top of M4-c6's reworked Controller tab):**
  - Controller tab: a segmented **Virtual | Real** control in the ribbon's first group, and in the panel a "Real controller" card with address, user, password, *Keep the password* and **Connect**.
  - Connected state shows identity, RobotWare, mode, motors, exec, speed (with the remembered cap), PP and the controller's event log.
  - **Real indicator, not colour-only:**
    - a full-width red bar under the ribbon reading "REAL CONTROLLER {ctrl-name} at {address} - Start moves the real robot";
    - the status bar chip "REAL";
    - the window title gains " [REAL]";
    - the ribbon tab caption becomes "Controller (REAL)".
  - **Entering Real:** a modal that names the controller (identity, type, RobotWare, mode, motors) and has the speed field (default: the remembered cap, else 10 %), an unticked box "I understand that Start moves the real robot", and **Cancel** (default focus) / **Enter Real mode**. It sends `controller.mode mode=real confirm=true speed=N`.
  - The Start, Stop, PP and Speed buttons, and motors when supported, call the same `controller.*` commands in both modes.
  - The Load dialog (Real) lists the task's modules with "unload first" boxes and sends `controller.load unload=…`.
  - RMMP shows "Waiting for the FlexPendant to allow access…" with Cancel.
  - Requests run as background tasks (`spawn_task`, the prepare/execute split above) with progress; the window never blocks. Stop goes through `stop_now`, so it is never queued behind them.
  - The same window works for station, backup and `.ostation`: `controller.load` sends the station program, or the opened backup's program modules (`modules=` picks some).
  - All strings go in `i18n.rs` without the forbidden glyphs.
  - Window tests use M2-a5's headless harness (`ui::testkit::Headless`, S12) before falling back to screenshots.
- **CLI:** `--mock-controller` takes a netguard Controller permit for the life of the process, starts a `MockController` on 127.0.0.1, prints its address, and pre-fills the connect card. It is used for screenshots (`--demo-menu realmode`, `--demo-menu realconfirm`) and checklist dry runs.

### Alternatives rejected

- WinHTTP for RW6 plain HTTP:
  - it would need FFI in this crate or ai-core for every OS;
  - the house rule prefers own small code;
  - a std `TcpStream` reaches the LAN robot without the system proxy, which is correct for 192.168.x controllers;
  - WinHTTP adds nothing to RW6 digest over HTTP.
- `controller-comms` depending on `ai-core`: it would couple the robot protocol to the AI crate. A trait keeps the direction clean.
- A third-party HTTP, WebSocket, XML or MD5 crate: each part is small (MD5 about 120 lines, SHA-1 about 90, WebSocket about 350, XHTML scanner about 300), and the project already writes SHA-256, tar and deflate itself.
- JSON (`json=1`) for responses: events are XHTML-only (Fact 9), and one parser is simpler.
- Polling only: the acceptance asks to "stream execution state", and the documented channel is the WebSocket subscription. Polling stays as the fallback.

## Work packages

Order and waves (critic section 5, decisions D1, D6, D23, D25): M6-a1a, M6-a1b, M6-b1 in wave 1 (small-crate chain); M6-a2, then M4-c1, then M6-a3 in wave 2; M6-b2 right after M6-a3 (small-crate lane, any wave before M6-c2); M6-a4 in wave 13 (after REL-c2 and M8-3c1); M6-c1a, M6-c1b, M6-c2, M6-c3, M6-c4 in wave 21 (spine lane A1, after M5-c2). M8-3c1 (wave 9) adds the netguard check to the sockets M6-a1b to M6-a3 have already written (C22). Cargo manifests are merged one at a time (F22). "Small crates" below means the package builds only `controller-comms`, `controller-api` or `ai-core`, never `openstation-app`.

**What runs in CI (N1, N3).** `.github/workflows/ci.yml` runs `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build` and `cargo test --workspace --locked` on `ubuntu-latest`, `windows-latest` and `macos-latest`. Every unit and integration test named below runs there on all three systems (the mock and the client use only std sockets on 127.0.0.1), except the `WinHttpSession` test, which is `#[cfg(windows)]` and runs on `windows-latest` only. Not in CI: the live checklist (a real or RobotStudio controller), the certificate pin against a TLS server, the live mDNS browse, and the window screenshots (taken locally on the development PC). Before pushing, the cross-target clippy of D9 (`cargo clippy -p controller-comms --target x86_64-unknown-linux-gnu` and `--target aarch64-apple-darwin`) may be run on the development PC.

**M6-a1a - primitives, XHTML reader, errors (M, small crates).** Files: `hash.rs`, `form.rs`, `xhtml.rs`, `error.rs`, `lib.rs`. About 900 new lines.
- Steps: as in Approach ("Shared primitives": private modules with the `// Shared-primitive candidate: see docs/completion-plan.md (codec)` comment, unless `codec` exists by then). `RwsError` includes `Denied { why }` from the start (Network guard).
- Unit tests:
  - `md5_rfc1321_vectors`, `sha1_rfc3174_abc`, `sha256_abc` (expects `ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad`, the FIPS 180-4 "abc" value; already checked by the code `sha256.rs` is copied from), `base64_rfc4648_vectors` (the RFC 4648 section 10 vectors) and `base64_roundtrip`;
  - `form_keeps_dollar_slash_semicolon` (`modulepath=$HOME/a.mod` and `1=/rw/rapid/execution;ctrlexecstate` byte-exact as in the samples), `form_encodes_ampersand_equals_space_non_ascii`, `path_keeps_dollar_home`;
  - `ws_accept_rfc6455_sample` (SHA-1 and base64 together, Fact 55);
  - `xhtml_reads_documented_examples` (each Fact example document as a fixture string), `xhtml_tolerates_doc_typos`, `xhtml_status_code_and_msg`, `xhtml_every_prefix_is_a_doc_or_an_error` (every truncation of every fixture returns without panicking);
  - `error_messages_exact`.
- No engine command; no E2E (library only). Ends compiling and tested.

**M6-a1b - HTTP transport, digest, cookies, socket choke point (M, small crates).** Depends on M6-a1a. Files: `net.rs`, `http.rs`, `digest.rs`, `cookies.rs`. About 800 new lines.
- Steps: as in Approach (HTTP and transport; Authentication and cookies; Network guard: every socket through `net.rs`, gate a no-op until M8-3c1).
- Unit tests:
  - `digest_rfc7616_mufasa_md5` (expects `8ca523f5e9506fed4657c9700eebdbec`), `digest_rfc7616_mufasa_sha256` (expects `753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1`), `digest_picks_md5_from_two_challenges` (the RFC 7616 §3.9.1 challenge pair, `qop="auth, auth-int"`, `opaque` echoed), `digest_without_qop_rfc2617`, `digest_refuses_md5_sess`, `digest_uri_is_exact_request_target`;
  - `chunked_body_any_split`, `head_limits_refuse_oversize`, `head_every_prefix_is_a_head_or_an_error`, `keepalive_reconnects_once`;
  - `cookie_jar_from_set_cookie`;
  - `redacted_has_no_secret`;
  - `ipv6_only_refused`;
  - `only_net_rs_opens_sockets` (scans `src/` for `TcpStream::connect`, `TcpListener::bind`, `UdpSocket::bind`, `ToSocketAddrs` outside `net.rs`).
- No engine command; no E2E. Ends compiling and tested.

**M6-b1 - mock server (M, small crates), with a2.** Depends on M6-a1b. Files: `mock.rs`, fixtures as consts in `mock/fixtures.rs` (each with a comment naming the manual and revision). The listener goes through `net::listen_loopback`.
- Tests in `tests/rws6_mock.rs`:
  - `mock_challenges_then_sets_cookies`;
  - `mock_503_on_third_http_connection`, `mock_loadmod_needs_mastership`, `mock_start_needs_motors`, `mock_speedratio_auto_only`. These test invented mock behaviour (R15): the doc comment of each says so.
  - `mock_rmmp_pending_then_granted` (`set_rmmp(Pending)` then `Granted` through a test hook, `privilege` goes `pending modify` to `modify`);
  - each `Fault` has its own test.
  - `MockOptions` gains `rmmp: RmmpScript { GrantAfter(Duration) | DenyAfter(Duration) | NeverAnswer }`, the default being `GrantAfter(0)`.

**M6-a2 - typed RWS 6 client (L, small crates).** Depends on M6-a1b and M6-b1. Files: `dialect.rs` (Rw6), `client.rs`. About 1 400 new lines without tests (if it grows past 1 500, move RMMP, signals, event log, joints and base frame with their tests into a follow-up package before M6-a3).
- Tests in `tests/rws6_mock.rs`, one per endpoint:
  - `identity`, `system_version`, `panel_state`, `execution_state`, `tasks`, `modules`, `pointers`;
  - `upload_put`, `load_and_unload`, `mastership_guard_releases_on_drop`;
  - `rmmp_request_poll_cancel`, `register_remote`;
  - `reset_pp`, `pp_to_routine`, `start_form_fields_exact` (the mock asserts the six fields of Fact 24), `stop_modes`;
  - `speed_ratio_set_and_read`, `motors_on_off`;
  - `signals_paged_rel_next`, `set_signal_lvalue`, `elog_since`, `joints`, `base_frame`;
  - `logout_ends_session`, `retry_with_mastership_on_master_reject` (R2), `retcode_lookup_for_unknown_code`;
  - `pointers_motionpointer_begposition` (the documented typo is read), `pp_event_both_class_names` (`rap-pp-ev` and `rap-pcp-ev`);
  - `rmmp_granted_via_privilege`, `rmmp_denied_message`, `rmmp_cancelled_by_user` (R14);
  - `relogin_once_on_503_then_session_limit` (R19);
  - `load_verifies_module_listed` (R17: the mock drops the module silently, and `load_with` reports it);
  - `mastership_released_on_load_error` (the mock log shows `POST /rw/mastership/rapid?action=release` after a refused `loadmod`).
- Failure tests: `bad_password_message`, `silent_controller_times_out_message` (client timeout 300 ms), `refused_upload_message_has_controller_text`, `refused_load_message_has_name_code_description_msg`, `mastership_held_message`, `sessions_full_message`.

**M6-a3 - streaming, worker and the trait (M, small crates).** Depends on M6-a2 and M4-c1 (`controller-api`; D1). Files: `ws.rs`, `watch.rs`, `link.rs`, `controller.rs`, `Cargo.toml` (path dependency on `controller-api`). About 1 300 new lines. With the D1 fallback, `controller.rs` and `controller_trait_maps` move to M6-c1a and this package needs no M4-c1.
- Tests:
  - `ws_handshake_checks_accept`, `ws_refuses_masked_server_frame`, `ws_fragmented_text`, `ws_ping_pong`;
  - `watch_gets_exec_running_then_stopped` (start on the mock with run_ms 400);
  - `watch_falls_back_to_polling_when_ws_dropped`;
  - `link_disconnect_logs_out` (the mock log ends with `GET /logout 204`);
  - `link_never_blocks_caller_past_timeout`;
  - `stop_now_while_load_waits_for_rmmp` (mock `RmmpScript::NeverAnswer`, MANR: `controller.load` is in its RMMP wait. `stop_now` returns `Ok` within 500 ms, and the mock log shows `POST /rw/rapid/execution?action=stop 204` on a second connection while the RMMP request is still pending. The test fails if stop goes through the worker queue);
  - `keepalive_every_20s_when_idle` (scripted clock: `Rws` takes an `Instant` source in tests);
  - `controller_trait_maps` (in `src/controller.rs` tests: each `RobotController` method against the mock, `capabilities()` exactly as in the mapping table, `signals()` sorted from the paged list, `start(Step(_))` and `set_operating_mode` give `Unsupported`).

**M6-b2 - mock backed by a `RobotController` (S, small crates).** D21. Depends on M6-a3 and M6-b1 (and M4-c1; with the D1 fallback, the `MockRunner` trait of the fallback paragraph instead). Files: `mock/backend.rs`, `mock.rs` (routing through the backend, the pump thread, the `os-vtime` span, R20, R21), `watch.rs` (read `os-vtime` into the `vtime` field of `Event`, which M6-a3 leaves `None`), `controller.rs` (`virtual_time_s` and `Signal` events from it). About 400 new lines.
- Tests in `tests/rws6_mock.rs`, with a small fake `RobotController` written in the test (scripted: load records the modules, start emits three `Signal` events at 0.1, 0.25 and 0.4 s of virtual time and a stopped `State` at 0.5 s):
  - `backend_receives_uploaded_modules_as_program_source` (after `upload_and_load`, the fake saw the module text decoded from Latin-1);
  - `backend_program_error_is_rapid_syntax_error` (the fake's `load` returns kind `Program`: the client gets `SYS_CTRL_E_RAPID_SYNTAX_ERROR` with the fake's message);
  - `backend_signals_arrive_with_virtual_time` (through `RwsController::update`: three `ControllerEvent::Signal` with `virtual_time_s` 0.1, 0.25, 0.4, in order, then stopped at 0.5);
  - `scripted_backend_events_have_no_virtual_time` (the scripted mock sends no `os-vtime`; `virtual_time_s` stays `None`, as against a real controller).
- Ends compiling and tested; nothing in the app changes.

**M6-a4 - RWS 2.0 dialect and HTTPS session (M, small crates).** D23: in scope, later, [UNVERIFIED] until an OmniCore answers. Depends on M6-a2, M6-a3, M8-3c1 (netguard purpose), REL-c2 if approved (test file, F16) and the user's answer to Question 1. Files: `dialect.rs` (Rw7), `mock.rs` (Rw7 routes); `ai-core/src/winhttp.rs` (`WinHttpSession`, pin, flags, netguard check), `ai-core/Cargo.toml` (feature `Win32_Security_Cryptography`). The app-side wrapper (`impl controller_comms::Transport` for a newtype over `WinHttpSession`, the trust-on-first-use question) lands in M6-c1a and M6-c1b, so this package does not build the app.
- Tests:
  - `rws7_mock.rs`: `rw7_headers_versioned` (406/415 without them), `rw7_start_takes_edit_mastership`, `rw7_paths_for_every_operation`, `rw7_basic_refused_over_http`;
  - ai-core: `winhttp_session_keeps_connection` (local plain-HTTP server, in `tests/http_local.rs` after REL-c2, else `tests/winhttp_local.rs`; `#[cfg(windows)]`; it holds a Controller permit once netguard exists);
  - `crates/controller-comms/tests/net_denied.rs::connect_without_a_permit_is_denied`, if M8-3c1 has not added it (one `#[test]` in its own file).
  - The certificate pin against a TLS server stays [UNVERIFIED]. No TLS test server exists in the repository, and none was proven buildable on the development PC. A possible manual check (not tried): `New-SelfSignedCertificate` into `Cert:\CurrentUser\My`, which needs no admin, served by a small local TLS server. Whether that can be scripted without admin rights is itself unverified.

**M6-c1a - app: engine, store, host, agent rules (L, builds the app).** Depends on M6-a3, M4-c5 (host, `ControllerHandle`, `controlcmds.rs`, kinds), M4-d1 (`station_source`, D20), M8-3c1 (netguard permit; with its fallback, the gate closure), M8-3c3 (`with_store`, `ai.secrets()`, Redactor; D16) and, in spine order only, M5-c2. M6-a4 if it has landed (else `https://` addresses are refused as not built yet). About 1 400 new lines. Files:
- `controller.rs` (`ControllerStore` with `memory()` and `at(dir, &AiSettings)`, the prepare/execute split, the Real flag and speed cap, Redactor registration);
- `controller_host.rs` (`Hosted::Real(RwsController)`, `HostCmd::{Real, Connect, Disconnect}`, the kept permit, `RealView`);
- `controller_https.rs` (the `WinHttpSession` wrapper, Windows only; the refusal text elsewhere; only if M6-a4 landed);
- with the D1 fallback: `controller_rws.rs` (`RealController` and `controller_trait_maps`, moved from M6-a3);
- `api/controlcmds.rs`, `api/commands.rs` (specs with kinds; append-only registry, F7);
- `agent.rs` (hidden, `asks_on_real` from the kind, no preview for real, annotations, the run-time re-check; a structural change, never in the same wave as M8-4a2 or M8-5b2, F6);
- `hook.rs` (the `ControllerStore` field only; F4);
- `ui/tasks.rs` (the controller branch of `run_call_maybe_background`; F20);
- `mcpserve.rs`, `ui/aiwin.rs`, `assistant/session.rs` (route controller calls the same way; placed where the M8 lane does not touch these files, F17, F19);
- `main.rs` (`--mock-controller`), `i18n.rs`, `settings.rs` (nothing secret).

Unit tests:
- `controllers_json_roundtrip_has_no_password`, `store_is_memory_unless_given_a_path` (an `AppAutomation::default()` connect with `save=true` writes no file under the temp settings folder and no system credential: checked through `ControllerStore::memory()` having no file and its own `MemoryStore` holding the password), `store_at_uses_the_injected_secret_store` (`ControllerStore::at(tmp, &AiSettings::with_store(Some(tmp), store))`: the password is in `store`, not in `controllers.json`);
- `controller_password_is_registered_with_the_redactor` (after connect with a 12-character password, `Redactor::scrub` of a line containing it prints `••••`);
- `controller_specs_have_their_kind` (every `controller.*` spec has the kind in the table; before D15's field: `controller_actions_are_not_reading`), `asks_on_real_derives_from_kind`, `hidden_controller_commands_not_offered_as_tools`, `real_action_tool_annotations` (`readOnlyHint` false, `openWorldHint` true);
- `real_mode_needs_confirm`, `speed_cap_remembered_per_controller`;
- `start_refused_in_manual_with_message`;
- `load_refuses_non_latin1_with_line_col`, `load_params_refused_on_virtual` (`unload=` on Virtual gives the message);
- `connect_takes_and_disconnect_drops_the_controller_permit` (the test takes a permit only to start the mock and drops it; `controller.connect` then succeeds on its own permit; after `controller.disconnect`, a direct `controller_comms::Link::spawn` to the mock is `RwsError::Denied`. In its own test file `tests/controller_permit.rs` with one `#[test]`, because it asserts a denial);
- `controller_call_goes_to_background` (a pure `fn controller_in_background(name: &str, real: bool) -> bool` in `ui/tasks.rs`, beside `in_background`: true for every `controller.*` while Real and for `controller.connect` always, false for a Virtual `controller.state`; `run_call_maybe_background` uses it);
- glyph test passes.
- Ends compiling and tested headless; the window parts follow in M6-c1b.

**M6-c1b - app: Real mode in the window (M, builds the app).** Depends on M6-c1a, M4-c6 (reworked Controller tab), M2-a5 (`ui::testkit::Headless`). About 800 new lines. Files: `ui/controller.rs`, `ui/ribbon.rs` (menu entries are append-like, F9), `ui/realmode.rs` (confirm modal, banner, title, status chip), `ui/connect.rs` (connect card, trust-on-first-use question for HTTPS), the Load dialog, the RMMP wait card, `i18n.rs`, `ui/context.rs` DEMO_MENUS (`realmode`, `realconfirm`).
- Tests with `ui::testkit::Headless`: `real_indicator_is_not_colour_only` (banner text, status chip, title suffix and tab caption all present while Real), `enter_real_modal_defaults_to_cancel_and_needs_the_box` (Enter is disabled until the box is ticked; it issues `controller.mode mode=real confirm=true speed=N`), `virtual_real_switch_runs_engine_commands`, `load_dialog_sends_unload_list`. Glyph test covers the new strings.
- Screenshots `--demo-menu realconfirm` and `--demo-menu realmode` (local, development PC).
- Docs: USER_GUIDE (Real mode, connect, load, the indicator).

**M6-c2 - E2E and north-star on the mock (M, builds the app).** Depends on M6-c1a, M6-b2 (controller backend), M4-c5 (`vcbuild.rs`), M4-d1 and M4-d3 (north-star station files and `run_station`), and M7-a7 (`TRANSFER.txt`, `transfer_list`, `export_package`) for the package step (U8). The critic's waves place M7-a7 in wave 22, after this package's wave 21: either M7-a7 moves ahead of M6-c2 (its own dependencies M7-a1 to M7-a3 land by wave 6), or the `package=` parameter with `sc_m6_01_transfer_package_uploads` lands as the last commit of M6-c2 once M7-a7 is in. Files: `e2e/scenarios/SC-M6-01-real-controller-mock.md`, `SC-M6-02-real-controller-failures.md`, `SC-M6-03-north-star-on-mock.md`; `crates/openstation-app/tests/controller_rws.rs`; `api/controlcmds.rs` (`package=`). Every test holds a netguard Controller permit for its duration (it starts the mock itself).

```
SCENARIO SC-M6-01: Transfer and run on a (mock) real controller
  GIVEN  AppAutomation::new(AppState::demo()) (in-memory controller store); `program.sync` run first so AppState::rapid holds the program;
         MockController (Rw6, AUTO, motoron, run_ms 600) on 127.0.0.1:0; Ctx { settings: None }
  WHEN   controller.connect address=127.0.0.1:<port> user="Default User" password=robotics
         controller.mode mode=real confirm=true speed=10
         controller.load ; controller.pp to=main ; controller.start cycle=once
         controller.state wait=1 ; controller.stop ; controller.disconnect
  THEN   connect says the controller name and RobotWare 6.10.0100; speed ratio on the mock is 10;
         mock.files()["$home/<Module>.mod"] equals program::station_source(state) (D20) as Latin-1 bytes; mock.loaded("T_ROB1") contains <Module>;
         PP is main; state rows include "exec running" then "exec stopped" from WebSocket events (not "polling");
         mock log has POST …action=start 204, …action=stop 204, GET /logout 204; no password in any log line; mode is Virtual again
  AND (transfer package, U8; test sc_m6_01_transfer_package_uploads)
  GIVEN  the same station exported with archive::export_package (M7-a7) to a scratch folder; a fresh mock
  WHEN   controller.connect … ; controller.mode mode=real confirm=true speed=10 ; controller.load package=<folder> ; controller.disconnect
  THEN   for every (task, path) of backup::package::transfer_list(<folder>), in order: mock.files()["$home/<file>"] equals the package file
         byte for byte (CRLF, ISO 8859-1) and the mock log shows its PUT before its loadmod with modulepath=$HOME/<file>;
         mock.loaded(task) contains every listed module; a package whose OSBACKUP.txt robotware is newer than the mock's rwversion is refused
  TAGS:  M6 rws real-mode
SCENARIO SC-M6-02: Failures are actionable
  GIVEN  the same; one Fault per case
  WHEN   connect with Fault::BadPassword | Fault::Silent{"/rw/system"} with timeout=0.3 | controller.load with Fault::RefuseUpload |
         controller.load with Fault::RefuseLoad | controller.start after mock.set_panel("MANR","motoron")
  THEN   the exact messages of "Errors", written out in full in the scenario file so that "specified" has one source
         (address, 0.3 s, "Controller says: fileservice: write failed (mock)",
         "SYS_CTRL_E_RAPID_SYNTAX_ERROR (-1073442803): Operation not allowed due to syntax error(s). Controller says: rapid load: syntax error in module (mock)",
         "Start refused: the controller is in MANR (manual)…"); the app stays responsive and in its previous mode
  TAGS:  M6 rws failures
SCENARIO SC-M6-03: North-star programs through the mock, with the virtual controller behind it (D21)
  GIVEN  for PlasmaCut-01 and PickAndPlace-01: the station file e2e/northstar/<demo>/station.ostation (M4-d1, M4-d3);
         a VirtualController built for that station as M4-c5's host builds it (vcbuild.rs: the station builder, the
         station's I/O setup in BuiltProgram::options) at Pace::Max, placed behind MockController
         (MockBackend::Controller, Rw6, AUTO, motoron) on 127.0.0.1:0;
         the reference run program::run_station(state, &RunConfig::default(), &controls) (D20)
  WHEN   controller.connect … ; controller.mode mode=real confirm=true speed=100 ; controller.load ; controller.pp to=main ;
         controller.start cycle=once ; events collected through the host until "exec stopped" ; controller.disconnect
  THEN   the uploaded bytes equal program::station_source(state) as Latin-1; it loads, PP to main, starts and stops;
         the I/O trace received through the RWS client (ControllerEvent::Signal: name, value, virtual_time_s from os-vtime,
         compared as integer microseconds) equals the reference run's io_trace in order, value and time;
         the virtual time of the "exec stopped" event equals the reference cycle time; the final jointtarget read over RWS
         equals the reference final joints; all events came over the WebSocket, not by polling;
         the scenario file says that the timing comes from the mock-only os-vtime span (R20) and proves the transport path,
         not a real controller's timing
  TAGS:  M6 north-star
```

Test names in `crates/openstation-app/tests/controller_rws.rs`: `sc_m6_01_transfer_and_run_on_the_mock`, `sc_m6_01_transfer_package_uploads`, `sc_m6_02_failures_are_actionable`, `sc_m6_03_northstar_over_rws_same_trace_and_timing`. Because `controller-comms` never depends on `virtual-controller`, the virtual controller behind the mock exists only in these app tests (`docs/plan/m4-services.md`, "Mock-backed north-star (D21)").

- Also add MCP/assistant tests in `controller_rws.rs`:
  - `ai_cannot_see_connect_or_mode`;
  - `ai_start_on_real_always_asks_even_in_auto`;
  - `ai_state_on_real_runs_without_asking`;
  - `plan_refuses_controller_actions`;
  - `ai_real_action_refused_without_a_way_to_ask` (headless, `can_ask: false`: `controller.start` answers `ok: false` with the message, and no preview id is returned; the mock log has no `action=start`);
  - `ai_apply_cannot_run_real_action` (no preview exists to apply; a forged `apply id=` fails);
  - `ai_approval_void_after_reconnect` (approve, disconnect, connect a second mock, run: refused with "the controller changed since you approved");
  - `allow_rule_never_covers_a_real_action` (a saved allow rule matching `controller.*`, M8-2a7, still asks on Real).
- Verify through the launcher (`openstation.cmd smoke`, `doctor`).

**M6-c3 - checklist and docs (S, builds the app for its one test).** Depends on M6-c2. Files:
- `docs/LIVE_CONTROLLER_CHECKLIST.md` (below);
- decisions.md: a new ADR (next free number) "M6 RWS client" covering own HTTP/digest/WebSocket, the transport trait, `controller-comms` depending on `controller-api` (or the D1 fallback as built), the netguard `Controller` purpose with a session permit (or the gate fallback as built), the shared-primitive copies awaiting `codec` (D11), the mock in the binary and its controller backend with the mock-only `os-vtime` span (R20), the ai-core WinHTTP session and pinning, Stop on the second connection, and the Real-mode rules; a reference log of Facts 1-65 with URLs; R1-R21 as A-numbers;
- test `live_checklist_every_step_unverified` (in `crates/openstation-app/tests/controller_rws.rs`): `include_str!("../../../docs/LIVE_CONTROLLER_CHECKLIST.md")`. Every line that starts with a step number (`^\d+\. `) must end with `` `[UNVERIFIED]` ``, and there must be at least the 15 steps below. This closes acceptance box 3 with a test that fails when a step loses its mark or the file is missing;
- references.md: RWS: the two manual ids and URLs;
- milestone file status; roadmap row; progress; CHANGELOG; the CLAUDE.md status line.

**M6-c4 - discovery (S, builds the app; optional and last in its lane, D25).** It is in the milestone's Scope ("discover controller"), but it is not an acceptance box. Build it after M6-c3. Files: `controller-comms/src/discover.rs`, `controller-comms/src/net.rs` (`udp_multicast`, gated like the others), `api/controlcmds.rs`, `api/commands.rs`, `agent.rs` (hidden list), the `network_sites.rs` row (purpose Controller).
- Send one mDNS PTR query for `_http._tcp.local` to 224.0.0.251:5353 (Fact 13; check the RFC 6762 group and port and the packet format when building, see Fact 13's note). Collect answers for 2 s and keep instances whose names start with `RobotWebServices_` (R16), with their SRV host and port (the port is not always 80, Fact 13) and the A record (IPv4 only, Fact 12).
- Engine command `controller.discover seconds=` (kind Read, hidden from AI clients, takes a one-off Controller permit).
- Tests: `dns_packet_build_and_parse` on canned packets (CI, all three systems). The live check is [UNVERIFIED] and not in CI. Windows Defender Firewall may prompt on first use.

### docs/LIVE_CONTROLLER_CHECKLIST.md (content for M6-c3; every step stays `[UNVERIFIED]`)

0. Preconditions: the cell is safe and fenced, the operator is at the FlexPendant with the enabling device, and the robot path has been simulated in OpenStation. `[UNVERIFIED]`
1. Network: PC on the controller's service or LAN port; `controller.connect address=<ip>` reaches it. Record the IP, port and RobotWare version shown. `[UNVERIFIED]`
2. Sign-in with the site's UAS user; a wrong password gives the documented 401 message. `[UNVERIFIED]`
3. Identity and version: the RobotWare shown matches the FlexPendant's (checks R1). `[UNVERIFIED]`
4. Base frame (`controller.state`): compare it with the station's robot base (A32). `[UNVERIFIED]`
5. Enter Real: the confirmation appears; in AUTO the speed ratio drops to the chosen cap (check on the FlexPendant). `[UNVERIFIED]`
6. Load in AUTO (`controller.load`): a copy of the program as a new module name; it appears in the task's module list. Then `controller.load package=<folder>` of an exported transfer package (U8): every listed module appears. Note the path spelling and content type that worked (R5, R13). `[UNVERIFIED]`
7. Load in MANR: the RMMP request appears on the FlexPendant; grant and deny both behave, and OpenStation reads the outcome correctly (R9, R14). `[UNVERIFIED]`
8. PP to main: the FlexPendant shows PP at `main` (R2). `[UNVERIFIED]`
9. Signal mapping: each signal the program uses exists with the expected type (`controller.signals`); write a harmless test output and confirm it on the FlexPendant I/O window. `[UNVERIFIED]`
10. Dry run at low speed: speed 10 % or lower, AUTO, motors on, hand on the emergency stop; Start with cycle once; the PP and state stream in OpenStation (WebSocket, not "polling": R6). `[UNVERIFIED]`
11. Monitor: the event log rows match the FlexPendant's; the sampled robot pose follows the real robot. `[UNVERIFIED]`
12. Stop: `controller.stop` stops the robot; then quick stop (`mode=qstop`); Stop pressed while a load waits for RMMP still stops at once (second connection). `[UNVERIFIED]`
13. Disconnect: mastership is released (the FlexPendant can edit) and the session ends (`/logout`). `[UNVERIFIED]`
14. OmniCore only: HTTPS, the certificate fingerprint is asked once and pinned; edit-domain mastership (R11). `[UNVERIFIED]`

## Risks and what stays [UNVERIFIED]

- Every behaviour against a real IRC5 6.10 or an OmniCore stays [UNVERIFIED] until the checklist is run (R1-R12). The mock proves fidelity to the documented shapes only.
- The digest variant the controller really sends (R3) is a risk. The parser is tolerant and the error names the challenge's algorithm.
- Mastership on RW6 start/resetpp (R2): the retry handles both cases but costs one extra request when mastership is needed.
- Sessions leak if the app crashes (5 per IP, Fact 4). They expire after 5 minutes of inactivity (Fact 6). The message for 503 says so.
- HTTPS certificate pinning cannot be tested on the development PC or in CI (no TLS server). The RW7 WebSocket is not built; RW7 streams by polling. On macOS and Linux an OmniCore (HTTPS) address is refused in this version (D8).
- WinHTTP session reuse changes ai-core: regressions in the assistant's transport are possible. Keep `WinHttp` (per-request) unchanged and add `WinHttpSession` beside it.
- (Second pass) M6-c builds on M4-c5's host and command file, which do not exist yet. If M4-c5 changes shape, the Holder bullet says which four properties to keep. Do not build a second controller holder.
- (Reconciliation) netguard (M8-3c1) lands after M6-a1a to M6-a3. Until then the crate's sockets are unguarded; the `net.rs` choke point and the `only_net_rs_opens_sockets` test keep the later change to one file. If netguard is declined, the gate fallback applies.
- (Reconciliation) The package step of M6-c2 needs M7-a7, which the critic's waves place one wave later (M6-c2's package note).
- (Reconciliation) The north-star timing over RWS rests on the mock-only `os-vtime` span (R20): it proves that the client carries the virtual controller's trace and timing unchanged, not how a real controller times or reports a run.
- (Second pass) `stop_now` on a second connection is the documented two-HTTP-connection allowance (Fact 4). Whether a real controller answers a stop on the second connection while the first one is busy is [UNVERIFIED] (checklist step 12).
- (Second pass) A 204 from `loadmod` might hide syntax errors (R17). The module-list check catches a module that was not loaded, but not a module that loaded with errors.
- The north-star "on the mock" proves transfer, control and a faithful RWS path for the virtual controller's trace and timing, not RAPID execution on a real controller.

## Questions for the user

Pending decisions of record this brief is written for (each has its fallback paragraph above): D1 `controller-api` (blocking for M6-a3 as written), D6 `netguard` (blocking for nothing in M6; M8-3c1 applies it), D11 `codec` (nothing blocks; private copies meanwhile), D8 curl/`security`/`secret-tool` on macOS and Linux (affects only M6-a4's refusal text), D17 the `log` facade (affects only where `Link::traffic()` lines are written).

1. **May `ai-core`'s WinHTTP code gain a reusable session with self-signed certificate acceptance and pinning, so OmniCore (HTTPS) works?** D23 keeps OmniCore in scope as the later package M6-a4. It is still a cross-crate change and a new `windows-sys` feature, with no new crate. Recommendation: yes, when M6-a4 is scheduled. IRC5 (RW6) needs none of it. Blocking for M6-a4 only.
2. **OmniCore's self-signed certificate:** trust on first use, showing the SHA-256 fingerprint once and pinning it per controller, refusing if it changes? Recommendation: yes. Never turn verification off silently.
3. **Default reduced speed on entering Real mode.** Recommendation: 10 %, remembered per controller, and Start lowers a higher pendant value to the cap. Not blocking.
4. **Start only in automatic mode.** Manual-mode running needs hold-to-run on the FlexPendant. Recommendation: OpenStation refuses Start in MANR/MANF. Uploads in manual go through RMMP. Not blocking.
5. **A RobotStudio virtual controller for the live checklist.** A RobotStudio VC serves RWS on port 80 by default (Fact 11). If the user has RobotStudio, steps 1-13 could be run on a VC first, which would also settle A29. Recommendation: ask the user to run it once M6-c is done. Not blocking.
6. **Ship the mock in the binary (`--mock-controller`) for demos and dry runs?** Recommendation: yes. It is loopback-only and clearly labelled "mock". Not blocking.
7. **OmniCore on macOS and Linux.** With D8, ai-core's HTTPS there is the system `curl`. Should a later package wrap it for controllers (cookies passed as a header, the certificate pin compared after the first response), or is OmniCore on Windows enough for 0.1? Recommendation: Windows only for 0.1; revisit when an OmniCore user on another system appears. Not blocking.

Settled since the research (no longer asked): discovery is built, optional and last in its lane (D25); "the same flow against the mock RWS server" means the mock backed by the virtual controller asserting the same I/O trace and timing through the RWS client (D21; the brief's earlier recommendation, transfer and control only, was not taken).

## Reconciliation notes

- N1 (public repository): the target controller is described only as an IRC5 with RobotWare 6.10 (R1, Question 1); "here" became "the development PC"; no paths, names or private-file details remain.
- N3 (CI): new "What runs in CI" paragraph under Work packages: every test on ubuntu, windows and macos runners, the `WinHttpSession` test on Windows only; live checklist, TLS pin, live mDNS and screenshots stay outside CI.
- D1 / C2: the trait mapping is written for `controller-api`; a "Fallback without `controller-api`" paragraph moves `controller.rs` and `controller_trait_maps` to the app (`controller_rws.rs`, M6-c1a) and gives the mock a `MockRunner` trait.
- D6 / C22: new "Network guard" section: one socket choke point `net.rs` from M6-a1b, `RwsError::Denied`, purpose `Controller` with a session permit taken by `controller.connect` and dropped by disconnect, `--mock-controller` and `controller.discover` permits, test permits, a denial test alone in its file, the `network_sites.rs` rows, `WinHttpSession` checked with purpose Controller; gate-closure fallback.
- D8: M6-a4 builds HTTPS on Windows only; OmniCore addresses on macOS/Linux are refused with a plain message; fallback noted; new Question 7.
- D9: cross-target clippy of `controller-comms` named as an optional pre-push check.
- D11 / S1, S2, S4, S6, S7, S8: new "Shared primitives" section: private `hash.rs` and HTTP head/chunked parsing with the codec comment and standard vectors (RFC 4648 vectors test added), RandomState kept with a decisions note, the mock keeps its own server.
- D15 / C23 / S17: command table gained a kind column; `asks_on_real` derives from kind Controller; the kind also keeps controller actions out of `is_reading`, try-on-a-copy and allow rules; interim rule by name before the field lands.
- D16 / C6: `ControllerStore` uses `ai.secrets()` via `ControllerStore::at(dir, &AiSettings)` and its own `MemoryStore` by default; tests use `AiSettings::with_store`; the process-wide-store caveat was removed.
- C24 / S13: controller passwords are registered with `ai_core::secrets::Redactor`; traffic lines go through `Redactor::scrub`.
- D17: `controller-comms` has no logger; `Link::traffic()` feeds the app's logger.
- D20 / C25: uploaded station text is `program::station_source`; SC-M6-03's reference run is `program::run_station`.
- D21: new package M6-b2 (`MockBackend::Controller`), R20 (`os-vtime` mock extension), R21 (signal paths), `Event::vtime`, `signals()` in the mapping; SC-M6-03 rewritten to assert the same I/O trace, cycle time and final joints through the RWS client; old Question 6 removed.
- D23: M6-a4 kept as the later OmniCore package, [UNVERIFIED] until a controller answers; app wrapper moved to M6-c1a so M6-a4 builds small crates only.
- D25: M6-c4 marked optional and last in its lane; Question 5 removed.
- D28: `controller.mode`, `controller.log`, connection commands owned here; M4's names (`opmode`, `execlog`, `execlog.export`, `watch`, `wait`, `pace`, `restart`) used unchanged; `controller.signals`/`signal` distinguished from M4-a3's `io.*`.
- U8: `controller.load package=<folder>` through `backup::package::transfer_list`, the RobotWare-version refusal M7 assigns to M6, `RwsController::load_files`, SC-M6-01 package step `sc_m6_01_transfer_package_uploads`, checklist step 6 extended.
- F4 / F6 / F7 / F9 / F17 / F19 / F20 / F22: package file lists note the serial files (`hook.rs` one field, `agent.rs` structural, append-only registries, `ui/tasks.rs`, assistant and `mcpserve.rs` placement, manifests merged one at a time).
- F16: M6-a4's ai-core test goes into `tests/http_local.rs` after REL-c2, else `winhttp_local.rs`.
- S12: M6-c1b's window tests use `ui::testkit::Headless`.
- M4 reconciliation: `HostHandle` replaced by M4-c5's `ControllerHandle`; `Hosted::Real` added to M4's `Hosted`; trial copies refuse controller commands; window work sits on M4-c6.
- Packages re-cut: M6-a1 split into M6-a1a and M6-a1b (over 1 500 lines), M6-c1 split into M6-c1a (engine, headless) and M6-c1b (window); "M6-c1" in other briefs means both; each package states whether it builds the app.
