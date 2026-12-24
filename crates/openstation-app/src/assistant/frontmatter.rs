//! A small, lenient reader of the YAML front matter at the top of a
//! Markdown file (`SKILL.md`; later the assistant's agent definitions).
//!
//! It reads the part of YAML such files use, and never more:
//! - the block starts with `---` on the first line and ends at the next line
//!   that is exactly `---`;
//! - `key: value` lines, split at the first `": "`, so an unquoted colon in
//!   a value stays in the value (the Agent Skills client guide's advice for
//!   values written that way);
//! - values in double or single quotes;
//! - block scalars `|` and `>`: the following lines indented more than the
//!   key;
//! - a key followed by `- item` lines (indented or at the key's own
//!   indentation) is a list, by indented `k: v` lines (one-word keys) a map
//!   of one level, by other indented lines a plain value folded into one
//!   line;
//! - `[a, b]` on one line is a list.
//!
//! Anything else on a line of its own (a plain value going on over several
//! lines) joins the value before it. What cannot be read at all is an error
//! that says where, so the caller can skip the file with a reason.

/// A front-matter value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FmValue {
    /// A scalar (quoted, plain or a block scalar).
    Text(String),
    /// A list (`- item` lines or `[a, b]`).
    List(Vec<String>),
    /// A map of one level (`k: v` lines indented under the key).
    Map(Vec<(String, String)>),
}

impl FmValue {
    /// The value as one line of text: a list joined by spaces, a map as
    /// `k: v` pairs joined by `, `.
    #[must_use]
    pub fn as_text(&self) -> String {
        match self {
            Self::Text(t) => t.clone(),
            Self::List(items) => items.join(" "),
            Self::Map(pairs) => pairs
                .iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect::<Vec<_>>()
                .join(", "),
        }
    }
}

/// A file split into its front matter and the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontMatter {
    /// The fields in the order written (a key written twice: the last).
    pub fields: Vec<(String, FmValue)>,
    /// The text after the closing `---`.
    pub body: String,
}

impl FrontMatter {
    /// The value of `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&FmValue> {
        self.fields.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
}

/// The leading spaces of a line (a tab counts as one).
fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// A plain scalar: trimmed, a trailing ` #comment` left out (YAML's rule:
/// `#` after a space starts a comment).
fn plain(text: &str) -> String {
    let t = text.trim();
    let cut = t
        .char_indices()
        .find(|&(i, c)| c == '#' && i > 0 && t[..i].ends_with([' ', '\t']))
        .map_or(t.len(), |(i, _)| i);
    t[..cut].trim_end().to_owned()
}

/// A quoted scalar, or `None` when `text` does not start with a quote. A
/// quote that never closes takes the rest of the line (lenient).
fn quoted(text: &str) -> Option<String> {
    let t = text.trim();
    if let Some(rest) = t.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return Some(out),
                '\\' => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('/') => out.push('/'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                },
                other => out.push(other),
            }
        }
        return Some(out);
    }
    let rest = t.strip_prefix('\'')?;
    let mut out = String::new();
    let mut chars = rest.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' {
            if chars.peek() == Some(&'\'') {
                chars.next();
                out.push('\'');
            } else {
                return Some(out);
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// A scalar written after a key or a `- `: quoted or plain.
fn scalar(text: &str) -> String {
    quoted(text).unwrap_or_else(|| plain(text))
}

/// `[a, "b c", d]` on one line.
fn flow_list(text: &str) -> Option<Vec<String>> {
    let inner = text.trim().strip_prefix('[')?.strip_suffix(']')?;
    Some(
        inner
            .split(',')
            .map(scalar)
            .filter(|s| !s.is_empty())
            .collect(),
    )
}

/// A trimmed line that is a list item (`- item`, or `-` alone).
fn is_item(t: &str) -> bool {
    t.starts_with("- ") || t == "-"
}

/// Trimmed lines under a key as a map of one level, when every one is
/// `k: v` (or `k:`) with a key of one word; `None` else (a sentence that
/// has a colon in it is no map).
fn map_lines(items: &[&str]) -> Option<Vec<(String, String)>> {
    items
        .iter()
        .map(|l| {
            let (k, v) = l
                .split_once(": ")
                .or_else(|| l.strip_suffix(':').map(|k| (k, "")))?;
            let k = k.trim();
            (!k.is_empty() && !k.contains(char::is_whitespace)).then(|| (k.to_owned(), scalar(v)))
        })
        .collect()
}

/// The lines of a block scalar (`|` keeps line breaks, `>` folds lines
/// into one, a blank line making a paragraph), its indentation taken away.
fn block(lines: &[&str], literal: bool) -> String {
    let base = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| indent(l))
        .min()
        .unwrap_or(0);
    // At most `base` leading spaces or tabs come off each line, never a
    // byte count: a line that looks blank may hold other white space (a
    // no-break space pasted from a web page) whose bytes a cut at `base`
    // would split.
    let stripped: Vec<&str> = lines
        .iter()
        .map(|l| {
            let n = l
                .bytes()
                .take(base)
                .take_while(|b| *b == b' ' || *b == b'\t')
                .count();
            &l[n..]
        })
        .collect();
    let text = if literal {
        stripped.join("\n")
    } else {
        let mut out = String::new();
        for l in stripped {
            if l.trim().is_empty() {
                out.push('\n');
            } else {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push(' ');
                }
                out.push_str(l.trim_end());
            }
        }
        out
    };
    text.trim_end().to_owned()
}

/// Split `text` into its front matter and its body.
///
/// # Errors
/// A sentence when there is no front matter (no `---` on the first line),
/// it never closes, or a line of it cannot be read.
pub fn split(text: &str) -> Result<FrontMatter, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    if lines.first().map(|l| l.trim_end()) != Some("---") {
        return Err(
            "it does not start with a front matter block (--- on its first line)".to_owned(),
        );
    }
    let close = lines
        .iter()
        .skip(1)
        .position(|l| l.trim_end() == "---")
        .map(|i| i + 1)
        .ok_or("its front matter block has no closing --- line")?;
    let head = &lines[1..close];
    let body = lines[close + 1..].join("\n");
    let mut fields: Vec<(String, FmValue)> = Vec::new();
    let mut i = 0;
    while i < head.len() {
        let line = head[i];
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            i += 1;
            continue;
        }
        if indent(line) > 0 {
            // A plain value going on over more lines joins the value before.
            match fields.last_mut() {
                Some((_, FmValue::Text(v))) => {
                    if !v.is_empty() {
                        v.push(' ');
                    }
                    v.push_str(&plain(t));
                    i += 1;
                    continue;
                }
                _ => {
                    return Err(format!(
                        "line {} of its front matter is indented under nothing",
                        i + 2
                    ));
                }
            }
        }
        let (key, rest) = if let Some((k, r)) = t.split_once(": ") {
            (k.trim(), r.trim())
        } else if let Some(k) = t.strip_suffix(':') {
            (k.trim(), "")
        } else {
            return Err(format!(
                "line {} of its front matter is not key: value",
                i + 2
            ));
        };
        if key.is_empty() {
            return Err(format!("line {} of its front matter has no key", i + 2));
        }
        // The lines indented under this key (blank lines inside them too),
        // and after a key with no value `- item` lines at the key's own
        // indentation too (YAML allows a list there).
        let mut end = i + 1;
        while end < head.len()
            && (head[end].trim().is_empty()
                || indent(head[end]) > 0
                || (rest.is_empty() && is_item(head[end].trim())))
        {
            end += 1;
        }
        let under: Vec<&str> = head[i + 1..end].to_vec();
        let value = if rest.starts_with('|') || rest.starts_with('>') {
            i = end;
            FmValue::Text(block(&under, rest.starts_with('|')))
        } else if rest.is_empty() {
            i = end;
            let items: Vec<&str> = under
                .iter()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .collect();
            if items.is_empty() {
                FmValue::Text(String::new())
            } else if items.iter().all(|l| is_item(l)) {
                FmValue::List(
                    items
                        .iter()
                        .map(|l| scalar(l.trim_start_matches('-')))
                        .filter(|s| !s.is_empty())
                        .collect(),
                )
            } else if let Some(pairs) = map_lines(&items) {
                FmValue::Map(pairs)
            } else {
                // A plain value that starts on the line after its key (a
                // sentence, maybe with a colon in it): its lines folded.
                FmValue::Text(
                    items
                        .iter()
                        .map(|l| plain(l))
                        .filter(|l| !l.is_empty())
                        .collect::<Vec<_>>()
                        .join(" "),
                )
            }
        } else if let Some(list) = flow_list(rest) {
            i += 1;
            FmValue::List(list)
        } else {
            i += 1;
            FmValue::Text(scalar(rest))
        };
        fields.retain(|(k, _)| k != key);
        fields.push((key.to_owned(), value));
    }
    Ok(FrontMatter { fields, body })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn values_of_every_kind_are_read() {
        let fm = split(
            "---\nname: a-skill\ndescription: Use when: the user asks # a comment\n\
             q1: \"say \\\"hi\\\"\"\nq2: 'it''s'\nlit: |\n  one\n  two\nfold: >\n  one\n  two\n\n  three\n\
             tools:\n  - Read\n  - \"Grep\"\nflow: [a, 'b c']\nmetadata:\n  author: me\n  version: \"1\"\n\
             long: first part\n  goes on\n---\n# Body\ntext\n",
        )
        .unwrap();
        let text = |k: &str| fm.get(k).unwrap().as_text();
        assert_eq!(text("name"), "a-skill");
        assert_eq!(text("description"), "Use when: the user asks");
        assert_eq!(text("q1"), "say \"hi\"");
        assert_eq!(text("q2"), "it's");
        assert_eq!(text("lit"), "one\ntwo");
        assert_eq!(text("fold"), "one two\nthree");
        assert_eq!(
            fm.get("tools"),
            Some(&FmValue::List(vec!["Read".into(), "Grep".into()]))
        );
        assert_eq!(
            fm.get("flow"),
            Some(&FmValue::List(vec!["a".into(), "b c".into()]))
        );
        assert_eq!(
            fm.get("metadata"),
            Some(&FmValue::Map(vec![
                ("author".into(), "me".into()),
                ("version".into(), "1".into())
            ]))
        );
        assert_eq!(text("long"), "first part goes on");
        assert_eq!(fm.body, "# Body\ntext");
    }

    #[test]
    fn what_cannot_be_read_says_where() {
        assert!(split("no front matter").unwrap_err().contains("first line"));
        assert!(split("---\nname: x\n").unwrap_err().contains("closing"));
        let e = split("---\nname: x\njust words\n---\n").unwrap_err();
        assert!(e.contains("line 3"), "{e}");
        // Windows line ends and a byte-order mark read the same.
        let fm = split("\u{feff}---\r\nname: x\r\n---\r\nbody\r\n").unwrap();
        assert_eq!(fm.get("name").unwrap().as_text(), "x");
        assert_eq!(fm.body, "body");
    }

    #[test]
    fn blank_lines_of_other_white_space_never_split_a_character() {
        // A no-break space or an ideographic space on a line that looks
        // blank inside a block scalar: its bytes must not be cut at the
        // block's indentation.
        for blank in [
            " \u{a0}",
            "\u{a0}",
            "\u{3000}",
            "  \u{3000}",
            " \u{2003}\u{a0}",
        ] {
            for (mark, want) in [("|", "first\n"), (">", "first\n")] {
                let text = format!(
                    "---\nname: x\ndescription: {mark}\n  first\n{blank}\n  second\n---\nbody\n"
                );
                let fm = split(&text).unwrap();
                let d = fm.get("description").unwrap().as_text();
                assert!(d.starts_with(want), "{mark} {blank:?}: {d:?}");
                assert!(d.ends_with("second"), "{mark} {blank:?}: {d:?}");
            }
        }
        // Under a deeper indentation, and as the block's only white line.
        let fm = split("---\nd: |\n    a\n \u{a0}\u{a0}\n    b\n---\n").unwrap();
        assert!(fm.get("d").unwrap().as_text().ends_with('b'));
    }

    #[test]
    fn lists_at_the_keys_indentation_and_values_on_the_next_line_are_read() {
        let fm = split(
            "---\nname: x\nallowed-tools:\n- Bash\n- Read\ndescription:\n  Use this when the user\n  asks: how far can it reach\nmetadata:\n  author: me\nsentence:\n  Reach: check every target\n---\nbody\n",
        )
        .unwrap();
        assert_eq!(
            fm.get("allowed-tools"),
            Some(&FmValue::List(vec!["Bash".into(), "Read".into()]))
        );
        assert_eq!(
            fm.get("description"),
            Some(&FmValue::Text(
                "Use this when the user asks: how far can it reach".into()
            ))
        );
        assert_eq!(
            fm.get("metadata"),
            Some(&FmValue::Map(vec![("author".into(), "me".into())]))
        );
        // One line of one-word key and value reads as a map, its text the
        // same.
        assert_eq!(
            fm.get("sentence").unwrap().as_text(),
            "Reach: check every target"
        );
        assert_eq!(fm.get("name").unwrap().as_text(), "x");
        assert_eq!(fm.body, "body");
        // A list item at column 0 under a key with a value is still no line
        // of its own.
        assert!(split("---\nname: x\n- y\n---\n").is_err());
    }
}
