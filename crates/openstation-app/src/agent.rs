//! The station's tools for AI clients (M8, ADR-013): what an MCP client
//! — and later the built-in assistant and extensions — can do in
//! OpenStation, with the user in charge.
//!
//! - **Tools** are the engine's commands ([`crate::api`]), each with a
//!   JSON Schema made from its parameters, plus `view` (a picture of the 3D
//!   view). Commands that decide what AI clients may do (`mcp.*`) are not
//!   offered.
//! - **A change is tried on a copy first** ([`crate::state::AppState::scratch`],
//!   [`changes`]): what moves, appears or goes is known before anything
//!   changes. Then the user's [`PermissionMode`] decides: Auto applies it,
//!   Plan only reports it, Ask waits for the user — a change card in the
//!   window, a question through the client, or (with neither) a preview
//!   the client applies with `apply` once the user agrees.
//! - Opening, saving, importing and exporting (files) always ask.
//! - These rules come from what each command declares it does
//!   ([`CmdKind`]): [`is_reading`], [`tried_on_copy`] and [`always_asks`].
//! - Source mode's commands (`dev.source.*`) are offered to the built-in
//!   assistant only, and only while source mode is set up
//!   ([`assistant_call`], [`source_tools`]); MCP clients and extensions
//!   never see them.
//! - **Questions**: a missing required value, or a name that names
//!   nothing ("table" when the part is `Table_1`), becomes a question for
//!   the user — through the client when it can ask, in the window, or as
//!   text for the client's model.
//! - **Resources** describe the station; **prompts** are workflows.

pub mod changes;
pub mod fuzzy;
pub mod search;

pub use changes::{Changes, Preview, Snapshot};
pub use search::{search_tools, search_tools_among};

use crate::api::{self, ApiError, Call, CmdKind, Ctx, Kind, Outcome, Param, Spec};
use crate::hook::AppAutomation;
use crate::settings::PermissionMode;
use crate::state::AppState;
use mcp::{Map, Question, ServerInfo, ToolCall, ToolReply, ToolResult, Value, json};
use station_model::scene::{ObjectKind, Pose};

/// How to work in a station: the server's instructions for the client's
/// model.
pub const PRIMER: &str = include_str!("agent/primer.md");

/// The tool that takes a picture of the 3D view.
pub const VIEW_TOOL: &str = "view";

/// Most names offered as choices in a question.
const MAX_CHOICES: usize = 40;

/// Who the server is.
#[must_use]
pub fn info() -> ServerInfo {
    ServerInfo {
        name: "openstation".to_owned(),
        title: "OpenStation".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        description: "Robot programming and simulation workbench for ABB robots (RAPID): \
                      stations, parts, targets, paths, simulation"
            .to_owned(),
        instructions: PRIMER.to_owned(),
    }
}

/// The tool name of an engine command (`target.spin` → `target_spin`).
#[must_use]
pub fn tool_name(command: &str) -> String {
    command.replace(['.', '-'], "_")
}

/// Commands no AI client may run: they decide what AI clients may do
/// (`mcp.*`), what the assistant costs and where it goes (`ai.*`), or
/// open a listener for other programs (`api.*`).
// Still a rule on the name; a candidate for a flag the command declares.
fn hidden(command: &str) -> bool {
    command.starts_with("mcp.")
        || command.starts_with("ai.")
        || command.starts_with("api.")
        // The Developer switch and the managed Python (M8-4a1): an AI client
        // never switches extensions on or downloads programs.
        || command.starts_with("dev.")
        || matches!(command, "ext.python" | "ext.mode")
        // Switching an extension on or off is the user's (M8-4a2-1). Running
        // one waits for its process, which a change tried on a copy would do
        // on the window's thread: AI clients reach extensions through their
        // own tools once those exist (package M8-4a2-2), not through these.
        || matches!(command, "ext.enable" | "ext.disable" | "ext.run" | "ext.reload")
        // The user's hooks (M8-5b2): only the user sets them.
        || command.starts_with("hook.")
}

/// A command that reads or writes files or replaces the station
/// ([`CmdKind::File`]): the user is asked in every mode, and it is not
/// tried on a copy.
#[must_use]
pub fn always_asks(spec: &Spec) -> bool {
    spec.kind == CmdKind::File
}

/// A call that names a file in an argument that takes one ([`Kind::File`])
/// of a command that is not a [`CmdKind::File`] command (`simulate log=`):
/// it writes or reads that file, so the user is asked as for a File
/// command, in every mode. Without such an argument the command keeps its
/// own rule.
#[must_use]
pub fn names_files(spec: &Spec, call: &Call) -> bool {
    spec.params
        .iter()
        .any(|p| p.kind == Kind::File && call.get(p.key).is_some_and(|v| !v.trim().is_empty()))
}

/// A command an AI client is offered that only reads
/// ([`CmdKind::Read`]): nothing is different after it, so a caller that
/// may only read can run it.
///
/// Commands that change a setting, the view or the selection, that move
/// the robot or run the program, or that work with files are not reading,
/// even though none of them is an undo step.
#[must_use]
pub fn is_reading(spec: &Spec) -> bool {
    spec.kind == CmdKind::Read && !hidden(spec.name)
}

/// The two commands that run the virtual controller without changing the
/// station, which a read-only helper may run besides the reading ones
/// ([`helper_may_run`]).
pub const HELPER_RUNS: [&str; 2] = ["simulate", "reach.check"];

/// A command a read-only helper (a subagent of the built-in assistant,
/// working on a trial copy of the station in Plan mode) may run: every
/// reading command ([`is_reading`]) and, by name, the two that run the
/// virtual controller on the copy and change nothing of the user's
/// ([`HELPER_RUNS`]: `simulate`, and `reach.check`, whose `apply=true` only
/// proposes in Plan). A call that names a file ([`names_files`]) is refused
/// all the same: a read-only run writes no file. `is_reading` itself stays
/// the kind's rule (docs/decisions.md, package M8-5b1).
#[must_use]
pub fn helper_may_run(spec: &Spec) -> bool {
    is_reading(spec) || HELPER_RUNS.contains(&spec.name)
}

/// A tool call's arguments name a file ([`names_files`]), read as the tool
/// layer reads them (argument names in any case). Arguments the tool layer
/// would refuse name none: such a call is refused there.
#[must_use]
pub fn args_name_files(spec: &Spec, args: &Map<String, Value>) -> bool {
    to_call(spec, args).is_ok_and(|c| names_files(spec, &c))
}

/// A command whose change is tried on a copy first ([`CmdKind::Edit`]):
/// what it would change is known before the user's mode decides, and it is
/// what a change card shows.
#[must_use]
pub fn tried_on_copy(spec: &Spec) -> bool {
    spec.kind == CmdKind::Edit
}

/// Commands that delete, or replace the station.
// Still a rule on the name (the kind does not say it: `open` and `save`
// are both `File`); a candidate for a flag the command declares.
fn destructive(command: &str) -> bool {
    command.contains("delete")
        || command.contains("uncall")
        || matches!(
            command,
            "open" | "recent.open" | "station.new" | "backup.restore"
            // A bundled sample in place of what is open (REL-a5).
            | "sample.open"
        )
}

/// The engine command a tool runs.
#[must_use]
pub fn spec_of(tool: &str) -> Option<&'static Spec> {
    api::specs()
        .iter()
        .find(|s| !hidden(s.name) && tool_name(s.name) == tool)
}

fn title(command: &str) -> String {
    let words = command.replace(['.', '-', '_'], " ");
    let mut c = words.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

fn kind_note(k: Kind) -> &'static str {
    match k {
        Kind::Targets => {
            " — targets: names separated by commas (* wildcards), @sel (what is selected), @all, \
             path:Name (a path's targets), wobj:Name (a work object's targets)"
        }
        Kind::Paths => {
            " — paths (a backup's routines): names separated by commas (* wildcards), @sel, @all, \
             using:Target"
        }
        Kind::Moves => " — moves: Path:1-3,5 (1-based positions), Path:*, @sel",
        Kind::Objects => {
            " — parts and work objects: names separated by commas (* wildcards), @sel, @all, \
             id:N (the one object with that id, when two share a name; display_list shows it)"
        }
        Kind::Frame => {
            " — a frame: world, wobj, own, a target, work object or part, or Part.top / \
             Part.bottom / Part.+x / Part.-x / Part.+y / Part.-y / Part.center / Part.largest"
        }
        Kind::File => " — a file path",
        Kind::Vec3 => " — [x, y, z]",
        _ => "",
    }
}

fn param_schema(p: &Param) -> Value {
    let mut v = match p.kind {
        Kind::Number => json!({"type": "number"}),
        Kind::Integer => json!({"type": "integer"}),
        Kind::Bool => json!({"type": "boolean"}),
        Kind::Choice(words) => json!({"type": "string", "enum": words}),
        Kind::Vec3 => {
            json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3})
        }
        _ => json!({"type": "string"}),
    };
    v["description"] = json!(format!("{}{}", p.help, kind_note(p.kind)));
    v
}

/// What every tool returns as structured content.
fn output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "ok": {"type": "boolean"},
            "command": {"type": "string"},
            "message": {"type": "string"},
            "rows": {"type": "array", "items": {"type": "string"}},
            "changes": {"type": "array", "items": {"type": "string"}},
            "applied": {"type": "boolean"},
            "preview": {"type": "string"}
        },
        "required": ["ok", "message"]
    })
}

fn tool_of(s: &Spec) -> Value {
    let mut props = Map::new();
    let mut required = Vec::new();
    for p in s.params {
        props.insert(p.key.to_owned(), param_schema(p));
        if p.required {
            required.push(p.key);
        }
    }
    let mut schema = json!({"type": "object", "properties": props, "additionalProperties": false});
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    let mut desc = format!("{} (OpenStation command `{}`).", s.summary, s.name);
    if always_asks(s) {
        desc.push_str(" It works with files: the user is always asked first.");
    } else if s.params.iter().any(|p| p.kind == Kind::File) {
        // `names_files`: the call that gives such an argument asks.
        desc.push_str(" Given an argument that names a file, the user is always asked first.");
    } else if tried_on_copy(s) {
        desc.push_str(
            " It changes the station (one undo step): tried on a copy first; in the user's Ask \
             mode it waits for their approval.",
        );
    }
    // The hint keeps the meaning it had before commands declared a kind:
    // neither an undo step nor a file command. It is wider than
    // `is_reading` (a `Setting` or `Controller` command carries it too);
    // narrowing it would change what AI clients are told.
    let read_only = !tried_on_copy(s) && !always_asks(s);
    json!({
        "name": tool_name(s.name),
        "title": title(s.name),
        "description": desc,
        "inputSchema": schema,
        "outputSchema": output_schema(),
        "annotations": {
            "title": title(s.name),
            "readOnlyHint": read_only,
            "destructiveHint": destructive(s.name),
            "idempotentHint": read_only,
            "openWorldHint": false
        }
    })
}

fn view_tool() -> Value {
    json!({
        "name": VIEW_TOOL,
        "title": "View the station",
        "description": "A picture (PNG) of OpenStation's 3D view — as it is, from a named side, \
                        or fitted to things — to check your work.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "view": {"type": "string", "enum": ["current", "iso", "top", "bottom", "front", "back", "left", "right"], "description": "from where (default: as it is)"},
                "fit": {"type": "string", "description": "names of things to fit in the picture, comma separated (default: as it is)"}
            },
            "additionalProperties": false
        },
        "annotations": {"title": "View the station", "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
    })
}

/// Every tool, in a fixed order: the engine's commands as `help` lists
/// them, then `view`.
#[must_use]
pub fn tools() -> Vec<Value> {
    let mut out: Vec<Value> = api::specs()
        .iter()
        .filter(|s| !hidden(s.name))
        .map(tool_of)
        .collect();
    out.push(view_tool());
    out
}

/// An argument's value as command text (lists joined with commas). Also
/// how an extension's `station.call` arguments become a call.
pub(crate) fn value_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Array(items) => items
            .iter()
            .map(value_text)
            .collect::<Option<Vec<String>>>()
            .map(|v| v.join(",")),
        Value::Null => Some(String::new()),
        Value::Object(_) => None,
    }
}

/// The engine call a tool call makes.
fn to_call(spec: &Spec, args: &Map<String, Value>) -> Result<Call, String> {
    let mut call = Call::new(spec.name);
    for (k, v) in args {
        let Some(p) = spec.params.iter().find(|p| p.key.eq_ignore_ascii_case(k)) else {
            let keys: Vec<&str> = spec.params.iter().map(|p| p.key).collect();
            return Err(if keys.is_empty() {
                format!("{} takes no arguments ({k})", tool_name(spec.name))
            } else {
                format!(
                    "{} has no argument {k} (it takes {})",
                    tool_name(spec.name),
                    keys.join(", ")
                )
            });
        };
        // A file argument names one file or folder (its schema is a
        // string): a list of several is refused here, where it is still a
        // list, rather than joined with commas into one odd name.
        if let (Kind::File, Value::Array(items)) = (p.kind, v)
            && items.len() > 1
        {
            return Err(format!(
                "{k}: give one file or folder, not a list of {}; nothing was done",
                items.len()
            ));
        }
        let text = value_text(v)
            .ok_or_else(|| format!("{k}: give a string, a number, true/false or a list"))?;
        if !text.trim().is_empty() {
            call = call.with(p.key, text);
        }
    }
    Ok(call)
}

/// What the caller needs to know about the user's side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Env {
    /// What may happen without asking.
    pub mode: PermissionMode,
    /// The OpenStation window is open: it can show cards and questions
    /// and take pictures.
    pub window: bool,
}

/// A change the user decides on (the window shows it as a card).
#[derive(Debug, Clone, PartialEq)]
pub struct Approval {
    /// The command.
    pub call: Call,
    /// What it does (tried on a copy), or the command itself for a file
    /// command.
    pub rows: Vec<String>,
    /// Where moved or new things end up.
    pub poses: Vec<Pose>,
    /// A file command (not tried on a copy).
    pub files: bool,
    /// Who asks.
    pub client: String,
}

impl Approval {
    /// What a file command's card shows below its warning: its rows, but
    /// for the plain `run <command>` row of a file command (the card shows
    /// the command already). A source-mode command's rows say what it
    /// would change: a file's lines, a new branch, a commit's files.
    #[must_use]
    pub fn detail_rows(&self) -> Vec<&str> {
        let plain = format!("run {}", self.call.to_text());
        self.rows
            .iter()
            .map(String::as_str)
            .filter(|r| *r != plain)
            .collect()
    }
}

/// What to do with a tool call.
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    /// Answer now.
    Reply(ToolReply),
    /// Run the command now (where commands are shown) and answer with
    /// what it did ([`result_of`]).
    Run {
        /// The command.
        call: Call,
        /// What it changes (tried on a copy).
        changes: Vec<String>,
    },
    /// The user decides first: a change card in the window.
    Approve(Approval),
    /// Questions for the user in the window; the call comes again with
    /// the answers in [`ToolCall::answers`].
    AskHere {
        /// The questions.
        questions: Vec<Question>,
        /// The call to make again.
        tool: ToolCall,
    },
    /// A picture of the 3D view, from a side (`current`, `iso`, `top` …)
    /// and fitted to things.
    Capture {
        /// From where.
        view: String,
        /// What to fit.
        fit: Option<String>,
    },
}

/// The answer to a tool call: what to do next.
pub fn call(app: &mut AppAutomation, env: &Env, tc: &ToolCall) -> Next {
    // With or without the window: without it the picture is drawn offscreen
    // (`render::offscreen`).
    if tc.name == VIEW_TOOL {
        return Next::Capture {
            view: tc
                .arguments
                .get("view")
                .and_then(Value::as_str)
                .unwrap_or("current")
                .to_owned(),
            fit: tc
                .arguments
                .get("fit")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned),
        };
    }
    let Some(spec) = spec_of(&tc.name) else {
        return Next::Reply(ToolReply::Unknown);
    };
    let mut call = match to_call(spec, &tc.arguments) {
        Ok(c) => c,
        Err(e) => return reply_error(e),
    };
    if let Err(why) = take_answers(&mut call, tc) {
        return Next::Reply(ToolReply::Done(said(
            &call,
            false,
            &format!("{why}; nothing was done."),
            &[],
            &[],
        )));
    }
    // The user's `tool.before` hooks, before every other rule (a question,
    // a file, a read, a change tried on a copy): one of them may stop it.
    if let Some(stopped) = tool_before(app, tc, &call) {
        return stopped;
    }
    // A required value missing: ask for it.
    let missing: Vec<Question> = spec
        .params
        .iter()
        .filter(|p| p.required && call.get(p.key).is_none_or(|v| v.trim().is_empty()))
        .map(|p| missing_question(&app.state, spec, p))
        .collect();
    if !missing.is_empty() {
        return deliver(env, tc, missing);
    }
    if always_asks(spec) || names_files(spec, &call) {
        return file_command(app, env, tc, call);
    }
    // Reading, a setting, the robot or a run: nothing to try on a copy.
    if !tried_on_copy(spec) {
        return Next::Run {
            call,
            changes: Vec::new(),
        };
    }
    // `apply` of a preview the client was given: the client's call is the
    // user's consent (headless, Ask mode without questions).
    if spec.name == "apply" && !env.window && env.mode != PermissionMode::Plan {
        return Next::Run {
            call,
            changes: Vec::new(),
        };
    }
    // Try it on a copy.
    let changes = match try_on_copy(app, &call) {
        Ok(c) => c,
        Err(e) => {
            if let Some(name) = e.unknown.as_deref()
                && let Some(q) = pick_question(&app.state, spec, &call, name)
            {
                return deliver(env, tc, vec![q]);
            }
            return Next::Reply(ToolReply::Done(said(
                &call,
                false,
                &format!("{}: {}", call.name, e.message),
                &[],
                &[],
            )));
        }
    };
    if changes.is_empty() {
        // Nothing changes (a check, a selection): run it.
        return Next::Run {
            call,
            changes: Vec::new(),
        };
    }
    decide(app, env, tc, call, changes.rows, changes.poses, false)
}

/// The `tool.before` moment of an AI client's tool call ([`crate::events`]):
/// the user's hooks run (what they ran waits for the window to show it,
/// [`crate::hooks::HookSet::take_unshown`]); a blocking hook that failed
/// stops the call, and the client is told so in a tool error. Hooks only
/// tighten: going on leaves every rule after this as it was. A trial copy
/// (a subagent's) holds no hooks, so nothing fires there.
fn tool_before(app: &mut AppAutomation, tc: &ToolCall, call: &Call) -> Option<Next> {
    let ev = crate::events::tool_before(&tc.name, &tc.client, call);
    let fired = crate::events::emit(app, None, &ev);
    app.hooks.keep_unshown(fired.ran);
    match fired.verdict {
        crate::events::Verdict::Go => None,
        crate::events::Verdict::Block { hook, why } => Some(reply_error(format!(
            "{}: stopped by the user's hook {hook}: {why}; nothing was done",
            tool_name(&call.name)
        ))),
    }
}

// ---- Source mode, for the built-in assistant only ----------------------------

/// The engine commands of source mode (M8-6a1).
const SOURCE_FAMILY: &str = "dev.source.";

/// A source-mode command by its tool name.
fn source_spec(tool: &str) -> Option<&'static Spec> {
    api::specs()
        .iter()
        .find(|s| s.name.starts_with(SOURCE_FAMILY) && tool_name(s.name) == tool)
}

/// The source-mode tools, offered to the built-in assistant when source
/// mode is set up ([`assistant_call`]); never in [`tools`], so no MCP
/// client or extension sees them.
#[must_use]
pub fn source_tools() -> Vec<Value> {
    api::specs()
        .iter()
        .filter(|s| s.name.starts_with(SOURCE_FAMILY))
        .map(|s| {
            let mut t = tool_of(s);
            let rule = if is_source_reading(s) {
                " Source mode: it only reads, and runs in every mode."
            } else if api::source_stays_in_branch(s.name) {
                " Source mode: it works in the branch's own folder only; Plan proposes it, Ask \
                 shows the user the change first, Auto applies it."
            } else {
                " Source mode: the user is always asked first; Plan does not run it."
            };
            let desc = format!("{} (OpenStation command `{}`).{rule}", s.summary, s.name);
            t["description"] = json!(desc);
            t
        })
        .collect()
}

/// A source-mode command that only reads ([`CmdKind::Read`]).
fn is_source_reading(spec: &Spec) -> bool {
    spec.kind == CmdKind::Read
}

/// The built-in assistant's tool calls: as [`call`], and besides the
/// source-mode commands while source mode is set up (for this run's
/// folders, [`crate::source::set_up`]). Their rules come from their kind:
/// a `Read` command runs in every mode; a `File` command whose every file
/// stays in the branch's own folder ([`api::source_stays_in_branch`])
/// follows the mode (Plan proposes, Ask shows its change on a card, Auto
/// applies it); every other `File` command (`init`, `delete`, `exec`)
/// keeps the rule of files: asked in every mode, not run in Plan. What a
/// change would do is worked out without changing anything
/// ([`api::source_preview`]); a refusal (a path outside the branch's
/// folder) is answered at once, and nothing is asked.
///
/// MCP clients and extensions call [`call`], which never offers these.
pub fn assistant_call(app: &mut AppAutomation, env: &Env, tc: &ToolCall) -> Next {
    let Some(spec) = source_spec(&tc.name) else {
        return call(app, env, tc);
    };
    if !crate::source::set_up(&app.source) {
        return Next::Reply(ToolReply::Unknown);
    }
    let mut call = match to_call(spec, &tc.arguments) {
        Ok(c) => c,
        Err(e) => return reply_error(e),
    };
    if let Err(why) = take_answers(&mut call, tc) {
        return Next::Reply(ToolReply::Done(said(
            &call,
            false,
            &format!("{why}; nothing was done."),
            &[],
            &[],
        )));
    }
    if let Some(stopped) = tool_before(app, tc, &call) {
        return stopped;
    }
    let missing: Vec<Question> = spec
        .params
        .iter()
        .filter(|p| p.required && call.get(p.key).is_none_or(|v| v.trim().is_empty()))
        .map(|p| missing_question(&app.state, spec, p))
        .collect();
    if !missing.is_empty() {
        return deliver(env, tc, missing);
    }
    if is_source_reading(spec) {
        return Next::Run {
            call,
            changes: Vec::new(),
        };
    }
    let follows_mode = api::source_stays_in_branch(spec.name);
    if !follows_mode && env.mode == PermissionMode::Plan {
        return Next::Reply(ToolReply::Done(said(
            &call,
            true,
            "Plan mode: not run (source mode asks the user first for it).",
            &[call.masked()],
            &[],
        )));
    }
    let rows = match api::source_preview(app, &call) {
        Ok(rows) => rows,
        Err(e) => {
            return Next::Reply(ToolReply::Done(said(
                &call,
                false,
                &format!("{}: {}", call.name, e.message),
                &[],
                &[],
            )));
        }
    };
    source_decide(env, tc, call, rows, follows_mode)
}

/// Plan, Ask or Auto for a source-mode command that changes files: Plan
/// reports it; Auto applies one that follows the mode; otherwise the user
/// decides on a card, or through the client's question. With neither, it
/// is not done (no preview is kept for `apply`: a trial copy has no
/// source folders).
fn source_decide(
    env: &Env,
    tc: &ToolCall,
    call: Call,
    rows: Vec<String>,
    follows_mode: bool,
) -> Next {
    if env.mode == PermissionMode::Plan {
        return Next::Reply(ToolReply::Done(
            said(
                &call,
                true,
                "Plan mode: not applied (the user decides). It would:",
                &[],
                &rows,
            )
            .with_structured(json!({
                "ok": true,
                "command": call.masked(),
                "message": "Plan mode: not applied",
                "changes": rows,
                "applied": false
            })),
        ));
    }
    if env.mode == PermissionMode::Auto && follows_mode {
        return Next::Run {
            call,
            changes: rows,
        };
    }
    if let Some(a) = tc.accepted("approve") {
        let yes = match a.get("approve") {
            Some(Value::String(s)) => s.eq_ignore_ascii_case("apply"),
            Some(Value::Bool(b)) => *b,
            _ => false,
        };
        return if yes {
            Next::Run {
                call,
                changes: rows,
            }
        } else {
            skipped(&call)
        };
    }
    if tc.refused("approve") {
        return skipped(&call);
    }
    if env.window {
        return Next::Approve(Approval {
            call,
            rows,
            poses: Vec::new(),
            files: true,
            client: tc.client.clone(),
        });
    }
    if tc.can_ask {
        return Next::Reply(ToolReply::Ask(vec![approve_question(tc, &call, &rows)]));
    }
    Next::Reply(ToolReply::Done(said(
        &call,
        false,
        &format!(
            "{} needs the user's approval in the OpenStation window: nothing was done. It would:",
            call.name
        ),
        &[],
        &rows,
    )))
}

/// Plan, Auto or Ask for a change known by its rows.
fn decide(
    app: &mut AppAutomation,
    env: &Env,
    tc: &ToolCall,
    call: Call,
    rows: Vec<String>,
    poses: Vec<Pose>,
    files: bool,
) -> Next {
    match env.mode {
        PermissionMode::Plan => Next::Reply(ToolReply::Done(
            said(
                &call,
                true,
                "Plan mode: not applied (the user decides). It would:",
                &[],
                &rows,
            )
            .with_structured(json!({
                "ok": true,
                "command": call.to_text(),
                "message": "Plan mode: not applied",
                "changes": rows,
                "applied": false
            })),
        )),
        PermissionMode::Auto if !files => Next::Run {
            call,
            changes: rows,
        },
        _ => {
            if let Some(a) = tc.accepted("approve") {
                let yes = match a.get("approve") {
                    Some(Value::String(s)) => s.eq_ignore_ascii_case("apply"),
                    Some(Value::Bool(b)) => *b,
                    _ => false,
                };
                return if yes {
                    Next::Run {
                        call,
                        changes: rows,
                    }
                } else {
                    skipped(&call)
                };
            }
            if tc.refused("approve") {
                return skipped(&call);
            }
            if env.window {
                return Next::Approve(Approval {
                    call,
                    rows,
                    poses,
                    files,
                    client: tc.client.clone(),
                });
            }
            if tc.can_ask {
                return Next::Reply(ToolReply::Ask(vec![approve_question(tc, &call, &rows)]));
            }
            // No way to ask: keep it for `apply`.
            let id = store_preview(app, call.clone(), rows.clone());
            Next::Reply(ToolReply::Done(
                said(
                    &call,
                    true,
                    &format!(
                        "Not applied yet: the user approves changes (Ask mode). Show the user \
                         what it would do; when they agree, call apply with id={id}. It would:"
                    ),
                    &[],
                    &rows,
                )
                .with_structured(json!({
                    "ok": true,
                    "command": call.to_text(),
                    "message": "waiting for the user's approval",
                    "changes": rows,
                    "applied": false,
                    "preview": id
                })),
            ))
        }
    }
}

fn file_command(app: &mut AppAutomation, env: &Env, tc: &ToolCall, call: Call) -> Next {
    if env.mode == PermissionMode::Plan {
        return Next::Reply(ToolReply::Done(said(
            &call,
            true,
            "Plan mode: not run (it works with files).",
            &[],
            &[call.to_text()],
        )));
    }
    let rows = vec![format!("run {}", call.to_text())];
    decide(app, env, tc, call, rows, Vec::new(), true)
}

/// The answer when the user skipped a change.
#[must_use]
pub fn skipped_result(call: &Call) -> ToolResult {
    said(
        call,
        true,
        "The user chose not to apply it; nothing changed.",
        &[],
        &[],
    )
    .with_structured(json!({
        "ok": true,
        "command": call.to_text(),
        "message": "skipped by the user",
        "applied": false
    }))
}

fn skipped(call: &Call) -> Next {
    Next::Reply(ToolReply::Done(skipped_result(call)))
}

fn reply_error(text: impl Into<String>) -> Next {
    let text = text.into();
    Next::Reply(ToolReply::Done(
        ToolResult::error(text.clone()).with_structured(json!({"ok": false, "message": text})),
    ))
}

/// Questions: through the client, in the window, or as text.
fn deliver(env: &Env, tc: &ToolCall, questions: Vec<Question>) -> Next {
    if tc.can_ask {
        return Next::Reply(ToolReply::Ask(questions));
    }
    if env.window {
        return Next::AskHere {
            questions,
            tool: tc.clone(),
        };
    }
    let mut text = String::from(
        "The user's input is needed first. Ask the user, then call again with the answer as the \
         argument:",
    );
    for q in &questions {
        text.push_str("\n- ");
        text.push_str(&q.message);
        if let Some(props) = q.schema.get("properties").and_then(Value::as_object) {
            for v in props.values() {
                if let Some(e) = v.get("enum").and_then(Value::as_array) {
                    let words: Vec<&str> = e.iter().filter_map(Value::as_str).collect();
                    text.push_str(&format!(" (one of: {})", words.join(", ")));
                }
            }
        }
    }
    reply_error(text)
}

/// Keep a change tried on a copy for `apply`: its id (`p1`, `p2` …).
pub fn store_preview(app: &mut AppAutomation, call: Call, rows: Vec<String>) -> String {
    let n = app
        .previews
        .iter()
        .filter_map(|p| p.id.strip_prefix('p').and_then(|d| d.parse::<u32>().ok()))
        .max()
        .unwrap_or(0)
        + 1;
    let id = format!("p{n}");
    app.previews.push(Preview {
        id: id.clone(),
        call,
        fingerprint: Snapshot::take(&app.state).fingerprint(),
        rows,
    });
    // A few are enough: the oldest go.
    if app.previews.len() > 32 {
        app.previews.remove(0);
    }
    id
}

/// Run a command on a copy of the station: what it changes.
///
/// # Errors
/// Why the command cannot run (nothing changed anywhere).
pub fn try_on_copy(app: &AppAutomation, call: &Call) -> Result<Changes, ApiError> {
    let before = Snapshot::take(&app.state);
    // What a copy holds is decided in one place: `AppAutomation::trial_copy`.
    let mut copy = app.trial_copy();
    let mut ctx = Ctx {
        app: &mut copy,
        settings: None,
    };
    api::run(&mut ctx, call)?;
    Ok(before.diff(&Snapshot::take(&copy.state)))
}

/// Run a command now and say what it did (headless; the window runs its
/// own way and calls [`result_of`]). The user's hooks run around it
/// ([`api::run_hooked`]): an export a hook stops is not run.
pub fn run_live(app: &mut AppAutomation, call: &Call, changes: &[String]) -> ToolResult {
    let mut ctx = Ctx {
        app,
        settings: None,
    };
    let r = api::run_hooked(&mut ctx, call);
    result_of(call, &r, changes)
}

/// A command's outcome as a tool result.
#[must_use]
pub fn result_of(call: &Call, r: &Result<Outcome, ApiError>, changes: &[String]) -> ToolResult {
    match r {
        Ok(o) => said(call, true, &o.message, &o.rows, changes).with_structured(json!({
            "ok": true,
            "command": call.to_text(),
            "message": o.message,
            "rows": o.rows,
            "changes": changes,
            "applied": !changes.is_empty()
        })),
        Err(e) => said(
            call,
            false,
            &format!("{}: {}", call.name, e.message),
            &[],
            &[],
        ),
    }
}

/// Text (and structured content) of an answer.
fn said(call: &Call, ok: bool, message: &str, rows: &[String], changes: &[String]) -> ToolResult {
    let mut text = message.to_owned();
    for r in rows {
        text.push('\n');
        text.push_str(r);
    }
    if !changes.is_empty() {
        if !rows.is_empty() || !message.ends_with(':') {
            text.push_str("\nChanges:");
        }
        for c in changes {
            text.push_str("\n- ");
            text.push_str(c);
        }
    }
    let base = if ok {
        ToolResult::text(text)
    } else {
        ToolResult::error(text)
    };
    base.with_structured(json!({
        "ok": ok,
        "command": call.to_text(),
        "message": message,
        "rows": rows,
        "changes": changes
    }))
}

/// Put the user's answers into the call (`arg:<key>` a missing value,
/// `pick:<key>:<name>` which thing a name meant).
fn take_answers(call: &mut Call, tc: &ToolCall) -> Result<(), String> {
    let keys: Vec<String> = tc.answers.keys().cloned().collect();
    for key in keys {
        if let Some(param) = key.strip_prefix("arg:") {
            if tc.refused(&key) {
                return Err(format!("the user did not give {param}"));
            }
            if let Some(v) = tc
                .accepted(&key)
                .and_then(|c| c.get(param))
                .and_then(value_text)
                .filter(|v| !v.trim().is_empty())
            {
                *call = call.clone().with(param, v);
            }
        } else if let Some(rest) = key.strip_prefix("pick:") {
            if tc.refused(&key) {
                return Err("the user did not say which thing was meant".to_owned());
            }
            let Some((param, unknown)) = rest.split_once(':') else {
                continue;
            };
            if let Some(choice) = tc
                .accepted(&key)
                .and_then(|c| c.get("choice"))
                .and_then(Value::as_str)
                && let Some(old) = call.get(param).map(str::to_owned)
            {
                let fixed: Vec<String> = old
                    .split(',')
                    .map(|e| {
                        let t = e.trim();
                        if t.eq_ignore_ascii_case(unknown) {
                            choice.to_owned()
                        } else if let Some(rest) = t
                            .get(..unknown.len())
                            .filter(|head| head.eq_ignore_ascii_case(unknown))
                            .and_then(|_| t.get(unknown.len()..))
                            .filter(|r| r.starts_with('.'))
                        {
                            format!("{choice}{rest}")
                        } else {
                            t.to_owned()
                        }
                    })
                    .collect();
                *call = call.clone().with(param, fixed.join(","));
            }
        }
    }
    Ok(())
}

/// Names the user can choose from for a value of `kind`.
fn names_for(s: &AppState, kind: Kind) -> Vec<String> {
    let objects = || {
        s.station
            .objects()
            .iter()
            .filter(|o| {
                matches!(
                    o.kind,
                    ObjectKind::Part
                        | ObjectKind::Fixture
                        | ObjectKind::Obstacle
                        | ObjectKind::WorkObject
                )
            })
            .map(|o| o.name.clone())
            .collect::<Vec<String>>()
    };
    match kind {
        Kind::Targets => match &s.cell {
            Some(c) => c.build.targets.iter().map(|t| t.name.clone()).collect(),
            None => s.station.targets().iter().map(|t| t.name.clone()).collect(),
        },
        Kind::Paths => match &s.cell {
            Some(c) => c.build.routines.iter().map(|r| r.name.clone()).collect(),
            None => s.program.paths.iter().map(|p| p.name.clone()).collect(),
        },
        Kind::Objects => objects(),
        Kind::Frame => {
            let mut v = vec!["world".to_owned()];
            if let Some(c) = &s.cell {
                v.extend(c.build.frames.iter().map(|f| f.name.clone()));
            }
            for o in s.station.objects() {
                match o.kind {
                    ObjectKind::WorkObject => v.push(o.name.clone()),
                    ObjectKind::Part | ObjectKind::Fixture | ObjectKind::Obstacle => {
                        v.push(o.name.clone());
                        v.push(format!("{}.top", o.name));
                    }
                    _ => {}
                }
            }
            v
        }
        Kind::Signals => signal_names(s),
        _ => Vec::new(),
    }
}

/// The signals of the station or the opened backup, as `io.signals` lists
/// them (a backup's EIO.cfg rows and the ones added).
fn signal_names(s: &AppState) -> Vec<String> {
    s.io.rows(s.cell.as_ref())
        .into_iter()
        .map(|r| r.name)
        .collect()
}

fn missing_question(s: &AppState, spec: &Spec, p: &Param) -> Question {
    let mut prop = match p.kind {
        Kind::Choice(words) => json!({"type": "string", "enum": words}),
        Kind::Number => json!({"type": "number"}),
        Kind::Integer => json!({"type": "integer"}),
        Kind::Bool => json!({"type": "boolean"}),
        k => {
            let names = names_for(s, k);
            if !names.is_empty() && names.len() <= MAX_CHOICES {
                json!({"type": "string", "enum": names})
            } else {
                json!({"type": "string"})
            }
        }
    };
    prop["title"] = json!(p.key);
    prop["description"] = json!(format!("{}{}", p.help, kind_note(p.kind)));
    Question {
        key: format!("arg:{}", p.key),
        message: format!("{} needs {}: {}?", title(spec.name), p.key, p.help),
        schema: json!({"type": "object", "properties": {p.key: prop}, "required": [p.key]}),
    }
}

/// "There is nothing named X: which did you mean?" — when something is
/// named like it.
fn pick_question(s: &AppState, spec: &Spec, call: &Call, unknown: &str) -> Option<Question> {
    let param = call.args.iter().rev().find(|(_, v)| {
        v.split(',').any(|e| {
            let e = e.trim();
            e.eq_ignore_ascii_case(unknown)
                || e.get(..unknown.len())
                    .is_some_and(|h| h.eq_ignore_ascii_case(unknown))
                    && e.get(unknown.len()..).is_some_and(|r| r.starts_with('.'))
        })
    })?;
    let kind = spec
        .params
        .iter()
        .find(|p| p.key.eq_ignore_ascii_case(&param.0))
        .map(|p| p.kind);
    // A signal is no thing of the station: the names offered are the
    // signal list's, ranked the same way.
    let (names, message): (Vec<String>, String) = if matches!(kind, Some(Kind::Signals)) {
        let mut found: Vec<(f64, String)> = signal_names(s)
            .into_iter()
            .map(|n| (fuzzy::score(unknown, &n), n))
            .filter(|(score, _)| *score >= fuzzy::MIN_SCORE)
            .collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        (
            found.into_iter().take(6).map(|(_, n)| n).collect(),
            format!("There is no signal named \"{unknown}\". Which did you mean?"),
        )
    } else {
        let filter = match kind {
            Some(Kind::Targets) => Some("targets"),
            Some(Kind::Paths) => Some("paths"),
            Some(Kind::Objects) => Some("parts"),
            _ => None,
        };
        (
            fuzzy::rank(s, unknown, filter)
                .iter()
                .take(6)
                .map(|c| c.name.clone())
                .collect(),
            format!("There is nothing named \"{unknown}\" in the station. Which did you mean?"),
        )
    };
    if names.is_empty() {
        return None;
    }
    Some(Question {
        key: format!("pick:{}:{unknown}", param.0),
        message,
        schema: json!({
            "type": "object",
            "properties": {"choice": {"type": "string", "enum": names, "title": "Meant", "default": names[0]}},
            "required": ["choice"]
        }),
    })
}

fn approve_question(tc: &ToolCall, call: &Call, rows: &[String]) -> Question {
    let who = if tc.client.is_empty() {
        "The AI client"
    } else {
        tc.client.as_str()
    };
    let mut msg = format!("{who} wants to run `{}`. It would:", call.to_text());
    for r in rows.iter().take(8) {
        msg.push_str("\n• ");
        msg.push_str(r);
    }
    if rows.len() > 8 {
        msg.push_str(&format!("\n… and {} more", rows.len() - 8));
    }
    Question {
        key: "approve".to_owned(),
        message: msg,
        schema: json!({
            "type": "object",
            "properties": {"approve": {"type": "string", "enum": ["Apply", "Skip"], "default": "Apply", "title": "Apply this change?"}},
            "required": ["approve"]
        }),
    }
}

// ---- Resources and prompts -------------------------------------------------

/// The resources: the station's overview, the selection, the guide and
/// the commands.
#[must_use]
pub fn resources() -> Vec<Value> {
    vec![
        json!({"uri": "openstation://station/overview", "name": "overview", "title": "The station", "description": "Robot, parts with sizes and top faces, work objects, paths, targets, the selection", "mimeType": "text/plain"}),
        json!({"uri": "openstation://guide", "name": "guide", "title": "How to work in a station", "description": "Units, frames, the way to change things, moving programs", "mimeType": "text/markdown"}),
        json!({"uri": "openstation://commands", "name": "commands", "title": "Every command", "description": "OpenStation's commands, one line each", "mimeType": "text/plain"}),
    ]
}

/// The resource templates: one thing described, one RAPID module.
#[must_use]
pub fn resource_templates() -> Vec<Value> {
    vec![
        json!({"uriTemplate": "openstation://describe/{name}", "name": "describe", "title": "One thing in detail", "description": "A part's faces and holes, a path's moves, a target's users", "mimeType": "text/plain"}),
        json!({"uriTemplate": "openstation://rapid/{module}", "name": "rapid", "title": "RAPID", "description": "The station program's RAPID (module=program) or a backup module", "mimeType": "text/plain"}),
    ]
}

/// A resource's contents.
pub fn read_resource(app: &mut AppAutomation, uri: &str) -> Option<Vec<Value>> {
    let text = |t: String, mime: &str| Some(vec![json!({"uri": uri, "mimeType": mime, "text": t})]);
    let run = |app: &mut AppAutomation, line: Call| -> Option<String> {
        let mut ctx = Ctx {
            app,
            settings: None,
        };
        api::run(&mut ctx, &line).ok().map(|o| {
            let mut s = o.message;
            for r in o.rows {
                s.push('\n');
                s.push_str(&r);
            }
            s
        })
    };
    match uri {
        "openstation://station/overview" => text(run(app, Call::new("overview"))?, "text/plain"),
        "openstation://guide" => text(PRIMER.to_owned(), "text/markdown"),
        "openstation://commands" => text(run(app, Call::new("help"))?, "text/plain"),
        _ => {
            if let Some(name) = uri.strip_prefix("openstation://describe/") {
                let name = percent_decode(name);
                return text(
                    run(app, Call::new("describe").with("name", name))?,
                    "text/plain",
                );
            }
            if let Some(m) = uri.strip_prefix("openstation://rapid/") {
                let m = percent_decode(m);
                let call = if m.eq_ignore_ascii_case("program") || app.state.cell.is_none() {
                    Call::new("rapid.read")
                } else {
                    Call::new("rapid.read").with("module", m)
                };
                let mut ctx = Ctx {
                    app,
                    settings: None,
                };
                let o = api::run(&mut ctx, &call).ok()?;
                return text(o.rows.join("\n"), "text/plain");
            }
            None
        }
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The prompts: workflows a client can start.
#[must_use]
pub fn prompts() -> Vec<Value> {
    vec![
        json!({"name": "align_program_to_fixture", "title": "Put a program on a fixture", "description": "Align a path onto a face of a part (the top by default), with an offset, then check and give the RAPID", "arguments": [
            {"name": "path", "description": "the path (a backup's routine)", "required": true},
            {"name": "fixture", "description": "the part or fixture to put it on", "required": true},
            {"name": "offset_mm", "description": "how far above the face, mm (default 0)", "required": false}
        ]}),
        json!({"name": "program_plate", "title": "Program a plate", "description": "Outline and holes of a plate's face, holes first, with the plate process", "arguments": [
            {"name": "part", "description": "the plate", "required": true}
        ]}),
        json!({"name": "check_and_fix_reach", "title": "Check reach and fix configurations", "description": "Simulate, check reach and configurations, and apply the suggestions the user approves", "arguments": []}),
        json!({"name": "write_program", "title": "Write a program", "description": "Make targets and paths for a task described in words, then give the RAPID", "arguments": [
            {"name": "task", "description": "what the robot should do", "required": true}
        ]}),
    ]
}

/// A prompt's messages.
///
/// # Errors
/// No such prompt, or a required argument missing.
pub fn get_prompt(name: &str, args: &Map<String, Value>) -> Result<Value, String> {
    let arg = |k: &str| {
        args.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let need = |k: &str| arg(k).ok_or_else(|| format!("{name} needs {k}"));
    let text = match name {
        "align_program_to_fixture" => {
            let path = need("path")?;
            let fixture = need("fixture")?;
            let offset = arg("offset_mm").unwrap_or("0");
            format!(
                "Put the robot program {path} onto the top of {fixture}, {offset} mm above the face.\n\
                 1. Call overview, then find for \"{path}\" and \"{fixture}\" to be sure which path and part are meant; if two could be meant, ask me.\n\
                 2. Call describe for both: the path's moves and work object, the part's faces (the top face frame is {fixture}.top).\n\
                 3. Call align with paths={path} to={fixture}.top offset={offset}, and from= the work object the path's targets are in (or world) so the program stays right side up. It is tried on a copy first and I approve it.\n\
                 4. Call program_check, simulate and reach_check, and tell me about anything the robot cannot reach.\n\
                 5. Show me the RAPID (rapid_read) and say what moved, by how much."
            )
        }
        "program_plate" => {
            let part = need("part")?;
            format!(
                "Program the plate {part}.\n\
                 1. Call describe for {part}: its faces and exact holes.\n\
                 2. Call plate_program for {part} (outline and holes, holes first). It is tried on a copy first and I approve it.\n\
                 3. Call simulate and reach_check; report problems.\n\
                 4. Show me the new path and its RAPID."
            )
        }
        "check_and_fix_reach" => "Check that the robot can run the program.\n\
             1. Call simulate, then reach_check.\n\
             2. If configurations are suggested, explain them and call reach_check with apply=true (I approve it). With a backup open, use autoconf for the routine.\n\
             3. Simulate again and tell me the result."
            .to_owned(),
        "write_program" => {
            let task = need("task")?;
            format!(
                "Write a robot program for this task: {task}\n\
                 1. Call overview to see the robot, parts and work objects.\n\
                 2. Plan the targets (positions in mm, the tool's Z into the surface) and the paths; ask me what is unclear.\n\
                 3. Create targets (target_create), a path (path_new) and its moves (path_add), one step at a time; I approve each change.\n\
                 4. Call program_check, simulate and reach_check.\n\
                 5. Show me the RAPID (rapid_read)."
            )
        }
        _ => return Err(format!("there is no prompt {name}")),
    };
    Ok(json!({
        "description": name,
        "messages": [{"role": "user", "content": {"type": "text", "text": text}}]
    }))
}

// ---- Allow rules of the built-in assistant (M8-2a7) --------------------------

/// Why no allow rule of the assistant (`ai.allow`) can cover a command, or
/// `None` when one can. A rule lets the assistant run the command in Ask
/// mode without a change card. It is decided by what the command declares
/// it does ([`CmdKind`]) and nothing else: only a [`CmdKind::Edit`] command
/// (tried on a copy, one undo step) can be allowed, and not one that can
/// name a file ([`Kind::File`] argument), which always asks; never a
/// `File` command (files always ask), a `Controller` command (a real
/// controller always asks), a `Setting`, or a command hidden from AI
/// clients; a `Read` command runs without asking already. Rules and
/// sources: docs/decisions.md, package M8-2a7.
#[must_use]
pub fn allow_refusal(spec: &Spec) -> Option<String> {
    let name = spec.name;
    if hidden(name) {
        return Some(format!(
            "{name} is never offered to the assistant: only you run it"
        ));
    }
    match spec.kind {
        CmdKind::Edit => spec
            .params
            .iter()
            .find(|p| p.kind == Kind::File)
            .map(|p| {
                format!(
                    "{name} can name a file ({}=): the assistant always asks for that, so no rule covers it",
                    p.key
                )
            }),
        CmdKind::Read => Some(format!(
            "{name} only reads: the assistant runs it without asking in every mode, so it needs no rule"
        )),
        CmdKind::File => Some(format!(
            "{name} works with files: the assistant always asks for it, in every mode"
        )),
        CmdKind::Controller => Some(format!(
            "{name} acts on the controller (it moves the robot or runs the program): no rule covers it, and on a real controller the assistant always asks"
        )),
        CmdKind::Setting => Some(format!(
            "{name} changes a setting, the view or the selection: no rule covers it"
        )),
    }
}

/// An allow rule can cover this command ([`allow_refusal`] has nothing to
/// say against it). Checked again on every call, so a rule written into
/// `ai.json` by hand for a command it cannot cover does nothing.
#[must_use]
pub fn allow_rule_applies(spec: &Spec) -> bool {
    allow_refusal(spec).is_none()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn tc(name: &str, args: Value) -> ToolCall {
        ToolCall {
            name: name.to_owned(),
            arguments: args.as_object().cloned().unwrap_or_default(),
            answers: Map::new(),
            can_ask: false,
            client: "test".to_owned(),
        }
    }

    #[test]
    fn every_command_is_a_tool_with_a_valid_name_and_schema() {
        let tools = tools();
        let mut seen = std::collections::HashSet::new();
        for t in &tools {
            let name = t["name"].as_str().unwrap();
            assert!(seen.insert(name.to_owned()), "{name} twice");
            assert!(
                name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
                "{name}"
            );
            assert!(name.len() <= 64);
            assert_eq!(t["inputSchema"]["type"], "object");
        }
        assert!(seen.contains("align") && seen.contains("target_spin") && seen.contains("view"));
        assert!(!seen.iter().any(|n| n.starts_with("mcp_")));
        assert_eq!(
            spec_of("path_from_targets").unwrap().name,
            "path.from-targets"
        );
    }

    /// The commands that asked in every mode when that was a list of names
    /// in this file, before commands declared a kind. A package that adds
    /// a File command adds its name here.
    const FILE_COMMANDS: [&str; 29] = [
        "open",
        "save",
        "import",
        "import.check",
        "station.new",
        "export.backup",
        "export.program",
        "export.geometry",
        "measure.export",
        "recent.list",
        "recent.open",
        "recent.clear",
        "perf.model",
        "export.package",
        "backup.create",
        "backup.verify",
        "backup.restore",
        "diagnostics.save",
        "controller.execlog.export",
        // It reads the expectations file the caller names (M4-d1b).
        "sim.expect",
        // Source mode (M8-6a1): hidden from AI clients; the built-in
        // assistant's rules for them are in `assistant_call`.
        "dev.source.init",
        "dev.source.branch",
        "dev.source.write",
        "dev.source.edit",
        "dev.source.commit",
        "dev.source.delete",
        "dev.source.abort-merge",
        "dev.source.exec",
        // It replaces the station with a bundled sample (REL-a5).
        "sample.open",
    ];

    fn spec(name: &str) -> &'static Spec {
        api::find(name).unwrap_or_else(|| panic!("there is no command {name}"))
    }

    #[test]
    fn the_file_commands_are_the_ones_that_always_ask() {
        let mut file: Vec<&str> = api::specs()
            .iter()
            .filter(|s| s.kind == CmdKind::File)
            .map(|s| s.name)
            .collect();
        file.sort_unstable();
        let mut listed = FILE_COMMANDS.to_vec();
        listed.sort_unstable();
        assert_eq!(file, listed, "the File commands");
        for s in api::specs() {
            assert_eq!(
                always_asks(s),
                FILE_COMMANDS.contains(&s.name),
                "{}",
                s.name
            );
        }
        // Each of them is the user's to decide, even in Auto, and is only
        // reported in Plan; none is tried on a copy or run.
        let mut app = AppAutomation::new(AppState::demo());
        let before = Snapshot::take(&app.state);
        for name in FILE_COMMANDS {
            let s = spec(name);
            if hidden(name) {
                // Not offered: an AI client's call names no tool.
                let auto = Env {
                    mode: PermissionMode::Auto,
                    window: true,
                };
                let n = call(&mut app, &auto, &tc(&tool_name(name), json!({})));
                assert!(
                    matches!(n, Next::Reply(ToolReply::Unknown)),
                    "{name}: {n:?}"
                );
                continue;
            }
            let args: Map<String, Value> = s
                .params
                .iter()
                .filter(|p| p.required)
                .map(|p| (p.key.to_owned(), json!("nowhere/x.ostation")))
                .collect();
            let tool = tc(&tool_name(name), Value::Object(args));
            let auto = Env {
                mode: PermissionMode::Auto,
                window: true,
            };
            let n = call(&mut app, &auto, &tool);
            assert!(
                matches!(n, Next::Approve(Approval { files: true, .. })),
                "{name} in Auto: {n:?}"
            );
            let plan = Env {
                mode: PermissionMode::Plan,
                window: true,
            };
            let n = call(&mut app, &plan, &tool);
            let Next::Reply(ToolReply::Done(r)) = n else {
                panic!("{name} in Plan: {n:?}")
            };
            assert!(!r.is_error, "{name}");
        }
        assert_eq!(Snapshot::take(&app.state), before);
        assert!(app.previews.is_empty());
    }

    #[test]
    fn a_file_card_shows_what_more_its_rows_say() {
        // A file command's card shows the command; its plain `run …` row
        // is not shown twice. A source-mode command's rows (a change's
        // lines) are shown.
        let call = Call::new("save").with("path", "x.ostation");
        let plain = Approval {
            rows: vec![format!("run {}", call.to_text())],
            call: call.clone(),
            poses: Vec::new(),
            files: true,
            client: "test".to_owned(),
        };
        assert!(plain.detail_rows().is_empty());
        let source = Approval {
            rows: vec!["write a.rs on my/x".to_owned(), "+ fn a() {}".to_owned()],
            ..plain
        };
        assert_eq!(source.detail_rows(), ["write a.rs on my/x", "+ fn a() {}"]);
    }

    #[test]
    fn import_check_always_asks_ai_clients() {
        // It changes nothing, yet it reads a file the client names: even in
        // Auto an AI client's call waits for the user, nothing is tried on
        // a copy, and the file is not read before the user says yes.
        let mut app = AppAutomation::new(AppState::demo());
        let before = Snapshot::take(&app.state);
        let s = spec("import.check");
        assert_eq!(s.kind, CmdKind::File);
        assert!(!s.edits);
        assert!(always_asks(s));
        assert!(!is_reading(s));
        assert!(!tried_on_copy(s));
        for mode in [PermissionMode::Ask, PermissionMode::Auto] {
            let env = Env { mode, window: true };
            let tool = tc(
                &tool_name("import.check"),
                json!({"path": "nowhere/assembly.step"}),
            );
            let n = call(&mut app, &env, &tool);
            assert!(
                matches!(n, Next::Approve(Approval { files: true, .. })),
                "{mode:?}: {n:?}"
            );
        }
        assert_eq!(Snapshot::take(&app.state), before);
        assert!(app.previews.is_empty());
    }

    #[test]
    fn a_run_that_writes_files_asks_ai_clients() {
        // The commands offered to AI clients that are not File commands but
        // take a file: `simulate` (its log= and report=) and `perf.orbit`
        // (its out=). The same rule holds for both.
        let with_files: Vec<&str> = api::specs()
            .iter()
            .filter(|s| {
                !hidden(s.name)
                    && s.kind != CmdKind::File
                    && s.params.iter().any(|p| p.kind == Kind::File)
            })
            .map(|s| s.name)
            .collect();
        assert_eq!(with_files, ["simulate", "perf.orbit"]);
        let orbit = tc(&tool_name("perf.orbit"), json!({"out": "orbit.json"}));
        let auto = Env {
            mode: PermissionMode::Auto,
            window: true,
        };
        let mut app = AppAutomation::new(AppState::demo());
        assert!(
            matches!(
                call(&mut app, &auto, &orbit),
                Next::Approve(Approval { files: true, .. })
            ),
            "perf.orbit out= asks"
        );
        for mode in [PermissionMode::Ask, PermissionMode::Auto] {
            let env = Env { mode, window: true };
            // A run that writes its log or its report waits for the user,
            // even in Auto, and nothing runs before.
            for args in [
                json!({"log": "runs/a.log"}),
                json!({"report": "runs/a.json"}),
            ] {
                let n = call(&mut app, &env, &tc(&tool_name("simulate"), args));
                assert!(
                    matches!(n, Next::Approve(Approval { files: true, .. })),
                    "{mode:?}: {n:?}"
                );
            }
            assert!(app.last_sim.is_none(), "nothing ran");
            // A run without files keeps the run's own rule: it runs.
            let n = call(&mut app, &env, &tc(&tool_name("simulate"), json!({})));
            assert!(matches!(n, Next::Run { .. }), "{mode:?}: {n:?}");
        }
        // Plan reports it only.
        let plan = Env {
            mode: PermissionMode::Plan,
            window: true,
        };
        let n = call(
            &mut app,
            &plan,
            &tc(&tool_name("simulate"), json!({"log": "runs/a.log"})),
        );
        assert!(matches!(n, Next::Reply(ToolReply::Done(_))), "{n:?}");
        // The tool's description says so.
        let desc = tool_of(spec("simulate"))["description"].clone();
        assert!(
            desc.as_str()
                .is_some_and(|d| d.contains("names a file, the user is always asked first")),
            "{desc}"
        );
    }

    #[test]
    fn recent_commands_always_ask() {
        // The recent files' paths can name customers or projects: even in
        // Auto an AI client's call waits for the user, and none of them
        // runs or reads the list before that.
        let mut app = AppAutomation::new(AppState::demo());
        app.recent
            .add(std::path::Path::new("customer_cell.ostation"))
            .unwrap();
        let auto = Env {
            mode: PermissionMode::Auto,
            window: true,
        };
        for (name, args) in [
            ("recent.list", json!({})),
            ("recent.open", json!({"n": 1})),
            ("recent.clear", json!({})),
        ] {
            let n = call(&mut app, &auto, &tc(&tool_name(name), args));
            let Next::Approve(Approval { files: true, .. }) = n else {
                panic!("{name} in Auto: {n:?}")
            };
            assert!(always_asks(spec(name)), "{name}");
            assert!(!is_reading(spec(name)), "{name}");
            assert!(!tried_on_copy(spec(name)), "{name}");
        }
        assert_eq!(app.recent.paths().len(), 1, "nothing ran");
        // Opening one replaces the station, as `open` does; the client is
        // told so. Listing and clearing do not.
        let hint = |name: &str| tool_of(spec(name))["annotations"]["destructiveHint"].clone();
        assert_eq!(hint("recent.open"), json!(true));
        assert_eq!(hint("open"), json!(true));
        assert_eq!(hint("recent.list"), json!(false));
        assert_eq!(hint("recent.clear"), json!(false));
    }

    #[test]
    fn reading_is_the_read_kind_among_the_commands_offered() {
        for name in [
            "help",
            "list",
            "get",
            "overview",
            "find",
            "describe",
            "program.check",
            "rapid.read",
            "measure.list",
            "display.list",
        ] {
            assert!(is_reading(spec(name)), "{name}");
        }
        // Not an undo step, but not reading either: files, settings, the
        // view, the selection, the clipboard, the robot, a run.
        for name in [
            "save",
            "export.program",
            "export.backup",
            "measure.export",
            "open",
            "settings.trace",
            "view.lines",
            "frame.work",
            "select",
            "display.global",
            "snap.mode",
            "copy",
            "measure",
            "preview",
            "simulate",
            "robot.home",
            "robot.to",
        ] {
            let s = spec(name);
            assert!(!is_reading(s), "{name}");
            assert!(!tried_on_copy(s), "{name}");
        }
        // Changes are tried on a copy: how a part is displayed is saved in
        // the station file, so hiding one is a change too.
        for name in [
            "align",
            "move",
            "undo",
            "rapid.write",
            "apply",
            "object.hide",
            "object.show",
            "display.set",
            "display.show-only",
            "target.snap",
        ] {
            let s = spec(name);
            assert!(tried_on_copy(s) && !is_reading(s), "{name}");
        }
        // The user's own switches are never offered, so never reading for
        // an AI client, whatever their kind.
        for name in [
            "ai.provider.list",
            "ai.chat.list",
            "ai.usage",
            "ai.result",
            "mcp.mode",
        ] {
            assert!(!is_reading(spec(name)), "{name}");
            assert!(spec_of(&tool_name(name)).is_none(), "{name}");
        }
        assert_eq!(spec("ai.provider.list").kind, CmdKind::Read);
        // `ai.result` writes a file the user names, as `ai.chat.export`
        // does: a setting of the user's, never a File command (AI clients
        // never see it), never Read.
        assert_eq!(spec("ai.result").kind, CmdKind::Setting);
        assert_eq!(spec("ai.result").kind, spec("ai.chat.export").kind);
        // A reading command is always one of the tools, and runs at once
        // in every mode, Plan too.
        let mut app = AppAutomation::new(AppState::demo());
        for s in api::specs().iter().filter(|s| is_reading(s)) {
            assert_eq!(spec_of(&tool_name(s.name)).map(|x| x.name), Some(s.name));
            if s.params.iter().any(|p| p.required) {
                continue;
            }
            let plan = Env {
                mode: PermissionMode::Plan,
                window: false,
            };
            let n = call(&mut app, &plan, &tc(&tool_name(s.name), json!({})));
            assert!(matches!(n, Next::Run { .. }), "{}: {n:?}", s.name);
        }
    }

    /// The user's `tool.before` hooks (M8-5b2): a blocking one stops an MCP
    /// client's call and the assistant's alike, before anything is done.
    #[test]
    fn tool_before_block_reaches_mcp_client_and_assistant() {
        use mcp::Handler as _;
        // A blocking hook that fails for target tools (a name that names
        // nothing), and one that only watches every tool.
        let hooks = vec![
            crate::hooks::Hook {
                name: "no-targets".to_owned(),
                event: crate::events::EventKind::ToolBefore,
                run: "get name=NoSuchThing".to_owned(),
                when: Some("target.*".to_owned()),
                blocks: true,
                enabled: true,
            },
            crate::hooks::Hook {
                name: "watch".to_owned(),
                event: crate::events::EventKind::ToolBefore,
                run: "find text=${tool}".to_owned(),
                when: None,
                blocks: false,
                enabled: true,
            },
        ];
        let flip = || tc("target_flip", json!({"targets": "Target_10"}));
        let auto = Env {
            mode: PermissionMode::Auto,
            window: false,
        };
        // An MCP client without a window (`--mcp --headless`).
        let mut headless = crate::mcpserve::Headless {
            app: AppAutomation::new(AppState::demo()),
            mode: PermissionMode::Auto,
        };
        headless.app.hooks.replace(hooks.clone()).unwrap();
        let before = Snapshot::take(&headless.app.state);
        let ToolReply::Done(r) = headless.call_tool(&flip()) else {
            panic!("no answer")
        };
        assert!(r.is_error, "{r:?}");
        let text = format!("{r:?}");
        assert!(
            text.contains("target_flip: stopped by the user's hook no-targets: get: "),
            "{text}"
        );
        assert_eq!(Snapshot::take(&headless.app.state), before);
        assert_eq!(headless.app.state.journal.undo_len(), 0);
        // A tool the pattern does not name goes on, and the watching
        // hook's line waits for the window.
        let ToolReply::Done(r) = headless.call_tool(&tc("overview", json!({}))) else {
            panic!("no answer")
        };
        assert!(!r.is_error, "{r:?}");
        let lines: Vec<String> = headless
            .app
            .hooks
            .take_unshown()
            .iter()
            .map(crate::events::Ran::line)
            .collect();
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("hook watch: find text=overview")),
            "{lines:?}"
        );
        // The built-in assistant (its own entry, with the source-mode
        // tools): the same stop, in Auto, before anything is tried.
        let mut app = AppAutomation::new(AppState::demo());
        app.hooks.replace(hooks).unwrap();
        let n = assistant_call(&mut app, &auto, &flip());
        let Next::Reply(ToolReply::Done(r)) = n else {
            panic!("{n:?}")
        };
        assert!(r.is_error);
        assert!(format!("{r:?}").contains("stopped by the user's hook no-targets"));
        assert_eq!(Snapshot::take(&app.state), before);
        // A hook stops even a call that would only ask (a change in Ask
        // mode with the window: a card): hooks run first.
        let ask = Env {
            mode: PermissionMode::Ask,
            window: true,
        };
        let n = call(
            &mut app,
            &ask,
            &tc("target_delete", json!({"targets": "Target_10"})),
        );
        assert!(
            matches!(&n, Next::Reply(ToolReply::Done(r)) if r.is_error),
            "{n:?}"
        );
        // Without hooks the same call goes on.
        let mut plain = AppAutomation::new(AppState::demo());
        assert!(matches!(call(&mut plain, &auto, &flip()), Next::Run { .. }));
    }

    /// The read-only rule of M8 stage 5's helpers (subagents): every
    /// reading command, and by name `simulate` and `reach.check`, which run
    /// the virtual controller on a trial copy; never a command that writes
    /// a file, a setting, the view or the station.
    #[test]
    fn is_reading_matches_the_known_lists() {
        for name in [
            "overview",
            "find",
            "describe",
            "program.check",
            "rapid.read",
            "measure.list",
        ] {
            assert!(is_reading(spec(name)), "{name}");
            assert!(helper_may_run(spec(name)), "{name}");
        }
        // `simulate` and `reach.check` are not reading (they run the virtual
        // controller; `reach.check apply=true` changes the station), but a
        // helper may run them on its copy.
        for name in HELPER_RUNS {
            assert!(!is_reading(spec(name)), "{name}");
            assert!(helper_may_run(spec(name)), "{name}");
        }
        let mut never = vec![
            "save",
            "export.program",
            "export.backup",
            "measure.export",
            "ai.usage",
            "settings.trace",
            "view.lines",
            "frame.work",
            "open",
            "align",
        ];
        // The commands of later packages, each when it exists.
        for later in [
            "controller.start",
            "collision.live",
            "display.global",
            "snap.mode",
        ] {
            if api::specs().iter().any(|s| s.name == later) {
                never.push(later);
            }
        }
        for name in never {
            assert!(!is_reading(spec(name)), "{name}");
            assert!(!helper_may_run(spec(name)), "{name}");
        }
        // Nothing hidden from AI clients, whatever its kind.
        for s in api::specs().iter().filter(|s| helper_may_run(s)) {
            assert!(spec_of(&tool_name(s.name)).is_some(), "{}", s.name);
            assert!(!always_asks(s), "{}", s.name);
        }
        // A call that names a file is refused to a helper by its runner:
        // the rule that sees it is `names_files`.
        let sim = spec("simulate");
        assert!(names_files(
            sim,
            &Call::new("simulate").with("log", "x.txt")
        ));
        assert!(!names_files(sim, &Call::new("simulate")));
    }

    #[test]
    fn a_display_change_waits_for_the_user_like_any_change() {
        // Hiding a part or changing how it is drawn is saved in the
        // station file: an AI client's call is planned, asked or applied
        // by the mode, and the user reads what it does.
        let mut app = AppAutomation::new(AppState::demo());
        let before = Snapshot::take(&app.state);
        let tools = [
            (
                tc("object_hide", json!({"objects": "Plate"})),
                "Plate: hidden",
            ),
            (
                tc(
                    "display_set",
                    json!({"objects": "Plate", "mode": "wireframe"}),
                ),
                "Plate: drawn wireframe (was shaded)",
            ),
            (
                tc("display_show_only", json!({"objects": "Table"})),
                "Plate: hidden",
            ),
        ];
        for (tool, row) in &tools {
            // Plan: reported, with what it would change; nothing applied.
            let plan = Env {
                mode: PermissionMode::Plan,
                window: false,
            };
            let n = call(&mut app, &plan, tool);
            let Next::Reply(ToolReply::Done(r)) = n else {
                panic!("{} in Plan: {n:?}", tool.name)
            };
            let s = r.structured.unwrap();
            assert_eq!(s["applied"], false, "{}", tool.name);
            assert_eq!(s["changes"], json!([row]), "{}", tool.name);
            // Ask, in the window: a change card with the same row.
            let win = Env {
                mode: PermissionMode::Ask,
                window: true,
            };
            let n = call(&mut app, &win, tool);
            let Next::Approve(a) = n else {
                panic!("{} in Ask: {n:?}", tool.name)
            };
            assert_eq!(a.rows, [(*row).to_owned()], "{}", tool.name);
            // Auto: it runs, and says what changes.
            let auto = Env {
                mode: PermissionMode::Auto,
                window: false,
            };
            let n = call(&mut app, &auto, tool);
            let Next::Run { changes, .. } = n else {
                panic!("{} in Auto: {n:?}", tool.name)
            };
            assert_eq!(changes, [(*row).to_owned()], "{}", tool.name);
        }
        // Deciding ran nothing.
        assert_eq!(Snapshot::take(&app.state), before);
        assert_eq!(app.state.journal.undo_len(), 0);
        // The global mode is a setting of the view: it runs in every mode.
        let plan = Env {
            mode: PermissionMode::Plan,
            window: false,
        };
        assert!(matches!(
            call(
                &mut app,
                &plan,
                &tc("display_global", json!({"mode": "wireframe"}))
            ),
            Next::Run { .. }
        ));
    }

    #[test]
    fn a_snapped_target_waits_for_the_user_and_the_snap_mode_does_not() {
        // `target.snap` adds a target to the station: an AI client's call
        // is tried on a copy and the user reads where the target lands.
        // `snap.mode` is the Place tool's setting: it runs.
        let mut app = AppAutomation::new(AppState::demo());
        app.state.set_robot_joint(0, f64::to_radians(-90.0));
        let before = Snapshot::take(&app.state);
        let tool = tc(
            "target_snap",
            json!({"at": [1550, -40, 730], "mode": "edge", "name": "pEdge"}),
        );
        let row = "new target pEdge at (1600.0, -100.0, 730.0)";
        let plan = Env {
            mode: PermissionMode::Plan,
            window: false,
        };
        let Next::Reply(ToolReply::Done(r)) = call(&mut app, &plan, &tool) else {
            panic!("target_snap in Plan did not answer")
        };
        let s = r.structured.unwrap();
        assert_eq!(s["applied"], false);
        assert_eq!(s["changes"], json!([row]));
        let win = Env {
            mode: PermissionMode::Ask,
            window: true,
        };
        let Next::Approve(a) = call(&mut app, &win, &tool) else {
            panic!("target_snap in Ask did not ask")
        };
        assert_eq!(a.rows, [row.to_owned()]);
        // The card shows where it would land.
        assert_eq!(a.poses.len(), 1);
        assert_eq!(
            a.poses[0].translation,
            glam::DVec3::new(1600.0, -100.0, 730.0)
        );
        // Deciding placed nothing.
        assert_eq!(Snapshot::take(&app.state), before);
        assert_eq!(app.state.journal.undo_len(), 0);
        // The snap mode: a setting, run in every mode.
        assert!(matches!(
            call(&mut app, &plan, &tc("snap_mode", json!({"mode": "vertex"}))),
            Next::Run { .. }
        ));
    }

    #[test]
    fn an_apply_is_tried_on_a_copy_that_holds_the_kept_previews() {
        // `apply` is a change like any other, so in Plan mode (and in the
        // window) it is tried on a copy first. The copy must hold the
        // preview it applies, or the user would be told there is none.
        let mut app = AppAutomation::new(AppState::demo());
        let ask = Env {
            mode: PermissionMode::Ask,
            window: false,
        };
        let n = call(
            &mut app,
            &ask,
            &tc("move", json!({"paths": "Path_10", "d": [0, 0, 50]})),
        );
        let Next::Reply(ToolReply::Done(r)) = n else {
            panic!("{n:?}")
        };
        assert_eq!(r.structured.unwrap()["preview"], "p1");
        let before = Snapshot::take(&app.state);
        let plan = Env {
            mode: PermissionMode::Plan,
            window: false,
        };
        let n = call(&mut app, &plan, &tc("apply", json!({"id": "p1"})));
        let Next::Reply(ToolReply::Done(r)) = n else {
            panic!("{n:?}")
        };
        assert!(!r.is_error, "{r:?}");
        let s = r.structured.unwrap();
        assert_eq!(s["applied"], false);
        let changes = s["changes"].as_array().unwrap();
        assert!(
            changes[0]
                .as_str()
                .unwrap()
                .contains("move by (0.0, 0.0, 50.0) mm"),
            "{changes:?}"
        );
        // Trying it applied nothing, and the preview is still kept.
        assert_eq!(Snapshot::take(&app.state), before);
        assert_eq!(app.previews.len(), 1);
    }

    #[test]
    fn a_display_change_to_one_of_two_parts_with_one_name_is_not_run_unasked() {
        // Two parts may have one name. Hiding the first of them is a change
        // the user is asked about, like hiding any part (comparing by name
        // alone saw only the second, so the call ran as if nothing changed).
        use station_model::scene::{ObjectKind, Pose};
        let mut app = AppAutomation::new(AppState::demo());
        let first = app.state.object_by_name("Plate").unwrap();
        let second = app
            .state
            .station
            .add_object("Plate", ObjectKind::Part, Pose::IDENTITY, None)
            .unwrap();
        for id in [first, second] {
            app.state.selected = Some(id);
            let tool = tc("object_hide", json!({"objects": "@sel"}));
            let plan = Env {
                mode: PermissionMode::Plan,
                window: false,
            };
            let n = call(&mut app, &plan, &tool);
            let Next::Reply(ToolReply::Done(r)) = n else {
                panic!("object_hide in Plan: {n:?}")
            };
            let s = r.structured.unwrap();
            assert_eq!(s["applied"], false, "{id:?}");
            assert_eq!(s["changes"], json!(["Plate: hidden"]), "{id:?}");
            let ask = Env {
                mode: PermissionMode::Ask,
                window: true,
            };
            let n = call(&mut app, &ask, &tool);
            let Next::Approve(a) = n else {
                panic!("object_hide in Ask: {n:?}")
            };
            assert_eq!(a.rows, ["Plate: hidden".to_owned()], "{id:?}");
            // Nothing was hidden by asking.
            let shown = |id| app.state.station.object(id).map(|o| o.display.visible);
            assert_eq!((shown(first), shown(second)), (Some(true), Some(true)));
        }
    }

    #[test]
    fn tools_are_described_as_before_commands_declared_a_kind() {
        // What a client is told about each tool, worked out the old way
        // (the `edits` flag and the list of file commands).
        let mut seen = 0;
        for s in api::specs().iter().filter(|s| !hidden(s.name)) {
            let files = FILE_COMMANDS.contains(&s.name);
            let changes = s.edits && !files;
            let read_only = !s.edits && !files;
            let n = s.name;
            assert_eq!(tried_on_copy(s), changes, "{n}: tried on a copy");
            let t = tool_of(s);
            assert_eq!(
                t["annotations"]["readOnlyHint"], read_only,
                "{n}: readOnlyHint"
            );
            assert_eq!(
                t["annotations"]["idempotentHint"], read_only,
                "{n}: idempotentHint"
            );
            let d = t["description"].as_str().unwrap();
            assert_eq!(d.contains("It works with files"), files, "{n}: {d}");
            assert_eq!(d.contains("tried on a copy first"), changes, "{n}: {d}");
            seen += 1;
        }
        assert!(seen > 60, "{seen} tools");
    }

    #[test]
    fn modes_decide_and_names_become_questions() {
        let mut app = AppAutomation::new(AppState::demo());
        let auto = Env {
            mode: PermissionMode::Auto,
            window: false,
        };
        // A read command runs.
        assert!(matches!(
            call(&mut app, &auto, &tc("overview", json!({}))),
            Next::Run { .. }
        ));
        // A change in Auto mode runs, with what it changes.
        let n = call(
            &mut app,
            &auto,
            &tc("move", json!({"paths": "Path_10", "d": [0, 0, 50]})),
        );
        let Next::Run { call: c, changes } = n else {
            panic!("{n:?}")
        };
        assert_eq!(c.get("d"), Some("0,0,50"));
        assert!(
            changes[0].contains("move by (0.0, 0.0, 50.0) mm"),
            "{changes:?}"
        );
        // Plan: reported only.
        let plan = Env {
            mode: PermissionMode::Plan,
            window: false,
        };
        let n = call(
            &mut app,
            &plan,
            &tc("move", json!({"paths": "Path_10", "d": [0, 0, 50]})),
        );
        let Next::Reply(ToolReply::Done(r)) = n else {
            panic!()
        };
        assert_eq!(r.structured.unwrap()["applied"], false);
        // Ask, no window, no questions: a preview for `apply`.
        let ask = Env {
            mode: PermissionMode::Ask,
            window: false,
        };
        let n = call(
            &mut app,
            &ask,
            &tc("move", json!({"paths": "Path_10", "d": [0, 0, 50]})),
        );
        let Next::Reply(ToolReply::Done(r)) = n else {
            panic!()
        };
        assert_eq!(r.structured.unwrap()["preview"], "p1");
        assert_eq!(app.previews.len(), 1);
        // Ask with a client that can ask: an approval question; the answer
        // runs it.
        let mut t = tc("move", json!({"paths": "Path_10", "d": [0, 0, 50]}));
        t.can_ask = true;
        let Next::Reply(ToolReply::Ask(q)) = call(&mut app, &ask, &t) else {
            panic!()
        };
        assert_eq!(q[0].key, "approve");
        t.answers.insert(
            "approve".into(),
            json!({"action": "accept", "content": {"approve": "Apply"}}),
        );
        assert!(matches!(call(&mut app, &ask, &t), Next::Run { .. }));
        // In the window: a change card.
        let win = Env {
            mode: PermissionMode::Ask,
            window: true,
        };
        assert!(matches!(
            call(
                &mut app,
                &win,
                &tc("move", json!({"paths": "Path_10", "d": [0, 0, 50]}))
            ),
            Next::Approve(_)
        ));
        // A name like a thing becomes "which did you mean?"; the answer
        // fixes the call (and keeps the face).
        let mut t = tc(
            "align",
            json!({"paths": "Path_10", "to": "tabel.top", "offset": 50}),
        );
        t.can_ask = true;
        let Next::Reply(ToolReply::Ask(q)) = call(&mut app, &auto, &t) else {
            panic!()
        };
        assert_eq!(q[0].key, "pick:to:tabel");
        assert_eq!(q[0].schema["properties"]["choice"]["enum"][0], "Table");
        t.answers.insert(
            q[0].key.clone(),
            json!({"action": "accept", "content": {"choice": "Table"}}),
        );
        let Next::Run { call: c, .. } = call(&mut app, &auto, &t) else {
            panic!()
        };
        assert_eq!(c.get("to"), Some("Table.top"));
        // A missing required value: asked (here as text: no client
        // questions, no window).
        let n = call(&mut app, &auto, &tc("align", json!({"paths": "Path_10"})));
        let Next::Reply(ToolReply::Done(r)) = n else {
            panic!()
        };
        assert!(r.is_error);
        // Files always ask; view is a picture with or without the window;
        // unknown tools are unknown.
        assert!(matches!(
            call(&mut app, &win, &tc("save", json!({"path": "x.ostation"}))),
            Next::Approve(Approval { files: true, .. })
        ));
        let auto_win = Env {
            mode: PermissionMode::Auto,
            window: true,
        };
        assert!(matches!(
            call(
                &mut app,
                &auto_win,
                &tc("save", json!({"path": "x.ostation"}))
            ),
            Next::Approve(_)
        ));
        assert!(matches!(
            call(&mut app, &auto, &tc("view", json!({}))),
            Next::Capture { view, fit: None } if view == "current"
        ));
        assert!(matches!(
            call(&mut app, &auto_win, &tc("view", json!({"view": "top"}))),
            Next::Capture { .. }
        ));
        assert!(matches!(
            call(&mut app, &auto, &tc("nope", json!({}))),
            Next::Reply(ToolReply::Unknown)
        ));
        assert!(matches!(
            call(&mut app, &auto, &tc("mcp_serve", json!({}))),
            Next::Reply(ToolReply::Unknown)
        ));
    }

    #[test]
    fn resources_and_prompts() {
        let mut app = AppAutomation::new(AppState::demo());
        let o = read_resource(&mut app, "openstation://station/overview").unwrap();
        assert!(o[0]["text"].as_str().unwrap().contains("Table"));
        let d = read_resource(&mut app, "openstation://describe/Table").unwrap();
        assert!(d[0]["text"].as_str().unwrap().contains("Table.top"));
        assert!(read_resource(&mut app, "openstation://rapid/program").is_some());
        assert!(read_resource(&mut app, "openstation://nothing").is_none());
        assert_eq!(percent_decode("Path%5F10"), "Path_10");
        let p = get_prompt(
            "align_program_to_fixture",
            json!({"path": "Path_10", "fixture": "Table", "offset_mm": "50"})
                .as_object()
                .unwrap(),
        )
        .unwrap();
        assert!(
            p["messages"][0]["content"]["text"]
                .as_str()
                .unwrap()
                .contains("Table.top offset=50")
        );
        assert!(get_prompt("align_program_to_fixture", &Map::new()).is_err());
        assert_eq!(prompts().len(), 4);
    }

    /// A scratch folder with the synthetic sample backup in it.
    fn sample_backup(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation_agent_{tag}_{}_{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let cell = dir.join("Cell");
        crate::imported::write_sample_backup(&cell).unwrap();
        cell
    }

    /// The demo station, or the sample backup opened, with `setup` run.
    fn app_with(backup: Option<&std::path::Path>, setup: &[&str]) -> AppAutomation {
        let mut app = AppAutomation::new(AppState::demo());
        let mut lines: Vec<String> = Vec::new();
        if let Some(b) = backup {
            lines.push(format!("open path=\"{}\"", b.display()));
        }
        lines.extend(setup.iter().map(|s| (*s).to_owned()));
        for line in lines {
            let mut ctx = Ctx {
                app: &mut app,
                settings: None,
            };
            api::run(&mut ctx, &Call::parse(&line).unwrap())
                .unwrap_or_else(|e| panic!("setup {line}: {e}"));
        }
        app
    }

    /// An AI client's change to the simulated I/O is a change like any
    /// other: refused in Plan mode with nothing changed, asked in Ask mode
    /// in the window (before, the snapshot held no I/O, the change looked
    /// like nothing and ran at once in every mode).
    #[test]
    fn simulated_io_changes_are_asked_in_ask_mode_and_refused_in_plan() {
        let cell = sample_backup("io_plan");
        let cases: [(bool, &[&str], &str, Value); 4] = [
            (
                false,
                &[],
                "io.signal.add",
                json!({"names": "doLamp", "type": "do"}),
            ),
            (
                false,
                &["io.signal.add names=diStart type=di"],
                "io.at",
                json!({"t": 0.5, "signal": "diStart", "value": 1}),
            ),
            (false, &[], "io.answer", json!({"s": 2})),
            (true, &[], "io.answer", json!({"s": 2})),
        ];
        for (backup, setup, command, args) in cases {
            let what = format!("{command} (backup {backup})");
            let mut app = app_with(backup.then_some(cell.as_path()), setup);
            let before = Snapshot::take(&app.state);
            let tool = tc(&tool_name(command), args);
            // Plan: not applied, nothing changed.
            let plan = Env {
                mode: PermissionMode::Plan,
                window: true,
            };
            let n = call(&mut app, &plan, &tool);
            let Next::Reply(ToolReply::Done(r)) = n else {
                panic!("{what} in Plan: {n:?}")
            };
            let text = serde_json::to_string(&r.content).unwrap();
            assert!(text.contains("Plan mode: not applied"), "{what}: {text}");
            assert_eq!(Snapshot::take(&app.state), before, "{what}");
            // Ask, in the window: a change card with what it changes.
            let ask = Env {
                mode: PermissionMode::Ask,
                window: true,
            };
            let n = call(&mut app, &ask, &tool);
            let Next::Approve(a) = n else {
                panic!("{what} in Ask: {n:?}")
            };
            assert!(!a.rows.is_empty(), "{what}");
            assert_eq!(Snapshot::take(&app.state), before, "{what}");
        }
        let _ = std::fs::remove_dir_all(cell.parent().unwrap());
    }

    /// A misspelt signal becomes "which did you mean?" with the signal
    /// list's close names (the station's things are not offered), and the
    /// answer fixes the call; a missing signal is asked with the list.
    #[test]
    fn a_misspelt_signal_becomes_a_question_with_the_signal_list() {
        let mut app = app_with(
            None,
            &["io.signal.add names=diArcOk,doTorchOn,diPartPresent type=di"],
        );
        let auto = Env {
            mode: PermissionMode::Auto,
            window: false,
        };
        let mut t = tc(
            &tool_name("io.signal.edit"),
            json!({"names": "diArkOk", "initial": 1}),
        );
        t.can_ask = true;
        let n = call(&mut app, &auto, &t);
        let Next::Reply(ToolReply::Ask(q)) = n else {
            panic!("no question: {n:?}")
        };
        assert_eq!(q[0].key, "pick:names:diArkOk");
        assert!(q[0].message.contains("no signal"), "{}", q[0].message);
        let offered = &q[0].schema["properties"]["choice"]["enum"];
        assert_eq!(offered[0], "diArcOk", "{offered}");
        let offered: Vec<&str> = offered
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(!offered.contains(&"Table"), "{offered:?}");
        t.answers.insert(
            q[0].key.clone(),
            json!({"action": "accept", "content": {"choice": "diArcOk"}}),
        );
        let n = call(&mut app, &auto, &t);
        let Next::Run { call: fixed, .. } = n else {
            panic!("not run after the answer: {n:?}")
        };
        assert_eq!(fixed.get("names"), Some("diArcOk"));
        // A signal missing: the question lists the signals.
        let names = names_for(&app.state, Kind::Signals);
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(names.iter().any(|n| n == "doTorchOn"), "{names:?}");
    }

    /// The Edit commands whose change a snapshot cannot see on its own, each
    /// with the reason. Every other Edit command has sample arguments below
    /// whose change the snapshot must see: a command or a model field added
    /// later that the snapshot misses fails here instead of running unasked.
    const UNSEEN_EDITS: [(&str, &str); 3] = [
        (
            "autoconf",
            "without apply=true it only lists; the sample backup's routines have no \
             configuration to change",
        ),
        // The extensions' commands (M8-4a2-1): what they change is the
        // extension's, run with a real Python in tests/ext_runtime.rs.
        (
            "ext.reload",
            "it starts extension processes again; it changes no station itself",
        ),
        (
            "ext.run",
            "it runs a Python extension's command; here there is no extension (and no Python)",
        ),
    ];

    #[test]
    fn every_edit_command_changes_something_the_snapshot_sees() {
        let cell = sample_backup("edits");
        let backup_target = {
            let app = app_with(Some(&cell), &[]);
            app.state.cell.as_ref().unwrap().build.targets[0]
                .name
                .clone()
        };
        let conf = format!("target.conf targets={backup_target} conf=0,-1,0,1");
        // (on the backup, setup, the command)
        let cases: Vec<(bool, Vec<&str>, &str)> = vec![
            (false, vec!["move targets=Target_10 d=0,0,10"], "undo"),
            (
                false,
                vec!["move targets=Target_10 d=0,0,10", "undo"],
                "redo",
            ),
            (false, vec![], "station.robotware version=7.10"),
            (false, vec![], "move targets=Target_10 d=0,0,10"),
            (false, vec![], "place targets=Target_10 at=100,200,300"),
            (
                false,
                vec![],
                "align targets=Target_10 to=wobj_plate offset=50",
            ),
            (false, vec![], "target.create at=100,0,0"),
            (false, vec![], "target.snap at=0,0,3000 mode=free"),
            (false, vec![], "target.flip targets=Target_10"),
            (false, vec![], "target.spin targets=Target_10 deg=30"),
            (false, vec![], "target.standoff targets=Target_10 mm=5"),
            (false, vec![], "target.delete targets=Target_10 moves=true"),
            (true, vec![], conf.as_str()),
            (false, vec![], "path.new name=P2"),
            (false, vec![], "path.add path=Path_10 target=Target_10"),
            (false, vec![], "path.teach path=Path_10"),
            (false, vec![], "path.repeat path=Path_10 count_a=2"),
            (false, vec![], "path.duplicate path=Path_10 targets=same"),
            (false, vec![], "path.reverse paths=Path_10"),
            (false, vec![], "path.delete paths=Path_10"),
            (false, vec![], "path.uncall paths=Path_10"),
            (false, vec![], "plate.program part=Plate"),
            (
                false,
                vec!["path.new name=P2"],
                "steps.move path=Path_10 steps=1 to=P2",
            ),
            (
                false,
                vec!["path.new name=P2"],
                "moves.move moves=Path_10:1 to=P2",
            ),
            (false, vec![], "rename name=Target_10 to=T_new"),
            (false, vec!["copy targets=Target_10"], "paste"),
            (false, vec![], "path.rename path=Path_10 name=P_new"),
            (false, vec![], "path.main paths=Path_10 on=false"),
            (
                false,
                vec!["path.new name=P2", "path.main paths=P2 on=true"],
                "path.order paths=P2 up=true",
            ),
            (
                false,
                vec!["path.new name=P2"],
                "path.call from=Path_10 to=P2",
            ),
            (false, vec![], "path.orient paths=Path_10"),
            (
                false,
                vec![],
                "path.from-targets targets=Target_10,Target_20",
            ),
            (false, vec![], "moves.set moves=Path_10:1 speed=v123"),
            (false, vec![], "moves.delete moves=Path_10:1"),
            (false, vec![], "shape kind=box size=10,10,10"),
            (false, vec![], "workobject.create at=0,0,0"),
            (false, vec![], "object.hide objects=Plate"),
            (false, vec!["object.hide objects=Plate"], "object.show"),
            (false, vec![], "display.set objects=Plate mode=wireframe"),
            (false, vec![], "display.show-only objects=Plate"),
            (false, vec![], "object.delete objects=Plate"),
            (false, vec![], "program.sync"),
            (false, vec![], "program.runs from=code"),
            (false, vec![], "scale objects=Plate factor=2"),
            (
                false,
                vec![],
                "rapid.write text=\"MODULE Probe PROC main() ENDPROC ENDMODULE\"",
            ),
            (false, vec![], "collision.matrix clearance=5"),
            (false, vec![], "io.signal.add names=doLamp type=do"),
            (
                false,
                vec!["io.signal.add names=doLamp type=do"],
                "io.signal.edit names=doLamp initial=1",
            ),
            (
                false,
                vec!["io.signal.add names=doLamp type=do"],
                "io.signal.delete names=doLamp",
            ),
            (
                false,
                vec!["io.signal.add names=diStart type=di"],
                "io.at t=0.5 signal=diStart value=1",
            ),
            (
                false,
                vec![
                    "io.signal.add names=doLamp type=do",
                    "io.signal.add names=diStart type=di",
                ],
                "io.react when=doLamp becomes=1 signal=diStart value=1",
            ),
            (
                false,
                vec![
                    "io.signal.add names=diStart type=di",
                    "io.at t=0.5 signal=diStart value=1",
                ],
                "io.rule.delete ids=1",
            ),
            (false, vec![], "io.answer s=2"),
            (true, vec![], "io.answer s=2"),
        ];
        let mut seen: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        for (backup, setup, line) in &cases {
            let app = app_with(backup.then_some(cell.as_path()), setup);
            let call = Call::parse(line).unwrap();
            let before = Snapshot::take(&app.state);
            let changes = try_on_copy(&app, &call)
                .unwrap_or_else(|e| panic!("{line} (backup {backup}): {}", e.message));
            assert!(
                !changes.is_empty(),
                "{line} (backup {backup}): the snapshot sees no change"
            );
            assert_eq!(Snapshot::take(&app.state), before, "{line}");
            seen.insert(spec(&call.name).name);
        }
        // `apply` makes a previewed change: the preview's change is seen.
        let mut app = app_with(None, &[]);
        let id = store_preview(
            &mut app,
            Call::parse("move targets=Target_10 d=0,0,5").unwrap(),
            Vec::new(),
        );
        let changes = try_on_copy(&app, &Call::new("apply").with("id", &id)).unwrap();
        assert!(!changes.is_empty(), "apply");
        seen.insert("apply");
        // `reach.check apply=true` rewrites the configurations pinned to
        // station targets: a pin on Target_10 the reach walk corrects (the
        // first of the other selectors it gives a suggestion for).
        let mut app = app_with(None, &[]);
        let t10 = app.state.target_by_name("Target_10").unwrap();
        let wrong = (0..8).find_map(|cfx| {
            let mut s = app.state.scratch();
            let pin = kine::ik::ConfData {
                cfx,
                ..kine::ik::ConfData::default()
            };
            s.program.confs.insert(t10, pin);
            let report = crate::reach::check_station(&s, None).ok()?;
            (!report.suggestions().is_empty()).then_some(pin)
        });
        let wrong = wrong.expect("a pin on Target_10 the reach check corrects");
        app.state.program.confs.insert(t10, wrong);
        let line = "reach.check apply=true";
        let before = Snapshot::take(&app.state);
        let changes = try_on_copy(&app, &Call::parse(line).unwrap()).unwrap();
        assert!(
            changes
                .rows
                .iter()
                .any(|r| r.starts_with("target Target_10: configuration ")),
            "{line}: {:?}",
            changes.rows
        );
        assert_eq!(Snapshot::take(&app.state), before, "{line}");
        seen.insert("reach.check");
        // Every Edit command is covered, or listed with its reason.
        for s in api::specs().iter().filter(|s| s.kind == CmdKind::Edit) {
            let listed = UNSEEN_EDITS.iter().any(|(n, _)| *n == s.name);
            assert!(
                seen.contains(s.name) != listed,
                "{}: give it sample arguments whose change the snapshot sees, or list it in \
                 UNSEEN_EDITS with the reason (not both)",
                s.name
            );
        }
        let _ = std::fs::remove_dir_all(cell.parent().unwrap());
    }
}
