//! Deferred tools and found tools on every wire format: Anthropic's own API
//! sends every tool, the deferred ones with `defer_loading: true`, and a
//! tool search's result as `tool_reference` blocks (Anthropic's tool search
//! page, brief m8-s2 Facts 8 to 10 and 30); every other format leaves the
//! deferred tools out of the request and names the found tools in words.
//! Requests are built only: nothing is sent.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ai_core::chat::{ChatRequest, Message, Part, Role, ToolSpec};
use ai_core::providers::{self, Kind, Provider};
use serde_json::{Value, json};

/// The ready-made provider of this wire format.
fn provider(kind: Kind) -> Provider {
    providers::presets()
        .into_iter()
        .map(|p| p.provider)
        .find(|p| p.kind == kind && p.route == providers::Route::Standard)
        .unwrap()
}

fn tool(name: &str, deferred: bool) -> ToolSpec {
    ToolSpec {
        name: name.to_owned(),
        description: format!("The {name} tool."),
        schema: json!({"type": "object"}),
        deferred,
    }
}

/// A question, the model's search and its result: `align` found, with a
/// line of text about it.
fn searched() -> Vec<Message> {
    vec![
        Message::user("Put the paths onto the table."),
        Message {
            role: Role::Assistant,
            parts: vec![Part::ToolCall {
                id: "call_s".into(),
                name: "tool_search".into(),
                input: json!({"query": "put paths onto a frame"}),
            }],
            native: None,
        },
        Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: "call_s".into(),
                name: "tool_search".into(),
                parts: vec![
                    Part::ToolRefs(vec!["align".into()]),
                    Part::Text("align: Carry targets onto a frame".into()),
                ],
                is_error: false,
            }],
            native: None,
        },
    ]
}

fn body(p: &Provider, msgs: &[Message], tools: &[ToolSpec]) -> Value {
    let r = providers::request(
        p,
        &ChatRequest {
            model: &p.model,
            system: "sys",
            messages: msgs,
            tools,
            max_output: 4096,
            effort: None,
        },
    );
    serde_json::from_slice(&r.body).unwrap()
}

/// The names of the tools a request declares, in each format's shape.
fn declared(kind: Kind, b: &Value) -> Vec<String> {
    let list = match kind {
        Kind::Anthropic | Kind::OpenAiResponses | Kind::OpenAiChat => b["tools"].clone(),
        Kind::Gemini => b["tools"][0]["functionDeclarations"].clone(),
        Kind::BedrockConverse => b["toolConfig"]["tools"].clone(),
    };
    list.as_array()
        .unwrap()
        .iter()
        .filter_map(|t| {
            let name = match kind {
                Kind::OpenAiChat => &t["function"]["name"],
                Kind::BedrockConverse => &t["toolSpec"]["name"],
                _ => &t["name"],
            };
            // Converse's cache point is not a tool.
            name.as_str().map(str::to_owned)
        })
        .collect()
}

/// The search result as the request carries it, as text (every format but
/// Anthropic's own API).
fn result_text(kind: Kind, b: &Value) -> String {
    let texts = |v: &Value, key: &str| -> String {
        v.as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c[key].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    match kind {
        Kind::Anthropic => texts(&b["messages"][2]["content"][0]["content"], "text"),
        Kind::OpenAiResponses => {
            let item = b["input"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["type"] == "function_call_output")
                .unwrap();
            texts(&item["output"], "text")
        }
        Kind::OpenAiChat => b["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["role"] == "tool")
            .unwrap()["content"]
            .as_str()
            .unwrap()
            .to_owned(),
        Kind::Gemini => b["contents"][2]["parts"][0]["functionResponse"]["response"]["result"]
            .as_str()
            .unwrap()
            .to_owned(),
        Kind::BedrockConverse => texts(
            &b["messages"][2]["content"][0]["toolResult"]["content"],
            "text",
        ),
    }
}

/// Every wire format but Anthropic (whose own API takes tool references).
const NEUTRAL: [Kind; 4] = [
    Kind::OpenAiResponses,
    Kind::OpenAiChat,
    Kind::Gemini,
    Kind::BedrockConverse,
];

#[test]
fn tool_reference_blocks_only_in_anthropic() {
    let tools = [
        tool("find", false),
        tool("align", true),
        tool("view", false),
    ];
    // Anthropic's own API: only the reference, the text beside it left out.
    let a = body(&provider(Kind::Anthropic), &searched(), &tools);
    assert_eq!(
        a["messages"][2]["content"][0]["content"],
        json!([{"type": "tool_reference", "tool_name": "align"}])
    );
    // The others: the found tool in words, then the text, and nothing of
    // Anthropic's.
    for kind in NEUTRAL {
        let b = body(&provider(kind), &searched(), &tools);
        assert_eq!(
            result_text(kind, &b),
            "Tools found: align.\nalign: Carry targets onto a frame",
            "{kind:?}"
        );
        let text = b.to_string();
        assert!(!text.contains("tool_reference"), "{kind:?}");
        assert!(!text.contains("defer_loading"), "{kind:?}");
    }
}

#[test]
fn deferred_specs_are_left_out_on_every_other_format() {
    let tools = [
        tool("find", false),
        tool("align", true),
        tool("view", false),
    ];
    let a = body(&provider(Kind::Anthropic), &searched(), &tools);
    assert_eq!(declared(Kind::Anthropic, &a), ["find", "align", "view"]);
    for kind in NEUTRAL {
        let b = body(&provider(kind), &searched(), &tools);
        assert_eq!(declared(kind, &b), ["find", "view"], "{kind:?}");
    }
    // Every tool deferred: none is, and every format declares them all.
    let all = [tool("find", true), tool("align", true)];
    for kind in std::iter::once(Kind::Anthropic).chain(NEUTRAL) {
        let b = body(&provider(kind), &searched(), &all);
        assert_eq!(declared(kind, &b), ["find", "align"], "{kind:?}");
        assert!(!b.to_string().contains("defer_loading"), "{kind:?}");
    }
    // No deferred tool: every format as before.
    let none = [tool("find", false), tool("view", false)];
    for kind in std::iter::once(Kind::Anthropic).chain(NEUTRAL) {
        let b = body(&provider(kind), &searched(), &none);
        assert_eq!(declared(kind, &b), ["find", "view"], "{kind:?}");
    }
}
