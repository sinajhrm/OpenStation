"""Release checks for OpenStation (docs/RELEASING.md). Standard library only
(Python 3.11 or newer, for tomllib); run it with `python -I`, so nothing from
the current folder or the environment is imported.

Usage:
  python -I scripts/release-check.py --no-tag      the checks that hold on every push
  python -I scripts/release-check.py --self-test   the checks against canned files
  option: --root <folder>   the checkout to check (default: the folder above scripts/)

--no-tag checks:
  1. No path dependency carries a `version` key, in any Cargo.toml of the
     checkout (build output, .git and vendored sources are skipped). Nothing
     of the workspace is published, and Cargo checks such a key against the
     local crate: "if a version doesn't match, Cargo will fail to compile"
     (https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html),
     so a stale key breaks the build at the next version bump.
  2. CHANGELOG.md has an `## [Unreleased]` section, where the changes of the
     next release are collected (https://keepachangelog.com/en/1.1.0/).

Exit codes: 0 every check passed, 1 a check found something (one line per
finding), 2 the command line or the Python version is wrong.
"""
import argparse
import os
import re
import sys
import tempfile
from pathlib import Path

if sys.version_info < (3, 11):
    sys.stderr.write(
        "release-check: Python 3.11 or newer is needed (for tomllib); this is "
        f"{sys.version.split()[0]}.\n"
    )
    sys.exit(2)

import tomllib  # noqa: E402  (after the version check, which explains its absence)

# Folders never searched for Cargo.toml: build output, git's own data,
# vendored third-party sources, private samples (never opened).
SKIP_DIRS = {".git", "target", "dist", "vendor", "node_modules", "RobotStudioExampleFiles"}

# The dependency tables of a manifest (Cargo still reads the underscore forms
# of older editions).
DEP_TABLES = (
    "dependencies",
    "dev-dependencies",
    "build-dependencies",
    "dev_dependencies",
    "build_dependencies",
)

UNRELEASED = re.compile(r"^## \[Unreleased\][ \t]*$", re.MULTILINE)


def dependency_tables(doc):
    """(label, table) for every dependency table of a parsed manifest."""
    for name in DEP_TABLES:
        table = doc.get(name)
        if isinstance(table, dict):
            yield f"[{name}]", table
    targets = doc.get("target")
    if isinstance(targets, dict):
        for cfg, section in targets.items():
            if not isinstance(section, dict):
                continue
            for name in DEP_TABLES:
                table = section.get(name)
                if isinstance(table, dict):
                    yield f"[target.'{cfg}'.{name}]", table
    workspace = doc.get("workspace")
    if isinstance(workspace, dict) and isinstance(workspace.get("dependencies"), dict):
        yield "[workspace.dependencies]", workspace["dependencies"]


def manifest_findings(text, label):
    """Findings for one Cargo.toml: every path dependency with a version key,
    or one line when the file is not valid TOML."""
    try:
        doc = tomllib.loads(text)
    except tomllib.TOMLDecodeError as e:
        return [f"{label}: not valid TOML ({e}); fix the file, then run the check again"]
    found = []
    for table_label, table in dependency_tables(doc):
        for name, spec in table.items():
            if isinstance(spec, dict) and "path" in spec and "version" in spec:
                found.append(
                    f"{label}: {table_label} {name} has path = \"{spec['path']}\" and "
                    f"version = \"{spec['version']}\"; remove the version key (a crate "
                    "of this workspace is never published, and Cargo refuses the build "
                    "once the workspace version moves past it)"
                )
    return found


def changelog_findings(text):
    """One finding when the changelog has no `## [Unreleased]` heading."""
    if text is None:
        return ["CHANGELOG.md is missing: add it with an '## [Unreleased]' section at the top"]
    if UNRELEASED.search(text):
        return []
    return [
        "CHANGELOG.md has no '## [Unreleased]' section: add one above the newest "
        "release, where the next release's changes are collected (Keep a Changelog 1.1.0)"
    ]


def manifests(root):
    """Every Cargo.toml below root, as paths relative to it, sorted."""
    found = []
    for folder, dirs, files in os.walk(root):
        dirs[:] = sorted(d for d in dirs if d not in SKIP_DIRS)
        if "Cargo.toml" in files:
            found.append(Path(folder, "Cargo.toml").relative_to(root))
    return sorted(found, key=lambda p: p.as_posix())


def read_text(path):
    """The file's text (UTF-8, a byte order mark dropped), or None when absent."""
    try:
        return path.read_text(encoding="utf-8-sig")
    except FileNotFoundError:
        return None


def no_tag_findings(root):
    """(number of manifests read, findings) of the --no-tag checks."""
    findings = []
    paths = manifests(root)
    for rel in paths:
        text = read_text(root / rel)
        if text is not None:
            findings += manifest_findings(text, rel.as_posix())
    findings += changelog_findings(read_text(root / "CHANGELOG.md"))
    return len(paths), findings


def run_no_tag(root):
    count, findings = no_tag_findings(root)
    if count == 0:
        findings.insert(0, f"no Cargo.toml found under {root}: is --root the checkout?")
    for line in findings:
        print(f"release-check: {line}")
    if findings:
        print(f"release-check: {len(findings)} problem(s) found")
        return 1
    print(
        f"release-check: ok - {count} Cargo.toml files, no path dependency carries "
        "a version; CHANGELOG.md has [Unreleased]"
    )
    return 0


# ---- self-test ---------------------------------------------------------------

STALE_INLINE = '[dependencies]\nkine = { version = "0.0.1", path = "../kine" }\n'
CLEAN_INLINE = '[dependencies]\nkine = { path = "../kine" }\nglam = "0.34"\n'
REGISTRY_ONLY = '[dependencies]\neframe = { version = "0.38", default-features = false }\n'
STALE_TABLE = '[dependencies.kine]\npath = "../kine"\nversion = "0.0.1"\n'
STALE_TARGET = (
    "[target.'cfg(windows)'.dependencies]\n"
    'osclip = { path = "../osclip", version = "0.0.1" }\n'
)
STALE_DEV = '[dev-dependencies]\nfuzzkit = { path = "../fuzzkit", version = "0.0.1" }\n'
STALE_WORKSPACE = '[workspace.dependencies]\ncodec = { path = "crates/codec", version = "0.0.1" }\n'
WORKSPACE_REF = "[dependencies]\ncodec = { workspace = true }\n"
BROKEN = "[dependencies\nkine = 1\n"
CHANGELOG_OK = "# Changelog\n\n## [Unreleased]\n\n### Added\n- x\n\n## [0.1.0] - 2027-01-04\n"
CHANGELOG_NO = "# Changelog\n\n## [0.1.0] - 2027-01-04\n\n### Added\n- x\n"
CHANGELOG_DEEP = "# Changelog\n\n### [Unreleased]\n"


def self_test():
    failures = []
    count = 0

    def expect(name, got, want):
        nonlocal count
        count += 1
        if got != want:
            failures.append(f"{name}: expected {want!r}, got {got!r}")

    def findings(text):
        return len(manifest_findings(text, "x/Cargo.toml"))

    expect("inline path dependency with a version", findings(STALE_INLINE), 1)
    expect("path dependency without a version", findings(CLEAN_INLINE), 0)
    expect("registry dependency with a version", findings(REGISTRY_ONLY), 0)
    expect("dependency table with path and version", findings(STALE_TABLE), 1)
    expect("target-specific table", findings(STALE_TARGET), 1)
    expect("dev-dependencies", findings(STALE_DEV), 1)
    expect("workspace.dependencies", findings(STALE_WORKSPACE), 1)
    expect("workspace = true reference", findings(WORKSPACE_REF), 0)
    broken = manifest_findings(BROKEN, "x/Cargo.toml")
    expect("broken TOML is one finding", len(broken), 1)
    expect("broken TOML says so", bool(broken) and "not valid TOML" in broken[0], True)
    line = manifest_findings(STALE_INLINE, "crates/a/Cargo.toml")
    expect(
        "a finding names the file, the table, the crate and what to do",
        bool(line)
        and all(w in line[0] for w in ("crates/a/Cargo.toml", "[dependencies]", "kine", "remove the version key")),
        True,
    )
    expect("changelog with [Unreleased]", len(changelog_findings(CHANGELOG_OK)), 0)
    expect("changelog without [Unreleased]", len(changelog_findings(CHANGELOG_NO)), 1)
    expect("[Unreleased] must be a second-level heading", len(changelog_findings(CHANGELOG_DEEP)), 1)
    expect("missing changelog", len(changelog_findings(None)), 1)

    # The walk over a checkout: build output and .git are skipped, every
    # other Cargo.toml is read.
    with tempfile.TemporaryDirectory(prefix="release-check-") as tmp:
        root = Path(tmp)

        def put(rel, text):
            path = root / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")

        put("Cargo.toml", '[workspace]\nmembers = ["crates/*"]\n')
        put("crates/a/Cargo.toml", CLEAN_INLINE)
        put("crates/a/fuzz/Cargo.toml", CLEAN_INLINE)
        put("target/debug/build/x/Cargo.toml", STALE_INLINE)
        put(".git/x/Cargo.toml", STALE_INLINE)
        put("CHANGELOG.md", CHANGELOG_OK)
        expect(
            "manifests found, build output and .git skipped",
            [p.as_posix() for p in manifests(root)],
            ["Cargo.toml", "crates/a/Cargo.toml", "crates/a/fuzz/Cargo.toml"],
        )
        expect("clean checkout", no_tag_findings(root), (3, []))
        put("crates/b/Cargo.toml", STALE_DEV)
        count_b, found_b = no_tag_findings(root)
        expect("stale key in a second crate", (count_b, len(found_b)), (4, 1))
        put("CHANGELOG.md", CHANGELOG_NO)
        expect("stale key and no [Unreleased]", len(no_tag_findings(root)[1]), 2)

    for line in failures:
        print(f"release-check self-test: FAILED {line}")
    if failures:
        print(f"release-check self-test: {len(failures)} of {count} checks failed")
        return 1
    print(f"release-check self-test: ok - {count} checks passed")
    return 0


def main(argv):
    parser = argparse.ArgumentParser(
        prog="release-check.py",
        description="OpenStation's release checks (docs/RELEASING.md).",
    )
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--no-tag", action="store_true", help="the checks that hold on every push")
    mode.add_argument("--self-test", action="store_true", help="the checks against canned files")
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parent.parent,
        help="the checkout to check (default: the folder above scripts/)",
    )
    args = parser.parse_args(argv)
    if args.self_test:
        return self_test()
    return run_no_tag(args.root.resolve())


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
