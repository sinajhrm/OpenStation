# Completion plan — what is left and how it gets done

**Read when:** deciding what to work on next across milestones; starting any work package named here.
**Related:** [roadmap.md](roadmap.md) · [progress.md](progress.md) · [charter.md](charter.md) · [plan/README.md](plan/README.md) (decisions and working rules) · [plan/packages.tsv](plan/packages.tsv) (every package)

Written 2026-12-23, when the user asked for a plan to finish every milestone, then research into the best way to do it, then the work itself.

## How the plan is organised

- **This file** is the index: what is open, what needs a person, the package groups and the order.
- **[plan/README.md](plan/README.md)** holds the decisions every brief must follow and the working rules for a package. Read it before a brief.
- **One brief per area** in `docs/plan/`: what exists (file and line), what is missing, the facts with their sources, the chosen approach, and each package's files, tests and scenario ids. Each brief was written by a researcher, re-checked by a second agent against its sources (about 480 facts confirmed, about 160 corrected), compared with the others by a critic, and then brought in line with the decisions.
- **[plan/packages.tsv](plan/packages.tsv)** lists all 220 packages with their brief, whether they build the app, their size, what they depend on and their status (`open`, `running`, `done`, `optional`, `with-user`). A package is ready when everything it depends on is `done`.

## Where we stand (2026-12-24)

- Tests on `main` after round 11: 3 087 passed, 0 failed, 98 test binaries (Windows, with the virtual controller's golden files held exactly; commit `2bc13c0`; the steps in between: 2 934 passed with REL-c3a, 2 987 with M4-c4, 3 022 with M4-a3a and M4-a3b, 3 025 with the lead's repairs `8a317a4`; the optimized close hold of `virtual-controller` and `kine`: 583 passed, 215 golden comparisons, the widest 2.5 % of the tolerance); CI: run 51587021362 (commit `5c6d9dd`: the first four packages and the repairs) green on Windows (3 025 tests), Linux (3 016) and macOS (3 016), in the credential-store job and in the benchmark job; the CI run of commit `2bc13c0` (all twelve): run 51592779447 green on Windows (3 087 tests), Linux (3 078) and macOS (3 078), 98 test binaries on each, 0 failed, in the credential-store job and in the benchmark job; 3 136 passed with M8-2a5b, M8-2a8 and M8-2a9, brought onto main after the round's cut
- Tests on `main` after round 10: 2 914 passed, 0 failed, 95 test binaries (Windows, with the virtual controller's golden files held exactly; commit `858d2ce`; the steps in between: 2 801 passed with M3-b4a and M2-b4, 2 832 with ENG-2e and M8-3a5, 2 852 with M8-4a1, 2 887 with M8-2a6a and REL-c2; the optimized close hold of `virtual-controller` and `kine` with ENG-2e: 523 passed, 0 failed); CI: run 51574090562 (commit `858d2ce`, all nine packages) green on Windows (2 914 tests), Linux (2 904) and macOS (2 904), in the credential-store job and in the benchmark job; run 51571529713 (commit `8d2d956`) started no job, because the private repository's allowance for GitHub Actions was used up, and was cancelled once the user made the repository public.
- Tests on `main` after round 9: 2 767 passed, 0 failed, 90 test binaries (Windows, with the virtual controller's golden files held exactly; 2 713 passed, 89 binaries with its first six packages; the optimized close hold of `virtual-controller` and `kine`: 523 passed, 0 failed); CI: run 51560145724 (the first six packages) green on Linux (2 700 tests) and Windows (2 713), in the credential-store job and in the benchmark job; macOS was given no runner (the job was cancelled after 15 minutes in the queue and no step ran), which alone marks the run failed; run 51564723288 (commit `95546e9`, which also holds M3-b4a and M2-b4): green on Windows (2 801 tests), Linux (2 788) and macOS (2 788), in the credential-store job and in the benchmark job (the first run with ENG-2d, M7-a5 and M8-2a5a). Tests on `main` after round 8: 2 518 passed, 0 failed, 0 ignored, 79 suites (Windows, with the virtual controller's golden files held exactly; the optimized close hold of `virtual-controller` and `kine`: 456 passed, 0 failed); the CI run that holds them, 51546851243 (commit 5f32e51), is green on Windows, Linux and macOS (2 518, 2 505 and 2 505 passed, 0 failed) and in the `credential-store` job. Tests on `main` after round 7: 2 427 passed, 0 failed, 0 ignored, 79 suites (Windows, with the virtual controller's golden files held exactly; the optimized close hold of `virtual-controller` and `kine`: 450 passed, 0 failed); the CI run that holds them, 51536392947 (commit 54b107a), is green on Windows, Linux and macOS (2 427, 2 415 and 2 415 passed, 0 failed) and in the new `credential-store` job. Tests on `main` after round 6: 2 320 passed, 0 failed, 0 ignored, 76 suites (Windows, with the virtual controller's golden files held exactly); the CI run that holds them, 51531555720 (commit 5332c81), is green on Windows, Linux and macOS (2 320, 2 308 and 2 308 passed, 0 failed). Tests on `main` after round 5: 2 169 passed, 0 failed, 75 suites (Windows); CI run 51520280677 failed on Windows (2 152 passed, 17 failed) and on Linux (2 123 passed, 35 failed), and macOS was given no runner: every failure is a golden file of the virtual controller, which pinned numbers to the last bit and so held only on the machine that wrote them; the change right after this round holds them exactly on that machine and within a tolerance elsewhere. After round 4: 1 947 passed, 0 failed; 2 023 with the four packages integrated right after it (after round 3: 1 640 passed, 0 failed, and 1 750 with the five packages integrated right after it; 1 505 after round 2 and the three packages integrated right after it, 1113 after wave 1, 806 before it). The core loop works end to end for an IRC5 cell with RobotWare 6.10 and an IRB 4600; New station now offers six catalog robots.
- Wave 1 is integrated (2026-12-23): 16 packages. It ticked two boxes (M1: corpus and caret; M3: the IK proptest); the M1 round-trip box followed when its reading was settled.
- Round 2 is integrated (2026-12-23): 16 more packages (M3-c3, M3-c4, M2-a3, M2-a6, M2-d3, M8-2a0, M8-2a1, REL-c1, M1-a6, M8-3a1, M8-5b3b, M8-3a2, M1-a5, M5-b1, M1-a2a, M4-c1). It added motion settings and singularity notes to the virtual controller, the robot catalog in the window, two new crates (`controller-api`, `fuzzkit`), the OAuth browser sign-in and MCP over HTTP as libraries, and ticked the M2 hook E2E box (SC-M2-13).
- Round 3 is integrated (2026-12-23): 13 more packages (M2-c3, M6-b1, M6-a2, M8-3a3, M8-3a6, M1-a2b, M2-a5, M3-c7, M3-c8, M3-a3, M3-b1a, M3-b1b, ENG-2a). It added STEP B-spline faces, a headless window harness with Open recent through the engine, singularity reporting in both Run tabs, the motion scenarios SC-M3-10 to SC-M3-13, the RAPID fuzzer (four crashes fixed), the BVH and GJK core of the collision check, the mock RWS controller and the typed RWS 6 client, sign-in with a code and the RS256 check as libraries, and the crate `codec` (ADR-016). It ticked the M2 display-modes box. Its property test found a planner defect; the new package M3-c10 fixes it and claims the M3 limits box (lead note L24).
- Round 4 is integrated (2026-12-23): 15 more packages (M1-a3, M1-a7, M3-c6, M3-c10, M3-a2, M3-b2, M4-a1, M6-a3, M6-b2, M2-c5, M2-c7, REL-a3a, LIC-3, LIC-1, ENG-2b). It added nightly CI fuzzing (which found a memory leak on every parse, fixed), fly-by zones between joint moves, the planner fix near a reversal, golden trajectories, the collision scene and contact time, the virtual controller's error model (ADR-017), WebSocket streaming and a controller-backed mock for the RWS client, STEP assembly placements, the malformed-input harness for the file readers, the licence rule as a test, one HTTP/1.1 reader in `codec`, and an experiment that builds Windows without Microsoft libraries (no default changed). **M1 is complete** (the fuzz box, on nightly CI runs), and the M3 limits box is ticked (L24 closed); the M3 golden box waits for the first CI run on the three systems (ticked since, on CI run 51505582727).
- Round 5 is integrated (2026-12-24): 14 more packages (M8-3b-2, M8-2a2, M2-b1, REL-a3c, M2-a4, M7-a4, M7-a1, M4-c2, M4-c3, M2-c8, M8-3b-5a, M8-3b-5b, M8-3b-3, M8-3b-7). It added the resumable machine and the execution log in the virtual controller (about 5 % slower together on two real backups), the robot base from a backup's MOC.cfg (A32 narrowed), extraction hardening, the editable target RobotWare, the perf harness, round STEP faces meshed to the tolerance, cost and rate limits per answer, the Azure presets, AWS and Azure CLI sign-in building blocks (no live call), and nightly fuzzing of the part and backup readers, which found a fault in an STL import error (REL-a3d). It ticked no box.
- Round 6 is integrated (2026-12-24): 10 more packages (REL-a3d, M8-3b-5c, M7-a3, M7-a2, M8-2a4a, M8-2a3, M8-2a4b, M2-b2, M2-b3, M2-a8). It added import errors as sentences (the nightly STL fault fixed), one way to run a program for credentials, the station backup format 1 and an atomic restore engine (libraries), fallback models and budgets per provider in the assistant (scripted providers only), large-mesh speed (mesh caches, the BVH ray pick, shared meshes, the exact glTF weld, background prewarm) and playback of the last run as commands. It ticked no box: the usage and chat boxes of M8 stage 2 have every part built and wait for their 2026-12-21 parts to be recorded with tests. The golden files of the virtual controller now hold exactly on the machine that wrote them and within a tolerance elsewhere (session 2026-12-24 (b)).
- Round 7 is integrated (2026-12-24): 6 more packages (M3-c11, M4-a2a, M4-a2b, M3-c9, M2-a7, M8-3a4). It added simulated I/O and the wait options with `WaitUntil` to the virtual controller (engine side; the I/O tab and the `io.*` commands are M4-a3), the first moment of a held singularity minimum (the golden files' close hold compares those times again), SC-M3-15 for fly-by on joint moves, the Paths & targets tree's menus with `path.teach` and `path.order` through the engine (SC-M2-17), and OAuth token renewal, storage in parts and sign-out as a library (mock only). It ticked no box; two lines under the M8 stage 3 **Flows.** box are now done in every part.
- Round 8 is integrated (2026-12-24): 6 more packages (M7-a7, ENG-2c, M8-3b-4, M8-3b-6, M3-b3, M2-c6). It added STEP assemblies as one station part per placed part with `import as=` and `import.check` (SC-M2-22, SC-M2-23), the app's collision check over `kine::collide` for stations and backups (window only until M3-b4a adds `collision.check`), the transfer package in the controller layout with `export.package` and `transfer_list`, Amazon Bedrock (Converse, Claude through InvokeModel) and Google Cloud (Application Default Credentials, Vertex presets) as libraries checked against scripted streams, and the end of the private copies of `codec`'s primitives. It ticked no box. 97 packages are `done` in [plan/packages.tsv](plan/packages.tsv).
- Round 9 is integrated (2026-12-24): 9 more packages (M8-3c3, M8-3c1, M4-b1a, M4-b1b, M4-c7, REL-a3b, ENG-2d, M7-a5, M8-2a5a). It added interrupts and TRAP routines with interrupt control to the virtual controller (engine side), the end of a stack overflow on deep recursion in expressions, station backups through `backup.create`, `backup.verify` and `backup.restore` (SC-M7-19 first form, SC-M7-20, SC-M7-21), the network guard (`netguard`, ADR-018) with "Use the assistant" off by default, keys scrubbed from everything OpenStation writes, deferred tools on the wire formats, the MCP server's HTTP reader in `codec::http1`, and malformed-input tests for the app, `mcp` and `ai-core` readers (ten faults fixed). The two real backups simulate to the same robot times as in round 5. It ticked no box. The lead split M8-2a6 (its ai-core half is M8-2a6a, L30), removed two wave-placement dependencies (L31), gave the shared golden-file helper its own package ENG-2e (L32) and placed this round's leftovers (L33); `packages.tsv` has 214 rows, 106 of them `done`.
- Round 10 is integrated (2026-12-24): 9 more packages (M3-b4a, M2-b4, ENG-2e, M8-3a5, M8-4a1, M8-2a6a, REL-c2, M8-3c2, REL-a1). It added `collision.check` and `collision.matrix` for stations and backups (SC-M3-02, station format 6), less work per frame and autosave in the background, the golden-file helper in `fuzzkit::golden`, the sign-in profiles of ChatGPT, OpenRouter, Entra ID and OIDC (mock only), Preferences ▸ Developer with the managed Python's status and install card (the real install not run), time-outs per provider and "cannot reach" errors that say why, HTTPS on macOS and Linux through the system's `curl`, the no-network test with a CI check of the smoke run's network report (SC-M8-10), and a log file per run with a diagnostics bundle (SC-M0-03). It ticked two boxes: M3's scripted interference scene, so **M3 is complete**, and M8's "With the assistant and MCP off, OpenStation opens no network connection (tested)." The lead split REL-c3 (its ai-core half is REL-c3a, L34; M6-a4 waits for the user), recorded what M4-c4 left for M4-c5 (L35), added four questions to the table below and moved the repository's visibility to the decided table: it is public since 2026-12-24. A second, independent reading of the code the lead had merged by hand confirmed eleven findings: three seams of the app were repaired on `main` the same day, the others are the new packages ENG-2f and M8-3c5 (L36). `packages.tsv` has 217 rows, 115 of them `done`.
- Round 11 is integrated (2026-12-24): 12 more packages (REL-c3a, M4-c4, M4-a3a, M4-a3b, ENG-2f, M8-3c5, REL-a6a, M3-b4b, M7-a8, M2-b5, REL-a2, REL-b4). It added the key stores for macOS and Linux in ai-core (no real key store run yet), the machine's services in the virtual controller (stop, start, steps, program pointer moves with rollback, speed override; engine side), simulated I/O for a station and an opened backup with eleven `io.*` commands and one I/O tab (SC-M4-02), a golden scan that cannot be fooled, no transport that follows a redirect (the uv download hop by hop), the coverage of four crates measured above the gate, the collision window (a check after every station run, the contact highlight, live check, event log and matrix editor), the station backup File menu entries with the work in the background, SC-M2-20's structural half (the launcher's `perf` run passed for both 1M-triangle models after the round's cut; the box waits for M2-b5a, L39), crash reports with a next-start card, and one version line with a release check. It ticked no box. The lead added M3-b4c (a station robot without a tool checked without the 50 mm stub, L38; until it lands the demo station's runs report the stub's collisions) and closed REL-a6b, REL-a6c and REL-a6d without work (L38); the leftovers of round 10 are placed in L37. After the cut the lead added M2-b5a (the per-frame CPU budget as a test on the three systems, L39) and ENG-3 (sixteen repairs from a third reading of the merges, L40). `packages.tsv` has 220 rows; 130 of them are `done` with the three coverage packages.
- 32 acceptance boxes are open after rounds 10 and 11 (34 after rounds 8 and 9; 45 when the plan was written): M0 0, M1 0, M2 1, M3 0, M4 3, M5 2, M6 3, M7 2, M8 17, release 4. M0 is complete: CI closed its last two boxes on 2026-12-23, and the first CI benchmark run closed M1's benchmark box. M1 is complete: the nightly fuzz runs closed its last box. M3 is complete: CI runs 51564723288 and 51574090562 closed its last box (M3-b4b, the collision window, built in round 11, and M3-b4c are scope, not boxes).
- Brought onto main after this round's cut, their docs follow in round 12: M8-2a5b (the deferred tool mode, `tool_search` and `call_tool`), M8-2a8 (per-chat instructions, `ai.chat.new`, `ai.provider.test`) and M8-2a9 (pictures in the assistant's input, Markdown answers, folded tool rows), commits `5cb97f9`, `f333120` and `4bbf65d`, with `cargo test --workspace` 3 136 passed, 0 failed, 98 binaries, clippy clean for the three targets and the launcher's `smoke` and `doctor` as above; and the lead's change to the clipboard test (`3740825`: it writes the system clipboard only with `OPENSTATION_TEST_CLIPBOARD=1`, in CI's Windows job). Running now (7 packages): M4-c5 (its review fixes, resumed after the account's usage limit for one model ended the first attempt) then M4-b2; M3-b4c, REL-c3 and M2-b6; M8-6a1; M2-b5a. The third reading of the code the lead merged by hand this afternoon is done: sixteen defects confirmed, all repaired by package ENG-3 (lead note L40). Ready and not started: ENG-3 and REL-b1a (each waits for a free lane). M8-4a4 waits for the one real install of the managed Python; LIC-2 and M6-a4 wait for the user (`with-user`).
- The milestones were built as vertical slices, so most open boxes are the acceptance tests and the parts of scope a slice skipped. M6 had no code when the plan was written; its protocol foundations landed in wave 1.
- CI has run on GitHub since 2026-12-23. Its third run was the first green one on Windows, Linux and macOS, with the app's window opening on each (Linux under a virtual display). Every run is listed in progress.md, sessions 2026-12-23 (c), (d) and (e) and 2026-12-24 (a), (b), (c), (d), (f), (g), (h) and (j).

## What needs a person

| Item | Boxes it holds | What it needs |
|---|---|---|
| A live provider | M8 stage 2 live check | A key typed into Preferences by the user, and a local model server |
| A live Claude Code session | M8 stage 1 live check | The user's consent: it uses their Claude account for a few minutes |
| A real controller | M6's live checklist stays [UNVERIFIED] by its own text; assumption A29 | The user's cell, or a RobotStudio virtual controller restoring an edited backup |
| Sign-ins with real accounts | M8 stage 3, per flow | A ChatGPT plan, a company Entra tenant, AWS SSO, Vertex. Tests against a mock are not live tests |

## Decided by the user (2026-12-23)

Recorded in decisions.md, "User decisions on the plan".

| Decision | Answer |
|---|---|
| New internal crates without third-party code: `controller-api` (D1), `netguard` (D6), `codec` (D11), `fuzzkit` (D12) | Approved, all four |
| macOS and Linux: the system's `curl`, `security` and `secret-tool` in place of the crates ADR-013 planned (D8) | Approved |
| Logging through the `log` facade with OpenStation's own logger (D17) | Approved |
| Licence exceptions: the UI library's fonts and Unicode data (OFL-1.1, Ubuntu Font Licence 1.0, Unicode-3.0); `libfuzzer-sys` (NCSA) for CI-only fuzzing | Accepted. The rule: everything used to create the software is free for commercial use or written by the project |
| Readings of acceptance text | Left to the project, with the requirement that the software performs smoothly on every platform (see decisions.md for each reading) |
| The tool's turn next to a very short move (A-M3-3 item 5) | Kept as built |
| The project's licence | Stays dual: MIT or Apache-2.0 |
| The repository's visibility | Public since 2026-12-24: the user made it public after the private repository's CI allowance ran out and run 51571529713 started no job. CI runs again since run 51574090562, and pushes no longer wait to be batched |

Still open for the user:

| Decision | Recommended | Needed from |
|---|---|---|
| Installer choices and names (a per-user Windows installer, unsigned 0.1.0, macOS arm64 first; publisher and maintainer names) | The GitHub account and its no-reply address | REL-b1b, REL-b2 |
| Linux packaging: an AppImage (its runtime links an LGPL-2 library) or a `.deb` and a `.tar.gz` only | `.deb` and `.tar.gz` | REL-b2 |
| Two small STEP files from NIST (about 335 KB, "can be used without any restrictions", acknowledgement requested) in the repository as the first real-exporter regression | Yes, with a README crediting NIST; until then the check reads them from a git-ignored folder and does not run in CI | M2-c7 |
| The IRB 1200 product specification was fetched from ABB's public library, not supplied by the user: may it be treated like the manuals on file? Does a cell with an IRB 1200 use an IRC5 Compact (axes 4 and 5 are a few °/s slower there)? | Yes; 3-phase values stay the default | nothing waits for it |
| The Windows build without Microsoft libraries (LIC-3's result: the workspace builds for `x86_64-pc-windows-gnullvm` with no Microsoft library linked, the app starts, the tests pass). Three answers before a switch: (1) a recorded exception for the MinGW-w64 runtime's licence, ZPL-2.1, with its notice file shipped as it is; (2) an optimized program 18 % larger (32.1 MB against 27.2 MB); (3) debugging the Windows build with DWARF symbols (lldb, gdb) instead of PDB files (Visual Studio, WinDbg). Also needed before a switch: a frame-time comparison of the two optimized programs | Switch, after the three answers and the frame-time comparison | LIC-2 (the switch); until then every build stays on `x86_64-pc-windows-msvc` |
| May OpenStation write a renewed IAM Identity Center token back into the AWS CLI's cache file, as the AWS CLI itself does (the brief's Question 1, [plan/m8-s3-clouds.md](plan/m8-s3-clouds.md))? M8-3b-5b built the write-back, with the fields botocore writes, and a one-line switch (`WRITE_BACK`) to keep the renewed token in memory only | Built with the write-back on, as the lead asked; the switch takes the other answer | nothing waits for it |
| What a robot without a tool is checked with. Until now the collision check gave a robot without a mounted tool a thin 50 mm stub on the flange that stands for one. In a station such a robot moves its flange to the targets, so a target on a part put the stub inside the part: the demo station reported 3 collisions that are not there on every run, once M3-b4b made every station run check itself. The lead decided (lead note L38): a station robot without a tool is checked without the stub (base and links only); an opened backup keeps it, because its moves name tools the check does not read | Without the stub for stations (M3-b4c, in work). Say so if the stub should stay, or if the demo station should get a tool instead | nothing waits for it |
| Should a run be identical bit for bit on every computer? Today the same program gives the same result on every system to about a millionth of a second, not to the last bit (decisions.md, "Golden files across machines"). Bit-identical runs need OpenStation's own versions of the math functions in the motion code | Not planned unless asked for (a package of medium size) | nothing waits for it |
| The one real install of the managed Python (M8-4a1). It downloads uv 0.14.0 from its release page, checks its hash, and lets uv fetch Python 3.14 and ruff 0.17.8, first into a temporary folder for the test, then into OpenStation's own folder from Preferences ▸ Developer. Nothing was downloaded so far: every test uses a scripted runner | Yes, once, with the times and sizes recorded | M8-4a1's check by hand, M8-4a4 |
| Manual mode on the virtual controller: a cap of the TCP speed at 250 mm/s in place of today's "at most 25 %" (question 2 of [plan/m4-services.md](plan/m4-services.md)). ABB's manual names the manual reduced-speed mode "max. 250 mm/s" (the brief's fact 20); the 25 % rule is an OpenStation stand-in. How a controller limits reorientation and joint moves in that mode is not modelled either way | Switch to the 250 mm/s cap and add "Manual 100 %" as a third mode | M4-c5 (it builds the cap only with this answer; lead note L35) |
| OmniCore controllers speak HTTPS with a certificate they sign themselves. May ai-core's Windows HTTP code gain a session that accepts such a certificate after asking the user once and then holds the controller to it (question 1 of [plan/m6-rws.md](plan/m6-rws.md))? It is a change in the assistant's crate for the controller's sake and takes one more feature of the `windows-sys` crate | Yes, when OmniCore's turn comes; the user's cell is an IRC5, which needs none of it | M6-a4 (it waits for this answer; status `with-user`) |

## The packages

Sizes: S under a day of one agent, M one to two, L several. "App" packages build `openstation-app`; the others build small crates only.

### M1 — RAPID toolchain ([plan/m1-toolchain.md](plan/m1-toolchain.md))

| Packages | What | Closes |
|---|---|---|
| M1-a1 | A public span stripper, a test of every corpus diagnostic (span in bounds, caret in the right column), the round trip over the whole corpus | corpus box, round-trip box |
| M1-a2a, M1-a2b, M1-a3 | A fuzzer on stable Rust that runs 60 s here; the nightly CI fuzz jobs | fuzz box |
| M1-a5 | Parse budget check, regression gate, the CI bench job, a coverage script | benchmark box (on a CI run) |
| M1-a4, M1-a6 | Builtin arguments checked against a table generated from the RobotWare 6 manual; scenario SC-M1-01 | the roadmap's known gap |

### M2 — 3D station

| Packages | Brief | What | Closes |
|---|---|---|---|
| M2-a1 … M2-a8 | [m2-display-snap](plan/m2-display-snap.md) | Display modes per object and globally as engine commands; the hook's display, snap and place operations; a headless window harness; scenarios for mesh import, snaps, playback, the shell's conveniences and the tree's actions; the target RobotWare editable | display-modes box, hook E2E box |
| M2-b1 … M2-b6 | [m2-perf](plan/m2-perf.md) | A measuring harness first, then mesh caches, the import path, per-frame work, the acceptance run, and station load time | 1M-triangle box |
| M2-c1 … M2-c7 | [m2-step](plan/m2-step.md) | STEP B-spline curves and faces, assembly placements, one station part per leaf (M2-c4, surfaces of revolution and extrusion, is optional) | scope |
| M2-d1 … M2-d3 | [m2-robots](plan/m2-robots.md) | A catalogue of verified robots (the IRB 1200 and IRB 4600 families) as data, generated link shells, every catalogue robot in New station | scope; north-star demo 1 |

### M3 — Kinematics and motion

| Packages | Brief | What | Closes |
|---|---|---|---|
| M3-c1 … M3-c4, M3-c6 … M3-c10 | [m3-tests-motion](plan/m3-tests-motion.md) | Planner limits, reorientation zones, AccSet and the motion arguments, singularity reporting, fly-by on joint moves, and their scenarios (M3-c5, SingArea \Wrist, is optional). M3-c10, added 2026-12-23, fixes the planner defect the limits property test found near a reversal and closes the limits box | scope; 1 box (M3-c10) |
| M3-a1, M3-a2, M3-a3 | same | The IK → FK proptest honouring the configuration; golden trajectories; the speed and acceleration limits property | 3 boxes |
| M3-b1a … M3-b4c | [m3-collision](plan/m3-collision.md) | A shared BVH, convex shapes and GJK, the collision matrix, contact time, the scripted interference scene, the window's highlight, event log and matrix editor; M3-b4c, added 2026-12-24: a station robot without a tool is checked without the 50 mm stub that stands for a tool | 1 box |

### M4 — Virtual controller

| Packages | Brief | What | Closes |
|---|---|---|---|
| M4-a1 … M4-a3b, M4-b1a … M4-b2 | [m4-signals-interrupts](plan/m4-signals-interrupts.md) | The error table, the signal matrix, scripted inputs, outputs, waits with their options, interrupts and TRAPs, the I/O tab for station and backup | scope |
| M4-c1 … M4-c6 | [m4-services](plan/m4-services.md) | The controller trait, a resumable interpreter, the execution log, start / stop / step / program pointer / speed override / watch, the controller host and the Controller tab | scope |
| M4-d1a … M4-d3, M4-e1, M4-e2 | [northstar](plan/northstar.md) | The two north-star demos as files, their headless runs, the same runs through the window, the logs compared byte for byte | 3 boxes |

### M5 — Visual programming ([plan/m5-visual.md](plan/m5-visual.md))

| Packages | What | Closes |
|---|---|---|
| M5-a2a … M5-a5 | A program model that loses nothing, code to station statement by statement, tool and work object per row, strict live sync | scope |
| M5-b1 … M5-b3 | The instruction palette with forms from the signature table, recipes, the program browser | scope |
| M5-c1, M5-c2 | The corpus round trip; the north-star programs built with the visual tools and compared as an AST | 2 boxes |

### M6 — Real controller ([plan/m6-rws.md](plan/m6-rws.md))

| Packages | What | Closes |
|---|---|---|
| M6-a1a … M6-a3 | The protocol foundations, the typed client for RobotWare 6, streaming | scope |
| M6-b1, M6-b2 | The mock controller with failure injection; the mock backed by the virtual controller | failure-injection box |
| M6-c1a … M6-c3 | Virtual / Real in the window with the interlock, credentials in the OS store, the engine commands, the scenarios on the mock, the live checklist | E2E box, checklist box |
| M6-a4 | OmniCore (RobotWare 7), from the documented shapes, [UNVERIFIED] until a controller answers (M6-c4, discovery, is optional) | scope |

### M7 — Backups ([plan/m7-backup.md](plan/m7-backup.md))

| Packages | What | Closes |
|---|---|---|
| M7-a1 … M7-a3 | Extraction hardening, the station backup format, restore that is all or nothing | tamper box |
| M7-a4 | The robot's base frame read from MOC.cfg (assumption A32) | scope |
| M7-a5 … M7-a8 | The backup commands and menus, the transfer package, the north-star backup / wipe / restore / run with equal log hashes | north-star box |

### M8 — Assistant, MCP, extensions

| Packages | Brief | What | Closes |
|---|---|---|---|
| M8-2a0 … M8-2a11 | [m8-s2](plan/m8-s2.md) | Fallback models, deferred tool loading, budgets per provider, cost per message, parallel-call tests, capped tool results, allow rules, the sent-data log, pictures and Markdown in the chat, model controls, a headless `view` (M8-2a5c is optional) | stage 2: wire formats, chat, context, usage |
| M8-3a1 … M8-3a7 | [m8-s3-oauth](plan/m8-s3-oauth.md) | Authorization code with PKCE on a loopback port, device code, discovery, refresh, provider profiles, a mock authorization server | stage 3: flows (part) |
| M8-3b-1 … M8-3b-8 | [m8-s3-clouds](plan/m8-s3-clouds.md) | AWS signing and credentials, Bedrock, Google ADC and Vertex, Azure and Foundry (M8-3b-9 is optional) | stage 3: flows (rest) |
| M8-3c1 … M8-3c4 | [m8-s6-everywhere](plan/m8-s6-everywhere.md) | The network guard and the assistant's on/off switch, the no-network test, the test-safe key store and redaction, the planted-secret test | "no network when off", "no secret leaks" |
| M8-4a1 … M8-4c2 | [m8-s4-ext](plan/m8-s4-ext.md) | The managed Python, the extension process and SDK, what an extension adds to the window, runs on a copy with Keep / Undo, authoring by the assistant, one-file export and import | stage 4 (5 boxes) |
| M8-5a1 … M8-5b4b | [m8-s5-extras](plan/m8-s5-extras.md) | Skills, memory, chat history, slash commands, subagents, hooks, the MCP client | stage 5 |
| M8-6a1 … M8-6a4 | [m8-s6-everywhere](plan/m8-s6-everywhere.md) | Source mode: a branch, allow-listed builds, restart into the build, one click back | stage 6 |
| M8-ev1 … M8-ev4 | same | The engine-coverage audit, the missing commands, the Definition of Done audit per stage | "every feature has its engine command", "DoD for every stage" |
| M8-live-1 … M8-live-3 | [m8-live](plan/m8-live.md) | A verification mode for live checks, the Claude Code session, the provider and local-model runs | the two live boxes (with the user) |

### Release

| Packages | Brief | What | Closes |
|---|---|---|---|
| REL-a1 … REL-a8b | [release](plan/release.md) | Log file and diagnostics bundle, crash reports, a malformed-input harness for every importer, a panic-site census, actionable error messages, the bundled sample and first run, coverage to 85 % in the core crates, accessibility basics, the scenario audit | "no crash-level bugs", "every feature has a green scenario" |
| REL-b1a … REL-b4 | same | The Windows program and installer, macOS and Linux packaging, the CI jobs, versioning | installers, version |
| REL-c1 … REL-c6 | [xplat](plan/xplat.md) | Cross-target lint from the development PC, HTTPS and the key store on macOS and Linux, platform fixes, launcher parity, CI jobs for them | macOS and Linux |

### Licences ([plan/licences.md](plan/licences.md))

The user's rule (2026-12-23): everything used to create the software is free for commercial use or written by the project.

| Packages | What | Closes |
|---|---|---|
| LIC-3 | A Windows build that links no Microsoft libraries (the LLVM/MinGW toolchain): an experiment first, then the switch of the launcher, CI and docs | the rule, for the Windows build chain |
| LIC-1 | The rule as a test: a policy file with the allowed licences and each recorded exception, checked against `cargo metadata`; the embedded fonts pinned by hash | the rule, kept true |
| LIC-2 | What remains on record for the Windows build chain after LIC-3: the ADR, the texts the launcher shows, the notices | the rule, documented |

### One package defined here

**ENG-1 — the kind of a command** (app, S, first in the app lane; brief: [plan/eng-1.md](plan/eng-1.md)). Add `pub enum CmdKind { Read, Edit, Setting, File, Controller }` and the field `kind` to `api::Spec` in `crates/openstation-app/src/api/`; set it deliberately on every existing command; derive `agent::is_reading`, the try-on-a-copy rule, extension access and the always-ask rules from it instead of the present name lists; a test fails when a command is added without a kind or when a command that edits is marked `Read`. No behaviour changes for users. Every later package sets the kind of the commands it adds. Done in wave 1.

**ENG-2a, ENG-2b, ENG-2c — one home for the shared primitives** (brief: [plan/eng-2.md](plan/eng-2.md); decision D11, approved by the user). The crate `codec` takes over the hashes, checksums, hex and Base64 that `ai-core`, `controller-comms`, `mcp` and the app each carry a copy of (ENG-2a, small crates; ENG-2c, the app), and the two HTTP/1.1 readers become one (ENG-2b). Internal: no behaviour changes for users; every existing test passes unchanged. The crates keep a small door module each, so packages written at the same time are not disturbed.

## Order

The order comes from the dependencies in `packages.tsv`: 31 layers, and the longest chain is the spine.

1. **The interpreter chain is serial.** Everything that edits the virtual controller's `exec.rs` runs in this order: M3-c1, M3-c2, M3-c3, M3-c4, M3-c6, M4-a1, M4-c2, M4-c3, M4-a2a, M4-a2b, M4-b1a, M4-b1b, M4-c4. The north-star demos, M5, the window side of M6 and M7's north-star test follow it.
2. **Beside it, in small crates:** M1, the robot catalogue, the collision core, STEP, the RWS client and mock, the backup format, the sign-in and cloud code, the MCP client.
3. **In the app, two at a time at most:** the M2 packages, then the app sides of M3 and M4 as their cores land, with the M8 packages in the second lane.
4. **Late:** the engine-coverage audit, the release packages, the live checks.

Shared files (`api/commands.rs`, `i18n.rs`, `ui.rs`, `hook.rs`, `archive.rs`, `agent.rs`, `settings.rs`, the launchers) are changed by one package at a time; the briefs' reconciliation notes say which packages must not overlap. A `.ostation` format version is allocated when a package is integrated.

How a package is done, reviewed and integrated: [plan/README.md](plan/README.md), "Working rules for a package".
