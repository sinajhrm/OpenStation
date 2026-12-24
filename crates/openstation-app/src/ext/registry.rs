//! What the extensions contribute, as they report it when they start (the
//! answer to `initialize`), checked before anything of it is used: their
//! commands (`x.<extension>.<name>`, with arguments of the engine's kinds),
//! ribbon buttons, menu items, panels, event handlers and tests.
//!
//! A bad entry is left out and said why ([`Contributions::problems`]); the
//! rest of the extension loads. The rules follow the engine's: command names
//! are lowercase letters in words joined by `-` (no digits, as engine names),
//! the whole `x.<extension>.<name>` at most [`MAX_COMMAND_NAME`] characters,
//! and its tool name (what AI clients see, `.` and `-` turned into `_`) must
//! differ from every other command's, the engine's and other extensions';
//! argument keys are names Python can take as keyword arguments (not one of
//! its keywords).
//!
//! The full story: docs/decisions.md, package M8-4a2-1.

use super::source::{Access, ExtSource};
use crate::api::CmdKind;
use serde_json::Value;
use std::path::PathBuf;

/// The longest command name of an extension, `x.` and the extension's name
/// included.
// ASSUMPTION: an OpenStation choice, so that the tool name stays short for
// AI clients; no provider's limit was read for it (docs/decisions.md,
// package M8-4a2-1).
pub const MAX_COMMAND_NAME: usize = 64;

/// The kinds of a command's arguments (the engine's, by their words).
pub const PARAM_KINDS: [&str; 12] = [
    "number", "integer", "bool", "text", "vec3", "choice", "targets", "paths", "moves", "objects",
    "frame", "file",
];

/// The ribbon tabs a button may go to.
pub const RIBBON_TABS: [&str; 8] = [
    "home",
    "geometry",
    "simulation",
    "controller",
    "code",
    "ai",
    "view",
    "developer",
];

/// The icons a button may name (each maps to a picture the window has;
/// `extension` is the default).
pub const ICONS: [&str; 20] = [
    "extension",
    "target",
    "path",
    "frame",
    "measure",
    "box",
    "cylinder",
    "sphere",
    "check",
    "code",
    "tool",
    "gear",
    "play",
    "io",
    "find",
    "align",
    "move",
    "rotate",
    "snap",
    "collision",
];

/// The right-click menus an item may go to.
pub const MENU_KINDS: [&str; 6] = ["path", "move", "target", "wobj", "part", "module"];

/// The kinds of a panel's fields.
pub const FIELD_KINDS: [&str; 7] = [
    "number", "text", "choice", "check", "pick", "table", "button",
];

/// What a pick field picks in 3D.
pub const PICK_KINDS: [&str; 4] = ["target", "part", "face", "point"];

/// Python's keywords, which cannot be keyword argument names (the Python
/// 3.15 reference, "Lexical analysis", the hard keywords; the soft ones are
/// allowed as names).
pub const PYTHON_KEYWORDS: [&str; 35] = [
    "False", "await", "else", "import", "pass", "None", "break", "except", "in", "raise", "True",
    "class", "finally", "is", "return", "and", "continue", "for", "lambda", "try", "as", "def",
    "from", "nonlocal", "while", "assert", "del", "global", "not", "with", "async", "elif", "if",
    "or", "yield",
];

/// The kind of value an argument of an extension's command takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DynKind {
    /// A number (arithmetic allowed).
    Number,
    /// A whole number (arithmetic allowed).
    Integer,
    /// true or false.
    Bool,
    /// Free text.
    Text,
    /// `x,y,z`.
    Vec3,
    /// One of these words.
    Choice(Vec<String>),
    /// Targets (names, `@sel`, `@all`, patterns).
    Targets,
    /// Paths (a backup's routines).
    Paths,
    /// Moves.
    Moves,
    /// Parts and work objects.
    Objects,
    /// A frame.
    Frame,
    /// A file or folder.
    File,
}

impl DynKind {
    /// The kind's word (as in the contributions).
    #[must_use]
    pub fn id(&self) -> &'static str {
        match self {
            Self::Number => "number",
            Self::Integer => "integer",
            Self::Bool => "bool",
            Self::Text => "text",
            Self::Vec3 => "vec3",
            Self::Choice(_) => "choice",
            Self::Targets => "targets",
            Self::Paths => "paths",
            Self::Moves => "moves",
            Self::Objects => "objects",
            Self::Frame => "frame",
            Self::File => "file",
        }
    }

    /// What it takes, for `help` (as the engine's kinds say it).
    #[must_use]
    pub fn hint(&self) -> String {
        match self {
            Self::Integer => "whole number".to_owned(),
            Self::Bool => "true|false".to_owned(),
            Self::Vec3 => "x,y,z".to_owned(),
            Self::Choice(words) => words.join("|"),
            Self::Objects => "parts".to_owned(),
            other => other.id().to_owned(),
        }
    }
}

/// One argument of an extension's command.
#[derive(Debug, Clone, PartialEq)]
pub struct DynParam {
    /// Its key.
    pub key: String,
    /// What it takes.
    pub kind: DynKind,
    /// The command refuses to run without it.
    pub required: bool,
    /// One line of help.
    pub help: String,
    /// The value sent when it is not given (Python's default otherwise).
    pub default: Option<Value>,
}

/// A ribbon button of a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ribbon {
    /// The tab ([`RIBBON_TABS`]).
    pub tab: String,
    /// The group's caption.
    pub group: String,
    /// The button's caption.
    pub label: String,
    /// Its picture ([`ICONS`]).
    pub icon: String,
}

/// One command an extension adds.
#[derive(Debug, Clone, PartialEq)]
pub struct DynSpec {
    /// Its full name, `x.<extension>.<name>`.
    pub name: String,
    /// Its name inside the extension (`<name>`).
    pub short: String,
    /// One line: what it does.
    pub summary: String,
    /// Its arguments.
    pub params: Vec<DynParam>,
    /// It changes the station or the backup.
    pub edits: bool,
    /// The extension's name.
    pub ext: String,
    /// Its ribbon button, when it has one.
    pub ribbon: Option<Ribbon>,
    /// The right-click menus it is in ([`MENU_KINDS`]).
    pub menus: Vec<String>,
}

impl DynSpec {
    /// What it does, for permissions: an edit when it says it edits, else a
    /// read. (AI clients never count an extension's command as reading,
    /// whatever its kind: its Python can reach files and the network.)
    #[must_use]
    pub fn kind(&self) -> CmdKind {
        if self.edits {
            CmdKind::Edit
        } else {
            CmdKind::Read
        }
    }

    /// The argument of this key (case ignored).
    #[must_use]
    pub fn param(&self, key: &str) -> Option<&DynParam> {
        self.params.iter().find(|p| p.key.eq_ignore_ascii_case(key))
    }
}

/// One field of a panel.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldSpec {
    /// Its key.
    pub key: String,
    /// Its kind ([`FIELD_KINDS`]).
    pub kind: String,
    /// Its caption.
    pub label: String,
    /// What a pick field picks ([`PICK_KINDS`]).
    pub pick: Option<String>,
    /// A table's columns; a choice's words.
    pub words: Vec<String>,
    /// Its first value.
    pub default: Option<Value>,
}

/// A panel an extension adds.
#[derive(Debug, Clone, PartialEq)]
pub struct PanelSpec {
    /// Its id.
    pub id: String,
    /// Its title.
    pub title: String,
    /// Its fields.
    pub fields: Vec<FieldSpec>,
}

/// An event an extension follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventSub {
    /// The bus's event.
    pub kind: crate::events::EventKind,
    /// Its handler changes the station (it then runs as a command does).
    pub edits: bool,
}

/// Everything one extension contributes, checked.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Contributions {
    /// Its title.
    pub title: String,
    /// Its commands.
    pub commands: Vec<DynSpec>,
    /// Its panels.
    pub panels: Vec<PanelSpec>,
    /// The events it follows.
    pub events: Vec<EventSub>,
    /// Its tests, by name.
    pub tests: Vec<String>,
    /// What was left out, and why (one sentence each).
    pub problems: Vec<String>,
}

/// A name of lowercase letters in words joined by `-`.
fn is_command_word(s: &str) -> bool {
    !s.is_empty()
        && s.split('-')
            .all(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_lowercase()))
}

/// An argument key or field key: `[a-z][a-z0-9_]*`, not a Python keyword.
fn key_problem(key: &str) -> Option<String> {
    let mut chars = key.chars();
    let ok = chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if !ok {
        return Some(format!(
            "key {key:?} is not lowercase letters, digits and _ starting with a letter"
        ));
    }
    if PYTHON_KEYWORDS.contains(&key) {
        return Some(format!(
            "key {key:?} is a Python keyword (a keyword argument cannot have that name)"
        ));
    }
    None
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn words(v: &Value, key: &str) -> Option<Vec<String>> {
    v.get(key)?
        .as_array()?
        .iter()
        .map(|w| w.as_str().map(str::to_owned))
        .collect()
}

/// A choice's words: at least one, none empty or holding a space or `=`.
fn choice_words(v: &Value) -> Result<Vec<String>, String> {
    let w = words(v, "choices").unwrap_or_default();
    if w.is_empty()
        || w.iter()
            .any(|x| x.is_empty() || x.contains(char::is_whitespace) || x.contains('='))
    {
        return Err("a choice needs choices: a list of words (no spaces or =)".to_owned());
    }
    Ok(w)
}

fn param_of(p: &Value) -> Result<DynParam, String> {
    let key = text(p, "key").ok_or("an argument without a key")?;
    if let Some(why) = key_problem(key) {
        return Err(why);
    }
    let kind_word = text(p, "kind").unwrap_or("text");
    let kind = match kind_word {
        "number" => DynKind::Number,
        "integer" => DynKind::Integer,
        "bool" => DynKind::Bool,
        "text" => DynKind::Text,
        "vec3" => DynKind::Vec3,
        "choice" => DynKind::Choice(choice_words(p).map_err(|e| format!("{key}: {e}"))?),
        "targets" => DynKind::Targets,
        "paths" => DynKind::Paths,
        "moves" => DynKind::Moves,
        "objects" => DynKind::Objects,
        "frame" => DynKind::Frame,
        "file" => DynKind::File,
        other => {
            return Err(format!(
                "{key}: kind {other:?} is none of {}",
                PARAM_KINDS.join(", ")
            ));
        }
    };
    Ok(DynParam {
        key: key.to_owned(),
        kind,
        required: p.get("required").and_then(Value::as_bool).unwrap_or(false),
        help: text(p, "help").unwrap_or("").to_owned(),
        default: p.get("default").filter(|d| !d.is_null()).cloned(),
    })
}

fn ribbon_of(r: &Value) -> Result<Ribbon, String> {
    let tab = text(r, "tab").unwrap_or("");
    if !RIBBON_TABS.contains(&tab) {
        return Err(format!(
            "ribbon tab {tab:?} is none of {}",
            RIBBON_TABS.join(", ")
        ));
    }
    let group = text(r, "group").unwrap_or("").trim();
    let label = text(r, "label").unwrap_or("").trim();
    if group.is_empty() || label.is_empty() {
        return Err("a ribbon button needs a group and a label".to_owned());
    }
    let icon = text(r, "icon").unwrap_or("extension");
    if !ICONS.contains(&icon) {
        return Err(format!("icon {icon:?} is none of {}", ICONS.join(", ")));
    }
    Ok(Ribbon {
        tab: tab.to_owned(),
        group: group.to_owned(),
        label: label.to_owned(),
        icon: icon.to_owned(),
    })
}

/// One command, checked (`taken`: another command that has this tool name).
fn command_of(
    ext: &str,
    access: Access,
    c: &Value,
    taken: &dyn Fn(&str) -> Option<String>,
) -> Result<DynSpec, String> {
    let short = text(c, "name").ok_or("a command without a name")?;
    if !is_command_word(short) {
        return Err(format!(
            "{short:?}: a command's name is lowercase letters, words joined by - (no digits)"
        ));
    }
    let name = format!("x.{ext}.{short}");
    if name.chars().count() > MAX_COMMAND_NAME {
        return Err(format!(
            "{name} is longer than {MAX_COMMAND_NAME} characters"
        ));
    }
    let tool = crate::agent::tool_name(&name);
    if let Some(other) = taken(&tool) {
        return Err(format!("{name}: same tool name as {other} ({tool})"));
    }
    let edits = c
        .get("edits")
        .and_then(Value::as_bool)
        .unwrap_or(access == Access::Edit);
    if edits && access == Access::Read {
        return Err(format!(
            "{name} edits, but the extension declares read access (access = \"edit\" in \
             [tool.openstation])"
        ));
    }
    let mut params: Vec<DynParam> = Vec::new();
    for p in c
        .get("params")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let p = param_of(p).map_err(|e| format!("{name}: {e}"))?;
        if params.iter().any(|q| q.key == p.key) {
            return Err(format!("{name}: argument {} is listed twice", p.key));
        }
        params.push(p);
    }
    let ribbon = match c.get("ribbon").filter(|r| !r.is_null()) {
        Some(r) => Some(ribbon_of(r).map_err(|e| format!("{name}: {e}"))?),
        None => None,
    };
    let menus = words(c, "menus").unwrap_or_default();
    if let Some(bad) = menus.iter().find(|m| !MENU_KINDS.contains(&m.as_str())) {
        return Err(format!(
            "{name}: menu {bad:?} is none of {}",
            MENU_KINDS.join(", ")
        ));
    }
    Ok(DynSpec {
        name,
        short: short.to_owned(),
        summary: text(c, "summary").unwrap_or("").trim().to_owned(),
        params,
        edits,
        ext: ext.to_owned(),
        ribbon,
        menus,
    })
}

fn panel_of(p: &Value) -> Result<PanelSpec, String> {
    let id = text(p, "id").unwrap_or("");
    let ok = id.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if !ok {
        return Err(format!(
            "panel {id:?}: an id is lowercase letters, digits, _ and -"
        ));
    }
    let mut fields: Vec<FieldSpec> = Vec::new();
    for f in p
        .get("fields")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let key = text(f, "key").unwrap_or("");
        if let Some(why) = key_problem(key) {
            return Err(format!("panel {id}: {why}"));
        }
        if fields.iter().any(|g| g.key == key) {
            return Err(format!("panel {id}: field {key} is listed twice"));
        }
        let kind = text(f, "kind").unwrap_or("");
        if !FIELD_KINDS.contains(&kind) {
            return Err(format!(
                "panel {id}: field {key}: kind {kind:?} is none of {}",
                FIELD_KINDS.join(", ")
            ));
        }
        let pick = text(f, "pick").map(str::to_owned);
        if kind == "pick" && !pick.as_deref().is_some_and(|k| PICK_KINDS.contains(&k)) {
            return Err(format!(
                "panel {id}: field {key}: a pick field picks one of {}",
                PICK_KINDS.join(", ")
            ));
        }
        let list = match kind {
            "table" => {
                let c = words(f, "columns").unwrap_or_default();
                if c.is_empty() {
                    return Err(format!("panel {id}: field {key}: a table needs columns"));
                }
                c
            }
            "choice" => choice_words(f).map_err(|e| format!("panel {id}: field {key}: {e}"))?,
            _ => Vec::new(),
        };
        fields.push(FieldSpec {
            key: key.to_owned(),
            kind: kind.to_owned(),
            label: text(f, "label").unwrap_or(key).to_owned(),
            pick,
            words: list,
            default: f.get("default").filter(|d| !d.is_null()).cloned(),
        });
    }
    Ok(PanelSpec {
        id: id.to_owned(),
        title: text(p, "title").unwrap_or(id).to_owned(),
        fields,
    })
}

fn event_of(e: &Value) -> Result<EventSub, String> {
    use crate::events::EventKind;
    let word = text(e, "event").unwrap_or("");
    let kind = EventKind::ALL
        .into_iter()
        .find(|k| k.sdk_name() == Some(word))
        .or_else(|| EventKind::from_id(word).filter(|k| k.sdk_name().is_some()))
        .ok_or_else(|| {
            let names: Vec<&str> = EventKind::ALL
                .into_iter()
                .filter_map(EventKind::sdk_name)
                .collect();
            format!(
                "event {word:?} is none of {} (export.before and tool.before are for the \
                 user's hooks only)",
                names.join(", ")
            )
        })?;
    Ok(EventSub {
        kind,
        edits: e.get("edits").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// Read and check what extension `ext` (declared with `access`) reports.
/// `taken(tool)` names another command, the engine's or another
/// extension's, that has this tool name already.
#[must_use]
pub fn contributions(
    ext: &str,
    access: Access,
    v: &Value,
    taken: &dyn Fn(&str) -> Option<String>,
) -> Contributions {
    let mut out = Contributions {
        title: text(v, "title").unwrap_or(ext).to_owned(),
        ..Contributions::default()
    };
    let mut bad = |what: String| out.problems.push(format!("{ext}: {what}; left out"));
    let mut commands: Vec<DynSpec> = Vec::new();
    for c in v
        .get("commands")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(short) = text(c, "name")
            && commands.iter().any(|d| d.short == short)
        {
            bad(format!("x.{ext}.{short} is listed twice"));
            continue;
        }
        let own = |tool: &str| {
            commands
                .iter()
                .find(|d| crate::agent::tool_name(&d.name) == tool)
                .map(|d| d.name.clone())
                .or_else(|| taken(tool))
        };
        match command_of(ext, access, c, &own) {
            Ok(d) => commands.push(d),
            Err(e) => bad(e),
        }
    }
    let mut panels: Vec<PanelSpec> = Vec::new();
    for p in v
        .get("panels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match panel_of(p) {
            Ok(p) if panels.iter().any(|q| q.id == p.id) => {
                bad(format!("panel {} is listed twice", p.id));
            }
            Ok(p) => panels.push(p),
            Err(e) => bad(e),
        }
    }
    let mut events = Vec::new();
    for e in v
        .get("events")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match event_of(e) {
            Ok(s) if s.edits && access == Access::Read => bad(format!(
                "the handler of {} edits, but the extension declares read access",
                s.kind.id()
            )),
            Ok(s) => events.push(s),
            Err(e) => bad(e),
        }
    }
    let mut tests = Vec::new();
    for t in v
        .get("tests")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match t.as_str() {
            Some(n)
                if n.chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
                    && n.chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') =>
            {
                tests.push(n.to_owned());
            }
            _ => bad(format!("test {t} is not a Python function's name")),
        }
    }
    out.commands = commands;
    out.panels = panels;
    out.events = events;
    out.tests = tests;
    out
}

/// Where an extension stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtState {
    /// Found, not started yet (its commands are known once it starts).
    NotStarted,
    /// Started: its contributions are known.
    Ready,
    /// It could not start (why; the traceback is in its log).
    Broken(String),
    /// Stopped after crashing too often (why), until its file changes or it
    /// is reloaded.
    Stopped(String),
    /// Switched off by the user (`ext.disable`).
    Disabled,
}

impl ExtState {
    /// The state in a word or a short phrase.
    #[must_use]
    pub fn word(&self) -> &'static str {
        match self {
            Self::NotStarted => "not started",
            Self::Ready => "running",
            Self::Broken(_) => "broken",
            Self::Stopped(_) => "stopped after crashes",
            Self::Disabled => "switched off",
        }
    }
}

/// One extension found in the extensions folder.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedExt {
    /// Its declaration (read without running it).
    pub source: ExtSource,
    /// Where it stands.
    pub state: ExtState,
    /// What it contributes (empty until it started).
    pub contributions: Contributions,
}

/// Every extension found, with what each contributes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExtRegistry {
    exts: Vec<LoadedExt>,
    /// Files in the folder that are not loaded, with why.
    skipped: Vec<(PathBuf, String)>,
}

impl ExtRegistry {
    /// The extensions, by name.
    #[must_use]
    pub fn exts(&self) -> &[LoadedExt] {
        &self.exts
    }

    /// Files that are no extension that loads, with why.
    #[must_use]
    pub fn skipped(&self) -> &[(PathBuf, String)] {
        &self.skipped
    }

    /// The extension of this name.
    #[must_use]
    pub fn ext(&self, name: &str) -> Option<&LoadedExt> {
        self.exts.iter().find(|e| e.source.name == name)
    }

    fn ext_mut(&mut self, name: &str) -> Option<&mut LoadedExt> {
        self.exts.iter_mut().find(|e| e.source.name == name)
    }

    /// The command of this full name (`x.<extension>.<name>`, case ignored).
    #[must_use]
    pub fn command(&self, name: &str) -> Option<&DynSpec> {
        self.exts
            .iter()
            .flat_map(|e| e.contributions.commands.iter())
            .find(|d| d.name.eq_ignore_ascii_case(name))
    }

    /// Every command the extensions add, by extension.
    pub fn commands(&self) -> impl Iterator<Item = &DynSpec> {
        self.exts
            .iter()
            .flat_map(|e| e.contributions.commands.iter())
    }

    /// The command, the engine's or another extension's than `except`, that
    /// has the tool name `tool`.
    #[must_use]
    pub fn tool_owner(&self, tool: &str, except: &str) -> Option<String> {
        crate::api::specs()
            .iter()
            .find(|s| crate::agent::tool_name(s.name) == tool)
            .map(|s| s.name.to_owned())
            .or_else(|| {
                self.exts
                    .iter()
                    .filter(|e| e.source.name != except)
                    .flat_map(|e| e.contributions.commands.iter())
                    .find(|d| crate::agent::tool_name(&d.name) == tool)
                    .map(|d| d.name.clone())
            })
    }

    /// Take a new reading of the folder: an extension whose files did not
    /// change keeps its state and contributions; a changed or new one starts
    /// over (not started), one gone is dropped; the names in `disabled` are
    /// switched off.
    pub fn refresh(
        &mut self,
        found: Vec<Result<ExtSource, (PathBuf, String)>>,
        disabled: &[String],
    ) {
        let mut exts = Vec::new();
        let mut skipped = Vec::new();
        for f in found {
            match f {
                Ok(source) => {
                    let off = disabled.contains(&source.name);
                    let kept = self
                        .exts
                        .iter()
                        .find(|e| e.source.name == source.name && e.source.hash == source.hash)
                        .cloned();
                    let mut e = kept.unwrap_or(LoadedExt {
                        source,
                        state: ExtState::NotStarted,
                        contributions: Contributions::default(),
                    });
                    if off {
                        e.state = ExtState::Disabled;
                        e.contributions = Contributions::default();
                    } else if e.state == ExtState::Disabled {
                        e.state = ExtState::NotStarted;
                    }
                    exts.push(e);
                }
                Err(s) => skipped.push(s),
            }
        }
        self.exts = exts;
        self.skipped = skipped;
    }

    /// Record what a started extension contributes.
    pub fn set_ready(&mut self, name: &str, contributions: Contributions) {
        if let Some(e) = self.ext_mut(name) {
            e.state = ExtState::Ready;
            e.contributions = contributions;
        }
    }

    /// Set where an extension stands; one that is not running contributes
    /// no commands.
    pub fn set_state(&mut self, name: &str, state: ExtState) {
        if let Some(e) = self.ext_mut(name) {
            if state != ExtState::Ready {
                e.contributions.commands.clear();
            }
            e.state = state;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use serde_json::json;

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn contributions_validate() {
        let v = json!({
            "title": "Grid tools",
            "commands": [
                {"name": "make-grid", "summary": "Targets in a grid", "params": [
                    {"key": "part", "kind": "objects", "required": true, "help": "the plate"},
                    {"key": "count", "kind": "integer", "default": 4},
                    {"key": "mode", "kind": "choice", "choices": ["grid", "circle"]}],
                 "ribbon": {"tab": "home", "group": "Holes", "label": "Grid", "icon": "target"},
                 "menus": ["part", "target"]},
                // Each of these is left out, the rest loads.
                {"name": "Make-Grid"},
                {"name": "grid2"},
                {"name": "grid_two"},
                {"name": "bad-key", "params": [{"key": "from", "kind": "text"}]},
                {"name": "bad-key-two", "params": [{"key": "Count", "kind": "text"}]},
                {"name": "bad-kind", "params": [{"key": "n", "kind": "colour"}]},
                {"name": "bad-choice", "params": [{"key": "n", "kind": "choice", "choices": []}]},
                {"name": "twice-key", "params": [{"key": "n"}, {"key": "n"}]},
                {"name": "bad-tab", "ribbon": {"tab": "home2", "group": "G", "label": "L"}},
                {"name": "bad-icon", "ribbon": {"tab": "home", "group": "G", "label": "L", "icon": "rocket"}},
                {"name": "bad-menu", "menus": ["robot"]},
                {"name": "make-grid"},
                {"name": "edit-it", "edits": true},
                {"name": "a-very-long-name-that-goes-on-and-on-and-on-past-the-limit"},
            ],
            "panels": [
                {"id": "pattern", "title": "Hole pattern", "fields": [
                    {"key": "count", "kind": "number", "label": "Count", "default": 4},
                    {"key": "face", "kind": "pick", "pick": "face"},
                    {"key": "rows", "kind": "table", "columns": ["x", "y"]},
                    {"key": "make", "kind": "button", "label": "Make"}]},
                {"id": "bad", "fields": [{"key": "face", "kind": "pick", "pick": "robot"}]},
                {"id": "Bad Id"}
            ],
            "events": [{"event": "selection"}, {"event": "station.saved"},
                       {"event": "export.before"}, {"event": "moved"}],
            "tests": ["grid_on_table", "Bad-Test"]
        });
        // An engine command already has the tool name of this one.
        let taken =
            |tool: &str| (tool == "x_grid_tools_make").then(|| "x.grid.tools-make".to_owned());
        let c = contributions("grid-tools", Access::Read, &v, &taken);
        assert_eq!(c.title, "Grid tools");
        let names: Vec<&str> = c.commands.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["x.grid-tools.make-grid"]);
        let d = &c.commands[0];
        assert!(!d.edits, "read access: no edits by default");
        assert_eq!(d.kind(), CmdKind::Read);
        assert_eq!(d.params.len(), 3);
        assert!(d.params[0].required);
        assert_eq!(d.params[1].default, Some(json!(4)));
        assert_eq!(
            d.params[2].kind,
            DynKind::Choice(vec!["grid".to_owned(), "circle".to_owned()])
        );
        assert_eq!(d.ribbon.as_ref().unwrap().icon, "target");
        assert_eq!(d.menus, ["part", "target"]);
        for want in [
            "\"Make-Grid\": a command's name is lowercase letters",
            "\"grid2\"",
            "\"grid_two\"",
            "key \"from\" is a Python keyword",
            "key \"Count\" is not lowercase",
            "kind \"colour\" is none of",
            "a choice needs choices",
            "argument n is listed twice",
            "ribbon tab \"home2\"",
            "icon \"rocket\"",
            "menu \"robot\"",
            "x.grid-tools.make-grid is listed twice",
            "edits, but the extension declares read access",
            "is longer than 64 characters",
            "panel bad: field face: a pick field picks one of",
            "panel \"Bad Id\"",
            "event \"export.before\"",
            "event \"moved\"",
            "test \"Bad-Test\" is not",
        ] {
            assert!(
                c.problems.iter().any(|p| p.contains(want)),
                "no problem with {want:?} in {:#?}",
                c.problems
            );
        }
        assert!(
            c.problems
                .iter()
                .all(|p| p.starts_with("grid-tools: ") && p.ends_with("; left out"))
        );
        assert_eq!(c.panels.len(), 1);
        assert_eq!(c.panels[0].fields.len(), 4);
        assert_eq!(c.panels[0].fields[2].words, ["x", "y"]);
        assert_eq!(c.events.len(), 2);
        assert_eq!(c.events[1].kind, crate::events::EventKind::StationSaved);
        assert_eq!(c.tests, ["grid_on_table"]);

        // Two commands with one tool name: the second is refused.
        let twins = json!({"commands": [{"name": "make-grid"}, {"name": "make-grid"}]});
        let c = contributions("grid-tools", Access::Edit, &twins, &none);
        assert_eq!(c.commands.len(), 1);
        assert!(c.commands[0].edits, "edit access: edits by default");
        // The tool name of another command: `x.grid.tools-make` is taken.
        let c = contributions(
            "grid-tools",
            Access::Edit,
            &json!({"commands": [{"name": "make"}]}),
            &taken,
        );
        assert!(c.commands.is_empty());
        assert!(
            c.problems[0].contains("same tool name as x.grid.tools-make"),
            "{:?}",
            c.problems
        );
        // An engine command's tool name, through the registry.
        let reg = ExtRegistry::default();
        assert_eq!(
            reg.tool_owner("target_flip", "x"),
            Some("target.flip".to_owned())
        );
        assert_eq!(reg.tool_owner("x_nobody_here", "x"), None);
    }

    fn source(name: &str, hash: &str) -> ExtSource {
        ExtSource {
            name: name.to_owned(),
            path: PathBuf::from(format!("{name}.py")),
            folder: false,
            entry: PathBuf::from(format!("{name}.py")),
            block: None,
            deps: Vec::new(),
            requires_python: None,
            access: Access::Read,
            title: name.to_owned(),
            version: String::new(),
            description: String::new(),
            hash: hash.to_owned(),
        }
    }

    #[test]
    fn a_new_reading_keeps_unchanged_extensions_and_resets_changed_ones() {
        let mut r = ExtRegistry::default();
        r.refresh(vec![Ok(source("a", "1")), Ok(source("b", "1"))], &[]);
        let c = contributions(
            "a",
            Access::Read,
            &json!({"commands": [{"name": "hello"}]}),
            &none,
        );
        r.set_ready("a", c.clone());
        r.set_ready(
            "b",
            contributions(
                "b",
                Access::Read,
                &json!({"commands": [{"name": "hi"}]}),
                &none,
            ),
        );
        assert!(r.command("X.A.Hello").is_some());
        // a unchanged, b changed, c new and switched off.
        r.refresh(
            vec![
                Ok(source("a", "1")),
                Ok(source("b", "2")),
                Ok(source("c", "1")),
                Err((PathBuf::from("Bad.py"), "bad name".to_owned())),
            ],
            &["c".to_owned()],
        );
        assert_eq!(r.ext("a").unwrap().state, ExtState::Ready);
        assert!(r.command("x.a.hello").is_some());
        assert_eq!(r.ext("b").unwrap().state, ExtState::NotStarted);
        assert!(r.command("x.b.hi").is_none());
        assert_eq!(r.ext("c").unwrap().state, ExtState::Disabled);
        assert_eq!(r.skipped().len(), 1);
        // A stopped extension contributes no commands.
        r.set_state("a", ExtState::Stopped("crashed".to_owned()));
        assert!(r.command("x.a.hello").is_none());
        assert_eq!(r.commands().count(), 0);
    }
}
