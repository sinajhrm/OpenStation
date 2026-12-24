# REL-c3a - key stores for macOS and Linux in ai-core

## Changelog

- **Keys can be kept on macOS and Linux.** `ai_core::secrets::system()` now gives the login Keychain on macOS (through the system's `security` program) and the Secret Service on Linux and the other Unix systems (GNOME Keyring, KWallet; through `secret-tool`). Until now it gave a store that kept nothing there. Windows still uses Credential Manager; its behaviour does not change.
- No key is ever on a command line: `security` gets it as hex in a command on its standard input, `secret-tool` on its standard input exactly as typed, with no line end added.
- A key-store program that does not answer in 60 s (a locked key ring whose unlock dialog nobody answers) is stopped: "the key store did not answer in 60 s (is it locked?)". No program is left running, however a run ends.
- Each read of these stores starts a program, so they answer repeated reads from memory (`secrets::Cached`).
- The Preferences page and its "checking the key store" word come with REL-c3. Until then the window calls `get` as before, but on macOS and Linux a read that fails now starts a program again on every frame (see "For the integrator" under Progress).

## User guide

Nothing user-facing in this package's own words: the user-guide lines (Linux: install `libsecret-tools`; macOS: nothing to install) are REL-c3's, which wires the stores into the window. Until REL-c3 lands, `ai.key` on macOS and Linux already keeps keys through these stores.

## Decisions and assumptions

### For docs/decisions.md: ADR-013 addendum, part two "Keys off Windows through the systems' own tools" (REL-c3a, 2026-12-24)

**Context.** ADR-013 planned the `keyring` crate for keys on macOS and Linux. Decision D8 of the completion plan proposed the systems' own programs instead: `security` on macOS and `secret-tool` on Linux. The user approved D8 on 2026-12-23 (docs/plan/README.md, "Decisions of record"). Part one of this addendum (REL-c2) covers HTTPS through curl.

**Decision.** `ai_core::secrets::system()` gives:
- Windows: `windows::Credentials` (Credential Manager), unchanged, not cached;
- macOS: `Cached<Keychain>` (`/usr/bin/security`);
- Linux and the other Unix systems: `Cached<SecretTool>` (`secret-tool` through PATH);
- anything else: `NoStore`, as before.

`secrets.rs` became the folder `secrets/` (a move: every name callers used stays where it was): `mod.rs` (the trait, `system()`, `key_name`, `MemoryStore`, `NoStore`, `Redactor`, `ScrubStream`, `Helpers`), `windows.rs`, `keychain.rs`, `secret_tool.rs`, `cached.rs`, `child.rs`. All but `windows.rs` compile on every system, so their logic is tested on the development PC.

**Why not keyring** (brief docs/plan/xplat.md, Approach 3): it adds about ten crates that are not in the local cache; its Linux store (`zbus-secret-service-keyring-store` 2.0.0) was published on the research day; the Linux store's crypto feature decides whether OpenSSL is needed; and it could not be checked on the development PC. The tools add no crate, and their logic is tested on every system. Exposure is the same as on Windows: an item made by `/usr/bin/security` "is trusted to access its data without warning", so any program of the same user can read it through `security`, as any program of the user can call `CredReadW` on Windows.

**Facts used** (brief docs/plan/xplat.md, "Facts", with the sources given there):
- Fact 17, `security`'s manual page (https://keith.github.io/xcode-man-pages/security.1.html): `-i` reads commands from stdin until EOF; `add-generic-password` with `-a` account, `-s` service, `-U` "Update item if it already exists", `-X` "password data to be added as a hexadecimal string"; "By default, the application which creates an item is trusted to access its data without warning."; `find-generic-password ... -w` "Display the password(only) for the item found"; `delete-generic-password [-a account] [-s service]`.
- Fact 18, `secret-tool`'s manual page (https://manpages.debian.org/testing/libsecret-tools/secret-tool.1.en.html): `store --label=...` with attribute pairs; the password is "the contents of stdin until EOF", a newline given is "stored as part of the password"; matching attributes update the item; `lookup` ("If necessary an item will be unlocked"; a newline is added only when printing to a terminal); `clear` removes "all unlocked items that match the attributes"; "On success 0 is returned, a non-zero failure code otherwise."
- Fact 26: Ubuntu 24.04 and 26.04 desktop images ship libsecret and GNOME Keyring but not `secret-tool` (package `libsecret-tools`).
- Fact 33: Preferences reads the key store on every frame while the AI providers page is shown (`ui/assistant.rs`), which is why the program stores are cached.

**How it is built.**
- `secrets/keychain.rs`: service `OpenStation`, account = the key's name. `get` runs `security find-generic-password -s OpenStation -a <name> -w` and reads the one line (its line end left out). `set` runs `security -i` and writes `add-generic-password -U -s OpenStation -a <name> -X <lowercase hex>\n` to its input, then reads the key back with `get` and compares; a key that does not read back as written gives "the Keychain did not keep the key". `delete` runs `delete-generic-password -s OpenStation -a <name>`. A name with a character outside `A-Z a-z 0-9 . _ / -`, an empty name or one starting with `-` is refused ("this provider id cannot be used as a Keychain name; use letters, digits, '.', '_', '-'"), so the account needs no quoting; a key that is empty or not printable ASCII without spaces (0x21-0x7E) is refused ("the Keychain keeps keys of printable ASCII only here"). The hex comes from `codec` through ai-core's `crypto` door (D11).
- `secrets/secret_tool.rs`: attributes `application openstation` and `name <key name>`, label `OpenStation <key name>`, each one argument. `get` runs `lookup` and takes standard output as it is (no trimming). `set` runs `store --label=...` with the key on standard input, nothing added; a key with CR or LF is refused. `delete` runs `clear`. A missing program says "secret-tool was not found: install it (on Ubuntu: sudo apt install libsecret-tools), or use an environment variable or a token command".
- `secrets/cached.rs`: `Cached<S>` remembers each name's answer. Reads are answered from memory after the first; writes and deletes go to the store first and update the memory only on success (a failure forgets the name). A failed read is not remembered as an answer. A read that was asked before a write and answered after it is not remembered (a write counter), so the memory never goes back to an old key. The store is asked without holding the memory's lock, so `peek` never waits. `Debug` shows a count, never a value.
- `SecretStore::peek(&self, name) -> Option<Option<bool>>`, a provided method with the default `None` ("nothing known: call `get`"), so no other implementor changes. `Cached` answers `Some(Some(true))` (kept), `Some(Some(false))` (none kept) and `Some(None)` (the last read failed; the next `get` asks again). The brief did not say what the inner `None` means; this is OpenStation's reading, written in the trait's documentation, for REL-c3's Preferences row.
- `secrets/child.rs`, the bounded runner, the one `Command::new` of the key stores. It asks `netguard::check(Purpose::Spawn, Reach::Spawn { program })` first (the program's name only), starts the program with all three streams piped and no shell, starts the output readers before the writer of the input, keeps at most 1 MiB of standard output and the first 8 KiB of standard error, and gives up after the time limit (60 s; a constructor parameter, so tests use 1 s). Every way out kills and waits for the program: a guard does it when dropped, so an error or a panic does too. A program that ends with success without reading its whole input is an error ("... did not read the whole key"), because the key may have been kept cut short. Errors name the program, never its output. The stores pass the program's error line through `Redactor::scrub`; the Keychain also masks the key and its hex form in that line, in case `security` repeats a failed command (not documented either way).
- **Why the existing runners did not fit** (lead note L8): `auth::process::run` closes standard input (the stores hand the key over on it) and asks the guard about `TokenHelper`, which is refused while "Use the assistant" is off, whereas keys must be kept and read with it off; the program is local and opens no connection, which is what `Spawn` is for. `curl.rs`'s runner is private to curl and built around HTTP answers and Stop. So `secrets/child.rs` is its own guarded site, listed in `crates/openstation-app/tests/network_sites.rs` as `("ai-core/src/secrets/child.rs", "Command::new", "Spawn")`. The two rows of the token-helper command moved with the file from `ai-core/src/secrets.rs` to `ai-core/src/secrets/mod.rs`.

### Assumptions (marked `// ASSUMPTION:` in the code with their ids, unless said otherwise)

For docs/decisions.md, with ids in the A-series (the next free numbers at integration, as the brief says); the brief's ids in brackets:
- **[A-X6] `security -i` reads commands from a pipe, and its exit status when a command fails, are not documented.** Handled by reading the key back after every `set` (`keychain.rs`, `set`). Settled by the opt-in Keychain job on macOS (REL-c6).
- **[A-X7] `security` exits non-zero with "The specified item could not be found in the keychain." when there is no item.** Any failure whose error output holds "could not be found" counts as no key, anything else as an error (`keychain.rs`, `is_not_found`). The exit code 44 the brief names is not relied on. Settled by the same macOS job.
- **[A-X8] `find-generic-password -w` prints a printable-ASCII password as it is** (not as hex); what it prints for other bytes is not documented. Only such keys are accepted on macOS; if the tool printed hex, the read back would fail and `set` says the key was not kept (`keychain.rs`, `value_ok`, marked `// ASSUMPTION (A-X8)`). Settled by the macOS job.
- **[A-X9] `secret-tool lookup` exits non-zero with nothing on standard output when nothing matches.** A failure with empty standard output is "no key" (`secret_tool.rs`, `get`); one that printed something is an error, and what it printed is not shown. Through a pipe no newline is added (Fact 18), so the output is not trimmed. Settled by REL-c6's optional Secret Service job.
- **[A-X10] Linux desktops run a Secret Service** (Ubuntu's image includes GNOME Keyring, Fact 26; others not checked). Without one `secret-tool` fails, and `set` says to use an environment variable or a token command (`secret_tool.rs`, `set`).
- **[A-X15] Program paths:** `/usr/bin/security` absolute on macOS (`keychain.rs`, `PROGRAM`); `secret-tool` through PATH on Linux, because distributions differ (`secret_tool.rs`, `PROGRAM`).
- **[A-X5] and [A-X14]** have no code in this package: A-X5 is curl's availability (REL-c2), A-X14 the Fedora and Arch package names, which the launcher's setup will need for `libsecret-tools` (REL-c5). Both stay open as the brief logs them.
- **New, OpenStation's choices:**
  - The time limit of 60 s per key-store run (the brief's figure; an unlock dialog may wait for a person) and the 1 MiB cap on standard output (a key or token is far smaller) (`child.rs`, `LIMIT`, `OUTPUT_CAP`).
  - What `secret-tool clear` returns when nothing matches is not documented: a failure that prints no error counts as "nothing to remove", one with an error line as an error (`secret_tool.rs`, `delete`).
  - Names starting with `-` are refused by both stores (they would read as options); the Keychain also refuses an empty key (`-X` needs a value). No code comment: the refusal texts say it.
  - The Keychain's character rule means a provider id with other characters (a space, for instance) cannot keep its key on macOS; it says so and points to the allowed characters. OAuth records are kept as base64url (`oauth/store.rs`), so they always pass the printable-ASCII rule.

### Deviations from the brief

- **The fake child of `store_child_times_out` is chosen by a marker argument, not an environment switch.** The runner starts this test binary with `--exact secrets::child::tests::fake_child openstation-keystore-child=<mode>` (the marker is a second test-name filter that matches nothing), the way `auth::process`'s tests already do. An environment switch would have needed a way to set child environments in the production runner; the marker needs none. Same effect: a real child process, the runner's real pipes, kill and wait, a 1 s limit.
- **The stores' unit tests use a scripted runner** (`child::script::Script`, test-only) that records each program, its arguments and its input and gives canned answers, rather than a fake program on disk. That is how the tests can say exactly what `security` and `secret-tool` would have been given without ever starting them. The real runner is tested with this test binary as the child (above) and with a program that does not exist (`secret_tool_missing_program_explains`, `a_missing_program_starts_nothing`).
- Additions the brief did not list: `Keychain::with_limit` / `SecretTool::with_limit` (the brief's "constructor parameter"), `Cached::inner` and `Cached::forget_all`, the `InputNotRead` failure, and the masking of the key's hex form in a Keychain error line.

## Progress

**Done (REL-c3a).**
- `crates/ai-core/src/secrets.rs` moved with `git mv` to `crates/ai-core/src/secrets/mod.rs`; the Windows store went to `secrets/windows.rs` with its opt-in test. Callers see the same names (`system`, `SecretStore`, `MemoryStore`, `NoStore`, `Redactor`, `ScrubStream`, `key_name`, `Helpers`).
- New: `secrets/keychain.rs`, `secrets/secret_tool.rs`, `secrets/cached.rs`, `secrets/child.rs`; `SecretStore::peek` with its default; `system()` choosing per system.
- **The CI job's test keeps its name:** it is now `secrets::windows::tests::credential_manager_round_trip_when_asked` (it was `secrets::tests::credential_manager_round_trip_when_asked`). The job's filter `cargo test -p ai-core --lib credential_manager_round_trip_when_asked` still finds exactly one test: `test secrets::windows::tests::credential_manager_round_trip_when_asked ... ok` / `test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 344 filtered out` (run here without `OPENSTATION_TEST_CREDENTIALS`, so it returned at once and touched nothing).
- `crates/openstation-app/tests/network_sites.rs`: the two token-helper rows point at `secrets/mod.rs`; a new row for `secrets/child.rs` (`Command::new`, `Spawn`).

**Public API added** (nothing removed or renamed; `secrets::child` and `secrets::windows` stay private, as `windows` was before):
- modules `ai_core::secrets::{cached, keychain, secret_tool}`;
- re-exports `ai_core::secrets::{Cached, Keychain, SecretTool}`;
- `Cached::{new, inner, forget_all}`; `Keychain::{system, with_program, with_limit, program}`; `SecretTool::{system, with_program, with_limit, program}`;
- consts `keychain::{SERVICE, PROGRAM}` and `secret_tool::{PROGRAM, APPLICATION, NOT_FOUND}`;
- `SecretStore::peek(&self, name: &str) -> Option<Option<bool>>`, a provided method (default `None`).

**For the integrator: REL-c3 should follow soon.** On macOS and Linux, `system()` now hands out `Cached<Keychain>` / `Cached<SecretTool>`, but `prime_secrets` and the `peek`-based Preferences row are REL-c3's. `Cached` remembers answers, not failures, so until REL-c3 lands every failed read starts the program again, on the UI thread, on every frame the AI providers page reads the store (Fact 33). With `secret-tool` missing that is one failed program start per provider per frame (cheap; netguard keeps at most 512 records). With the key ring locked each read can wait up to the 60 s limit for the unlock dialog, then fails, and the next frame waits again: the window freezes over and over. Windows is not affected (Credential Manager is called directly, as before).

**Unit tests** (all in `cargo test -p ai-core --lib`):
- `secrets::keychain::tests`: `keychain_add_line_is_hex_and_refuses_odd_values` (the exact line `add-generic-password -U -s OpenStation -a OpenStation/ai/x -X 736b2d4142\n`; space, CR, LF, tab, non-ASCII, DEL and empty keys refused; names with a space, `;`, quotes, a leading `-`, non-ASCII refused; OpenStation's own names pass), `keychain_not_found_is_none`, `keychain_password_reads_one_line`, `keychain_set_hands_the_key_over_on_stdin_and_reads_it_back`, `keychain_failures_read_as_sentences`; opt-in `keychain_round_trip_when_asked` (macOS only).
- `secrets::secret_tool::tests`: `secret_tool_args_carry_no_secret` (the arguments never hold the key; the input is the key's bytes with no line end), `secret_tool_output_is_not_trimmed`, `secret_tool_failures_are_none_or_scrubbed_errors`, `secret_tool_missing_program_explains`; opt-in `secret_tool_round_trip_when_asked` (Linux and other Unix but macOS).
- `secrets::cached::tests`: `cached_store_asks_once` (ten reads, one question; set and delete update the memory; an error is not remembered; `peek` is `None` before the first read), `a_failed_write_leaves_nothing_remembered`, `a_read_overtaken_by_a_write_is_not_remembered` (every wait bounded at 5 s, so a `Cached` that holds its memory while asking the store fails it rather than hanging it), `what_is_remembered_is_never_shown`.
- `secrets::tests::uncached_stores_peek_none`.
- `secrets::child::tests`: `store_child_times_out` (this test binary hangs; killed at the 1 s limit; its process id no longer runs), `no_program_is_left_behind_on_any_path` (a failure, too much output, an input never read with success and with an error, the time limit: five runs, none left running, checked with `tasklist` on Windows and `kill -0` on Unix), `the_input_arrives_exactly_and_both_outputs_come_back` (bytes a terminal would change, and 256 KiB, arrive exactly), `a_missing_program_starts_nothing`, `sentences_name_the_program_never_the_output`, and the helper `fake_child`.

**Shown to fail** (each change put back; `git diff` shows only the package): with `Cached` remembering a read that a write overtook, `a_read_overtaken_by_a_write_is_not_remembered` failed; with `Cached::get` holding its memory's lock while asking the store (review fix), the same test failed after 5 s instead of hanging (`left: Some(None)`, `right: None`; `test result: FAILED. 0 passed; 1 failed; ... finished in 5.00s`); with a newline added to `secret-tool`'s input, `secret_tool_args_carry_no_secret` failed; with the runner's guard neither killing nor waiting, `store_child_times_out` failed with "the timed-out program is still running" and `no_program_is_left_behind_on_any_path` with "process 2176 is still running" (those two test-binary children ended by themselves after their two minutes); with the `secrets/child.rs` row taken out of `network_sites.rs`, the scan failed with `"ai-core/src/secrets/child.rs:216: Command::new is not a listed site: ..."`.

**Stubbed:** nothing of this package. Not here by design (REL-c3): `prime_secrets`, the Preferences row using `peek`, the words `AiPrefKeyTip` / `AiPrefKeyChecking`, the shared fake provider, SC-M8-30.

**[UNVERIFIED]**
- **No real Keychain or Secret Service has run.** `keychain_round_trip_when_asked` and `secret_tool_round_trip_when_asked` compile only on their systems and return at once without `OPENSTATION_TEST_CREDENTIALS=1`; they run only in REL-c6's CI jobs (not written yet). No test in this lane started `security`, `secret-tool` or any credential tool of the PC, and `OPENSTATION_TEST_CREDENTIALS` was not set. Every fact about the two tools comes from the brief's sources; A-X6 to A-X10 stay open until those jobs run.
- The code for macOS and Linux was compiled for those systems only by clippy (below), not run there. The runner's tests (`kill -0`, the pipes, the timeout) and the store logic run in CI on ubuntu-latest and macos-latest through the existing test job.
- `crates/openstation-app/tests/network_sites.rs` was not run as the app's test (this lane does not build the app). The file was compiled alone with `rustc --test` (it uses std only; the app package was not built) and run against the tree: `test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.54s`. The integrator runs the real test.
- The app was not built. No public name changed; `SecretStore` gained a provided method, so no app implementor breaks. The app's `InjectedStore` hands out the `Arc<dyn SecretStore>` it holds, so `peek` reaches `Cached` through it.

**How to run** (in the repository; Windows):

```
cargo test -p ai-core --offline --target x86_64-pc-windows-msvc
cargo test -p ai-core --lib --offline --target x86_64-pc-windows-msvc secrets::
cargo clippy -p ai-core --all-targets --offline --target x86_64-unknown-linux-gnu -- -D warnings
cargo clippy -p ai-core --all-targets --offline --target aarch64-apple-darwin -- -D warnings
```

Real result lines of this package's run (2026-12-24):
- lib (with the 24 `secrets::` tests): `test result: ok. 345 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.38s` (after the review fixes: `finished in 2.12s`, the same counts)
- `tests/http_local.rs`: `test result: ok. 12 passed; 0 failed; ...`; `tests/malformed.rs`: `29 passed`; `tests/oauth_flows.rs`: `27 passed`; `tests/oauth_profiles.rs`: `19 passed`; `tests/oauth_tokens.rs`: `14 passed`; `tests/parallel_calls.rs`: `8 passed`; `tests/curl_guard_off.rs`, `tests/net_denied.rs`: `1 passed` each; `tests/deferred_tools.rs`, `tests/sigv4_vectors.rs`: `2 passed` each; all `0 failed`.
- `cargo clippy -p ai-core --all-targets --offline --target <t> -- -D warnings`: exit 0 with `Finished` and no warning for `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin`.
- `cargo fmt --all --check`: exit 0.

## Boxes

none (the brief: REL-c "closes no box by itself").

## Roadmap rows

none (the roadmap row for SC-M8-30 and the m8-ai.md §9 line 242 change stay with REL-c3, which makes the stores visible in the window).
