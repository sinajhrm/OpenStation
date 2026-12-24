//! The assistant's memory (M8 stage 5): what the user wants every chat to
//! know, as plain Markdown the user can edit.
//!
//! - **Two scopes.** The user's own memory (`<profile>/ai-memory/user.md`)
//!   and the memory of the station that is open
//!   (`<profile>/ai-memory/stations/<key>.md`, `key` the first 16 hex digits
//!   of the SHA-256 of the station's canonical path, [`station_key`]; line 1
//!   names the station, so a user can tell the files apart). A station's
//!   path is its `.ostation` file, or the backup folder or `.tar` an opened
//!   backup came from ([`station_of`]): one rule for a station, a backup and a
//!   station file. Nothing is written beside a station or into a backup, so
//!   nothing goes back to a controller. An unsaved station has no memory of
//!   its own.
//! - **Where it goes.** Both scopes go into a chat's first message, after
//!   the chat's instructions and before the station's description
//!   ([`Blocks::first`]), each capped at [`MAX_SENT`] characters; a change
//!   during a chat goes with the next message as a `<memory-changed>` note
//!   ([`changes`]); a summary keeps the memory word for word.
//! - **Settings in memory** (verification runs, tests) keep memory in a
//!   [`Shelf`] of their own and never touch a file ([`Place`]).
//! - **The model** reads with `memory_read` and proposes with
//!   `memory_write` ([`Proposal`]); a write follows the user's mode: Plan
//!   proposes, Ask waits for the user's Keep in the window, Auto writes.
//!
//! Rules and choices: docs/decisions.md, package M8-5a2.

use ai_core::chat::ToolSpec;
use mcp::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The folder below the profile that holds the memory files.
pub const MEMORY_DIR: &str = "ai-memory";

/// The user's own memory file, in [`MEMORY_DIR`].
pub const USER_FILE: &str = "user.md";

/// The folder of the stations' memory files, in [`MEMORY_DIR`].
pub const STATIONS_DIR: &str = "stations";

/// Most characters of one scope a chat's message carries (an OpenStation
/// choice); the rest is read with `memory_read`.
pub const MAX_SENT: usize = 6_000;

/// Most characters one memory may hold (an OpenStation choice: a memory is
/// a page of notes, not a document).
pub const MAX_TEXT: usize = 100_000;

/// The model's tool that reads a memory.
pub const MEMORY_READ_TOOL: &str = "memory_read";

/// The model's tool that proposes a change to a memory.
pub const MEMORY_WRITE_TOOL: &str = "memory_write";

/// The refusal for a station's memory while the station has no file.
pub const UNSAVED: &str = "save the station first: an unsaved station has no memory of its own (your own memory, scope=user, is always there)";

/// What a note says of a memory that is empty now.
const NONE_NOW: &str = "nothing now: what was remembered here before no longer applies";

/// Which memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The user's own: every chat.
    User,
    /// The open station's: chats about it.
    Station,
}

impl Scope {
    /// Both, in the order messages carry them.
    pub const ALL: [Self; 2] = [Self::User, Self::Station];

    /// Its word in `scope=` and in the tools.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Station => "station",
        }
    }

    /// The scope a word names (`user`, `station`).
    ///
    /// # Errors
    /// Any other word, in a sentence.
    pub fn parse(word: &str) -> Result<Self, String> {
        match word.trim().to_ascii_lowercase().as_str() {
            "user" | "you" | "yours" => Ok(Self::User),
            "station" => Ok(Self::Station),
            other => Err(format!(
                "scope={other} is not a memory: scope=user (yours, every chat) or scope=station (the open station's)"
            )),
        }
    }

    /// Whose memory, in a sentence: "your memory", "this station's memory".
    #[must_use]
    pub fn whose(self) -> &'static str {
        match self {
            Self::User => "your memory",
            Self::Station => "this station's memory",
        }
    }
}

/// The station whose memory goes with a chat: the station file, else the
/// backup folder or `.tar` an opened backup came from; `None` for a station
/// never saved.
#[must_use]
pub fn station_of(state: &crate::state::AppState) -> Option<PathBuf> {
    state
        .station_path
        .clone()
        .or_else(|| state.cell.as_ref().map(|c| c.origin.clone()))
}

/// A station's path as its memory knows it: canonical (or absolute when it
/// cannot be made canonical), without the `\\?\` prefix Windows gives, with
/// `/` separators, lower case on Windows (its file names ignore case).
#[must_use]
pub fn canonical(path: &Path) -> String {
    let abs = std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf());
    let mut s = abs.to_string_lossy().replace('\\', "/");
    if let Some(rest) = s.strip_prefix("//?/") {
        s = match rest.strip_prefix("UNC/") {
            // `\\?\UNC\server\share` is `\\server\share`.
            Some(unc) => format!("//{unc}"),
            None => rest.to_owned(),
        };
    }
    if cfg!(windows) {
        s = s.to_lowercase();
    }
    s
}

/// The name of a station's memory file: the first 16 hex digits of the
/// SHA-256 of its canonical path ([`canonical`]), lower case.
#[must_use]
pub fn station_key(path: &Path) -> String {
    let hex = codec::hex::encode(&codec::hash::sha256(canonical(path).as_bytes()));
    hex.chars()
        .take(16)
        .collect::<String>()
        .to_ascii_lowercase()
}

/// The memory a chat goes with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Memory {
    /// The user's own (empty: none).
    pub user: String,
    /// The open station and its memory (empty: none); `None` for a station
    /// never saved.
    pub station: Option<(PathBuf, String)>,
}

impl Memory {
    /// One scope's text (empty when there is none).
    #[must_use]
    pub fn text(&self, scope: Scope) -> &str {
        match scope {
            Scope::User => &self.user,
            Scope::Station => self.station.as_ref().map_or("", |(_, t)| t.as_str()),
        }
    }
}

/// The user's memory file below `profile`.
#[must_use]
pub fn user_file(profile: &Path) -> PathBuf {
    profile.join(MEMORY_DIR).join(USER_FILE)
}

/// The memory file of `station` below `profile`.
#[must_use]
pub fn station_file(profile: &Path, station: &Path) -> PathBuf {
    profile
        .join(MEMORY_DIR)
        .join(STATIONS_DIR)
        .join(format!("{}.md", station_key(station)))
}

/// The first line of a station's memory file: which station it is.
fn header(station: &Path) -> String {
    format!("<!-- station: {} -->", canonical(station))
}

/// A memory file's text without its station line (missing: empty).
fn read_text(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut lines = text.lines();
    match lines.clone().next() {
        Some(first) if first.trim_start().starts_with("<!-- station:") => {
            lines.next();
            lines.collect::<Vec<_>>().join("\n").trim().to_owned()
        }
        _ => text.trim().to_owned(),
    }
}

/// The memory in the files below `profile` (none without a profile).
#[must_use]
pub fn load(profile: Option<&Path>, station: Option<&Path>) -> Memory {
    let Some(profile) = profile else {
        return Memory {
            user: String::new(),
            station: station.map(|s| (s.to_path_buf(), String::new())),
        };
    };
    Memory {
        user: read_text(&user_file(profile)),
        station: station.map(|s| (s.to_path_buf(), read_text(&station_file(profile, s)))),
    }
}

/// A memory's text as it may be kept: no registered secret in it
/// ([`ai_core::secrets::Redactor`]), trimmed, not longer than [`MAX_TEXT`].
fn clean(text: &str) -> Result<String, String> {
    let text = ai_core::secrets::Redactor::scrub(text).trim().to_owned();
    let n = text.chars().count();
    if n > MAX_TEXT {
        return Err(format!(
            "a memory holds at most {MAX_TEXT} characters; this one would have {n}"
        ));
    }
    Ok(text)
}

/// Write one scope's memory in the files below `profile` (an empty text
/// removes the file).
///
/// # Errors
/// No profile, a station's memory without a station, a text too long, or
/// the file system's error, in a sentence.
pub fn write(
    profile: Option<&Path>,
    scope: Scope,
    station: Option<&Path>,
    text: &str,
) -> Result<(), String> {
    let profile = profile
        .ok_or("this run keeps its settings in memory: there is no memory folder to write in")?;
    let text = clean(text)?;
    let (path, body) = match scope {
        Scope::User => (user_file(profile), format!("{text}\n")),
        Scope::Station => {
            let s = station.ok_or(UNSAVED)?;
            (station_file(profile, s), format!("{}\n{text}\n", header(s)))
        }
    };
    if text.is_empty() {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        };
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    crate::fsutil::write_atomic(&path, body.as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// A change to a memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// Add these words as a line (each line of them as one).
    Add(String),
    /// Replace the one line that holds `old` by `new`.
    Replace {
        /// Words of the line to replace.
        old: String,
        /// The line it becomes.
        new: String,
    },
    /// Remove the one line that holds these words.
    Remove(String),
}

/// A line as a memory keeps it: a Markdown list item unless it is one, a
/// heading or a quote already.
fn as_line(words: &str) -> String {
    let w = words.trim();
    if w.starts_with(['-', '*', '#', '>']) {
        w.to_owned()
    } else {
        format!("- {w}")
    }
}

/// The one line of `text` that holds `words`.
fn one_line(text: &str, words: &str) -> Result<usize, String> {
    let words = words.trim();
    if words.is_empty() {
        return Err("say which line: give words of it".to_owned());
    }
    let hits: Vec<usize> = text
        .lines()
        .enumerate()
        .filter(|(_, l)| l.contains(words))
        .map(|(i, _)| i)
        .collect();
    match hits.as_slice() {
        [one] => Ok(*one),
        [] => Err(format!("no line of the memory holds \"{words}\"")),
        many => Err(format!(
            "{} lines of the memory hold \"{words}\": give more of the line",
            many.len()
        )),
    }
}

/// `text` with `e` applied. A replace and a remove need exactly one line
/// that holds their words; an add of lines the memory holds already is
/// refused.
///
/// # Errors
/// No words, no line or several lines that match, or nothing new, in a
/// sentence.
pub fn apply(text: &str, e: &Edit) -> Result<String, String> {
    let mut lines: Vec<String> = text.trim().lines().map(str::to_owned).collect();
    match e {
        Edit::Add(words) => {
            let new: Vec<String> = words
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(as_line)
                .collect();
            if new.is_empty() {
                return Err("nothing to remember: text= is empty".to_owned());
            }
            let fresh: Vec<String> = new
                .into_iter()
                .filter(|n| !lines.iter().any(|l| l.trim() == n.as_str()))
                .collect();
            if fresh.is_empty() {
                return Err("the memory holds that already".to_owned());
            }
            lines.extend(fresh);
        }
        Edit::Replace { old, new } => {
            if new.trim().is_empty() {
                return Err("say what the line becomes: text= is empty".to_owned());
            }
            let at = one_line(text.trim(), old)?;
            lines[at] = new
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(as_line)
                .collect::<Vec<_>>()
                .join("\n");
        }
        Edit::Remove(words) => {
            let at = one_line(text.trim(), words)?;
            lines.remove(at);
        }
    }
    Ok(lines.join("\n").trim().to_owned())
}

/// A memory's text with numbered lines (`memory_read`, `ai.memory.show`).
#[must_use]
pub fn numbered(text: &str) -> Vec<String> {
    text.trim()
        .lines()
        .enumerate()
        .map(|(i, l)| format!("{}: {l}", i + 1))
        .collect()
}

/// One scope's text as a message carries it: at most [`MAX_SENT`]
/// characters (cut at a line where it can be), with a note where the rest
/// is.
fn capped(scope: Scope, text: &str) -> String {
    let t = text.trim();
    if t.chars().count() <= MAX_SENT {
        return t.to_owned();
    }
    let cut: String = t.chars().take(MAX_SENT).collect();
    let cut = match cut.rfind('\n') {
        Some(i) if i > cut.len() / 2 => cut[..i].to_owned(),
        _ => cut,
    };
    format!(
        "{cut}\n(the rest is not shown here: memory_read scope={} gives the whole text)",
        scope.word()
    )
}

/// The `of` of a station's block: the station's file name (never its folder
/// on this computer).
fn station_name(station: &Path) -> String {
    station
        .file_name()
        .map_or_else(
            || "station".to_owned(),
            |n| n.to_string_lossy().into_owned(),
        )
        .replace('"', "'")
}

/// The opening tag of one scope's block.
fn open_tag(scope: Scope, station: Option<&Path>, changed: bool) -> String {
    let name = if changed { "memory-changed" } else { "memory" };
    match (scope, station) {
        (Scope::Station, Some(s)) => {
            format!("<{name} scope=\"station\" of=\"{}\">", station_name(s))
        }
        _ => format!("<{name} scope=\"{}\">", scope.word()),
    }
}

/// The memory as the model knows it: one block per scope (empty when the
/// scope has nothing). Kept with a chat: what a change is measured against
/// and what a summary keeps.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Blocks {
    /// `<memory scope="user">…</memory>`, or empty.
    pub user: String,
    /// `<memory scope="station" of="…">…</memory>`, or empty.
    pub station: String,
}

impl Blocks {
    /// The blocks of `m`.
    #[must_use]
    pub fn of(m: &Memory) -> Self {
        let block = |scope: Scope| {
            let text = m.text(scope).trim();
            if text.is_empty() {
                return String::new();
            }
            let station = m.station.as_ref().map(|(p, _)| p.as_path());
            format!(
                "{}\n{}\n</memory>",
                open_tag(scope, station, false),
                capped(scope, text)
            )
        };
        Self {
            user: block(Scope::User),
            station: block(Scope::Station),
        }
    }

    /// One scope's block.
    #[must_use]
    pub fn get(&self, scope: Scope) -> &str {
        match scope {
            Scope::User => &self.user,
            Scope::Station => &self.station,
        }
    }

    /// The blocks that hold something, in order.
    #[must_use]
    pub fn kept(&self) -> Vec<String> {
        Scope::ALL
            .iter()
            .map(|s| self.get(*s))
            .filter(|b| !b.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Neither scope holds anything.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.user.is_empty() && self.station.is_empty()
    }

    /// What a chat's first message carries (empty when nothing is
    /// remembered).
    #[must_use]
    pub fn first(&self) -> String {
        self.kept().join("\n\n")
    }

    /// As a chat saves them (only the scopes that hold something).
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut v = json!({});
        for s in Scope::ALL {
            if !self.get(s).is_empty() {
                v[s.word()] = json!(self.get(s));
            }
        }
        v
    }

    /// Blocks a chat saved ([`Blocks::to_json`]); none for a chat saved
    /// before memory.
    #[must_use]
    pub fn from_json(v: Option<&Value>) -> Self {
        let text = |k: &str| {
            v.and_then(|v| v.get(k))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Self {
            user: text("user"),
            station: text("station"),
        }
    }
}

/// The memory for a chat's first message ([`Blocks::first`]).
#[must_use]
pub fn for_model(m: &Memory) -> String {
    Blocks::of(m).first()
}

/// What the model is told when the memory changed since `sent` (what it
/// knows): a `<memory-changed>` note per scope that changed, and the blocks
/// it knows after them. `None` when nothing changed.
#[must_use]
pub fn changes(now: &Memory, sent: &Blocks) -> (Option<String>, Blocks) {
    let blocks = Blocks::of(now);
    let station = now.station.as_ref().map(|(p, _)| p.as_path());
    let notes: Vec<String> = Scope::ALL
        .iter()
        .filter(|s| blocks.get(**s) != sent.get(**s))
        .map(|s| {
            let text = now.text(*s).trim();
            let body = if text.is_empty() {
                NONE_NOW.to_owned()
            } else {
                capped(*s, text)
            };
            format!("{}\n{body}\n</memory-changed>", open_tag(*s, station, true))
        })
        .collect();
    if notes.is_empty() {
        (None, blocks)
    } else {
        (Some(notes.join("\n")), blocks)
    }
}

/// Memory kept in this run only (settings in memory: verification runs,
/// tests): by scope and station key. Copies share it. Two settings compare
/// equal whatever their shelves hold (memory is no setting).
#[derive(Clone, Default)]
pub struct Shelf(Arc<Mutex<BTreeMap<String, String>>>);

impl std::fmt::Debug for Shelf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Shelf")
    }
}

impl PartialEq for Shelf {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Shelf {
    fn key(scope: Scope, station: Option<&Path>) -> Option<String> {
        match (scope, station) {
            (Scope::User, _) => Some("user".to_owned()),
            (Scope::Station, Some(s)) => Some(format!("station:{}", station_key(s))),
            (Scope::Station, None) => None,
        }
    }

    fn get(&self, scope: Scope, station: Option<&Path>) -> String {
        let Some(k) = Self::key(scope, station) else {
            return String::new();
        };
        self.0
            .lock()
            .map(|m| m.get(&k).cloned().unwrap_or_default())
            .unwrap_or_default()
    }

    fn set(&self, scope: Scope, station: Option<&Path>, text: &str) -> Result<(), String> {
        let k = Self::key(scope, station).ok_or(UNSAVED)?;
        let mut m = self
            .0
            .lock()
            .map_err(|_| "the memory of this run could not be read".to_owned())?;
        if text.is_empty() {
            m.remove(&k);
        } else {
            m.insert(k, text.to_owned());
        }
        Ok(())
    }
}

/// Where a run's memory is: the files below the profile, or (settings in
/// memory) the run's [`Shelf`].
#[derive(Debug, Clone, Default)]
pub struct Place {
    /// The profile folder (none: settings in memory).
    pub profile: Option<PathBuf>,
    shelf: Shelf,
}

impl Place {
    /// The memory of a profile (`None`: in `shelf`).
    #[must_use]
    pub fn new(profile: Option<PathBuf>, shelf: Shelf) -> Self {
        Self { profile, shelf }
    }

    /// The memory folder (none: settings in memory).
    #[must_use]
    pub fn folder(&self) -> Option<PathBuf> {
        self.profile.as_ref().map(|p| p.join(MEMORY_DIR))
    }

    /// The memory for a chat about `station`.
    #[must_use]
    pub fn load(&self, station: Option<&Path>) -> Memory {
        match &self.profile {
            Some(p) => load(Some(p), station),
            None => Memory {
                user: self.shelf.get(Scope::User, None),
                station: station
                    .map(|s| (s.to_path_buf(), self.shelf.get(Scope::Station, Some(s)))),
            },
        }
    }

    /// One scope's text.
    ///
    /// # Errors
    /// A station's memory without a station ([`UNSAVED`]).
    pub fn read(&self, scope: Scope, station: Option<&Path>) -> Result<String, String> {
        if scope == Scope::Station && station.is_none() {
            return Err(UNSAVED.to_owned());
        }
        Ok(self.load(station).text(scope).to_owned())
    }

    /// Set one scope's whole text (empty: forget it all).
    ///
    /// # Errors
    /// A station's memory without a station, a text too long, or the file
    /// system's error, in a sentence.
    pub fn write(&self, scope: Scope, station: Option<&Path>, text: &str) -> Result<(), String> {
        if scope == Scope::Station && station.is_none() {
            return Err(UNSAVED.to_owned());
        }
        match &self.profile {
            Some(p) => write(Some(p), scope, station, text),
            None => self.shelf.set(scope, station, &clean(text)?),
        }
    }

    /// What one scope would become with `e` (nothing is written).
    ///
    /// # Errors
    /// As [`Place::read`] and [`apply`].
    pub fn preview(
        &self,
        scope: Scope,
        station: Option<&Path>,
        e: &Edit,
    ) -> Result<String, String> {
        let now = self.read(scope, station)?;
        apply(&now, e)
    }

    /// Change one scope with `e`: its new text.
    ///
    /// # Errors
    /// As [`Place::preview`] and [`Place::write`].
    pub fn edit(&self, scope: Scope, station: Option<&Path>, e: &Edit) -> Result<String, String> {
        let new = self.preview(scope, station, e)?;
        self.write(scope, station, &new)?;
        Ok(new)
    }

    /// A station saved under a new path (Save As) takes its memory along:
    /// `true` when the memory of `old` was copied to `new` (only when `new`
    /// has none of its own yet).
    #[must_use]
    pub fn follow(&self, old: Option<&Path>, new: &Path) -> bool {
        let Some(old) = old else {
            return false;
        };
        if station_key(old) == station_key(new) {
            return false;
        }
        let Ok(text) = self.read(Scope::Station, Some(old)) else {
            return false;
        };
        let taken = self
            .read(Scope::Station, Some(new))
            .is_ok_and(|t| !t.is_empty());
        if text.is_empty() || taken {
            return false;
        }
        self.write(Scope::Station, Some(new), &text).is_ok()
    }
}

/// A change to a memory the model asked for (`memory_write`), with the
/// station it was asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    /// Which memory.
    pub scope: Scope,
    /// The station the chat was about when it was asked.
    pub station: Option<PathBuf>,
    /// The change.
    pub edit: Edit,
}

impl Proposal {
    /// The change a `memory_write` call asks for: `scope`, `op` (add,
    /// replace, remove), `text`, and `old` for a replace.
    ///
    /// # Errors
    /// A missing or unknown value, in a sentence the model can act on.
    pub fn from_args(args: &Value, station: Option<&Path>) -> Result<Self, String> {
        let text = |k: &str| {
            args.get(k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty())
        };
        let scope =
            Scope::parse(text("scope").ok_or("memory_write needs scope: user or station")?)?;
        if scope == Scope::Station && station.is_none() {
            return Err(UNSAVED.to_owned());
        }
        let words = text("text")
            .ok_or("memory_write needs text: the line to add, the new line, or words of the line to remove")?
            .to_owned();
        let edit = match text("op").unwrap_or("add").to_ascii_lowercase().as_str() {
            "add" => Edit::Add(words),
            "replace" => Edit::Replace {
                old: text("old")
                    .ok_or("memory_write op=replace needs old: words of the line to replace")?
                    .to_owned(),
                new: words,
            },
            "remove" => Edit::Remove(words),
            other => {
                return Err(format!(
                    "memory_write op={other} is not known: add, replace or remove"
                ));
            }
        };
        Ok(Self {
            scope,
            station: (scope == Scope::Station)
                .then(|| station.map(Path::to_path_buf))
                .flatten(),
            edit,
        })
    }

    /// What it would do, in a sentence.
    #[must_use]
    pub fn describe(&self) -> String {
        let whose = self.scope.whose();
        match &self.edit {
            Edit::Add(t) => format!("add to {whose}: {}", t.trim()),
            Edit::Replace { old, new } => format!(
                "replace the line with \"{}\" in {whose} by: {}",
                old.trim(),
                new.trim()
            ),
            Edit::Remove(t) => format!("remove the line with \"{}\" from {whose}", t.trim()),
        }
    }

    /// What it did, in a sentence, once written.
    #[must_use]
    pub fn did(&self) -> String {
        let whose = self.scope.whose();
        match &self.edit {
            Edit::Add(t) => format!("added to {whose}: {}", t.trim()),
            Edit::Replace { old, new } => format!(
                "replaced the line with \"{}\" in {whose} by: {}",
                old.trim(),
                new.trim()
            ),
            Edit::Remove(t) => format!("removed the line with \"{}\" from {whose}", t.trim()),
        }
    }

    /// The engine command that makes the change (the window's Keep runs
    /// it, shown in the Command line).
    #[must_use]
    pub fn call(&self) -> crate::api::Call {
        let scope = self.scope.word();
        match &self.edit {
            Edit::Add(t) => crate::api::Call::new("ai.memory.add")
                .with("scope", scope)
                .with("text", t.trim()),
            Edit::Replace { old, new } => crate::api::Call::new("ai.memory.add")
                .with("scope", scope)
                .with("text", new.trim())
                .with("replace", old.trim()),
            Edit::Remove(t) => crate::api::Call::new("ai.memory.forget")
                .with("scope", scope)
                .with("text", t.trim()),
        }
    }
}

/// The model's two memory tools, in every tool mode.
#[must_use]
pub fn tool_specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: MEMORY_READ_TOOL.to_owned(),
            description: "Read a memory whole, with numbered lines: scope=user is what the user \
                          wants every chat to know, scope=station what holds for the station that \
                          is open. A chat's first message carries both (each cut at 6000 \
                          characters)."
                .to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "scope": {"type": "string", "enum": ["user", "station"], "description": "which memory"}
                },
                "required": ["scope"],
                "additionalProperties": false
            }),
            deferred: false,
        },
        ToolSpec {
            name: MEMORY_WRITE_TOOL.to_owned(),
            description: "Remember something for later chats, change or remove a remembered line. \
                          Only for what the user asked to remember or what will clearly hold \
                          again (a rule of their shop, a fact of this station); never secrets. \
                          It follows the user's mode: Plan proposes only, Ask waits for the \
                          user's Keep, Auto writes. The result says whether it was written."
                .to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "scope": {"type": "string", "enum": ["user", "station"], "description": "user: every chat; station: the open station's chats"},
                    "op": {"type": "string", "enum": ["add", "replace", "remove"], "description": "add a line (default), replace the line that holds old, or remove the line that holds text"},
                    "text": {"type": "string", "description": "the line to add, the line a replace writes, or words of the line to remove"},
                    "old": {"type": "string", "description": "replace only: words of the line to replace"}
                },
                "required": ["scope", "text"],
                "additionalProperties": false
            }),
            deferred: false,
        },
    ]
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    /// A fresh scratch folder for one test.
    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-memory-{test}-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn station_key_is_stable_and_case_insensitive() {
        let dir = scratch("key");
        let station = dir.join("Cell One.ostation");
        std::fs::write(&station, "x").unwrap();
        let key = station_key(&station);
        assert_eq!(key.len(), 16);
        assert!(
            key.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert_eq!(station_key(&station), key, "stable");
        // A path written another way names the same file.
        let dotted = dir.join(".").join("Cell One.ostation");
        assert_eq!(station_key(&dotted), key);
        assert!(!canonical(&station).contains('\\'));
        // Another station, another key.
        assert_ne!(station_key(&dir.join("other.ostation")), key);
        #[cfg(windows)]
        {
            let upper = PathBuf::from(station.to_string_lossy().to_uppercase());
            assert_eq!(station_key(&upper), key, "Windows ignores case");
            let verbatim = PathBuf::from(format!(r"\\?\{}", station.display()));
            assert_eq!(station_key(&verbatim), key, "with \\\\?\\");
            assert!(!canonical(&verbatim).starts_with("//?/"));
            // A file that does not exist yet keys the same with and
            // without the prefix too.
            let later = dir.join("later.ostation");
            let later_verbatim = PathBuf::from(format!(r"\\?\{}", later.display()));
            assert_eq!(station_key(&later), station_key(&later_verbatim));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_and_remove_need_one_match() {
        let text = "- lead-in 5 mm on plates\n- holes first\n- lead-out 3 mm on plates";
        // One match.
        assert_eq!(
            apply(text, &Edit::Remove("holes".into())).unwrap(),
            "- lead-in 5 mm on plates\n- lead-out 3 mm on plates"
        );
        assert_eq!(
            apply(
                text,
                &Edit::Replace {
                    old: "lead-in".into(),
                    new: "lead-in 4 mm on plates".into()
                }
            )
            .unwrap(),
            "- lead-in 4 mm on plates\n- holes first\n- lead-out 3 mm on plates"
        );
        // Several, or none: refused in words, nothing changed.
        let e = apply(text, &Edit::Remove("on plates".into())).unwrap_err();
        assert!(e.contains("2 lines"), "{e}");
        let e = apply(
            text,
            &Edit::Replace {
                old: "torch".into(),
                new: "x".into(),
            },
        )
        .unwrap_err();
        assert!(e.contains("no line"), "{e}");
        assert!(apply(text, &Edit::Remove("  ".into())).is_err());
        // An add appends a list line, once.
        let added = apply(text, &Edit::Add("pierce delay 0.5 s".into())).unwrap();
        assert!(added.ends_with("\n- pierce delay 0.5 s"), "{added}");
        let e = apply(&added, &Edit::Add("- pierce delay 0.5 s".into())).unwrap_err();
        assert!(e.contains("already"), "{e}");
        assert!(apply("", &Edit::Add(String::new())).is_err());
        assert_eq!(
            apply("", &Edit::Add("# Plates".into())).unwrap(),
            "# Plates"
        );
    }

    #[test]
    fn memory_for_model_caps_each_scope() {
        let long = |w: &str| format!("- {w}\n").repeat(MAX_SENT / 4);
        let m = Memory {
            user: long("user rule"),
            station: Some((PathBuf::from("cell.ostation"), long("station fact"))),
        };
        assert!(m.user.chars().count() > MAX_SENT);
        let b = Blocks::of(&m);
        for (scope, block, open) in [
            (Scope::User, &b.user, "<memory scope=\"user\">\n"),
            (
                Scope::Station,
                &b.station,
                "<memory scope=\"station\" of=\"cell.ostation\">\n",
            ),
        ] {
            assert!(block.starts_with(open), "{block}");
            assert!(block.ends_with("\n</memory>"));
            let inner = &block[open.len()..block.len() - "\n</memory>".len()];
            let (kept, note) = inner.rsplit_once('\n').unwrap();
            assert!(kept.chars().count() <= MAX_SENT, "{scope:?}");
            assert!(
                kept.ends_with("rule") || kept.ends_with("fact"),
                "cut at a line"
            );
            assert_eq!(
                note,
                format!(
                    "(the rest is not shown here: memory_read scope={} gives the whole text)",
                    scope.word()
                )
            );
        }
        // Both in the first message, the user's first.
        let first = for_model(&m);
        assert!(first.find("scope=\"user\"").unwrap() < first.find("scope=\"station\"").unwrap());
        // Short memory goes whole, without a note; none is nothing.
        let short = Memory {
            user: "- lead-in 5 mm on plates".into(),
            station: None,
        };
        assert_eq!(
            for_model(&short),
            "<memory scope=\"user\">\n- lead-in 5 mm on plates\n</memory>"
        );
        assert_eq!(for_model(&Memory::default()), "");
        // The station's folder on this computer is never sent.
        let m = Memory {
            user: String::new(),
            station: Some((PathBuf::from("/private/cells/cell.ostation"), "x".into())),
        };
        assert!(!for_model(&m).contains("private"), "{}", for_model(&m));
    }

    #[test]
    fn unsaved_station_has_no_station_memory() {
        let dir = scratch("unsaved");
        let place = Place::new(Some(dir.clone()), Shelf::default());
        assert_eq!(place.read(Scope::Station, None).unwrap_err(), UNSAVED);
        assert_eq!(place.write(Scope::Station, None, "x").unwrap_err(), UNSAVED);
        assert!(Proposal::from_args(&json!({"scope": "station", "text": "x"}), None).is_err());
        let m = place.load(None);
        assert_eq!(m.station, None);
        assert!(Blocks::of(&m).station.is_empty());
        // The user's own memory is there all the same.
        place.write(Scope::User, None, "- mine").unwrap();
        assert_eq!(place.read(Scope::User, None).unwrap(), "- mine");
        // Once saved, the station has a file of its own, named for it.
        let station = dir.join("cell.ostation");
        place
            .write(Scope::Station, Some(&station), "- table at 600 mm")
            .unwrap();
        let file = station_file(&dir, &station);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            text.starts_with(&format!("<!-- station: {} -->\n", canonical(&station))),
            "{text}"
        );
        assert_eq!(
            place.read(Scope::Station, Some(&station)).unwrap(),
            "- table at 600 mm"
        );
        // Save As takes it along to the new name, once.
        let renamed = dir.join("cell-2.ostation");
        assert!(place.follow(Some(&station), &renamed));
        assert_eq!(
            place.read(Scope::Station, Some(&renamed)).unwrap(),
            "- table at 600 mm"
        );
        assert!(!place.follow(Some(&station), &renamed), "not over its own");
        assert!(!place.follow(None, &renamed));
        // Emptied: the file goes.
        place.write(Scope::Station, Some(&station), "  ").unwrap();
        assert!(!file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn in_memory_runs_never_touch_the_profile() {
        let shelf = Shelf::default();
        let place = Place::new(None, shelf.clone());
        assert_eq!(place.folder(), None);
        let station = PathBuf::from("cell.ostation");
        place
            .edit(Scope::User, None, &Edit::Add("lead-in 5 mm".into()))
            .unwrap();
        place
            .write(Scope::Station, Some(&station), "- table at 600 mm")
            .unwrap();
        // A copy of the settings shares the run's memory.
        let other = Place::new(None, shelf);
        let m = other.load(Some(&station));
        assert_eq!(m.user, "- lead-in 5 mm");
        assert_eq!(m.text(Scope::Station), "- table at 600 mm");
        // The file functions refuse without a profile.
        assert!(write(None, Scope::User, None, "x").is_err());
        assert_eq!(load(None, None), Memory::default());
        // Another run's shelf is empty.
        assert_eq!(Place::default().load(None).user, "");
    }

    #[test]
    fn a_change_is_noted_once_per_scope() {
        let m = Memory {
            user: "- a".into(),
            station: Some((PathBuf::from("c.ostation"), "- b".into())),
        };
        let sent = Blocks::of(&m);
        assert_eq!(changes(&m, &sent).0, None);
        let mut now = m.clone();
        now.user = "- a\n- c".into();
        let (note, after) = changes(&now, &sent);
        let note = note.unwrap();
        assert_eq!(
            note,
            "<memory-changed scope=\"user\">\n- a\n- c\n</memory-changed>"
        );
        assert_eq!(changes(&now, &after).0, None, "once");
        // Emptied: the note says so.
        now.station = Some((PathBuf::from("c.ostation"), String::new()));
        let (note, _) = changes(&now, &after);
        assert!(note.unwrap().contains(NONE_NOW));
        // Kept with a chat.
        let back = Blocks::from_json(Some(&sent.to_json()));
        assert_eq!(back, sent);
        assert_eq!(Blocks::from_json(None), Blocks::default());
        assert_eq!(Blocks::default().to_json(), json!({}));
    }

    #[test]
    fn a_proposal_reads_the_tool_arguments_and_names_its_command() {
        let st = PathBuf::from("c.ostation");
        let p = Proposal::from_args(
            &json!({"scope": "station", "op": "replace", "text": "table at 650 mm", "old": "table"}),
            Some(&st),
        )
        .unwrap();
        assert_eq!(p.station.as_deref(), Some(st.as_path()));
        assert_eq!(
            p.call().to_text(),
            "ai.memory.add scope=station text=\"table at 650 mm\" replace=table"
        );
        assert!(p.describe().contains("this station's memory"));
        let p = Proposal::from_args(&json!({"scope": "user", "text": "x y"}), Some(&st)).unwrap();
        assert_eq!(p.edit, Edit::Add("x y".into()));
        assert_eq!(p.station, None, "the user's memory names no station");
        let p = Proposal::from_args(&json!({"scope": "user", "op": "remove", "text": "x"}), None)
            .unwrap();
        assert_eq!(p.call().to_text(), "ai.memory.forget scope=user text=x");
        for (args, says) in [
            (json!({"text": "x"}), "needs scope"),
            (json!({"scope": "them", "text": "x"}), "not a memory"),
            (json!({"scope": "user"}), "needs text"),
            (
                json!({"scope": "user", "op": "edit", "text": "x"}),
                "not known",
            ),
            (
                json!({"scope": "user", "op": "replace", "text": "x"}),
                "needs old",
            ),
        ] {
            let e = Proposal::from_args(&args, None).unwrap_err();
            assert!(e.contains(says), "{args}: {e}");
        }
    }

    #[test]
    fn a_registered_secret_never_reaches_a_memory_file() {
        let dir = scratch("secret");
        let secret = format!("sk-memory-test-{}", mcp::random_hex());
        ai_core::secrets::Redactor::register(&secret);
        let place = Place::new(Some(dir.clone()), Shelf::default());
        place
            .write(Scope::User, None, &format!("- the key is {secret}"))
            .unwrap();
        let text = std::fs::read_to_string(user_file(&dir)).unwrap();
        assert!(!text.contains(&secret), "{text}");
        assert!(text.contains("the key is"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
