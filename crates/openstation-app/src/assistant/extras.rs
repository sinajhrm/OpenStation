//! The assistant's own extra tools (M8 stage 5): tools of the built-in
//! assistant that are no engine command, so that no AI client can reach
//! them (`ai.*` is hidden from AI clients). Each is a thin wrapper over the
//! function its engine command uses.
//!
//! The chat's session routes a call to them before the tool layer sees it
//! ([`answer_now`]), whether the model calls one by its name or through
//! `call_tool` in the deferred tool mode, so neither the window nor a run
//! without it answers "there is no tool" for them. They are answered at
//! once, from the session's skill catalog and the chat's history.
//!
//! Now: `skill` and `skill_read` (docs/decisions.md, package M8-5a1), and
//! `agent` (package M8-5b1), which answers later: the session starts the
//! subagent and gives its answer when it ends ([`agent_args`]); and
//! `memory_read` and `memory_write` (package M8-5a2), which the session
//! answers from the chat's memory ([`memory_args`]): a write follows the
//! user's mode, and in Ask in the window it waits for the user's Keep.

use super::agents::AGENT_TOOL;
use super::memory::{MEMORY_READ_TOOL, MEMORY_WRITE_TOOL};
use super::skills::{self, Catalog, SKILL_READ_TOOL, SKILL_TOOL};
use super::{CALL_TOOL, Chat};
use mcp::{ToolResult, Value};

/// The names of the assistant's extra tools: no engine command may take
/// one as its tool name.
pub const EXTRA_TOOLS: [&str; 5] = [
    SKILL_TOOL,
    SKILL_READ_TOOL,
    AGENT_TOOL,
    MEMORY_READ_TOOL,
    MEMORY_WRITE_TOOL,
];

/// One of the assistant's extra tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extra {
    /// Load a skill.
    Skill,
    /// Read a file of a loaded skill.
    SkillRead,
    /// Ask a subagent (answered when it ends).
    Agent,
    /// Read a memory (M8-5a2).
    MemoryRead,
    /// Change a memory, as the user's mode says (M8-5a2).
    MemoryWrite,
}

/// The extra tool a tool name names.
#[must_use]
pub fn route(name: &str) -> Option<Extra> {
    match name {
        SKILL_TOOL => Some(Extra::Skill),
        SKILL_READ_TOOL => Some(Extra::SkillRead),
        AGENT_TOOL => Some(Extra::Agent),
        MEMORY_READ_TOOL => Some(Extra::MemoryRead),
        MEMORY_WRITE_TOOL => Some(Extra::MemoryWrite),
        _ => None,
    }
}

/// A model's call of a memory tool, directly or through `call_tool`, when
/// the chat offers it: which one and its arguments (a call whose
/// `call_tool` arguments cannot be read gives the reason). `None` for every
/// other call.
#[must_use]
pub fn memory_args(
    name: &str,
    input: &Value,
    chat: &Chat,
) -> Option<(Extra, Result<Value, String>)> {
    match routed(name, input, chat)? {
        (e @ (Extra::MemoryRead | Extra::MemoryWrite), args) => Some((e, args)),
        _ => None,
    }
}

/// The arguments of a model's `agent` call, directly or through
/// `call_tool`, when the chat offers the tool (`None`: no such call; a
/// call whose `call_tool` arguments cannot be read gives an empty object,
/// which the session refuses in words).
#[must_use]
pub fn agent_args(name: &str, input: &Value, chat: &Chat) -> Option<Value> {
    match routed(name, input, chat)? {
        (Extra::Agent, args) => Some(args.unwrap_or_else(|_| Value::Object(mcp::Map::new()))),
        _ => None,
    }
}

/// A result of this extra tool goes to the model whole, never cut for
/// `read_more`: a skill's instructions are meant to be read at once (and a
/// summary keeps them word for word). Decided by the tool that answered,
/// not by the name the model called, so `skill` reached through
/// `call_tool` goes whole too.
#[must_use]
pub fn uncapped(extra: Extra) -> bool {
    extra == Extra::Skill
}

/// The extra tool a model's call names, directly or through `call_tool`,
/// with its arguments; `None` for every other call, and for an extra tool
/// the chat does not offer (it then gets the tool layer's answer, as any
/// unknown tool does).
fn routed(name: &str, input: &Value, chat: &Chat) -> Option<(Extra, Result<Value, String>)> {
    let offered = |n: &str| chat.tools.iter().any(|t| t.name == n);
    if name == CALL_TOOL {
        let inner = input.get("name")?.as_str()?.trim();
        let extra = route(inner)?;
        if !offered(inner) {
            return None;
        }
        return Some((
            extra,
            super::called_tool(input).map(|(_, args)| Value::Object(args)),
        ));
    }
    let extra = route(name)?;
    offered(name).then(|| (extra, Ok(input.clone())))
}

/// Answer a model's call of an extra tool at once, with the extra tool that
/// answered it: `None` when the call is none of them (the caller hands it
/// to the tool layer). `round`: the results of the round so far, so a skill
/// loaded earlier in the same turn counts as loaded.
pub fn answer_now(
    name: &str,
    input: &Value,
    chat: &mut Chat,
    catalog: &Catalog,
    round: &[(String, String, ToolResult)],
) -> Option<(Extra, ToolResult)> {
    let (extra, args) = routed(name, input, chat)?;
    // A subagent answers later ([`agent_args`]); the session answers the
    // memory tools from the chat's memory ([`memory_args`]).
    if matches!(extra, Extra::Agent | Extra::MemoryRead | Extra::MemoryWrite) {
        return None;
    }
    let args = match args {
        Ok(a) => a,
        Err(e) => return Some((extra, ToolResult::error(e))),
    };
    Some((
        extra,
        match extra {
            Extra::Skill => load(&args, chat, catalog, round),
            Extra::SkillRead => read(&args, chat, catalog, round),
            Extra::Agent | Extra::MemoryRead | Extra::MemoryWrite => return None,
        },
    ))
}

/// A text argument, trimmed, when given and not empty.
fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
}

/// The skill `name` is loaded in this chat: its content is in the history
/// (or a summary kept it), or an earlier call of this round loaded it.
fn loaded(chat: &Chat, name: &str, round: &[(String, String, ToolResult)]) -> bool {
    skills::block_of(&chat.history, name).is_some()
        || round.iter().any(|(_, _, r)| skills::result_holds(r, name))
}

/// The names the model may load, for a sentence.
fn offered_names(catalog: &Catalog) -> String {
    catalog
        .offered()
        .map(|s| s.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// `skill`: the skill's content, once per chat.
fn load(
    args: &Value,
    chat: &mut Chat,
    catalog: &Catalog,
    round: &[(String, String, ToolResult)],
) -> ToolResult {
    let Some(name) = text(args, "name") else {
        return ToolResult::error(format!(
            "skill needs name: one of {}",
            offered_names(catalog)
        ));
    };
    let Some(s) = catalog
        .find(name)
        .filter(|s| s.enabled && s.model_invocable)
    else {
        return ToolResult::error(format!(
            "there is no skill {name} in this chat: the skills are {}",
            offered_names(catalog)
        ));
    };
    if loaded(chat, &s.name, round) {
        return ToolResult::text(format!(
            "The skill {} is loaded already in this chat: its instructions above still apply.",
            s.name
        ));
    }
    if !chat.skills.contains(&s.name) {
        chat.skills.push(s.name.clone());
    }
    ToolResult::text(skills::activation(s, text(args, "args")))
}

/// `skill_read`: a file of a loaded skill's folder.
fn read(
    args: &Value,
    chat: &Chat,
    catalog: &Catalog,
    round: &[(String, String, ToolResult)],
) -> ToolResult {
    let Some(name) = text(args, "name") else {
        return ToolResult::error("skill_read needs name: the skill whose file to read");
    };
    let Some(s) = catalog
        .find(name)
        .filter(|s| s.enabled && s.model_invocable)
    else {
        return ToolResult::error(format!("there is no skill {name} in this chat"));
    };
    if !loaded(chat, &s.name, round) {
        return ToolResult::error(format!(
            "load the skill {} first (skill name={}), then read its files",
            s.name, s.name
        ));
    }
    match skills::read_file(s, text(args, "file").unwrap_or_default()) {
        Ok(t) => ToolResult::text(t),
        Err(e) => ToolResult::error(e),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::assistant::{AiSettings, Session, Step, ToolMode};
    use ai_core::http::{HttpError, HttpHead, HttpRequest, Transport};
    use mcp::json;
    use std::sync::{Arc, Mutex};

    #[test]
    fn extra_tool_names_never_clash_with_engine_tools() {
        for s in crate::api::specs() {
            let name = crate::agent::tool_name(s.name);
            assert!(
                !EXTRA_TOOLS.contains(&name.as_str()),
                "{} takes {name}",
                s.name
            );
            // External servers' tools will be named `mcp__<server>__<tool>`.
            assert!(!name.starts_with("mcp__"), "{}", s.name);
        }
        for n in EXTRA_TOOLS {
            assert!(!crate::assistant::ASSISTANT_TOOLS.contains(&n));
            assert_ne!(n, crate::assistant::COMMAND_TOOL);
            assert!(route(n).is_some());
        }
        assert_eq!(route("skills"), None);
    }

    /// Anthropic stream events, built from the documented event shapes (as
    /// the app's other assistant tests build them): a tool call, or text.
    fn stream(tool: Option<(&str, &str, Value)>, text: &str) -> String {
        let mut s = String::from(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"m\",\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n\n",
        );
        let stop = if let Some((id, name, input)) = tool {
            s.push_str(&format!("event: content_block_start\ndata: {}\n\n", json!({"type": "content_block_start", "index": 0, "content_block": {"type": "tool_use", "id": id, "name": name, "input": {}}})));
            s.push_str(&format!("event: content_block_delta\ndata: {}\n\n", json!({"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": input.to_string()}})));
            s.push_str("event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n");
            "tool_use"
        } else {
            s.push_str(&format!("event: content_block_start\ndata: {}\n\n", json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}})));
            s.push_str(&format!("event: content_block_delta\ndata: {}\n\n", json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}})));
            s.push_str("event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n");
            "end_turn"
        };
        s.push_str(&format!("event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"{stop}\"}},\"usage\":{{\"output_tokens\":5}}}}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"));
        s
    }

    /// Answers in turn, keeping each request's body.
    struct Script(Mutex<Vec<String>>, Mutex<Vec<Value>>);

    impl Transport for Script {
        fn send(
            &self,
            req: &HttpRequest,
            sink: &mut dyn FnMut(&[u8]) -> bool,
            _: &std::sync::atomic::AtomicBool,
        ) -> Result<HttpHead, HttpError> {
            self.1
                .lock()
                .unwrap()
                .push(serde_json::from_slice(&req.body).unwrap());
            let body = self.0.lock().unwrap().remove(0);
            sink(body.as_bytes());
            Ok(HttpHead {
                status: 200,
                headers: Vec::new(),
            })
        }
    }

    /// The tool results the last request sent back, as text.
    fn last_results(seen: &[Value]) -> Vec<String> {
        let last = seen.last().unwrap()["messages"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        last["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["type"] == "tool_result")
            .map(|c| {
                c["content"][0]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }

    /// One exchange without a window (`ask_headless`'s loop, with every
    /// tool call the session hands out run by `run_tool_headless`) in
    /// `mode`, the model calling `tool` with `input` first.
    fn exchange(mode: ToolMode, tool: &str, input: Value) -> (Vec<String>, Session) {
        exchange_in(None, mode, tool, input)
    }

    /// [`exchange`] with settings whose profile is `profile` (its `skills`
    /// folder the user's skills).
    fn exchange_in(
        profile: Option<std::path::PathBuf>,
        mode: ToolMode,
        tool: &str,
        input: Value,
    ) -> (Vec<String>, Session) {
        let mut ai =
            AiSettings::with_store(profile, Arc::new(ai_core::secrets::MemoryStore::default()));
        let mut p = ai_core::providers::presets().remove(0).provider;
        p.base_url = "http://127.0.0.1:9".into();
        p.auth = ai_core::providers::Auth::None;
        ai.providers.push(p.clone());
        ai.set_tool_mode(&p.id, mode).unwrap();
        let t = Arc::new(Script(
            Mutex::new(vec![
                stream(Some(("t1", tool, input)), ""),
                stream(None, "Done."),
            ]),
            Mutex::new(Vec::new()),
        ));
        let mut app = crate::hook::AppAutomation::new(crate::state::AppState::demo());
        let mut s = Session::new(&ai, p, t.clone(), Arc::new(|| {}));
        s.send(&mut app, "Program the plate.").unwrap();
        loop {
            match s.poll(true, &mut |_| {}) {
                Step::Tools(calls) => {
                    for (i, tc) in calls {
                        let r = crate::assistant::run_tool_headless(
                            &mut app,
                            crate::settings::PermissionMode::Auto,
                            &tc,
                        );
                        s.give(i, r);
                    }
                }
                Step::Failed(e) => panic!("{e}"),
                Step::Finished | Step::Nothing if !s.busy() => break,
                _ => {}
            }
        }
        let seen = t.1.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        (last_results(&seen), s)
    }

    #[test]
    fn extra_tools_are_routed_before_the_tool_layer() {
        // Called by its name, in the full tool mode.
        let (results, s) = exchange(
            ToolMode::Full,
            "skill",
            json!({"name": "openstation-plate"}),
        );
        assert_eq!(results.len(), 1);
        assert!(!results[0].contains("there is no tool"), "{}", results[0]);
        assert!(
            results[0].starts_with("<skill_content name=\"openstation-plate\">"),
            "{}",
            results[0]
        );
        assert_eq!(s.chat.skills, ["openstation-plate"]);
        // Through call_tool, in the deferred tool mode.
        let (results, s) = exchange(
            ToolMode::Deferred,
            "call_tool",
            json!({"name": "skill", "arguments": {"name": "openstation-reach"}}),
        );
        assert!(
            results[0].starts_with("<skill_content name=\"openstation-reach\">"),
            "{}",
            results[0]
        );
        assert_eq!(s.chat.skills, ["openstation-reach"]);
        // A skill the chat does not have: a sentence that lists them.
        let (results, _) = exchange(ToolMode::Compact, "skill", json!({"name": "nope"}));
        assert!(
            results[0].contains("there is no skill nope"),
            "{}",
            results[0]
        );
        assert!(results[0].contains("openstation-plate"), "{}", results[0]);
        // skill_read is not offered with the built-in skills alone: the tool
        // layer answers it as any unknown tool.
        let (results, _) = exchange(
            ToolMode::Full,
            "skill_read",
            json!({"name": "openstation-plate", "file": "x.md"}),
        );
        assert!(
            results[0].contains("there is no tool skill_read"),
            "{}",
            results[0]
        );
        // A skill longer than a result may be goes whole through call_tool
        // too (the exemption follows the tool that answered, not the name
        // the model called), and so does it by its name.
        let dir = std::env::temp_dir().join(format!(
            "openstation-extras-long-skill-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        std::fs::create_dir_all(dir.join("skills/big")).unwrap();
        let body = format!(
            "{}END-OF-THE-BIG-SKILL",
            "Check every target of the path before you change it.\n"
                .repeat(crate::assistant::results::RESULT_CAP / 40)
        );
        assert!(body.len() > crate::assistant::results::RESULT_CAP);
        std::fs::write(
            dir.join("skills/big/SKILL.md"),
            format!("---\nname: big\ndescription: A long skill.\n---\n{body}"),
        )
        .unwrap();
        for (mode, tool, input) in [
            (
                ToolMode::Deferred,
                "call_tool",
                json!({"name": "skill", "arguments": {"name": "big"}}),
            ),
            (ToolMode::Full, "skill", json!({"name": "big"})),
        ] {
            let (results, s) = exchange_in(Some(dir.clone()), mode, tool, input);
            assert!(
                results[0].starts_with("<skill_content name=\"big\">"),
                "{}",
                results[0].chars().take(200).collect::<String>()
            );
            assert!(results[0].contains("END-OF-THE-BIG-SKILL"), "{tool}: cut");
            assert!(
                !results[0].contains("read_more"),
                "{tool}: a read_more note"
            );
            assert!(s.chat.stash.is_empty(), "{tool}: kept for read_more");
            assert_eq!(s.chat.skills, ["big"]);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
