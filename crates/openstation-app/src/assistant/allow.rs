//! What the built-in assistant may change without a change card in Ask
//! mode (M8-2a7): the user's saved allow rules (`ai.allow name=`, kept in
//! `ai.json` as `"allow"`) and "Apply all in this chat" (`ai.allow
//! all=true`, for the open chat only, never saved).
//!
//! Both only turn Ask into Auto for an [`CmdKind::Edit`] command (a change
//! tried on a copy, one undo step); every other call keeps the chat's mode.
//! A rule covers a command only when [`crate::agent::allow_rule_applies`]
//! says it can (never a command that can name a file, a `File`, a
//! `Controller` or a `Setting` command), checked on every call; and Auto
//! still asks for every call that works with files, so the always-ask rule
//! beats every rule and Apply all. Rules and sources: docs/decisions.md,
//! package M8-2a7.

use crate::api::CmdKind;
use crate::settings::PermissionMode;
use std::collections::BTreeSet;

/// The rule list holds `name` (names ignore case).
#[must_use]
pub fn allowed(allow: &BTreeSet<String>, name: &str) -> bool {
    allow.iter().any(|a| a.eq_ignore_ascii_case(name))
}

/// The mode one tool call of the built-in assistant runs in: the chat's
/// `mode`, except that in Ask an [`CmdKind::Edit`] command runs as in Auto
/// when the chat applies all its changes (`apply_all`) or a rule allows it.
/// `tc` is the call as the agent layer gets it (a `call_tool` already turned
/// into the call it names).
#[must_use]
pub fn call_mode(
    mode: PermissionMode,
    allow: &BTreeSet<String>,
    apply_all: bool,
    tc: &mcp::ToolCall,
) -> PermissionMode {
    if mode != PermissionMode::Ask {
        return mode;
    }
    let Some(spec) = crate::agent::spec_of(&tc.name) else {
        return mode;
    };
    if spec.kind != CmdKind::Edit {
        return mode;
    }
    if apply_all || (crate::agent::allow_rule_applies(spec) && allowed(allow, spec.name)) {
        PermissionMode::Auto
    } else {
        mode
    }
}

/// The rows `ai.allow` lists: each rule with what its command does, and a
/// note on a rule (written into `ai.json` by hand) that covers nothing.
#[must_use]
pub fn rows(allow: &BTreeSet<String>) -> Vec<String> {
    allow
        .iter()
        .map(|name| match crate::api::find(name) {
            Some(spec) => match crate::agent::allow_refusal(spec) {
                None => format!("{} — {}", spec.name, spec.summary),
                Some(why) => format!("{name} — covers nothing: {why}"),
            },
            None => format!("{name} — covers nothing: there is no such command"),
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::agent::{self, Approval, Env, Next};
    use crate::api::Kind;
    use mcp::{Map, Value, json};

    fn tc(name: &str, args: Value) -> mcp::ToolCall {
        mcp::ToolCall {
            name: name.to_owned(),
            arguments: args.as_object().cloned().unwrap_or_default(),
            answers: Map::new(),
            can_ask: false,
            client: super::super::CLIENT.to_owned(),
        }
    }

    fn rules(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    fn create() -> mcp::ToolCall {
        tc(
            "target_create",
            json!({"name": "T_allowed", "at": "1500,0,800"}),
        )
    }

    fn align() -> mcp::ToolCall {
        tc(
            "align",
            json!({"paths": "Path_10", "to": "Table.top", "from": "wobj_plate", "offset": 50}),
        )
    }

    #[test]
    fn allowed_command_runs_without_a_card_in_ask() {
        let mut app = crate::hook::AppAutomation::new(crate::state::AppState::demo());
        let allow = rules(&["target.create"]);
        // GIVEN a rule for target.create, Ask mode, the window open.
        let mode = call_mode(PermissionMode::Ask, &allow, false, &create());
        assert_eq!(mode, PermissionMode::Auto);
        let env = Env { mode, window: true };
        // THEN it runs at once (the caller runs it: no card).
        assert!(
            matches!(
                agent::assistant_call(&mut app, &env, &create()),
                Next::Run { .. }
            ),
            "an allowed change runs"
        );
        // A change no rule covers still waits for its card.
        let mode = call_mode(PermissionMode::Ask, &allow, false, &align());
        assert_eq!(mode, PermissionMode::Ask);
        let env = Env { mode, window: true };
        assert!(matches!(
            agent::assistant_call(&mut app, &env, &align()),
            Next::Approve(Approval { files: false, .. })
        ));
        // Rules turn only Ask into Auto: Plan stays Plan.
        assert_eq!(
            call_mode(PermissionMode::Plan, &allow, true, &create()),
            PermissionMode::Plan
        );
        // Names ignore case, as the engine's do.
        assert!(allowed(&rules(&["Target.Create"]), "target.create"));
        assert_eq!(
            call_mode(
                PermissionMode::Ask,
                &rules(&["TARGET.CREATE"]),
                false,
                &create()
            ),
            PermissionMode::Auto
        );
    }

    #[test]
    fn always_ask_beats_allow_rules() {
        let mut app = crate::hook::AppAutomation::new(crate::state::AppState::demo());
        // Rules written into ai.json by hand for commands no rule can
        // cover: a file command, a controller command, a setting.
        let allow = rules(&["save", "simulate", "select", "export.program"]);
        for (call, files) in [
            (tc("save", json!({"path": "x.ostation"})), true),
            (tc("export_program", json!({"path": "x.tar"})), true),
        ] {
            for apply_all in [false, true] {
                let mode = call_mode(PermissionMode::Ask, &allow, apply_all, &call);
                assert_eq!(mode, PermissionMode::Ask, "{}", call.name);
                // And even in Auto (as a rule or Apply all would give it) a
                // file command waits for the user.
                for mode in [mode, PermissionMode::Auto] {
                    let env = Env { mode, window: true };
                    let n = agent::assistant_call(&mut app, &env, &call);
                    assert!(
                        matches!(n, Next::Approve(Approval { files: f, .. }) if f == files),
                        "{} in {mode:?}: {n:?}",
                        call.name
                    );
                }
            }
        }
        // A controller command and a setting keep the chat's mode.
        for call in [tc("simulate", json!({})), tc("select", json!({}))] {
            assert_eq!(
                call_mode(PermissionMode::Ask, &allow, true, &call),
                PermissionMode::Ask,
                "{}",
                call.name
            );
        }
        // A rule for an unknown command or a hidden one covers nothing.
        let odd = rules(&["no.such", "ai.key"]);
        assert!(rows(&odd).iter().all(|r| r.contains("covers nothing")));
        assert_eq!(
            call_mode(PermissionMode::Ask, &odd, false, &tc("ai_key", json!({}))),
            PermissionMode::Ask
        );
    }

    /// The brief's name; it covers `Setting` commands too (D15).
    #[test]
    fn allow_rules_never_cover_files_or_controllers() {
        // Every command a rule can cover is a change tried on a copy that
        // names no file and is offered to AI clients; and every Edit
        // command offered to AI clients without a file argument can be.
        let mut coverable = 0;
        for s in crate::api::specs() {
            let file_arg = s.params.iter().any(|p| p.kind == Kind::File);
            let offered = agent::spec_of(&agent::tool_name(s.name)).is_some();
            assert_eq!(
                agent::allow_rule_applies(s),
                s.kind == CmdKind::Edit && !file_arg && offered,
                "{}",
                s.name
            );
            coverable += usize::from(agent::allow_rule_applies(s));
        }
        assert!(coverable > 30, "{coverable} commands can be allowed");
        // The reasons name what the command does.
        for (name, says) in [
            ("save", "works with files"),
            ("simulate", "acts on the controller"),
            ("settings.trace", "changes a setting"),
            ("find", "only reads"),
            ("ai.key", "never offered"),
        ] {
            let spec = crate::api::find(name).unwrap();
            let why = agent::allow_refusal(spec).unwrap_or_default();
            assert!(why.contains(says), "{name}: {why}");
        }
        assert_eq!(
            agent::allow_refusal(crate::api::find("target.create").unwrap()),
            None
        );
    }
}
