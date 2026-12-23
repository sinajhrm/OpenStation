# Quality Bar

**Read when:** setting or checking performance budgets, release packaging, security review, or accessibility work.
**Related:** [conventions.md](conventions.md) · [testing.md](testing.md) · [charter.md](charter.md) (release definition)

## Performance budgets (CI-checked where possible)

- 60 fps viewport at 1M triangles.
- Station load under 1 s.
- Headless simulation step at 1 kHz or better.
- M1 parse budget: 5,000-line RAPID module under 100 ms on CI hardware.
- `criterion` benchmarks with a 20% regression gate.

## Packaging (from M4 onward)

- Installers: Windows MSI/NSIS, macOS dmg, Linux AppImage + deb — all built in CI.
- Semver tags; CHANGELOG maintained.

## Security and robustness

- No dynamic `eval` of any kind.
- Archive extraction guarded against zip-slip and size bombs.
- Controller credentials in the OS keyring — never plaintext, never logged.
- All network input validated.
- Diagnostics-bundle export (log tail + station summary + versions) for support.

## Accessibility basics

- Keyboard path for every primary action.
- Visible focus.
- No color-only status signals.
