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

Automation: the "App smoke run" steps at the end of the `check` job in
`.github/workflows/ci.yml` run this on all three OSes (Linux under `xvfb-run`
with software Vulkan), on the program that job has just built. Until
2026-12-23 they were a job of their own (`e2e-smoke`, shown as `app-smoke`).
On the development PC: `openstation.cmd smoke`.

Status (2026-12-23): **verified in CI on Windows, macOS and Linux.** CI run
51475565364 (commit 8fcb641): the job `app-smoke` printed
"smoke: window opened and closed cleanly" on `windows-latest`, `macos-latest`
and `ubuntu-latest`. Linux ran under a virtual X display with Mesa's software
Vulkan driver, so a real Linux desktop session (X11 or Wayland) is still
[UNVERIFIED]. On Windows it has also passed locally since 2026-12-03.

Earlier status (2026-12-03): implemented; [UNVERIFIED] in CI — there was no
GitHub remote yet.
