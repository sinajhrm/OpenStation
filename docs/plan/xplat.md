# macOS and Linux: compile checks, HTTPS, the key store, launcher parity - brief

**Packages:** REL-c (split below into REL-c1 ... REL-c6) - **Closes:** no box by itself. It prepares M0 "Blank application window opens on all three OSes" and the release boxes that need CI. CI now exists on Windows, Linux and macOS (N1, N3): every check below says whether it runs in CI and on which system, and a macOS/Linux row turns from [UNVERIFIED] to verified only with quoted CI output (REL-c6). It also removes the M8 limit "macOS/Linux (the HTTPS backend and secret store) are [UNVERIFIED] until built there" (m8-ai.md:318): the logic is tested on the development PC, the platforms by CI. - **Researched:** 2026-12-23

**Reconciled with the plan 2026-12-23:** applied the decisions of record (D8 system tools pending the user's OK with ADR-013 as the fallback, D9 targets allowed, D24 no OS clipboard off Windows, D6 netguard purposes in every new spawn and HTTP site, D11 private primitives, D15 command kind, D16 test secrets API, D30 scenario ids), the critic's file-overlap order (F14-F19) and the wave placement, removed the off-Windows clipboard work, moved SC-M8-30 into REL-c3, and made the brief safe for a public repository.

**Checked by a second pass 2026-12-23:** 22 facts confirmed, 3 corrected (4, 12, 13: quotes and a Schannel caveat), 0 moved to unverified; 4 assumptions settled by sources opened in the second pass (A-X2, A-X8, A-X11 and part of A-X6) and 9 facts added (26-34). The design changed in these places: the curl config uses `include`, not `dump-header`; an inline body is never read as `@file`; the Keychain value goes in as hex (`-X`) and is read back to check it; there is a secret cache, because Preferences reads the store every frame; the recovery check also handles older builds; **Ubuntu's desktop image has no `curl` and no `secret-tool`** (Fact 26), so the launcher installs them and Question 1 says so; scenario ids SC-M0-04/05 (`release.md` uses SC-M0-02/03, D30); the client id is `visual-studio`. Corrections are marked "(second pass)".

Read with: `docs/completion-plan.md` (REL-c row), `docs/milestones/m8-ai.md` §9 (lines 237-247), ADR-013 in `docs/decisions.md` (lines 3183-3191), the ADR-011 `rfd` note (decisions.md:1734-1740), ADR-012 (in-app clipboard off Windows), and from other briefs: `docs/plan/m8-s6-everywhere.md` §1 (netguard, M8-3c1) and §2 (Redactor, `with_store`, M8-3c3), `docs/plan/m8-s2.md` (M8-2a6: `HttpRequest.timeout_ms`, `HttpError::Unreachable { host, why: Reach }`), `docs/plan/release.md` (REL-a diagnostics, REL-b CI jobs), `docs/plan/m6-rws.md` (M6-a4 writes into `http_local.rs`).

---

## What exists

### Platform-specific code in the workspace (complete list, from a grep for `cfg(windows)`, `cfg(not(windows))`, `cfg!(`, `target_os`, `windows-sys`, `Command::new`, `APPDATA`/`HOME`/`XDG_`)

| # | Piece | Windows does | macOS / Linux do today | Where |
|---|---|---|---|---|
| 1 | HTTPS transport for AI providers | WinHTTP: system proxy (auto/PAC), system certificates, streamed body, cancel between chunks | `http::Unavailable`: every request fails with `HttpError::Unsupported("AI providers over HTTPS are not built for this system yet (Windows only for now)")`. It compiles. | `crates/ai-core/src/http.rs:196-224`; `crates/ai-core/src/winhttp.rs:1-271`; `crates/ai-core/src/lib.rs:25-26` (`#[cfg(windows)] pub mod winhttp`) |
| 2 | Provider key store | Credential Manager, generic credential `OpenStation/ai/<id>`, `CRED_PERSIST_LOCAL_MACHINE` | `secrets::NoStore`: `get` gives `None`, `set` fails with "this system has no credential store in OpenStation yet: use an environment variable or a token command". Env keys and token commands work. | `crates/ai-core/src/secrets.rs:64-93` (NoStore, `system()`), `:95-192` (Windows), `:322-335` (opt-in real test). Today the app holds one store per process through `AiSettings::secrets_for` (`crates/openstation-app/src/assistant.rs:583-593`, a `OnceLock<Box<dyn SecretStore>>`); M8-3c3 replaces it with `AiSettings::with_store(folder, store)`, `keys_in_memory()` and `ai.secrets()` (D16). **(second pass) The store is read on every frame:** Preferences, AI providers, calls `store.get(key_name(id))` for each `StoredKey` provider to print "key kept" or "no key" (`ui/assistant.rs:1126-1137`). `ai.provider.list` does the same once per call (`api/assistcmds.rs:185-191`). Fast with Credential Manager; with a child process per call it would stall the UI (see Approach 3, cache). |
| 3 | Token helper command | `cmd /C <command>` | `sh -c <command>` (already portable) | `crates/ai-core/src/secrets.rs:210-218`; M8-3c1 guards it with `Purpose::TokenHelper` |
| 4 | `windows-sys` features | ai-core: `Win32_Foundation`, `Win32_Networking_WinHttp`, `Win32_Security_Credentials`; app: `Win32_Foundation`, `Win32_System_DataExchange`, `Win32_System_Memory`, `Win32_System_Ole` | not compiled (`[target.'cfg(windows)'.dependencies]`) | `crates/ai-core/Cargo.toml:18-19`; `crates/openstation-app/Cargo.toml:42-43` |
| 5 | System clipboard (text) | Win32 clipboard, CRLF on the way out | `osclip::AVAILABLE == false`; `get_text` gives `None`, `set_text` gives `false`; the app uses egui's in-app clipboard only. **This stays so (D24, ADR-012).** | `crates/openstation-app/src/osclip.rs:16, 30-34, 38-166, 168-182`. The Windows test `text_round_trips_through_the_system_clipboard` (`osclip.rs:193-212`) writes the user's real clipboard on every test run and puts the old text back afterwards. That conflicts with the house rule that tests never touch the user's clipboard (it was there before this work; Question 2). |
| 6 | Autosave "is that copy's app still running?" | `<id>.lock` opened with `share_mode(0)`: a running app's lock cannot be opened | no lock detection: a copy younger than 1 h counts as running (`STALE_AFTER = 3600 s`). A crashed app's copy is not offered for an hour. | `crates/openstation-app/src/recovery.rs:7-12, 22-23, 39-49, 108-124`; tests `recovery.rs:162-167`, `tests/e2e_scenarios.rs:1966-1972` (the recovery step is skipped off Windows) |
| 7 | Settings folder | `%APPDATA%\OpenStation` | macOS `~/Library/Application Support/OpenStation`; elsewhere `$XDG_CONFIG_HOME/openstation` or `~/.config/openstation` | `crates/openstation-app/src/recent.rs:27-46` (used by settings, recovery, `api.txt`) |
| 8 | Path compare for the recent list | ignores letter case | exact | `recent.rs:50-56` |
| 9 | `api.txt` (local API port **and key**) | written with default ACL in `%APPDATA%` (per user) | written with `std::fs::write`, so the mode comes from the umask (normally 0644: **other local users can read the key**) | `crates/openstation-app/src/server.rs:173-185` |
| 10 | MCP client config paths | `%USERPROFILE%`, `%APPDATA%\Claude\...` | `$HOME`; Claude Desktop under `~/Library/Application Support/Claude` (macOS) or `$XDG_CONFIG_HOME/Claude` | `crates/openstation-app/src/mcpserve.rs:521-561` |
| 11 | "Windows agents" (odr.exe, MCPB manifest) and "Visual Studio" clients | offered | still listed in Preferences on every system; on macOS/Linux "Write its settings" ends at "this Windows has no on-device agent registry" | `mcpserve.rs:423-437, 676-688, 729-790`; `ui/aiwin.rs:608-620`. Their command ids are **`visual-studio`** and **`windows`** (`mcpserve.rs:449-450`); `vscode` is an alias for `github-copilot` (`:481`). |
| 12 | UI text about keys | "Kept in the system's credential store (Windows Credential Manager) ..." | the same Windows-only text | `crates/openstation-app/src/i18n.rs:2940` (`AiPrefKeyTip`) |
| 13 | C runtime linked in | `.cargo/config.toml`: `+crt-static` for `x86_64-pc-windows-msvc` only | nothing | `.cargo/config.toml` |
| 14 | Window and dialogs | eframe (wgpu) + rfd | eframe features `wayland`, `x11` already on; rfd default features (`xdg-portal` on Linux; native panels on macOS) | `crates/openstation-app/Cargo.toml:30, 33` |
| 15 | HTTP test against a local server | `crates/ai-core/tests/winhttp_local.rs` (`#![cfg(windows)]`; helper `serve` `:17`, tests at `:62`, `:127`, `:161`). M8-2a6, M8-3b-4 and M8-3c1 (`netguard::allow`) add to it before REL-c2 renames it (F16). | not compiled | as named |
| 16 | **(second pass)** Where the engine gets its transport | `ai.test` (`api/assistcmds.rs:337`) and `ai.ask` (`:392-393`) call `ai_core::http::system()` directly; the window takes `Arc::from(http::system())` once (`ui/assistant.rs:94-98`) | same | there is **no seam to choose a transport through the engine**. Library functions do take one: `assistant::ask_headless(app, &ai, transport: Arc<dyn Transport>, ...)` (`assistant.rs:801`), `assistant::session::Session::new(.., transport: Arc<dyn Transport>, ..)` (`assistant/session.rs:137,150`), `ai_core::Client { transport: &dyn Transport, .. }` (`ai-core/src/client.rs:107`). The existing E2E SC-M8-02 injects a scripted `Transport` this way (`tests/assistant_chat.rs:12-27`). |
| 17 | **(second pass)** Engine command table | `Spec { name, summary, params, edits, run }` entries in `crates/openstation-app/src/api/commands.rs` (e.g. `ai.test` at `:1251-1260`); D15 adds an explicit `kind` (Read, Edit, Setting, File, Controller) | same | a new command is one `Spec` there plus its `run` function |

No other crate (`mcp`, `controller-comms`, `backup`, `kine`, `rapid-core`, `station-model`, `viewport`, `virtual-controller`, `program-ir`, `automation-api`) has platform-specific code. `mcp` and the local API use `std::net` only. Random keys use `RandomState` (`server.rs:113-127`, `mcp/src/lib.rs:87-101`), which is portable.

### Planned by other packages that this brief builds on

- **netguard (D6, M8-3c1, wave 9; new crate pending the user's OK, fallback a module in `ai-core`).** `netguard::check(purpose, reach) -> Result<(), Denied>` immediately before every OS network or spawn call; `HttpRequest.purpose` (default `AiProvider`; M8-3a sets `SignIn`); the source scan `crates/openstation-app/tests/network_sites.rs` fails on any `Command::new`, `TcpStream::connect`, `TcpListener::bind` ... in `src` that is not listed with its purpose and guarded. Tests that send through a real transport call `netguard::allow(|p| p.assistant = true)` first.
- **Timeouts and reach errors (M8-2a6, wave 6).** `HttpRequest.timeout_ms: Option<u32>` (receive timeout; default 300 000) and `HttpError::Unreachable { host, why: Reach }` with `Reach::{NoName, NoConnection, TimedOut, Reset, Certificate}`; m8-s2 leaves the curl exit-code mapping to REL-c2.
- **Secrets in tests and redaction (D16, M8-3c3, wave 10).** `AiSettings::with_store(folder, store)`, `keys_in_memory()`, `ai.secrets()`; `ai_core::secrets::Redactor::scrub` removes every registered secret from text; one `SECRET_KEYS` list. M8-3c3 also writes a fake provider (Anthropic SSE on `127.0.0.1:0`) for its planted-secret test.
- **ai-core file order (F14, F15).** `http.rs` / transports: REL-c2 after M8-3c1. `secrets.rs`: M8-3b-2 -> M8-3a4 -> M8-3c1 -> M8-3c3 -> REL-c3 (REL-c3 splits the file last).

### Locked crates for the other systems (from `cargo tree --offline`, run 2026-12-23)

- `cargo tree --offline --workspace --target x86_64-unknown-linux-gnu -e all`: 258 crates. `--target aarch64-apple-darwin` and `x86_64-apple-darwin`: 194 each. **Every one of them is in the local registry** (`%USERPROFILE%\.cargo\registry\src\index.crates.io-*`, and the `.crate` files in `registry\cache`). Nothing has to be downloaded to check these targets.
- Linux-only crates (compared with the Windows tree): the winit/sctk/wayland stack (`wayland-*`, `smithay-client-toolkit`, `calloop*`), `x11-dl`, `x11rb`, `xkbcommon-dl`, `accesskit_unix` + `atspi*`, `zbus` 5.19 + `zvariant*` and the async-io family (`async-io`, `async-executor`, `blocking`, `polling`, `rustix` 0.38 and 1.1, `linux-raw-sys`), `cc` 1.12 and `pkg-config` 0.3.34 (build dependencies), `memmap2`, `quick-xml`.
- macOS-only crates: `objc2` 0.5/0.6, `objc2-*` (app-kit, foundation, metal, quartz-core, core-graphics, uniform-type-identifiers), `objc-sys`, `block2`, `dispatch*`, `core-foundation` 0.9, `core-graphics` 0.23, `accesskit_macos`, `raw-window-metal`, `wgpu-core-deps-apple`.
- **No** `ring`, `aws-lc-*`, `rustls`, `openssl*`, `security-framework` or `keyring` in `Cargo.lock`.

### Build scripts in those trees and whether they need C or system libraries (sources read in the registry, features from `cargo tree -e features`)

| Crate | What its `build.rs` does with the features this workspace enables |
|---|---|
| `wayland-backend` 0.3.17 | compiles C (`cc`) **only if** feature `log` is on. Enabled: `client_system`, `default`. No `log`: no C. |
| `wayland-sys` 0.31.11 | returns at once when feature `dlopen` is on ("Do not link to anything"). Enabled: `client`, `dlopen`, `egl`. No pkg-config call. |
| `x11-dl` 2.21.0 | calls `pkg_config::get_variable` per library and writes `None` when it fails (`Err(_) => "None"`); prints `rustc-link-lib=dl` (used only when linking). Does not fail without pkg-config. |
| `smithay-client-toolkit` 0.19.2 | pkg-config only under feature `xkbcommon`. Enabled: `calloop`, `calloop-wayland-source`. Not called. |
| `khronos-egl` 6.0.0 | pkg-config only under feature `static`. Enabled: `dynamic`. Not called. |
| `objc-sys` 0.3.5 (macOS) | `cc` is optional, only with `unstable-exception`. Not enabled (`cc` is not in the macOS tree). |
| others (`libc`, `rustix`, `proc-macro2`, `serde*`, `wgpu*`, `naga`, `getrandom`, `zerocopy`, `ash`, `async-io`, `objc2`, `rfd`, `winit`, ...) | Rust only (cfg probes, `rustc-check-cfg`). |

### Toolchain on the development PC

The development PC is Windows, with no C compiler and no admin rights. `rust-toolchain.toml`: channel `stable` + clippy + rustfmt; workspace `rust-version = "1.95"` (`Cargo.toml`). Only the two Windows targets (`x86_64-pc-windows-gnu`, `x86_64-pc-windows-msvc`) are installed today; D9 allows adding `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin`. Windows ships `%SystemRoot%\System32\curl.exe`; the copy seen there is curl 8.23.0 with the Schannel TLS backend. Git for Windows (MinGit) has `sh.exe`, `dash.exe`, `sed`, `grep`, `find`, `touch`, `sort`, `xargs`, `tr`, `mktemp`, `b2sum` in `usr\bin`, but **no** `cksum.exe`/`sha256sum.exe`, and that `sh` is not on PATH. All 12 workspace packages live in `crates/<dir>/` with `name = "<dir>"` as the first `name =` line of their `Cargo.toml` (`members = ["crates/*"]`); `crates/` held 322 files at research time. `openstation.sh`, `scripts/openstation.ps1` are pure ASCII with LF line ends today (byte check, second pass); `.gitattributes` keeps `* text=auto eol=lf`, `*.cmd eol=crlf`.

### The launchers

`openstation.cmd` -> `scripts/openstation.ps1` (1 400 lines, Windows) and `openstation.sh` (796 lines, POSIX sh, Linux/macOS; on MINGW/MSYS/Cygwin it hands over to the ps1, `openstation.sh:41-46`; the ps1 hands over to the sh under pwsh on non-Windows, `openstation.ps1:47-53`).

| Area | `openstation.ps1` | `openstation.sh` |
|---|---|---|
| Commands | `'' start setup run build test check smoke doctor pack help` (`:1337`) | the same set (`:746-752`) |
| Command name | lower-cased (`:75`) | case-sensitive |
| `--linker vs\|xwin`, `--accept-microsoft-license` | real; a bad `--linker` value is a usage error (`:91-97`) | consumed and ignored (`:90-96`) |
| Target | always `--target x86_64-pc-windows-msvc` (`:26`, `:923`) | host target, no `--target` |
| Build folder | a checkout in a synced folder builds into `%LOCALAPPDATA%\openstation-target` (`:238-251`) | `cargo metadata` target dir (`:182-185`); no synced-folder rule |
| **Source guard** (files put back with older dates) | SHA-256 of every file under `crates\` recorded per profile after each build attempt in `<target>\<triple>\<profile>\.openstation-sources` (line 1 `openstation-sources 1`, line 2 the attempt's start in ticks, then `<HASH> <relative path>`); before the next build, a file whose date is not newer than the recorded start (`-le`) and whose hash differs from the record **or is missing from it** marks its package (longest `cargo metadata` manifest-dir prefix), which gets `cargo clean --target <triple> -p <name>` (`--release` for release). If any clean fails, no new record is written, so the next run looks again (`:439-582`; `Find-RestoredSources :496-509`, `Repair-RestoredSources :526-563`, `Save-SourceStamp :565-582`; used by build `:919-930`, test `:947-956`, check `:958-980`) | **none** (USER_GUIDE.md:1952 says so) |
| Readiness | link probe + stamp (`Test-LinkProbe`, `Test-ReadyStamp`) | link probe + stamp (`:155-180`, `:206-223`) |
| Setup | rustup-init with published SHA-256; VS Build Tools via winget or the xwin kit | rustup via `curl ... sh.rustup.rs` (`install_rustup :356-376`, dies if `curl` is missing); `xcode-select --install`; apt/dnf/pacman lists marked `ASSUMPTION` (`:228-230`, `linux_packages :274-318`). The lists already install a C toolchain (`build-essential` / `gcc` / `base-devel`, `:283-289`) with sudo after a confirmation, and add `curl ca-certificates` only when rustup is about to be downloaded (`:276-277`) |
| doctor rows | processor (ARM64 note), rustup, rust, components, **target std**, link probe, **linker**, build output, app **with build time**, **sources**, work folder (`:1202-1271`) | rustup, rust, components, **c toolchain**, link probe, **display libs / graphics libs** (Linux, advisory), build output, app, work folder (`:621-693`) |
| smoke | build, auto-pack, `--smoke-shot`, screenshot must be non-empty (`:982-995`) | same, plus `xvfb-run -a` when Linux has no `DISPLAY`/`WAYLAND_DISPLAY` (`:600-619`) |
| pack | `dist\OpenStation-transfer.zip`, LF for Unix scripts, `bin/windows-x64/openstation-app.exe`, stale-exe rule, `--offline-sources` (`:1007-1198`) | `dist/OpenStation-transfer.tar.gz`, `bin/<platform>-<arch>/openstation-app`, same stale-exe and up-to-date rules, `cp -p` keeps dates (`:437-535`) |
| final doctor line | "everything needed to build and run is in place." | "everything needed to build is in place." |

Launcher commands other packages add to **both** scripts before REL-c5 lands (F18): `perf` (M2-b1), `northstar` (M4-e2), the pack deny-list (M8-3c3), `pack --with-python` / `--with-extensions` (M8-4a4), `fmt` and `lint` (M8-6a2), `installer` (REL-b1; Windows only, the sh prints that it is Windows-only), `OPENSTATION_COMMIT` in `pack`/`installer` (REL-b4).

What was run (progress.md:1512-1521, 328-330): the ps1 for real on the development PC; the sh only with `dash -n`, `bash -n` and under Git's sh with the test-only `OPENSTATION_PLATFORM=linux` (help, usage errors, doctor, `setup --dry-run`). **Never run:** the sh on real Linux or macOS, any install branch, the apt/dnf/pacman package names, `xcode-select`, `xvfb-run` smoke, `openstation.sh pack` and its archive. CI (below) can now run the sh on real Linux and macOS.

### CI file

`.github/workflows/ci.yml` exists (fmt, clippy -D, build, test on ubuntu/windows/macos; `e2e-smoke` with `xvfb-run` and `mesa-vulkan-drivers` on Linux). A public GitHub remote exists now (N1), so it can run; REL-b5 publishes the history and quotes the first run, REL-b3 extends the jobs, and REL-c6 adds this brief's jobs. REL-b owns the file.

---

## What is missing

- **Compile checks for Linux and macOS from the development PC before pushing.** CI's native clippy on `ubuntu-latest` and `macos-latest` now catches `cfg(not(windows))` warnings after a push; nothing catches them locally before it.
- **HTTPS on macOS and Linux** (gap 1). ADR-013 planned `ureq` + `rustls` + `rustls-platform-verifier`. Not built.
- **The key store on macOS and Linux** (gap 2). ADR-013 planned `keyring`. Not built.
- **Autosave lock detection off Windows** (gap 6): a crashed run's copy waits an hour.
- **`api.txt` mode on Unix** (gap 9): the local API key is readable by other users.
- **Windows-only items shown on other systems** (gaps 11, 12).
- **Launcher parity:** the sh has no source guard and no `sources` row; doctor rows differ; there is no check that the two scripts keep the same commands and options; later briefs add commands (list above) to both scripts.
- **A way for the user and REL-a's diagnostics to see what this system supports** (transport, key store, clipboard, lock kind): no engine command reports it.
- **(second pass) The run-time tools on Linux:** Ubuntu's desktop image has no `curl` or `secret-tool` (Fact 26). The Linux setup installs `curl` only before downloading rustup (`openstation.sh:276-277`) and never installs `libsecret-tools`.
- **(second pass) A key-store cache:** Preferences reads the store every frame (Fact 33). A store that starts a child process per read needs a cache before it ships.

Out of scope (D24, ADR-012 stands): a system clipboard on macOS and Linux. The in-app clipboard stays there.

---

## Facts

1. ureq's newest stable version is 3.6.0, licence MIT OR Apache-2.0, and its default `rustls` feature uses aws-lc-rs. Source: https://crates.io/api/v1/crates/ureq (read 2026-12-23): `"max_stable_version":"3.6.0"`, `"license":"MIT OR Apache-2.0"`; feature `rustls` = `rustls-no-provider` + `_aws-lc-rs` + `rustls-webpki-roots`; `platform-verifier` adds `rustls-platform-verifier`; `native-tls` uses "the platform's native TLS library".
2. rustls 0.23.49 is the newest stable; licence `Apache-2.0 OR ISC OR MIT`; its default features include `aws_lc_rs`, and `ring` is an alternative feature. Source: https://crates.io/api/v1/crates/rustls: `"default":["aws_lc_rs","logging","prefer-post-quantum","std","tls12"]`, `"ring":["dep:ring","webpki/ring"]`.
3. ring 0.17.14 is licensed `Apache-2.0 AND ISC`. Source: https://crates.io/api/v1/crates/ring: `"license":"Apache-2.0 AND ISC"`.
4. ring needs a C compiler. Source: https://github.com/briansmith/ring/blob/main/BUILDING.md (raw file read in the second pass): "*ring* currently requires a C (but not C++) toolchain." "When cross-compiling, a sysroot for the target is usually required too; ... `TARGET_CC` and `TARGET_AR` (or equivalents) must be set." (second pass: quote corrected; the first pass paraphrased it.) Note: m8-ai.md:241 already says ring "needs the C compiler those systems have": Linux and macOS builds need a C toolchain anyway to link (openstation.sh installs `build-essential`/`gcc`/`base-devel`, `:283-289`, or the Xcode command line tools). So a C compiler is a cost **on the development PC only**, not on Linux/macOS build machines or CI runners.
5. aws-lc-rs (non-FIPS) needs a C/C++ compiler (CMake, bindgen and Go are not needed). Source: https://aws.github.io/aws-lc-rs/requirements/index.html, table row Non-FIPS (`aws-lc-sys`): C/C++ Compiler "Required", CMake "Never required".
6. rustls-platform-verifier 0.7.1, MIT OR Apache-2.0, uses `rustls` with `default-features = false, features = ["std"]` (so the app must add a crypto provider). On Linux it uses `rustls-native-certs`; on Apple it uses `security-framework`. Sources: https://crates.io/api/v1/crates/rustls-platform-verifier (`"max_stable_version":"0.7.1"`, `"license":"MIT OR Apache-2.0"`); https://docs.rs/crate/rustls-platform-verifier/latest/source/Cargo.toml.orig: `rustls = { version = "0.23.27", default-features = false, features = ["std"] }`; unix non-Apple: `rustls-native-certs = "0.8"`; Apple: `security-framework = "3.5.0"`.
7. native-tls 0.2.18, MIT OR Apache-2.0, uses "Secure Transport on macOS" and "OpenSSL (via the `openssl` crate) on all other platforms". Sources: https://crates.io/api/v1/crates/native-tls; https://github.com/sfackler/rust-native-tls README.
8. openssl-sys's build script uses `cc` (`cc::Build::new()` ... `gcc.file("build/expando.c").try_expand()`) and finds OpenSSL through `find_normal` (pkg-config) unless vendored. Source: https://docs.rs/crate/openssl-sys/latest/source/build/main.rs.
9. Build scripts run before their package is built, including under `cargo check`. Source: https://doc.rust-lang.org/cargo/reference/build-scripts.html: "Just before a package is built, Cargo will compile a build script into an executable ... It will then run the script". cargo check "will essentially compile the packages without performing the final step of code generation" (https://doc.rust-lang.org/cargo/commands/cargo-check.html). So a crate whose build script compiles C (ring, aws-lc-sys, openssl-sys) cannot even be **checked** on the development PC: it has no C compiler.
10. `rustup target add` installs only the standard library. Source: https://rust-lang.github.io/rustup/cross-compilation.html: "`rustup target add` only installs the Rust standard library for a given target." "There are typically other tools necessary to cross-compile, particularly a linker."
11. curl reads its options from stdin with `-K -`; options go one per line; quoted values have escapes; one line may be up to 10 MB since 8.2.0; `-q` as the first argument skips the user's curlrc. Source: https://curl.se/docs/manpage.html, `-K, --config`: "Specify the filename to --config as minus "-" to make curl read the file from stdin." "Only write one option per physical line in the config file." Within double quotes the escapes are `\\`, `\"`, `\t`, `\n`, `\r`, `\v`. "A single line is required to be no more than 10 megabytes (since 8.2.0)." A URL in the file must use the `url` option: "you need to specify it using the --url option, and not by writing the URL on its own line." `-q, --disable`: "If used as the first parameter on the command line, the curlrc config file is not read or used."
12. curl options used by the design (same manpage, re-read in the second pass): `-N, --no-buffer` "Disable the buffering of the output stream."; `--noproxy` "Comma-separated list of hosts for which not to use a proxy, if one is specified. The only wildcard is a single "*" character, which matches all hosts, and effectively disables the proxy."; `--proto` "Limit what protocols to allow for transfers." with "`--proto =http,https` also only enables http and https"; `--speed-limit` / `--speed-time`: "If a transfer runs slower than speed-limit bytes per second during a speed-time period, the transfer is aborted."; `--connect-timeout` "Maximum time in seconds that you allow curl's connection to take."; `--suppress-connect-headers`: "do not output proxy CONNECT response headers. This option is meant to be used with --dump-header or --show-headers"; `-S, --show-error` "When used with --silent, it makes curl show an error message if it fails."; `--data-binary`: "Post data exactly as specified with no extra processing whatsoever." and "If you start the data with the letter @, the rest should be a filename." (second pass: quote corrected, and the `@` rule applies to **inline** data too, see Approach 2); `-D, --dump-header` "Write the received protocol headers to the specified file. ... Specify "-" as filename (a single minus) to have it written to stdout."; `-i, --show-headers` "This option makes the response headers get saved in the same stream/output as the data." and "This option was called --include before 8.10.0. The previous name remains functional."
13. curl takes proxies from the environment: `http_proxy` "is only available in lower case"; `HTTPS_PROXY` "Sets the proxy server to use for HTTPS"; `ALL_PROXY` "Sets the proxy server to use if no protocol-specific proxy is set"; `NO_PROXY` "list of hostnames that should not go through any proxy". `CURL_CA_BUNDLE` / `SSL_CERT_FILE` are used as the `--cacert` value and `SSL_CERT_DIR` as the `--capath` value. Each of the three is documented with: "This environment variable is ignored if Schannel is used as the TLS backend." That matters on Windows, where curl 8.23 uses Schannel. (Second pass: the Schannel caveat was added.) Same manpage, ENVIRONMENT.
14. curl exit codes: 6 "Could not resolve host", 7 "Failed to connect to host", 23 "Write error", 28 "Operation timeout", 35 "SSL connect error", 60 "Peer certificate cannot be authenticated with known CA certificates". Same manpage, EXIT CODES.
15. `--variable` (environment import with `%name`) exists only since 8.3.0. Same manpage: "Added in 8.3.0." (Reason the design does not use it: older distributions.)
16. Apple's `/usr/bin/curl` (LibreSSL) trusts the system trust store. Source: https://daniel.haxx.se/blog/2024/03/08/the-apple-curl-security-incident-12604/ quoting Apple Product Security: "Apple's version of OpenSSL (LibreSSL) intentionally uses the built-in system trust store as a default source of trust."
17. macOS `security`: "If the -i or -p options are provided, security will enter interactive mode and allow the user to enter multiple commands on stdin. When EOF is read from stdin security will exit."; `-i` "the user will be able to type commands on stdin until an EOF is encountered"; `add-generic-password [-a account] [-s service] [-w password] [options...] [-A|-T appPath] [keychain]` with `-a` "Specify account name (required)", `-s` "Specify service name (required)", `-U` "Update item if it already exists (if omitted, the item cannot already exist)", `-w` "Specify password to be added. Put at end of command to be prompted (recommended)", **`-X password` "Specify password data to be added as a hexadecimal string"** (second pass), and "By default, the application which creates an item is trusted to access its data without warning." (second pass); `find-generic-password ... -w` "Display the password(only) for the item found"; `delete-generic-password [-a account] [-s service]`; `-T` "Specify an application which may access this item". Source: https://keith.github.io/xcode-man-pages/security.1.html (the Xcode man page set; which macOS version it describes is not stated there).
18. Linux `secret-tool` (package `libsecret-tools`): `store --label='Label' {attribute} {value} ...`; "If the attributes match an already existing item, it will be updated instead of creating a new item." (second pass); "A password to store can also be piped in via stdin. The password will be the contents of stdin until EOF. If you provide a newline via stdin it will be stored as part of the password."; `lookup {attribute} {value} ...`; "If necessary an item will be unlocked." (second pass: a lookup may raise the desktop's unlock dialog); "When printing the password to a terminal or tty, an extra newline will be added after the password." (so through a pipe **no** newline is added); `clear`: "All unlocked items that match the attributes will be removed."; "On success 0 is returned, a non-zero failure code otherwise." Source: https://manpages.debian.org/testing/libsecret-tools/secret-tool.1.en.html.
19. keyring 4.2.0 (2026-08-29), MIT OR Apache-2.0; default feature `v1` = Apple keychain store + Windows store + zbus Secret Service store. Its Linux store `zbus-secret-service-keyring-store` 2.0.0 was published 2026-12-23 (features `crypto-openssl`, `crypto-rust`, `rt-default`, `rt-tokio`); the Apple store `apple-native-keyring-store` 1.0.3 uses `security-framework`. Sources: https://crates.io/api/v1/crates/keyring, https://crates.io/api/v1/crates/zbus-secret-service-keyring-store, https://crates.io/api/v1/crates/apple-native-keyring-store.
20. `std::fs::File::try_lock` is stable since 1.89.0; "This function currently corresponds to the flock function on Unix with the LOCK_EX and LOCK_NB flags, and the LockFileEx function on Windows with the LOCKFILE_EXCLUSIVE_LOCK and LOCKFILE_FAIL_IMMEDIATELY flags"; "Returns Err(TryLockError::WouldBlock) if a different lock is already held on this file (via another handle/descriptor)."; "This acquires an exclusive lock; no other file handle to this file, in this or any other process, may acquire another lock." (second pass: this sentence makes the single-process test valid on every system); "The lock will be released when this file (along with any other file descriptors/handles duplicated or inherited from it) is closed, or if the unlock method is called."; "On Windows, locking a file will fail if the file is opened only for append." Source: https://doc.rust-lang.org/std/fs/struct.File.html (1.100.1 docs). Workspace `rust-version` 1.95 is above 1.89.
21. `pbcopy` "takes the standard input and places it in the specified pasteboard. ... The input is placed in the pasteboard as plain text data unless it begins with the Encapsulated PostScript (EPS) file header or the Rich Text Format (RTF) file header"; `pbpaste` "writes it to the standard output. It normally looks first for plain text data"; `-Prefer txt` asks for plain text first; "setting the environment variable LANG=en_US.UTF-8 will cause pbcopy and pbpaste to use UTF-8 for input and output." Source: https://keith.github.io/xcode-man-pages/pbcopy.1.html. (Not used since D24 kept the OS clipboard off macOS/Linux out of scope; kept for the record.)
22. `wl-copy` (package `wl-clipboard`): "If no text is given, wl-copy copies data from its standard input."; "By default, wl-copy forks and serves data requests in the background"; `-t, --type`: "wl-paste also accepts generic type names such as text and image"; BUGS: "wl-clipboard is not always able to detect that a MIME type is textual ... The workaround ... is to specify the desired MIME type explicitly, such as wl-copy --type text/plain."; "In some cases the Wayland compositor doesn't give focus to the popup surface, which prevents wl-clipboard from accessing the clipboard and manifests as a hang." (second pass); `wl-paste -n, --no-newline`: "Do not append a newline character after the pasted clipboard content." Source: https://manpages.debian.org/testing/wl-clipboard/wl-copy.1.en.html. (Not used since D24; kept for the record.)
23. `xclip`: `-selection` "options are "primary" to use XA_PRIMARY (default), "secondary" for XA_SECONDARY or "clipboard" for XA_CLIPBOARD"; `-o` "print the selection to standard out"; `-i` (default) reads stdin; `-silent` "fork into the background to wait for requests, no informational output, errors only (default)". Source: https://manpages.debian.org/testing/xclip/xclip.1.en.html. (Not used since D24; kept for the record.)
24. POSIX `cksum` "shall calculate and write to standard output a cyclic redundancy check (CRC) for each input file", output `"%u %d %s\n", <checksum>, <# of octets>, <pathname>`. Source: https://pubs.opengroup.org/onlinepubs/9799919799/utilities/cksum.html. POSIX `find -newer file` is true "if the modification time of the current file is more recent than the modification time of the file named by the pathname file" (https://pubs.opengroup.org/onlinepubs/9799919799/utilities/find.html). POSIX `touch -r ref_file`: "Use the corresponding time of the file named by the pathname ref_file instead of the current time." (https://pubs.opengroup.org/onlinepubs/9799919799/utilities/touch.html).
25. This repository: every crate of the Linux and macOS trees is in the local cargo cache (from `cargo tree --offline`, see What exists; the second pass spot-checked `wayland-backend-0.3.17`, `wayland-sys-0.31.11`, `x11-dl-2.21.0` and `objc-sys-0.3.5` in `registry\src` and `registry\cache`). No locked crate's build script in those trees compiles C or calls pkg-config with the features this workspace enables. The build.rs sources are quoted in What exists; the second pass re-read `wayland-backend` (`cc` only under `CARGO_FEATURE_LOG`) and `wayland-sys` (`if ... CARGO_FEATURE_DLOPEN ... // Do not link to anything ... return;`).
26. **(second pass) Ubuntu's desktop images ship neither the `curl` program nor `secret-tool`, `wl-clipboard` or `xclip`; they do ship the libcurl library, libsecret and GNOME Keyring.** Sources, the official image manifests (one line per installed package, `<name>\t<version>`):
    - https://releases.ubuntu.com/24.04/ubuntu-24.04.5.1-desktop-amd64.manifest (1 836 lines). It has `libcurl4t64:amd64 8.5.0-2ubuntu10.13`, `libcurl3t64-gnutls:amd64 ...`, `wget 1.21.4-1ubuntu4.5`, `libsecret-1-0:amd64 0.21.4-1build3`, `gnome-keyring 46.1-2ubuntu0.2`, `xdg-desktop-portal 1.18.4-...` and `openssl 3.0.13-...`. It has **no** line starting with `curl`, `libsecret-tools`, `wl-clipboard` or `xclip`.
    - https://releases.ubuntu.com/26.04/ubuntu-26.04.1-desktop-amd64.manifest (1 829 lines). It has `libcurl4t64:amd64 8.18.0-1ubuntu2.4`, `libsecret-1-0:amd64 0.21.7-2build1`, `gnome-keyring 50.0-1` and `wget 1.25.0-...`. It has **no** `curl`, `libsecret-tools`, `wl-clipboard` or `xclip`.

    These manifests list the live image. That the installed system has the same set is inferred, not read.
27. **(second pass) Windows' bundled curl 8.23 accepts the planned config on stdin.** Run on the development PC, against a closed local port: `url`, `request`, `silent`, `show-error`, `no-buffer`, `include`, `suppress-connect-headers`, `proto = "=http,https"`, `connect-timeout`, `speed-limit`, `speed-time`, `noproxy = "*"`, `header = "Expect:"`, `header = "Content-Type: application/json"` and `data-binary = "{\"a\":\"x\\ty\"}"` were piped to `curl.exe -q -K -`. The output was `curl: (7) Failed to connect to 127.0.0.1:9 after 0 ms: Could not connect to server`, exit 7. A config line with an unknown option gave `curl: <stdin>:2 config file option 'no-such-option-xyz' is unknown` and exit 2. How older curls treat an unknown config option was not tested.
28. **(second pass) Config file syntax.** Same manpage, `-K, --config`: "Long option names can optionally be given in the config file without the initial double dashes and if so, the colon or equals characters can be used as separators." "If the parameter contains whitespace or starts with a colon (:) or equals sign (=), it must be specified enclosed within double quotes ("like this")." "If the first non-blank column of a config line is a '#' character, that line is treated as a comment."
29. **(second pass) curl's exit code 2** is "Failed to initialize." (manpage, EXIT CODES). That is the code observed in Fact 27 for an unknown config option on 8.23.
30. **Scenario ids (D30).** SC-M0-02 (first run) and SC-M0-03 (diagnostics and crash report) belong to `docs/plan/release.md`; this brief has SC-M0-04 (launchers), SC-M0-05 (`system.info`) and SC-M8-30 (system HTTPS and keys). At research time a grep of `docs/plan/` and `e2e/` found SC-M8-30 unused.
31. **(second pass) This repository: `ai.key` stores through `ai.secrets().set(..)` on the caller's thread** (`api/assistcmds.rs:266-289`). `ai.provider.remove` deletes the key (`:239`).
32. **(second pass) This repository: Linux setup already asks for sudo to install packages** (`openstation.sh:296-317`), so adding `curl` and `libsecret-tools` to its lists adds no new kind of prompt.
33. **(second pass) This repository: `ui/assistant.rs:1126-1137` reads the key store once per `StoredKey` provider on every frame** while Preferences, AI providers, is shown (see What exists, row 2).
34. **(second pass) This repository: ADR-013 justified the planned crates by the proxy argument for Windows only.** decisions.md:3185 says of WinHTTP: "A Rust TLS stack would not handle authenticated proxies". For macOS/Linux it only names the crates (`:3186-3187`), with no reason given against the systems' own tools.

---

## Assumptions / unverified

- **A-X1. `cargo check`/`clippy` for `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` succeed on the development PC after `rustup target add`** (allowed by D9). Evidence: Facts 9, 10, 25. Not run: the targets' `rust-std` is not installed yet. The first run of REL-c1 settles it. Possible surprises: host-side build scripts that probe the C compiler (none found), and code warnings in `cfg(not(windows))` branches. CI's native clippy on `ubuntu-latest` and `macos-latest` is the independent check.
- **A-X2. (settled in the second pass)** `include` is the original name of `-i` and "The previous name remains functional" after the 8.10.0 rename (Fact 12). curl 8.23 accepted it (Fact 27). The design uses `include`, which works on old and new curls, and **not** `dump-header = "-"`: only `-i` is documented to put headers "in the same stream/output as the data", so the order of head and body is guaranteed.
- **A-X3. Config lines before curl 8.2.0 have no smaller limit than 10 MB.** Not documented. The design inlines bodies only up to 1 MiB and uses a private temporary file above that.
- **A-X4. curl's HTTP/2 output with `include` starts with `HTTP/2 200`.** Not read. The parser accepts any `HTTP/<version> <code>` status line, so it does not matter. Seen for real in CI on macOS/Linux when the provider test runs (REL-c6, optional network job).
- **A-X5. curl availability.** macOS ships `/usr/bin/curl` (Fact 16 shows Apple builds and ships it; no Apple statement of presence on every version was opened). **Ubuntu desktop does not ship the `curl` program** (Fact 26, 24.04 and 26.04 image manifests); Fedora and others not checked. Consequences: the launcher's Linux setup installs `curl` always (not only before rustup); `doctor` and `system.info` say "install curl"; a future `.deb` (REL-b2) must declare it. An AppImage user without curl gets the clear error only.
- **A-X6. macOS `security -i` line parsing** (how quotes and backslashes in an interactive line are read) is not documented. Second pass: the value no longer needs quoting, because it goes in as hex through `-X` (Fact 17). Only the account name stays in the line, and OpenStation refuses names outside `[A-Za-z0-9._/-]` on macOS, so it needs no quoting either. Still unverified: that `security -i` reads commands from a **pipe** (the man page says "type commands on stdin"), and its exit status when an inner command fails. Mitigation in the design: after every `set`, read the item back with `find-generic-password -w` and compare. Settled by REL-c6's opt-in Keychain job on `macos-latest`.
- **A-X7. macOS `security find-generic-password` exits 44 when no item exists, with stderr "The specified item could not be found in the keychain."** Not read. The design treats a non-zero exit whose stderr contains "could not be found" as "no key", and anything else as an error. Settled by the same macOS job.
- **A-X8. (partly settled in the second pass)** The man page states: "By default, the application which creates an item is trusted to access its data without warning." (Fact 17). So an item created by `/usr/bin/security` is readable again by `/usr/bin/security` without a prompt. Any process of the user can therefore run `security find-generic-password -w` for OpenStation's item. That is the same exposure as a Windows generic credential (any process of the user can call `CredReadW`). Still unverified: that `find-generic-password -w` prints a printable-ASCII password as-is (and not as hex). The design therefore accepts printable ASCII values only on macOS (API keys and OAuth tokens are). Also unverified: that `keyring` items would prompt again after each rebuild of an unsigned binary.
- **A-X9. `secret-tool lookup` exits non-zero with empty stdout when nothing matches.** Fact 18 says only "non-zero failure code otherwise". Settled in the second pass: through a pipe no newline is added (Fact 18), so the design does **not** trim the output. Values with CR/LF are refused at `set`, and `secrets::headers` trims keys anyway (`secrets.rs:259-261`). Settled by REL-c6's optional Secret Service job.
- **A-X10. Linux desktops run a Secret Service (GNOME Keyring or KWallet).** Ubuntu's desktop image includes `gnome-keyring` (Fact 26); others not checked. Without one, `secret-tool` fails and OpenStation says to use an environment variable or a token command.
- **A-X11. (settled as documentation; runtime off Windows settled by CI)** Fact 20: "no other file handle to this file, in this or any other process, may acquire another lock", so the single-process test is valid on every system. It runs in CI on all three systems once REL-c4 lands.
- **A-X12. (not applicable since D24)** The clipboard tools' behaviour is no longer used.
- **A-X13. The sh guard's hash tool differs from the ps1's.** It is the first of `sha256sum`, `shasum -a 256`, `cksum` (POSIX, Fact 24) and `b2sum` that is found. A CRC detects changed file content well enough here (the threat is stale dates, not an attacker). On the development PC only `b2sum` exists (MinGit). Whether macOS has `sha256sum` was not checked; `shasum` is expected but not verified. REL-c6's `doctor` job prints which tool each runner used.
- **A-X14. (second pass) Package names outside Debian/Ubuntu.** `libsecret-tools` (Debian/Ubuntu, Fact 18's URL path) is sourced. The Fedora and Arch names (`libsecret` and `curl` on both are the likely candidates) were not opened; mark them `ASSUMPTION` in `openstation.sh` like the existing lists. CI runs Ubuntu only, so these stay [UNVERIFIED].
- **A-X15. (second pass) Rust's `Command::new("curl")` on Windows** resolves through PATH. The order in which it searches (application folder, current folder) was not read. The design avoids the question by using absolute paths on Windows (`%SystemRoot%\System32\curl.exe`) and macOS (`/usr/bin/curl`, `/usr/bin/security`). Linux uses PATH, because distributions differ.
- **A-X16. (reconciliation) `windows-latest` CI runners have `%SystemRoot%\System32\curl.exe`.** Expected (Windows ships it, see Toolchain), not read for the runner image. The `http_local.rs` curl case fails loudly on Windows when curl is missing, so the first CI run settles it.

---

## Approach

### 1. Compile checks for the other systems (REL-c1)

Install the standard libraries once (network, about one `rust-std` per target; allowed by D9):

```
rustup target add x86_64-unknown-linux-gnu aarch64-apple-darwin
```

Run in a **separate build folder** (other agents build in the shared one):

```
$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\openstation-target-xcheck"
cargo clippy --workspace --all-targets --locked --offline --target x86_64-unknown-linux-gnu -- -D warnings
cargo clippy --workspace --all-targets --locked --offline --target aarch64-apple-darwin  -- -D warnings
```

`clippy` implies `check`. Expected obstacles: none from dependencies (What exists, build-script table). Possible: warnings in our own `cfg(not(windows))` branches; fix them in the same package. **What this cannot do:** link or run anything (no linker or libc for those targets: Fact 10); tests on those systems run in CI. `x86_64-apple-darwin` adds little over `aarch64-apple-darwin` (same crate set); leave it out unless the user wants Intel Macs named.

**Where it runs:** on the development PC before pushing (D9). CI does not run `xcheck`: its `check` job runs native clippy on `ubuntu-latest` and `macos-latest`, which is the authoritative result. `xcheck` exists so a push does not break those jobs.

Add a launcher command **`xcheck`** to both scripts (parity): for every target in a fixed list other than the host (`x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`), if its `rust-std` is installed (`rustup target list --installed`), run the clippy line above into `<target dir>/xcheck` and print one summary row per target (`ok`, `FAILED`, `skipped: rustup target add <t>`). `doctor` gains a note row `cross targets` listing which are installed. `xcheck` never installs; `setup` does not add targets (nothing silent). The `xcheck` command itself is written in REL-c5 (scripts); REL-c1 runs the plain cargo lines.

Under the D8 fallback (ureq + rustls, keyring), `ai-core` and every crate depending on it (the app) can no longer be checked for those targets on the development PC (Facts 4, 5, 9): `xcheck` then covers the other crates only and says so, and CI is the only check for the rest.

### 2. HTTPS on macOS and Linux (REL-c2): drive the system curl

**Decision of record D8 (pending the user's OK):** HTTPS through the system `curl` program off Windows, in place of ADR-013's planned crates.

**Comparison.**

| | (a) ureq + rustls + rustls-platform-verifier | (b) native-tls (via ureq `native-tls`) | (c) system `curl` as a child process |
|---|---|---|---|
| Licences | ureq MIT/Apache; rustls Apache/ISC/MIT; verifier MIT/Apache; provider **ring Apache-2.0 AND ISC** or **aws-lc-rs** (default; aws-lc is Apache-2.0/ISC-style, not opened here) | MIT/Apache; on Linux the `openssl` crate and the system OpenSSL | none added |
| C compiler | **yes** (ring: Fact 4; aws-lc-rs: Fact 5), also for `cargo check` (Fact 9). Linux/macOS build machines and CI runners have one anyway, since linking needs it (Fact 4 note), so the real cost is **on the development PC**. | Linux: **yes** + OpenSSL headers + pkg-config (Fact 8); macOS: no | **no** |
| Can be checked from the development PC | **no** (build scripts compile C) | Linux **no**; macOS yes | **yes**, and it **runs** there: Windows ships curl 8.23, so the same code is tested against a local server on Windows, and in CI on all three systems |
| New crates in Cargo.lock | about 10-15 (ureq, rustls, rustls-pki-types, rustls-webpki, ring or aws-lc-rs + aws-lc-sys, rustls-platform-verifier, rustls-native-certs, openssl-probe, security-framework, flate2 if gzip, webpki-roots unless disabled ...) | several + system OpenSSL | 0 |
| Proxy | env proxies (ureq reads them; PAC no) | same | env proxies (Fact 13); PAC no; proxy auth via `user:pass@` in the env URL |
| Certificates | OS verifier (Fact 6) | OS store | macOS: system trust store (Fact 16); Linux: the distribution's CA bundle (company roots installed with the distribution's tool) |
| Streaming (SSE) | yes | yes | yes (`no-buffer`, Fact 12) |
| Cost | a TLS stack inside the app | OpenSSL ABI per distribution | a process per request (tens of ms; requests are seconds long) |
| Availability | built in | built in | macOS yes (A-X5). **Ubuntu desktop: not installed by default** (Fact 26); the launcher's setup installs it, otherwise the user runs `sudo apt install curl` |

**Why (c):** it adds no crate, compiles and is tested on the development PC and in CI, matches WinHTTP's model (the system's own client, its proxies and certificates), and keeps every secret off the command line. (a) cannot be built, checked or tested on the development PC at all; on Linux/macOS machines the C compiler it needs is normally present, so its cost is unverifiability before a push, plus 10-15 crates. (b) needs OpenSSL development packages on Linux. **Honest cost of (c)** (second pass): on Ubuntu desktop `curl` is one more package to install (Fact 26). Users who build from source get it from `openstation.sh setup`, which already installs packages with sudo (Fact 32). Users of a prebuilt binary must install it themselves; the error and `system.info` tell them how.

A later in-process option, not designed here: Ubuntu ships `libcurl4t64` (libcurl.so.4) even without the `curl` program (Fact 26). Loading it at run time (`dlopen`, no C compiler) would remove the package step, but it needs `unsafe` FFI and cannot be tested on the development PC (Windows has no libcurl DLL in System32). Mention it in the ADR addendum as the option if users complain.

> **Fallback if the user declines D8:** ADR-013 as written. REL-c2 adds `ureq` (feature `rustls` without default features, plus `platform-verifier`, with the `ring` provider) under `[target.'cfg(not(windows))'.dependencies]` in `crates/ai-core/Cargo.toml` and a `UreqTransport` (`crates/ai-core/src/ureq_tls.rs`) behind the same `http::system()`; it calls the same `netguard::check` and the same exit mapping to `HttpError::Unreachable`. REL-c3 adds `keyring` under the same target table behind the same `SecretStore` trait, keeping `Cached`, `prime_secrets` and `peek`. Neither can be checked on the development PC (Facts 4, 5, 9); both are verified only in CI on `ubuntu-latest` and `macos-latest`, and `http_local.rs` then runs the non-Windows transport only in CI. M8-3c1's source scan must then allow `ureq` for non-Windows targets.

**Design.** New file `crates/ai-core/src/curl.rs`, compiled on **every** system (no `cfg`), plus `http::system()`:

```rust
// http.rs
pub fn system() -> Box<dyn Transport> {
    #[cfg(windows)] { Box::new(crate::winhttp::WinHttp) }
    #[cfg(not(windows))] { Box::new(crate::curl::Curl::system()) }
}

// curl.rs
pub struct Curl { program: std::path::PathBuf }
impl Curl {
    /// Windows: %SystemRoot%\System32\curl.exe; macOS: /usr/bin/curl;
    /// other Unix: "curl" through PATH (A-X15). Starts nothing.
    pub fn system() -> Self;
    pub fn with_program(p: impl Into<PathBuf>) -> Self; // tests
    /// `curl -q --version` once, first line cached (OnceLock); None when it
    /// cannot start. Opens no connection; netguard records it as a local spawn.
    pub fn version(&self) -> Option<String>;
    pub fn available(&self) -> bool { self.version().is_some() }
    /// Always exactly ["-q", "-K", "-"] (unit-tested; nothing else ever goes on argv).
    pub fn argv() -> [&'static str; 3];
}
impl Transport for Curl { fn send(...) -> Result<HttpHead, HttpError>; }

/// The config text curl reads from stdin (pure; unit-tested).
pub(crate) fn config_text(req: &HttpRequest, url: &Url, body: BodySource<'_>) -> Result<String, HttpError>;
pub(crate) enum BodySource<'a> { None, Inline(&'a str), File(&'a std::path::Path) }
/// Inline only when the body is valid UTF-8, holds no NUL byte, does not
/// start with '@' (curl would read it as a file name: Fact 12) and is at
/// most 1 MiB (A-X3); otherwise a private temporary file. Pure; unit-tested.
pub(crate) fn body_inline(body: &[u8]) -> Option<&str>;
/// Quote a value for a curl config line: wrap in "", escape \ and ", and turn
/// CR, LF, TAB, VT into \r \n \t \v (Fact 11: "\\, \", \t, \n, \r and \v").
pub(crate) fn quote(v: &str) -> String;
/// Parse the head blocks at the start of curl's output (pure; unit-tested).
/// Shared-primitive candidate: see docs/completion-plan.md (codec)
pub(crate) struct HeadParser { buf: Vec<u8>, done: Option<HttpHead> }
impl HeadParser { pub fn feed(&mut self, chunk: &[u8]) -> Option<(HttpHead, Vec<u8> /*body bytes after the head*/)>; }
/// curl exit code -> the transport-neutral reach error of M8-2a6 (pure; unit-tested).
pub(crate) fn reach_of(exit: i32) -> Option<Reach>;
```

- **Shared primitive (D11, S8):** the HTTP/1.1 head parsing is a `codec` candidate. If the `codec` crate exists when REL-c2 is coded, `HeadParser` uses its head parser; otherwise it stays a small private piece of `curl.rs` with the one-line comment `// Shared-primitive candidate: see docs/completion-plan.md (codec)` and is moved later. curl decodes chunked bodies itself, so no chunked parser is needed here.
- **Network guard (D6, C22):** `Curl::send` calls `netguard::check(req.purpose, Reach::Connect { host, port })` (host and port from the URL) immediately before spawning curl, and returns the `Denied` sentence as `HttpError` on refusal, exactly as M8-3c1 does in `WinHttp::send`. The request's purpose is kept as set by its builder (default `AiProvider`; M8-3a's and M8-3b's token requests `SignIn`). `Curl::version()` calls `netguard::check(Purpose::Spawn, Reach::Spawn { program: "curl" })` (a local child process that opens no connection; D6's `Spawn` purpose, always allowed and recorded). `curl.rs` goes into the allow-list of `tests/network_sites.rs` with both purposes. Under the netguard fallback (a module in `ai-core`), the calls are `crate::netguard::check` with the same arguments. Fake transports in tests do no I/O and need no check; every test that sends through `Curl` calls `netguard::allow(|p| p.assistant = true)` first.
- **Command line:** only `curl -q -K -` (Fact 11). `-q` keeps a user's `~/.curlrc` (which could add `-L`, `-v`, `--fail` ...) out of the parse. **Nothing secret, not even the URL (Gemini's `key=`), is on the command line**: argv is visible to other users through `ps`; the config text goes through stdin only.
- **Config text, one option per line** (Fact 11, 12):
  ```
  url = "<url>"
  request = "<METHOD>"
  silent
  show-error
  no-buffer
  include                      (head in the same stream as the body, Fact 12; old name of show-headers, works on every version; A-X2)
  suppress-connect-headers
  proto = "=http,https"
  connect-timeout = 30
  speed-limit = 1
  speed-time = <s>             ceil(req.timeout_ms / 1000), default 300 (M8-2a6's receive timeout; WinHTTP's 5-minute silence, winhttp.rs:93-98)
  user-agent = "OpenStation/<version>"
  noproxy = "*"                 only when url.is_local() (WinHTTP skips the proxy for this computer too, winhttp.rs:61-65)
  header = "Expect:"            (no 100-continue round trip; 1xx blocks are skipped anyway)
  header = "<Name>: <value>"    per request header (the request's own Content-Type replaces curl's form default)
  data-binary = "<body>"        when body_inline() accepts it, escaped by quote()
  data-binary = "@<path>"       otherwise: a temp file in std::env::temp_dir(), created with create_new, mode 0600 on Unix (std::os::unix::fs::OpenOptionsExt), removed after the child exits (also on error and cancel); the path itself is quoted with quote()
  ```
  A header name or value containing CR or LF is refused (`HttpError::Io("a header holds a line break")`) before anything starts: no header injection (the manpage warns that curl "passes on the verbatim string you give it without any filter"). A URL containing CR/LF is refused the same way. An empty body sends no `data-binary` line.
- **Process:** `stdin`, `stdout`, `stderr` piped; nothing but `Curl::argv()` on the command line. **Start the stdout and stderr reader threads first, then write the config** (curl may write warnings to stderr while parsing; writing first could deadlock on a full pipe). Then drop stdin (curl starts after EOF). A write error `BrokenPipe` means curl stopped early: do not report it, wait for the child and report its stderr line. (Rust's std ignores SIGPIPE, so the write returns an error instead of killing the app; not re-verified here, the error path covers both.) One thread reads stdout in 64 KiB chunks into an `mpsc::Sender<Vec<u8>>`; one thread keeps the first 8 KiB of stderr. The caller's thread loops on `recv_timeout(100 ms)`. When `cancel` is set it calls `child.kill()`, `wait()`s, removes the temp file and returns `HttpError::Cancelled`, so Stop answers within 0.1 s even while the model is silent (WinHTTP checks only between chunks, `winhttp.rs:229-240`). The sink returning `false` does the same. curl starts no children of its own, so no job object is needed (D13's `procjob.rs` is not used here).
- **Head:** `HeadParser` collects bytes until `\r\n\r\n`; the first line must be `HTTP/<v> <code>[ <reason>]`. A 1xx block is dropped and parsing continues. The final block's lines become `HttpHead.headers` (`name: value`, trimmed, names as sent). Bytes after the head go to the sink at once.
- **End:** when stdout closes, `wait()`. Exit 0 with a head: `Ok(head)`. Exit 6, 7, 28 or 60 (Fact 14): `HttpError::Unreachable { host, why }` with `why` = `Reach::NoName`, `NoConnection`, `TimedOut` or `Certificate` respectively (M8-2a6's variants, so the panel's "Cannot reach <host>" text and the retry rules are the same as on Windows). Exit 35 ("SSL connect error") is not always a certificate problem and stays an `Io` error with curl's line; no documented exit code maps to `Reset`. Other non-zero exits: `HttpError::Io(<stderr's "curl: (N) ..." line, without the "curl: " prefix>)`. Exit 2 adds `" (curl <version>; it may be too old for an option OpenStation uses)"` (Facts 27, 29). curl's stderr line passes through `ai_core::secrets::Redactor::scrub` (D16, M8-3c3) before it becomes error text. No head and exit 0: `HttpError::Io("no answer from <host>")`. Spawn fails with `NotFound`: `HttpError::Unsupported("curl was not found: install curl to reach AI providers (on Ubuntu: sudo apt install curl)")`. This text goes in `ai-core`, not `i18n.rs`, like every other `HttpError` text today. Note that a local model through an OpenAI-compatible server also needs curl off Windows, because every request goes through this transport.
- **No --fail:** 4xx/5xx bodies must reach the provider error parser (same as WinHTTP; test `winhttp_local.rs:103-123`).
- **Logging:** never log the config text; log `req.redacted()` only (`http.rs:45-60`). Through the `log` facade once REL-a1 has it (D17); nothing is logged before that.

Why not `--variable %NAME` (env vars instead of stdin): needs curl 8.3+ (Fact 15); older distributions and macOS builds would fail (which versions ship which curl was not opened; Ubuntu 24.04's libcurl is 8.5.0 per Fact 26). Why not `-H @-` + `--data-binary @-`: both want stdin. Why not `dump-header = "-"`: the manpage does not promise the order of head and body when both go to stdout; `include` does ("the same stream/output as the data").

**Effect on other packages:** M8-3a (OAuth token requests) and M8-3b (company clouds, including the SigV4 path-escaping check A-c8 in `http_local.rs`) go through `Transport`, so they work on macOS/Linux too and their local-server tests run for both transports on Windows. M8-3c2's no-network test needs nothing extra: the guard sits inside `Curl::send` before the spawn, so a refused request starts no curl child; `Curl::system()` itself starts nothing (only `version()` does, recorded as `Spawn`). M6-a4 builds HTTPS for OmniCore controllers on Windows only and refuses `https://` controllers elsewhere; wrapping `Curl` for controllers is left to M6 (m6-rws Questions).

### 3. The key store on macOS and Linux (REL-c3): the systems' own tools

**Decision of record D8 (pending the user's OK):** keys through `security` (macOS) and `secret-tool` (Linux), in place of ADR-013's `keyring`. Fallback: see the box in Approach 2.

**Comparison.**

| | keyring 4.2 (Fact 19) | `security` (macOS) / `secret-tool` (Linux) as child processes |
|---|---|---|
| Licence | MIT/Apache; pulls `keyring-core`, `apple-native-keyring-store` + `security-framework` (macOS), `zbus-secret-service-keyring-store` + `secret-service` + crypto (Linux) | none added |
| C compiler | not obviously (security-framework links Security.framework; zbus is Rust) - but **not verified**, and the Linux store's crypto feature (`crypto-rust` vs `crypto-openssl`) decides; `crypto-openssl` needs OpenSSL | no |
| Checked on the development PC | only after downloading ~10 new crates (not in the cache) | yes; the pure parts are unit-tested on Windows |
| Churn | the Linux store 2.0.0 was published on the research day (2026-12-23) | the tools' interfaces are decades old |
| Present on the system | always (library) | macOS `security`: expected always (it is the OS's keychain tool; not read as an Apple statement); Linux `secret-tool`: package `libsecret-tools`, **not on Ubuntu's desktop image** (Fact 26); the launcher's setup installs it |
| macOS prompts | item belongs to the OpenStation binary; every rebuild of an unsigned binary may ask the user again (A-X8, unverified) | item created by `/usr/bin/security`, which is "trusted to access its data without warning" (Fact 17); any user process can read it through `security` (same exposure as Windows Credential Manager) |
| Linux | talks D-Bus Secret Service directly (needs a running service) | client of the same service (needs a running service, A-X10) |

**Why the tools:** no new crate, nothing to download, testable logic on the development PC, same exposure as the Windows store. If the user prefers keyring (fewer moving parts on Linux when `libsecret-tools` is absent), it replaces the two modules behind the same `SecretStore` trait.

**Design.** `crates/ai-core/src/secrets.rs` keeps the trait and the API M8-3c3 adds (`Redactor`, the store handed to `AiSettings::with_store`). REL-c3 lands after M8-3b-2, M8-3a4, M8-3c1 and M8-3c3 (F15) and splits the file last: `secrets/mod.rs` (trait, `system()`, `key_name`, `Helpers`, `Redactor` as they are then), `secrets/windows.rs`, `secrets/keychain.rs`, `secrets/secret_tool.rs`, `secrets/cached.rs`, `secrets/child.rs` (the bounded child runner). The `keychain`, `secret_tool`, `cached` and `child` modules compile on every system; only `system()` picks by `cfg`:

```rust
pub fn system() -> Box<dyn SecretStore> {
    #[cfg(windows)] { Box::new(windows::Credentials) }
    #[cfg(target_os = "macos")] { Box::new(Cached::new(keychain::Keychain::system())) }
    #[cfg(all(unix, not(target_os = "macos")))] { Box::new(Cached::new(secret_tool::SecretTool::system())) }
    #[cfg(not(any(windows, unix)))] { Box::new(NoStore) }
}

/// (second pass) Remembers what a slow store answered, per name, for this
/// process; set/delete update the memory after the store succeeded. Needed
/// because Preferences reads the store every frame (Fact 33).
pub struct Cached<S> { inner: S, known: Mutex<HashMap<String, Option<String>>> }
impl<S: SecretStore> SecretStore for Cached<S> { /* get: memory first, else inner + remember (errors are not remembered) */ }
impl<S> Cached<S> { pub fn peek(&self, name: &str) -> Option<Option<bool>>; } // never blocks: None = not asked yet
```

- `secrets/keychain.rs` (`Keychain { program: PathBuf }`, default `/usr/bin/security`):
  - service `OpenStation`, account = the key name (`OpenStation/ai/<id>`, `key_name`, `secrets.rs:37`). A name with a character outside `[A-Za-z0-9._/-]` is refused ("this provider id cannot be used as a Keychain name; use letters, digits, '.', '_', '-'"), so the account never needs quoting (A-X6).
  - Values: printable ASCII only (0x21-0x7E). Anything else is refused with "the Keychain keeps keys of printable ASCII only here" (A-X8: `-w` output of other bytes is unverified). CR/LF are covered by that rule.
  - `get`: `security find-generic-password -s OpenStation -a <name> -w` (Fact 17). Exit 0: stdout without its trailing `\n` (the tool prints one line; trimming is safe because values never end in whitespace). Non-zero with stderr containing "could not be found": `Ok(None)` (A-X7). Else `Err("Keychain: <stderr first line>")`.
  - `set`: run `security -i`; write to stdin the single line `add-generic-password -U -s OpenStation -a <name> -X <hex of value>\n`, then EOF. Fact 17: `-i` reads commands from stdin until EOF, `-U` updates, and `-X` takes "password data ... as a hexadecimal string". The secret is never in argv, and hex needs no quoting. **Then read it back with `get` (bypassing the cache) and compare.** If it differs: `Err("the Keychain did not keep the key")`. This covers the undocumented exit status of `-i` (A-X6).
  - `delete`: `security delete-generic-password -s OpenStation -a <name>`; "could not be found" is fine.
  - pure helpers, unit-tested on all systems: `fn interactive_add_line(name: &str, value: &str) -> Result<String, String>` (lower-case hex, two digits per byte), `fn read_password(stdout: &[u8]) -> Result<String, String>`, `fn is_not_found(stderr: &str) -> bool`, `fn account_ok(name: &str) -> bool`. The hex encoder is a few private lines with the comment `// Shared-primitive candidate: see docs/completion-plan.md (codec)` (D11), or `codec`'s hex if that crate exists by then.
- `secrets/secret_tool.rs` (`SecretTool { program: PathBuf }`, default `secret-tool` on PATH):
  - attributes `application openstation name <key name>`; label `OpenStation <key name>` (each one argv element; no shell).
  - `get`: `secret-tool lookup application openstation name <name>`. Exit 0: stdout **as is** (no newline is added through a pipe, Fact 18; A-X9). Non-zero with empty stdout: `Ok(None)`. Spawn `NotFound`: `Err("secret-tool was not found: install it (on Ubuntu: sudo apt install libsecret-tools), or use an environment variable or a token command")`.
  - `set`: `secret-tool store --label=<label> application openstation name <name>`, value on stdin, then EOF. Fact 18: "contents of stdin until EOF", and an existing item with the same attributes "will be updated". Refuse values with CR/LF.
  - `delete`: `secret-tool clear application openstation name <name>`.
- `secrets/child.rs`: every child gets `stdin`/`stdout`/`stderr` piped (no inherited terminal, so no prompt can hang) and a **60 s** wall-clock limit (a constructor parameter, so tests use 1 s). A lookup may raise the desktop's unlock dialog ("If necessary an item will be unlocked", Fact 18), and a person needs time to type the password. The wait is bounded; then the child is killed with `Err("the key store did not answer in 60 s (is it locked?)")`.
- **Network guard (D6, C22):** these children open no connection, but each is a `Command::new` site that M8-3c1's source scan checks. Each spawn calls `netguard::check(Purpose::Spawn, Reach::Spawn { program })` first (D6's `Spawn` purpose: a local child process, always allowed, recorded for `net.report`), and `secrets/child.rs` is listed in `tests/network_sites.rs` with that purpose. If M8-3c1 lands its `Purpose` enum without a `Spawn` variant, REL-c3 adds it there (one additive variant, allowed by every policy) and tells the netguard owner.
- **No store call on the UI thread per frame** (second pass): `Cached` answers repeat reads from memory. The first read for a provider is still a child process. To keep it off the UI thread, `AiSettings` gets `pub fn prime_secrets(&self)`: it spawns one std thread calling `self.secrets().get(..)` for each `StoredKey` provider (the store M8-3c3's `with_store` installed; in tests that is the in-memory store, so no real store is reached, D16). Call it when Preferences, AI providers, opens and at app start when the assistant switch (D6) is on. Until the cache has an answer, the row shows "checking the key store" (new `i18n.rs` word `AiPrefKeyChecking`), using the non-blocking `peek`. To reach `peek` through `Box<dyn SecretStore>`, the trait gains a provided method `fn peek(&self, name: &str) -> Option<Option<bool>> { None }` meaning "ask `get`"; `Cached` overrides it, and the Windows and memory stores keep the default, so the row calls `get` there as today. `ui/assistant.rs:1126-1137` switches to `peek` first; `ai.provider.list` keeps calling `get` (the engine may block; it runs once). `ai.key` still calls `set` on the caller's thread, bounded by the 60 s limit; that is acceptable for a deliberate action. Windows keeps the plain Credential Manager store (no cache), so Windows behaviour does not change.
- **Secrets and redaction (D16):** a value `Cached` returns is handed out through `headers()` as before, which registers it with `Redactor` (M8-3c3); `Cached` itself never logs or prints a value. `ai.key`'s registration is unchanged.
- **Tests (D16):** no test reaches the real OS store by default. Unit tests use fakes and the in-memory store through `AiSettings::with_store(Some(tmp), Arc::new(MemoryStore))` / `keys_in_memory()`. The two real round trips exist only behind `OPENSTATION_TEST_CREDENTIALS=1` (the switch `secrets.rs:325` already uses) and run only in REL-c6's dedicated CI jobs.
- `i18n.rs:2940` `AiPrefKeyTip` becomes neutral: "Kept in the system's credential store (Credential Manager on Windows, the Keychain on macOS, the Secret Service on Linux), never in the settings, the station files, chats or logs." (no forbidden glyphs).

### 4. App platform fixes (REL-c4)

- **Recovery locks everywhere** (`recovery.rs`): keep the lock file open and call `File::try_lock()` (Fact 20) right after opening it in `Recovery::start` (if `try_lock` fails, keep running without a lock, as today when the open fails). `running(copy)` = the lock file exists **and** (opening it fails **or** `try_lock()` returns `Err(TryLockError::WouldBlock)`). The "opening fails" branch keeps an **older** OpenStation build, which still holds its lock with `share_mode(0)`, counted as running on Windows (second pass). After a successful probe `try_lock`, **drop the probe handle at once**: otherwise the checking app would hold a lock on another run's file. Remove `STALE_AFTER`, the `share_mode(0)` block and both `cfg` branches. The test asserts the same result on every system, and `e2e_scenarios.rs:1967` drops `if cfg!(windows)`. On Windows the open now succeeds and `try_lock` (LockFileEx) is what fails, so the Windows run exercises the new code. Open with `.read(true).write(true).create(true).truncate(false)` (Fact 20: Windows refuses append-only handles). Std opens files close-on-exec / non-inheritable, so the curl and key-store children do not inherit the lock; the docs say inherited handles keep it (Fact 20). Not re-verified, but no child is started while holding a probe. `recovery.rs` is also edited by M2-b4 and M8-6a3 before this package (F19): re-read it at coding time.
- **`api.txt` private on Unix** (`server.rs:177`): write through `OpenOptions` with `#[cfg(unix)] mode(0o600)` (and `truncate(true)`); on an existing file also `set_permissions(0o600)`. If the shared atomic-write helper `fsutil::write_atomic` (S16) exists by then, use it with the temporary file created 0600 before the rename, so the file is never readable by others even for a moment. Add the same for any other file under the settings folder that holds a secret (grep `token =`/`key` when coding; today only `api.txt`).
- **Clipboard: no change off Windows** (D24, ADR-012): macOS and Linux keep the in-app clipboard; `osclip::AVAILABLE` and its callers stay as they are. Only the Windows test switch below, if the user agrees (Question 2): put `text_round_trips_through_the_system_clipboard` behind `OPENSTATION_TEST_CLIPBOARD=1`; without the switch the test checks only that `AVAILABLE` is true on Windows.
- **Windows-only MCP clients hidden elsewhere**: `Client::ALL` filtered by a new `Client::offered(self) -> bool` (`WindowsAgents` and `VisualStudio` only on Windows) in `ui/aiwin.rs:608-620` and `api/aicmds.rs:111`. The engine refuses the client ids **`windows`** and **`visual-studio`** (`mcpserve.rs:449-450`) off Windows with "only on Windows".
- **Engine command `system.info`** (owned by this brief, D30; read-only; no parameters; `kind: Read` under D15, which is `edits: false` until D15's field exists; one `Spec` in `api/commands.rs`, its `run` in a new `api/system.rs` registered like `assistcmds`). Rows as text, one per capability, `name: state - detail`, where state is `ok`, `missing` or `not on this system`:
  - `os`: `std::env::consts::OS`/`ARCH`.
  - `https`: `WinHTTP` on Windows; elsewhere `curl <version>` or "curl not found (install curl)". On Windows also a row `curl`, informational.
  - `keys`: `Credential Manager`, `Keychain (security)` or `Secret Service (secret-tool)`; "secret-tool not found" when missing. Whether a Secret Service runs is not probed, because probing could raise the unlock dialog.
  - `clipboard`: `Win32` or `in-app only` (D24).
  - `autosave lock`: `file lock`.

  Detection runs `--version` (curl, through `Curl::version`, recorded by netguard as `Spawn`) or a PATH lookup (the other tools) only. It never opens a network connection, so ADR-013's offline rule holds (decisions.md:3181), and it never calls the key store. The doctor rows of the launchers say the same in shell terms. REL-a1's diagnostics bundle puts these rows in its system section (`docs/plan/release.md`, it already plans to).

### 5. Launcher parity (REL-c5)

REL-c5 is the last script package (F18): it lands after every package that adds a launcher command (list in What exists), so the parity test starts green with the full command set. It edits both scripts in one package.

- **Source guard in `openstation.sh`**, same rule as the ps1 (`openstation.ps1:439-582`):
  - record file `<target dir>/<profile>/.openstation-sources`, first line `openstation-sources 1 <tool>`, then one line per file under `crates/`: `<checksum> <relative path>`.
  - checksum tool, first found: `sha256sum`, `shasum -a 256`, `cksum` (POSIX, Fact 24), `b2sum`; the tool name is in the record's first line, and a record made with another tool counts as no record.
  - before every `cargo build/test/clippy` the sh runs (build_app `:538`, run_tests `:558`, run_check `:567`, and the commands added since: `lint`, `perf`, `northstar`, `xcheck` where they build): `touch "$tdir/.openstation-attempt"` (start time); if a record exists, list the files not modified after it in **one pass**: `(cd "$ROOT" && find crates -type f ! -newer "$record" -exec $SUMTOOL {} + | sort)` (Fact 24; POSIX `-exec ... {} +`; never one process per file). A line not found in the record (`grep -F -x -v -f <record body>`) is a file whose content changed **or that the record does not list**, as in the ps1 (`$stamp.Hashes[$rel] -cne $item.Hash` is true for a missing entry). Take the path from that line: for `sha256sum`/`shasum`/`b2sum` the text after the first two spaces; for `cksum` the third field onward. Then its package directory `crates/<dir>`, and the name from `crates/<dir>/Cargo.toml` (`sed -n 's/^name *= *"\(.*\)"/\1/p' | head -n 1`; all 12 packages, and the crates added since, have `name` first; the parity test checks it). Run `cargo clean -p <name>` (`--release` for the release profile) once per package, and warn with the same sentence the ps1 uses (`openstation.ps1:550`). **If any clean fails, do not write a new record after the attempt** (ps1 `Repair-RestoredSources` returns `$false`, `:526-563`).
  - after the attempt (success or not, unless a clean failed): write the new record (`openstation-sources 1 <tool>` + the sorted sum lines of every file under `crates/`) to a temp file, `touch -r "$tdir/.openstation-attempt" <temp>` (Fact 24) and move it over the record, so its date is the attempt's start, like the ps1's `$Ticks`. Paths with spaces or backslashes do not occur under `crates/` today. The parity test (below) fails if one is added, so the simple parsing stays valid.
  - `doctor` gains the `sources` row with the ps1's four texts (`openstation.ps1:1252-1260`).
- **Linux setup installs the run-time tools** (second pass, Fact 26): `linux_packages` adds `curl libsecret-tools` (apt) **always**, not only before rustup, and the same for dnf/pacman with names marked `ASSUMPTION` (A-X14). The `--dry-run` text shows the new list. (No clipboard tools: D24.)
- **doctor rows added to the sh** (advisory, never failing doctor): `curl` ("AI providers use it"), `key store` (macOS `security`, Linux `secret-tool`; whether a Secret Service runs is not checked), `cross targets` (from `xcheck`). The ps1 gains `cross targets` too. Final line in both: "everything needed to build and run is in place."
- **`xcheck`** in both (Approach 1), in `help` and in the `known` list / `case`.
- **Command name case**: the sh lower-cases `$COMMAND` (`tr '[:upper:]' '[:lower:]'`) like the ps1 (`:75`).
- **Windows-only commands**: a command that exists only on Windows (`installer`, REL-b1) is in both command lists; the sh answers it with a one-line "Windows only" message, so the lists stay equal.
- **A parity test** `crates/openstation-app/tests/launcher_parity.rs` (reads files only; no shell needed; paths from `env!("CARGO_MANIFEST_DIR")/../..`):
  - the command list in `openstation.ps1` (`$known = @(...)`, `:1337` at research time) equals the `case` list in `openstation.sh` (`:747` at research time);
  - every command and option in one `help` text appears in the other;
  - both mention `OPENSTATION_WORKDIR`, `OPENSTATION_NO_PACK`, `CARGO_TARGET_DIR`;
  - `openstation.sh` contains no CR byte and no byte above 0x7E (POSIX sh, ASCII), and `openstation.ps1` none above 0x7E (PowerShell 5.1 reads BOM-less files as ANSI). Both hold today (second-pass byte check), so the test passes from the start and fails when a later edit breaks it;
  - no file path under `crates/` contains a space or a backslash, and every `crates/*/Cargo.toml` has `name =` as its first `name` line (keeps the sh guard's parsing valid).

  Later packages then cannot add a command to one script only. To show the test can fail, write a unit check on its parser: feed it a ps1 snippet with one more command than the sh snippet and expect a mismatch.
- The iCloud-Drive analogue of the synced-folder rule is **not** added (no evidence it is needed; keep it out).

### 6. What CI runs (REL-c6, with REL-b3's ci.yml work)

CI exists (N1, N3). Which of this brief's checks run where:

| Check | windows-latest | ubuntu-latest | macos-latest | Added by |
|---|---|---|---|---|
| fmt, native clippy -D, build, all unit and integration tests (curl.rs, secrets/*, recovery, server, launcher_parity, SC-M0-05, SC-M8-30, SC-M7-10) | yes (existing `check` job) | yes | yes | existing ci.yml |
| `cargo test -p ai-core --test http_local`, curl case | yes (bundled curl.exe, A-X16) and WinHTTP | yes (job step `sudo apt-get install -y curl` first; do not rely on the runner image, Fact 26) | yes (`/usr/bin/curl`) | REL-c6 |
| `sh openstation.sh doctor` and `smoke` (Linux under `xvfb-run`) | no (`openstation.cmd doctor` / `smoke` instead) | yes | yes | REL-c6 |
| Keychain round trip: `OPENSTATION_TEST_CREDENTIALS=1 cargo test -p ai-core keychain_round_trip_when_asked` | no | no | yes (runner's login keychain) | REL-c6 |
| Secret Service round trip under `dbus-run-session` with `gnome-keyring-daemon --unlock` (optional job; `libsecret-tools gnome-keyring` installed first; package names an assumption until it runs) | no | yes | no | REL-c6 |
| `xcheck` | no (native clippy on each runner covers it) | no | no | local only (REL-c1) |
| Provider over the internet (`https_reaches_a_provider_when_asked`) | no secrets in CI (`GITHUB_TOKEN` only, release.md) | no | no | stays manual |

A macOS/Linux row in the roadmap turns from [UNVERIFIED] to verified only with the quoted CI output of these jobs.

---

## Work packages

Order and waves (critic section 5): REL-c2 in wave 10 (small-crate lane, after M8-3c1 in wave 9); REL-c3 in wave 21 (app lane A2); REL-c4 then REL-c5 in wave 23 (app lane A2); REL-c1 in wave 25 (heavy, its own target folder; a first run may also be made early when fewer than two app packages are building); REL-c6 in wave 26 with REL-b3/REL-b5. REL-c2 and REL-c3 wait for the user's OK on D8; REL-c1, REL-c4, REL-c5 do not depend on it.

### REL-c1 - cross-target compile checks (S; builds the app crate for the other targets, check only)
- **Depends on:** nothing (D9 allows the targets). Best after REL-c2..c5 so it checks their `cfg(not(windows))` code; that is why its closing run is in wave 25.
- **Steps:** `rustup target add x86_64-unknown-linux-gnu aarch64-apple-darwin`; run the two clippy lines from Approach 1 with `CARGO_TARGET_DIR=%LOCALAPPDATA%\openstation-target-xcheck`; quote the output; fix each warning/error in its own crate (one commit per crate if they are unrelated).
- **Files:** whatever the check reports (expected: `ai-core`, `openstation-app` `cfg(not(windows))` branches).
- **Tests:** none new; the evidence is the quoted clippy summary for both targets. CI: not run there (native clippy on `ubuntu-latest` / `macos-latest` is the CI equivalent).
- **Docs:** progress.md (output quoted; "checked, not built or run"); decisions.md one line (targets installed under D9, why); USER_GUIDE "Building" (how to cross-check).

### REL-c2 - HTTPS through the system curl (M; ai-core only, does not build the app crate)
- **Depends on:** the user's OK on D8; M8-3c1 (netguard, `HttpRequest.purpose`, `netguard::allow` in the tests); M8-2a6a, the ai-core half of M8-2a6 since 2026-12-24 (`timeout_ms`, `HttpError::Unreachable`/`Reach`, its tests in `winhttp_local.rs`; where this brief says M8-2a6 for those, it means M8-2a6a); M8-3b-4 (its tests in `winhttp_local.rs`). M6-a4 lands later and writes its test into `http_local.rs` (F16, m6-rws already says so).
- **Files:** add `crates/ai-core/src/curl.rs`; change `http.rs` (`system()`, module docs at `:5-9`, the `Unsupported` text), `lib.rs` (`pub mod curl;` and the doc list at `:11`); rename `tests/winhttp_local.rs` to `tests/http_local.rs` (carrying every test the earlier packages added) and make it run every test for each transport available: `[WinHttp (cfg windows), Curl::system() if available()]` (on Windows both run: curl 8.23 is present).
- **Unit tests (`curl.rs`):**
  - `config_quotes_escapes_and_refuses_line_breaks`: `\`, `"`, tab, VT; CR/LF in a header or the URL refused.
  - `config_has_no_secret_outside_stdin`: `Curl::argv()` is exactly `["-q","-K","-"]`; a request with an `x-api-key` header and a `?key=` URL puts both in the config text only.
  - `config_uses_include_not_dump_header`.
  - `config_local_skips_proxy`: `noproxy = "*"` only for `is_local`.
  - `config_speed_time_follows_timeout`: `timeout_ms = Some(600_000)` gives `speed-time = 600`; `None` gives 300.
  - `inline_body_rules`: `body_inline` refuses a body starting with `@`, one holding a NUL, invalid UTF-8, and one over 1 MiB; it accepts a normal JSON body with non-ASCII text.
  - `big_bodies_go_to_a_private_file`: `BodySource::File`; on Unix the mode is 0600; the file is removed after success, error and cancel.
  - `head_parser_skips_1xx_and_reads_http2_and_http11`: an `HTTP/1.1 100 Continue` block, then `HTTP/2 200`; body bytes after the head kept.
  - `head_parser_waits_for_split_crlf`: the `\r\n\r\n` split across chunks.
  - `curl_exit_codes_map_to_reach`: 6, 7, 28, 60 give `NoName`, `NoConnection`, `TimedOut`, `Certificate`; 35 and 23 give no `Reach`.
  - `curl_error_line_becomes_io_error`: `curl: (52) ...` becomes an `Io` error without the prefix, a registered secret in the line is scrubbed, and exit 2 carries the version note.
  - `missing_curl_is_unsupported`: `with_program("no-such-curl")`.
  - `refused_request_starts_no_curl`: in its own test file `tests/curl_guard_off.rs` with exactly one `#[test]` (netguard's denial rule): with the default policy, `Curl::with_program(<a path that would fail if started>).send(..)` returns the guard's denial and `netguard::attempts()` holds one denied `AiProvider` attempt and no `Spawn`.
- **Integration tests (`tests/http_local.rs`, both transports, each calling `netguard::allow(|p| p.assistant = true)` first):** the existing tests (`a_stream_arrives_in_pieces_and_errors_carry_their_body`, `stop_ends_a_stream`, `https_reaches_a_provider_when_asked` behind `OPENSTATION_TEST_NETWORK=1`, and those M8-2a6 / M8-3b-4 add, e.g. the SigV4 path-escaping check A-c8), plus:
  - `stop_ends_a_silent_stream_quickly`: the server sends the head, then nothing; cancel is set after 200 ms; `Cancelled` within 1 s. Curl only: WinHTTP checks cancel only between chunks.
  - `large_body_reaches_the_server`: 2 MiB JSON; the server echoes its length.
  - `non_ascii_body_arrives_exactly`: the echoed bytes equal the sent ones, e.g. "Größe, ° ✓". This checks that a body inlined in the config keeps its UTF-8 bytes through Windows' curl.
  - `closed_port_is_no_connection`: a request to a closed local port gives `Unreachable { why: NoConnection }` on both transports.

  **On Windows the curl case must not skip silently:** if `Curl::system().available()` is false there, the test fails ("Windows 10/11 ship curl.exe; it was not found"). On other systems, a missing curl prints a line and skips the curl case; CI installs curl on Ubuntu.
- **CI:** unit tests on all three systems; `http_local.rs` with the curl case on all three (REL-c6 adds the curl install step on Ubuntu).
- **Engine:** no new command (`ai.test`, `ai.ask` already exist); `system.info` comes in REL-c4.
- **Docs:** decisions.md new ADR-013 addendum "HTTPS off Windows through the system curl" (D8). It holds the comparison table, Facts 1-16 and 26-29, ureq/rustls dropped with the reason (not checkable on the development PC; 10-15 crates), the Ubuntu cost (Fact 26), the libcurl `dlopen` idea, and the user's approval recorded in indirect speech; m8-ai.md §9 line 241 and :318; roadmap row 51 ("macOS/Linux have no HTTPS transport yet" becomes "curl transport, tested on Windows and in CI on Linux and macOS"); USER_GUIDE (AI providers: curl needed on Linux; proxies through `HTTPS_PROXY`/`NO_PROXY`); CHANGELOG. Also `tests/network_sites.rs` allow-list row for `ai-core/src/curl.rs` (purposes: the request's, and `Spawn`).

### REL-c3a - the key stores in ai-core (M; small crates only; split from REL-c3 on 2026-12-24, lead note L34)
- The ai-core half of REL-c3 below, so that it is built in a small-crate lane while the app lanes are busy. Everything the section below says about `secrets.rs` is this package's: the split into `secrets/mod.rs` + `secrets/windows.rs` + `secrets/keychain.rs` + `secrets/secret_tool.rs` + `secrets/cached.rs` + `secrets/child.rs` (the last four compile on every system), `SecretStore::peek` with its default, `Cached`, the child runner with its time limit and its netguard check (`Purpose::Spawn`), `secrets::system()` choosing the store per system, and the unit tests listed below from `keychain_add_line_is_hex_and_refuses_odd_values` to `store_child_times_out`, plus the two opt-in real tests behind `OPENSTATION_TEST_CREDENTIALS=1` (compiled on their systems, run only in REL-c6's CI jobs).
- **Depends on:** REL-c2 and the packages that edited `secrets.rs` before it (M8-3b-2, M8-3a4, M8-3c1, M8-3c3), as REL-c3 did.
- **Must not change:** what any caller of `ai_core::secrets` sees today (`system()`, `MemoryStore`, `Redactor`, `key_name`, the Windows Credential Manager store and its opt-in test of the credential-store CI job); the split is a move, and every existing test of `secrets` passes unchanged in what it checks.
- **App side, written without building it:** the allow-list row for `secrets/child.rs` (`Spawn`) in `crates/openstation-app/tests/network_sites.rs`; the integrator builds and runs that test.
- **Not here:** `prime_secrets`, the Preferences page, the words in `i18n.rs`, the shared fake provider and SC-M8-30 (REL-c3).
- **Docs:** the ADR-013 addendum part two and the assumptions A-X5 to A-X10, A-X14 and A-X15 (ids as the section below says) go into the notes of this package; the user guide lines and the roadmap row stay with REL-c3.

### REL-c3 - the app side of the system key store, and SC-M8-30 (S; builds the app crate; its ai-core half is REL-c3a)
- **Depends on:** REL-c3a (everything under `crates/ai-core/src/secrets` in the lists below is REL-c3a's since 2026-12-24; this package keeps the app files, the app test `prime_secrets_fills_the_cache_off_thread`, the shared fake provider and SC-M8-30); the user's OK on D8; REL-c2 (SC-M8-30 runs through `Curl`); M8-3b-2, M8-3a4, M8-3c1, M8-3c3 (they edit `secrets.rs` first; F15; M8-3c3 brings `with_store`, `keys_in_memory`, `Redactor` and the fake provider). Placed in wave 21, where the M8 lane does not touch `assistant.rs` (F17).
- **Files:** `crates/ai-core/src/secrets.rs` split into `secrets/mod.rs` + `secrets/windows.rs` + `secrets/keychain.rs` + `secrets/secret_tool.rs` + `secrets/cached.rs` + `secrets/child.rs` (the last four compile on every system); `tests/network_sites.rs` allow-list row for `secrets/child.rs` (`Spawn`); `crates/openstation-app/src/i18n.rs:2940` (`AiPrefKeyTip`) plus the new word `AiPrefKeyChecking`; `crates/openstation-app/src/assistant.rs` (`prime_secrets`); `crates/openstation-app/src/ui/assistant.rs:1126-1137` (use `peek`, call `prime_secrets` when the page opens); `crates/openstation-app/tests/system_https.rs` and `e2e/scenarios/SC-M8-30-system-https-and-keys.md`; if M8-3c3 wrote its fake provider inline, move it to `crates/openstation-app/tests/common/fake_provider.rs` and use it from both tests (S8: no third copy of a test server).
- **Unit tests (run on the development PC and in CI on all three systems):**
  - `keychain_add_line_is_hex_and_refuses_odd_values`: `interactive_add_line("OpenStation/ai/x", "sk-AB")` is exactly `add-generic-password -U -s OpenStation -a OpenStation/ai/x -X 736b2d4142\n`; a value with a space, CR/LF or non-ASCII is refused; a name with a space is refused.
  - `keychain_not_found_is_none`: the stderr sample "The specified item could not be found in the keychain." (A-X7).
  - `keychain_password_reads_one_line`.
  - `secret_tool_args_carry_no_secret`: the args of `store` never contain the value; the value is the stdin bytes, with no newline added.
  - `secret_tool_output_is_not_trimmed`: `b"abc"` reads as `abc`.
  - `secret_tool_missing_program_explains`: `with_program("no-such-tool")` gives the install text.
  - `cached_store_asks_once`: a counting fake `SecretStore` behind `Cached`; ten `get`s give one inner call; `set` updates the memory; an error is not remembered; `peek` is `None` before the first `get`.
  - `uncached_stores_peek_none`: the memory store's `peek` is `None` (the default method), so callers fall back to `get`.
  - `store_child_times_out`: the fake child is the test binary itself (`std::env::current_exe()` plus an env switch that makes it sleep), with a 1 s limit through the constructor parameter, so the test is cheap and runs on Windows too.
  - App: `prime_secrets_fills_the_cache_off_thread` with `AiSettings::with_store(Some(tmp), Arc::new(Cached::new(<counting fake>)))`: after `prime_secrets` returns, `peek` becomes `Some(..)` within 1 s, and the calling thread never waited on the fake.
- **Opt-in real tests:** `keychain_round_trip_when_asked` (`#[cfg(target_os = "macos")]`) and `secret_tool_round_trip_when_asked` (`#[cfg(all(unix, not(target_os = "macos")))]`), both only with `OPENSTATION_TEST_CREDENTIALS=1`, name `OpenStation/test/<pid>`. Values: `"fake-key-a1_b2.C3"` for the Keychain (printable ASCII only there) and `"a b\"c\\d"` for secret-tool. Run only in REL-c6's CI jobs (D16: never by default).
- **E2E:** SC-M8-30 (D30) `e2e/scenarios/SC-M8-30-system-https-and-keys.md`:
  ```
  SCENARIO SC-M8-30: AI providers through the system's own HTTPS client and key store
    GIVEN  a provider whose base URL is a scripted server on 127.0.0.1, its key in an
           in-memory store, and the curl transport
    WHEN   the assistant sends a turn, then a second turn the user stops during
           the stream, then a turn the server answers with 401
    THEN   the server saw the key header, the curl command line is only "-q -K -",
           the first answer arrives in pieces, Stop ends the second within a
           second, and the third shows the provider's error message
    TAGS:  M8 REL xplat
  ```
  Test: `crates/openstation-app/tests/system_https.rs`, `sc_m8_30_system_https_and_keys`. **The engine has no transport seam** (What exists, row 16), so the test uses the library seam the existing SC-M8-02 test uses: `assistant::ask_headless(app, &ai, Arc::new(ai_core::curl::Curl::system()), &p, text, mode, turns, sink)` with `ai = AiSettings::with_store(Some(tmp), Arc::new(MemoryStore))` (D16), and a `Session` for the Stop case. It calls `netguard::allow(|p| p.assistant = true)` first and turns the assistant switch on in its in-memory settings if `ask_headless` checks it. It adds no new production seam and no new setting. The server is the shared fake provider (above). It runs on the development PC through Windows' curl.exe and in CI on all three systems; the same "must not skip on Windows" rule applies.
- **Engine:** `ai.key` already sets/deletes keys; no change.
- **Docs:** decisions.md ADR-013 addendum part two (keyring dropped, tools chosen, D8; the still-open parts of A-X5..A-X10, A-X14 and A-X15 logged as assumptions with ids in the A-series: take the next free numbers after the highest A-id in decisions.md at integration time, since other briefs are claiming A-ids in parallel); m8-ai.md §9 line 242; USER_GUIDE (Linux: `libsecret-tools`; macOS: nothing to install); roadmap row for SC-M8-30; CHANGELOG.

### REL-c3b - key-store follow-ups: `ai.key` off the window's thread, sign-ins read past `Cached` (M; ai-core and the app; builds the app crate; added 2026-12-24, lead note L42)
- **Why:** the two points REL-c3 handed the lead (decisions.md, round 12, REL-c3: "Open, for the lead's decision" and "Found, for the lead").
  1. `ai.key` keeps or forgets a key on the thread that runs it; in the window that is the window's own (Preferences ▸ AI providers ▸ Keep the key, the Command line). On macOS and Linux a locked key ring holds the window for up to the store's 60 s limit. **The lead's decision:** REL-c3's rule "the window never waits for a key store on its own thread, on any system" covers `ai.key` and every other command the window runs that writes or deletes a kept key or sign-in. Find them all (at least `ai.key` and `ai.provider.remove`; every caller of `SecretStore::set`/`delete` and of `oauth::store::{save, delete}` that a click or the Command line reaches) and list them in the notes.
  2. `secrets::system()` wraps the Keychain and Secret Service stores in `Cached` (REL-c3a), and `oauth::store::load` (through `get_long`) reads through it. The OAuth token cache reads the record again after it takes the lock folder, because another program may have renewed or ended the sign-in meanwhile (`ai-core/src/oauth/cache.rs`); through `Cached` that read answers the remembered record, not the one another OpenStation program wrote. With refresh-token rotation the second program's renewal then fails and asks the user to sign in again. Windows is not affected (Credential Manager is not wrapped, REL-c3 decision 5).
- **Approach (another with a reason is fine):**
  - ai-core: a read that always asks the store: `SecretStore::get_fresh(&self, name)`, whose default calls `get`; `Cached` overrides it, asks the inner store, never answers from memory, and remembers the answer under the write-counter rule of `cached.rs` (a read that a write overtook is not remembered). Every read of `oauth::store` (`get_long`, `parts_named`, `delete_long`) uses it. Or: `Cached` remembers only the API-key names (`key_name`, `OpenStation/ai/<id>` with no further part) and passes every other name through. Say which and why in the notes. The API-key reads of Preferences keep `get` and `peek` as REL-c3 left them.
  - App: a window path beside `collision_check_in_background` and `backup_in_background` in `ui/tasks.rs::run_call_maybe_background`: a call of point 1 that passes `api::check_call` runs in a background task; one such task at a time, as REL-c3 decision 4 holds for checks (no two key-store programs or unlock prompts side by side, and none beside a running `check_keys`); its outcome, status line and log line arrive on the window's thread as for any other call (the window-path rule of lead note L38: the engine's refusal first, `api::log_call` / `log_failure`); Preferences shows that the key is being kept while it runs and its row updates when it ends (`AiSettings::key_writes`). The engine's own path (`--exec`, scripts, MCP without a window) stays as it is.
- **Tests:** ai-core `cached_fresh_read_sees_another_programs_write` (two `Cached` over one shared counting inner store: A reads and remembers, B writes a new value through its own `Cached`; A's `get` still answers from memory, A's `get_fresh` answers B's value and A remembers it from then on) and `oauth_load_reads_past_the_memory` (a record saved through B is the one `load` through A gives after A had read the older one, also for a record in parts). App window test: a store whose `set` waits until the test lets it go (a channel); Keep the key, or `ai.key` from the Command line: frames keep running while `set` waits (the frame count advances, the window's thread never called `set`), Preferences says the key is being kept; let go: the row shows the key kept and the log has the call's line; a second `ai.key` while the first runs waits for it (never two `set`s at once).
- **Must not change:** the engine's `ai.key` results and words; `peek`; Windows' store (still not wrapped); REL-c3's `prime_secrets` and `check_keys`.
- **Depends on:** REL-c3.
- **Docs:** decisions.md (both points closed), USER_GUIDE (one sentence: keeping or forgetting a key runs in the background), CHANGELOG, the roadmap row of SC-M8-30.

### REL-c4 - app platform fixes and `system.info` (S; app; builds the app crate)
- **Depends on:** M2-b4 and M8-6a3 (`recovery.rs`), M8-3c1 and M8-3c3 (`server.rs`, `mcpserve.rs`), M8-2a9 (`osclip.rs`), M6-c1 and M8-4a2 (`mcpserve.rs`) (F19); REL-c2 for the `https` row's `Curl::version` (if REL-c2 is not approved, the row says "not built for this system"). D15's `kind` if it exists by then.
- **Files:** `recovery.rs`, `tests/e2e_scenarios.rs:1958-1972`, `server.rs:173-185`, `osclip.rs` (test switch only, if Question 2 is answered yes), `mcpserve.rs` (`Client::offered`), `ui/aiwin.rs:608-620`, `api/aicmds.rs:111`, new `api/system.rs` for `system.info`, `api/commands.rs` (one `Spec`, append-only), `i18n.rs` (row texts, append-only), `ui/tasks.rs`/console help if commands are listed there. No ribbon or shell change (the clipboard work is gone, D24).
- **Unit tests:**
  - `recovery::a_copy_left_behind_is_offered_and_a_running_ones_is_not`, without the `cfg!` split (runs on Windows through `LockFileEx`, in CI on Linux/macOS through `flock`).
  - `recovery::a_lock_held_without_sharing_counts_as_running`: a Windows-only test that opens a lock with `share_mode(0)` the old way and expects `running` to be true (an older build still running).
  - `recovery::the_check_leaves_no_lock_behind`: after `left_behind()`, a second `try_lock` on the left-behind run's lock succeeds.
  - `server::api_file_is_private_on_unix` (`#[cfg(unix)]`, mode 0600, also when the file existed with 0644 before; runs in CI on Linux and macOS); on all systems, that the file is rewritten with `truncate`.
  - `mcpserve::windows_clients_only_on_windows`.
  - `system_info_lists_every_capability`: rows `os`, `https`, `keys`, `clipboard`, `autosave lock`; it starts no key-store process and opens no socket (after the call, `netguard::attempts()` holds no `Connect` and at most one `Spawn` of curl).
- **E2E:** SC-M7-10 (existing, copy/paste + autosave) gets its recovery step on every system. `system.info`: **SC-M0-05** (D30) `e2e/scenarios/SC-M0-05-system-info.md`:
  ```
  SCENARIO SC-M0-05: What this system supports
    GIVEN  a headless app with settings in memory
    WHEN   system.info runs through the engine
    THEN   it lists os, https, keys, clipboard and autosave lock, each with a
           state; on Windows https is WinHTTP, keys Credential Manager and
           clipboard Win32; it refuses a parameter
    TAGS:  M0 REL xplat
  ```
  Test `sc_m0_05_system_info` in `crates/openstation-app/tests/api_engine.rs` (append-only, F7; engine `run` on a text command, as the other engine tests do). On Linux and macOS (CI) it asserts the same five row names and `clipboard: ... in-app only`.
- **CI:** all of the above on all three systems through the existing test job.
- **Engine:** `system.info` (no parameters; refuses parameters with the engine's usual error).
- **Docs:** USER_GUIDE (recovery after a crash on macOS/Linux is immediate now; `system.info`); roadmap rows SC-M7-10 / SC-M7-15 notes and SC-M0-05; decisions.md one entry (File::try_lock replaces the share-mode trick, why); CHANGELOG.

### REL-c5 - launcher parity (M; scripts + one test file in the app's tests; builds the app crate's tests)
- **Depends on:** every package that adds a launcher command or option: M2-b1 (`perf`), M4-e2 (`northstar`), M8-3c3 (pack deny-list), M8-4a4 (pack flags), M8-6a2 (`fmt`, `lint`), REL-b1 (`installer`), REL-b4 (`OPENSTATION_COMMIT`); REL-c4 (same lane, before it). No other script package in the same wave (F18).
- **Files:** `openstation.sh` (guard, `xcheck`, doctor rows, lower-cased command, `installer` answered as Windows-only, `linux_packages` adding `curl libsecret-tools`), `scripts/openstation.ps1` (`xcheck`, `cross targets` row), `crates/openstation-app/tests/launcher_parity.rs`, USER_GUIDE.md:1940-1960 (the "no such guard yet" sentence goes).
- **Steps:** Approach 5. Keep both scripts ASCII; the ps1 stays PowerShell 5.1-compatible; prefer the Edit tool (PowerShell encoding pitfalls: BOM-less files read as ANSI, curly quotes, backtick escapes).
- **Tests:** `launcher_parity.rs`: `same_commands_in_both_launchers`, `same_options_and_environment_in_both_helps`, `launchers_are_ascii_and_sh_has_lf`, `crate_paths_fit_the_sh_guard`, and the parser self-check `a_missing_command_is_reported`. These run in CI on all three systems. Shell-level checks on the development PC with MinGit's sh: `<MinGit>\usr\bin\sh.exe -n openstation.sh`, `dash.exe -n openstation.sh`, and `OPENSTATION_PLATFORM=linux` runs of `help`, `doctor`, `xcheck` (expect "skipped" rows when targets are missing) and a guard drill: build folder pointed at a scratch `CARGO_TARGET_DIR`, a crate file rewritten with an older date (`touch -r Cargo.toml <file>` after editing a copy), then `build` must print the guard warning and `cargo clean -p` that package. MinGit has `b2sum` but no `cksum`/`sha256sum`, so the drill exercises the `b2sum` fallback there; put `<MinGit>\usr\bin` first on PATH inside the sh. The real-system runs of `doctor` and `smoke` are REL-c6's CI jobs.
- **E2E:** SC-M0-04 (D30) `e2e/scenarios/SC-M0-04-launchers.md`:
  ```
  SCENARIO SC-M0-04: The two launchers offer the same commands and guard against stale sources
    GIVEN  openstation.cmd and openstation.sh in a checkout
    WHEN   their command lists and help texts are compared, and a source file is
           put back with an older date before a build
    THEN   both have the same commands, options and environment variables, and
           the next build compiles that file's package again (doctor lists it)
    TAGS:  M0 launcher xplat
  ```
  Test: `launcher_parity.rs` (the comparison, in CI on all three systems); the guard drill is quoted in progress.md for the ps1 (real) and the sh (Git sh, `OPENSTATION_PLATFORM=linux`); the guard on real Linux/macOS is verified when REL-c6's `doctor` job shows the `sources` row and a drill step there passes.
- **Engine:** none (launchers are outside the app).
- **Docs:** USER_GUIDE launcher section (xcheck, sources row on both); progress.md; CHANGELOG.

### REL-c6 - CI jobs for the non-Windows checks (S; CI configuration only, builds nothing locally)
- **Depends on:** REL-b3 (ci.yml extension; never two ci.yml edits in one wave, merged one after the other) and REL-b5 (history published, first CI run); REL-c2..c5 (the checks exist). The remote exists (N1).
- **Files:** `.github/workflows/ci.yml` (with REL-b; m8-live appends its own Windows step in coordination).
- **Steps:** the table in Approach 6: a curl install step on Ubuntu before `http_local`; `sh openstation.sh doctor` and `smoke` on Ubuntu (xvfb) and macOS, plus a guard drill step on Ubuntu; the macOS Keychain job; the optional Linux Secret Service job.
- **Tests:** the jobs themselves; the workflow cannot be run or schema-checked on the development PC, so the first green run is quoted from CI.
- **Docs:** roadmap: turn "[UNVERIFIED] macOS/Linux" rows to results only with quoted CI output; progress.md lists which assumptions (A-X4, A-X6, A-X7, A-X9, A-X11, A-X13, A-X16) the run settled.

---

## Risks and what stays [UNVERIFIED]

### Everything in the roadmap and docs marked [UNVERIFIED] for macOS/Linux, grouped by what would verify it

**A. `cargo check`/`clippy` from the development PC (REL-c1) - turns "does it compile" into a fact before a push:**
- that every crate compiles and is clippy-clean for Linux and macOS (implicit in every "CI [UNVERIFIED]" row of roadmap.md:30-63). CI's native clippy is the authoritative check after a push.

**B. Tests on the development PC through the curl transport (REL-c2, REL-c3) - the logic, not the platform:**
- the HTTPS transport's request/stream/cancel/error behaviour (roadmap.md:51 "macOS/Linux have no HTTPS transport yet"; m8-ai.md:318).

**C. CI on `ubuntu-latest` / `macos-latest` (existing jobs plus REL-c6):**
- SC-M0-01 window on macOS and Linux (roadmap.md:30; m0-foundation.md:27; progress.md:1862).
- all E2E scenarios and unit tests on those systems ("CI [UNVERIFIED]" on every row of roadmap.md:31-63; plan briefs m2-display-snap, m2-step, m2-robots, m3-tests-motion (libm tolerances), m7-backup (rename/junction tests)).
- curl transport on macOS/Linux, including Apple's curl and Ubuntu's curl (A-X4, A-X5, A-X16).
- Keychain round trip (A-X6, A-X7, A-X8); Secret Service round trip under dbus-run-session (A-X9, A-X10).
- `flock` recovery locks (A-X11).
- `openstation.sh doctor`, `smoke` (with `xvfb-run`), `pack` and the `.tar.gz` (roadmap.md:54; progress.md:328, 1521).
- `openstation.sh northstar` when that brief lands (northstar.md:337). `openstation.sh perf` is not run in CI (m2-perf: needs a real GPU).
- the sh source guard on real systems with `sha256sum` (Linux) / `shasum` (macOS) (A-X13).

**D. A person on a real Linux / macOS desktop (no CI can do it):**
- native file dialogs on Linux through the XDG portal (decisions.md:1740; progress.md:1372).
- the apt/dnf/pacman package names other than Ubuntu's and run-time library names in `openstation.sh` (marked ASSUMPTION, `openstation.sh:228-230`; progress.md:1521), `xcode-select` handling, every install branch.
- line widths and rendering on macOS/Linux GPUs (roadmap.md:52; progress.md:220), slow-click timing (roadmap.md:49).
- the settings paths on macOS/Linux (progress.md:1266), MCP client config paths there (`mcpserve.rs:532-561`, roadmap.md:50).
- OAuth browser opening with `open` / `xdg-open` (m8-s3-oauth.md:152).
- the prebuilt binary from a transfer archive on another Linux/macOS machine.
- the Secret Service unlock dialog on a real desktop (A-X10).

**E. Stays [UNVERIFIED] whatever is built here:** proxies with PAC or NTLM/Kerberos sign-in on macOS/Linux (curl reads only env proxies; WinHTTP is the only path with PAC); company root certificates on Linux (depends on how the distribution's CA bundle was updated).

### Risks
- **The ADR change needs the user** (D8, Question 1). Until approved, do not start REL-c2/REL-c3; REL-c1, REL-c4, REL-c5 do not depend on it. If declined, the fallback in Approach 2 applies and REL-c2/REL-c3 become CI-only verified.
- **curl version spread**: old curls may reject an option. The version that added `suppress-connect-headers` was not read; `proto` and `noproxy` are old, but their versions were not read either. curl 8.23 exits 2 on an unknown config option (Fact 27); older versions were not tested. Mitigation: on exit code 2, report the curl version in the error; `system.info` shows the version.
- **(second pass) Ubuntu desktop has no curl or secret-tool** (Fact 26). Users of a prebuilt binary who skip the launcher get "install curl" / "install libsecret-tools" errors before their first AI turn. Mitigation: the launcher's setup installs both, `system.info` and doctor name them, and the `.deb` (REL-b2) declares them. The in-process libcurl option is noted in the ADR addendum.
- **(second pass) The key store's first read can wait for an unlock dialog.** `Cached` + `prime_secrets` keep it off the UI thread; `ai.key` may still block up to 60 s for a deliberate action.
- **netguard's `Spawn` purpose** may not exist when REL-c2 lands (M8-3c1's enum lists only network purposes today). REL-c2/REL-c3 add the variant if missing; an additive change in another package's crate, so the integrator merges it with a note to the netguard owner.
- **Spawning per request** adds tens of milliseconds; irrelevant against multi-second LLM turns, but M8 tool rounds make many calls: measure on the development PC with `--perf-log` against the local server and quote it.
- **The parity test reads script text**: it must parse simple, stable markers (`$known = @(`, `case $COMMAND in`); if a script is refactored, update the test in the same commit.
- **Cross-check build folder size**: each target's check output is a few hundred MB under `%LOCALAPPDATA%\openstation-target-xcheck`; outside synced folders.

---

## Questions for the user

1. **(D8, decided as recommended, pending the user's OK) Replace ADR-013's plan for macOS/Linux (ureq + rustls + rustls-platform-verifier, keyring) with the systems' own programs (curl for HTTPS; `security` on macOS and `secret-tool` on Linux for keys)?**
   - The planned crates need a C compiler (ring or aws-lc-rs). Linux and macOS build machines and CI runners have one, but the development PC does not, so the crates could not even be compile-checked before a push. They also add 10-20 crates.
   - The programs add no crate, the curl transport is tested on the development PC (Windows ships curl 8.23) and in CI, and secrets stay off command lines.
   - Trade-off: **Ubuntu's desktop does not come with `curl` or `secret-tool`** (checked in Ubuntu's 24.04 and 26.04 image lists). People who build with `openstation.sh setup` get both installed, in the same sudo step that already installs the build tools. People who run a prebuilt binary must install them, and OpenStation tells them how.
   - On macOS, a key kept through `security` can be read by any program of the same user via `security`. That is the same as Windows Credential Manager today.

   **Recommendation: yes.** (Blocks REL-c2 and REL-c3. Fallback: ADR-013 as written, verified only in CI.)
2. **May the existing Windows clipboard test be put behind `OPENSTATION_TEST_CLIPBOARD=1`?** Today it writes the real clipboard on every test run and then puts the old text back. That breaks the rule that tests never touch the user's clipboard. **Recommendation: yes.** (Not blocking; part of REL-c4 if yes.)

Settled since research: the Rust standard libraries for Linux and macOS may be installed (D9); no system clipboard on macOS/Linux (D24, ADR-012 stands).

---

## Reconciliation notes

- N1 (public repository): removed the development PC's toolchain version and host details, replaced the registry folder hash with `*`, wrote "the development PC (Windows, no C compiler, no admin rights)", replaced the sample street-name string with a neutral one, and changed "the user's approval quoted" to "recorded in indirect speech".
- N1, N3 (CI exists): removed every "until a remote exists" / "needs the remote" wording; added the CI table (Approach 6) and a CI line to each package; REL-c6 now depends on REL-b3/REL-b5, not on a remote.
- D6, C22 (netguard): `Curl::send` checks `req.purpose` with `Reach::Connect` before spawning; `Curl::version` and the key-store children check `Purpose::Spawn`; allow-list rows in `tests/network_sites.rs`; tests call `netguard::allow`; new test `refused_request_starts_no_curl`; REL-c2 depends on M8-3c1.
- D8 (pending the user's OK): the brief is written for curl / `security` / `secret-tool`; the ADR-013 fallback is one marked box in Approach 2; Question 1 marked as the decision of record.
- D9: `rustup target add` allowed; the question is removed and REL-c1 no longer asks first.
- D11, S8: the HTTP head parser and the Keychain hex encoder are private with the codec comment (or use `codec` if it exists); SC-M8-30 reuses M8-3c3's fake provider instead of a third copy of `serve`.
- D13: noted that curl needs no job object (`procjob.rs` not used).
- D15: `system.info` is `kind: Read` (or `edits: false` until the field exists).
- D16, C6, S13: the key-store tests and SC-M8-30 use `AiSettings::with_store` / `keys_in_memory`; real-store tests stay opt-in and run only in CI; curl's stderr is scrubbed through `Redactor::scrub`; `prime_secrets` uses `ai.secrets()`.
- D17: curl logging goes through the `log` facade once REL-a1 has it.
- D24: the macOS/Linux clipboard (pbcopy, wl-clipboard, xclip) is removed from REL-c4, from doctor and setup, from the risks, and from `system.info` (now `Win32` or `in-app only`); Facts 21-23 are kept and marked unused; A-X12 is marked not applicable; the old Question 3 is settled.
- D30, C13: scenario ids SC-M0-04 (launchers), SC-M0-05 (`system.info`), SC-M8-30 confirmed; Fact 30 restated from D30; SC-M8-30 test named `sc_m8_30_system_https_and_keys`.
- M8-2a6 (m8-s2): curl exit codes 6/7/28/60 map to `HttpError::Unreachable` `Reach` variants, and `speed-time` follows `timeout_ms`; new tests `curl_exit_codes_map_to_reach`, `config_speed_time_follows_timeout`, `closed_port_is_no_connection`.
- F14, F16: REL-c2 lands after M8-3c1, M8-2a6 and M8-3b-4 and carries their tests into `http_local.rs`; M6-a4 writes there later.
- F15, F17: REL-c3 splits `secrets.rs` last (after M8-3b-2, M8-3a4, M8-3c1, M8-3c3) and sits in wave 21, away from the M8 lane's assistant files.
- F18: REL-c5 is the last script package; its dependencies list every package that adds a launcher command; the sh guard covers `lint`, `perf`, `northstar`, `xcheck`; Windows-only `installer` stays in both command lists.
- F19: REL-c4's dependencies list M2-b4, M8-6a3, M8-2a9, M8-3c1, M8-3c3, M6-c1, M8-4a2; no ribbon/shell edits remain.
- S16: `api.txt` uses `fsutil::write_atomic` with a 0600 temporary file when that helper exists.
- Waves (critic section 5): REL-c2 wave 10, REL-c3 wave 21, REL-c4/REL-c5 wave 23, REL-c1 wave 25 (optional early run), REL-c6 wave 26.
- Work packages: SC-M8-30 moved from REL-c2 to REL-c3, so REL-c2 stays ai-core only (small-crate lane) and REL-c3 is the package that builds the app; REL-c4 shrank to S; each package states whether it builds the app crate and its dependencies by current ids.
