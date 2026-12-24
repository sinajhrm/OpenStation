//! The OpenStation API: one command engine for everything the program
//! does to a station or an opened backup.
//!
//! A command is a [`Call`] — a name and `key=value` arguments, with a text
//! form a person can type (`moves.set moves=Seam_1:2-5 speed=v500`). The
//! same call is run by:
//!
//! - the application's own menus, panels and windows (they build calls
//!   and run them here; the Command line panel shows each one, so what a
//!   click did can be typed or put in a script),
//! - the Command line panel (typed, with completion and `help`),
//! - scripts and the command line without a window
//!   (`openstation-app --script file.oscmd`, `--exec "…"`),
//! - Rust programs and tests ([`run`] on an [`AppAutomation`]).
//!
//! Commands work the same on a station and on an opened backup: names are
//! the station's targets, paths and parts, or the backup's targets,
//! routines and work objects. Every command that changes something is one
//! undo step. Numbers take arithmetic (`dx=100/3`, [`crate::calc`]).
//!
//! The commands themselves are listed in [`commands`]; `help` lists them
//! with their arguments.

mod aicmds;
mod assistcmds;
mod backupcmds;
mod collisioncmds;
pub mod commands;
mod controlcmds;
mod diagcmds;
mod displaycmds;
mod importcmds;
mod inspect;
mod iocmds;
mod measuring;
mod netcmds;
mod pathcmds;
mod perfcmds;
mod playbackcmds;
mod recentcmds;
mod refs;
mod renaming;
mod snapcmds;
// The Developer section and the managed Python (M8-4a1).
mod extcmds;
// Source mode (M8-6a1).
mod devcmds;
// The assistant's skills (M8-5a1).
mod skillcmds;
pub use skillcmds::row as skill_row;
// The assistant's memory (M8-5a2).
mod memorycmds;
// Keeping and forgetting kept keys in parts, for the window's background
// path (REL-c3b).
mod keystore;
// The assistant's subagents (M8-5b1).
mod agentcmds;
pub use agentcmds::row as agent_row;
// The user's hooks (M8-5b2).
mod hookcmds;
// The bundled samples and the welcome card (REL-a5).
mod samplecmds;
// The providers' models lists (M8-2a10).
mod modelcmds;
pub(crate) use modelcmds::{provider_of as models_provider, read_words as models_read_words};

pub(crate) use backupcmds::{
    Ending as BackupEnding, OpenMark, finish as backup_finish, plan as backup_plan,
    runs_in_background as backup_in_background,
};
pub(crate) use collisioncmds::{
    CheckDone as CollisionCheckDone, CheckJob as CollisionCheckJob,
    check_after_run as collision_check_after_run, finish_check as collision_finish,
    plan_check as collision_plan, runs_in_background as collision_check_in_background,
};
pub(crate) use controlcmds::take_ended_run;
pub use devcmds::{
    SOURCE_DEV_OFF, preview as source_preview, stays_in_branch as source_stays_in_branch,
};
pub use extcmds::{DEV_OFF, is_python_setup, python_setup_refusal, python_setup_yes};
// The extensions' runs (M8-4a2-1): the window's background path and the
// typed arguments of an extension's command.
pub(crate) use extcmds::ext_args;
pub use extcmds::{DEV_OFF_RUN, ExtJob, RUN_CANCELLED, ext_plan, ext_runs_in_background};
pub(crate) use iocmds::facade_value;
pub(crate) use keystore::{
    cancelled as key_store_cancelled, finish_and_save as key_store_finish, plan as key_store_plan,
    runs_in_background as key_store_in_background,
};
pub(crate) use recentcmds::{path_to_open as recent_path_to_open, remember as remember_recent};
pub(crate) use refs::{glob, object_entry, object_list};
pub(crate) use renaming::{items as rename_items, plan as rename_preview};
pub(crate) use snapcmds::word_of as snap_word;
// The assistant's `@module:Name` (M8-2a7) names a module as `rapid.read` does.
pub(crate) use inspect::module_name;

use crate::hook::AppAutomation;
use glam::DVec3;

/// One command: its name and its arguments in the order given.
#[derive(Clone, PartialEq, Eq)]
pub struct Call {
    /// The command (`path.repeat`).
    pub name: String,
    /// `key=value` arguments.
    pub args: Vec<(String, String)>,
}

/// Secret values hidden, as in [`Call::masked`]: a `{:?}` in a log or an
/// error never shows a key either.
impl std::fmt::Debug for Call {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Call").field(&self.masked()).finish()
    }
}

impl Call {
    /// A call of `name` with no arguments yet.
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            args: Vec::new(),
        }
    }

    /// The call with one more argument.
    #[must_use]
    pub fn with(mut self, key: &str, value: impl std::fmt::Display) -> Self {
        self.args.push((key.to_owned(), value.to_string()));
        self
    }

    /// The call with an argument when there is a value.
    #[must_use]
    pub fn with_opt(self, key: &str, value: Option<impl std::fmt::Display>) -> Self {
        match value {
            Some(v) => self.with(key, v),
            None => self,
        }
    }

    /// An argument's value as given (the last one wins).
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.args
            .iter()
            .rev()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    /// Read one command from its text form: a name, then `key=value`
    /// pairs separated by spaces (a value with spaces in double quotes,
    /// `""` for a quote inside); a bare `key` is `key=true`.
    ///
    /// # Errors
    /// [`ApiError`] for an empty line, a missing name or an unclosed quote.
    pub fn parse(line: &str) -> Result<Self, ApiError> {
        let words = split_words(line)?;
        let mut words = words.into_iter();
        // An empty name (`""`) is no name: it could not be written back
        // (found by the malformed-input harness; docs/decisions.md, package
        // REL-a3b).
        let name = words
            .next()
            .filter(|w| !w.contains('=') && !w.is_empty())
            .ok_or_else(|| ApiError::new("a command starts with its name (try help)"))?;
        let mut call = Self::new(&name);
        for w in words {
            match w.split_once('=') {
                Some((k, v)) if !k.is_empty() => call.args.push((k.to_owned(), v.to_owned())),
                Some(_) => {
                    return Err(ApiError::new(format!(
                        "{} has no name before '='",
                        crate::jsonio::shown(&w)
                    )));
                }
                None if w.is_empty() => {
                    return Err(ApiError::new(
                        "an empty word (\"\") is not an argument: give key=value",
                    ));
                }
                None => call.args.push((w, "true".to_owned())),
            }
        }
        Ok(call)
    }

    /// The text form ([`Call::parse`] reads it back).
    #[must_use]
    pub fn to_text(&self) -> String {
        // A name or key that holds a space or a quote (read from quotes) is
        // written in quotes too, so the text reads back as the same call
        // (found by the malformed-input harness; docs/decisions.md, package
        // REL-a3b).
        let needs_quotes = |s: &str| {
            s.chars()
                .any(|c| c.is_whitespace() || c == '"' || c == ';' || c == '#')
        };
        let push = |out: &mut String, s: &str, quoted: bool| {
            if quoted {
                out.push('"');
                out.push_str(&s.replace('"', "\"\""));
                out.push('"');
            } else {
                out.push_str(s);
            }
        };
        let mut out = String::new();
        push(&mut out, &self.name, needs_quotes(&self.name));
        for (k, v) in &self.args {
            out.push(' ');
            push(&mut out, k, needs_quotes(k));
            out.push('=');
            push(&mut out, v, v.is_empty() || needs_quotes(v));
        }
        out
    }
}

/// Argument names whose values are secret (keys, tokens): hidden wherever a
/// call is shown (the Command line, its history, script output, logs). The
/// one list: every package that adds a secret-bearing argument adds its
/// name here. `code` is not on it (it is an ordinary argument name
/// elsewhere), so no command takes an authorization code as an argument.
/// The log's redaction (`diag::redact`) masks `name=value` and `name:
/// value` for the same names, so the two HTTP header names that carry keys
/// are on it as well.
pub(crate) const SECRET_KEYS: [&str; 11] = [
    "key",
    "token",
    "secret",
    "password",
    "api_key",
    "access_token",
    "refresh_token",
    "id_token",
    "client_secret",
    "authorization",
    "x-api-key",
];

/// `name` is the name of a secret argument ([`SECRET_KEYS`]).
fn is_secret_arg(name: &str) -> bool {
    SECRET_KEYS.iter().any(|s| name.eq_ignore_ascii_case(s))
}

impl Call {
    /// The text form with secret values hidden (`key=••••`), and any other
    /// value that holds a registered secret scrubbed
    /// ([`ai_core::secrets::Redactor`]). This is how a call is shown
    /// (`Display`); [`Call::to_text`] stays exact.
    #[must_use]
    pub fn masked(&self) -> String {
        let mut c = self.clone();
        for (k, v) in &mut c.args {
            if is_secret_arg(k) && !v.is_empty() {
                "••••".clone_into(v);
            } else if let std::borrow::Cow::Owned(clean) = ai_core::secrets::Redactor::scrub(v) {
                *v = clean;
            }
        }
        c.to_text()
    }

    /// The command and its argument names without their values
    /// (`target.create (name, x, y)`): what the log keeps of every call,
    /// with no name, path or number of the user's in it.
    ///
    /// Only words the engine itself knows are written: the command's name
    /// as its [`Spec`] spells it and the names of its own arguments. A
    /// first word that is no command is `(unknown command)`, and a word
    /// that is no argument of the command is `?`: both are whatever the
    /// user typed (a bare word becomes an argument name), which may be a
    /// part's name, a number or a key pasted into the wrong place.
    #[must_use]
    pub fn outline(&self) -> String {
        let Some(spec) = find(&self.name) else {
            return "(unknown command)".to_owned();
        };
        if self.args.is_empty() {
            return spec.name.to_owned();
        }
        let names: Vec<&str> = self
            .args
            .iter()
            .map(|(k, _)| {
                spec.params
                    .iter()
                    .find(|p| p.key.eq_ignore_ascii_case(k))
                    .map_or("?", |p| p.key)
            })
            .collect();
        format!("{} ({})", spec.name, names.join(", "))
    }

    /// The call names a command and every argument name is one of that
    /// command's own: no word the user typed stands where a name belongs.
    /// The refusal of any other call quotes the typed word, so only a call
    /// like this has its refusal kept in the log ([`log_failure`], and the
    /// window's status line).
    #[must_use]
    pub fn words_known(&self) -> bool {
        find(&self.name).is_some_and(|spec| {
            self.args
                .iter()
                .all(|(k, _)| spec.params.iter().any(|p| p.key.eq_ignore_ascii_case(k)))
        })
    }
}

/// A typed line with secret values hidden (each command of it).
#[must_use]
pub fn masked_line(line: &str) -> String {
    match parse_script(line) {
        Ok(calls)
            if calls
                .iter()
                .any(|(_, c)| c.args.iter().any(|(k, _)| is_secret_arg(k))) =>
        {
            calls
                .iter()
                .map(|(_, c)| c.masked())
                .collect::<Vec<_>>()
                .join("; ")
        }
        _ => ai_core::secrets::Redactor::scrub(line).into_owned(),
    }
}

/// A call as it is shown: masked ([`Call::masked`]), so printing a call
/// never shows a key. [`Call::to_text`] is the exact text form.
impl std::fmt::Display for Call {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.masked())
    }
}

/// The words of a command line: spaces separate, double quotes keep
/// spaces (`key="a b"`), `""` inside quotes is a quote.
fn split_words(line: &str) -> Result<Vec<String>, ApiError> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            in_word = true;
            loop {
                match chars.next() {
                    Some('"') if chars.peek() == Some(&'"') => {
                        chars.next();
                        word.push('"');
                    }
                    Some('"') => break,
                    Some(ch) => word.push(ch),
                    None => return Err(ApiError::new("a quote is not closed")),
                }
            }
        } else if c.is_whitespace() {
            if in_word {
                out.push(std::mem::take(&mut word));
                in_word = false;
            }
        } else {
            in_word = true;
            word.push(c);
        }
    }
    if in_word {
        out.push(word);
    }
    if out.is_empty() {
        return Err(ApiError::new("an empty command"));
    }
    Ok(out)
}

/// The commands of a script: one per line or separated by `;` (outside
/// quotes); `#` starts a comment. Each with its 1-based line.
///
/// # Errors
/// [`ApiError`] naming the line of the first command that cannot be read.
pub fn parse_script(text: &str) -> Result<Vec<(usize, Call)>, ApiError> {
    // A file saved with a byte-order mark (Notepad, PowerShell) starts
    // with it: not part of the first command.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        for part in split_statements(line) {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let call = Call::parse(part)
                .map_err(|e| ApiError::new(format!("line {}: {}", i + 1, e.message)))?;
            out.push((i + 1, call));
        }
    }
    Ok(out)
}

/// A line cut at `;` and before `#`, outside quotes.
fn split_statements(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            ';' if !quoted => out.push(std::mem::take(&mut cur)),
            '#' if !quoted => break,
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

/// Why a command did not run (nothing changed then, unless it says so).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    /// A sentence for the person who typed it.
    pub message: String,
    /// A name the command was given that names nothing here: an AI client
    /// asks the user which thing was meant ([`crate::agent`]).
    pub unknown: Option<String>,
}

impl ApiError {
    /// An error with this sentence.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            unknown: None,
        }
    }

    /// `name` names nothing here.
    #[must_use]
    pub fn unknown_name(name: &str, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            unknown: Some(name.to_owned()),
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

impl From<String> for ApiError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

/// What a command did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// One sentence.
    pub message: String,
    /// Lines of a listing (`list`, `help`, `get`).
    pub rows: Vec<String>,
    /// The station or backup was replaced (open, new station): a window
    /// starts over with it.
    pub reloaded: bool,
}

impl Outcome {
    /// An outcome with this sentence.
    #[must_use]
    pub fn say(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Self::default()
        }
    }
}

/// What a command runs on: the program's state (with the last simulation)
/// and, when the program has a window, the user's settings.
pub struct Ctx<'a> {
    /// The station or backup and its history.
    pub app: &'a mut AppAutomation,
    /// The user's settings (Preferences), when there are some to change.
    pub settings: Option<&'a mut crate::settings::Settings>,
}

/// What kind of value an argument takes (for `help` and completion; the
/// value is checked when the command reads it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A number; arithmetic allowed.
    Number,
    /// A whole number; arithmetic allowed.
    Integer,
    /// `true` / `false` (also yes/no, on/off, 1/0).
    Bool,
    /// Free text (a name, a RAPID data name).
    Text,
    /// `x,y,z`.
    Vec3,
    /// One of a few words.
    Choice(&'static [&'static str]),
    /// Targets: names (`*` wildcards), `@sel`, `@all`, `path:Name`.
    Targets,
    /// Paths (a backup's routines): names, `@sel`, `@all`.
    Paths,
    /// Moves: `Path:1-3,5`, `Path:*`, `@sel`.
    Moves,
    /// Parts and work objects: names, `@sel`, `@all`, `id:<n>`.
    Objects,
    /// A frame: `world`, `own`, `wobj`, or a target, work object or part.
    Frame,
    /// A file or folder.
    File,
    /// Signals: names, `*` wildcards, comma-separated; resolved against the
    /// signal list of the station or the opened backup (`io.signals`).
    Signals,
}

impl Kind {
    fn hint(self) -> String {
        match self {
            Self::Number => "number".to_owned(),
            Self::Integer => "whole number".to_owned(),
            Self::Bool => "true|false".to_owned(),
            Self::Text => "text".to_owned(),
            Self::Vec3 => "x,y,z".to_owned(),
            Self::Choice(words) => words.join("|"),
            Self::Targets => "targets".to_owned(),
            Self::Paths => "paths".to_owned(),
            Self::Moves => "moves".to_owned(),
            Self::Objects => "parts".to_owned(),
            Self::Frame => "frame".to_owned(),
            Self::File => "file".to_owned(),
            Self::Signals => "signals".to_owned(),
        }
    }
}

/// One argument a command takes.
#[derive(Debug, Clone, Copy)]
pub struct Param {
    /// Its key.
    pub key: &'static str,
    /// What it takes.
    pub kind: Kind,
    /// The command refuses to run without it.
    pub required: bool,
    /// One line of help.
    pub help: &'static str,
}

/// A required argument.
const fn req(key: &'static str, kind: Kind, help: &'static str) -> Param {
    Param {
        key,
        kind,
        required: true,
        help,
    }
}

/// An optional argument.
const fn opt(key: &'static str, kind: Kind, help: &'static str) -> Param {
    Param {
        key,
        kind,
        required: false,
        help,
    }
}

/// The handler of a command.
pub type Handler = fn(&mut Ctx<'_>, &Args<'_>) -> Result<Outcome, ApiError>;

/// What a command does, for permissions and for trying a change on a copy.
///
/// Every command declares one ([`Spec::kind`]); the rules for AI clients
/// ([`crate::agent`]) come from it, not from lists of names. When a command
/// fits no kind well it takes the stricter one, and never [`CmdKind::Read`]
/// unless it changes nothing at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmdKind {
    /// Reads the station, the backup or the view; changes nothing.
    Read,
    /// Changes the station or the backup (one undo step).
    Edit,
    /// Changes a setting, the view or the selection; not part of the
    /// station file's undo history.
    Setting,
    /// Reads or writes a file, or replaces the station: asks in every
    /// mode, never tried on a copy.
    File,
    /// Acts on a controller (virtual or real).
    Controller,
}

/// One command of the engine.
pub struct Spec {
    /// Its name (`target.flip`).
    pub name: &'static str,
    /// One line: what it does.
    pub summary: &'static str,
    /// Its arguments.
    pub params: &'static [Param],
    /// It changes the station or backup (one undo step). True for every
    /// [`CmdKind::Edit`] command, and for the [`CmdKind::File`] commands
    /// that replace the station or add to it (`open`, `station.new`,
    /// `import`); false for every other command.
    pub edits: bool,
    /// What it does, for permissions: chosen for each command, with no
    /// default.
    pub kind: CmdKind,
    pub(crate) run: Handler,
}

/// A call's arguments, read as the command's [`Param`]s say.
pub struct Args<'a> {
    call: &'a Call,
}

impl Args<'_> {
    /// The call itself.
    pub(crate) fn call(&self) -> &Call {
        self.call
    }

    /// The value as given, when given and not empty.
    #[must_use]
    pub fn text(&self, key: &str) -> Option<&str> {
        self.call.get(key).map(str::trim).filter(|v| !v.is_empty())
    }

    /// The value as given.
    ///
    /// # Errors
    /// When it is not given.
    pub fn need(&self, key: &str) -> Result<&str, ApiError> {
        self.text(key)
            .ok_or_else(|| ApiError::new(format!("{} needs {key}=…", self.call.name)))
    }

    /// A number (arithmetic allowed), when given.
    ///
    /// # Errors
    /// When the value is not a number.
    pub fn num(&self, key: &str) -> Result<Option<f64>, ApiError> {
        self.text(key)
            .map(|v| {
                crate::calc::eval(v)
                    .ok_or_else(|| ApiError::new(format!("{key}={v} is not a number")))
            })
            .transpose()
    }

    /// A number, or `default` when not given.
    ///
    /// # Errors
    /// When the value is not a number.
    pub fn num_or(&self, key: &str, default: f64) -> Result<f64, ApiError> {
        Ok(self.num(key)?.unwrap_or(default))
    }

    /// A whole number ≥ 0, or `default` when not given.
    ///
    /// # Errors
    /// When the value is not a whole number ≥ 0.
    pub fn count_or(&self, key: &str, default: usize) -> Result<usize, ApiError> {
        match self.text(key) {
            None => Ok(default),
            Some(v) => crate::calc::eval_int(v)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| ApiError::new(format!("{key}={v} is not a whole number ≥ 0"))),
        }
    }

    /// Yes or no, or `default` when not given.
    ///
    /// # Errors
    /// When the value is not one of true/false, yes/no, on/off, 1/0.
    pub fn flag_or(&self, key: &str, default: bool) -> Result<bool, ApiError> {
        match self.text(key).map(str::to_ascii_lowercase).as_deref() {
            None => Ok(default),
            Some("true" | "yes" | "on" | "1") => Ok(true),
            Some("false" | "no" | "off" | "0") => Ok(false),
            Some(v) => Err(ApiError::new(format!("{key}={v} is not true or false"))),
        }
    }

    /// `x,y,z` (each a number, arithmetic allowed), when given.
    ///
    /// # Errors
    /// When it is not three numbers.
    pub fn vec3(&self, key: &str) -> Result<Option<DVec3>, ApiError> {
        let Some(v) = self.text(key) else {
            return Ok(None);
        };
        let parts: Vec<Option<f64>> = v.split(',').map(crate::calc::eval).collect();
        match parts.as_slice() {
            [Some(x), Some(y), Some(z)] => Ok(Some(DVec3::new(*x, *y, *z))),
            _ => Err(ApiError::new(format!("{key}={v} is not x,y,z"))),
        }
    }

    /// One of the words of a [`Kind::Choice`], lower case, when given.
    ///
    /// # Errors
    /// When the value is not one of them.
    pub fn choice(&self, key: &str, words: &[&str]) -> Result<Option<String>, ApiError> {
        match self.text(key) {
            None => Ok(None),
            Some(v) => {
                let lower = v.to_ascii_lowercase();
                if words.iter().any(|w| w.eq_ignore_ascii_case(&lower)) {
                    Ok(Some(lower))
                } else {
                    Err(ApiError::new(format!(
                        "{key}={v} is not one of {}",
                        words.join(", ")
                    )))
                }
            }
        }
    }
}

/// The commands with a documented name and an older one: (documented,
/// older). Each pair is two specs with the same run function (the engine
/// has no aliases), and every list that looks a command up by name holds
/// both: hidden from AI clients, refused while the assistant is off, run
/// by the window. `help` lists the documented name first, and the older
/// one's summary says "Same as" it.
pub const DOCUMENTED_NAMES: [(&str, &str); 2] =
    [("ai.chat.new", "ai.new"), ("ai.provider.test", "ai.test")];

/// Every command of the engine, in the order `help` lists them.
#[must_use]
pub fn specs() -> &'static [Spec] {
    commands::SPECS
}

/// The command of this name (names ignore case).
#[must_use]
pub fn find(name: &str) -> Option<&'static Spec> {
    specs().iter().find(|s| s.name.eq_ignore_ascii_case(name))
}

/// Run one command. Every call is logged (detail `debug`) and every
/// failure (`warn`) by its outline ([`Call::outline`]: no values); a
/// failure's details (the call masked, [`Call::masked`], and why) go to
/// the target `api.detail`, which the diagnostics bundle shows only when
/// names are asked for. The window, the Command line, scripts, the local
/// API and MCP all run commands here; the few paths of the window that
/// run a command's parts themselves (a check planned on the window's
/// thread and finished in the background, a question asked first) write
/// the same lines with [`log_call`] and [`log_failure`].
///
/// # Errors
/// [`ApiError`] for an unknown command or argument, a missing or bad
/// value, or when what it asks cannot be done (nothing changed then).
pub fn run(ctx: &mut Ctx<'_>, call: &Call) -> Result<Outcome, ApiError> {
    log_call(call);
    let result = run_checked(ctx, call);
    if let Err(e) = &result {
        log_failure(call, e);
    }
    result
}

/// The log line of a call that is about to run: its outline, no values.
pub fn log_call(call: &Call) {
    log::debug!(target: "api", "{}", call.outline());
}

/// The log lines of a call that failed: its outline for everyone, and for
/// the target `api.detail` the call with its values masked and the reason.
///
/// The details are kept only for a call made of the engine's own words: a
/// known command with arguments of its own. A line with any other word in
/// the place of a name (an unknown command, a word that is no argument of
/// the command) is whatever the user typed, and its refusal quotes that
/// word; neither is written anywhere, so a key pasted into the Command
/// line by mistake does not reach the log file.
pub fn log_failure(call: &Call, e: &ApiError) {
    log::warn!(target: "api", "{} failed", call.outline());
    if call.words_known() {
        log::warn!(target: "api.detail", "{} failed: {}", call.masked(), e.message);
    } else {
        log::warn!(target: "api.detail", "{} {REFUSED_WORD}", call.outline());
    }
}

/// What the log keeps in place of a refusal that quotes a typed word
/// ([`Call::words_known`]).
pub const REFUSED_WORD: &str =
    "was refused: a word of it is no command, or no argument of the command";

/// [`run`] without the log lines.
fn run_checked(ctx: &mut Ctx<'_>, call: &Call) -> Result<Outcome, ApiError> {
    let spec = check_call(call)?;
    (spec.run)(ctx, &Args { call })
}

/// [`run`] without its log lines: for a path of the window that writes them
/// itself ([`log_call`], [`log_failure`]) around more than the engine's part
/// of a command, so that each call is logged once.
///
/// # Errors
/// As [`run`].
pub fn run_unlogged(ctx: &mut Ctx<'_>, call: &Call) -> Result<Outcome, ApiError> {
    run_checked(ctx, call)
}

/// The command of a call, its arguments checked against its [`Param`]s:
/// the refusals [`run`] gives before the command runs (unknown command,
/// unknown argument, missing value).
///
/// # Errors
/// That refusal.
pub fn check_call(call: &Call) -> Result<&'static Spec, ApiError> {
    let spec = find(&call.name).ok_or_else(|| {
        let near: Vec<&str> = specs()
            .iter()
            .map(|s| s.name)
            .filter(|n| {
                let tail = call.name.rsplit('.').next().unwrap_or(&call.name);
                n.contains(tail) || call.name.contains(n.rsplit('.').next().unwrap_or(n))
            })
            .take(4)
            .collect();
        ApiError::new(if near.is_empty() {
            format!("there is no command '{}' (help lists them)", call.name)
        } else {
            format!(
                "there is no command '{}' — did you mean {}?",
                call.name,
                near.join(", ")
            )
        })
    })?;
    check_args(spec, call)?;
    Ok(spec)
}

/// The call's arguments are the command's and the required ones are
/// given: what [`run`] checks before a command runs.
fn check_args(spec: &Spec, call: &Call) -> Result<(), ApiError> {
    for (k, _) in &call.args {
        if !spec.params.iter().any(|p| p.key.eq_ignore_ascii_case(k)) {
            let keys: Vec<&str> = spec.params.iter().map(|p| p.key).collect();
            return Err(ApiError::new(if keys.is_empty() {
                format!("{} takes no arguments ({k}=…)", spec.name)
            } else {
                format!(
                    "{} has no argument {k}= (it takes {})",
                    spec.name,
                    keys.join(", ")
                )
            }));
        }
    }
    for p in spec.params.iter().filter(|p| p.required) {
        if call.get(p.key).is_none_or(|v| v.trim().is_empty()) {
            return Err(ApiError::new(format!(
                "{} needs {}=… ({})",
                spec.name, p.key, p.help
            )));
        }
    }
    Ok(())
}

/// Run one command as [`run`] does, with the user's hooks around it
/// ([`crate::hooks`], taken from `ctx.app.hooks`): `export.before` before
/// every `export.*` (a blocking hook that fails stops it: "export stopped
/// by hook <name>: <why>"), and after it `station.opened` (`open`,
/// `recent.open`, `station.new`), `station.saved` (`save`) and
/// `simulation.finished` (`simulate`, whenever a run was kept, one that
/// stopped on a program error too). What the hooks ran is added to the
/// outcome's rows, one `hook <name>: <command> - <said>` line each; when the
/// command failed, the same lines follow its refusal, a line each (a hook
/// that ran after a run that stopped on a program error is not left
/// unsaid).
///
/// The ways in that run commands for people and programs use it: the
/// Command line's engine branch, scripts (`--script`, `--exec`), the local
/// API (`--serve`) and AI clients' commands run without the window. A path
/// of the window that runs a command its own way fires that command's
/// event itself, so each moment fires once.
///
/// # Errors
/// As [`run`], and the hook's refusal of a stopped export.
pub fn run_hooked(ctx: &mut Ctx<'_>, call: &Call) -> Result<Outcome, ApiError> {
    let (result, ran) = run_hooked_parts(ctx, call);
    let lines = ran.iter().map(crate::events::Ran::line);
    match result {
        Ok(mut o) => {
            o.rows.extend(lines);
            Ok(o)
        }
        Err(mut e) => {
            for line in lines {
                e.message.push('\n');
                e.message.push_str(&line);
            }
            Err(e)
        }
    }
}

/// [`run_hooked`], with what the hooks ran apart (the Command line shows
/// each as a line of its own).
pub fn run_hooked_parts(
    ctx: &mut Ctx<'_>,
    call: &Call,
) -> (Result<Outcome, ApiError>, Vec<crate::events::Ran>) {
    use crate::events::{self, Verdict};
    let mut ran = Vec::new();
    // A call the engine refuses as it stands fires nothing.
    let Ok(spec) = check_call(call) else {
        return (run(ctx, call), ran);
    };
    if spec.name.starts_with("export.") {
        let ev = events::export_before(spec.name, call.get("path").unwrap_or(""));
        let fired = events::emit(ctx.app, ctx.settings.as_deref_mut(), &ev);
        ran.extend(fired.ran);
        if let Verdict::Block { hook, why } = fired.verdict {
            let e = ApiError::new(format!("export stopped by hook {hook}: {why}"));
            log_call(call);
            log_failure(call, &e);
            return (Err(e), ran);
        }
    }
    let last_run = ctx
        .app
        .last_sim
        .as_ref()
        .map(crate::program::Simulation::run_id);
    let result = run(ctx, call);
    let after = match spec.name {
        "open" | "recent.open" if result.is_ok() => {
            let state = &ctx.app.state;
            let path = state
                .station_path
                .clone()
                .or_else(|| state.cell.as_ref().map(|c| c.origin.clone()))
                .or_else(|| call.get("path").map(std::path::PathBuf::from));
            Some(events::opened(path.as_deref()))
        }
        "station.new" if result.is_ok() => Some(events::opened(None)),
        "save" if result.is_ok() => ctx.app.state.station_path.as_deref().map(events::saved),
        "simulate" => ctx
            .app
            .last_sim
            .as_ref()
            .filter(|s| Some(s.run_id()) != last_run)
            .map(|s| events::simulation_finished(&s.report)),
        _ => None,
    };
    if let Some(ev) = after {
        ran.extend(events::emit(ctx.app, ctx.settings.as_deref_mut(), &ev).ran);
    }
    (result, ran)
}

/// Run a script's commands in order, stopping at the first that fails,
/// with the user's hooks around each ([`run_hooked`]). Returns each command
/// with what it did.
///
/// # Errors
/// [`ApiError`] naming the line of the first command that failed (the
/// ones before it stay done).
pub fn run_script(ctx: &mut Ctx<'_>, text: &str) -> Result<Vec<(Call, Outcome)>, ApiError> {
    let mut done = Vec::new();
    for (line, call) in parse_script(text)? {
        let outcome = run_hooked(ctx, &call)
            .map_err(|e| ApiError::new(format!("line {line}: {}: {}", call.name, e.message)))?;
        done.push((call, outcome));
    }
    Ok(done)
}

/// `help`: every command in one line each, or one command in full.
#[must_use]
pub fn help(name: Option<&str>) -> Outcome {
    match name.and_then(find) {
        Some(s) => {
            let mut rows = vec![format!("{} — {}", s.name, s.summary)];
            for p in s.params {
                rows.push(format!(
                    "  {}={}{} — {}",
                    p.key,
                    p.kind.hint(),
                    if p.required { " (required)" } else { "" },
                    p.help
                ));
            }
            Outcome {
                message: s.summary.to_owned(),
                rows,
                reloaded: false,
            }
        }
        None => Outcome {
            message: format!(
                "{} commands; help name=<command> for one; numbers take arithmetic",
                specs().len()
            ),
            rows: specs()
                .iter()
                .map(|s| format!("{:<20} {}", s.name, s.summary))
                .collect(),
            reloaded: false,
        },
    }
}

/// Completions of the word being typed at the end of `line`: command
/// names first, then the command's argument keys.
#[must_use]
pub fn complete(line: &str) -> Vec<String> {
    let trimmed = line.trim_start();
    let mut words = trimmed.split_whitespace();
    let first = words.next().unwrap_or("");
    let typing_name = !trimmed.contains(char::is_whitespace);
    if typing_name {
        let lower = first.to_ascii_lowercase();
        return specs()
            .iter()
            .map(|s| s.name)
            .filter(|n| n.starts_with(&lower))
            .map(str::to_owned)
            .collect();
    }
    let Some(spec) = find(first) else {
        return Vec::new();
    };
    let last = if line.ends_with(char::is_whitespace) {
        ""
    } else {
        line.split_whitespace().last().unwrap_or("")
    };
    if last.contains('=') {
        return Vec::new();
    }
    let given: Vec<&str> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|w| w.split_once('=').map(|(k, _)| k))
        .collect();
    spec.params
        .iter()
        .filter(|p| p.key.starts_with(last) && !given.contains(&p.key))
        .map(|p| format!("{}=", p.key))
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn call_display_is_masked_and_to_text_exact() {
        let planted = "osk-call-display-2b3c4d5e6f70";
        // Every secret argument name, in any case.
        for name in SECRET_KEYS {
            for spelled in [name.to_owned(), name.to_ascii_uppercase()] {
                let c = Call::new("ai.key")
                    .with("provider", "fake")
                    .with(&spelled, planted);
                let shown = c.to_string();
                assert_eq!(shown, format!("ai.key provider=fake {spelled}=••••"));
                assert_eq!(c.masked(), shown);
                assert!(!format!("{c:?}").contains(planted), "{c:?}");
                // The text form is exact: it reads back as the same call.
                assert_eq!(
                    c.to_text(),
                    format!("ai.key provider=fake {spelled}={planted}")
                );
                assert_eq!(Call::parse(&c.to_text()).unwrap(), c);
                assert_eq!(
                    masked_line(&c.to_text()),
                    format!("ai.key provider=fake {spelled}=••••")
                );
            }
        }
        for name in [
            "access_token",
            "refresh_token",
            "id_token",
            "client_secret",
            "authorization",
            "x-api-key",
        ] {
            assert!(SECRET_KEYS.contains(&name), "{name}");
        }
        assert!(
            !SECRET_KEYS.contains(&"code"),
            "code is an ordinary argument"
        );
        // An empty secret stays empty (it forgets a key).
        assert_eq!(
            Call::parse("ai.key provider=x key=").unwrap().to_string(),
            "ai.key provider=x key=\"\""
        );
        // A registered secret under another name is scrubbed from what is
        // shown, and stays in the text form.
        let other = "osk-call-display-other-8899aabb";
        ai_core::secrets::Redactor::register(other);
        let c = Call::new("run").with("path", format!("C:/{other}/s.oscmd"));
        assert_eq!(c.to_string(), "run path=C:/••••/s.oscmd");
        assert!(c.to_text().contains(other));
        assert_eq!(masked_line(&format!("open path={other}")), "open path=••••");
        // Calls without secrets show as their text.
        let plain = Call::parse("moves.set moves=Seam_1:2-5 speed=v500").unwrap();
        assert_eq!(plain.to_string(), plain.to_text());
    }

    #[test]
    fn an_outline_holds_only_words_the_engine_knows() {
        // A known command with its own arguments: its names, as the
        // command spells them, and no value.
        let c = Call::parse("AI.Key PROVIDER=anthropic key=osk-outline-1a2b3c4d").unwrap();
        assert_eq!(c.outline(), "ai.key (provider, key)");
        assert!(c.words_known());
        assert_eq!(Call::parse("undo").unwrap().outline(), "undo");
        // A bare word is read as an argument name: a key with `key=`
        // forgotten, a number, a part's name. None of it is written.
        let pasted = "sk-pasted-AbCdEf0123456789";
        let c = Call::parse(&format!("ai.key provider=x {pasted}")).unwrap();
        assert_eq!(c.outline(), "ai.key (provider, ?)");
        assert!(!c.words_known());
        let c = Call::parse("target.create 100 200 300").unwrap();
        assert_eq!(c.outline(), "target.create (?, ?, ?)");
        assert!(!c.words_known());
        // A first word that is no command is not written either, with or
        // without arguments.
        for line in [pasted.to_owned(), format!("{pasted} provider=x")] {
            let c = Call::parse(&line).unwrap();
            assert_eq!(c.outline(), "(unknown command)");
            assert!(!c.words_known());
        }
        // No outline of a call made of anything typed holds a word that
        // is not the engine's.
        for line in [
            format!("ai.key provider=x {pasted}"),
            pasted.to_owned(),
            "collision.check wht=pose".to_owned(),
            "target.create Customer_Cell 86420.975".to_owned(),
        ] {
            let outline = Call::parse(&line).unwrap().outline();
            for typed in [pasted, "wht", "Customer_Cell", "86420"] {
                assert!(!outline.contains(typed), "{typed} in {outline}");
            }
        }
        // A missing value is a refusal in the engine's own words: its
        // call is one the details may keep.
        let c = Call::parse("ai.key").unwrap();
        assert!(check_call(&c).is_err());
        assert!(c.words_known());
    }

    #[test]
    fn a_call_reads_and_writes_its_text_form() {
        let c = Call::parse(
            r#"path.repeat path=Seam_1 count_a=3 step_a=100,0,0 note="a ""b"" c" flip"#,
        )
        .unwrap();
        assert_eq!(c.name, "path.repeat");
        assert_eq!(c.get("path"), Some("Seam_1"));
        assert_eq!(c.get("note"), Some(r#"a "b" c"#));
        assert_eq!(c.get("flip"), Some("true"));
        assert_eq!(Call::parse(&c.to_text()).unwrap(), c);
        assert!(Call::parse("").is_err());
        assert!(Call::parse("x=1").is_err());
        assert!(Call::parse("help note=\"open").is_err());
        let s =
            parse_script("\u{feff}# a comment\nundo ; redo # done\n\n  list what=paths\n").unwrap();
        let names: Vec<(usize, &str)> = s.iter().map(|(l, c)| (*l, c.name.as_str())).collect();
        assert_eq!(names, [(2, "undo"), (2, "redo"), (4, "list")]);
    }

    #[test]
    fn every_command_is_documented_and_unique() {
        let mut seen = std::collections::HashSet::new();
        for s in specs() {
            assert!(seen.insert(s.name), "{} twice", s.name);
            assert!(!s.summary.is_empty(), "{} has no summary", s.name);
            assert!(
                s.name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '.' || c == '-')
            );
            for p in s.params {
                assert!(!p.help.is_empty(), "{}.{} has no help", s.name, p.key);
            }
        }
        assert!(help(None).rows.len() == specs().len());
        assert!(help(Some("path.repeat")).rows.len() > 3);
        assert_eq!(complete("path.rep"), ["path.repeat"]);
        assert!(complete("path.repeat count_a=3 ").contains(&"step_a=".to_owned()));
        assert!(!complete("path.repeat count_a=3 ").contains(&"count_a=".to_owned()));
    }

    fn kind_of(name: &str) -> CmdKind {
        find(name)
            .unwrap_or_else(|| panic!("there is no command {name}"))
            .kind
    }

    #[test]
    fn every_command_has_a_deliberate_kind() {
        // `edits` (one undo step) and the kind agree: an Edit is an undo
        // step, and nothing else is, but for the File commands that replace
        // the station or add to it.
        let mut files_that_edit = Vec::new();
        for s in specs() {
            match s.kind {
                CmdKind::Edit => assert!(
                    s.edits,
                    "{} is Edit but has edits: false (an Edit is one undo step)",
                    s.name
                ),
                CmdKind::File => {
                    if s.edits {
                        files_that_edit.push(s.name);
                    }
                }
                CmdKind::Read | CmdKind::Setting | CmdKind::Controller => assert!(
                    !s.edits,
                    "{} is {:?} but has edits: true: a command that is an undo step is Edit \
                     (File when it replaces the station from a file)",
                    s.name, s.kind
                ),
            }
        }
        assert_eq!(
            files_that_edit,
            [
                "station.new",
                "open",
                "import",
                "recent.open",
                // A bundled sample replaces the station (REL-a5).
                "sample.open",
                "backup.restore"
            ],
            "the File commands that also change the station (edits: true)"
        );
        // The kinds the plan names for commands that exist today.
        for s in specs() {
            let n = s.name;
            // Open recent first: `recent.list` shows the user's file paths,
            // so it asks like the other File commands (not Read).
            let expected = if matches!(
                n,
                "open" | "save" | "import" | "import.check" | "station.new"
            ) || n.starts_with("export.")
                || n.starts_with("recent.")
                || n.starts_with("backup.")
            {
                CmdKind::File
            } else if matches!(n, "help" | "get" | "find" | "describe" | "overview")
                || n.ends_with(".list")
                || n.ends_with(".read")
            {
                CmdKind::Read
            } else if n.starts_with("settings.")
                // A view of the last run: the shown robot moves, nothing
                // is saved or undone.
                || n.starts_with("playback.")
                || matches!(
                    n,
                    "select"
                        | "select.clear"
                        | "view.lines"
                        | "measure.units"
                        | "measure.frame"
                        | "mcp.serve"
                        | "mcp.mode"
                        | "mcp.setup"
                )
            {
                CmdKind::Setting
            } else if matches!(n, "simulate" | "robot.joints" | "robot.home" | "robot.to") {
                CmdKind::Controller
            } else {
                continue;
            };
            assert_eq!(s.kind, expected, "{n}");
        }
        // Commands that report but can also change something are not Read.
        for n in ["measure", "preview", "copy", "reach.check", "ai.usage"] {
            assert_ne!(kind_of(n), CmdKind::Read, "{n}");
        }
        assert_eq!(kind_of("move"), CmdKind::Edit);
        assert_eq!(kind_of("undo"), CmdKind::Edit);
        assert_eq!(kind_of("measure.export"), CmdKind::File);
    }

    /// What a command that only reads must leave as it was.
    struct Seen {
        history: crate::journal::Journal,
        saved_generation: u64,
        unsaved: bool,
        station: crate::agent::Snapshot,
        selection: crate::selection::SelectionSet,
        kept_measures: usize,
        hidden_parts: usize,
        copied: bool,
        previews: usize,
        simulated: bool,
        settings: crate::settings::Settings,
    }

    impl Seen {
        fn of(app: &AppAutomation, settings: &crate::settings::Settings) -> Self {
            let s = &app.state;
            Self {
                history: s.journal.clone(),
                saved_generation: s.saved_generation,
                unsaved: s.is_dirty(),
                station: crate::agent::Snapshot::take(s),
                selection: s.selection.clone(),
                kept_measures: s.measures.kept.len(),
                hidden_parts: s
                    .station
                    .objects()
                    .iter()
                    .filter(|o| !o.display.visible)
                    .count(),
                copied: app.clip.is_some(),
                previews: app.previews.len(),
                simulated: app.last_sim.is_some(),
                settings: settings.clone(),
            }
        }

        /// What is different in `after`, by name.
        fn changed(&self, after: &Self) -> Vec<&'static str> {
            [
                (self.history != after.history, "the undo history"),
                (
                    self.saved_generation != after.saved_generation,
                    "the saved-state marker",
                ),
                (
                    self.unsaved != after.unsaved,
                    "whether there is unsaved work",
                ),
                (
                    self.station != after.station,
                    "the station (targets, parts, paths, RAPID or the robot's axes)",
                ),
                (self.selection != after.selection, "the selection"),
                (
                    self.kept_measures != after.kept_measures,
                    "the kept measurements",
                ),
                (self.hidden_parts != after.hidden_parts, "what is hidden"),
                (self.copied != after.copied, "the clipboard"),
                (self.previews != after.previews, "the kept previews"),
                (self.simulated != after.simulated, "the last simulation"),
                (self.settings != after.settings, "the settings"),
            ]
            .into_iter()
            .filter_map(|(differs, what)| differs.then_some(what))
            .collect()
        }
    }

    #[test]
    fn reading_commands_change_nothing() {
        /// The Read commands of today that need no value.
        const TODAY: [&str; 7] = [
            "help",
            "overview",
            "program.check",
            "measure.list",
            "rapid.read",
            "ai.provider.list",
            "ai.chat.list",
        ];
        let mut app = AppAutomation::new(crate::state::AppState::demo());
        // Settings kept in memory: no file and no key store is touched.
        let mut settings = crate::settings::Settings::in_memory();
        // Some work first, so that there is an undo history, unsaved work,
        // a selection, a hidden part and a robot away from home to disturb.
        for line in [
            "move targets=@all d=0,0,5",
            "measure a=0,0,0 b=100,0,0 keep=true",
            "object.hide objects=Table",
            "robot.joints deg=10,-20,30,0,40,0",
            "select targets=@all",
        ] {
            let call = Call::parse(line).unwrap();
            let mut ctx = Ctx {
                app: &mut app,
                settings: Some(&mut settings),
            };
            run(&mut ctx, &call).unwrap_or_else(|e| panic!("{line}: {e}"));
        }
        assert!(app.state.is_dirty());
        assert!(app.state.journal.undo_len() > 0);
        assert!(!app.state.selection.is_empty());

        // Every Read command that needs no value, as it is …
        let mut calls: Vec<Call> = specs()
            .iter()
            .filter(|s| s.kind == CmdKind::Read && !s.params.iter().any(|p| p.required))
            .map(|s| Call::new(s.name))
            .collect();
        let bare = calls.len();
        for n in TODAY {
            assert!(calls.iter().any(|c| c.name == n), "{n} is not run");
        }
        // … and today's Read commands that need one, with one.
        let with_values = [
            "list what=targets",
            "list what=paths",
            "list what=moves",
            "list what=parts",
            "list what=workobjects",
            "list what=modules",
            "get name=Table",
            "find text=table",
            "describe name=Table",
            "help name=move",
            "measure.list units=in",
        ];
        calls.extend(with_values.iter().map(|l| Call::parse(l).unwrap()));

        let before = Seen::of(&app, &settings);
        for (i, call) in calls.iter().enumerate() {
            assert_eq!(kind_of(&call.name), CmdKind::Read, "{call}");
            let mut ctx = Ctx {
                app: &mut app,
                settings: Some(&mut settings),
            };
            let r = run(&mut ctx, call);
            let changed = before.changed(&Seen::of(&app, &settings));
            assert!(
                changed.is_empty(),
                "{call} is a Read command but it changed {}",
                changed.join(", ")
            );
            // Today's Read commands must have run, not just refused (a
            // later one may need something the demo station lacks).
            if i >= bare || TODAY.contains(&call.name.as_str()) {
                assert!(r.is_ok(), "{call}: {r:?}");
            }
        }
    }

    /// A fresh, empty folder of this test's own under the system temp
    /// folder.
    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-api-{tag}-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn engine(app: &mut AppAutomation, call: &Call) -> Result<Outcome, ApiError> {
        let mut ctx = Ctx {
            app,
            settings: None,
        };
        run(&mut ctx, call)
    }

    /// What a run's report file holds, against the run kept in `app`.
    fn assert_report_is_the_run(app: &AppAutomation, report: &std::path::Path, speed: f64) {
        use crate::jsonio::Json;
        let sim = app.last_sim.as_ref().unwrap();
        let doc = crate::jsonio::parse(&std::fs::read_to_string(report).unwrap()).unwrap();
        assert_eq!(
            doc.get("format").and_then(Json::str),
            Some("openstation-run-report")
        );
        assert_eq!(doc.get("entry").and_then(Json::str), Some("main"));
        assert_eq!(doc.get("speed_pct").and_then(Json::num), Some(speed));
        // Numbers of the same run, written exactly: equal to the bit.
        assert_eq!(
            doc.get("cycle_time_s")
                .and_then(Json::num)
                .map(f64::to_bits),
            Some(sim.report.cycle_time_s.to_bits())
        );
        let rad: Vec<f64> = doc
            .get("final_joints_rad")
            .and_then(Json::arr)
            .unwrap()
            .iter()
            .filter_map(Json::num)
            .collect();
        assert_eq!(rad, sim.report.final_joints.to_vec());
        let deg: Vec<f64> = doc
            .get("final_joints_deg")
            .and_then(Json::arr)
            .unwrap()
            .iter()
            .filter_map(Json::num)
            .collect();
        assert_eq!(deg.len(), 6);
        for (d, r) in deg.iter().zip(sim.report.final_joints) {
            assert!((d - r.to_degrees()).abs() < 1e-12, "{d} {r}");
        }
        let io = doc.get("io").and_then(Json::arr).unwrap();
        assert_eq!(io.len(), sim.report.io_trace.len());
        for (row, e) in io.iter().zip(&sim.report.io_trace) {
            assert_eq!(row.get("signal").and_then(Json::str), Some(e.name.as_str()));
            assert_eq!(row.get("value").and_then(Json::num), Some(e.value));
            assert_eq!(
                row.get("t").and_then(Json::num).map(f64::to_bits),
                Some(e.t.to_bits())
            );
            assert_eq!(
                row.get("source").and_then(Json::str),
                Some(crate::io::source_word(e.source).as_str())
            );
        }
        let log = app.last_exec_log_text().unwrap();
        assert_eq!(
            doc.get("log_sha256").and_then(Json::str),
            Some(backup::sha256::hex_digest(log.as_bytes()).as_str())
        );
        match &sim.report.error {
            None => assert_eq!(doc.get("error"), Some(&Json::Null)),
            Some(e) => assert_eq!(
                doc.get("error").and_then(Json::str),
                Some(e.message.as_str())
            ),
        }
    }

    #[test]
    fn simulate_writes_log_and_report_files() {
        let dir = scratch("simulate-files");
        // A folder that does not exist yet is made.
        let log = dir.join("runs").join("demo.log");
        let report = dir.join("runs").join("demo.json");
        let mut app = AppAutomation::new(crate::state::AppState::demo());
        let said = engine(
            &mut app,
            &Call::new("simulate")
                .with("log", log.display().to_string())
                .with("report", report.display().to_string()),
        )
        .unwrap();
        assert!(said.message.starts_with("ran main: "), "{}", said.message);
        assert!(said.message.contains("log written to"), "{}", said.message);
        assert!(
            said.message.contains("report written to"),
            "{}",
            said.message
        );
        // The station's run was checked for collisions as always.
        assert!(app.collisions.is_some());
        // The log file is the canonical text of the run, byte for byte.
        let text = std::fs::read(&log).unwrap();
        assert_eq!(text, app.last_exec_log_text().unwrap().into_bytes());
        assert!(!text.is_empty());
        assert_report_is_the_run(&app, &report, 100.0);
        // At another speed: the report says it, and the files are new.
        app.state.robot.as_mut().unwrap().joints = [0.0; 6];
        engine(
            &mut app,
            &Call::parse(&format!(
                "simulate speed=50 collisions=false report=\"{}\"",
                report.display()
            ))
            .unwrap(),
        )
        .unwrap();
        assert_report_is_the_run(&app, &report, 50.0);
        // Without files nothing is written and the sentence is as before.
        let said = engine(&mut app, &Call::parse("simulate collisions=false").unwrap()).unwrap();
        assert!(!said.message.contains("written"), "{}", said.message);
        // A folder that cannot be made: the command fails and says why, and
        // its error still says how the run went and what the collision
        // check found (the check ran and is kept).
        let blocker = dir.join("a-file");
        std::fs::write(&blocker, "x").unwrap();
        let bad = blocker.join("run.log");
        app.collisions = None;
        app.state.robot.as_mut().unwrap().joints = [0.0; 6];
        let err = engine(
            &mut app,
            &Call::new("simulate").with("log", bad.display().to_string()),
        )
        .unwrap_err();
        assert!(
            err.message.contains("could not be written"),
            "{}",
            err.message
        );
        assert!(err.message.starts_with("ran main: "), "{}", err.message);
        assert!(app.collisions.is_some(), "the run was checked");
        assert!(err.message.contains("collision"), "{}", err.message);
        // A bad allow_failure= runs nothing.
        let runs = app
            .last_sim
            .as_ref()
            .map(crate::program::Simulation::run_id);
        let err = engine(
            &mut app,
            &Call::parse("simulate allow_failure=maybe").unwrap(),
        )
        .unwrap_err();
        assert!(
            err.message.contains("allow_failure=maybe"),
            "{}",
            err.message
        );
        assert_eq!(
            app.last_sim
                .as_ref()
                .map(crate::program::Simulation::run_id),
            runs
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn simulate_writes_files_even_when_the_run_fails() {
        let dir = scratch("simulate-fails");
        let log = dir.join("fails.log");
        let report = dir.join("fails.json");
        // A station that runs its code, which waits for an input nothing
        // sets: the run stops there with an error, after its first move.
        let mut app = AppAutomation::new(crate::state::AppState::demo());
        app.state.sync_to_rapid().unwrap();
        {
            let code = app.state.rapid.as_mut().unwrap();
            code.text = code
                .text
                .replacen("ENDPROC", "    WaitDI diNever, 1;\n    ENDPROC", 1);
        }
        engine(&mut app, &Call::parse("program.runs from=code").unwrap()).unwrap();
        let call = Call::new("simulate")
            .with("log", log.display().to_string())
            .with("report", report.display().to_string());
        let err = engine(&mut app, &call).unwrap_err();
        assert!(
            err.message.contains("the program failed"),
            "{}",
            err.message
        );
        // The run is kept and was checked for collisions (the robot moved
        // until the error), and both files are written.
        let sim = app.last_sim.as_ref().unwrap();
        let stopped = sim.report.error.clone().expect("the run stopped");
        assert!(sim.report.cycle_time_s > 0.0, "it moved first");
        assert!(app.collisions.is_some());
        assert!(err.message.contains("report written to"), "{}", err.message);
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            app.last_exec_log_text().unwrap()
        );
        assert_report_is_the_run(&app, &report, 100.0);
        // With allow_failure=true the command succeeds and says how the
        // program stopped; the files are written again.
        std::fs::remove_file(&log).unwrap();
        std::fs::remove_file(&report).unwrap();
        app.state.robot.as_mut().unwrap().joints = [0.0; 6];
        let said = engine(&mut app, &call.clone().with("allow_failure", "true")).unwrap();
        assert!(
            said.message
                .starts_with("ran main: the program stopped with "),
            "{}",
            said.message
        );
        assert!(said.message.contains(&stopped.message), "{}", said.message);
        assert!(log.exists() && report.exists());
        assert_report_is_the_run(&app, &report, 100.0);
        // Allowed, but a file that cannot be written: the command fails, and
        // its error still says how the program stopped and what the
        // collision check found.
        let blocker = dir.join("a-file");
        std::fs::write(&blocker, "x").unwrap();
        app.collisions = None;
        app.state.robot.as_mut().unwrap().joints = [0.0; 6];
        let err = engine(
            &mut app,
            &Call::new("simulate")
                .with("allow_failure", "true")
                .with("log", blocker.join("run.log").display().to_string()),
        )
        .unwrap_err();
        assert!(
            err.message
                .starts_with("ran main: the program stopped with "),
            "{}",
            err.message
        );
        assert!(
            err.message.contains("could not be written"),
            "{}",
            err.message
        );
        assert!(app.collisions.is_some(), "the run was checked");
        assert!(err.message.contains("collision"), "{}", err.message);
        // A run that cannot start writes nothing, allowed or not.
        app.state.rapid = None;
        std::fs::remove_file(&log).unwrap();
        let err = engine(&mut app, &call.clone().with("allow_failure", "true")).unwrap_err();
        assert!(err.message.contains("could not start"), "{}", err.message);
        assert!(err.message.contains("no code yet"), "{}", err.message);
        assert!(!log.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn program_runs_is_one_undo_step() {
        use crate::program::RunsFrom;
        let mut app = AppAutomation::new(crate::state::AppState::demo());
        assert_eq!(app.state.program.runs, RunsFrom::Paths);
        let said = engine(&mut app, &Call::parse("program.runs from=CODE").unwrap()).unwrap();
        assert!(said.message.contains("no code yet"), "{}", said.message);
        assert_eq!(app.state.program.runs, RunsFrom::Code);
        assert_eq!(app.state.journal.undo_len(), 1);
        assert!(app.state.is_dirty());
        // The same choice again records nothing.
        engine(&mut app, &Call::parse("program.runs from=code").unwrap()).unwrap();
        assert_eq!(app.state.journal.undo_len(), 1);
        // One undo, one redo.
        engine(&mut app, &Call::parse("undo").unwrap()).unwrap();
        assert_eq!(app.state.program.runs, RunsFrom::Paths);
        assert_eq!(app.state.journal.undo_len(), 0);
        engine(&mut app, &Call::parse("redo").unwrap()).unwrap();
        assert_eq!(app.state.program.runs, RunsFrom::Code);
        // A word that is neither is refused, and changes nothing.
        let err = engine(&mut app, &Call::parse("program.runs from=tape").unwrap()).unwrap_err();
        assert!(err.message.contains("from=tape"), "{}", err.message);
        assert_eq!(app.state.program.runs, RunsFrom::Code);
        // The kind the plan gives it: an edit, tried on a copy by AI clients.
        let spec = find("program.runs").unwrap();
        assert_eq!(spec.kind, CmdKind::Edit);
        assert!(spec.edits);
        // An opened backup always runs its code: code changes nothing,
        // paths is refused.
        let dir = scratch("runs-backup");
        let backup = dir.join("Cell");
        crate::imported::write_sample_backup(&backup).unwrap();
        let mut cell = AppAutomation::default();
        engine(
            &mut cell,
            &Call::new("open").with("path", backup.display().to_string()),
        )
        .unwrap();
        let steps = cell.state.journal.undo_len();
        let said = engine(&mut cell, &Call::parse("program.runs from=code").unwrap()).unwrap();
        assert!(
            said.message.contains("always runs its own code"),
            "{}",
            said.message
        );
        let err = engine(&mut cell, &Call::parse("program.runs from=paths").unwrap()).unwrap_err();
        assert!(
            err.message.contains("always runs its own code"),
            "{}",
            err.message
        );
        assert_eq!(cell.state.journal.undo_len(), steps);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- Hooks around the engine's commands (M8-5b2)

    /// The demo station with its code broken (a RETRY outside an error
    /// handler, which the checker refuses), and it runs its code.
    fn broken_station() -> AppAutomation {
        let mut app = AppAutomation::new(crate::state::AppState::demo());
        app.state.sync_to_rapid().unwrap();
        {
            let code = app.state.rapid.as_mut().unwrap();
            code.text = code.text.replacen("ENDPROC", "    RETRY;\n    ENDPROC", 1);
        }
        engine(&mut app, &Call::parse("program.runs from=code").unwrap()).unwrap();
        app
    }

    fn add_hook(app: &mut AppAutomation, line: &str) {
        engine(app, &Call::parse(line).unwrap()).unwrap_or_else(|e| panic!("{line}: {e}"));
    }

    #[test]
    fn program_check_strict_fails_on_a_broken_program() {
        // A station: without strict a broken program is an answer; with it,
        // a failure naming the count and the first error.
        let mut app = broken_station();
        let said = engine(&mut app, &Call::parse("program.check").unwrap()).unwrap();
        assert!(
            said.message.starts_with("does not build ("),
            "{}",
            said.message
        );
        let e = engine(&mut app, &Call::parse("program.check strict=true").unwrap()).unwrap_err();
        assert!(e.message.starts_with("does not build: "), "{e}");
        assert!(e.message.contains("diagnostics; first: error: "), "{e}");
        // A station that builds passes either way.
        let mut good = AppAutomation::new(crate::state::AppState::demo());
        let said = engine(
            &mut good,
            &Call::parse("program.check strict=true").unwrap(),
        )
        .unwrap();
        assert!(said.message.starts_with("builds"), "{}", said.message);
        // An opened backup whose task does not build: the same.
        let dir = scratch("strict-backup");
        let backup = dir.join("Cell");
        crate::imported::write_sample_backup(&backup).unwrap();
        let module = backup.join("RAPID/TASK1/PROGMOD/MainModule.mod");
        let text = std::fs::read_to_string(&module).unwrap();
        std::fs::write(
            &module,
            text.replacen(
                "ENDMODULE",
                "PROC broken()\r\n    RETRY;\r\nENDPROC\r\nENDMODULE",
                1,
            ),
        )
        .unwrap();
        let mut cell = AppAutomation::default();
        engine(
            &mut cell,
            &Call::new("open").with("path", backup.display().to_string()),
        )
        .unwrap();
        let said = engine(&mut cell, &Call::parse("program.check").unwrap()).unwrap();
        assert!(
            said.message.starts_with("does not build ("),
            "{}",
            said.message
        );
        let e = engine(&mut cell, &Call::parse("program.check strict=yes").unwrap()).unwrap_err();
        assert!(e.message.starts_with("does not build: "), "{e}");
        // A word that is not true or false runs nothing.
        let e = engine(
            &mut good,
            &Call::parse("program.check strict=maybe").unwrap(),
        )
        .unwrap_err();
        assert!(e.message.contains("strict=maybe"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn hooked(app: &mut AppAutomation, line: &str) -> Result<Outcome, ApiError> {
        let mut ctx = Ctx {
            app,
            settings: None,
        };
        run_hooked(&mut ctx, &Call::parse(line).unwrap())
    }

    #[test]
    fn blocking_export_hook_stops_export_when_program_check_fails() {
        let dir = scratch("export-hook");
        let tar = |n: &str| dir.join(format!("{n}.tar"));
        let export = |p: &std::path::Path| format!("export.program path=\"{}\"", p.display());
        // A station that builds: the blocking check lets the export go on,
        // and the file is written; the hook's line is in the rows.
        let mut good = AppAutomation::new(crate::state::AppState::demo());
        add_hook(
            &mut good,
            "hook.add name=check event=export.before run=\"program.check strict=true\" blocks=true",
        );
        let said = hooked(&mut good, &export(&tar("good"))).unwrap();
        assert!(tar("good").exists());
        assert!(
            said.rows
                .iter()
                .any(|r| r.starts_with("hook check: program.check strict=true - builds")),
            "{:?}",
            said.rows
        );
        // A broken program: the hook stops the export with its reason, and
        // no file is written.
        let mut app = broken_station();
        add_hook(
            &mut app,
            "hook.add name=check event=export.before run=\"program.check strict=true\" blocks=true",
        );
        let e = hooked(&mut app, &export(&tar("stopped"))).unwrap_err();
        assert!(
            e.message
                .starts_with("export stopped by hook check: program.check: does not build: "),
            "{e}"
        );
        assert!(!tar("stopped").exists());
        // Without strict the check answers and passes: the hook does not
        // stop it (the export refuses a program that does not build by
        // itself, in its own words, and writes nothing).
        add_hook(
            &mut app,
            "hook.add name=check event=export.before run=\"program.check\" blocks=true",
        );
        let e = hooked(&mut app, &export(&tar("unstrict"))).unwrap_err();
        assert!(!e.message.contains("stopped by hook"), "{e}");
        assert!(!tar("unstrict").exists());
        // The same hook not blocking: the export goes on (and refuses by
        // itself here, since the program does not build).
        add_hook(
            &mut app,
            "hook.add name=check event=export.before run=\"program.check strict=true\"",
        );
        let e = hooked(&mut app, &export(&tar("noblock"))).unwrap_err();
        assert!(!e.message.contains("stopped by hook"), "{e}");
        // `run` without hooks never fires them; a trial copy holds none.
        add_hook(
            &mut good,
            "hook.add name=never event=export.before run=\"get name=NoSuchThing\" blocks=true",
        );
        assert!(hooked(&mut good, &export(&tar("blocked"))).is_err());
        engine(&mut good, &Call::parse(&export(&tar("plain"))).unwrap()).unwrap();
        assert!(tar("plain").exists() && !tar("blocked").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn simulation_finished_fires_once_from_the_console() {
        // The engine's `simulate` with a counter hook (each firing runs
        // measure.list once): one line per run, also for a run that
        // stopped on a program error; none for a run that could not start.
        let mut app = AppAutomation::new(crate::state::AppState::demo());
        add_hook(
            &mut app,
            "hook.add name=count event=simulation.finished run=\"measure.list\"",
        );
        let count = |o: &Outcome| {
            o.rows
                .iter()
                .filter(|r| r.starts_with("hook count:"))
                .count()
        };
        let said = hooked(&mut app, "simulate collisions=false").unwrap();
        assert_eq!(count(&said), 1, "{:?}", said.rows);
        app.state.robot.as_mut().unwrap().joints = [0.0; 6];
        let said = hooked(&mut app, "simulate collisions=false").unwrap();
        assert_eq!(count(&said), 1, "{:?}", said.rows);
        // A hook whose own command runs the program again fires nothing
        // more.
        add_hook(
            &mut app,
            "hook.add name=count event=simulation.finished run=\"simulate collisions=false; measure.list\"",
        );
        app.state.robot.as_mut().unwrap().joints = [0.0; 6];
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        let (r, ran) =
            run_hooked_parts(&mut ctx, &Call::parse("simulate collisions=false").unwrap());
        assert!(r.is_ok());
        let names: Vec<&str> = ran
            .iter()
            .filter_map(|x| x.call.as_ref().map(|c| c.name.as_str()))
            .collect();
        assert_eq!(names, ["simulate", "measure.list"]);
        // A run that stops on a program error fires with ok=false.
        let mut broken = AppAutomation::new(crate::state::AppState::demo());
        broken.state.sync_to_rapid().unwrap();
        {
            let code = broken.state.rapid.as_mut().unwrap();
            code.text = code
                .text
                .replacen("ENDPROC", "    WaitDI diNever, 1;\n    ENDPROC", 1);
        }
        engine(&mut broken, &Call::parse("program.runs from=code").unwrap()).unwrap();
        add_hook(
            &mut broken,
            "hook.add name=ok event=simulation.finished run=\"find text=${ok}\"",
        );
        let mut ctx = Ctx {
            app: &mut broken,
            settings: None,
        };
        let (r, ran) =
            run_hooked_parts(&mut ctx, &Call::parse("simulate collisions=false").unwrap());
        assert!(r.is_err());
        assert_eq!(ran.len(), 1);
        assert_eq!(ran[0].call.as_ref().unwrap().get("text"), Some("false"));
        // Scripts, the local API and AI clients without the window
        // (`run_hooked`) are told what the hook ran, after the refusal.
        let e = hooked(&mut broken, "simulate collisions=false").unwrap_err();
        assert!(e.message.contains("\nhook ok: find text=false - "), "{e}");
        // A run that cannot start (no code) fires nothing.
        broken.state.rapid = None;
        let mut ctx = Ctx {
            app: &mut broken,
            settings: None,
        };
        let (r, ran) =
            run_hooked_parts(&mut ctx, &Call::parse("simulate collisions=false").unwrap());
        assert!(r.is_err() && ran.is_empty());
    }

    #[test]
    fn opened_and_saved_fire_from_the_engine() {
        let dir = scratch("opened-saved");
        let file = dir.join("demo.ostation");
        let mut app = AppAutomation::new(crate::state::AppState::demo());
        add_hook(
            &mut app,
            "hook.add name=o event=station.opened run=\"find text=${source}\"",
        );
        add_hook(
            &mut app,
            "hook.add name=s event=station.saved run=\"find text=${path}\"",
        );
        let said = hooked(&mut app, &format!("save path=\"{}\"", file.display())).unwrap();
        assert_eq!(
            said.rows
                .iter()
                .filter(|r| r.starts_with("hook s: find text="))
                .count(),
            1
        );
        let said = hooked(&mut app, &format!("open path=\"{}\"", file.display())).unwrap();
        assert!(
            said.rows
                .iter()
                .any(|r| r.starts_with("hook o: find text=ostation")),
            "{:?}",
            said.rows
        );
        let said = hooked(&mut app, "station.new").unwrap();
        assert!(
            said.rows
                .iter()
                .any(|r| r.starts_with("hook o: find text=new"))
        );
        // A refused call fires nothing.
        let e = hooked(&mut app, "open").unwrap_err();
        assert!(e.message.contains("needs path"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- sim.expect (M4-d1b)

    #[test]
    fn sim_expect_without_a_run_fails() {
        let dir = scratch("sim-expect");
        let file = dir.join("expected.json");
        std::fs::write(
            &file,
            r#"{"format": "openstation-expect", "version": 1, "error": null,
                "io": [["doA", 1, "program"]], "cycle": {"lower_bound_s": 0.5}}"#,
        )
        .unwrap();
        let call = Call::new("sim.expect").with("path", file.display().to_string());
        // A station program that sets a signal and waits half a second.
        let mut app = AppAutomation::default();
        for line in [
            "station.new name=s",
            "rapid.write text=\"MODULE M PROC main() Set doA; WaitTime 0.5; ENDPROC ENDMODULE\"",
            "program.runs from=code",
        ] {
            engine(&mut app, &Call::parse(line).unwrap()).unwrap();
        }
        // No run yet: it says to simulate first, and reads nothing.
        let err = engine(&mut app, &call).unwrap_err();
        assert!(err.message.contains("simulate first"), "{}", err.message);
        // After a run that meets the file: it says which checks ran.
        engine(&mut app, &Call::parse("simulate").unwrap()).unwrap();
        let said = engine(&mut app, &call).unwrap();
        assert!(
            said.message.contains("meets") && said.message.contains("error, io, cycle"),
            "{}",
            said.message
        );
        // A file the run does not meet: every finding, one per line.
        std::fs::write(
            &file,
            r#"{"format": "openstation-expect", "version": 1,
                "io": [["doA", 0, "program"]], "cycle": {"lower_bound_s": 9}}"#,
        )
        .unwrap();
        let err = engine(&mut app, &call).unwrap_err();
        assert!(err.message.contains("2 finding(s)"), "{}", err.message);
        assert_eq!(err.message.lines().count(), 3, "{}", err.message);
        // A file that is not an expectations file is named in the refusal.
        std::fs::write(&file, "{}").unwrap();
        let err = engine(&mut app, &call).unwrap_err();
        assert!(err.message.contains("expected.json"), "{}", err.message);
        // It reads a file the caller names and never edits the station.
        let spec = find("sim.expect").unwrap();
        assert_eq!(spec.kind, CmdKind::File);
        assert!(!spec.edits);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
