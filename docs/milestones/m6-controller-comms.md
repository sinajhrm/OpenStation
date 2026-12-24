# M6 — Real Controller Communication (ABB RWS)

**Status:** library groundwork (2026-12-23): protocol foundations (M6-a1a, M6-a1b), a mock RWS controller with failure injection (M6-b1) and a typed RWS 6 client tested against it (M6-a2); WebSocket streaming with a polling fallback, the `Link` worker with `stop_now`, and `RwsController` behind the controller services trait (M6-a3); the mock backed by any `RobotController`, with the OpenStation-only `os-vtime` span read by the client (M6-b2); one HTTP/1.1 reader in `codec` (ENG-2b); no engine command, no window, nothing has reached a real controller ([UNVERIFIED]); the acceptance boxes are closed through the app (M6-c) · **Depends on:** M4 · **Blocks:** M7 (transfer-package export)
**Read with:** [../north-star.md](../north-star.md) · [../references.md](../references.md) · [../testing.md](../testing.md) · [../quality.md](../quality.md) (security: credentials)

Goal: the "station → controller" transfer-and-run path, against real ABB hardware, built without hardware.

## Scope

- Define the `RobotController` trait (M4's services) and implement it twice: `virtual-controller` (done in M4) and a **Robot Web Services (RWS) client** for IRC5 / OmniCore controllers: discover controller; authenticate; read controller and I/O state; upload RAPID modules; set PP; start / stop; poll execution state and signals.
- Follow the official RWS specification ([../references.md](../references.md)). Every endpoint the client calls gets an integration test against a **mock RWS server** built from recorded / representative responses (`wiremock` or equivalent). This is the no-hardware strategy: real-protocol fidelity via fixtures, not hope.
- UI: the same controls work in Virtual and Real mode through the trait, with an unmistakable mode indicator. **Safety interlock:** entering Real mode requires an explicit confirmation dialog and defaults the controller to a reduced speed override; the setting is remembered per controller.
- Error handling: timeouts, auth failures, and upload rejections surface as actionable messages that include the controller's own diagnostic text.
- Write `docs/LIVE_CONTROLLER_CHECKLIST.md` — connect, upload, PP-to-main, verify signal mapping, dry-run at low speed, monitor, stop. Mark every step `[UNVERIFIED]` until run on real hardware.

## Acceptance

- [ ] E2E against the mock server: connect, upload a module, set PP to main, start, stream execution state, stop, disconnect.
- [ ] Failure injection (bad auth, timeout, rejected upload) produces the specified actionable errors.
- [ ] Live checklist document exists and every step is marked `[UNVERIFIED]` (until real hardware says otherwise).
