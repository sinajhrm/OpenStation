# REL-c3 - the app side of the system key store, and SC-M8-30

## Changelog

- **Preferences never waits for the key store.** The AI providers page reads whether a key is kept on a thread of its own, on every system. While the store is being read the row says "checking the key store"; if it cannot be read (no `secret-tool`, a locked key ring) it says "the key store could not be read; it is asked again when Preferences opens or a key is kept", with the store's reason on hover. A failed read is asked again only when Preferences opens again or a key is kept or forgotten, never on a frame by itself. On macOS and Linux each read starts a program (`security`, `secret-tool`), which may wait for the key ring's unlock dialog; Windows takes the same path with Credential Manager.
- With "Use the assistant" on, the kept keys are read once at start, in the background, so the Keychain and Secret Service stores remember them before Preferences or a chat asks.
- The key field's tip names the store of each system: Credential Manager on Windows, the Keychain on macOS, the Secret Service on Linux.
- New end-to-end test SC-M8-30: the assistant through the system's `curl` with its key in a store in memory, against a scripted provider on this computer: a streamed answer, Stop during a stream, a refused key.

## User guide

Section "The assistant", step **1. Set up a provider**, replace the sub-item "The key goes into Windows Credential Manager." with:

```
   - The key goes into the system's credential store: Credential Manager
     on Windows, the login Keychain on macOS, the Secret Service (GNOME
     Keyring, KWallet) on Linux.
```

and add after the sub-item "It is never written into the settings, stations, chats or logs.":

```
   - Under the provider, the line says whether a key is kept. On macOS
     and Linux reading the key store starts a small program, which may
     ask you to unlock your key ring: until it answers, the line says
     "checking the key store", and OpenStation goes on meanwhile. If the
     store cannot be read, the line says so (point at it for the reason);
     it is asked again when you open Preferences again or keep a key.
```

In the "Notes on the providers" list, after the **macOS and Linux** item on `curl`, add:

```
- **Keys on macOS and Linux.** macOS needs nothing installed: keys go
  into your login Keychain through the system's `security` program. On
  Linux keys go into the Secret Service through the `secret-tool`
  program, which Ubuntu does not install by default: install it with
  `sudo apt install libsecret-tools`. Without it, keeping a key says
  "secret-tool was not found: install it (on Ubuntu: sudo apt install
  libsecret-tools), or use an environment variable or a token command",
  and those two ways work without any key store.
```

## Decisions and assumptions

For docs/decisions.md (one entry, "Preferences and the key store off the window's thread", REL-c3, 2026-12-24):

- **Context.** On macOS and Linux every read of the key store starts a program (REL-c3a: `security`, `secret-tool`) that may wait up to 60 s for the key ring's unlock dialog. Preferences, AI providers read the store for every provider with a kept key on every frame (brief docs/plan/xplat.md, Fact 33). `Cached` (REL-c3a) remembers answers but not failures, so a failed read started a program again on every frame. The lead's note for this package: the window never waits for a key store on its own thread on any system, and a failed read must not be started again on every frame.
- **Decision.**
  - `AiSettings::prime_secrets(wake)` asks the store once for every provider that signs in with a kept key, on a thread of its own, and returns at once; `AiSettings::check_keys(names, wake)` does the same for chosen names. Both return a `KeyCheck` (per name: kept, not kept, or the store's error; never the key) and call `wake` when every name has its answer. A key read is registered with the `Redactor` and dropped. The app calls `prime_secrets` at start when "Use the assistant" is on, and Preferences takes that check as its first one (it wakes the window when it ends).
  - The Preferences row shows `SecretStore::peek` when the store remembers the name (`Cached` on macOS and Linux), else the newest `KeyCheck` that covers it, else "checking the key store". The window never calls `get`.
  - **When the store is asked again:** when Preferences opens (for every provider whose key the store does not already remember as kept or not kept: a read that failed is asked again then), after a key is kept or forgotten through the engine (`ai.key`, `ai.provider.remove`; counted per `AiSettings`, `AiSettings::key_writes`), and for a provider set up while Preferences is open. Never again on a frame by itself: with a locked key ring and Preferences open, the store is asked once per opening.
  - **One check at a time, the start's included.** While a check runs, no other starts: opening Preferences while the start's check runs takes it as the opening's check; closing and opening again while a check runs keeps it as the new opening's; a key kept or forgotten while a check runs waits for it (its answers are not looked at, `Cached` does not remember them either since a write came between) and the store is asked after it. So no two key-store programs (and no two unlock prompts) run side by side from Preferences.
  - **Proof:** `preferences_read_the_key_store_off_the_window_thread_for_every_source` runs with a store asked each time (Windows' configuration) and with `Cached` (macOS and Linux), each with the demo station and with an opened backup, counting the store's reads: the start's read is the only one over a Preferences opening and a reopening while it runs; a failed read is not asked again over 60 frames; the next opening asks once, and the row says "checking the key store" while that read runs (also where `Cached` remembers the failure); after a read that succeeded, an opening asks `Cached` nothing and the uncached store once; `ai.key` while a read runs starts no second read beside it, and the row follows the change after it.
  - **Windows takes the same path** (a check on its own thread, then the row), with Credential Manager not wrapped in `Cached`: it is answered by the window's check, and read again at each opening, so a key changed outside OpenStation shows at the next opening.
- **Why the key changes are counted per `AiSettings` and not per process.** The window's engine calls and its Preferences share one `AiSettings`; a process-wide count would make the window read its store again for a key kept by another, unrelated settings object (for instance a test of the same process).
- **Why Windows is not wrapped in `Cached`.** A remembered key store breaks the cross-program check of OAuth renewal: `TokenCache` re-reads the record through the store after taking the lock folder, because "another program may have renewed or ended it meanwhile" (`ai-core/src/oauth/cache.rs`); a remembered answer would hand back the record this program read earlier.
- **Found, for the lead (not this package's to change, ai-core):** the same holds for macOS and Linux since REL-c3a. `secrets::system()` gives `Cached<Keychain>` / `Cached<SecretTool>` there, and `oauth::store::load` reads through it, so with two OpenStation programs open, the second renews an OAuth sign-in with the record it remembered, not the one the first program wrote (with refresh-token rotation that renewal fails and asks the user to sign in again). A possible fix: OAuth records read past the memory (a method on `Cached` or on the trait for a fresh read), or `Cached` remembering only `OpenStation/ai/<id>` names.
- **Deviations from the brief.**
  - The brief's `prime_secrets(&self)` takes a `wake: Option<Wake>` and returns `KeyCheck` (marked `#[must_use]`; dropping it is fine, the thread runs to its end) so that a store without a memory (Credential Manager, the store in memory) can be shown too, and so that Preferences can take the start's check as its own: the brief let the row call `get` for those, which the lead's note no longer allows.
  - One more word than the brief names: `AiPrefKeyUnread` (a read that failed needs its own line; the brief's design had no state for it).
  - `AiSettings::stored_key_names`, `AiSettings::check_keys`, `AiSettings::key_writes`, `KeyCheck` and the window test helpers `Headless::use_key_store`, `Headless::close_preferences` and `Headless::prime_keys` are additions.
  - No fake provider existed in the app's tests (M8-3c3 wrote none inline; M8-3c4, the planted-secret test, is not built yet), so `tests/common/fake_provider.rs` is new; ai-core's own test servers stay in ai-core (another crate's tests).
- **No new `// ASSUMPTION:`.** The 401 error body and the stream events of the scripted server follow the shapes the app's and ai-core's tests already use (Anthropic's Messages stream and error format; `client.rs`, `stored_keys_are_not_retried_after_401`).

## Progress

**Done.**
- `crates/openstation-app/src/assistant.rs`: `AiSettings::{stored_key_names, prime_secrets, check_keys, key_writes}`, `note_key_write` (crate), `KeyCheck` (`names`, `covers`, `answer`, `done`); unit test `prime_secrets_fills_the_cache_off_thread`.
- `crates/openstation-app/src/api/assistcmds.rs`: `ai.key` and `ai.provider.remove` count a key change after the store was asked, whatever it answered.
- `crates/openstation-app/src/ui/assistant.rs`: `KeyRows` (the rule above: one check at a time, a check running at a key change kept as `stale` and waited for), the row through `peek` and the checks, the reason on hover, `assistant_prefs_closed`, `assistant_prime_keys` / `assistant_prime_keys_now` (the start's check becomes Preferences' first); `ui/keys.rs` tells it when Preferences is not shown; `ui.rs` primes at start when the assistant is on.
- `crates/openstation-app/src/i18n.rs`: `AiPrefKeyChecking`, `AiPrefKeyUnread`, `AiPrefKeyTip` neutral.
- `crates/openstation-app/src/ui/testkit.rs`: `use_key_store`, `close_preferences`, `prime_keys`.
- `crates/openstation-app/tests/common/fake_provider.rs` (the app tests' one provider server) and `tests/system_https.rs` (SC-M8-30); `e2e/scenarios/SC-M8-30-system-https-and-keys.md`.
- `crates/openstation-app/tests/ui_headless.rs`: `preferences_read_the_key_store_off_the_window_thread_for_every_source` (a store asked each time and a `Cached` one, each with the demo station and with an opened backup).
- Engine: no new command; `ai.key` keeps and forgets keys as before.
- The window paints nothing new into the 3D view and runs no command's parts itself (lead notes L36, L38 not touched). No screenshot is needed; if the lead wants one, Preferences, AI providers with a provider and a kept key shows "key kept in the system's credential store" as before.

**Shown to fail** (each change put back with the Edit tool; `git diff` shows only the package): with `prime_secrets` reading the store on the calling thread first, `prime_secrets_fills_the_cache_off_thread` failed with "prime_secrets waited for the store: 10.0042976s"; with the window asking again for names whose read failed, the window test failed with "a failed read was tried again on a frame" (`left: 63`, `right: 1`); with curl's Stop poll at 3 s in `ai-core/src/curl.rs`, SC-M8-30 failed with "Stop ended the stream's connection after 3.012236s". After the review: with a running check dropped at an opening (the code before the fix), the window test failed with "a second read beside the start's" (`left: 2`, `right: 1`); with a check running at a key change dropped instead of waited for, with "a key change started a second read beside the running one" (`left: 5`, `right: 4`); with a row showing "could not be read" from `Cached`'s remembered failure before the running retry, it failed at the remembering store's retry step (no "checking the key store" row). The reviewer's other mutation (no `peek` filter when choosing what to read) changes nothing a user or the store sees: `Cached` answers a name it knows from memory without starting its program, so the store's read count stays the same and the test cannot tell; the filter only saves a thread.

**Stubbed:** nothing of the brief's list.

**Open, honestly:** `ai.key` keeps or forgets a key on the thread that runs it, which in the window is the window's own (a click on **Keep the key**, or the Command line). The brief allows it ("a deliberate action", bounded by the 60 s limit), and on Windows it is a Credential Manager call; on macOS `set` is `security -i` plus a read back, on Linux `secret-tool store`, so a locked key ring can hold the window for up to that limit. If the lead reads the note "the window never waits for a key store on its own thread" to cover `ai.key` too, it is a window path that runs the command in the background (lead note L38 point 3: `api::check_call`, `api::log_call`, `api::log_failure`, a line in `tests/diagnostics.rs`): a follow-up package. The independent review raised the same point; it is left for the lead's decision, not changed here.

**[UNVERIFIED]**
- macOS and Linux: not built or run here. The new code has no `cfg` branch; SC-M8-30 runs there in CI through Apple's curl and (after REL-c6's install step) Ubuntu's; no real Keychain or Secret Service is reached by any test (`OPENSTATION_TEST_CREDENTIALS` unset), and no test reaches the internet (`OPENSTATION_TEST_NETWORK` unset).
- The unlock dialog of a real key ring during a Preferences check (no real store reached).

**How to run** (Windows, in the repository):

```
cargo test -p openstation-app --offline --target x86_64-pc-windows-msvc --test system_https -- --nocapture
cargo test -p openstation-app --offline --target x86_64-pc-windows-msvc --lib prime_secrets
cargo test -p openstation-app --offline --target x86_64-pc-windows-msvc --test ui_headless preferences_read_the_key_store
```

Real result lines of this package's run after the review's fixes (2026-12-24, Windows, debug build):
- SC-M8-30: `curl transport: curl 8.23.0 (Windows) libcurl/8.23.0 Schannel zlib/1.3.2 WinIDN WinLDAP`, `Stop ended the stream's connection after 109.4066ms`, `test sc_m8_30_system_https_and_keys ... ok`, `test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.92s`
- `test assistant::tests::prime_secrets_fills_the_cache_off_thread ... ok`
- `test preferences_read_the_key_store_off_the_window_thread_for_every_source ... ok`
- The whole app test set (`cargo test -p openstation-app`): lib `test result: ok. 532 passed; 0 failed`; `api_engine` 48, `assistant_chat` 25, `batch_rename` 5, `collision` 18, `crash_hook` 3, `delete_paste_plate` 5, `diagnostics` 4, `e2e_scenarios` 47, `licence_rule` 16, `lines_measure` 7, `local_api_stop` 3, `m4_signals` 7, `malformed_files` 39, `mcp_station` 8, `multi_rename_pattern` 4, `network_off` 1, `network_sites` 3, `script_output` 5, `system_https` 1, `ui_headless` 41, `windows_imports` 6, doc-tests 1: 829 passed, 0 failed.
- `cargo clippy -p openstation-app --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings`: `Finished`, no warning.
- `cargo fmt --all --check`: exit 0.

## Boxes

none (the brief: REL-c "closes no box by itself"; it removes the M8 limit "macOS/Linux (the HTTPS backend and secret store) are [UNVERIFIED] until built there" once CI has run SC-M8-30 on Linux and macOS).

## Roadmap rows

Feature-to-scenario table, after the SC-M8-10 row:

```
| AI providers through the system's own HTTPS client and key store (curl on macOS and Linux, Keychain / Secret Service; Preferences reads the key store off the window's thread, "checking the key store", a failed read asked again only when Preferences opens or a key changes) | M8 / REL xplat | SC-M8-30 | `system_https::sc_m8_30_system_https_and_keys` (through Windows' curl.exe 8.23.0 on the development PC; Stop answered in 109.4 ms); `assistant::tests::prime_secrets_fills_the_cache_off_thread`; `ui_headless::preferences_read_the_key_store_off_the_window_thread_for_every_source` (a store asked each time and a remembering one, demo station and opened backup); passes in the package's own run (Windows, 2026-12-24); macOS and Linux [UNVERIFIED] until a CI run; no real key store reached by any test |
```

Also for the shared docs: docs/milestones/m8-ai.md section 9, the line "**Secrets**: Windows Credential Manager through `windows-sys`; `keyring` (MIT/Apache) for macOS and Linux." becomes "**Secrets**: Windows Credential Manager through `windows-sys`; on macOS the login Keychain through the system's `security` program, on Linux the Secret Service through `secret-tool` (ADR-013 addendum part two, decision D8, packages REL-c3a and REL-c3). No crate is added; `keyring` was dropped. Preferences reads the store off the window's thread."
