# Releasing OpenStation

**Read when:** making a release, changing the version, or touching how the program learns its version and commit.
**Related:** [decisions.md](decisions.md) (the versioning policy, package REL-b4), [../CHANGELOG.md](../CHANGELOG.md), [USER_GUIDE.md](USER_GUIDE.md)

## Versions

- One version for the whole workspace: `[workspace.package] version` in the root `Cargo.toml`. Every crate takes it with `version.workspace = true`.
- Versions follow Semantic Versioning (https://semver.org/). While the major number is 0 the program is in initial development and anything may change. The first public version is **0.1.0**.
- A release is tagged `v<version>` (`v0.1.0`). The `v` is a prefix of the tag, not part of the version.
- Dependencies between the workspace's own crates carry only a `path`, never a `version`: nothing of the workspace is published, and Cargo checks a `version` on a path dependency against the local crate ("if a version doesn't match, Cargo will fail to compile", https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html), so a stale key breaks the build at the next bump. `scripts/release-check.py --no-tag` refuses such a key; CI runs it on every push.

## The version line

`--version`, the About window (File ▸ About OpenStation), the diagnostics bundle, crash reports and the first line of every log show one line, built by one function (`openstation_app::diag::version_line`):

```
openstation 0.1.0 (abc1234)
openstation 0.1.0 (dev)
```

The part in brackets is the git commit the program was built from, or `dev` when the build was not told its commit. The commit comes only from the environment variable `OPENSTATION_COMMIT` at build time. The launchers' `pack` (and later `installer`) and the release builds in CI set it; nothing else does. An everyday `build`, `run`, `test`, `check` or `smoke` leaves it unset on purpose: the compiler records the variable, so a value that changed with every commit would make every everyday build compile the app again. After a `pack`, the next everyday build compiles the app crate once (the value went away); no other crate is affected.

`pack` builds before it packs. Close an OpenStation started from the optimized build first: on Windows the running program cannot be replaced, so the build fails. When the build fails (or cargo is missing), `pack` says so and still writes the archive, with the sources only: the program it would have taken may be stale and names no commit.

To build a program that names its commit by hand:

```
OPENSTATION_COMMIT=$(git rev-parse --short HEAD) cargo build --release --locked -p openstation-app      # Linux, macOS
$env:OPENSTATION_COMMIT = (git rev-parse --short HEAD); cargo build --release --locked -p openstation-app # PowerShell
```

## The release check

```
python -I scripts/release-check.py --no-tag      # what must hold on every push
python -I scripts/release-check.py --self-test   # the checks against canned files
```

Standard-library Python 3.11 or newer. `--no-tag` checks every `Cargo.toml` of the checkout for path dependencies with a `version`, and that `CHANGELOG.md` has its `## [Unreleased]` section. It prints one line per problem, with the file and what to do, and exits 1 when there is one. CI's `check` job runs both modes on Linux. A `--tag <tag>` mode for the release workflow (the tag equals the workspace version, the CHANGELOG has the dated section, the user guide names the version) is still to come with the release workflow itself.

## Making a release

Release work has no milestone of its own; it belongs to M0, which owns CI and packaging. Unless the owner says otherwise, the steps are:

1. **Bump the version:** `[workspace.package] version` in the root `Cargo.toml` (for example `0.0.1` to `0.1.0`). Build once so `Cargo.lock` takes the new version of the workspace's crates, and commit the lock file with it.
2. **The changelog:** move what is under `## [Unreleased]` into a new section `## [0.1.0] - YYYY-MM-DD` (the release date, Keep a Changelog 1.1.0, https://keepachangelog.com/en/1.1.0/) and start a fresh, empty `## [Unreleased]` above it.
3. **The user guide:** its version line near the top names the new version; update its "Installing" section if the installers changed.
4. **Check:** `openstation.cmd check` (or `sh openstation.sh check`), `smoke`, and `python -I scripts/release-check.py --no-tag`. Then `pack`, and on Windows `installer` once it exists, and start the packed program with `--version`: it must print `openstation 0.1.0 (<commit>)`.
5. **Commit:** one commit, `M0: release 0.1.0`.
6. **Tag and push:** `git tag v0.1.0`, then push the commit and that one tag (`git push origin main` and `git push origin v0.1.0`; never `--tags`).
7. **Publish:** once the release workflow exists, the tag starts it; it builds the installers and makes a draft release on GitHub. Check the draft's files and notes, then publish it.

The charter's box "CHANGELOG, version tag, installers, and user guide are current" is ticked only after a tagged CI run has produced the installers and the draft release.
