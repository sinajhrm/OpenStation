# SC-M0-01

```
SCENARIO SC-M0-01: Application shell launches and exits cleanly
  GIVEN  a built openstation-app binary and a display (real, or virtual via xvfb)
  WHEN   the application is started with the --smoke flag
  THEN   the process creates the "OpenStation" window, renders at least one
         frame, closes itself after the second frame, exits with code 0, and
         prints "smoke: window opened and closed cleanly"
  TAGS:  M0 app-shell
```

Automation: the `e2e-smoke` job in `.github/workflows/ci.yml` runs this on all
three OSes (Linux under `xvfb-run` with software Vulkan).

Status (2026-12-03): implemented; **[UNVERIFIED] in CI** — no GitHub remote
yet (deferred by the user), and the local dev machine cannot run wgpu-linked
binaries on the windows-gnu toolchain (see `docs/progress.md`, toolchain
incident).
