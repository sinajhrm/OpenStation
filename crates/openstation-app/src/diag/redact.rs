//! What a line loses before the log keeps it, a crash report holds it or a
//! diagnostics bundle shows it, in this order:
//!
//! 1. every secret registered in this run (`ai_core::secrets::Redactor`:
//!    stored and environment keys, helper and sign-in tokens, the local
//!    API's key) becomes `••••`;
//! 2. the settings folder becomes `<config>`, the temporary folder
//!    `<temp>` and the home folder `~` (letter case ignored on Windows,
//!    either slash);
//! 3. every other path is cut to its last name: an absolute one (a drive,
//!    `\\server\share`, or a leading `/` with two names or more) to that
//!    name alone, one below a marker of step 2 to `~/…/name` (a single
//!    name below the marker stays), so only file base names are kept;
//! 4. `name=value` and `name: value`, where the name is one of the secret
//!    argument names (`api::SECRET_KEYS`, the one list), become
//!    `name=••••`;
//! 5. `Bearer <token>` becomes `Bearer ••••`.
//!
//! No provider's key prefix is assumed: what is not registered, named or
//! marked as a bearer token is left as it is.

use ai_core::secrets::Redactor;
use std::sync::OnceLock;

/// What a secret becomes.
pub const MASK: &str = Redactor::MASK;

/// The folders of step 2, as text (no trailing separator).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folders {
    /// The settings folder (`<config>`).
    pub config: Option<String>,
    /// The temporary folder (`<temp>`).
    pub temp: Option<String>,
    /// The home folder (`~`).
    pub home: Option<String>,
    /// Letter case is ignored (Windows).
    pub fold_case: bool,
}

/// The shortest folder replaced: a root (`C:\`, `/`) would turn every path
/// into a marker and say nothing.
const SHORTEST_FOLDER: usize = 4;

/// A folder as text without its trailing separators; `None` when too short
/// to be worth replacing.
fn folder_text(p: &std::path::Path) -> Option<String> {
    let text = p.to_string_lossy();
    let text = text.trim_end_matches(['/', '\\']);
    (text.chars().count() >= SHORTEST_FOLDER).then(|| text.to_owned())
}

impl Folders {
    /// This process's folders: the settings folder, the temporary folder
    /// and the home folder (`USERPROFILE` on Windows, `HOME` elsewhere).
    #[must_use]
    pub fn of_this_process() -> &'static Self {
        static FOLDERS: OnceLock<Folders> = OnceLock::new();
        FOLDERS.get_or_init(|| {
            let home_var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
            Self {
                config: crate::recent::default_store()
                    .as_deref()
                    .and_then(std::path::Path::parent)
                    .and_then(folder_text),
                temp: folder_text(&std::env::temp_dir()),
                home: std::env::var_os(home_var)
                    .filter(|v| !v.is_empty())
                    .and_then(|v| folder_text(std::path::Path::new(&v))),
                fold_case: cfg!(windows),
            }
        })
    }

    /// `text` with each folder replaced by its marker, the longest folder
    /// first (the settings and temporary folders usually lie in the home
    /// folder).
    #[must_use]
    pub fn apply(&self, text: &str) -> String {
        let mut pairs: Vec<(&str, &str)> = [
            (self.config.as_deref(), "<config>"),
            (self.temp.as_deref(), "<temp>"),
            (self.home.as_deref(), "~"),
        ]
        .into_iter()
        .filter_map(|(f, m)| f.map(|f| (f, m)))
        .collect();
        pairs.sort_by_key(|(f, _)| std::cmp::Reverse(f.chars().count()));
        let mut out = text.to_owned();
        for (folder, marker) in pairs {
            out = replace_folder(&out, folder, marker, self.fold_case);
        }
        out
    }
}

fn is_separator(c: char) -> bool {
    c == '/' || c == '\\'
}

/// Two characters of a path are the same: equal, both separators, or equal
/// but for letter case when `fold_case`.
fn same_char(a: char, b: char, fold_case: bool) -> bool {
    a == b
        || (is_separator(a) && is_separator(b))
        || (fold_case && a.to_lowercase().eq(b.to_lowercase()))
}

/// A character that would make the match part of a longer name
/// (`D:\Profiles\bob` inside `D:\Profiles\bobby`).
fn continues_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.')
}

/// `text` with every whole occurrence of `folder` replaced by `marker`.
fn replace_folder(text: &str, folder: &str, marker: &str, fold_case: bool) -> String {
    let hay: Vec<(usize, char)> = text.char_indices().collect();
    let needle: Vec<char> = folder.chars().collect();
    if needle.is_empty() || hay.len() < needle.len() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < hay.len() {
        let fits = hay.len() - i >= needle.len()
            && hay
                .iter()
                .skip(i)
                .zip(&needle)
                .all(|((_, a), b)| same_char(*a, *b, fold_case));
        let ends_well = fits
            && hay
                .get(i + needle.len())
                .is_none_or(|(_, c)| !continues_name(*c));
        if ends_well {
            out.push_str(marker);
            i += needle.len();
        } else if let Some((_, c)) = hay.get(i) {
            out.push(*c);
            i += 1;
        }
    }
    out
}

/// The markers step 2 writes, which a path of step 3 may start with.
const MARKERS: [&str; 3] = ["<config>", "<temp>", "~"];

/// A path may start after this character (or at the start of the text).
fn path_may_start_after(prev: Option<char>) -> bool {
    prev.is_none_or(|c| {
        c.is_whitespace() || matches!(c, '(' | '[' | '{' | '"' | '\'' | '=' | ',' | ';')
    })
}

/// A character that may start a file or folder name.
fn starts_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '$')
}

/// A character no path of a log line holds: a path ends there.
fn ends_path(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '|' | '<' | '>' | '*' | '?')
}

/// How a path of step 3 starts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Root {
    /// A marker of step 2 (`~`, `<config>`, `<temp>`), so many characters.
    Marker(usize),
    /// A drive (`C:\`) or a server share (`\\server`): two characters.
    Absolute,
    /// A leading separator alone (`/home/…`).
    Bare,
}

/// The path that starts at `chars[i]`, if one does: its root and the
/// separator it uses first.
fn path_root(chars: &[char], i: usize) -> Option<(Root, char)> {
    if !path_may_start_after(i.checked_sub(1).and_then(|p| chars.get(p)).copied()) {
        return None;
    }
    let at = |k: usize| chars.get(i + k).copied();
    for marker in MARKERS {
        let n = marker.chars().count();
        if marker.chars().enumerate().all(|(k, c)| at(k) == Some(c))
            && at(n).is_some_and(is_separator)
            && at(n + 1).is_some_and(starts_name)
        {
            return at(n).map(|sep| (Root::Marker(n), sep));
        }
    }
    let first = at(0)?;
    if first.is_ascii_alphabetic() && at(1) == Some(':') && at(2).is_some_and(is_separator) {
        return at(2).map(|sep| (Root::Absolute, sep));
    }
    if is_separator(first) && at(1) == Some(first) && at(2).is_some_and(starts_name) {
        return Some((Root::Absolute, first));
    }
    if is_separator(first) && at(1).is_some_and(starts_name) {
        return Some((Root::Bare, first));
    }
    None
}

/// Where the run of path characters from `from` ends.
fn word_end(chars: &[char], from: usize) -> usize {
    chars
        .iter()
        .skip(from)
        .position(|c| ends_path(*c))
        .map_or(chars.len(), |n| from + n)
}

/// Where the path that starts at `start` (its root `root_len` characters
/// long, its first separator `sep`) ends. A folder name may hold spaces:
/// the path goes on over a space when one of the next three words holds
/// `sep` and none of them starts another path.
fn path_end(chars: &[char], start: usize, root_len: usize, sep: char) -> usize {
    let mut end = word_end(chars, start + root_len);
    'more: while chars.get(end).is_some_and(|c| *c == ' ' || *c == '\t') {
        let mut k = end;
        for _ in 0..3 {
            while chars.get(k).is_some_and(|c| *c == ' ' || *c == '\t') {
                k += 1;
            }
            if k >= chars.len() || path_root(chars, k).is_some() {
                break 'more;
            }
            let e = word_end(chars, k);
            if e == k {
                break 'more;
            }
            if chars.get(k..e).is_some_and(|w| w.contains(&sep)) {
                end = e;
                continue 'more;
            }
            k = e;
        }
        break;
    }
    // A sentence's punctuation after a path is not part of it.
    while end > start + root_len
        && chars
            .get(end - 1)
            .is_some_and(|c| matches!(c, '.' | ',' | ';' | ':' | '!' | ')' | ']' | '}'))
    {
        end -= 1;
    }
    end
}

/// Step 3: every path cut to its last name (a marker of step 2 kept).
fn cut_paths(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let Some((root, sep)) = path_root(&chars, i) else {
            if let Some(c) = chars.get(i) {
                out.push(*c);
            }
            i += 1;
            continue;
        };
        let skip = match root {
            Root::Marker(n) => n,
            Root::Absolute => 2,
            Root::Bare => 0,
        };
        let end = path_end(&chars, i, skip, sep);
        let whole: String = chars.get(i..end).unwrap_or_default().iter().collect();
        let body: String = chars
            .get(i + skip..end)
            .unwrap_or_default()
            .iter()
            .collect();
        let names: Vec<&str> = body.split(is_separator).filter(|n| !n.is_empty()).collect();
        let shown = match (root, names.as_slice()) {
            (Root::Marker(n), [_, .., last]) => {
                let marker: String = chars.get(i..i + n).unwrap_or_default().iter().collect();
                format!("{marker}{sep}…{sep}{last}")
            }
            (Root::Absolute, [.., last]) | (Root::Bare, [_, .., last]) => (*last).to_owned(),
            _ => whole,
        };
        out.push_str(&shown);
        i = end.max(i + 1);
    }
    out
}

/// The secret argument names of step 4: `api::SECRET_KEYS`, the one list.
fn secret_names() -> &'static [&'static str] {
    &crate::api::SECRET_KEYS
}

/// `bytes[at..]` starts with `word`, ignoring ASCII letter case.
fn starts_with_word(bytes: &[u8], at: usize, word: &str) -> bool {
    bytes
        .get(at..at + word.len())
        .is_some_and(|b| b.eq_ignore_ascii_case(word.as_bytes()))
}

/// The byte before `at` does not continue a name (so `monkey=` is not
/// `key=`).
fn word_starts(bytes: &[u8], at: usize) -> bool {
    at == 0
        || bytes
            .get(at - 1)
            .is_none_or(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
}

/// Where the value after a separator ends (a byte index into `text`).
fn value_end(text: &str, start: usize, colon: bool) -> usize {
    let rest = text.get(start..).unwrap_or("");
    let stop = |c: char| {
        if colon {
            matches!(c, '\n' | '\r' | ',' | ';' | '}' | '"' | '\'')
        } else {
            c.is_whitespace() || matches!(c, '&' | ',' | ';' | ')' | '"' | '\'')
        }
    };
    rest.find(stop).map_or(text.len(), |n| start + n)
}

/// Step 4: the values of secret arguments masked.
fn mask_secret_args(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut at = 0;
    while at < bytes.len() {
        let name = secret_names()
            .iter()
            .filter(|n| word_starts(bytes, at) && starts_with_word(bytes, at, n))
            .max_by_key(|n| n.len());
        let Some(name) = name else {
            at += 1;
            continue;
        };
        // The name, an optional closing quote (a JSON member name),
        // spaces, then `=` or `:`.
        let mut j = at + name.len();
        if matches!(bytes.get(j), Some(b'"' | b'\'')) {
            j += 1;
        }
        while bytes.get(j) == Some(&b' ') {
            j += 1;
        }
        let colon = match bytes.get(j) {
            Some(b'=') => false,
            Some(b':') => true,
            _ => {
                at += 1;
                continue;
            }
        };
        j += 1;
        while bytes.get(j) == Some(&b' ') {
            j += 1;
        }
        let (start, end) = match bytes.get(j) {
            Some(q @ (b'"' | b'\'')) => {
                let q = char::from(*q);
                let inside = j + 1;
                let close = text
                    .get(inside..)
                    .and_then(|r| r.find(q))
                    .map_or(text.len(), |n| inside + n);
                (inside, close)
            }
            _ => (j, value_end(text, j, colon)),
        };
        let value = text.get(start..end).unwrap_or("").trim_end();
        if value.is_empty() || value == MASK {
            at = end.max(at + 1);
            continue;
        }
        let end = start + value.len();
        out.push_str(text.get(copied..start).unwrap_or(""));
        out.push_str(MASK);
        copied = end;
        at = end;
    }
    out.push_str(text.get(copied..).unwrap_or(""));
    out
}

/// Step 5: `Bearer <token>` masked.
fn mask_bearer(text: &str) -> String {
    const WORD: &str = "bearer";
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut at = 0;
    while at < bytes.len() {
        if !(word_starts(bytes, at) && starts_with_word(bytes, at, WORD)) {
            at += 1;
            continue;
        }
        let mut j = at + WORD.len();
        let spaces = j;
        while bytes.get(j).is_some_and(|b| *b == b' ' || *b == b'\t') {
            j += 1;
        }
        if j == spaces {
            at += 1;
            continue;
        }
        let rest = text.get(j..).unwrap_or("");
        let len = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ','))
            .unwrap_or(rest.len());
        let token = rest.get(..len).unwrap_or("");
        if token.is_empty() || token == MASK {
            at = j.max(at + 1);
            continue;
        }
        out.push_str(text.get(copied..j).unwrap_or(""));
        out.push_str(MASK);
        copied = j + len;
        at = copied;
    }
    out.push_str(text.get(copied..).unwrap_or(""));
    out
}

/// A line as the log keeps it and the bundle shows it (all five steps,
/// with this process's folders).
#[must_use]
pub fn line(text: &str) -> String {
    line_with(text, Folders::of_this_process())
}

/// [`line`] with the folders given (tests).
#[must_use]
pub fn line_with(text: &str, folders: &Folders) -> String {
    let scrubbed = Redactor::scrub(text);
    let local = folders.apply(&scrubbed);
    let short = cut_paths(&local);
    let named = mask_secret_args(&short);
    mask_bearer(&named)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn windows_folders() -> Folders {
        Folders {
            config: Some(r"D:\Profiles\someone\AppData\Roaming\OpenStation".to_owned()),
            temp: Some(r"D:\Profiles\someone\AppData\Local\Temp".to_owned()),
            home: Some(r"D:\Profiles\someone".to_owned()),
            fold_case: true,
        }
    }

    #[test]
    fn registered_secrets_are_scrubbed_first() {
        // A value under no secret name and in no folder: only the
        // Redactor knows it.
        let secret = "osk-diag-redact-7d6c5b4a3f2e-planted";
        let text = format!("provider said {secret} twice: {secret}.");
        assert_eq!(line_with(&text, &Folders::default()), text);
        Redactor::register(secret);
        let out = line_with(&text, &Folders::default());
        assert_eq!(out, "provider said •••• twice: ••••.");
        // First: a registered value that holds a folder's text is masked
        // whole, so no part of it survives as a marker.
        let in_folder = r"D:\Profiles\someone\osk-diag-folder-1a2b3c4d5e";
        Redactor::register(in_folder);
        assert_eq!(
            line_with(&format!("at {in_folder}"), &windows_folders()),
            "at ••••"
        );
        // And with this process's folders.
        assert!(!line(&text).contains(secret));
    }

    #[test]
    fn home_folder_becomes_tilde() {
        let f = windows_folders();
        // Either slash, any letter case on Windows.
        assert_eq!(
            f.apply(r"opened d:/profiles/SOMEONE/Documents/cell.ostation"),
            "opened ~/Documents/cell.ostation"
        );
        assert_eq!(f.apply(r"D:\Profiles\someone"), "~");
        // The settings and temporary folders have their own markers.
        assert_eq!(
            f.apply(r"D:\Profiles\someone\AppData\Roaming\OpenStation\logs\a.log"),
            r"<config>\logs\a.log"
        );
        assert_eq!(
            f.apply(r"wrote D:\Profiles\someone\AppData\Local\Temp\x\d.txt"),
            r"wrote <temp>\x\d.txt"
        );
        // Another user whose name starts the same is not this home.
        assert_eq!(
            f.apply(r"D:\Profiles\someoneelse\x"),
            r"D:\Profiles\someoneelse\x"
        );
        // Letter case counts where the system says so.
        let unix = Folders {
            home: Some("/srv/people/someone".to_owned()),
            ..Folders::default()
        };
        assert_eq!(
            unix.apply("/srv/people/someone/a and /srv/people/Someone/b"),
            "~/a and /srv/people/Someone/b"
        );
        // A root is never replaced.
        assert_eq!(folder_text(std::path::Path::new("C:\\")), None);
        assert_eq!(folder_text(std::path::Path::new("/")), None);
        // This process's home folder never survives a line.
        if let Some(home) = &Folders::of_this_process().home {
            let out = line(&format!("cannot read {home}/x.ostation"));
            assert!(!out.contains(home.as_str()), "{out}");
        }
    }

    #[test]
    fn paths_become_base_names() {
        let f = windows_folders();
        let cases = [
            // A drive outside every known folder, a server share, a
            // leading slash: the base name alone.
            (
                r"Cannot open Z:\Robots\Customer\cell.ostation: not found",
                "Cannot open cell.ostation: not found",
            ),
            (
                r"Cannot open \\fileserver\cells\cell.ostation",
                "Cannot open cell.ostation",
            ),
            ("read /srv/cells/customer/cell.tar.", "read cell.tar."),
            ("open path=D:/x/y/cell.sat now", "open path=cell.sat now"),
            // Folder names with spaces, a quoted path, two paths.
            (
                r"Z:\Program Files (x86)\Cust A\cell.ostation could not be read",
                "cell.ostation could not be read",
            ),
            (
                r#"saved "Z:\My Cells\a b.ostation""#,
                r#"saved "a b.ostation""#,
            ),
            (r"copied Z:\a\b.txt to Y:\c\d.txt", "copied b.txt to d.txt"),
            // Below a known folder: its marker, then the base name.
            (
                r"Cannot open D:\Profiles\someone\Documents\Customer\cell.ostation",
                r"Cannot open ~\…\cell.ostation",
            ),
            (
                r"D:\Profiles\someone\AppData\Roaming\OpenStation\logs\a.log",
                r"<config>\…\a.log",
            ),
            // One name below a marker says nothing more: it stays.
            (
                r"the log folder is <config>\logs",
                r"the log folder is <config>\logs",
            ),
            (r"at D:\Profiles\someone\x", r"at ~\x"),
        ];
        for (text, want) in cases {
            assert_eq!(line_with(text, &f), want, "{text}");
        }
        // What is not a path stays as it was.
        for text in [
            "Peak TCP speed 1200 mm/s and/or 1/2, v1000/z50",
            "https://example.invalid/v1/messages",
            "x86_64-pc-windows-msvc, 2026-12-21 09:05:07.042",
            "a / b and /x alone",
            "notes/today.txt is relative",
        ] {
            assert_eq!(line_with(text, &Folders::default()), text, "{text}");
        }
        // A second pass changes nothing.
        let once = line_with(r"Cannot open \\srv\a\b\cell.ostation", &f);
        assert_eq!(line_with(&once, &f), once);
    }

    #[test]
    fn secret_arguments_are_masked() {
        let none = Folders::default();
        let cases = [
            (
                "ai.key provider=x key=abc123def",
                "ai.key provider=x key=••••",
            ),
            ("KEY = abc123 rest", "KEY = •••• rest"),
            ("Authorization: Bearer xyz.abc", "Authorization: ••••"),
            ("x-api-key: k-123456, next", "x-api-key: ••••, next"),
            (r#"{"api_key":"sk-1","n":2}"#, r#"{"api_key":"••••","n":2}"#),
            ("url?token=t0k3n&x=1", "url?token=••••&x=1"),
            ("client_secret='s e c'", "client_secret='••••'"),
            ("password=", "password="),
            ("key=••••", "key=••••"),
        ];
        for (text, want) in cases {
            assert_eq!(line_with(text, &none), want, "{text}");
        }
        // Words that only look like a name stay.
        for text in [
            "the key of x is kept in memory",
            "token-helper failed",
            "keyboard=on monkey=1 secretary: Ann",
        ] {
            assert_eq!(line_with(text, &none), text, "{text}");
        }
        // The names come from the one list, with the two header names.
        for name in ["authorization", "x-api-key", "access_token", "key"] {
            assert!(crate::api::SECRET_KEYS.contains(&name), "{name}");
        }
    }

    #[test]
    fn bearer_tokens_are_masked() {
        let none = Folders::default();
        assert_eq!(
            line_with("sent Bearer abc.def-123 to it", &none),
            "sent Bearer •••• to it"
        );
        assert_eq!(line_with("bearer\tq1w2e3", &none), "bearer\t••••");
        // No token after the word: nothing to hide.
        assert_eq!(line_with("a bearer", &none), "a bearer");
        assert_eq!(line_with("bearers abc", &none), "bearers abc");
        // Every step at once, and a second pass changes nothing.
        let text = r"Bearer t1 key=k2 at D:\Profiles\someone\x";
        let once = line_with(text, &windows_folders());
        assert_eq!(once, r"Bearer •••• key=•••• at ~\x");
        assert_eq!(line_with(&once, &windows_folders()), once);
    }
}
