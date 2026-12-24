//! An extension's declaration, read without running any of its code: the
//! inline script block of PEP 723 (its `dependencies`, `requires-python`
//! and OpenStation's `[tool.openstation]` table), or the same tables in a
//! folder extension's `pyproject.toml`.
//!
//! The block is found as the specification's reference expression finds it
//! (`(?m)^# /// (?P<type>[a-zA-Z0-9-]+)$\s(?P<content>(^#(| .*)$\s)+)^# ///$`,
//! packaging.python.org, "Inline script metadata"): a `# /// TYPE` line,
//! then comment lines that are `#` alone or start with `# `, up to the last
//! `# ///` line of that run. Two `script` blocks are an error; a block with
//! no closing line is ignored, as the specification says. A file's lines
//! may end in CR LF (Windows editors); the CR is not part of the line.
//!
//! Of TOML only a small part is read: in the top level, `[project]` (for
//! `pyproject.toml`) and `[tool.openstation]`, keys with a basic or literal
//! string, or an array of strings on one line or several, and `#`
//! comments. The lines of every other table (`[tool.uv]`, …) are skipped
//! without being read, so values OpenStation does not understand there
//! (dates, numbers, inline tables) do no harm.

use super::ExtError;
use std::path::{Path, PathBuf};

/// What an extension may do to the station.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Access {
    /// Read the station and the backup (the default).
    #[default]
    Read,
    /// Read and edit them.
    Edit,
}

impl Access {
    /// The word in the declaration.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Edit => "edit",
        }
    }
}

/// One extension as its files declare it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtSource {
    /// Its name in commands (`grid-tools` for `grid_tools.py`).
    pub name: String,
    /// The file (a single-file extension) or the folder.
    pub path: PathBuf,
    /// A folder with a `pyproject.toml`.
    pub folder: bool,
    /// The file the folder extension starts with (`entry`); the file itself
    /// for a single-file one.
    pub entry: PathBuf,
    /// The text of the inline `script` block (without the `# ` prefixes),
    /// when there is one.
    pub block: Option<String>,
    /// The libraries it needs.
    pub deps: Vec<String>,
    /// The Python versions it takes (`>=3.10`), when it says.
    pub requires_python: Option<String>,
    /// What it may do to the station.
    pub access: Access,
    /// Its title (its name when it gives none).
    pub title: String,
    /// Its version, when it gives one.
    pub version: String,
    /// One line about it.
    pub description: String,
    /// SHA-256 of its files (hex): it changes when any of them changes.
    pub hash: String,
}

/// The keys `[tool.openstation]` takes.
const TOOL_KEYS: [&str; 5] = ["access", "title", "version", "description", "entry"];

/// An inline metadata block: its type and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// The `TYPE` of `# /// TYPE`.
    pub kind: String,
    /// The lines between, each without its leading `# ` (or `#`).
    pub content: String,
}

/// `line` is a comment line of a block's body: `#` alone or `# …`.
fn body_line(line: &str) -> bool {
    line == "#" || line.starts_with("# ")
}

/// The type of a block's first line (`# /// script`), when it is one.
fn opening(line: &str) -> Option<&str> {
    let kind = line.strip_prefix("# /// ")?;
    (!kind.is_empty() && kind.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .then_some(kind)
}

/// Every closed inline metadata block of `text`, in order.
#[must_use]
pub fn blocks(text: &str) -> Vec<Block> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let Some(kind) = opening(lines[i]) else {
            i += 1;
            continue;
        };
        // The run of comment lines after the opening line; the block ends
        // at the last `# ///` of it, with at least one line between.
        let mut end = None;
        let mut j = i + 1;
        while j < lines.len() && body_line(lines[j]) {
            if lines[j] == "# ///" && j > i + 1 {
                end = Some(j);
            }
            j += 1;
        }
        match end {
            Some(e) => {
                let content = lines[i + 1..e]
                    .iter()
                    .map(|l| l.strip_prefix("# ").unwrap_or(&l[1..]))
                    .fold(String::new(), |mut acc, l| {
                        acc.push_str(l);
                        acc.push('\n');
                        acc
                    });
                out.push(Block {
                    kind: kind.to_owned(),
                    content,
                });
                i = e + 1;
            }
            // Not closed: ignored, and the search goes on after its first
            // line.
            None => i += 1,
        }
    }
    out
}

/// The text of the one `script` block of `text`, if any.
///
/// # Errors
/// More than one `script` block (the specification requires an error).
pub fn script_block(text: &str) -> Result<Option<String>, String> {
    let mut scripts = blocks(text).into_iter().filter(|b| b.kind == "script");
    let first = scripts.next();
    if scripts.next().is_some() {
        return Err("it has more than one `# /// script` block".to_owned());
    }
    Ok(first.map(|b| b.content))
}

/// A value OpenStation reads from its TOML subset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// A string.
    Text(String),
    /// An array of strings.
    List(Vec<String>),
    /// Anything else (a number, a date, an inline table): not read.
    Other,
}

/// One `key = value` of a table OpenStation reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its table (`""`: the top level; `tool.openstation`).
    pub table: String,
    /// Its key.
    pub key: String,
    /// Its value.
    pub value: Value,
    /// Its line, from 1.
    pub line: usize,
}

/// The keys and values of the tables `wanted` names (`""` is the top
/// level), in order.
///
/// # Errors
/// A line of a wanted table that is not `key = value`, or a list that is
/// not closed, with its line number (from 1).
pub fn read_tables(text: &str, wanted: &[&str]) -> Result<Vec<Entry>, String> {
    let mut out = Vec::new();
    let mut table = String::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let n = i + 1;
        let line = strip_comment(lines[i]).trim().to_owned();
        i += 1;
        if line.is_empty() {
            continue;
        }
        // A multi-line string (`"""…"""` or `'''…'''`): its lines belong to
        // the value, never keys or table headers, in every table. Not read
        // (`Value::Other`); not closed is an error only in a wanted table.
        if let Some((key, delim)) = multi_line_start(&line) {
            let raw = lines[n - 1];
            let after_open = raw
                .find(delim)
                .map_or("", |at| raw.get(at + delim.len()..).unwrap_or(""));
            let mut closed = after_open.contains(delim);
            while !closed {
                let Some(next) = lines.get(i) else {
                    break;
                };
                i += 1;
                closed = next.contains(delim);
            }
            if wanted.contains(&table.as_str()) {
                if !closed {
                    return Err(format!(
                        "line {n}: the multi-line string of {key} is not closed"
                    ));
                }
                out.push(Entry {
                    table: table.clone(),
                    key,
                    value: Value::Other,
                    line: n,
                });
            }
            continue;
        }
        if line.starts_with('[') {
            // `[[x]]` (an array of tables) is never a wanted table.
            table = if line.starts_with("[[") {
                "[[".to_owned()
            } else {
                line.trim_start_matches('[')
                    .trim_end_matches(']')
                    .split('.')
                    .map(|p| p.trim().trim_matches('"'))
                    .collect::<Vec<_>>()
                    .join(".")
            };
            continue;
        }
        if !wanted.contains(&table.as_str()) {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("line {n}: `{line}` is not `key = value`"));
        };
        let key = key.trim().trim_matches('"').to_owned();
        let mut value = value.trim().to_owned();
        // An array that goes on over the next lines.
        if value.starts_with('[') {
            while !array_closed(&value) {
                let Some(next) = lines.get(i) else {
                    return Err(format!("line {n}: the list of {key} is not closed"));
                };
                value.push(' ');
                value.push_str(strip_comment(next).trim());
                i += 1;
            }
        }
        out.push(Entry {
            table: table.clone(),
            key,
            value: parse_value(&value).unwrap_or(Value::Other),
            line: n,
        });
    }
    Ok(out)
}

/// `key = """…` or `key = '''…`: the key and the delimiter.
fn multi_line_start(line: &str) -> Option<(String, &'static str)> {
    if line.starts_with('[') {
        return None;
    }
    let (key, value) = line.split_once('=')?;
    let value = value.trim_start();
    let delim = ["\"\"\"", "'''"]
        .into_iter()
        .find(|d| value.starts_with(d))?;
    Some((key.trim().trim_matches('"').to_owned(), delim))
}

/// The line without a `#` comment outside strings.
fn strip_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        match quote {
            Some('"') if escaped => escaped = false,
            Some('"') if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' => return &line[..i],
            None => {}
        }
    }
    line
}

/// The `]` that closes an array, outside strings, is in `text`.
fn array_closed(text: &str) -> bool {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in text.chars() {
        match quote {
            Some('"') if escaped => escaped = false,
            Some('"') if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == ']' => return true,
            None => {}
        }
    }
    false
}

/// A string at the start of `s` and what follows it.
fn take_string(s: &str) -> Option<(String, &str)> {
    let mut chars = s.char_indices();
    let (_, q) = chars.next()?;
    if q != '"' && q != '\'' {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    while let Some((i, c)) = chars.next() {
        if q == '\'' {
            if c == '\'' {
                return Some((out, &s[i + 1..]));
            }
            out.push(c);
            continue;
        }
        if escaped {
            escaped = false;
            match c {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).map(|(_, h)| h).collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                _ => return None,
            }
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            return Some((out, &s[i + 1..]));
        } else {
            out.push(c);
        }
    }
    None
}

fn parse_value(v: &str) -> Option<Value> {
    if let Some(rest) = v.strip_prefix('[') {
        let mut items = Vec::new();
        let mut rest = rest.trim_start();
        loop {
            if let Some(after) = rest.strip_prefix(']') {
                return after.trim().is_empty().then_some(Value::List(items));
            }
            let (item, after) = take_string(rest)?;
            items.push(item);
            rest = after.trim_start();
            if let Some(after) = rest.strip_prefix(',') {
                rest = after.trim_start();
            } else if !rest.starts_with(']') {
                return None;
            }
        }
    }
    let (s, after) = take_string(v)?;
    after.trim().is_empty().then_some(Value::Text(s))
}

/// An extension's name from its file stem or folder name: `_` becomes `-`,
/// and the result must be lowercase letters in words joined by `-`, as
/// engine command names are.
///
/// # Errors
/// A sentence saying why the name cannot be a command name.
pub fn extension_name(stem: &str) -> Result<String, String> {
    let name = stem.replace('_', "-");
    let ok = !name.is_empty()
        && name
            .split('-')
            .all(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_lowercase()));
    if ok {
        Ok(name)
    } else {
        Err(format!(
            "{stem}: an extension's name is lowercase letters, words joined by - or _ \
             (no digits, capitals or other characters), like grid_tools"
        ))
    }
}

/// What the tables say, checked.
struct Declared {
    deps: Vec<String>,
    requires_python: Option<String>,
    access: Access,
    title: Option<String>,
    version: String,
    description: String,
    entry: Option<String>,
}

/// Read the declaration from `toml` (`main`: the table holding
/// `dependencies` and `requires-python`: `""` in a script block,
/// `project` in `pyproject.toml`).
fn declared(toml: &str, main: &str) -> Result<Declared, String> {
    let mut d = Declared {
        deps: Vec::new(),
        requires_python: None,
        access: Access::Read,
        title: None,
        version: String::new(),
        description: String::new(),
        entry: None,
    };
    for Entry {
        table,
        key,
        value,
        line,
    } in read_tables(toml, &[main, "tool.openstation"])?
    {
        if table == "tool.openstation" {
            if !TOOL_KEYS.contains(&key.as_str()) {
                return Err(format!(
                    "line {line}: [tool.openstation] has no key {key} (it takes {})",
                    TOOL_KEYS.join(", ")
                ));
            }
            let Value::Text(text) = value else {
                return Err(format!(
                    "line {line}: {key} in [tool.openstation] must be text in quotes"
                ));
            };
            match key.as_str() {
                "access" => {
                    d.access = match text.as_str() {
                        "read" => Access::Read,
                        "edit" => Access::Edit,
                        other => {
                            return Err(format!(
                                "access = \"{other}\": an extension's access is \"read\" or \"edit\""
                            ));
                        }
                    }
                }
                "title" => d.title = Some(text),
                "version" => d.version = text,
                "description" => d.description = text,
                _ => d.entry = Some(text),
            }
        } else {
            match (key.as_str(), value) {
                ("dependencies", Value::List(l)) => d.deps = l,
                ("dependencies", _) => {
                    return Err(format!(
                        "line {line}: dependencies must be a list of texts: dependencies = [\"numpy\"]"
                    ));
                }
                ("requires-python", Value::Text(t)) => d.requires_python = Some(t),
                ("requires-python", _) => {
                    return Err(format!(
                        "line {line}: requires-python must be text: requires-python = \">=3.10\""
                    ));
                }
                // Other keys of the table are not OpenStation's, whatever
                // their values.
                _ => {}
            }
        }
    }
    Ok(d)
}

/// SHA-256 (hex) of these files: their paths (relative, with `/`) and
/// contents, in the order given.
fn hash_files(root: &Path, files: &[PathBuf]) -> Result<String, ExtError> {
    let mut all = Vec::new();
    for f in files {
        let rel = f
            .strip_prefix(root)
            .unwrap_or(f)
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        all.extend_from_slice(rel.as_bytes());
        all.push(0);
        let bytes = std::fs::read(f).map_err(|e| ExtError::Io(format!("{}: {e}", f.display())))?;
        all.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        all.extend_from_slice(&bytes);
    }
    Ok(codec::hex::encode(&codec::hash::sha256(&all)))
}

/// Most files a folder extension may have (its `*.py` and its
/// `pyproject.toml`).
pub const MAX_FILES: usize = 500;

/// Read a single-file extension (`grid_tools.py`).
///
/// # Errors
/// [`ExtError::Source`] with the file and why it cannot be loaded.
pub fn read_file(path: &Path) -> Result<ExtSource, ExtError> {
    let bad = |why: String| ExtError::Source(format!("{}: {why}", path.display()));
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = extension_name(&stem).map_err(ExtError::Source)?;
    let text = std::fs::read_to_string(path).map_err(|e| bad(e.to_string()))?;
    let block = script_block(&text).map_err(&bad)?;
    let d = match &block {
        Some(b) => declared(b, "").map_err(&bad)?,
        None => declared("", "").map_err(&bad)?,
    };
    if d.entry.is_some() {
        return Err(bad(
            "entry is for folder extensions (pyproject.toml); a single file is its own entry"
                .to_owned(),
        ));
    }
    let hash = hash_files(path.parent().unwrap_or(path), &[path.to_path_buf()])?;
    Ok(ExtSource {
        title: d.title.unwrap_or_else(|| name.clone()),
        name,
        path: path.to_path_buf(),
        folder: false,
        entry: path.to_path_buf(),
        block,
        deps: d.deps,
        requires_python: d.requires_python,
        access: d.access,
        version: d.version,
        description: d.description,
        hash,
    })
}

/// Read a folder extension (a folder with `pyproject.toml`).
///
/// # Errors
/// [`ExtError::Source`] with the folder and why it cannot be loaded.
pub fn read_folder(dir: &Path) -> Result<ExtSource, ExtError> {
    let bad = |why: String| ExtError::Source(format!("{}: {why}", dir.display()));
    let stem = dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = extension_name(&stem).map_err(ExtError::Source)?;
    let project = dir.join("pyproject.toml");
    let toml = std::fs::read_to_string(&project).map_err(|e| bad(e.to_string()))?;
    let d = declared(&toml, "project").map_err(&bad)?;
    let entry_name = d.entry.clone().unwrap_or_else(|| "main.py".to_owned());
    let entry = dir.join(&entry_name);
    if entry_name.contains("..") || Path::new(&entry_name).is_absolute() || !entry.is_file() {
        return Err(bad(format!(
            "its entry {entry_name} is not a file inside the folder (entry = \"main.py\" in [tool.openstation])"
        )));
    }
    let mut files = vec![project];
    python_files(dir, &mut files, &bad)?;
    files.sort();
    let hash = hash_files(dir, &files)?;
    Ok(ExtSource {
        title: d.title.unwrap_or_else(|| name.clone()),
        name,
        path: dir.to_path_buf(),
        folder: true,
        entry,
        block: None,
        deps: d.deps,
        requires_python: d.requires_python,
        access: d.access,
        version: d.version,
        description: d.description,
        hash,
    })
}

/// Every `*.py` under `dir` (not in hidden folders, `__pycache__` or
/// `.venv`), at most [`MAX_FILES`] files in all.
fn python_files(
    dir: &Path,
    out: &mut Vec<PathBuf>,
    bad: &dyn Fn(String) -> ExtError,
) -> Result<(), ExtError> {
    let entries = std::fs::read_dir(dir).map_err(|e| bad(e.to_string()))?;
    for e in entries.flatten() {
        let p = e.path();
        let file = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if !file.starts_with('.') && file != "__pycache__" {
                python_files(&p, out, bad)?;
            }
        } else if p.extension().is_some_and(|x| x == "py") {
            out.push(p);
            if out.len() > MAX_FILES {
                return Err(bad(format!("it has more than {MAX_FILES} files")));
            }
        }
    }
    Ok(())
}

/// The extensions in `dir`: each `*.py` file and each folder with a
/// `pyproject.toml`, by name; one that cannot be loaded comes with why.
/// Hidden entries (`.drafts`, `.removed`) and `__pycache__` are skipped.
#[must_use]
pub fn scan(dir: &Path) -> Vec<Result<ExtSource, (PathBuf, String)>> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| !n.to_string_lossy().starts_with('.') && n != "__pycache__")
        })
        .collect();
    paths.sort();
    for p in paths {
        let read = if p.is_dir() {
            if !p.join("pyproject.toml").is_file() {
                continue;
            }
            read_folder(&p)
        } else if p.extension().is_some_and(|x| x == "py") {
            read_file(&p)
        } else {
            continue;
        };
        out.push(read.map_err(|e| (p, e.to_string())));
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-extsource-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn inline_block_reads_like_pep_723() {
        // The guide's example: the block, then code.
        let text = "# /// script\n\
                    # dependencies = [\n\
                    #   \"requests<3\",\n\
                    #   \"rich\",\n\
                    # ]\n\
                    # ///\n\
                    \n\
                    import requests\n";
        let b = script_block(text).unwrap().unwrap();
        assert_eq!(b, "dependencies = [\n  \"requests<3\",\n  \"rich\",\n]\n");
        let d = declared(&b, "").unwrap();
        assert_eq!(d.deps, ["requests<3", "rich"]);

        // `#` alone is an empty line of the block; CR LF line ends read the
        // same.
        let text = "# /// script\r\n# requires-python = \">=3.10\"\r\n#\r\n# dependencies = []\r\n# ///\r\n";
        let b = script_block(text).unwrap().unwrap();
        assert_eq!(b, "requires-python = \">=3.10\"\n\ndependencies = []\n");
        let d = declared(&b, "").unwrap();
        assert_eq!(d.requires_python.as_deref(), Some(">=3.10"));
        assert!(d.deps.is_empty());

        // The block ends at the last `# ///` of the run of comment lines (the
        // expression is greedy).
        let text = "# /// script\n# dependencies = []\n# ///\n# more = 1\n# ///\nx = 1\n";
        assert_eq!(
            script_block(text).unwrap().unwrap(),
            "dependencies = []\n///\nmore = 1\n"
        );

        // A line `#x` (no space) is not a line of the block: it ends the
        // run before any `# ///`, so the block is not closed and ignored.
        let text = "# /// script\n#x = 1\n# ///\n";
        assert_eq!(script_block(text).unwrap(), None);

        // Unclosed: ignored, not an error.
        assert_eq!(
            script_block("# /// script\n# dependencies = []\nimport os\n").unwrap(),
            None
        );
        // No line between the two: not a block.
        assert_eq!(script_block("# /// script\n# ///\n").unwrap(), None);
        // The type must be letters, digits and `-`; other types are not the
        // script block.
        assert_eq!(
            script_block("# /// scr ipt\n# a = 1\n# ///\n").unwrap(),
            None
        );
        let other = "# /// pyproject\n# a = 1\n# ///\n";
        assert_eq!(blocks(other)[0].kind, "pyproject");
        assert_eq!(script_block(other).unwrap(), None);
        // Indented: not a block.
        assert_eq!(
            script_block("  # /// script\n# a = 1\n# ///\n").unwrap(),
            None
        );

        // Two script blocks: an error, as the specification requires.
        let two = "# /// script\n# dependencies = []\n# ///\nx = 1\n# /// script\n# dependencies = []\n# ///\n";
        assert!(script_block(two).unwrap_err().contains("more than one"));
        // A script block and another type: fine.
        let mixed =
            "# /// script\n# dependencies = []\n# ///\nx = 1\n# /// other\n# a = 1\n# ///\n";
        assert!(script_block(mixed).unwrap().is_some());

        // A `[tool.uv]` table with values the subset does not read (a bare
        // date, a number, an inline table) is skipped.
        let text = "# /// script\n\
                    # dependencies = [\"numpy\"]  # a comment\n\
                    # [tool.uv]\n\
                    # exclude-newer = 2023-10-16T00:00:00Z\n\
                    # retries = 3\n\
                    # sources = { a = { path = \"x\" } }\n\
                    # [tool.openstation]\n\
                    # title = \"Hole patterns\"\n\
                    # ///\n";
        let d = declared(&script_block(text).unwrap().unwrap(), "").unwrap();
        assert_eq!(d.deps, ["numpy"]);
        assert_eq!(d.title.as_deref(), Some("Hole patterns"));
        // The same date in a table OpenStation reads is an error, with its
        // line.
        let e = declared("[tool.openstation]\ntitle = 2023-10-16\n", "")
            .err()
            .unwrap();
        assert!(e.starts_with("line 2: title"), "{e}");
    }

    #[test]
    fn openstation_table_and_access() {
        let read = |t: &str| declared(t, "");
        // Default: read access, no title.
        let d = read("dependencies = []\n").unwrap();
        assert_eq!(d.access, Access::Read);
        assert!(d.title.is_none());
        let d = read(
            "dependencies = []\n[tool.openstation]\naccess = \"edit\"\ntitle = 'Hole patterns'\n\
             version = \"1.0\"\ndescription = \"Grids # and circles\"\n",
        )
        .unwrap();
        assert_eq!(d.access, Access::Edit);
        assert_eq!(d.title.as_deref(), Some("Hole patterns"));
        assert_eq!(d.version, "1.0");
        assert_eq!(
            d.description, "Grids # and circles",
            "a # in a string stays"
        );
        // An unknown key: an error naming it and the keys taken.
        let e = read("[tool.openstation]\naccesss = \"edit\"\n")
            .err()
            .unwrap();
        assert!(e.contains("no key accesss"), "{e}");
        assert!(e.contains("access, title"), "{e}");
        // A wrong access word, a list where text belongs.
        assert!(
            read("[tool.openstation]\naccess = \"write\"\n")
                .err()
                .unwrap()
                .contains("\"read\" or \"edit\"")
        );
        assert!(read("[tool.openstation]\ntitle = [\"a\"]\n").is_err());
        assert!(
            read("dependencies = \"numpy\"\n")
                .err()
                .unwrap()
                .contains("must be a list")
        );
        // An unclosed list.
        assert!(
            read("dependencies = [\"a\",\n")
                .err()
                .unwrap()
                .contains("not closed")
        );
        // Escapes in basic strings; quoted keys.
        let d = read("[tool.openstation]\n\"title\" = \"a \\\"b\\\" \\u00e9\"\n").unwrap();
        assert_eq!(d.title.as_deref(), Some("a \"b\" \u{e9}"));
        // `[project]` holds the libraries in pyproject.toml.
        let d = declared(
            "[project]\nname = \"x\"\nauthors = [{ name = \"A\" }]\ndependencies = [\n  \"numpy>=2\", # why\n]\n\
             [tool.openstation]\nentry = \"main.py\"\n",
            "project",
        )
        .unwrap();
        assert_eq!(d.deps, ["numpy>=2"]);
        assert_eq!(d.entry.as_deref(), Some("main.py"));
        // Multi-line strings (valid TOML) in a table OpenStation reads and
        // in one it skips: their lines are neither keys nor tables.
        let d = declared(
            "[project]\nname = \"x\"\ndescription = \"\"\"\nTwo lines\n[tool.openstation]\n\"\"\"\n\
             readme = '''one ''' \ndependencies = [\"numpy\"]\n[tool.other]\nnote = '''\nentry = 3\n'''\n\
             [tool.openstation]\nentry = \"main.py\"\n",
            "project",
        )
        .unwrap();
        assert_eq!(d.deps, ["numpy"]);
        assert_eq!(d.entry.as_deref(), Some("main.py"));
        let entries = read_tables(
            "[project]\ndescription = \"\"\"\na\nb\n\"\"\"\nname = \"x\"\n",
            &["project"],
        )
        .unwrap();
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert_eq!(entries[0].key, "description");
        assert_eq!(entries[0].value, Value::Other);
        assert_eq!((entries[1].key.as_str(), entries[1].line), ("name", 6));
        // Not closed in a table OpenStation reads: an error with its line.
        let e = read_tables("[project]\ndescription = '''\na\n", &["project"]).unwrap_err();
        assert!(e.starts_with("line 2:") && e.contains("not closed"), "{e}");

        // Read from files: a single file and a folder.
        let dir = scratch("files");
        let f = dir.join("hole_patterns.py");
        std::fs::write(
            &f,
            "# /// script\n# dependencies = []\n# [tool.openstation]\n# access = \"edit\"\n# ///\nprint(1)\n",
        )
        .unwrap();
        let s = read_file(&f).unwrap();
        assert_eq!(s.name, "hole-patterns");
        assert_eq!(s.title, "hole-patterns");
        assert_eq!(s.access, Access::Edit);
        assert_eq!(s.hash.len(), 64);
        // The hash follows the content.
        std::fs::write(&f, "print(2)\n").unwrap();
        let again = read_file(&f).unwrap();
        assert_ne!(again.hash, s.hash);
        assert_eq!(again.access, Access::Read, "no block: read");
        // `entry` in a single file is refused.
        std::fs::write(
            &f,
            "# /// script\n# [tool.openstation]\n# entry = \"x.py\"\n# ///\n",
        )
        .unwrap();
        assert!(
            read_file(&f)
                .unwrap_err()
                .to_string()
                .contains("entry is for folder")
        );
        std::fs::write(&f, "print(3)\n").unwrap();
        // A folder: its entry must exist.
        let folder = dir.join("grid_tools");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("pyproject.toml"),
            "[project]\ndependencies = []\n[tool.openstation]\nentry = \"run.py\"\n",
        )
        .unwrap();
        assert!(
            read_folder(&folder)
                .unwrap_err()
                .to_string()
                .contains("run.py")
        );
        std::fs::write(folder.join("run.py"), "x = 1\n").unwrap();
        let g = read_folder(&folder).unwrap();
        assert!(g.folder);
        assert_eq!(g.name, "grid-tools");
        assert_eq!(g.entry, folder.join("run.py"));
        // The scan: both, by name; a bad name listed with why; hidden
        // folders skipped.
        std::fs::write(dir.join("Bad2.py"), "x = 1\n").unwrap();
        std::fs::create_dir_all(dir.join(".drafts")).unwrap();
        std::fs::write(dir.join(".drafts").join("draft.py"), "x = 1\n").unwrap();
        let found = scan(&dir);
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(
            found[0]
                .as_ref()
                .is_err_and(|(p, why)| p.ends_with("Bad2.py") && why.contains("lowercase"))
        );
        assert_eq!(found[1].as_ref().unwrap().name, "grid-tools");
        assert_eq!(found[2].as_ref().unwrap().name, "hole-patterns");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extension_names_follow_engine_rules() {
        assert_eq!(extension_name("grid_tools").unwrap(), "grid-tools");
        assert_eq!(extension_name("holes").unwrap(), "holes");
        assert_eq!(extension_name("a-b_c").unwrap(), "a-b-c");
        for bad in [
            "",
            "Grid",
            "grid2",
            "grid tools",
            "_grid",
            "grid_",
            "grid__x",
            "grid.x",
            "\u{e9}",
        ] {
            let e = extension_name(bad).unwrap_err();
            assert!(e.contains("lowercase letters"), "{bad}: {e}");
        }
        // Every name accepted is a valid engine command segment: what the
        // engine's own rule allows (lowercase letters, `.` and `-`).
        for good in ["grid-tools", "holes", "a-b-c"] {
            let full = format!("x.{good}.make");
            assert!(
                full.chars()
                    .all(|c| c.is_ascii_lowercase() || c == '.' || c == '-')
            );
        }
    }
}
