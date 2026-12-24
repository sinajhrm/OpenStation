//! How full the context is, and compaction.
//!
//! - **Estimates** count about 3.6 characters a token (code and JSON run
//!   shorter than prose) and 1 600 a picture; after each turn the
//!   provider's real input count calibrates them ([`Meter`]).
//! - **Compaction** is the "simple" shape Anthropic recommends for
//!   client-side compaction with its preserved-thinking check (decisions.md,
//!   M8 stage 2): the conversation is summarized into one message and the
//!   chat goes on from that message alone; it never happens in the middle
//!   of a tool round. Pinned notes are carried over word for word; messages
//!   the user left out are not shown to the summarizer.

use crate::chat::{Message, Part, Role, ToolSpec};

/// Characters per token, roughly.
const CHARS_PER_TOKEN: f64 = 3.6;
/// Tokens a picture costs, roughly.
const IMAGE_TOKENS: u64 = 1_600;

/// Tokens of a text, roughly.
#[must_use]
pub fn estimate(text: &str) -> u64 {
    (text.chars().count() as f64 / CHARS_PER_TOKEN).ceil() as u64
}

fn part_tokens(p: &Part) -> u64 {
    match p {
        Part::Text(t) | Part::Thinking(t) => estimate(t),
        Part::Image { .. } => IMAGE_TOKENS,
        Part::ToolCall { name, input, .. } => estimate(name) + estimate(&input.to_string()) + 8,
        Part::ToolResult { parts, .. } => parts.iter().map(part_tokens).sum::<u64>() + 8,
        Part::ToolRefs(names) => estimate(&crate::chat::tool_refs_text(names)),
    }
}

/// Tokens of a message, roughly.
#[must_use]
pub fn message_tokens(m: &Message) -> u64 {
    m.parts.iter().map(part_tokens).sum::<u64>() + 4
}

/// Where the context goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Breakdown {
    /// The system prompt.
    pub instructions: u64,
    /// Tool definitions.
    pub tools: u64,
    /// Messages (text, tool calls and results), without the station's
    /// blocks and the attachments counted below.
    pub messages: u64,
    /// Pictures in tool results (a picture of the 3D view a tool took).
    pub pictures: u64,
    /// The station as the user's messages carry it: the text inside
    /// `<station>…</station>` and inside `<about name="…">…</about>` blocks
    /// (a thing described with `@`), but for `module:` blocks; and the
    /// memory the user keeps for the assistant (`<memory …>…</memory>`,
    /// `<memory-changed …>…</memory-changed>`).
    pub station: u64,
    /// What the user attached: pictures in the user's own messages and the
    /// text of `<about name="module:…">…</about>` blocks (`@module:Name`).
    pub attachments: u64,
    /// How many tools are deferred (found on demand): a count of tools, not
    /// tokens; they count nothing in [`Breakdown::total`].
    pub deferred: u64,
}

impl Breakdown {
    /// All of it.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.instructions + self.tools + self.conversation()
    }

    /// What the messages hold, whatever its part: messages, pictures, the
    /// station and the attachments (everything but the instructions and
    /// the tool definitions, which stay whatever a summary does).
    #[must_use]
    pub fn conversation(&self) -> u64 {
        self.messages + self.pictures + self.station + self.attachments
    }
}

/// The opening and closing tags of the blocks [`Breakdown::station`] and
/// [`Breakdown::attachments`] count.
const STATION_OPEN: &str = "<station>";
const STATION_CLOSE: &str = "</station>";
const ABOUT_OPEN: &str = "<about name=\"";
const ABOUT_CLOSE: &str = "</about>";
/// The name an `<about>` block of an attached module starts with.
const MODULE_NAME: &str = "module:";
/// The user's and the station's memory, counted with the station
/// (OpenStation's `<memory scope="…">…</memory>` blocks and their
/// `<memory-changed …>…</memory-changed>` notes; M8-5a2).
const MEMORY_OPEN: &str = "<memory";
const MEMORY_CLOSE: &str = "</memory>";
const MEMORY_CHANGED_OPEN: &str = "<memory-changed";
const MEMORY_CHANGED_CLOSE: &str = "</memory-changed>";

/// The characters of `text` inside the station's blocks (the memory's
/// among them) and inside the attached modules' blocks (tags included), in
/// that order. A block without its closing tag runs to the end of the text.
fn tagged_chars(text: &str) -> (usize, usize) {
    let (mut station, mut attached) = (0, 0);
    let mut rest = text;
    loop {
        // The block that opens first.
        let first = [
            (rest.find(STATION_OPEN), STATION_CLOSE, false),
            (rest.find(ABOUT_OPEN), ABOUT_CLOSE, true),
            (rest.find(MEMORY_OPEN), MEMORY_CLOSE, false),
        ]
        .into_iter()
        .filter_map(|(at, close, module)| at.map(|at| (at, close, module)))
        .min_by_key(|(at, ..)| *at);
        let Some((at, mut close, module)) = first else {
            break;
        };
        if close == MEMORY_CLOSE && rest[at..].starts_with(MEMORY_CHANGED_OPEN) {
            close = MEMORY_CHANGED_CLOSE;
        }
        let block = &rest[at..];
        let end = block.find(close).map_or(block.len(), |i| i + close.len());
        let n = block[..end].chars().count();
        let is_module = module && block[ABOUT_OPEN.len()..].starts_with(MODULE_NAME);
        if is_module {
            attached += n;
        } else {
            station += n;
        }
        rest = &block[end..];
    }
    (station, attached)
}

/// Tokens of `chars` characters, as [`estimate`] counts them.
fn chars_tokens(chars: usize) -> u64 {
    (chars as f64 / CHARS_PER_TOKEN).ceil() as u64
}

/// The context of a request, part by part (raw estimates). Deferred tools
/// count nothing, on every provider: the formats without deferred loading
/// do not send them, and Anthropic keeps them out of the prompt prefix
/// ("the API excludes deferred tools from the system-prompt prefix", tool
/// search page); a tool a search loads is counted where it lands, in the
/// tool results.
#[must_use]
pub fn breakdown(system: &str, tools: &[ToolSpec], messages: &[Message]) -> Breakdown {
    let loaded = crate::chat::loaded_tools(tools).count();
    let mut b = Breakdown {
        instructions: estimate(system),
        tools: crate::chat::loaded_tools(tools)
            .map(|t| estimate(&t.name) + estimate(&t.description) + estimate(&t.schema.to_string()))
            .sum(),
        deferred: (tools.len() - loaded) as u64,
        ..Breakdown::default()
    };
    for m in messages {
        for p in &m.parts {
            let n = part_tokens(p);
            match p {
                // A picture in the user's own message is one the user
                // attached; the total stays as before.
                Part::Image { .. } if m.role == Role::User => b.attachments += n,
                Part::Image { .. } => b.pictures += n,
                // The station's blocks and the attached modules in the
                // user's words, split out of the text's own estimate (so the
                // total stays as before).
                Part::Text(t) if m.role == Role::User => {
                    let (station, attached) = tagged_chars(t);
                    let station = chars_tokens(station).min(n);
                    let attached = chars_tokens(attached).min(n - station);
                    b.station += station;
                    b.attachments += attached;
                    b.messages += n - station - attached;
                }
                Part::ToolResult { parts, .. } => {
                    let pics = parts
                        .iter()
                        .filter(|q| matches!(q, Part::Image { .. }))
                        .count() as u64
                        * IMAGE_TOKENS;
                    b.pictures += pics;
                    b.messages += n - pics;
                }
                _ => b.messages += n,
            }
        }
    }
    b
}

/// Estimates corrected by what providers counted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Meter {
    factor: f64,
}

impl Default for Meter {
    fn default() -> Self {
        Self { factor: 1.0 }
    }
}

impl Meter {
    /// After a turn: the request was estimated at `estimated`, the provider
    /// counted `actual`.
    pub fn calibrate(&mut self, estimated: u64, actual: u64) {
        if estimated > 500 && actual > 0 {
            let f = actual as f64 / estimated as f64;
            self.factor = (self.factor * 0.5 + f * 0.5).clamp(0.4, 2.5);
        }
    }

    /// A corrected estimate.
    #[must_use]
    pub fn tokens(&self, raw: u64) -> u64 {
        (raw as f64 * self.factor).round() as u64
    }
}

/// The history can be compacted now: it does not end in an assistant turn
/// whose tool calls still wait for their results.
#[must_use]
pub fn can_compact(messages: &[Message]) -> bool {
    !messages
        .last()
        .is_some_and(|m| m.role == Role::Assistant && m.tool_calls().next().is_some())
        && messages.len() >= 2
}

/// The summarizer's instructions.
pub const COMPACT_SYSTEM: &str = "You summarize a working session between a robot programmer and an AI assistant in OpenStation (a robot programming and simulation workbench for ABB robots). The summary replaces the conversation: the assistant will continue from it alone, so keep everything needed to go on.

Keep, as short lists:
- the user's goal and every request still open;
- decisions made and the user's preferences (frames, offsets, speeds, names, the permission mode);
- what was changed in the station (each command applied and its effect), what was only proposed, and what the user declined;
- the names of the parts, fixtures, work objects, paths, targets and modules involved, with key numbers (positions, offsets, dimensions);
- problems found (reach, configurations, RAPID errors) and their state;
- what to do next.

Leave out pleasantries, tool output that no longer matters, and anything repeated. Write plain text with short headings. Do not invent anything that is not in the conversation.";

/// One line per part, for the summarizer.
fn transcript(messages: &[Message]) -> String {
    let mut s = String::new();
    for m in messages {
        let who = match m.role {
            Role::User => "User",
            Role::Assistant => "Assistant",
        };
        for p in &m.parts {
            match p {
                Part::Text(t) => s.push_str(&format!("{who}: {t}\n")),
                Part::Image { .. } => s.push_str(&format!("{who}: [a picture]\n")),
                Part::ToolCall { name, input, .. } => {
                    s.push_str(&format!("Assistant called {name} {input}\n"));
                }
                Part::ToolResult {
                    name,
                    parts,
                    is_error,
                    ..
                } => {
                    let text: String = parts
                        .iter()
                        .filter_map(Part::neutral_text)
                        .collect::<Vec<_>>()
                        .join(" ");
                    let short: String = text.chars().take(1500).collect();
                    let more = if text.chars().count() > 1500 {
                        " …"
                    } else {
                        ""
                    };
                    let failed = if *is_error { " (failed)" } else { "" };
                    s.push_str(&format!("{name}{failed} answered: {short}{more}\n"));
                }
                Part::Thinking(_) => {}
                Part::ToolRefs(names) => {
                    s.push_str(&format!("{who}: {}\n", crate::chat::tool_refs_text(names)));
                }
            }
        }
    }
    s
}

/// The messages asking for a summary of `messages` (with what to keep in
/// mind most, when the user said).
#[must_use]
pub fn compaction_request(messages: &[Message], focus: Option<&str>) -> Vec<Message> {
    let mut ask =
        String::from("Summarize this session so the work can continue from the summary alone.\n");
    if let Some(f) = focus.map(str::trim).filter(|f| !f.is_empty()) {
        ask.push_str(&format!("Keep in particular: {f}\n"));
    }
    ask.push_str("\n<session>\n");
    ask.push_str(&transcript(messages));
    ask.push_str("</session>");
    vec![Message::user(ask)]
}

/// The history after compaction: the summary, and the pinned notes.
#[must_use]
pub fn compacted(summary: &str, pins: &[String]) -> Vec<Message> {
    let mut s = String::from(
        "This chat continues from a summary of the earlier conversation (made to keep the context small):\n\n",
    );
    s.push_str(summary.trim());
    if !pins.is_empty() {
        s.push_str("\n\nPinned by the user (kept word for word):\n");
        for p in pins {
            s.push_str("- ");
            s.push_str(p);
            s.push('\n');
        }
    }
    vec![Message::user(s)]
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn estimates_breakdown_and_compaction() {
        assert_eq!(estimate("abcd"), 2);
        let call = Message {
            role: Role::Assistant,
            parts: vec![
                Part::Text("ok".into()),
                Part::ToolCall {
                    id: "1".into(),
                    name: "find".into(),
                    input: json!({"text": "table"}),
                },
            ],
            native: None,
        };
        let result = Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: "1".into(),
                name: "find".into(),
                parts: vec![
                    Part::Text("fixture Table".into()),
                    Part::Image {
                        media_type: "image/png".into(),
                        data: "AA".into(),
                    },
                ],
                is_error: false,
            }],
            native: None,
        };
        let msgs = vec![
            Message::user("Put Path_10 on the table"),
            call.clone(),
            result,
        ];
        let b = breakdown("system", &[], &msgs);
        assert_eq!(b.pictures, IMAGE_TOKENS);
        assert!(b.messages > 0 && b.total() == b.instructions + b.messages + b.pictures);
        // Not in the middle of a tool round.
        assert!(!can_compact(&[Message::user("x"), call]));
        assert!(can_compact(&msgs));
        let ask = compaction_request(&msgs, Some("the offsets"));
        let text = ask[0].text();
        assert!(text.contains("Assistant called find"));
        assert!(text.contains("find answered: fixture Table"));
        assert!(text.contains("Keep in particular: the offsets"));
        let after = compacted("Goal: put Path_10 on Table.", &["offset is 50 mm".into()]);
        assert_eq!(after.len(), 1);
        assert!(after[0].text().contains("offset is 50 mm"));
        let mut m = Meter::default();
        m.calibrate(1000, 1500);
        assert_eq!(m.tokens(1000), 1250);
    }

    #[test]
    fn deferred_tools_count_zero_in_the_meter() {
        let tool = |name: &str, deferred: bool| ToolSpec {
            name: name.into(),
            description: "Carry targets, parts or paths as one body onto a frame".into(),
            schema: json!({"type": "object", "properties": {"to": {"type": "string"}}}),
            deferred,
        };
        let loaded = [tool("find", false)];
        let with_deferred = [tool("find", false), tool("align", true), tool("path", true)];
        let base = breakdown("system", &loaded, &[]).tools;
        assert!(base > 0);
        assert_eq!(breakdown("system", &with_deferred, &[]).tools, base);
        // The same tool loaded costs its estimate.
        let all_loaded = [
            tool("find", false),
            tool("align", false),
            tool("path", false),
        ];
        assert!(breakdown("system", &all_loaded, &[]).tools > base);
        // Every tool deferred means none is: all are counted.
        let all_deferred = [tool("find", true), tool("align", true), tool("path", true)];
        assert_eq!(
            breakdown("system", &all_deferred, &[]).tools,
            breakdown("system", &all_loaded, &[]).tools
        );
        // Found tools are counted where they land, in the tool result.
        let found = Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: "1".into(),
                name: "tool_search".into(),
                parts: vec![Part::ToolRefs(vec!["align".into()])],
                is_error: false,
            }],
            native: None,
        };
        let b = breakdown("system", &with_deferred, std::slice::from_ref(&found));
        assert_eq!(b.messages, 8 + estimate("Tools found: align."));
        assert_eq!(b.deferred, 2, "two tools found on demand");
        assert_eq!(breakdown("system", &all_deferred, &[]).deferred, 0);
        assert!(
            compaction_request(&[found], None)[0]
                .text()
                .contains("tool_search answered: Tools found: align.")
        );
    }

    #[test]
    fn the_station_and_the_attachments_are_counted_apart() {
        let station = format!("<station>\n{}\n</station>", "table at 600 mm; ".repeat(40));
        let about = format!(
            "<about name=\"Path_10\">\n{}\n</about>",
            "4 targets ".repeat(30)
        );
        let module = format!(
            "<about name=\"module:MainModule\">\n{}\n</about>",
            "MODULE MainModule\n  PROC main()\n  ENDPROC\nENDMODULE\n".repeat(20)
        );
        let words = "Check the program and the path, please.";
        let text = format!("{station}\n\n{words}\n\n{about}\n\n{module}");
        let picture = Part::Image {
            media_type: "image/png".into(),
            data: "AA".into(),
        };
        let first = Message {
            role: Role::User,
            parts: vec![Part::Text(text.clone()), picture.clone()],
            native: None,
        };
        let b = breakdown("", &[], std::slice::from_ref(&first));
        // Each block's share, from its own characters.
        let chars = |s: &str| s.chars().count();
        assert_eq!(b.station, chars_tokens(chars(&station) + chars(&about)));
        assert_eq!(
            b.attachments,
            chars_tokens(chars(&module)) + IMAGE_TOKENS,
            "the module's text and the user's picture"
        );
        assert_eq!(b.pictures, 0, "no tool took a picture");
        assert!(b.messages > 0 && b.messages < estimate(&text) / 4, "{b:?}");
        // The total is what it was before the split: the whole text's
        // estimate and the picture.
        assert_eq!(b.total(), estimate(&text) + IMAGE_TOKENS);
        assert_eq!(b.total(), b.instructions + b.tools + b.conversation());
        // The assistant's words are never the station, whatever they hold;
        // a picture in a tool result is a tool's picture.
        let answer = Message {
            role: Role::Assistant,
            parts: vec![Part::Text(station.clone())],
            native: None,
        };
        let result = Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: "1".into(),
                name: "view".into(),
                parts: vec![picture],
                is_error: false,
            }],
            native: None,
        };
        let b = breakdown("", &[], &[answer, result]);
        assert_eq!((b.station, b.attachments), (0, 0));
        assert_eq!(b.pictures, IMAGE_TOKENS);
        // A block left open runs to the end of the text.
        assert_eq!(tagged_chars("a <station>b c"), (chars("<station>b c"), 0));
        assert_eq!(
            tagged_chars("<about name=\"module:X\">abc"),
            (0, chars("<about name=\"module:X\">abc"))
        );
        assert_eq!(tagged_chars("no blocks here"), (0, 0));
    }

    /// The memory the user keeps for the assistant (M8-5a2) counts with the
    /// station: the first message's blocks and a later change note, never
    /// the words around them.
    #[test]
    fn memory_is_counted_with_the_station_in_the_breakdown() {
        let user = format!(
            "<memory scope=\"user\">\n{}\n</memory>",
            "- lead-in 5 mm on plates\n".repeat(20)
        );
        let station_memory = format!(
            "<memory scope=\"station\" of=\"cell.ostation\">\n{}\n</memory>",
            "- table at 600 mm\n".repeat(10)
        );
        let station = format!("<station>\n{}\n</station>", "table; ".repeat(30));
        let words = "Program the plate.";
        let text = format!("{user}\n\n{station_memory}\n\n{station}\n\n{words}");
        let first = Message::user(text.clone());
        let chars = |s: &str| s.chars().count();
        let b = breakdown("", &[], std::slice::from_ref(&first));
        assert_eq!(
            b.station,
            chars_tokens(chars(&user) + chars(&station_memory) + chars(&station))
        );
        assert_eq!(b.attachments, 0);
        assert_eq!(b.total(), estimate(&text), "the total stays as it was");
        assert!(b.messages > 0 && b.messages < estimate(words) + 3, "{b:?}");
        // A change note later in the chat counts with the station too, to
        // its own closing tag.
        let note = "<memory-changed scope=\"user\">\n- lead-in 4 mm on plates\n</memory-changed>";
        let later = format!("{note}\nGo on.");
        assert_eq!(tagged_chars(&later), (chars(note), 0));
        // A memory block left open runs to the end of the text.
        assert_eq!(
            tagged_chars("<memory scope=\"user\">x"),
            (chars("<memory scope=\"user\">x"), 0)
        );
    }
}
