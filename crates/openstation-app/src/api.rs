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

pub(crate) use backupcmds::{
    Ending as BackupEnding, OpenMark, finish as backup_finish, plan as backup_plan,
    runs_in_background as backup_in_background,
};
pub(crate) use collisioncmds::{
    CheckDone as CollisionCheckDone, CheckJob as CollisionCheckJob,
    check_after_run as collision_check_after_run, finish_check as collision_finish,
    plan_check as collision_plan, runs_in_background as collision_check_in_background,
};
pub use devcmds::{
    SOURCE_DEV_OFF, preview as source_preview, stays_in_branch as source_stays_in_branch,
};
pub use extcmds::{DEV_OFF, is_python_setup, python_setup_refusal, python_setup_yes};
pub(crate) use iocmds::facade_value;
pub(crate) use recentcmds::{path_to_open as recent_path_to_open, remember as remember_recent};
pub(crate) use refs::{glob, object_entry, object_list};
pub(crate) use renaming::{items as rename_items, plan as rename_preview};
pub(crate) use snapcmds::word_of as snap_word;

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

/// Run a script's commands in order, stopping at the first that fails.
/// Returns each command with what it did.
///
/// # Errors
/// [`ApiError`] naming the line of the first command that failed (the
/// ones before it stay done).
pub fn run_script(ctx: &mut Ctx<'_>, text: &str) -> Result<Vec<(Call, Outcome)>, ApiError> {
    let mut done = Vec::new();
    for (line, call) in parse_script(text)? {
        let outcome = run(ctx, &call)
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
}
