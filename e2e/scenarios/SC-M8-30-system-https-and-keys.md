# SC-M8-30 — AI providers through the system's own HTTPS client and key store

**Milestone:** M8 (AI harness, the platform part of ADR-013: macOS and Linux reach providers through the system's `curl` and keep keys through `security` / `secret-tool`; decision D8 of the completion plan)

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

**Automation:**
- `crates/openstation-app/tests/system_https.rs`: `sc_m8_30_system_https_and_keys` (a test binary of its own, so the network guard allows provider requests in that process only).
  - The transport is `ai_core::curl::Curl::system()`: on Windows System32's `curl.exe` (a missing one fails the test: Windows 10 and 11 ship it), `/usr/bin/curl` on macOS, `curl` through `PATH` on Linux (elsewhere a missing curl is said and the test returns; CI installs curl on Linux). `Curl::argv()` is exactly `["-q", "-K", "-"]`.
  - The settings are `AiSettings::with_store(None, MemoryStore)` with the Anthropic preset at the server's address and a made-up key in the store; the turns go through `assistant::ask_headless` and, for Stop, a `Session` (the library seam SC-M8-02 uses; the engine has no transport seam).
  - The server is the app tests' one fake provider (`tests/common/fake_provider.rs`): 127.0.0.1 only, one connection per scripted reply, never a redirect, every wait bounded. Its answers are built from Anthropic's documented stream events and error shape.
  - Turn 1: the text arrives as three `Text` events whose times spread over at least 250 ms (the server waits 150 ms before each piece), and the chat's last answer is the whole text.
  - Turn 2: after the first piece, `stop()`; the chat says "stopped", and the server sees the connection close (curl ended) within a second of the stop (127.6 ms on the development PC).
  - Turn 3: 401 with an error message that repeats the key; the error shown holds the message with the key masked (`••••`) and never the key.
  - The server saw `POST /v1/messages HTTP/1.1`, the key in `x-api-key`, an `anthropic-version` header and a whole JSON body on each of the three requests; the network guard recorded three allowed provider requests to 127.0.0.1; the key is registered with the Redactor and the kept chat's text does not hold it. A failing assertion never prints the key.
- `crates/openstation-app/src/assistant.rs` unit test `prime_secrets_fills_the_cache_off_thread`: `AiSettings::with_store(.., Cached<counting slow store>)`; `prime_secrets` returns at once while the store is silent, the store is asked on another thread for the providers with a kept key only, `peek` knows both answers within a second after the store answers, later reads come from the cache, a failed read is known as failed with the store's reason and is asked again only by the next priming.
- `crates/openstation-app/tests/ui_headless.rs`: `preferences_read_the_key_store_off_the_window_thread_for_every_source` — with the demo station and with the synthetic backup open, a counting store that does not answer yet: Preferences, AI providers keeps drawing frames and says "checking the key store"; a locked key ring gives "the key store could not be read ..." and is not asked again in 60 more frames; closing and opening Preferences asks once more ("key kept"); `ai.key provider=anthropic key=` asks once more ("no key yet"), and forgets the key only after the read that was running (REL-c3b); the window's own thread never asked the store.
- `crates/openstation-app/tests/ui_headless.rs`: `keeping_a_key_runs_off_the_window_thread_for_every_source` (REL-c3b) — with the demo station and with the synthetic backup open, with a plain store and one wrapped in `Cached`, a store whose writes wait until the test lets each go: a key typed into the key field and **Keep the key** clicked; 20 frames run in well under the store's wait, the row says "keeping the key in the key store…" and the task "Keeping the key of anthropic" runs; `ai.key` typed in the Command line meanwhile waits (one write at a time, never two at once); let go, the second write runs, then the row says "key kept", the newer key is the one kept and the Command line shows both calls with the key hidden; **Remove** forgets the key the same way ("forgetting the key in the key store…") and the provider is gone; the window's own thread never wrote to the store.
- `crates/openstation-app/tests/diagnostics.rs`: `the_window_logs_its_own_paths_and_keeps_typed_words_out_for_every_source` — the window's background path for `ai.key` and `ai.provider.remove` writes the engine's lines (`api: ai.key (provider, key)` once per call, a failure with the store's reason in the details) and a task per call, and the key in no line.
- `crates/ai-core/src/secrets/cached.rs` unit test `cached_fresh_read_sees_another_programs_write` and `crates/ai-core/src/oauth/store.rs` unit test `oauth_load_reads_past_the_memory` (REL-c3b): a sign-in kept by another OpenStation program is the one this program reads, also in parts, though this program's store remembers an older one.

## User goal

Use the assistant on macOS and Linux as on Windows: providers are reached through the system's own HTTPS client (its proxies and certificates), keys are kept in the system's key store, and the window never stalls on either.

## Scenario

1. **Set up.** Preferences, AI providers: add a provider and paste its key (**Keep the key**, or `ai.key provider=<id> key=<key>`). On macOS it goes into the login Keychain, on Linux into the Secret Service (GNOME Keyring, KWallet), on Windows into Credential Manager.
2. **Look.** The provider's row says "key kept in the system's credential store". While the key store is being read (on macOS and Linux each read starts a program, which may wait for the key ring's unlock dialog) it says "checking the key store"; the window goes on meanwhile. If the store cannot be read (no `secret-tool`, a locked key ring) it says so, the reason on hover, and asks again only when Preferences opens again or a key is kept or forgotten.
3. **Ask.** Send a question: the answer arrives as it is written.
4. **Stop.** Ask again and press Stop while it answers: it ends at once.
5. **Wrong key.** With a key the provider refuses, the provider's message is shown.

## Expected

- The key goes to the provider in its header and nowhere else: never on a command line (curl gets everything on its standard input), never in a setting, a chat, a log line or a test's output; every key read is registered with the Redactor.
- Stop ends the request within a second, also while the provider is silent.
- The window never waits for the key store on its own thread, on any system: reading keys, and keeping or forgetting one (**Keep the key**, **Remove**, `ai.key` and `ai.provider.remove` typed in the Command line or sent by the local API run in the background, one at a time, after any read still running).

## Not covered (honest)

- A real Keychain or Secret Service: no test reaches a real key store (`OPENSTATION_TEST_CREDENTIALS` stays unset); their round trips are opt-in tests that run only in dedicated CI jobs (REL-c6). The stores' logic is tested with scripted programs in ai-core (REL-c3a).
- A real provider over the internet and HTTPS itself (the scripted server speaks plain HTTP on 127.0.0.1); `OPENSTATION_TEST_NETWORK` stays unset.
- Apple's and the Linux distributions' curl: the test runs there in CI (Linux after the curl install step of REL-c6); on the development PC it ran through Windows' curl 8.23.0 (Schannel).
- Without the window (`--exec`, scripts, `--serve`, MCP headless) `ai.key` and `ai.provider.remove` still ask the key store on the thread that runs the command (there is no window to keep responsive), bounded by the key-store program's 60 s limit.
- The unlock dialog of a real key ring during a background key write (no real key store is reached).
