//! Long tool results, cut before they go to the model (M8 stage 2, the
//! milestone's "tool results capped, with a handle for the rest").
//!
//! A tool result whose text is longer than [`RESULT_CAP`] characters goes
//! to the model cut, ending with a note that names a handle (`r1`, `r2` …)
//! and where to read on. The whole text is kept with the chat
//! ([`ResultStore`], saved under `"stash"`, at most [`STASH_MAX_BYTES`]
//! per chat, the oldest dropped first), and the model reads the rest with
//! the assistant's own tool [`READ_MORE`], answered here without the engine;
//! `ai.result` writes a kept result to a file. Chats begun before the tool
//! existed do not declare it, and their results go whole as before.
//!
//! Secrets and the redaction's marks: a result is scrubbed of every secret
//! registered in this run ([`ai_core::secrets::Redactor`]) as one whole text
//! before it is cut and before it is kept, so a cut can never split a key
//! into two pieces that no scrub would recognise; a kept result is scrubbed
//! once more before each piece is read from it (a key registered since).
//! A cut never falls inside a run of the mask's characters (so a mask is
//! always whole, never half of one), and never between the log's name marks
//! ([`crate::diag::NAME_MARKS`]) of a short name. Where it can, a cut ends a
//! line (else at a space) in the last [`BOUNDARY_WINDOW`] characters.
//! Rules and choices: docs/decisions.md, package M8-2a6.

use ai_core::chat::ToolSpec;
use ai_core::secrets::Redactor;
use mcp::{Value, json};
use std::collections::BTreeMap;

/// The assistant's tool that reads on in a cut result.
pub const READ_MORE: &str = "read_more";

/// Most characters of a tool result's text that go to the model at once
/// (brief m8-s2, section 5). `read_more` reads at most as many.
pub const RESULT_CAP: usize = 16_000;

/// Most bytes of cut results one chat keeps (brief m8-s2: "at most 2 MB in
/// total (oldest dropped)").
// ASSUMPTION: "MB" read as 1 000 000 bytes, as the picture limits read it
// (docs/decisions.md, package M8-2a9); the smaller reading.
pub const STASH_MAX_BYTES: usize = 2_000_000;

/// How far back (characters) a cut looks for the end of a line or a space.
// ASSUMPTION: an OpenStation choice: long enough for a line of a command's
// answer, short enough to keep nearly the whole cap.
pub const BOUNDARY_WINDOW: usize = 200;

/// How far back (characters) a cut looks for a name mark it would split.
// ASSUMPTION: an OpenStation choice; a name between the marks is a routine,
// a task's label or a provider's short error text.
const NAME_WINDOW: usize = 200;

/// The cut results of one chat, by handle (`r1`, `r2` …), the oldest
/// first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultStore {
    /// The number of the next handle, from 1 (a handle is never given
    /// twice).
    next: u32,
    /// The kept texts, already scrubbed.
    items: BTreeMap<u32, String>,
}

impl Default for ResultStore {
    fn default() -> Self {
        Self {
            next: 1,
            items: BTreeMap::new(),
        }
    }
}

/// The number of a handle as the model or the user writes it: `r7`, `R7`.
fn handle_number(handle: &str) -> Option<u32> {
    let h = handle.trim();
    let digits = h.strip_prefix('r').or_else(|| h.strip_prefix('R'))?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

impl ResultStore {
    /// Nothing kept, and no handle given yet.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.next <= 1
    }

    /// How many results are kept.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// The bytes kept, all results together.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.items.values().map(String::len).sum()
    }

    /// The handles kept, the oldest first.
    #[must_use]
    pub fn handles(&self) -> Vec<String> {
        self.items.keys().map(|n| format!("r{n}")).collect()
    }

    /// A kept result by its handle, scrubbed again of every secret
    /// registered since it was kept (the kept text then stays scrubbed).
    pub fn get(&mut self, handle: &str) -> Option<&str> {
        let n = handle_number(handle)?;
        let text = self.items.get_mut(&n)?;
        if let std::borrow::Cow::Owned(clean) = Redactor::scrub(text) {
            *text = clean;
        }
        Some(text.as_str())
    }

    /// Why `handle` is not here, in a sentence: never given, or dropped.
    #[must_use]
    pub fn missing(&self, handle: &str) -> String {
        match handle_number(handle) {
            Some(n) if n >= 1 && n < self.next => format!(
                "{} is no longer kept: a chat keeps its long results up to {} MB, the oldest \
                 dropped first; run the tool again for its whole answer",
                handle.trim(),
                STASH_MAX_BYTES / 1_000_000
            ),
            Some(_) => format!("there is no result {} in this chat", handle.trim()),
            None => format!(
                "{} is not a handle: a cut result names one, such as r1",
                handle.trim()
            ),
        }
    }

    /// Keep `text` (already scrubbed): its handle and the text as kept (cut
    /// to [`STASH_MAX_BYTES`] when it alone is longer). The oldest results
    /// are dropped until all fit.
    fn put(&mut self, text: &str) -> (String, &str) {
        let kept = if text.len() > STASH_MAX_BYTES {
            let mut hard = STASH_MAX_BYTES;
            while !text.is_char_boundary(hard) {
                hard -= 1;
            }
            &text[..settle_end(text, 0, hard)]
        } else {
            text
        };
        let n = self.next;
        self.next = self.next.saturating_add(1);
        let mut total = self.bytes() + kept.len();
        while total > STASH_MAX_BYTES {
            let Some((_, oldest)) = self.items.pop_first() else {
                break;
            };
            total -= oldest.len();
        }
        let slot = self.items.entry(n).or_default();
        kept.clone_into(slot);
        (format!("r{n}"), slot.as_str())
    }

    /// As saved with the chat: `{"next": 3, "items": {"r1": "…"}}`.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let items: mcp::Map<String, Value> = self
            .items
            .iter()
            .map(|(n, t)| (format!("r{n}"), json!(t)))
            .collect();
        json!({"next": self.next, "items": items})
    }

    /// A store saved with [`ResultStore::to_json`]; none (a chat saved
    /// before results were cut) or damaged entries give what can be read.
    #[must_use]
    pub fn from_json(v: Option<&Value>) -> Self {
        let Some(v) = v else {
            return Self::default();
        };
        let items: BTreeMap<u32, String> = v
            .get("items")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, t)| Some((handle_number(k)?, t.as_str()?.to_owned())))
                    .collect()
            })
            .unwrap_or_default();
        // A handle is never given twice, whatever the file says.
        let after_last = items.keys().next_back().map_or(0, |n| n.saturating_add(1));
        let next = v
            .get("next")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(1)
            .max(after_last)
            .max(1);
        Self { next, items }
    }
}

/// The `read_more` tool as a chat declares it.
#[must_use]
pub fn read_more_spec() -> ToolSpec {
    ToolSpec {
        name: READ_MORE.to_owned(),
        description: format!(
            "Read on in a tool result that was cut because it was long. A cut result ends with \
             a note naming its handle (r1, r2 ...) and where to go on; call this with them. Each \
             call gives at most {RESULT_CAP} characters."
        ),
        schema: json!({
            "type": "object",
            "properties": {
                "handle": {"type": "string", "description": "the handle the cut result named, such as r1"},
                "from": {"type": "integer", "minimum": 0, "description": "the character to start at, as the note said"},
                "length": {"type": "integer", "minimum": 1, "maximum": RESULT_CAP, "description": "most characters to read (default and most: the cap)"}
            },
            "required": ["handle", "from"],
            "additionalProperties": false
        }),
        deferred: false,
    }
}

/// The character the mask is made of: a cut never falls inside a run of it.
fn mask_char() -> char {
    Redactor::MASK.chars().next().unwrap_or('\u{2022}')
}

/// The byte where a piece of `text` that starts at `start` ends, given its
/// longest end `hard` (a character boundary after `start`): at a line end
/// (else a space) in the last [`BOUNDARY_WINDOW`] characters when there is
/// one, never between the name marks of a short name, never inside a run of
/// the mask's characters. Never `start` itself (a piece is never empty)
/// unless `hard` is.
fn settle_end(text: &str, start: usize, hard: usize) -> usize {
    if hard >= text.len() || hard <= start {
        return hard.min(text.len());
    }
    let window_start = |chars: usize| {
        text[start..hard]
            .char_indices()
            .rev()
            .nth(chars.saturating_sub(1))
            .map_or(start, |(i, _)| start + i)
    };
    let mut end = hard;
    // A line end, else a space.
    let from = window_start(BOUNDARY_WINDOW);
    let seg = &text[from..hard];
    if let Some(i) = seg.rfind('\n') {
        end = from + i + 1;
    } else if let Some((i, c)) = seg.char_indices().rev().find(|(_, c)| c.is_whitespace()) {
        end = from + i + c.len_utf8();
    }
    // Not inside a short name between the marks.
    let (open, close) = crate::diag::NAME_MARKS;
    let from = window_start(NAME_WINDOW).min(end);
    if let Some(o) = text[from..end].rfind(open) {
        let at = from + o;
        if !text[at..end].contains(close) && at > start {
            end = at;
        }
    }
    // Not inside a mask.
    let m = mask_char();
    while end > start && text[..end].ends_with(m) && text[end..].starts_with(m) {
        end -= m.len_utf8();
    }
    if end <= start { hard } else { end }
}

/// The byte where a piece of at most `max_chars` characters starting at the
/// byte `start` of `text` ends ([`settle_end`] decides the exact place).
#[must_use]
pub fn cut_end(text: &str, start: usize, max_chars: usize) -> usize {
    match text[start..].char_indices().nth(max_chars) {
        Some((i, _)) => settle_end(text, start, start + i),
        None => text.len(),
    }
}

/// The text of a tool result, its text parts joined by line ends (as the
/// transcript joins them).
fn result_text(r: &mcp::ToolResult) -> String {
    r.content
        .iter()
        .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|c| c.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The note after a piece that stops before the end.
fn read_on_note(more: usize, handle: &str, from: usize) -> String {
    format!(
        "... cut: {more} more characters. Call {READ_MORE} with handle={handle} and from={from} to \
         read on."
    )
}

/// `text`, one line end, then `note` (always exactly one line end, so the
/// piece before the note is the text as kept).
fn with_note(text: &str, note: &str) -> String {
    format!("{text}\n{note}")
}

/// A tool result as it goes to the model: unchanged when its text is at most
/// [`RESULT_CAP`] characters; else its text scrubbed of every registered
/// secret, kept whole in `store`, and cut, with a note naming the handle and
/// where to read on. A text that fits once scrubbed (a key is longer than
/// its mask) goes whole and scrubbed, with no handle and no note. Its other
/// parts (pictures, found tools) stay as they are, the text where its first
/// text part was; the structured copy, which never goes to the model, is
/// left out.
#[must_use]
pub fn cap_result(r: mcp::ToolResult, store: &mut ResultStore) -> mcp::ToolResult {
    let text = result_text(&r);
    // Bytes are at least characters: most results end here without counting.
    if text.len() <= RESULT_CAP || text.chars().count() <= RESULT_CAP {
        return r;
    }
    let clean = Redactor::scrub(&text).into_owned();
    let cut = if clean.len() <= RESULT_CAP || clean.chars().count() <= RESULT_CAP {
        clean
    } else {
        let (handle, kept) = store.put(&clean);
        let end = cut_end(kept, 0, RESULT_CAP);
        let head = &kept[..end];
        let from = head.chars().count();
        let more = kept[end..].chars().count();
        let mut note = read_on_note(more, &handle, from);
        if kept.len() < clean.len() {
            note.push_str(&format!(
                " Only its first {} characters are kept.",
                kept.chars().count()
            ));
        }
        with_note(head, &note)
    };
    let mut content = Vec::with_capacity(r.content.len());
    let mut placed = false;
    for c in r.content {
        if c.get("type").and_then(Value::as_str) == Some("text") {
            if !placed {
                content.push(json!({"type": "text", "text": cut}));
                placed = true;
            }
        } else {
            content.push(c);
        }
    }
    mcp::ToolResult {
        content,
        structured: None,
        is_error: r.is_error,
    }
}

/// The answer to a `read_more` call: the piece of the kept result from the
/// character `from`, at most `length` (and [`RESULT_CAP`]) characters,
/// with a note where to go on, or that it is the end.
#[must_use]
pub fn read_more(store: &mut ResultStore, input: &Value) -> mcp::ToolResult {
    let Some(handle) = input
        .get("handle")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|h| !h.is_empty())
    else {
        return mcp::ToolResult::error(
            "read_more needs handle: the one the cut result named, such as r1",
        );
    };
    // Some models write numbers as text ("16000").
    let number = |k: &str| match input.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_f64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
            .filter(|n| n.is_finite() && *n >= 0.0)
            .map(|n| Some(n.floor() as usize))
            .ok_or_else(|| format!("read_more: {k} is a whole number of characters, 0 or more")),
    };
    let (from, length) = match (number("from"), number("length")) {
        (Ok(f), Ok(l)) => (f.unwrap_or(0), l.unwrap_or(RESULT_CAP).clamp(1, RESULT_CAP)),
        (Err(e), _) | (_, Err(e)) => return mcp::ToolResult::error(e),
    };
    let missing = store.missing(handle);
    let Some(text) = store.get(handle) else {
        return mcp::ToolResult::error(missing);
    };
    let total = text.chars().count();
    let Some((start, _)) = text.char_indices().nth(from) else {
        return mcp::ToolResult::error(format!(
            "from={from} is past the end of {handle}, which has {total} characters"
        ));
    };
    let end = cut_end(text, start, length);
    let piece = &text[start..end];
    let next = from + piece.chars().count();
    let note = if end < text.len() {
        read_on_note(total - next, handle, next)
    } else {
        format!("(the end of {handle}: {total} characters in all)")
    };
    mcp::ToolResult::text(with_note(piece, &note))
}

/// Write the kept result `handle` to `path` (`ai.result`): the sentence
/// that says so.
///
/// # Errors
/// No such result in the chat, or the file cannot be written.
pub fn write(
    store: &mut ResultStore,
    chat: &str,
    handle: &str,
    path: &str,
) -> Result<String, String> {
    let missing = store.missing(handle);
    let Some(text) = store.get(handle) else {
        let kept = store.handles();
        return Err(if kept.is_empty() {
            format!("{missing} (the chat {chat} keeps no cut result)")
        } else {
            format!("{missing} (the chat {chat} keeps {})", kept.join(", "))
        });
    };
    std::fs::write(path, text).map_err(|e| format!("{path}: {e}"))?;
    Ok(format!(
        "result {} of chat {chat} written to {path} ({} characters)",
        handle.trim(),
        text.chars().count()
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    /// A result's text: `n` lines of 79 characters (80 with the line end).
    fn lines(n: usize) -> String {
        (0..n)
            .map(|i| format!("{i:05} {}", "x".repeat(73)))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A piece as sent and its note (after exactly one line end).
    fn split_note(text: &str) -> (&str, &str) {
        let at = text
            .rfind("\n... cut: ")
            .or_else(|| text.rfind("\n(the end of "))
            .unwrap_or_else(|| panic!("no note in {text:?}"));
        (&text[..at], &text[at + 1..])
    }

    fn text_of(r: &mcp::ToolResult) -> String {
        result_text(r)
    }

    #[test]
    fn long_result_is_cut_with_a_handle() {
        let mut store = ResultStore::default();
        // At the cap: unchanged, nothing kept.
        let at_cap = "y".repeat(RESULT_CAP);
        let r = cap_result(mcp::ToolResult::text(at_cap.clone()), &mut store);
        assert_eq!(text_of(&r), at_cap);
        assert!(store.is_empty());
        // Characters of more than one byte, as many as the cap: unchanged.
        let wide = "é".repeat(RESULT_CAP);
        assert_eq!(
            text_of(&cap_result(mcp::ToolResult::text(wide.clone()), &mut store)),
            wide
        );
        assert!(store.is_empty());
        // Over it: cut at a line end, the note names the handle and where
        // to go on, the whole text kept.
        let long = lines(500);
        assert_eq!(long.chars().count(), 39_999);
        let r = cap_result(
            mcp::ToolResult::text(long.clone()).with_structured(json!({"rows": [long.clone()]})),
            &mut store,
        );
        let sent = text_of(&r);
        let (piece, note) = split_note(&sent);
        assert_eq!(piece.chars().count(), RESULT_CAP, "200 whole lines");
        assert!(piece.ends_with('\n') && long[piece.len()..].starts_with("00200 "));
        assert_eq!(
            note,
            "... cut: 23999 more characters. Call read_more with handle=r1 and from=16000 to read \
             on."
        );
        assert_eq!(r.structured, None, "the structured copy is left out");
        assert!(!r.is_error);
        assert_eq!(store.handles(), ["r1"]);
        assert_eq!(store.get("r1"), Some(long.as_str()));
        // A cut that falls mid-line goes back to the line's start (here 40
        // characters back, within the window).
        let ragged = format!("{}{}", "q".repeat(40), lines(400));
        let r = cap_result(mcp::ToolResult::text(ragged), &mut store);
        let sent = text_of(&r);
        let (piece, _) = split_note(&sent);
        assert_eq!(piece.chars().count(), RESULT_CAP - 40);
        assert!(piece.ends_with('\n'));
        // A failed result is cut the same way and stays failed; a picture
        // after the text stays after it.
        let mut failed = mcp::ToolResult::error(long.clone());
        failed
            .content
            .push(json!({"type": "image", "mimeType": "image/png", "data": "AAAA"}));
        let r = cap_result(failed, &mut store);
        assert!(r.is_error);
        assert_eq!(r.content.len(), 2);
        assert_eq!(r.content[1]["type"], "image");
        assert!(text_of(&r).contains("handle=r3 "), "{}", text_of(&r));
    }

    #[test]
    fn read_more_returns_the_next_part() {
        let mut store = ResultStore::default();
        let long = lines(500);
        let first = text_of(&cap_result(mcp::ToolResult::text(long.clone()), &mut store));
        let (piece, _) = split_note(&first);
        let mut whole = piece.to_owned();
        let mut from = piece.chars().count();
        // The text joined again from the pieces, the model following the
        // notes, is the whole text; no piece is longer than the cap.
        let mut reads = 0;
        loop {
            reads += 1;
            assert!(reads < 10, "read_more never ends");
            let r = read_more(&mut store, &json!({"handle": "r1", "from": from}));
            assert!(!r.is_error, "{}", text_of(&r));
            let text = text_of(&r);
            let (piece, note) = split_note(&text);
            assert!(piece.chars().count() <= RESULT_CAP);
            whole.push_str(piece);
            from += piece.chars().count();
            if note.starts_with("(the end of r1") {
                assert_eq!(note, "(the end of r1: 39999 characters in all)");
                break;
            }
            assert!(
                note.ends_with(&format!("from={from} to read on.")),
                "{note}"
            );
        }
        assert_eq!(whole, long);
        assert_eq!(reads, 2);
        // A length of its own (no line end or space in it: exactly that
        // many); a handle and a number written another way.
        let r = read_more(
            &mut store,
            &json!({"handle": " R1 ", "from": "6", "length": 10}),
        );
        assert_eq!(split_note(&text_of(&r)).0, &long[6..16]);
        // What the model can get wrong, each in a sentence.
        for (input, words) in [
            (json!({"from": 0}), "needs handle"),
            (json!({"handle": "r9", "from": 0}), "there is no result r9"),
            (json!({"handle": "seven", "from": 0}), "is not a handle"),
            (json!({"handle": "r1", "from": -1}), "whole number"),
            (
                json!({"handle": "r1", "from": 1_000_000}),
                "past the end of r1",
            ),
        ] {
            let r = read_more(&mut store, &input);
            assert!(r.is_error, "{input}");
            assert!(text_of(&r).contains(words), "{input}: {}", text_of(&r));
        }
    }

    #[test]
    fn a_cut_never_splits_a_mask_a_name_or_a_key() {
        let m = Redactor::MASK;
        // The mask's rule below holds the whole mask because the mask is one
        // character repeated.
        let c = mask_char();
        assert!(m.chars().all(|x| x == c), "{m}");
        // A mask across the cap's end (no space or line end near it): the
        // cut comes before it, and it goes whole into the next piece.
        let text = format!("{}{m}{}", "a".repeat(RESULT_CAP - 2), "b".repeat(100));
        let end = cut_end(&text, 0, RESULT_CAP);
        assert_eq!(end, RESULT_CAP - 2, "before the mask");
        assert!(text[end..].starts_with(m));
        // Two masks side by side: never between or inside them.
        let text = format!("{}{m}{m}{}", "a".repeat(RESULT_CAP - 5), "b".repeat(50));
        assert_eq!(cut_end(&text, 0, RESULT_CAP), RESULT_CAP - 5);
        // A short name between the marks across the end: the cut comes
        // before its open mark (not at the space inside the name).
        let (open, close) = crate::diag::NAME_MARKS;
        let text = format!(
            "{} {open}Path_10 near Table{close} {}",
            "a".repeat(RESULT_CAP - 10),
            "b".repeat(100)
        );
        let end = cut_end(&text, 0, RESULT_CAP);
        assert_eq!(end, RESULT_CAP - 9);
        assert!(text[end..].starts_with(open));
        // A registered secret across the cap's end is masked before the cut:
        // neither what is sent nor what is kept holds a part of it.
        let secret = "sk-test-CUTCUTCUTCUTCUTCUT-0123456789";
        Redactor::register(secret);
        let text = format!("{}{secret}{}", "a".repeat(RESULT_CAP - 10), "b".repeat(200));
        let mut store = ResultStore::default();
        let sent = text_of(&cap_result(mcp::ToolResult::text(text), &mut store));
        let kept = store.get("r1").unwrap().to_owned();
        for part in [&secret[..10], &secret[10..20], &secret[20..]] {
            assert!(!sent.contains(part), "{part} in what was sent");
            assert!(!kept.contains(part), "{part} kept");
        }
        assert!(sent.contains(m) && kept.contains(m));
        // Over the cap only with a key in it: scrubbed, it fits, and goes
        // whole and scrubbed, with no handle and no note to read on.
        let key = "sk-test-FITSFITSFITSFITSFITSFITS-0123456789";
        assert!(key.len() > m.len() + 10);
        Redactor::register(key);
        let text = format!("{}{key}{}", "a".repeat(RESULT_CAP - 20), "b".repeat(10));
        assert!(text.chars().count() > RESULT_CAP);
        let mut store = ResultStore::default();
        let r = cap_result(
            mcp::ToolResult::text(text.clone()).with_structured(json!({"rows": [text]})),
            &mut store,
        );
        let sent = text_of(&r);
        let want = format!("{}{m}{}", "a".repeat(RESULT_CAP - 20), "b".repeat(10));
        assert!(
            sent == want,
            "{} characters sent: {:?}",
            sent.chars().count(),
            sent.chars().rev().take(120).collect::<String>()
        );
        assert!(!sent.contains("FITS") && !sent.contains("read_more"));
        assert!(store.is_empty(), "nothing kept");
        assert_eq!(r.structured, None);
        // A key registered after the result was kept is scrubbed before a
        // piece of it is read, and before it is written to a file.
        let later = "sk-test-LATERLATERLATER-9876543210";
        let text = format!("{}{later}{}", "a".repeat(RESULT_CAP + 10), "b".repeat(10));
        let mut store = ResultStore::default();
        let _ = cap_result(mcp::ToolResult::text(text), &mut store);
        Redactor::register(later);
        let r = read_more(&mut store, &json!({"handle": "r1", "from": RESULT_CAP}));
        assert!(!text_of(&r).contains("LATER"), "{}", text_of(&r));
        assert!(text_of(&r).contains(m));
        assert!(!store.get("r1").unwrap().contains("LATER"));
    }

    #[test]
    fn the_store_drops_the_oldest_past_its_size() {
        let mut store = ResultStore::default();
        let big = "z".repeat(STASH_MAX_BYTES / 2 + 10);
        let (a, _) = store.put(&big);
        let (b, _) = store.put(&big);
        assert_eq!((a.as_str(), b.as_str()), ("r1", "r2"));
        // Two such halves do not fit: the oldest is gone, and says so.
        assert_eq!(store.handles(), ["r2"]);
        assert!(store.get("r1").is_none());
        assert!(store.missing("r1").contains("no longer kept"));
        assert!(store.bytes() <= STASH_MAX_BYTES);
        // One result larger than the whole store: its first part is kept,
        // and the note says so.
        let huge = lines(30_000);
        assert!(huge.len() > STASH_MAX_BYTES);
        let r = cap_result(mcp::ToolResult::text(huge.clone()), &mut store);
        let kept = store.get("r3").unwrap().to_owned();
        assert!(kept.len() <= STASH_MAX_BYTES && huge.starts_with(&kept));
        assert!(
            kept.len() > STASH_MAX_BYTES - 100,
            "a line end near the end"
        );
        assert!(text_of(&r).ends_with(&format!(
            "Only its first {} characters are kept.",
            kept.chars().count()
        )));
        assert_eq!(store.handles(), ["r3"]);
    }

    #[test]
    fn the_store_round_trips_and_never_gives_a_handle_twice() {
        let mut store = ResultStore::default();
        store.put("one");
        store.put("two");
        let back = ResultStore::from_json(Some(&store.to_json()));
        assert_eq!(back, store);
        assert_eq!(store.to_json()["items"]["r2"], "two");
        // A file that lost its counter still gives new handles after the
        // last one kept; damaged entries are left out.
        let v = json!({"items": {"r4": "four", "x": "bad", "r5": 5}});
        let mut odd = ResultStore::from_json(Some(&v));
        assert_eq!(odd.handles(), ["r4"]);
        assert_eq!(odd.put("new").0, "r5");
        assert_eq!(ResultStore::from_json(None), ResultStore::default());
    }

    #[test]
    fn a_kept_result_is_written_to_a_file() {
        let dir = std::env::temp_dir().join(format!(
            "openstation-results-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("r1.txt");
        let path = path.to_string_lossy().into_owned();
        let mut store = ResultStore::default();
        let long = lines(300);
        let _ = cap_result(mcp::ToolResult::text(long.clone()), &mut store);
        let said = write(&mut store, "chat-1", "r1", &path).unwrap();
        assert!(
            said.starts_with("result r1 of chat chat-1 written to "),
            "{said}"
        );
        assert!(said.ends_with("(23999 characters)"), "{said}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), long);
        let e = write(&mut store, "chat-1", "r2", &path).unwrap_err();
        assert_eq!(
            e,
            "there is no result r2 in this chat (the chat chat-1 keeps r1)"
        );
        let e = write(&mut ResultStore::default(), "chat-2", "r1", &path).unwrap_err();
        assert!(e.ends_with("(the chat chat-2 keeps no cut result)"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
