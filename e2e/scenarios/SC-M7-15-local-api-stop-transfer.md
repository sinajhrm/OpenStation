# SC-M7-15 — Other programs drive OpenStation (the local API), simulations stop when asked, and every build leaves a transfer archive

**Milestone:** M7-slice (station and backup alike)
**Automation:** `crates/openstation-app/tests/local_api_stop.rs` (3 tests: a program finds the API through its connection file and builds a path, several commands per line, a refusal named, the file removed with the server; a wrong key — a browser-style HTTP request — gets nothing done; the station's run and a backup's job stop when asked, and run to the end when not) + unit tests in `server.rs` (a client with the key runs commands, one without is turned away; keys differ and compare whole), `virtual-controller` `exec.rs` (a run stops when asked), `settings.rs` + the Python client run by hand against `openstation-app --serve` and against the window (`--api PORT --api-file … --smoke-shot`, the screenshot shows the path the script made) + `openstation.cmd pack` / `run` by hand (the archive's contents listed, the packed Windows program started from a fresh folder).

## User goal
Make programs for the robot as easily as possible without losing control: let a script or another tool on this computer do anything the window can (build a cell from a list, program many plates, check every night) without opening the computer to others; stop a long simulation at once; and carry the latest OpenStation to another computer — Windows, Linux or macOS — as one file that runs there.

## Scenario
1. A server on a free port writes `api.txt` (port, key). A client reads it, connects, sends `token <key>` ("ready"), then `target.create …; target.create …; path.new name=FromApi` on one line (the last answer), two `path.add` lines, one with an unknown target (refused, named), `program.check` ("builds"). The station has the path with two moves; `api.txt` is gone when the server stops.
2. A browser-style request (`POST / HTTP/1.1 …` then `object.delete objects=*`) is turned away at its first line; nothing reaches the window.
3. The station's program with a stop flag already set ends with `stopped`; without it, it runs to the end. A backup's run job with its stop flag set ends with `stopped`.
4. By hand: `openstation-app --serve 47911 --api-file …` and `python scripts/openstation_client.py --api-file … "station.new" … "program.check"` — eight commands, a path built, `builds (0 notes)`; a wrong command exits 1 naming it.
5. By hand: the window started with `--api 47913 --api-file … --smoke-shot …`; the Python client creates two targets and a path, selects it; the screenshot shows `PyPath` in the tree.
6. By hand: `openstation.cmd pack` writes `dist/OpenStation-transfer.zip` with the sources, launchers, docs, scripts, `TRANSFER.md` and `bin/windows-x64/openstation-app.exe`, without the private samples or build output; the exe has no `VCRUNTIME140.dll` import and starts from a folder outside the checkout.

## Expected
- The API is off unless switched on; it answers only on 127.0.0.1 and only after the key; each command is one undo step and shows in the Command line.
- Stop ends a computation at its next instruction (no thread left running a whole program).
- After every successful build of the app the transfer archive is current; nothing private goes in.

## Not covered (honest)
- `openstation.sh pack` and the archive unpacked and built on Linux or macOS [UNVERIFIED] (no POSIX shell or second system here).
- The packed Windows program on a second, fresh Windows PC [UNVERIFIED] (started here from a folder outside the checkout only).
- A person ticking the Automation preference by hand [UNVERIFIED] (the same `start_api` path is driven by `--api`).
