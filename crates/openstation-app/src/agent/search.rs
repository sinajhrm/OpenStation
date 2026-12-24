//! Tool search for the assistant's deferred tool mode: which of
//! OpenStation's tools fit a few words ("put paths onto a frame" finds
//! `align`). It is local and deterministic, so the same words find the same
//! tools on every provider, and it never offers a command hidden from AI
//! clients (`ai.*`, `mcp.*`, `api.*`, `dev.*`, `ext.python`, `ext.mode`).
//!
//! Scoring (OpenStation's own rule; docs/decisions.md, package M8-2a5b):
//! the query and every tool's texts are cut into words (lower case, split
//! on anything but letters and digits, a trailing `s` folded when the word
//! has more than three letters, `a an the to of and or in on for with`
//! left out). Each query word scores 3 when it is a word of the tool's
//! name, else 2 when a name word of at least four letters is one edit away
//! from it (a typo); 2 when it is in the command's summary; 1 when it is in
//! a parameter's key or help. Tools scoring nothing are not found; ties go
//! by name.

use super::{hidden, tool_name};
use crate::api;
use std::sync::OnceLock;

/// The words a query and a tool's texts leave out.
const STOP_WORDS: [&str; 11] = [
    "a", "an", "the", "to", "of", "and", "or", "in", "on", "for", "with",
];

/// Most tools one search returns.
pub const MAX_RESULTS: usize = 10;

/// A tool's words, cut once.
struct Entry {
    /// The tool's name (`target_spin`).
    name: String,
    /// The words of its name.
    name_words: Vec<String>,
    /// The words of its command's summary.
    summary: Vec<String>,
    /// The words of its parameters' keys and help.
    params: Vec<String>,
}

/// The words of a text, each once, in their first order.
#[must_use]
pub fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in text.split(|c: char| !c.is_alphanumeric()) {
        if w.is_empty() {
            continue;
        }
        let mut w = w.to_lowercase();
        if STOP_WORDS.contains(&w.as_str()) {
            continue;
        }
        if w.chars().count() > 3 && w.ends_with('s') {
            w.pop();
        }
        if !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

/// Every tool an AI client is offered, cut into words once per run (the
/// commands are fixed in the program).
fn index() -> &'static [Entry] {
    static INDEX: OnceLock<Vec<Entry>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut out: Vec<Entry> = api::specs()
            .iter()
            .filter(|s| !hidden(s.name))
            .map(|s| {
                let mut params = String::new();
                for p in s.params {
                    params.push_str(p.key);
                    params.push(' ');
                    params.push_str(p.help);
                    params.push(' ');
                }
                Entry {
                    name: tool_name(s.name),
                    name_words: words(s.name),
                    summary: words(s.summary),
                    params: words(&params),
                }
            })
            .collect();
        let view = super::view_tool();
        out.push(Entry {
            name: super::VIEW_TOOL.to_owned(),
            name_words: words(super::VIEW_TOOL),
            summary: words(view["description"].as_str().unwrap_or_default()),
            params: words("view fit"),
        });
        out
    })
}

/// How well a tool fits the query's words (0: not at all).
fn score(e: &Entry, query: &[String]) -> u32 {
    let mut s = 0;
    for q in query {
        if e.name_words.contains(q) {
            s += 3;
        } else if q.chars().count() >= 4
            && e.name_words
                .iter()
                .any(|w| w.chars().count() >= 4 && super::fuzzy::edit_distance(w, q) <= 1)
        {
            s += 2;
        }
        if e.summary.contains(q) {
            s += 2;
        }
        if e.params.contains(q) {
            s += 1;
        }
    }
    s
}

/// The tools that fit `query` best, at most `limit` (and at most
/// [`MAX_RESULTS`]), best first: names of tools an AI client is offered.
#[must_use]
pub fn search_tools(query: &str, limit: usize) -> Vec<String> {
    search_tools_among(query, limit, &|_| true)
}

/// [`search_tools`] among the tools for which `offered(name)` is true (a
/// chat's deferred tools).
#[must_use]
pub fn search_tools_among(
    query: &str,
    limit: usize,
    offered: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let query = words(query);
    let limit = limit.min(MAX_RESULTS);
    if query.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut hits: Vec<(u32, &str)> = index()
        .iter()
        .filter(|e| offered(&e.name))
        .filter_map(|e| {
            let s = score(e, &query);
            (s > 0).then_some((s, e.name.as_str()))
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    hits.into_iter()
        .take(limit)
        .map(|(_, n)| n.to_owned())
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn words_fold_plurals_and_leave_out_small_words() {
        assert_eq!(
            words("Put the PATHS onto a frame, and targets!"),
            ["put", "path", "onto", "frame", "target"]
        );
        // Short words keep their s; each word once.
        assert_eq!(words("is as axis axes"), ["is", "as", "axi", "axe"]);
        assert!(words(" - , . ").is_empty());
    }

    #[test]
    fn tool_search_finds_align_by_words() {
        // align's summary: "Carry targets, parts or paths as one body onto
        // a frame".
        let found = search_tools("put paths onto a frame", 5);
        assert!(
            found.iter().take(3).any(|n| n == "align"),
            "align in the first 3: {found:?}"
        );
        // A typo in a name still finds it; the same words, the same order.
        assert_eq!(
            search_tools("allign", 3).first().map(String::as_str),
            Some("align")
        );
        assert_eq!(found, search_tools("Put PATHS onto the frame", 5));
        // The limit holds, and never more than ten.
        assert_eq!(search_tools("target", 2).len(), 2);
        assert_eq!(search_tools("target path move", 50).len(), MAX_RESULTS);
        assert!(search_tools("", 5).is_empty());
        assert!(search_tools("the and of", 5).is_empty(), "only small words");
        assert!(search_tools("target", 0).is_empty());
        assert!(search_tools("xyzzyq", 5).is_empty(), "nothing fits");
    }

    #[test]
    fn search_offers_only_tools_ai_clients_are_offered() {
        let offered: Vec<String> = super::super::tools()
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_owned))
            .collect();
        // Words that name the hidden commands: the Developer switch, the
        // managed Python and its mode, the assistant's own settings, MCP,
        // the local API.
        for query in [
            "python extensions developer enable install",
            "ext mode python",
            "dev enable",
            "ai provider key budget model fallback",
            "mcp server clients trust",
            "api listener port",
        ] {
            for name in search_tools(query, MAX_RESULTS) {
                assert!(offered.contains(&name), "{query}: {name} is not offered");
                assert!(
                    !["dev_", "ext_python", "ext_mode", "ai_", "mcp_", "api_"]
                        .iter()
                        .any(|h| name.starts_with(h)),
                    "{query}: {name} is hidden"
                );
            }
        }
        // Commands that always ask, and the destructive restore, are found
        // like any other: what they may do is decided when they run.
        let found = search_tools("restore station backup", 5);
        assert!(found.iter().any(|n| n == "backup_restore"), "{found:?}");
    }

    #[test]
    fn among_keeps_to_the_tools_given() {
        let only = |n: &str| n == "align" || n == "target_spin";
        let found = search_tools_among("put paths onto a frame spin", 10, &only);
        assert!(!found.is_empty());
        assert!(found.iter().all(|n| only(n)), "{found:?}");
        assert!(search_tools_among("align", 5, &|_| false).is_empty());
    }

    /// What one search over the whole command list costs: the index is
    /// cut once, then each search scores every tool. Printed for the notes
    /// (`--nocapture`); the bound only catches a search gone badly wrong.
    #[test]
    #[allow(clippy::print_stdout)]
    fn search_is_quick_and_the_same_every_time() {
        let first = search_tools("put paths onto a frame", 5);
        let n = 200;
        let start = std::time::Instant::now();
        for _ in 0..n {
            assert_eq!(search_tools("put paths onto a frame", 5), first);
        }
        let per = start.elapsed() / n;
        println!(
            "tool search over {} tools: {:?} per search",
            index().len(),
            per
        );
        assert!(index().len() > 100, "the full command list");
        assert!(per < std::time::Duration::from_millis(250), "{per:?}");
    }
}
