//! Files for the cargo-fuzz workspaces (`crates/<crate>/fuzz/`, run only in
//! nightly CI): libFuzzer dictionaries and seed folders written from the
//! token lists and seeds a crate's own malformed-input harness keeps, and the
//! check that the committed files still match them; also the readers a
//! crate's test uses to tie its fuzz workspace to the nightly workflow's
//! `targets:` row and to the root `Cargo.lock`'s versions.
//!
//! A crate's test writes the files when blessing and otherwise compares
//! them, so the harness stays the one place that knows the format's seeds and
//! tokens. libFuzzer's dictionary format (<https://llvm.org/docs/LibFuzzer.html>,
//! "Dictionaries"): one quoted entry per line, lines starting with `#` are
//! comments, `\\` is a backslash, `\"` a quote and `\xAB` the byte 0xAB.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::Path;

/// One dictionary entry: `token` quoted, with a backslash, a quote and every
/// byte outside printable ASCII escaped.
pub fn dictionary_entry(token: &[u8]) -> String {
    let mut out = String::from("\"");
    for &b in token {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            0x20..=0x7E => out.push(char::from(b)),
            // Writing to a String cannot fail.
            _ => {
                let _ = write!(out, "\\x{b:02X}");
            }
        }
    }
    out.push('"');
    out
}

/// A whole dictionary: each line of `header` as a `# ` comment, then one
/// entry per token in the order given, each token once.
pub fn dictionary(header: &str, tokens: &[&str]) -> String {
    let mut out = String::new();
    for line in header.lines() {
        out.push_str("# ");
        out.push_str(line);
        out.push('\n');
    }
    let mut seen = BTreeSet::new();
    for token in tokens {
        if seen.insert(*token) {
            out.push_str(&dictionary_entry(token.as_bytes()));
            out.push('\n');
        }
    }
    out
}

/// What differs between the folder `dir` and the `files` (name, content) it
/// should hold, one sentence per problem; empty when they match. A file
/// missing, a file whose bytes differ (with the first differing byte) and a
/// file or folder that is not among `files` are each a problem.
pub fn compare_files(dir: &Path, files: &[(String, Vec<u8>)]) -> Vec<String> {
    let mut problems = Vec::new();
    let present: BTreeSet<String> = match fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect(),
        Err(e) => {
            problems.push(format!("{}: cannot read the folder: {e}", dir.display()));
            return problems;
        }
    };
    let wanted: BTreeSet<String> = files.iter().map(|(name, _)| name.clone()).collect();
    for (name, content) in files {
        let path = dir.join(name);
        if !present.contains(name) {
            problems.push(format!("{}: missing", path.display()));
            continue;
        }
        match fs::read(&path) {
            Ok(actual) if actual == *content => {}
            Ok(actual) => problems.push(format!(
                "{}: differs from the generated file ({} bytes on disk, {} generated, first \
                 difference at byte {})",
                path.display(),
                actual.len(),
                content.len(),
                first_difference(&actual, content)
            )),
            Err(e) => problems.push(format!("{}: cannot read: {e}", path.display())),
        }
    }
    for name in present.difference(&wanted) {
        problems.push(format!(
            "{}: not generated any more",
            dir.join(name).display()
        ));
    }
    problems
}

/// Make the folder `dir` hold exactly `files`: create it if needed, write
/// every file, and remove the files that are not among them. A subfolder in
/// `dir` is an error (nothing is removed recursively).
pub fn write_files(dir: &Path, files: &[(String, Vec<u8>)]) -> io::Result<()> {
    let with_context = |what: &str, path: &Path, e: io::Error| {
        io::Error::new(e.kind(), format!("cannot {what} {}: {e}", path.display()))
    };
    fs::create_dir_all(dir).map_err(|e| with_context("create the folder", dir, e))?;
    let wanted: BTreeSet<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
    for entry in fs::read_dir(dir).map_err(|e| with_context("read the folder", dir, e))? {
        let entry = entry.map_err(|e| with_context("read the folder", dir, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if wanted.contains(name.as_str()) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            return Err(io::Error::other(format!(
                "{} is a folder; remove it by hand",
                path.display()
            )));
        }
        fs::remove_file(&path).map_err(|e| with_context("remove", &path, e))?;
    }
    for (name, content) in files {
        let path = dir.join(name);
        fs::write(&path, content).map_err(|e| with_context("write", &path, e))?;
    }
    Ok(())
}

/// The `targets:` lists of the rows of a workflow file whose `crate:` is
/// `crate_name` and that have one (the cargo-fuzz job's rows; the stable-fuzz
/// rows of the same crate have an `example:` instead), each split at
/// whitespace. A row is the lines from `- crate: <name>` to the next line
/// starting with `- `; comment lines inside it are skipped.
pub fn workflow_targets(workflow: &str, crate_name: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut in_row = false;
    for line in workflow.lines().map(str::trim) {
        if let Some(item) = line.strip_prefix("- ") {
            in_row = item
                .strip_prefix("crate:")
                .is_some_and(|name| name.trim().trim_matches(['"', '\'']) == crate_name);
        } else if in_row && let Some(list) = line.strip_prefix("targets:") {
            rows.push(list.split_whitespace().map(str::to_owned).collect());
        }
    }
    rows
}

/// The `(name, version)` of every `[[package]]` of a `Cargo.lock` whose
/// `source` is a registry, in file order.
pub fn lock_registry_packages(lock: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    // name, version, whether the source is a registry
    let mut current: Option<(String, String, bool)> = None;
    let mut flush = |current: &mut Option<(String, String, bool)>| {
        if let Some((name, version, true)) = current.take() {
            out.push((name, version));
        }
    };
    for line in lock.lines().map(str::trim) {
        if line.starts_with('[') {
            flush(&mut current);
            if line == "[[package]]" {
                current = Some((String::new(), String::new(), false));
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        if let Some(entry) = current.as_mut() {
            match key.trim() {
                "name" => entry.0 = value.to_owned(),
                "version" => entry.1 = value.to_owned(),
                "source" => entry.2 = value.starts_with("registry+"),
                _ => {}
            }
        }
    }
    flush(&mut current);
    out
}

/// The registry packages of the lock file `fuzz_lock` that the lock file
/// `root_lock` also has by name but in none of the same versions, as
/// `"name version (root: v1, v2)"`; empty when every crate the two share is
/// locked at a version the root ships. Crates only the fuzz lock has (the
/// fuzzer's own) are not reported.
pub fn versions_differing_from_root(fuzz_lock: &str, root_lock: &str) -> Vec<String> {
    let root = lock_registry_packages(root_lock);
    lock_registry_packages(fuzz_lock)
        .into_iter()
        .filter_map(|(name, version)| {
            let root_versions: Vec<&str> = root
                .iter()
                .filter(|(n, _)| *n == name)
                .map(|(_, v)| v.as_str())
                .collect();
            (!root_versions.is_empty() && !root_versions.contains(&version.as_str()))
                .then(|| format!("{name} {version} (root: {})", root_versions.join(", ")))
        })
        .collect()
}

/// The index of the first byte where `a` and `b` differ (the shorter length
/// when one is a prefix of the other).
fn first_difference(a: &[u8], b: &[u8]) -> usize {
    a.iter()
        .zip(b)
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use std::path::PathBuf;

    /// Read one dictionary line back to its bytes by the rules in the module
    /// documentation; written apart from [`dictionary_entry`] so it checks it.
    fn read_entry(line: &str) -> Option<Vec<u8>> {
        let inner = line.strip_prefix('"')?.strip_suffix('"')?;
        let bytes = inner.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while let Some(&b) = bytes.get(i) {
            match b {
                b'\\' => match bytes.get(i + 1)? {
                    b'\\' => {
                        out.push(b'\\');
                        i += 2;
                    }
                    b'"' => {
                        out.push(b'"');
                        i += 2;
                    }
                    b'x' => {
                        let hex = inner.get(i + 2..i + 4)?;
                        out.push(u8::from_str_radix(hex, 16).ok()?);
                        i += 4;
                    }
                    _ => return None,
                },
                // An unescaped quote would end the entry early.
                b'"' => return None,
                other => {
                    out.push(other);
                    i += 1;
                }
            }
        }
        Some(out)
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fuzzkit-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn dictionary_entries_read_back_to_their_bytes() {
        for token in [
            &b"CARTESIAN_POINT"[..],
            b"\"asset\"",
            b"\\\r\n",
            b"ustar\x0000",
            b"\0",
            b"\xFF\x7F~ ",
            b"",
        ] {
            let line = dictionary_entry(token);
            assert_eq!(read_entry(&line).as_deref(), Some(token), "{line}");
            assert!(line.is_ascii(), "{line}");
        }
        assert_eq!(dictionary_entry(b"a\"b"), r#""a\"b""#);
        assert_eq!(dictionary_entry(b"\r\n"), r#""\x0D\x0A""#);
    }

    #[test]
    fn dictionary_has_the_header_and_each_token_once() {
        let text = dictionary("first line\nsecond line", &["v ", "f ", "v ", "#"]);
        assert_eq!(
            text, "# first line\n# second line\n\"v \"\n\"f \"\n\"#\"\n",
            "{text}"
        );
    }

    #[test]
    fn compare_names_every_kind_of_difference() {
        let dir = scratch("compare");
        let files = vec![
            ("same.bin".to_owned(), b"abc".to_vec()),
            ("changed.bin".to_owned(), b"abcdef".to_vec()),
            ("missing.bin".to_owned(), b"x".to_vec()),
        ];
        write_files(&dir, &files).unwrap();
        assert_eq!(compare_files(&dir, &files), Vec::<String>::new());

        fs::write(dir.join("changed.bin"), b"abXdef").unwrap();
        fs::remove_file(dir.join("missing.bin")).unwrap();
        fs::write(dir.join("stale.bin"), b"old").unwrap();
        let problems = compare_files(&dir, &files);
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(
            problems
                .iter()
                .any(|p| p.contains("changed.bin") && p.contains("first difference at byte 2")),
            "{problems:?}"
        );
        assert!(
            problems
                .iter()
                .any(|p| p.contains("missing.bin") && p.ends_with("missing")),
            "{problems:?}"
        );
        assert!(
            problems
                .iter()
                .any(|p| p.contains("stale.bin") && p.contains("not generated any more")),
            "{problems:?}"
        );

        // Writing again makes the folder exactly the files.
        write_files(&dir, &files).unwrap();
        assert_eq!(compare_files(&dir, &files), Vec::<String>::new());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn compare_and_write_report_what_they_cannot_do() {
        let dir = scratch("refuse");
        let problems = compare_files(&dir, &[]);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].contains("cannot read the folder"),
            "{problems:?}"
        );

        fs::create_dir_all(dir.join("sub")).unwrap();
        let err = write_files(&dir, &[("a".to_owned(), b"1".to_vec())]).unwrap_err();
        assert!(err.to_string().contains("is a folder"), "{err}");
        // Nothing below the folder was removed.
        assert!(dir.join("sub").is_dir());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn workflow_targets_reads_only_the_crates_target_rows() {
        let workflow = "jobs:\n  stable-fuzz:\n    strategy:\n      matrix:\n        include:\n\
                        \x20         - crate: pkg\n            example: pkg_fuzz\n\
                        \x20           os: ubuntu-latest\n  fuzz:\n      matrix:\n        include:\n\
                        \x20         - crate: other\n            targets: x y\n\
                        \x20         - crate: pkg\n            # a comment\n\
                        \x20           targets:  a  b c\n            seeds: s\n\
                        \x20         - crate: 'pkg-two'\n            targets: z\n\
                        \x20   steps:\n      - name: Build\n        targets: not-a-row\n";
        assert_eq!(
            workflow_targets(workflow, "pkg"),
            vec![vec!["a".to_owned(), "b".to_owned(), "c".to_owned()]]
        );
        assert_eq!(
            workflow_targets(workflow, "pkg-two"),
            vec![vec!["z".to_owned()]]
        );
        assert!(workflow_targets(workflow, "none").is_empty());
    }

    #[test]
    fn lock_versions_are_compared_by_crate() {
        let root = "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
                    [[package]]\nname = \"glam\"\nversion = \"0.34.3\"\n\
                    source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n\
                    [[package]]\nname = \"syn\"\nversion = \"2.0.1\"\n\
                    source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\
                    dependencies = [\n \"x\",\n]\n\n\
                    [[package]]\nname = \"syn\"\nversion = \"3.0.1\"\n\
                    source = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
        assert_eq!(
            lock_registry_packages(root),
            [
                ("glam".to_owned(), "0.34.3".to_owned()),
                ("syn".to_owned(), "2.0.1".to_owned()),
                ("syn".to_owned(), "3.0.1".to_owned()),
            ]
        );
        let fuzz = "[[package]]\nname = \"glam\"\nversion = \"0.34.4\"\n\
                    source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n\
                    [[package]]\nname = \"syn\"\nversion = \"3.0.1\"\n\
                    source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n\
                    [[package]]\nname = \"libfuzzer-sys\"\nversion = \"0.4.13\"\n\
                    source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n\
                    [[package]]\nname = \"app\"\nversion = \"9.9.9\"\n";
        assert_eq!(
            versions_differing_from_root(fuzz, root),
            ["glam 0.34.4 (root: 0.34.3)"]
        );
        assert!(versions_differing_from_root(root, root).is_empty());
    }

    #[test]
    fn first_difference_points_at_the_byte() {
        assert_eq!(first_difference(b"abc", b"abc"), 3);
        assert_eq!(first_difference(b"abc", b"abd"), 2);
        assert_eq!(first_difference(b"ab", b"abc"), 2);
        assert_eq!(first_difference(b"", b"a"), 0);
    }
}
