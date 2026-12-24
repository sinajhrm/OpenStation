# OpenStation

A robot programming and simulation workbench written in Rust, for Windows, macOS and Linux. ABB RAPID comes first. The core loop: lay out a station in 3D, program the robot visually and in RAPID, run the program on a built-in virtual controller, transfer it to a real controller, and keep restorable backups.

"OpenStation" is a working title. The project is not affiliated with or endorsed by ABB. ABB, RobotStudio, RobotWare and RAPID are trademarks of their owner and are named here only to say what the program reads and writes.

## Status

Pre-release (version 0.0.1), under active development.

- **Verified on Windows only.** The macOS and Linux builds have not been run on real machines yet.
- **Works today:**
  - a 3D station with exact CAD import (STEP and SAT), shapes, snapping, measuring and display modes;
  - programs built from targets, paths and part edges, with a RAPID editor that checks the code for a chosen RobotWare release;
  - a virtual controller that interprets the program and simulates the motion, with a reach and configuration check;
  - RobotWare 6 controller backups opened, shown in 3D, edited, simulated and written back;
  - a command engine behind every feature (command line panel, scripts, a local API);
  - an MCP server so AI applications can work in the station, and a built-in assistant for several LLM providers.
- **Not there yet:** the connection to a real controller (Robot Web Services), installers, and several acceptance tests. A real controller restoring an edited backup has not been tried.

[docs/roadmap.md](docs/roadmap.md) has the status of every milestone, and [docs/completion-plan.md](docs/completion-plan.md) lists what is left.

## Run it

From the checkout, run the launcher. The first run checks the build prerequisites, offers to install what is missing (it asks before each install), builds OpenStation and starts it.

| System | Command |
|---|---|
| Windows | `openstation.cmd` |
| Linux, macOS | `./openstation.sh` |

On the first start a welcome card offers the sample station PlasmaCut-01: open it and press Run (F5) to see the cutting program simulated.

Useful launcher commands: `doctor` (report what is installed, change nothing), `test`, `check` (formatting, lints, all tests), `smoke` (start the app, save a screenshot, exit).

By hand, with [Rust](https://rustup.rs) installed:

```sh
cargo test --workspace             # Windows: add --target x86_64-pc-windows-msvc
cargo run -p openstation-app       # Windows: add --target x86_64-pc-windows-msvc
```

The [user guide](docs/USER_GUIDE.md) covers setup in detail and every feature.

## Documentation

| File | What it holds |
|---|---|
| [docs/USER_GUIDE.md](docs/USER_GUIDE.md) | How to use the program |
| [docs/roadmap.md](docs/roadmap.md) | Milestones, their status, and which test scenario covers which feature |
| [docs/architecture.md](docs/architecture.md) | The crates and the rules between them |
| [docs/decisions.md](docs/decisions.md) | Decisions and their sources, including every assumption about RAPID and the robot |
| [docs/progress.md](docs/progress.md) | The log of each working session |
| [CHANGELOG.md](CHANGELOG.md) | What changed |

The repository is developed with Claude Code. [CLAUDE.md](CLAUDE.md) holds the working rules: tests are reported only with real output, and a fact about RAPID, a controller or a robot has a source or is marked as an assumption.

## Licence

Licensed under either of the [MIT licence](LICENSE-MIT) or the [Apache Licence, Version 2.0](LICENSE-APACHE), at your option.
