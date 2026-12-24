# Architecture

**Read when:** creating any crate or top-level module, touching a crate boundary, or making any structural decision (then also [decisions.md](decisions.md)).
**Related:** [charter.md](charter.md) · [conventions.md](conventions.md) · [milestones/m0-foundation.md](milestones/m0-foundation.md)

## Platform and tooling constraints

- Rust, latest stable edition. Cargo workspace.
- Platforms: Windows 10+, macOS 13+, Ubuntu 22.04+ (x86_64 and aarch64). CI builds and tests all three OSes from M0 onward.
- `rustfmt` + `clippy -D warnings` enforced in CI from day one (see [conventions.md](conventions.md)).

## Crate map — the load-bearing wall

All domain logic lives in UI-agnostic library crates with **zero** rendering or windowing dependencies:

| Crate | Contract |
|---|---|
| `program-ir` | Language-neutral program representation; what all tooling and the interpreter consume |
| `rapid-core` | RAPID frontend: lexer, parser, semantic checks, formatter; target RobotWare profiles (ADR-009) |
| `station-model` | Station data model, persistence, versioning, migration; robot descriptions (the catalog of verified models) and their approximate link shells |
| `viewport` | UI-agnostic view and interaction math: camera, picking rays, ray–mesh hits, snap modes (ADR-007) |
| `kine` | Kinematics, motion generation, collision |
| `virtual-controller` | RAPID interpreter, simulated I/O, execution services; implements `controller_api::RobotController` (`controller::VirtualController`, M4-c5) |
| `controller-comms` | Real-controller protocols (RWS client) |
| `controller-api` | The controller services trait (`RobotController`) and its vocabulary: load, PP, start / stop / step, speed override, watch, signals, state and events; zero-dependency; implemented by virtual-controller and controller-comms, driven by the app (ADR-015) |
| `backup` | Station archive create / verify / restore |
| `ai-core` | LLM providers and wire formats, authentication, HTTP (WinHTTP on Windows, the system's `curl` program on macOS and Linux: ADR-013 addendum, REL-c2), streaming, context accounting, compaction, usage and prices, secrets in the OS store (M8, ADR-013) |
| `mcp` | JSON-RPC 2.0, Model Context Protocol server and client (both spec generations), stdio and loopback-HTTP transports (M8, ADR-013) |
| `automation-api` | Test-automation hook trait (`AutomationHook`) + op/probe vocabulary; zero-dependency; implemented by the UI crate, driven by the E2E harness (ADR-002) |
| `fuzzkit` | Development-only fuzz engine (RNG, byte and line mutators, ddmin, guarded runs, worker-process pool, crash files, common CLI); also holds `golden`, the golden-file holds shared by every crate that keeps golden logs of the virtual controller (the machine record, the exact and the close hold, blessing; ENG-2e); standard library only; used only as a dev-dependency, never in the shipped program (D12, ADR-014) |
| `codec` | Shared primitives: SHA-256, HMAC-SHA-256, SHA-1, MD5 (protocols that name them only), CRC-32, Adler-32, hex, Base64 standard and URL-safe, and an HTTP/1.1 reader (`http1`: message heads by strict or loose rules, or loose rules with bare LF line ends for the MCP server, body framing, chunked bodies, an answer writer for local servers); zero-dependency, standard library only, opens no socket; used by ai-core, controller-comms and mcp through their door modules (`mcp::b64` and `mcp::sign`; the MCP server's request reader and answer writer since ENG-2d), by backup (the station backup format, M7-a2; the manifest hashes through its door module `backup::sha256`, ENG-2c) and by openstation-app (the PNG checksums of `shot.rs`, ENG-2c); no private copy of these primitives is left in another crate (D11, ADR-016) |
| `netguard` | The network guard: the one place that decides whether OpenStation may connect, listen or start a program (purposes, the switches of the settings, permits for user actions such as connecting to a controller) and the record of every attempt (`net.report`); zero-dependency, standard library only; asked by ai-core, controller-comms and the app immediately before each system call, every site listed in the app's `tests/network_sites.rs` (D6, package M8-3c1) |
| `openstation-app` | The UI crate (ADR-001, approved): eframe/egui + wgpu application shell; thin layer over the crates above; implements `AutomationHook`; drives every controller through `controller-api` (D1): one controller host beside the station (`controller_host`, a thread in the window, in place without one) and the programs it loads (`vcbuild`) (M4-c5) |

Dependency direction: **UI → domain crates, never the reverse.** If you feel the need for the reverse, stop and ask the user.

**Test-only edges** (`[dev-dependencies]`; nothing under `src/` uses them, so the shipped program's dependency graph does not change; lead note L20 in [plan/README.md](plan/README.md)):
- `virtual-controller` → `rapid-core`: the engine's tests run files of the RAPID corpus (M3-c3). "The engine takes IR only" is a rule about `src/`. Decisions.md, "Round 2 of the completion plan".
- `virtual-controller` → `fuzzkit`: the golden-file holds (`fuzzkit::golden`), which the engine's tests reach as `common::golden` (ENG-2e; decisions.md, "Round 10 of the completion plan"). So virtual-controller's dev-dependencies are rapid-core (corpus tests) and fuzzkit (golden-file holds).
- `rapid-core` → `fuzzkit`: the shared fuzz engine, for the RAPID fuzzer in rapid-core's tests and its `rapid_fuzz` example (edge added by M1-a2a; the fuzzer built by M1-a2b; ADR-014).
- `station-model` → `fuzzkit` and `backup` → `fuzzkit`: the malformed-input tests (`tests/malformed.rs`) and the `import_fuzz` and `backup_fuzz` examples (REL-a3a; decisions.md, "Round 4 of the completion plan").
- `openstation-app` → `fuzzkit`, `mcp` → `fuzzkit` and `ai-core` → `fuzzkit`: the malformed-input tests (`openstation-app/tests/malformed_files.rs`, `mcp/tests/malformed.rs`, `ai-core/tests/malformed.rs`) and their error-text oracle `fuzzkit::oracle` (REL-a3b; decisions.md, "Round 9 of the completion plan"). The app's edge also carries its golden traces of the virtual controller (`tests/m4_signals.rs` through `fuzzkit::golden`; M4-b2, decisions.md, "Round 13 of the completion plan"); no new edge.
- `station-model` → `codec`: the tests' Base64 (`src/import.rs` tests, `tests/malformed.rs`); nothing under `src/` outside `#[cfg(test)]` uses it (ENG-2c; decisions.md, "Round 8 of the completion plan").

The cargo-fuzz targets of `crates/rapid-core/fuzz/` are a workspace of their own (`libfuzzer-sys`, CI only); the root workspace does not reach it, and nothing of it is in the shipped program (M1-a3; decisions.md, round 4). The same holds for `crates/station-model/fuzz/` and `crates/backup/fuzz/` (REL-a3c; decisions.md, round 5), each with its own `Cargo.lock` seeded from the root lock.

## Language abstraction (multi-brand readiness)

RAPID compiles into `program-ir`; the interpreter, the 3D path visualization, and every tool consume IR only. Where a neutral concept exists, IR must not leak RAPID-specific ones. RAPID is the first frontend, not the center of the design — KUKA KRL / FANUC TP / URScript frontends must be addable later without touching the interpreter or UI. (Those frontends are out of scope for now; see [charter.md](charter.md).)

## Persistence

- serde everywhere.
- Station files are a versioned archive (`station.json` + assets) with an explicit schema version and a migration path. No undocumented binary blobs.

## Offline-first

Full functionality with no internet. Network is used only for real-controller communication (M6) and, when the user switches the assistant on, for AI providers (M8, ADR-013). With the assistant and the MCP server off, OpenStation opens no network connection (tested). The MCP server and the local API listen on the loopback address only. Every connection, listener and program start passes the `netguard` crate first ("Use the assistant", the local API and MCP switches, a controller permit while connected). OpenStation's own Python for extensions is set up only by Install or Update (Preferences > Developer, `ext.python`), with the Developer switch on: the download of uv goes through the system transport with the purpose `PythonSetup`, and every program start of the runtime (`ext::runtime::Runner`) asks the network guard with `PythonSetup` (uv online) or `Spawn` (uv offline, tar).

## UI / 3D stack — decided by ADR-001 only

The GUI framework is NOT chosen up front. The choice goes through the ADR-001 gate in [milestones/m0-foundation.md](milestones/m0-foundation.md) and is recorded in [decisions.md](decisions.md). No GUI code before that approval.

## Test-automation hook (built in M0, kept forever)

The UI must expose a scriptable test hook from M0 onward: station load, 3D operations, program build, simulate, assertions — so CI can drive the real application end-to-end (see [testing.md](testing.md)).

## Changing this file

Any change to the crate map, dependency direction, or the IR rule is an ADR in [decisions.md](decisions.md) first, then an edit here.
