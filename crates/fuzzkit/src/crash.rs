//! Saving a failing input so it can be replayed and fixed.
//!
//! A crash is two files in the output folder: the input itself,
//! `crash-<signature>-<hash>.<ext>`, and a description next to it with the
//! same name and `.txt`. The signature (which invariant broke, the first line
//! of the panic) becomes a short file-name slug; the hash is FNV-1a 64 of the
//! input bytes, so the same failure on the same input always gets the same
//! name and saving it twice writes one pair of files. FNV-1a is a naming
//! hash here, nothing more: it is not a checksum anyone relies on for
//! integrity.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The longest slug [`slug`] makes.
pub const MAX_SLUG: usize = 48;

/// FNV-1a, 64 bits (offset basis `0xcbf29ce484222325`, prime
/// `0x100000001b3`, as published by Fowler, Noll and Vo).
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// A file-name-safe form of `signature`: ASCII letters and digits in lower
/// case, every other run of characters one `-`, no `-` at either end, at most
/// [`MAX_SLUG`] characters; `unknown` when nothing is left.
pub fn slug(signature: &str) -> String {
    let mut out = String::new();
    for c in signature.chars() {
        if out.len() >= MAX_SLUG {
            break;
        }
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        out.push_str("unknown");
    }
    out
}

/// The file name of a crash, without extension:
/// `crash-<slug of signature>-<FNV-1a 64 of input, 16 hex digits>`.
pub fn file_stem(signature: &str, input: &[u8]) -> String {
    format!("crash-{}-{:016x}", slug(signature), fnv1a64(input))
}

/// Save a RAPID crash: [`save_as`] with the extension `mod` (the name the
/// brief gives the RAPID fuzzer's files).
pub fn save(out: &Path, signature: &str, input: &[u8], info: &str) -> io::Result<PathBuf> {
    save_as(out, signature, input, info, "mod")
}

/// Write `input` to `<out>/<file_stem>.<extension>` and a description to
/// `<out>/<file_stem>.txt`, creating `out` if needed. Returns the input
/// file's path. The description holds the signature, the input's length and
/// hash, then `info` as given.
pub fn save_as(
    out: &Path,
    signature: &str,
    input: &[u8],
    info: &str,
    extension: &str,
) -> io::Result<PathBuf> {
    let with_context = |what: &str, path: &Path, e: io::Error| {
        io::Error::new(e.kind(), format!("cannot {what} {}: {e}", path.display()))
    };
    fs::create_dir_all(out).map_err(|e| with_context("create the crash folder", out, e))?;
    let stem = file_stem(signature, input);
    let extension = extension.trim_start_matches('.');
    let input_path = out.join(format!("{stem}.{extension}"));
    let info_path = out.join(format!("{stem}.txt"));

    let mut text = String::new();
    // Writing to a String cannot fail.
    let _ = writeln!(text, "signature: {signature}");
    let _ = writeln!(
        text,
        "input: {} bytes, fnv1a64 {:016x}",
        input.len(),
        fnv1a64(input)
    );
    let _ = writeln!(text, "file: {stem}.{extension}");
    text.push('\n');
    text.push_str(info);
    if !info.ends_with('\n') {
        text.push('\n');
    }

    fs::write(&input_path, input)
        .map_err(|e| with_context("write the crash input", &input_path, e))?;
    fs::write(&info_path, text)
        .map_err(|e| with_context("write the crash description", &info_path, e))?;
    Ok(input_path)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn fnv1a64_matches_the_published_values() {
        // Test values from the FNV reference code (FNV-1a 64-bit).
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn crash_file_name_is_stable() {
        let stem = file_stem("I3: internal parser failure on this file", b"MODULE m\n");
        assert_eq!(
            stem,
            format!(
                "crash-i3-internal-parser-failure-on-this-file-{:016x}",
                fnv1a64(b"MODULE m\n")
            )
        );
        // Same signature and input, same name; another input, another name.
        assert_eq!(
            stem,
            file_stem("I3: internal parser failure on this file", b"MODULE m\n")
        );
        assert_ne!(
            stem,
            file_stem("I3: internal parser failure on this file", b"MODULE n\n")
        );
        // Pinned, so a change to the slug or the hash shows up here.
        assert_eq!(file_stem("hang", b""), "crash-hang-cbf29ce484222325");
        assert_eq!(file_stem("", b"a"), "crash-unknown-af63dc4c8601ec8c");
    }

    #[test]
    fn slug_keeps_names_short_and_safe() {
        assert_eq!(
            slug("  I4: round-trip -- differs!  "),
            "i4-round-trip-differs"
        );
        assert_eq!(slug("::"), "unknown");
        assert_eq!(slug("Ünïcode ünd so"), "n-code-nd-so");
        let long = slug(&"abc ".repeat(40));
        assert!(long.len() <= MAX_SLUG, "{long}");
        assert!(!long.ends_with('-'));
        assert!(
            slug("a/b\\c:d*e?f\"g<h>i|j")
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
        );
    }

    #[test]
    fn save_writes_the_input_and_its_description() {
        let dir = std::env::temp_dir().join(format!("fuzzkit-crash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let input = b"MODULE m\n\xFF\n".to_vec();
        let path = save(
            &dir.join("nested"),
            "I1: lex spans",
            &input,
            "seed=1\nmutations: flip-bit",
        )
        .unwrap();
        assert_eq!(path.extension().and_then(|e| e.to_str()), Some("mod"));
        assert_eq!(fs::read(&path).unwrap(), input);
        let info = fs::read_to_string(path.with_extension("txt")).unwrap();
        assert!(info.starts_with("signature: I1: lex spans\n"), "{info}");
        assert!(
            info.contains(&format!(
                "input: 11 bytes, fnv1a64 {:016x}",
                fnv1a64(&input)
            )),
            "{info}"
        );
        assert!(info.ends_with("mutations: flip-bit\n"), "{info}");

        // Saving the same crash again writes the same two files, no more.
        let again = save(&dir.join("nested"), "I1: lex spans", &input, "seed=1").unwrap();
        assert_eq!(again, path);
        assert_eq!(fs::read_dir(dir.join("nested")).unwrap().count(), 2);

        // Other formats choose their extension.
        let step = save_as(&dir, "parse", b"ISO-10303-21;", "", ".step").unwrap();
        assert_eq!(step.extension().and_then(|e| e.to_str()), Some("step"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn save_reports_a_folder_it_cannot_create() {
        let dir = std::env::temp_dir().join(format!("fuzzkit-crash-file-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // A file where the folder should be.
        let blocker = dir.join("taken");
        fs::write(&blocker, b"x").unwrap();
        let err = save(&blocker, "sig", b"in", "").unwrap_err();
        assert!(
            err.to_string()
                .starts_with("cannot create the crash folder"),
            "{err}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
