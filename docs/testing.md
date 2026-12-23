# Testing Protocol

**Read when:** writing or reviewing any test, defining a feature's done state, or ending a session with a red suite.
**Related:** [conventions.md](conventions.md) · [quality.md](quality.md) · [../e2e/scenarios/README.md](../e2e/scenarios/README.md)

"All features tested end-to-end" is a hard requirement of this project, not a wish. This file defines what that means.

## Test pyramid

- **Unit** — per crate; at least 85% line coverage on `rapid-core`, `kine`, `virtual-controller`, `backup` (cargo-llvm-cov in CI, gate from M2 onward).
- **Integration** — crate APIs, file I/O, mock RWS conversations, archive round-trips.
- **E2E** — drive the actual application through the M0 test-automation hook (see [architecture.md](architecture.md)); headless-capable; runs on all three OSes in CI.

## Property-based tests (proptest)

- Parser round-trips; IK/FK consistency; blended-path velocity continuity; formatter idempotence.

## Golden / regression fixtures

- Versioned fixtures: trajectories, execution logs, diagnostic snapshots.
- Regenerating a fixture requires an explicit opt-in for that run (`OPENSTATION_BLESS=1`) and a note in the change.

## E2E scenario format

All scenarios are uniform and live in `e2e/scenarios/` (naming and index: [../e2e/scenarios/README.md](../e2e/scenarios/README.md)):

```
SCENARIO <id>: <name>
  GIVEN  <initial station state / files>
  WHEN   <scripted user actions via the test hook>
  THEN   <assertions: poses, logs, signals, files, timings>
  TAGS:  <milestone> <feature>
```

## The rule that enforces the requirement

Every user-facing feature in the milestones must appear in at least one E2E scenario; each milestone adds its acceptance scenarios to the E2E suite. **A feature without an E2E test is not done.** Maintain the feature ↔ scenario-ID mapping in [roadmap.md](roadmap.md).

## Honesty rule (restated because it matters)

Run the tests, quote real output, and mark what you could not run as `[UNVERIFIED]` in [progress.md](progress.md). Never summarize failure as success. If the suite is red at session end, say so and leave the repo on the last green commit plus a failing-test branch.

## North-star regression

[The north-star demo](north-star.md) is a permanent E2E scenario from M4 onward. Any change that breaks it is a regression, whatever else it improves.
