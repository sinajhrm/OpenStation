# Quality Bar

**Read when:** setting or checking performance budgets, release packaging, security review, or accessibility work.
**Related:** [conventions.md](conventions.md) · [testing.md](testing.md) · [charter.md](charter.md) (release definition)

## Performance budgets (CI-checked where possible)

- 60 fps viewport at 1M triangles.
- Station load under 1 s.
- Headless simulation step at 1 kHz or better.
- M1 parse budget: 5,000-line RAPID module under 100 ms on CI hardware.
- `criterion` benchmarks with a 20% regression gate.

How the 1M-triangle budget runs: `openstation.cmd perf` (`./openstation.sh perf`) builds the optimized program and runs `--perf-check` for a generated torus of 1,002,528 triangles, indexed and unindexed; it fails a load of 5 s or more, a p95 frame interval above 16.7 ms in any display mode (vsync off for the run), and an empty-scene floor near a refresh period ("capped"). It needs a real GPU on an unshared machine, so it is run on the development PC and its result is quoted with the adapter line in progress.md; it is not a CI step (testing.md, "3D view speed and load time").

The per-frame CPU work of the 1M-triangle budget runs as a test on Windows, Linux and macOS (`cargo test`, CI): in every display mode, with the part selected or not and the view turning or still, a window frame hands the part to the renderer only once, never builds its edge list or pick tree again and never walks its vertices for exact bounds (counted), and its median CPU time (which also catches work no counter sees, such as an edge list built again on the CPU) with a part of 627,200 triangles is at most 1.6 times that with a part of 156,800, the two measured in turn in the same run (SC-M2-20, `tests/e2e_scenarios.rs::sc_m2_20_a_frame_costs_the_same_for_a_small_and_a_large_part`).

How the station-load budget runs: the same `--perf-check` then opens three generated stations through the window's own Open (the demo station, the demo station linked to the synthetic sample backup, and the demo station with an indexed torus of the size asked for) and prints each one's load, from before the file is read to the first frame after the renderer holds every mesh, with its phases and a pass under 1 s. A station over 1 s is reported beside the glTF verdict and does not change the exit code; in any running OpenStation, `perf.report` shows the last station opened.

How the parse budget and the gate run: CI's `bench` job (`.github/workflows/ci.yml`, ubuntu-latest, on pull requests and pushes to `main`) benchmarks the base commit with `--save-baseline base` and the new commit with `--baseline base` on the same runner, then `cargo run --release -p rapid-core --example bench_gate -- <target dir>/criterion` fails when the lower bound of the 95 % confidence interval of the change in mean parse time is above +20 % (criterion itself exits 0 on a regression). `cargo run --release -p rapid-core --example parse_budget` then times 30 parses of the generated module and fails when the median is not under 100 ms; it takes its own times and runs the same way on a developer's computer. The comparison is skipped (and said so in the job summary) when there is no base commit, the base has no parse benchmark, or the generated module (`benches/gen_module.rs`) differs between the two commits.

## Packaging (from M4 onward)

- Installers: Windows MSI/NSIS, macOS dmg, Linux AppImage + deb — all built in CI.
- Semver tags; CHANGELOG maintained.

## Security and robustness

- No dynamic `eval` of any kind.
- Archive extraction guarded against zip-slip and size bombs.
- Controller credentials in the OS keyring — never plaintext, never logged.
- All network input validated.
- Diagnostics-bundle export (log tail + station summary + versions) for support. *Built 2026-12-24 (REL-a1): `diagnostics`, `diagnostics.save`, File ▸ Save diagnostics…, redacted, names only when asked; scenario SC-M0-03, diagnostics half (the crash half follows with REL-a2).*

## Accessibility basics

- Keyboard path for every primary action.
- Visible focus.
- No color-only status signals.
