# The plan's decisions and working rules

**Read when:** starting any work package of [../completion-plan.md](../completion-plan.md), before its brief.
**Related:** the briefs in this folder (one per area) and [packages.tsv](packages.tsv) (every package, its dependencies and its status)

Written 2026-12-23. A brief must agree with every decision here; where a brief and this file differ, this file wins and the brief is corrected.

## Working rules for a package

1. **One package, one agent, one commit.** The agent works in its own git worktree with its own build folder, never in the main checkout. The package ends as exactly one commit `M<n>: <what>` that compiles and whose tests pass.
2. **Read first:** this file, then the package's brief in full, then the code. The brief names the files, the steps, the tests and the scenario ids. Where the code demands a different design, follow the code and record the deviation.
3. **Facts.** A RAPID rule, an RWS endpoint, robot data, a provider API or a file format is used only with the source the brief quotes. Anything else is an `// ASSUMPTION:` in the code and an entry for docs/decisions.md.
4. **Tests are run, and their real output is quoted.** What could not be run is [UNVERIFIED]. A test must be able to fail.
5. **House rules:** every feature has an engine command and the window runs through it; every command sets its `CmdKind`; one window for station, backup and `.ostation`; commands act on every selected item; UI strings go through `i18n.rs` without the glyphs the glyph test forbids; no `unwrap` / `expect` / `panic` on a path a user can reach; std threads only; no new third-party crate unless the brief lists it as approved.
6. **Shared files.** A package does not edit `docs/progress.md`, `CHANGELOG.md`, `docs/roadmap.md`, `CLAUDE.md`, `docs/milestones/`, `docs/USER_GUIDE.md`, `docs/decisions.md`, `docs/completion-plan.md` or `README.md`. It writes `docs/plan/notes/<package id>.md` with the changelog entry, the user-guide text, the decisions and assumptions, the progress entry with quoted output, the boxes it claims and the roadmap row. The integration step moves these into the docs and deletes the notes file, so no code comment points at `docs/plan/notes/`: a comment says what its reader needs and, for the full story, names "docs/decisions.md, package <id>". Scenario files in `e2e/scenarios/` are written by the package itself.
7. **Review.** A second agent that has not seen the author's reasoning reviews the commit against the brief and these rules; its findings are fixed before integration.
8. **Integration** into `main`, one package at a time: the whole test suite, clippy with warnings denied, the format check, the launcher's `smoke` and `doctor`, the privacy scan, the docs, then the push and the CI run on Windows, Linux and macOS. An acceptance box is ticked only here, with the output that was run.
9. **Public repository.** Nothing personal, nothing machine-specific and nothing from private cell files enters any file; no verbatim quotes of chat messages.
10. **Absolute paths only.** Every path given to a tool, a command or a script is absolute and inside the package's own checkout (or its scratch folder). A relative path in a file call of a script is resolved against the folder the agent was started in, which is the main checkout; one package rewrote a file there that way (with the same content, so nothing was lost). Code that is broken on purpose to show that a test can fail is changed and put back in the package's checkout, and the diff is read before the commit.
11. **Numbers on every system.** CI runs every test on Windows, Linux and macOS, and their C libraries round `sin`, `cos`, `atan2`, `powi` and their like differently in the last bits; so do two versions of one system and a debug and an optimized build. A test never compares a computed floating-point result with a stored value bit for bit, as text with all its digits, or through a hash: it compares within a tolerance that it states. Literals, their sums and products, square roots, and two results computed in the same test run may be compared exactly. The virtual controller's golden files have their own rule (the module comment of `crates/virtual-controller/tests/common/golden.rs`, docs/testing.md): a package uses that helper, does not write another, and blesses only on the machine that wrote the files (lead note L28).

## Decisions of record

**Approved by the user on 2026-12-23:** D1 (`controller-api`), D6 (`netguard`), D8 (system programs on macOS and Linux), D11 (`codec`), D12 (`fuzzkit` and `libfuzzer-sys` for CI-only fuzzing) and D17 (the `log` facade). Where a decision below still reads "pending the user's OK", it is approved and its fallback no longer applies.

**The licensing rule (user, 2026-12-23):** everything used to create OpenStation is free for commercial use or written by the project: linked code, embedded data and fonts, and the tools and libraries the build needs. A package adds nothing whose licence text has not been read for that; the audit and the list of recorded exceptions are in [licences.md](licences.md) once written.

These settle the conflicts and gaps a critic found when it compared the briefs. A brief must agree with every decision here. "Pending the user's OK" means: write the brief for the decision as stated, and keep the fallback as a short, clearly marked alternative so the work can switch without a redesign.

### New facts since the briefs were researched

- N1. A GitHub remote exists now: https://github.com/sinajhrm/OpenStation . It will be public. CI on Windows, Linux and macOS is therefore available; the history is published as one clean commit (decided by the user). Everything committed is world-readable: no names, paths, addresses or anything from the user's private cell files, and no verbatim quotes of the user's chat messages, may enter any file.
- N2. Licence texts LICENSE-MIT and LICENSE-APACHE are added at the root with the copyright holder "The OpenStation Authors" (decided by the user).
- N3. Because CI exists, "[UNVERIFIED] until a remote exists" items can now be verified by CI runs. A brief should say which of its checks run in CI and on which system.

### Architecture

- D1. `controller-api`: a new zero-dependency crate holding the `RobotController` trait and its vocabulary; implemented by `virtual-controller` and by the RWS client in `controller-comms`. Pending the user's OK. Fallback: the trait lives in `virtual-controller` and the RWS adapter in the app.
- D2. One serial order for everything that edits `crates/virtual-controller/src/exec.rs`: M3-c1, M3-c2, M3-c3, M3-c4, M3-c6, M4-a1, M4-c2 (golden capture, then the resumable machine with an explicit stack), M4-c3, M4-a2, M4-b1, M4-c4, (M3-c5 only if later approved). M4-a2 and M4-b1 are written ON the machine: a wait is a `Blocked` state of the machine, a TRAP is a pushed frame, never a nested `run_routine`.
- D3. I/O, wait and interrupt instructions stay VC-side: neutral core modules (`io.rs`, `interrupts.rs`, `faults.rs`) and all RAPID spelling in one file (`rapid_sys.rs`), following ADR-006's precedent. No `program-ir` change now; the ADR entry names the neutral IR kinds a second frontend would need.
- D4. Robot descriptions (the catalogue of verified models) and the generated link shells live in `station-model`; `kine` builds its model from a description. `station_model::robots` exposes both `shells(desc) -> [Mesh; 7]` and `shell_pieces(desc) -> [Vec<Mesh>; 7]` (the convex pieces); collisions use `shell_pieces`.
- D5. One BVH, in `station-model`, cached on `Mesh`, with ray, AABB and nearest queries. Picking and collisions both use it. No second BVH in `kine`, no separate mesh cache.
- D6. `netguard`: a new std-only crate through which every socket, listener, HTTP call and child-process network tool passes, so tests can count or deny them. Plus an explicit "Use the assistant" switch, default off; an existing `ai.json` with providers loads as on. Pending the user's OK for the crate. Fallback: a module in `ai-core` and a gate callback handed to `controller-comms`. netguard lands in the middle of the program (not first): when it lands it guards every site already written, and every later brief names its purpose (Controller, SignIn, PythonSetup, McpClient, Spawn ...).
- D7. Managed Python: OpenStation itself (not the launcher) downloads a pinned, hash-checked `uv`; the network is used only when the user clicks Install or Update or approves an extension's libraries; routine starts are forced offline.
- D8. macOS and Linux: HTTPS through the system `curl` program and keys through `security` (macOS) and `secret-tool` (Linux), in place of ADR-013's planned crates. Pending the user's OK. Fallback: ADR-013 as written (ureq + rustls + rustls-platform-verifier, keyring), verified only in CI.
- D9. `rustup target add x86_64-unknown-linux-gnu aarch64-apple-darwin` is allowed, for cross-target clippy on this PC before pushing.
- D10. `automation-api` gains additive variants (display, snap, place-on-ray ops and probes) as an addendum to ADR-002.
- D11. Shared primitives. Target design: one zero-dependency crate `codec` (sha256, sha1, md5, hmac-sha256, crc32, hex, base64 standard and url-safe, HTTP/1.1 head and chunked parsing). Pending the user's OK. Until it is decided, a package that needs a primitive writes it as a small private module in its own crate, pinned by the standard test vectors (RFC 1321, RFC 3174, RFC 4231, FIPS 180-4 examples, CRC-32 check value 0xCBF43926), with a one-line comment `// Shared-primitive candidate: see docs/completion-plan.md (codec)`. The packages ENG-2a, ENG-2b and ENG-2c move them (brief: [eng-2.md](eng-2.md)); after ENG-2a a package that needs one of these primitives takes it from `codec`, through its crate's door module where there is one, and writes no new copy.
- D12. Fuzzing: a dev-only crate `fuzzkit` (no dependencies) holds the generic engine (RNG, mutators, minimiser, child-process runner) shared by M1-a2 and the release malformed-input tests; the RAPID oracle stays in rapid-core's tests. Pending the user's OK. Fallback: the engine in `crates/rapid-core/tests/fuzz/` and a copied helper per crate. cargo-fuzz targets (libfuzzer-sys, licence "(MIT OR Apache-2.0) AND NCSA") live in their own workspaces and run only in CI: pending the user's OK for the licence.
- D13. One process-tree helper: `crates/openstation-app/src/procjob.rs` (a Windows job object per child process, `SAFETY` notes, one decisions entry), created by the first package that needs it and reused by extensions, stdio MCP servers and source-mode runs.
- D14. One event bus: `crates/openstation-app/src/events.rs`, created by M8-5b2, whose `EventKind` covers both the hook events and the extension `@on(...)` events; the SDK's names map onto it.
- D15. `api::Spec` gains an explicit `kind` (Read, Edit, Setting, File, Controller). `is_reading`, try-on-a-copy, extension access, saved allow rules and "always ask on a real controller" all derive from it.
- D16. Secrets in tests: one API, `AiSettings::with_store(folder, store)` plus `keys_in_memory()`; no test reaches the real OS store. Redaction: `ai_core::secrets::Redactor::scrub` is the base; the diagnostics redaction calls it first; one `SECRET_KEYS` list.
- D17. Logging: the `log` facade with OpenStation's own logger (one file per run, redacted), in place of `tracing` named in conventions.md. Pending the user's OK. It is needed only from REL-a1.
- D18. Golden files: `OPENSTATION_BLESS=1` is the repository's convention (docs/testing.md is updated to name it); a small `compare_or_bless(path, text)` helper per test crate prints the first differing line.
- D19. `.ostation` format versions are allocated at integration: a package that changes the format re-reads `VERSION` and takes the highest plus one. The first to land (M2-d3) also fixes `archive.rs` writing `VERSION` for version-4 content.
- D20. One station-run entry point: `program::run_station(state, RunConfig, controls)` and `station_source` (M4-d1); `AppAutomation::simulate_with`, the hook, the window and `vcbuild.rs` call it, so headless and window logs come from the same code.
- D21. The mock RWS server can be backed by any `RobotController` (so the virtual controller can sit behind it); the north-star flow over RWS then asserts the same I/O trace and timing through the RWS client.
- D22. RSA signature checks of ID tokens (M8-3a6) are built only if the provider's documentation requires the client to verify the signature when the token comes straight from the token endpoint over TLS; otherwise TLS validation is used as OpenID Connect Core allows, and the brief quotes the rule.

### Scope

- D23. OmniCore (RWS for RobotWare 7) is in M6's scope and stays in the plan as a later package (M6-a4) built from the documented shapes; it is marked [UNVERIFIED] until a controller answers.
- D24. Kept out (not asked for by any milestone): VelSet and PathAccLim modelling; modelling SingArea \Wrist (it is recorded and run as \Off, with a note); `ai.mcp.import`; a system clipboard on macOS/Linux (ADR-012 stands). Kept in: live collision highlight during jog and playback (it is the scope's on-contact highlight); the automatic collision check after a station simulation.
- D25. Optional and last in their lanes: STEP surfaces of revolution and linear extrusion (M2-c4); the Claude Platform on AWS and bedrock-mantle presets; controller discovery over mDNS (M6-c4).
- D26. Fly-by zones on joint moves (M3-c6) are built before the north-star golden files are captured; mixed joint/linear corners stay stop points with a note.
- D27. The existing orientation optimizer and process templates stay (the user asked for them); docs/charter.md's deferred list is reworded to match.

### Ownership (names and ids)

- D28. Engine command names belong to the package that owns the feature: `display.set|global|list|show-only` (M2-a2), `snap.mode`, `target.snap` (M2-a3), `station.robotware` (M2-a4), `path.teach` (M2-a7), `playback.seek|play|pause|rewind` (M2-a8: viewport playback of the last run), `sim.stop run=`, `sim.expect` (Simulations manager and checks), `io.signal.add|edit|delete` and `io.*` (M4-a3), `controller.*` including `controller.execlog` for the execution log (M4-c5), `controller.log` for a real controller's event log (M6), `collision.*` (M3-b4), `ai.context` (M8-2a7; `/context` maps to it). M8-ev2 only rewires UI to these and adds commands for actions nobody owns; it never invents a second name.
- D29. Chat history (index, search, rename, fork, edit and resend, station link, export with fork origin) is owned by M8-5a4. M8-2a8 keeps only per-chat instructions and the aliases `ai.chat.new` and `ai.provider.test`. Edit and resend forks into a new chat and opens it; the original is untouched.
- D30. Scenario ids: release SC-M0-02 (first run) and SC-M0-03 (diagnostics and crash report); xplat SC-M0-04 (launchers) and SC-M0-05 (system.info); m2-robots SC-M2-21; m2-step SC-M2-22 and SC-M2-23; m8-s2 SC-M8-03 (fallback); m8-s3-clouds SC-M8-04; m8-s5-extras SC-M8-05..08; m8-s3-oauth SC-M8-09; m8-s6-everywhere SC-M8-10..13; m8-s4-ext SC-M8-20..22; xplat SC-M8-30. The SC-M7-19 test is named `sc_m7_19_northstar_backup_wipe_restore_runs_hash_identical`.
- D31. One span stripper, public in rapid-core (`rapid_core::ast::normalize`), written by M1-a1 (M5-a1 is folded into it). One instruction-signature table, generated by M1-a4 from the RobotWare 6 manual; M5-b1 is palette metadata on top of it.

### Uncovered items assigned

- U1, U2 (the two M8 live checks): a new brief `docs/plan/m8-live.md`.
- U3 (M8 "DoD per CLAUDE.md for every stage"): a new package M8-ev4 in m8-s6-everywhere: per stage, the test levels of testing.md, clippy and fmt, no unwrap/expect on user paths, docs, with the evidence listed.
- U4 (headless `view`): a new package M8-2a11 in m8-s2: an offscreen render (wgpu to a texture, no window) for `view` under `--mcp --headless` and `--serve`, with a test that compares against the window's picture within a tolerance.
- U5 (a debugger can attach to an extension): a step in M8-4c2.
- U6 (`@module:Name` attachments): M8-2a7, with a test in the SC-M8-02 suite.
- U7 (`ai.provider.test`): M8-2a8.
- U8 (transfer package uploaded through RWS): M6-c2 uploads the layout M7-a7 writes; both briefs name the same files.
- U9 (every feature has a green E2E scenario): a new package REL-a8 in release: audit the roadmap's feature table against every built feature and write the missing scenarios.
- U10 (all error paths give actionable messages): REL-a4 also audits engine command errors, background-task failures and window error paths.
- U11 ("Station load under 1 s"): a new package M2-b6 in m2-perf: measure station load on the sample stations and the 1M-triangle station, then fix what misses.

### Waves

The order is computed from the dependencies in `packages.tsv` (see [../completion-plan.md](../completion-plan.md)). On this PC at most two packages that build the app run at once; core-crate packages run beside them.

## Lead notes (cross-brief points decided after the reconciliation)

The 21 briefs were reconciled in parallel, so each agent could only edit its own brief. These points were reported as still inconsistent ACROSS briefs. They are decided here. A brief named under a point must be brought in line with it.

L1. CI files. M1-a3 creates `.github/workflows/nightly.yml` (the stable-fuzz row, and the cargo-fuzz rows if the licence is approved). M1-a5 adds the bench job to `ci.yml`. REL-b3 EXTENDS these files and never recreates them. REL-a3 (all parts) depends on M1-a2a: the generic fuzz engine is the dev-only crate `crates/fuzzkit` (modules rng, bytes, ddmin, guard::run_guarded, pool, crash, cli), not `rapid-core/tests/fuzz/`.
   Briefs: release.

L2. `api::Spec` kind. A new small package ENG-1 (defined in docs/completion-plan.md, run first in the app lane) adds `pub enum CmdKind { Read, Edit, Setting, File, Controller }` and the field `kind: CmdKind` on `api::Spec` (the type is NOT named `Kind`: the parameter-kind enum has that name), sets it on every existing command, and derives `agent::is_reading`, try-on-a-copy and the always-ask rules from it. Every later package sets `kind` on the commands it adds. No brief keeps an "interim exclusion list".
   Briefs: m8-s6-everywhere (M8-ev1 checks every command has a deliberate kind), and any brief that says "until the field exists".

L3. VelSet and PathAccLim (and SingArea \Wrist): the instruction is accepted, recorded in the run log with a note, and the run goes on at the defaults. It is never a fatal "not supported" error.

L4. Signatures and the stripper. M5-b1 uses M1-a4's public types (`BuiltinSignature`, `SignatureParam`, `SigMode`, `rw6_signature(s)`) and the generator's `--tsv` dump; it declares no `SigParam` / `InstrSig` / `Access` types of its own and has no second PDF script. Palette rows the generated table lacks are added as OVERRIDES in `gen_rw6_signatures.py`. M5-a1 does not exist as a package: `rapid_core::ast::normalize::{strip_spans, normalized}` comes from M1-a1, and M5-a3 / M5-c1 depend on M1-a1.
   Briefs: m5-visual.

L5. The mock RWS server backed by the virtual controller (D21) is NOT withdrawn. SC-M6-03 runs the north-star programs through the RWS client against the mock backed by a `RobotController` (the virtual controller) and asserts the I/O trace and the timing. Because no documented RWS event carries a time stamp, the timing is read from an OpenStation-only `<span class="os-vtime">` that only the mock sends; the scenario says plainly that this proves the transport path, not a real controller's timing. M4-e1 depends on M4-c6 (the Controller tab) as well as M4-c5.
   Briefs: northstar.

L6. Transfer package. M7-a7 owns the engine command `export.package` and lands before M6-c2. M6-c2 adds `controller.load package=<folder>` over `backup::package::transfer_list` and the package step of SC-M6-01. M8-ev2's table cites M7-a7 for `export.package`.
   Briefs: m8-s6-everywhere.

L7. Sign-in code in ai-core. M8-3b-2 creates the named `Helpers` struct and the single sign-in step `auth::apply(p, &mut HttpRequest, &AuthCtx)`; M8-3a4 only adds its `oauth` field and the OAuth arm. `crypto.rs` is crate-private (`mod crypto`, `pub(crate)` functions), per D11. The OAuth error type is `oauth::OAuthError`, and M8-3a4 writes its `From` mapping into `auth::SignInError`. M8-3a6 (the signature check) comes before M8-3a5 in the chain, and is built only if D22's condition holds.
   Briefs: m8-s3-oauth.

L8. netguard (M8-3c1). Its `Purpose` enum has a `Spawn` variant for local child processes that open no connection (curl --version, security, secret-tool, token helper commands use `TokenHelper`). When it lands it guards the sites already written by other packages, including the one place that starts a program for credentials, `process::run` in `ai-core/src/auth/process.rs` (purpose TokenHelper; since M8-3b-5c there is no other: `SystemEnv::run` and the Azure CLI source go through it), and `auth::token_request` (purpose SignIn), with rows in the source-scan list. `ai.auth.check` joins the commands refused while "Use the assistant" is off. The Controller permit has a session form that `controller.connect` keeps and `controller.disconnect` drops. Under D8 no HTTPS crate is added for macOS/Linux, so the source-scan's crate check has no `ureq` exception unless D8's fallback is taken.
   Briefs: m8-s6-everywhere.

L9. Order of the secrets work: M8-3b-2, then M8-3a4, then M8-3c3 (the test-safe store `with_store` / `keys_in_memory` and the Redactor: it lands BEFORE the stage 5 packages), then M8-3c1, then REL-c3. If a stage 5 package is somehow started before M8-3c3, it adds `with_store` and `keys_in_memory` with M8-3c3's exact signatures.

L10. Opt-in tests of the real OS key store stay allowed behind `OPENSTATION_TEST_CREDENTIALS=1`: they never run by default and run only in dedicated CI jobs. D16 forbids only default test runs from touching the real store.

L11. docs/testing.md now names `OPENSTATION_BLESS=1` (the lead edits the file); no package needs to.

L12. M8-live-1, M8-live-2a and M8-live-2b may run as soon as their dependencies allow (they do not have to wait for the last wave). M8-live-2b and M8-live-3 need the user's consent and presence.

L13. In chains inside one lane, M8-5a4 (chat history) comes before M8-5a3 (slash commands).

L14. Command kinds as built by ENG-1 stand: `simulate` and the commands that move the station's robot are `CmdKind::Controller`, not `Read`. A read-only helper (a subagent, M8-5b1) works on a trial copy of the station, so it may run every `Read` command and, by name, the two commands that run the virtual controller without changing the station: `simulate` and `reach.check`. The helper for that rule lives beside `agent::is_reading`; `is_reading` itself stays `kind == Read`. A brief's test that expects `simulate` to count as reading is corrected to this.

L16 (D32). Smooth on every platform (user, 2026-12-23). A performance budget is checked on every platform CI can run. For the 1M-triangle box (M2-b5): frame times on the optimized build with vsync off on a real GPU, and a budget for the per-frame CPU work that runs as a test on Windows, Linux and macOS. What only a real machine can show stays [UNVERIFIED] for that platform. Code must not take a slower path on one platform without a recorded reason.

L17. Linux display backends (user, 2026-12-23: keeping Wayland must not stop OpenStation running on any common Linux system). The one Linux build carries both Wayland and X11; the windowing library picks Wayland when the session offers it and X11 otherwise (winit 0.30.13, `platform_impl/linux/mod.rs`), and does not fall back by itself. So the Linux packages (REL-c4, REL-b2, REL-c5) add: when the first choice fails to start and the other display is offered, OpenStation tries the other and says so; a flag `--display x11|wayland` and a setting force one; `doctor` and `system.info` show the one in use; the package depends on the run-time libraries of both. No question at install time. CI runs the smoke under X11 (Xvfb); a Wayland run needs a headless compositor and stays [UNVERIFIED] until one runs in CI.

L15. The planning-time target of M3-c1 (at most twice the old planner) is read per sample. Paths that the new caps make slower (more samples, near-stops at sharp corners) may take longer in total; the measured worst case is 24 ms for a 200-segment path.

L18. ID-token audiences (the point M8-3a1 left open). OpenStation trusts no audience but its own client id: `check_claims` refuses an ID token whose `aud` lists anything else, and when `azp` is present it must equal the client id. A profile may name further trusted audiences only with the provider's documentation as the source. M8-3a5 builds this; it reads OpenID Connect Core §3.1.3.7 steps 3 to 5 from the published text and quotes them in its notes. (The token type and the failed random draw, M8-3a1's other two points, were settled by M8-3a2: a type other than bearer is refused, and `OAuthError::Local` carries a failure on this computer.)

L19. Pages of `STATEMENT_ROWS` (M5-b1). The page of a statement row is the page its Syntax block starts on, the rule `BuiltinSignature::page` follows for every form (RAISE 582, RETURN 626), not the first page of the manual's section.

L20. Test-only crate edges. A small crate may name another workspace crate under `[dev-dependencies]` when a brief asks its tests for it and nothing under `src/` uses it. The first case is `virtual-controller` → `rapid-core` (M3-c3), so that the engine's tests can run files of the RAPID corpus. "The engine takes IR only" is a rule about `src/`. Each such edge gets a line in `docs/decisions.md` and in the crate map of `docs/architecture.md`.

L21. CI actions. Workflows use `actions/checkout@v7`, `dtolnay/rust-toolchain@stable` and `actions/cache@v6`, and nothing else without a licence check recorded in `docs/plan/licences.md` (`Swatinem/rust-cache` is LGPL-3.0 and is not used). A package that adds a CI job copies the cache step of the `check` job as it is.

L22. The shape of CI since the fourth run (2026-12-23), which ended on Linux with "No space left on device" while the build folder was being packed for the cache. (1) Only cargo's downloads are cached, never a build folder. (2) Every job builds with `CARGO_INCREMENTAL=0` and line-table debug information. (3) There is no `e2e-smoke` (`app-smoke`) job any more: the app smoke run is the last steps of the `check` job, on the program that job built. Where a brief says "add a step to the `e2e-smoke` job", add it after the "App smoke run" steps of `check`. (4) A new test binary of the app links the whole app; a package that adds many of them watches the runner's disk, and one test file with many tests is preferred over many files.

L23. The triangle BVH as built (M3-b1a): `station_model::bvh::Bvh` with `build`, `node_count`, `query_aabb` and `for_each_near(start_best, bound, visit)`, cached on a mesh through `Mesh::bvh()` and `Mesh::bvh_if_built()`. Where a brief shows an older signature (m2-perf section 2: `for_each_near` without `start_best`, a public `Node`), the built one stands. The ray query with its bit-identical rule is still M2-b2's to add. The collision shapes over it are `kine::collide` (M3-b1b).

L24. The planner defect M3-a3 found (the tool's angular acceleration near a reversal, up to 1.94 times the planning value) is fixed by the new package M3-c10 after M3-c6; M3's limits box is ticked there, not before, and M3-a2's golden trajectories are blessed after it. The exception is not put to the user as something to accept.

L25. Copies of shared primitives that ENG-2a found outside its files: `mcp/src/b64.rs`, `backup/src/sha256.rs`, the PNG checksums in the app's `shot.rs`, and a Base64 test helper in `station-model/src/import.rs`. ENG-2c takes all four. `codec::base64` has two standard decoders because the old copies differed: `decode` (strict: padding required, unused bits zero) and `decode_lenient` (padding optional); a new caller takes the strict one unless a protocol says otherwise.

L26. The cost of the execution log (M4-c3), for M4-c5 to settle. On real programs the resumable machine and the log together cost about 5 % (the lead's measurement at integration with the optimized program: open and simulate of a backup program of 3 001.6 s of robot time went from about 0.95 s to about 1.00 s; a short program showed no difference). On a pure logic loop the log costs about 25 % more per interpreted instruction, and a kept report can hold up to about 56 MB of statement records at the default cap of one million. M4-c5 decides with a measurement on the largest programs available: a lower cap, or no statement records, for background and replayed runs (the Simulations manager keeps several reports), and the default for a run the user watches. Speed is a standing wish of the user; a run that the user does not step through must not pay for records nobody reads.

L27. When two packages built side by side meet in one module (the wording of package refusals: M7-a1 and REL-a3a; a limited program run: M8-3b-5a and M8-3b-7), the integrator keeps both working on main first, with the smallest change, and a follow-up package makes them one where two mechanisms are left (M8-3b-5c). A package's lead note names the other packages working in the same crate, so that each keeps its edits small and local.

L28. The virtual controller's golden files across machines (decisions.md, "Golden files across machines", 2026-12-24). The files are held exactly on the machine that wrote them, in a debug build, and closely everywhere else (0.002 plus 0.1 % of a number; a trace by its length and its per-axis summary; of a singularity minimum the distance, not the time). For packages that touch the engine: (1) a package that must not move anything shows it by the exact hold on the development PC, where the lanes run; nothing has to be set, and the integrator runs with `OPENSTATION_GOLDEN_EXACT=1`. (2) A new unit test of `exec.rs` or a new golden program is blessed in the package's lane (a debug build; the lanes are on the machine that wrote the files), and the package says which engine wrote it. (3) A golden file written before the summaries existed (a branch older than the change) is written again at integration; the difference must be the added summary lines and nothing else. (4) Where the briefs speak of byte-identical logs or equal hashes (m4-services, m4-signals-interrupts, the north-star goldens, M7's hashes), that holds between two runs on one machine and one build kind: headless against the window, one cut of the time against another. Across systems the comparison is within a tolerance, or of what does not pass through the C library (the order and the text of the records, integer microseconds only where no time sits on the edge of a microsecond); a test that compares canonical logs across systems byte for byte will fail one day. (5) M3-c11 makes the time of a held singularity minimum the first moment it is reached; after it the close hold compares those times again. (6) M4-c6 ends a deep recursion of functions in expressions with its error in a debug build too (M4-c2's finding).
