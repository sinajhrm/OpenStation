//! The format-free part of the malformed-input oracle: an error message a
//! user reads is a short sentence, never a debug print or a raw dump of the
//! input.
//!
//! What a message must say besides (which format, which line, entry or byte)
//! is format knowledge and stays in each crate's own test. The rule here is
//! the one REL-a3d wrote for the station-model importers after the nightly
//! fuzz job found a damaged STL facet header printed token by token
//! (docs/decisions.md, packages REL-a3d and REL-a3b).

/// The longest error message that still reads as a sentence; a longer one
/// is a dump of the input or of a list.
pub const MESSAGE_MAX: usize = 300;

/// Pieces of text only an escaped debug print puts in a message: Rust's
/// escape of a character code and of a NUL byte, and the brackets and
/// separators of a printed list of strings.
pub const DUMP_MARKS: [&str; 4] = ["\\u{", "\\0", "[\"", "\", \""];

/// Rust's own debug forms and the words of a panic: a message that holds
/// one was written for a programmer, not for the user.
pub const ARTEFACTS: [&str; 6] = ["Some(", "None", "Ok(", "Err(", "panicked", "unwrap"];

/// The escape only a debug print puts inside a quoted piece of input: Rust's
/// `\u{..}` for a control or unprintable character. A reader that quotes
/// input the way REL-a3d asks shows such a character as something else
/// (`?`), so the mark inside quotes means the piece was printed with
/// `{:?}`. Other debug escapes (`\0`, `\n`, `\t`, `\\`) are left out: a
/// Windows path quoted as it is (`C:\new\0ld`) holds them too.
pub const QUOTED_DUMP_MARKS: [&str; 1] = ["\\u{"];

/// The most characters of a piece of input a message shows in quotes; a
/// longer piece is shown by its start and its length (REL-a3d's rule, as the
/// backup crate's `safe_path::shown` writes it).
pub const SHOWN_MAX: usize = 96;

/// `Ok` when `message` is a sentence a user can read: not empty, none of
/// [`ARTEFACTS`] or [`DUMP_MARKS`], no control character (a byte of the
/// input copied as it is: a NUL or an escape sequence garbles the line it is
/// shown on), and at most [`MESSAGE_MAX`] characters. `Err` says which rule
/// it breaks, showing at most the message's first 120 characters.
///
/// # Errors
/// The rule the message breaks.
pub fn check_sentence(message: &str) -> Result<(), String> {
    check_parts(message, message)
}

/// [`check_sentence`] for a message that may quote pieces of the input in
/// double quotes (`cannot read the address "http://[" (...)`): the text
/// inside each pair of quotes is the input's own, so [`ARTEFACTS`] and
/// [`DUMP_MARKS`] are looked for only outside the pairs, each quoted piece
/// must be at most [`SHOWN_MAX`] characters (a longer one is shown by its
/// start and its length) and holds none of [`QUOTED_DUMP_MARKS`] (a short
/// piece printed with `{:?}`: Rust's escapes hide its control characters
/// from the control-character rule). Quotes pair from the left; a reader
/// that quotes input this way shows a `"` inside it as something else.
///
/// An input that itself holds the text `\u{` and is quoted as it is would
/// be refused; the harnesses' seeds and hand-made cases hold none.
///
/// # Errors
/// The rule the message breaks.
pub fn check_quoting_sentence(message: &str) -> Result<(), String> {
    let mut outside = String::with_capacity(message.len());
    let mut pieces = message.split('"');
    let mut inside = false;
    if let Some(first) = pieces.next() {
        outside.push_str(first);
    }
    let rest: Vec<&str> = pieces.collect();
    let paired = rest.len() - rest.len() % 2;
    for (i, piece) in rest.iter().enumerate() {
        inside = !inside && i < paired;
        if inside {
            let chars = piece.chars().count();
            if chars > SHOWN_MAX {
                let start: String = piece.chars().take(40).collect();
                return Err(format!(
                    "a quoted piece of input of {chars} characters, more than {SHOWN_MAX} \
                     (show its start and its length): {start:?}..."
                ));
            }
            if let Some(mark) = QUOTED_DUMP_MARKS.iter().find(|m| piece.contains(*m)) {
                let start: String = message.chars().take(120).collect();
                return Err(format!(
                    "a quoted piece of input printed with Rust's escapes ({mark:?}): {start:?}"
                ));
            }
            outside.push('\u{2026}');
        } else {
            outside.push_str(piece);
        }
    }
    check_parts(message, &outside)
}

/// The rules of [`check_sentence`]: the artefacts and the dump marks in
/// `ours` (the message, or the part of it that is not quoted input), the
/// rest in the whole `message`.
fn check_parts(message: &str, ours: &str) -> Result<(), String> {
    let start = || -> String { message.chars().take(120).collect() };
    if message.trim().is_empty() {
        return Err("an empty error message".to_owned());
    }
    if let Some(artefact) = ARTEFACTS.iter().find(|a| ours.contains(*a)) {
        return Err(format!(
            "a debug artefact ({artefact:?}) in the error: {:?}",
            start()
        ));
    }
    if let Some(mark) = DUMP_MARKS.iter().find(|m| ours.contains(*m)) {
        return Err(format!(
            "an escaped dump ({mark:?}) in the error: {:?}",
            start()
        ));
    }
    if let Some(c) = message.chars().find(|c| c.is_control()) {
        return Err(format!(
            "a control character (U+{:04X}) in the error: {:?}",
            u32::from(c),
            start()
        ));
    }
    let chars = message.chars().count();
    if chars > MESSAGE_MAX {
        return Err(format!(
            "an error of {chars} characters, more than {MESSAGE_MAX}: {:?}...",
            start()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn sentences_pass_and_dumps_do_not() {
        assert!(check_sentence("line 3: a quote is not closed").is_ok());
        assert!(check_sentence(&"x".repeat(MESSAGE_MAX)).is_ok());
        for bad in [
            "",
            "   ",
            "value Some(3)",
            "None",
            "Err(Io(5))",
            "thread panicked at src/x.rs",
            "called `Option::unwrap()` on a `None` value",
            "bad name \"a\\u{1}b\"",
            "bad byte \\0 here",
            "tokens [\"facet\", \"normal\"]",
            "a\", \"b",
            "a NUL \0 in it",
            "an escape \u{1b}[31m in it",
            "two\nlines",
        ] {
            assert!(check_sentence(bad).is_err(), "{bad:?}");
        }
        let long = "y".repeat(MESSAGE_MAX + 1);
        let why = check_sentence(&long).unwrap_err();
        assert!(
            why.contains(&format!("{} characters", MESSAGE_MAX + 1)),
            "{why}"
        );
        assert!(why.len() < 200, "the verdict shows only the start: {why}");
    }

    #[test]
    fn quoted_input_may_hold_marks_but_not_be_long() {
        // The input's own text inside quotes: its brackets are not a dump.
        let quoted = "cannot read the address \"http://[\" (its IPv6 address has no closing ])";
        assert!(check_sentence(quoted).is_err());
        assert!(check_quoting_sentence(quoted).is_ok());
        assert!(check_quoting_sentence("'Some(x)' is fine as \"Some(x)\"").is_err());
        assert!(check_quoting_sentence("the name \"Some(x)\" is taken").is_ok());
        // Quoted pieces side by side read like a printed list of strings;
        // this check cannot tell the two apart, so a reader quotes only the
        // one piece of input it names.
        assert!(check_quoting_sentence("tokens [\"a\", \"b\"] here").is_ok());
        // Outside the quotes the rules hold as before.
        assert!(check_quoting_sentence("a \"x\" then Err(1)").is_err());
        assert!(check_quoting_sentence("a \"x\" then \\u{1}").is_err());
        assert!(
            check_quoting_sentence("a \"x\0\"").is_err(),
            "control characters anywhere"
        );
        assert!(check_quoting_sentence("").is_err());
        // A quoted piece is at most SHOWN_MAX characters.
        let piece = "p".repeat(SHOWN_MAX);
        assert!(check_quoting_sentence(&format!("name \"{piece}\" is bad")).is_ok());
        let why = check_quoting_sentence(&format!("name \"{piece}p\" is bad")).unwrap_err();
        assert!(why.contains("its start and its length"), "{why}");
        // An unpaired quote: what follows it counts as the message's own.
        assert!(check_quoting_sentence("a \"b\" c \" Ok(").is_err());
        // A short piece printed with `{:?}`: its control characters became
        // Rust escapes, so only the escape mark shows the debug print.
        let debug = format!("not a station file (format {:?})", "\u{1}");
        assert_eq!(debug, "not a station file (format \"\\u{1}\")");
        let why = check_quoting_sentence(&debug).unwrap_err();
        assert!(why.contains("Rust's escapes"), "{why}");
        let debug = format!("format {:?}", "\u{1}\u{1b}[31m");
        assert!(check_quoting_sentence(&debug).is_err(), "{debug}");
        // The same piece as the readers show it passes.
        assert!(check_quoting_sentence("not a station file (format \"??[31m\")").is_ok());
    }
}
