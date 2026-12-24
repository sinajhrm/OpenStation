# M4 — Virtual Controller ("OpenVC")

**Status:** vertical slice done (2026-12-04, extended since) — IR executor (expressions, routines, error handlers, I/O trace) with blended cartesian motion, background runs of backups with stop and progress; 2026-12-23 (round 4): the error model (the `ERR_*` table with OpenStation's own numbers, runtime faults an `ERROR` handler can catch, the manual's retry limit, `BookErrNo`, `ResetRetryCount`, the TPWrite number format; M4-a1, ADR-017) and fly-by zones between joint moves (M3-c6); open: the north-star demo headless, in the UI and with identical logs, WaitSignal input scripting, long-jump error recovery, prefetch timing (A28), multitasking — see [../roadmap.md](../roadmap.md) · **Depends on:** M1, M3 · **Blocks:** M5, M6, M7
**Read with:** [../north-star.md](../north-star.md) · [../architecture.md](../architecture.md) · [../testing.md](../testing.md) · [../references.md](../references.md)

Goal: a real RAPID execution engine — the heart of offline simulation and the stand-in for a real controller.

## Scope

- Tree-walking interpreter over `program-ir`: expression evaluation, control flow, procedure calls (with recursion depth limits).
- Motion execution: the instruction stream drives `kine` in simulated time (1 kHz internal step); an execution log records every instruction with simulated timestamps.
- Simulated I/O: configurable signal matrix (digital/analog), settable from the UI and from test scripts, watchable in a signal panel.
- Interrupts and `TRAP`s; error handlers (`ERROR`, `RETRY`, `RAISE`); `WaitTime`; `WaitDI` handshake semantics.
- **Execution services, exposed via a trait** (this same trait is implemented by the real-controller client in [m6-controller-comms.md](m6-controller-comms.md)): load program; select routine; start / stop / pause / step; PP-to-main; PP-to-cursor; motion pointer; speed override (25/50/75/100%); variable watch with live values.
- **Headless mode:** the whole engine runs with zero UI — this is what CI drives.

## Acceptance

- [ ] The north-star demo ([../north-star.md](../north-star.md)) runs headless in CI, asserting final joint state, complete I/O trace, and cycle time within tolerance.
- [ ] The identical scenario runs through the UI with the viewport animating the robot in real time and the speed override working.
- [ ] Execution log from headless and UI runs is identical.
