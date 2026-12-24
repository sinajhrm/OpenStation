//! How an error message shows what a file holds: words and strings quoted
//! only when they are short plain text, numbers short, and lists of reasons
//! cut to a readable length. An error a user reads is a sentence, never a
//! dump of the file (the oracle of the malformed-input tests refuses escaped
//! text and messages of more than a few hundred characters; docs/decisions.md,
//! package REL-a3d). Used by the Part 21, STEP and SAT readers and by the
//! importer.

/// The longest piece of file text a message quotes.
const QUOTE_MAX: usize = 60;
/// Reasons are listed until the list is this long.
const REASONS_MAX: usize = 160;

/// `text` when it can be quoted in a message as it is: short, printable
/// ASCII, and without the double quote and backslash that would make it read
/// as an escaped dump; `None` otherwise.
pub(crate) fn quotable(text: &str) -> Option<&str> {
    let plain = !text.is_empty()
        && text.len() <= QUOTE_MAX
        && text
            .bytes()
            .all(|b| (b.is_ascii_graphic() || b == b' ') && b != b'"' && b != b'\\');
    plain.then_some(text)
}

/// `'text'` when it is [`quotable`]; otherwise `what` and why it is not
/// shown (`a word of 412 characters`, `a word that is not plain text`).
pub(crate) fn quoted(text: &str, what: &str) -> String {
    match quotable(text) {
        Some(t) => format!("'{t}'"),
        None if text.is_empty() => format!("an empty {what}"),
        None if text.chars().count() > QUOTE_MAX => {
            format!("a {what} of {} characters", text.chars().count())
        }
        None => format!("a {what} that is not plain text"),
    }
}

/// A name from the file (a record type, a curve or surface kind) as it is
/// when it is [`quotable`], otherwise in angle brackets what it is
/// (`<a name of 412 characters>`), so the sentence around it still reads.
pub(crate) fn name(text: &str) -> String {
    match quotable(text) {
        Some(t) => t.to_owned(),
        None => format!("<{}>", quoted(text, "name")),
    }
}

/// A number as a message shows it: as written when that is short, in
/// exponent form otherwise (`1e308`, not 309 digits).
pub(crate) fn number(v: f64) -> String {
    let plain = v.to_string();
    if plain.len() <= 24 {
        plain
    } else {
        format!("{v:e}")
    }
}

/// The reasons joined with `; `, as many as fit a readable message (at
/// least one), then how many more there are.
pub(crate) fn reasons(why: &[String]) -> String {
    let mut out = String::new();
    let mut shown = 0;
    for reason in why {
        if shown > 0 && out.len() + reason.len() > REASONS_MAX {
            break;
        }
        if shown > 0 {
            out.push_str("; ");
        }
        if reason.chars().count() > REASONS_MAX {
            out.extend(reason.chars().take(REASONS_MAX));
            out.push_str("...");
        } else {
            out.push_str(reason);
        }
        shown += 1;
    }
    let more = why.len() - shown;
    if more > 0 {
        out.push_str(&format!(
            "; and {more} other reason{}",
            if more == 1 { "" } else { "s" }
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_text_is_quoted() {
        assert_eq!(quotable("3/3/-129"), Some("3/3/-129"));
        assert_eq!(quotable("%FF%FE.bin"), Some("%FF%FE.bin"));
        for bad in ["", "a\"b", "a\\0", "\u{0}", "line\nbreak", &"x".repeat(61)] {
            assert_eq!(quotable(bad), None, "{bad:?}");
        }
        assert_eq!(quoted("oedge", "word"), "'oedge'");
        assert_eq!(quoted("[\"x", "word"), "a word that is not plain text");
        assert_eq!(quoted(&"x".repeat(400), "word"), "a word of 400 characters");
        assert_eq!(quoted("", "string"), "an empty string");
        assert_eq!(name("coedge"), "coedge");
        assert_eq!(name("co\"edge"), "<a name that is not plain text>");
    }

    #[test]
    fn numbers_stay_short() {
        assert_eq!(number(0.5), "0.5");
        assert_eq!(number(-12.25), "-12.25");
        assert_eq!(number(1e308), "1e308");
        assert_eq!(number(f64::MAX), "1.7976931348623157e308");
        assert_eq!(number(1e-300), "1e-300");
    }

    #[test]
    fn reasons_are_cut_with_a_count() {
        let one = vec!["record 66 is a cone".to_owned()];
        assert_eq!(reasons(&one), "record 66 is a cone");
        let many: Vec<String> = (0..20)
            .map(|i| format!("record {i} is not a surface"))
            .collect();
        let text = reasons(&many);
        assert!(
            text.starts_with("record 0 is not a surface; record 1"),
            "{text}"
        );
        assert!(text.ends_with(" other reasons"), "{text}");
        assert!(text.len() < REASONS_MAX + 40, "{text}");
        let long = vec!["y".repeat(500), "z".to_owned()];
        let text = reasons(&long);
        assert!(text.starts_with(&"y".repeat(REASONS_MAX)), "{text}");
        assert!(text.ends_with("...; and 1 other reason"), "{text}");
    }
}
