//! `ai.context` (M8-2a7; `/context` maps to it): how full a chat's context
//! is, part by part ([`ai_core::context::Breakdown`]), its window, when it
//! is compacted, and the input the provider counted at its last answer.

use super::{Chat, Shown};
use ai_core::ToolSpec;

/// What a chat's next request is estimated to hold.
#[derive(Debug, Clone)]
pub struct ContextFacts<'a> {
    /// The chat.
    pub chat: &'a Chat,
    /// The tools its requests send (deferred ones marked).
    pub tools: &'a [ToolSpec],
    /// The model's context window (tokens).
    pub window: u64,
    /// The model the window is of.
    pub model: &'a str,
    /// Compact when the context is this full (0–1).
    pub share: f64,
    /// The estimate corrected by what the provider counted, when known
    /// (the open chat's meter); else the raw estimate is shown.
    pub used: Option<u64>,
}

/// The input tokens the provider counted at the chat's last answer.
#[must_use]
pub fn last_counted(chat: &Chat) -> Option<u64> {
    chat.transcript.iter().rev().find_map(|s| match s {
        Shown::Assistant { meta: Some(m), .. } => Some(m.usage.total_input()),
        _ => None,
    })
}

/// `ai.context`'s sentence and rows: each part of the context (the
/// instructions, the tools loaded, the tools deferred, the station, the
/// messages, the pictures, the attachments), the window, the compact share
/// and the last input the provider counted.
#[must_use]
pub fn report(f: &ContextFacts<'_>) -> (String, Vec<String>) {
    let b = ai_core::context::breakdown(&f.chat.system, f.tools, &f.chat.history);
    let used = f.used.unwrap_or_else(|| b.total());
    let pct = if f.window > 0 {
        used as f64 * 100.0 / f.window as f64
    } else {
        0.0
    };
    let loaded = f
        .tools
        .len()
        .saturating_sub(usize::try_from(b.deferred).unwrap_or(0));
    let message = format!(
        "the context holds about {used} of {} tokens ({pct:.0} %); it is compacted at {:.0} %",
        f.window,
        f.share * 100.0
    );
    let mut rows = vec![
        format!(
            "instructions: {} tokens (the system prompt)",
            b.instructions
        ),
        format!("tools loaded: {} tokens ({loaded} tools)", b.tools),
        format!(
            "tools deferred: {} tools, found on demand (0 tokens until found)",
            b.deferred
        ),
        format!(
            "station: {} tokens (the station's overview and the things described with @)",
            b.station
        ),
        format!("messages: {} tokens", b.messages),
        format!("pictures: {} tokens (pictures tools took)", b.pictures),
        format!(
            "attachments: {} tokens (pictures you added, modules attached with @module:)",
            b.attachments
        ),
        format!("window: {} tokens ({})", f.window, f.model),
        format!(
            "compacted at {:.0} % of the window (ai.budget compact_at=)",
            f.share * 100.0
        ),
    ];
    rows.push(match last_counted(f.chat) {
        Some(n) => format!("the provider counted {n} input tokens at the last answer"),
        None => {
            "no answer yet: the numbers are estimates (about 3.6 characters a token)".to_owned()
        }
    });
    (message, rows)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use ai_core::chat::{Message, Part, Role};

    /// The number in a row (`station: 42 tokens …` gives 42).
    fn number(rows: &[String], head: &str) -> u64 {
        let row = rows
            .iter()
            .find(|r| r.starts_with(head))
            .unwrap_or_else(|| panic!("no row {head} in {rows:#?}"));
        row[head.len()..]
            .split_whitespace()
            .next()
            .and_then(|w| w.parse().ok())
            .unwrap_or_else(|| panic!("no number in {row}"))
    }

    #[test]
    fn context_command_lists_every_part() {
        let p = ai_core::providers::presets().remove(0).provider;
        let mut chat = Chat::with_mode(&p, super::super::ToolMode::Deferred);
        let first = super::super::first_message(
            "Check @module:MainModule\n\n<about name=\"Path_10\">\n4 targets on the plate\n</about>\n\n<about name=\"module:MainModule\">\nMODULE MainModule\n  PROC main()\n  ENDPROC\nENDMODULE\n</about>",
            "Table — fixture at 600, 0, 0; Path_10 with 4 targets",
        );
        chat.history.push(first);
        chat.history[0].parts.push(Part::Image {
            media_type: "image/png".into(),
            data: "AA".into(),
        });
        chat.history.push(Message {
            role: Role::Assistant,
            parts: vec![Part::ToolCall {
                id: "1".into(),
                name: "view".into(),
                input: mcp::json!({}),
            }],
            native: None,
        });
        chat.history.push(Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: "1".into(),
                name: "view".into(),
                parts: vec![
                    Part::Text("a picture of the 3D view".into()),
                    Part::Image {
                        media_type: "image/png".into(),
                        data: "AA".into(),
                    },
                ],
                is_error: false,
            }],
            native: None,
        });
        let facts = ContextFacts {
            chat: &chat,
            tools: &chat.tools,
            window: 200_000,
            model: "claude-opus-5-5",
            share: 0.8,
            used: None,
        };
        let (message, rows) = report(&facts);
        assert!(message.contains("of 200000 tokens"), "{message}");
        assert!(message.contains("compacted at 80 %"), "{message}");
        for head in [
            "instructions: ",
            "tools loaded: ",
            "tools deferred: ",
            "station: ",
            "messages: ",
            "pictures: ",
            "attachments: ",
            "window: ",
        ] {
            assert!(number(&rows, head) > 0, "{head} in {rows:#?}");
        }
        assert_eq!(number(&rows, "pictures: "), 1_600, "the tool's picture");
        // The user's picture and the attached module's text.
        assert!(number(&rows, "attachments: ") > 1_600, "{rows:#?}");
        assert!(rows.iter().any(|r| r.contains("claude-opus-5-5")));
        assert!(rows.iter().any(|r| r.starts_with("compacted at 80 %")));
        assert!(rows.last().unwrap().starts_with("no answer yet"));
        // The parts add up to the estimate the sentence names.
        let b = ai_core::context::breakdown(&chat.system, &chat.tools, &chat.history);
        assert!(
            message.contains(&format!("about {} of", b.total())),
            "{message}"
        );
        // The meter's corrected number when the open chat has one; the
        // provider's count after an answer.
        let facts = ContextFacts {
            used: Some(1234),
            ..facts
        };
        assert!(report(&facts).0.contains("about 1234 of"));
        let mut answered = chat.clone();
        answered.transcript.push(Shown::Assistant {
            text: "ok".into(),
            thinking: String::new(),
            meta: Some(super::super::TurnMeta {
                provider: "anthropic".into(),
                model: "claude-opus-5-5".into(),
                usage: ai_core::Usage {
                    input: 900,
                    cache_read: 100,
                    cache_write: 0,
                    output: 5,
                },
                cost: None,
                fallback_from: None,
                fallback_failed: false,
                attempts: Vec::new(),
                ms: 10,
            }),
        });
        assert_eq!(last_counted(&answered), Some(1000));
        let facts = ContextFacts {
            chat: &answered,
            tools: &answered.tools,
            ..facts
        };
        assert!(
            report(&facts)
                .1
                .last()
                .unwrap()
                .contains("counted 1000 input tokens")
        );
    }
}
