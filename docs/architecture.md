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
| `virtual-controller` | RAPID interpreter, simulated I/O, execution services |
| `controller-comms` | Real-controller protocols (RWS client) |
| `backup` | Station archive create / verify / restore |
| `ai-core` | LLM providers and wire formats, authentication, HTTP, streaming, context accounting, compaction, usage and prices, secrets in the OS store (M8, ADR-013) |
| `mcp` | JSON-RPC 2.0, Model Context Protocol server and client (both spec generations), stdio and loopback-HTTP transports (M8, ADR-013) |
| `automation-api` | Test-automation hook trait (`AutomationHook`) + op/probe vocabulary; zero-dependency; implemented by the UI crate, driven by the E2E harness (ADR-002) |
| `openstation-app` | The UI crate (ADR-001, approved): eframe/egui + wgpu application shell; thin layer over the crates above; implements `AutomationHook` |

Dependency direction: **UI → domain crates, never the reverse.** If you feel the need for the reverse, stop and ask the user.

## Language abstraction (multi-brand readiness)

RAPID compiles into `program-ir`; the interpreter, the 3D path visualization, and every tool consume IR only. Where a neutral concept exists, IR must not leak RAPID-specific ones. RAPID is the first frontend, not the center of the design — KUKA KRL / FANUC TP / URScript frontends must be addable later without touching the interpreter or UI. (Those frontends are out of scope for now; see [charter.md](charter.md).)

## Persistence

- serde everywhere.
- Station files are a versioned archive (`station.json` + assets) with an explicit schema version and a migration path. No undocumented binary blobs.

## Offline-first

Full functionality with no internet. Network is used only for real-controller communication (M6) and, when the user switches the assistant on, for AI providers (M8, ADR-013). With the assistant and the MCP server off, OpenStation opens no network connection (tested). The MCP server and the local API listen on the loopback address only.

## UI / 3D stack — decided by ADR-001 only

The GUI framework is NOT chosen up front. The choice goes through the ADR-001 gate in [milestones/m0-foundation.md](milestones/m0-foundation.md) and is recorded in [decisions.md](decisions.md). No GUI code before that approval.

## Test-automation hook (built in M0, kept forever)

The UI must expose a scriptable test hook from M0 onward: station load, 3D operations, program build, simulate, assertions — so CI can drive the real application end-to-end (see [testing.md](testing.md)).

## Changing this file

Any change to the crate map, dependency direction, or the IR rule is an ADR in [decisions.md](decisions.md) first, then an edit here.
