//! The subagent commands (M8 stage 5): list the assistant's read-only
//! helpers, ask one. Never offered to AI clients ([`crate::agent`] hides
//! `ai.*`). In the window `ai.agent.run` joins the open chat, its row in the
//! Assistant panel (the chat waits for it); without a window it runs here,
//! on a copy of the station, and prints its answer.

use super::assistcmds::with_ai;
use super::{ApiError, Args, Ctx, Outcome};
use crate::assistant::AiSettings;
use crate::assistant::agents::{self, AgentDef};

/// One line of a subagent for `ai.agent.list`: its name, where it comes
/// from, its tools, its description (short).
#[must_use]
pub fn row(d: &AgentDef) -> String {
    format!(
        "{}  {}  tools: {}  {}",
        d.name,
        d.source.word(),
        d.tools.join(", "),
        crate::assistant::short(&d.description, 100)
    )
}

/// `ai.agent.list`.
pub(super) fn list(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    with_ai(ctx, false, |ai| {
        let c = ai.agent_catalog();
        let mut rows = Vec::new();
        for d in &c.defs {
            rows.push(row(d));
            rows.extend(d.notes.iter().map(|n| format!("  note: {n}")));
        }
        rows.extend(c.problems.iter().map(|p| format!("problem: {p}")));
        let place = match ai.agents_dir() {
            Some(d) => format!("your agents folder: {}", d.display()),
            None => "settings in memory: no agents folder of yours".to_owned(),
        };
        Ok(Outcome {
            message: format!(
                "{} subagents ({place}); each reads only, on a copy of the station, at most {} at once",
                c.defs.len(),
                agents::MAX_AT_ONCE
            ),
            rows,
            reloaded: false,
        })
    })
}

/// `ai.agent.run` without a window: the subagent runs here on a copy of
/// the station (Plan mode), billed to a fresh id, and its answer is
/// printed. The window runs it in the open chat instead.
pub(super) fn run(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    super::netcmds::need_assistant(ctx)?;
    let kind = a.need("kind")?.to_owned();
    let task = a.need("task")?.to_owned();
    let id = a.text("provider").map(str::to_owned);
    let ai = match ctx.settings.as_deref() {
        Some(s) => s.ai.clone(),
        None => AiSettings::load(AiSettings::folder()),
    };
    let p = ai
        .provider(id.as_deref())
        .cloned()
        .ok_or_else(|| ApiError::new("no provider is set up (ai.provider.add)"))?;
    let transport: std::sync::Arc<dyn ai_core::http::Transport> =
        std::sync::Arc::from(ai_core::http::system());
    let mut steps = Vec::new();
    let (bill, answer) =
        agents::run_detached(ctx.app, &ai, transport, &p, &kind, &task, &mut |s| {
            steps.push(format!("step: {s}"));
        })
        .map_err(|e| ApiError::new(format!("the subagent {kind} did not finish: {e}")))?;
    let mut rows = steps;
    rows.push(String::new());
    rows.extend(answer.lines().map(str::to_owned));
    Ok(Outcome {
        message: format!(
            "subagent {kind} answered with {} (billed as {bill}; it {})",
            p.id,
            agents::ON_A_COPY
        ),
        rows,
        reloaded: false,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use crate::api::{self, Call, Ctx};
    use crate::assistant::AiSettings;
    use std::sync::Arc;

    #[test]
    fn agent_commands_list_and_refuse_in_words() {
        let dir = std::env::temp_dir().join(format!(
            "openstation-agentcmds-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        std::fs::create_dir_all(dir.join("agents")).unwrap();
        std::fs::write(
            dir.join("agents/saver.md"),
            "---\nname: saver\ndescription: Saves.\ntools: save\n---\nSave.",
        )
        .unwrap();
        let mut settings = crate::settings::Settings::in_memory();
        settings.ai = AiSettings::with_store(
            Some(dir.clone()),
            Arc::new(ai_core::secrets::MemoryStore::default()),
        );
        let mut app = crate::hook::AppAutomation::new(crate::state::AppState::demo());
        let mut run = |line: &str| {
            let mut ctx = Ctx {
                app: &mut app,
                settings: Some(&mut settings),
            };
            api::run(&mut ctx, &Call::parse(line).unwrap())
        };
        let list = run("ai.agent.list").unwrap();
        assert!(list.message.starts_with("3 subagents"), "{}", list.message);
        assert!(
            list.rows
                .iter()
                .any(|r| r.starts_with("reach-check  built in  tools: overview, find")),
            "{:?}",
            list.rows
        );
        assert!(
            list.rows
                .iter()
                .any(|r| r.starts_with("problem: saver (yours): refused: it lists the tool save")),
            "{:?}",
            list.rows
        );
        // With the assistant off, nothing is asked.
        let e = run("ai.agent.run kind=explore task=x").unwrap_err();
        assert!(!e.message.is_empty());
        // Both commands are the user's own: hidden from AI clients.
        for name in ["ai.agent.list", "ai.agent.run"] {
            assert!(crate::agent::spec_of(&crate::agent::tool_name(name)).is_none());
        }
        assert_eq!(api::find("ai.agent.list").unwrap().kind, api::CmdKind::Read);
        assert_eq!(
            api::find("ai.agent.run").unwrap().kind,
            api::CmdKind::Setting
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
