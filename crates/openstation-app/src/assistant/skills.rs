//! Skills (M8 stage 5): folders of instructions for a kind of task, in the
//! open Agent Skills format (a folder with a `SKILL.md`: YAML front matter
//! with `name` and `description`, then Markdown), which the model loads
//! when a task fits ("progressive disclosure": only names and
//! descriptions go with every request, the body when the skill is loaded,
//! its other files only when read).
//!
//! - **Where skills come from**, each later one shadowing an earlier one of
//!   the same name (with a problem row): the built-in skills compiled into
//!   OpenStation; the skills of other assistants on this computer
//!   (`~/.agents/skills`, `~/.claude/skills`), only when the user switched
//!   them on; the user's own (`<settings folder>/skills`). Skills in a
//!   station's folder are never read: a station received from someone else
//!   must not bring instructions with it.
//! - **Reading** is lenient, as the Agent Skills client guide advises: a
//!   name that breaks the naming rules or differs from its folder is a
//!   warning, a missing description or unreadable front matter skips the
//!   skill with a reason.
//! - **Loading** goes through the assistant's own tool `skill` (sent only
//!   when a skill can be loaded), which answers the body wrapped in
//!   `<skill_content name="…">` and lists the skill's other files without
//!   reading them; `skill_read` reads one of them, never outside the
//!   skill's folder. Skill scripts are never run, and `allowed-tools` is
//!   ignored: it would let a skill approve tools past the user's mode.
//!
//! Sources and rules: docs/decisions.md, package M8-5a1.

use super::frontmatter::{self, FmValue};
use ai_core::chat::{Message, Part, ToolSpec};
use mcp::{Value, json};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

/// The tool that loads a skill.
pub const SKILL_TOOL: &str = "skill";

/// The tool that reads a file of a loaded skill.
pub const SKILL_READ_TOOL: &str = "skill_read";

/// Most folders read in one skills folder (an OpenStation choice, stricter
/// than the client guide's "max 2000 directories").
pub const MAX_SKILL_DIRS: usize = 500;

/// Longest description the specification allows; a longer one is cut to
/// it in the catalog.
pub const MAX_DESCRIPTION: usize = 1024;

/// Most characters of the catalog the `skill` tool's description carries
/// (an OpenStation choice).
pub const MAX_CATALOG: usize = 8000;

/// Most files an activation lists.
pub const MAX_RESOURCES: usize = 50;

/// Largest file `skill_read` gives (bytes).
pub const MAX_READ: u64 = 200 * 1024;

/// Largest `SKILL.md` read (bytes): a bigger one is skipped with a reason.
pub const MAX_SKILL_FILE: u64 = 256 * 1024;

/// How deep the files of a skill's folder are listed.
const RESOURCE_DEPTH: usize = 4;

/// The folders of other assistants' skills, below the user's home: the
/// cross-client convention and Claude Code's.
pub const OTHER_FOLDERS: [&str; 2] = [".agents/skills", ".claude/skills"];

/// The built-in skills: their folder name and their `SKILL.md`.
static BUILTIN: &[(&str, &str)] = &[
    (
        "openstation-align-program",
        include_str!("skills/openstation-align-program/SKILL.md"),
    ),
    (
        "openstation-plate",
        include_str!("skills/openstation-plate/SKILL.md"),
    ),
    (
        "openstation-reach",
        include_str!("skills/openstation-reach/SKILL.md"),
    ),
    (
        "openstation-write-program",
        include_str!("skills/openstation-write-program/SKILL.md"),
    ),
    (
        "openstation-backup",
        include_str!("skills/openstation-backup/SKILL.md"),
    ),
    (
        "openstation-extensions",
        include_str!("skills/openstation-extensions/SKILL.md"),
    ),
    (
        "openstation-source-mode",
        include_str!("skills/openstation-source-mode/SKILL.md"),
    ),
];

/// A built-in skill whose feature exists in this build. The extensions and
/// source-mode skills stay hidden until the packages that own those
/// features write their text and switch them on here.
fn builtin_available(name: &str) -> bool {
    !matches!(name, "openstation-extensions" | "openstation-source-mode")
}

/// Where a skill comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillSource {
    /// Compiled into OpenStation.
    BuiltIn,
    /// The user's own skills folder.
    User,
    /// Another assistant's skills folder (its place below the home, one of
    /// [`OTHER_FOLDERS`]).
    Other(PathBuf),
}

impl SkillSource {
    /// In a few words, for lists: `built in`, `yours`, `other assistants
    /// (.agents/skills)`.
    #[must_use]
    pub fn word(&self) -> String {
        match self {
            Self::BuiltIn => "built in".to_owned(),
            Self::User => "yours".to_owned(),
            Self::Other(p) => format!(
                "other assistants ({})",
                p.to_string_lossy().replace('\\', "/")
            ),
        }
    }

    /// Where its files are, as the model is told (never the folder's path
    /// on this computer).
    fn place(&self) -> &'static str {
        match self {
            Self::BuiltIn => "built in",
            Self::User => "the user's skills folder",
            Self::Other(_) => "another assistant's skills folder",
        }
    }
}

/// One skill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    /// Its name (`openstation-plate`).
    pub name: String,
    /// What it does and when to use it.
    pub description: String,
    /// Where it comes from.
    pub source: SkillSource,
    /// Its folder (none for a built-in skill).
    pub dir: Option<PathBuf>,
    /// Its instructions (the Markdown after the front matter).
    pub body: String,
    /// `license`.
    pub license: Option<String>,
    /// `compatibility`.
    pub compatibility: Option<String>,
    /// `metadata`.
    pub metadata: Vec<(String, String)>,
    /// `allowed-tools`, as written: ignored (it would approve tools past
    /// the user's mode), and said so.
    pub allowed_tools: Option<String>,
    /// The model may load it (`disable-model-invocation: true` turns it
    /// off).
    pub model_invocable: bool,
    /// The user may use it (`/name`, `ai.skill.use`; `user-invocable:
    /// false` turns it off).
    pub user_invocable: bool,
    /// `argument-hint`.
    pub argument_hint: Option<String>,
    /// Switched on (`ai.skill.enable` / `ai.skill.disable`).
    pub enabled: bool,
    /// Warnings from reading it (it loaded all the same).
    pub notes: Vec<String>,
}

/// The skills found, and what could not be read or was shadowed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    /// The skills, built-in first, then in the order their folders were
    /// read.
    pub skills: Vec<Skill>,
    /// Skills skipped (with the reason) and skills shadowed by another of
    /// the same name.
    pub problems: Vec<String>,
}

impl Catalog {
    /// The skill of this name.
    #[must_use]
    pub fn find(&self, name: &str) -> Option<&Skill> {
        self.skills.iter().find(|s| s.name == name.trim())
    }

    /// The skills the model may load: switched on and model-invocable.
    pub fn offered(&self) -> impl Iterator<Item = &Skill> {
        self.skills
            .iter()
            .filter(|s| s.enabled && s.model_invocable)
    }

    /// The skills the user may use (`/name`, `ai.skill.use`): switched on
    /// and user-invocable.
    pub fn usable(&self) -> impl Iterator<Item = &Skill> {
        self.skills.iter().filter(|s| s.enabled && s.user_invocable)
    }

    /// Add a skill read later: one of the same name before it is shadowed
    /// (replaced in its place), with a problem row saying so.
    fn add(&mut self, skill: Skill) {
        match self.skills.iter_mut().find(|s| s.name == skill.name) {
            Some(old) => {
                self.problems.push(format!(
                    "{} ({}) shadows the skill of the same name ({})",
                    skill.name,
                    skill.source.word(),
                    old.source.word()
                ));
                *old = skill;
            }
            None => self.skills.push(skill),
        }
    }
}

/// What the user chose about skills (kept in `ai.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillPrefs {
    /// Also read other assistants' skills on this computer
    /// (`"skills_other"`, off by default).
    pub other: bool,
    /// The skills switched off, by name (`"skills_off"`).
    pub off: BTreeSet<String>,
    /// The home folder other assistants' skills are read below, in place of
    /// the user's (tests; never kept).
    pub home: Option<PathBuf>,
}

impl SkillPrefs {
    /// Write the choices into `ai.json`'s object: only what differs from
    /// the defaults, so files without skill choices stay as they were.
    pub fn write_into(&self, v: &mut Value) {
        if self.other {
            v["skills_other"] = json!(true);
        }
        if !self.off.is_empty() {
            v["skills_off"] = json!(self.off.iter().collect::<Vec<_>>());
        }
    }

    /// The choices in `ai.json`'s object (missing: the defaults).
    #[must_use]
    pub fn from_json(v: &Value) -> Self {
        Self {
            other: v
                .get("skills_other")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            off: v
                .get("skills_off")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(|s| s.trim().to_owned()))
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
            home: None,
        }
    }
}

/// What breaks the specification's naming rules in `name` (each a short
/// sentence; none when it keeps them): at most 64 characters, lowercase
/// letters, numbers and hyphens, no hyphen at either end, no two in a row.
#[must_use]
pub fn name_problems(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    if name.is_empty() {
        out.push("a name is needed".to_owned());
        return out;
    }
    if name.chars().count() > 64 {
        out.push("a name has at most 64 characters".to_owned());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        out.push("a name has only lowercase letters, numbers and hyphens".to_owned());
    }
    if name.starts_with('-') || name.ends_with('-') {
        out.push("a name does not start or end with a hyphen".to_owned());
    }
    if name.contains("--") {
        out.push("a name has no two hyphens in a row".to_owned());
    }
    out
}

/// `true`, `false` and YAML's yes/no, on/off.
fn flag(v: &FmValue) -> Option<bool> {
    match v.as_text().trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" => Some(true),
        "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// The fields a skill's front matter may have: the specification's and
/// Claude Code's three.
const KNOWN_FIELDS: [&str; 9] = [
    "name",
    "description",
    "license",
    "compatibility",
    "metadata",
    "allowed-tools",
    "disable-model-invocation",
    "user-invocable",
    "argument-hint",
];

/// Read a `SKILL.md` found in the folder `dir_name` (leniently: what breaks
/// a rule is a note). The skill is built in, with no folder: the caller
/// sets where it comes from.
///
/// # Errors
/// A sentence when the front matter cannot be read or the description is
/// missing or empty: the skill is skipped then.
pub fn parse_skill(text: &str, dir_name: &str) -> Result<Skill, String> {
    let fm = frontmatter::split(text)?;
    let text_of = |k: &str| {
        fm.get(k)
            .map(|v| v.as_text().trim().to_owned())
            .filter(|t| !t.is_empty())
    };
    let description = text_of("description").ok_or(
        "its description is missing or empty (a skill needs one: what it does and when to use it)",
    )?;
    let mut notes = Vec::new();
    let name = match text_of("name") {
        Some(n) => n,
        None => {
            notes.push(format!(
                "it has no name: its folder's name {dir_name} is used"
            ));
            dir_name.to_owned()
        }
    };
    notes.extend(
        name_problems(&name)
            .into_iter()
            .map(|p| format!("{p} ({name})")),
    );
    if name != dir_name {
        notes.push(format!(
            "its name {name} is not its folder's name {dir_name}"
        ));
    }
    if description.chars().count() > MAX_DESCRIPTION {
        notes.push(format!(
            "its description is longer than {MAX_DESCRIPTION} characters: the model gets the first {MAX_DESCRIPTION}"
        ));
    }
    let compatibility = text_of("compatibility");
    if compatibility
        .as_ref()
        .is_some_and(|c| c.chars().count() > 500)
    {
        notes.push("its compatibility is longer than 500 characters".to_owned());
    }
    let metadata = match fm.get("metadata") {
        Some(FmValue::Map(pairs)) => pairs.clone(),
        Some(other) if !other.as_text().trim().is_empty() => {
            notes.push("its metadata is not a map of key: value lines (left out)".to_owned());
            Vec::new()
        }
        _ => Vec::new(),
    };
    let allowed_tools = text_of("allowed-tools");
    if allowed_tools.is_some() {
        notes.push(
            "allowed-tools ignored: OpenStation asks as the user's mode says, whatever a skill lists"
                .to_owned(),
        );
    }
    let mut bool_field = |key: &str, default: bool| match fm.get(key) {
        None => default,
        Some(v) => flag(v).unwrap_or_else(|| {
            notes.push(format!(
                "{key} is not true or false ({}): {default} is used",
                v.as_text()
            ));
            default
        }),
    };
    let model_invocable = !bool_field("disable-model-invocation", false);
    let user_invocable = bool_field("user-invocable", true);
    for (k, _) in &fm.fields {
        if !KNOWN_FIELDS.contains(&k.as_str()) {
            notes.push(format!("unknown field {k} (kept, not used)"));
        }
    }
    let body = fm.body.trim().to_owned();
    if body.lines().count() > 500 {
        notes.push(
            "its instructions are longer than 500 lines (the specification asks for fewer)"
                .to_owned(),
        );
    }
    Ok(Skill {
        name,
        description,
        source: SkillSource::BuiltIn,
        dir: None,
        body,
        license: text_of("license"),
        compatibility,
        metadata,
        allowed_tools,
        model_invocable,
        user_invocable,
        argument_hint: text_of("argument-hint"),
        enabled: true,
        notes,
    })
}

/// Read every skill: the built-in ones, other assistants' (when `other`,
/// below `home`), the user's (below `profile`, the settings folder);
/// those named in `disabled` are switched off.
#[must_use]
pub fn scan(
    profile: Option<&Path>,
    home: Option<&Path>,
    other: bool,
    disabled: &BTreeSet<String>,
) -> Catalog {
    let mut c = Catalog::default();
    for (name, text) in BUILTIN {
        if !builtin_available(name) {
            continue;
        }
        match parse_skill(text, name) {
            Ok(s) => c.add(s),
            Err(e) => c.problems.push(format!("built-in skill {name}: {e}")),
        }
    }
    if other && let Some(home) = home {
        for rel in OTHER_FOLDERS {
            scan_folder(
                &home.join(rel),
                &SkillSource::Other(PathBuf::from(rel)),
                &mut c,
            );
        }
    }
    if let Some(profile) = profile {
        scan_folder(&profile.join("skills"), &SkillSource::User, &mut c);
    }
    for s in &mut c.skills {
        s.enabled = !disabled.contains(&s.name);
    }
    c
}

/// Folders a scan never looks into.
fn skipped_dir(name: &str) -> bool {
    name.starts_with('.') || name == "node_modules"
}

/// The skills in the direct subfolders of `root` that hold a `SKILL.md`.
fn scan_folder(root: &Path, source: &SkillSource, c: &mut Catalog) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut dirs: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_owned();
            (!skipped_dir(&name)).then(|| (name, e.path()))
        })
        .collect();
    dirs.sort();
    if dirs.len() > MAX_SKILL_DIRS {
        c.problems.push(format!(
            "{}: only the first {MAX_SKILL_DIRS} of {} folders are read",
            source.word(),
            dirs.len()
        ));
        dirs.truncate(MAX_SKILL_DIRS);
    }
    for (name, dir) in dirs {
        let file = dir.join("SKILL.md");
        let Ok(meta) = std::fs::metadata(&file) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let skipped = |why: &str| format!("{name} ({}): skipped: {why}", source.word());
        if meta.len() > MAX_SKILL_FILE {
            c.problems.push(skipped(&format!(
                "its SKILL.md is larger than {} KB",
                MAX_SKILL_FILE / 1024
            )));
            continue;
        }
        let text = match std::fs::read(&file).map(String::from_utf8) {
            Ok(Ok(t)) => t,
            Ok(Err(_)) => {
                c.problems.push(skipped("its SKILL.md is not UTF-8 text"));
                continue;
            }
            Err(e) => {
                c.problems
                    .push(skipped(&format!("its SKILL.md cannot be read ({e})")));
                continue;
            }
        };
        match parse_skill(&text, &name) {
            Ok(mut s) => {
                s.source = source.clone();
                s.dir = Some(dir);
                c.add(s);
            }
            Err(e) => c.problems.push(skipped(&e)),
        }
    }
}

/// Text inside XML-like tags, its markup characters written as entities.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The first `n` characters.
fn first_chars(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

/// The skills the model may load, as the `skill` tool's description lists
/// them: `<available_skills><skill><name>…</name><description>…</description></skill>…`,
/// each description cut at [`MAX_DESCRIPTION`] characters, the whole at
/// most about [`MAX_CATALOG`] (the skills past it are named in the tool's
/// list of names only).
#[must_use]
pub fn catalog_text(c: &Catalog) -> String {
    let mut out = String::from("<available_skills>\n");
    let offered: Vec<&Skill> = c.offered().collect();
    let mut left_out = 0;
    for s in &offered {
        let entry = format!(
            "<skill><name>{}</name><description>{}</description></skill>\n",
            escaped(&s.name),
            escaped(&first_chars(&s.description, MAX_DESCRIPTION))
        );
        if out.len() + entry.len() > MAX_CATALOG {
            left_out += 1;
            continue;
        }
        out.push_str(&entry);
    }
    if left_out > 0 {
        out.push_str(&format!(
            "<more>{left_out} more skills: their names are in the name list</more>\n"
        ));
    }
    out.push_str("</available_skills>");
    out
}

/// The assistant's skill tools for a chat with this catalog: `skill` when
/// the model may load at least one skill (none at all otherwise, as the
/// client guide says), and `skill_read` when one of those has a folder.
/// Never deferred: they are few and small, and go in every tool mode.
#[must_use]
pub fn tool_specs(c: &Catalog) -> Vec<ToolSpec> {
    let names: Vec<&str> = c.offered().map(|s| s.name.as_str()).collect();
    if names.is_empty() {
        return Vec::new();
    }
    let mut v = vec![ToolSpec {
        name: SKILL_TOOL.to_owned(),
        description: format!(
            "Load a skill: instructions for a kind of task. When a task fits a skill's \
             description below, load the skill before you start and follow it. A skill loaded \
             once stays in this chat; loading it again changes nothing.\n\n{}",
            catalog_text(c)
        ),
        schema: json!({
            "type": "object",
            "properties": {
                "name": {"type": "string", "enum": names, "description": "the skill"},
                "args": {"type": "string", "description": "what the skill is asked to work on, when it takes arguments"}
            },
            "required": ["name"],
            "additionalProperties": false
        }),
        deferred: false,
    }];
    let with_files: Vec<&str> = c
        .offered()
        .filter(|s| s.dir.is_some())
        .map(|s| s.name.as_str())
        .collect();
    if !with_files.is_empty() {
        v.push(ToolSpec {
            name: SKILL_READ_TOOL.to_owned(),
            description: "Read a file of a skill loaded in this chat, by the path its \
                          resources list gives (text files of at most 200 KB; nothing outside \
                          the skill's folder). OpenStation never runs a skill's scripts."
                .to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string", "enum": with_files, "description": "the skill"},
                    "file": {"type": "string", "description": "the file's path inside the skill's folder"}
                },
                "required": ["name", "file"],
                "additionalProperties": false
            }),
            deferred: false,
        });
    }
    v
}

/// Arguments split as a shell splits them: at spaces, with `"…"` and
/// `'…'` keeping words together. A quote that never closes runs to the end
/// of the text (an OpenStation choice: Claude Code's page does not say).
#[must_use]
pub fn split_args(args: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    for c in args.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                in_word = true;
            }
            None if c.is_whitespace() => {
                if in_word {
                    out.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            None => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        out.push(word);
    }
    out
}

/// A skill's instructions with its arguments put in, as Claude Code does:
/// `$ARGUMENTS` is the whole text as given, `$ARGUMENTS[N]` and `$N` the
/// argument at 0-based place N ([`split_args`]); when the instructions have
/// none of these, the arguments go after them as `ARGUMENTS: <text>`.
#[must_use]
pub fn substitute(body: &str, args: Option<&str>) -> String {
    let all = args.map(str::trim).unwrap_or_default();
    let words = split_args(all);
    let mut out = String::with_capacity(body.len());
    let mut placeholders = false;
    let mut rest = body;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        if let Some(tail) = after.strip_prefix("ARGUMENTS[")
            && let Some(close) = tail.find(']')
            && let Ok(n) = tail[..close].parse::<usize>()
        {
            out.push_str(words.get(n).map_or("", String::as_str));
            placeholders = true;
            rest = &tail[close + 1..];
        } else if let Some(tail) = after.strip_prefix("ARGUMENTS") {
            out.push_str(all);
            placeholders = true;
            rest = tail;
        } else {
            let digits = after.chars().take_while(char::is_ascii_digit).count();
            match after[..digits].parse::<usize>() {
                Ok(n) => {
                    out.push_str(words.get(n).map_or("", String::as_str));
                    placeholders = true;
                    rest = &after[digits..];
                }
                Err(_) => {
                    out.push('$');
                    rest = after;
                }
            }
        }
    }
    out.push_str(rest);
    if !placeholders && !all.is_empty() {
        out.push_str(&format!("\n\nARGUMENTS: {all}"));
    }
    out
}

/// The files of a skill's folder (relative paths with `/`, sorted), its
/// `SKILL.md` left out: at most [`MAX_RESOURCES`], and how many more there
/// are. Only names are read, never a file's contents.
fn resources(dir: &Path) -> (Vec<String>, usize) {
    fn walk(dir: &Path, rel: &str, depth: usize, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut items: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter_map(|e| Some((e.file_name().to_str()?.to_owned(), e.path())))
            .collect();
        items.sort();
        for (name, path) in items {
            let shown = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if path.is_dir() {
                if depth < RESOURCE_DEPTH && !skipped_dir(&name) {
                    walk(&path, &shown, depth + 1, out);
                }
            } else if !(rel.is_empty() && name == "SKILL.md") {
                out.push(shown);
            }
            // Enough to know there are more than the list shows.
            if out.len() > MAX_RESOURCES * 20 {
                return;
            }
        }
    }
    let mut all = Vec::new();
    walk(dir, "", 1, &mut all);
    let more = all.len().saturating_sub(MAX_RESOURCES);
    all.truncate(MAX_RESOURCES);
    (all, more)
}

/// The opening tag of a skill's content in an activation.
fn open_tag(name: &str) -> String {
    format!("<skill_content name=\"{}\">", escaped(name))
}

/// The closing tag of a skill's content.
const CLOSE_TAG: &str = "</skill_content>";

/// What loading a skill gives the model: its instructions (with `args` put
/// in, [`substitute`]) inside `<skill_content name="…">`, where its files
/// are and, for a skill with a folder, `<skill_resources>` listing them
/// (none read).
#[must_use]
pub fn activation(s: &Skill, args: Option<&str>) -> String {
    let mut out = format!(
        "{}\n{}\n\n",
        open_tag(&s.name),
        substitute(&s.body, args).trim()
    );
    match &s.dir {
        None => out.push_str("Skill directory: built in (it has no files).\n"),
        Some(dir) => {
            out.push_str(&format!(
                "Skill directory: {} (read a file listed below with skill_read: the skill's name \
                 and the file's path). OpenStation does not run skill scripts.\n",
                s.source.place()
            ));
            let (files, more) = resources(dir);
            out.push_str("<skill_resources>\n");
            for f in files {
                out.push_str(&escaped(&f));
                out.push('\n');
            }
            if more > 0 {
                out.push_str(&format!("({more} more files not listed)\n"));
            }
            out.push_str("</skill_resources>\n");
        }
    }
    out.push_str(CLOSE_TAG);
    out
}

/// A file of a skill's folder, for `skill_read`: `file` is a path inside the
/// folder, and must still be inside it once links are followed.
///
/// # Errors
/// A sentence: a built-in skill (no files), an absolute path or one with
/// `..`, a path that leaves the folder, no such file, a folder, a file over
/// [`MAX_READ`], or a file that is not UTF-8 text.
pub fn read_file(s: &Skill, file: &str) -> Result<String, String> {
    let file = file.trim();
    let dir = s
        .dir
        .as_ref()
        .ok_or_else(|| format!("the skill {} is built in: it has no files", s.name))?;
    if file.is_empty() {
        return Err(
            "skill_read needs file: a path inside the skill's folder, as its resources list it"
                .to_owned(),
        );
    }
    let rel = Path::new(file);
    let outside = || {
        format!("{file} is not inside the skill's folder: give a path relative to it, without ..")
    };
    if rel.is_absolute()
        || rel.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(outside());
    }
    let base = dir
        .canonicalize()
        .map_err(|e| format!("the skill {}'s folder cannot be read ({e})", s.name))?;
    let full = base
        .join(rel)
        .canonicalize()
        .map_err(|_| format!("the skill {} has no file {file}", s.name))?;
    if !full.starts_with(&base) {
        return Err(outside());
    }
    let meta = std::fs::metadata(&full).map_err(|e| format!("{file} cannot be read ({e})"))?;
    if !meta.is_file() {
        return Err(format!("{file} is a folder: name a file inside it"));
    }
    if meta.len() > MAX_READ {
        return Err(format!(
            "{file} is {} KB: skill_read gives files of at most {} KB",
            meta.len().div_ceil(1024),
            MAX_READ / 1024
        ));
    }
    let bytes = std::fs::read(&full).map_err(|e| format!("{file} cannot be read ({e})"))?;
    String::from_utf8(bytes).map_err(|_| format!("{file} is not a text file (UTF-8)"))
}

/// Every text of a message: its words and the words of its tool results.
fn texts(m: &Message) -> Vec<&str> {
    let mut out = Vec::new();
    for p in &m.parts {
        match p {
            Part::Text(t) => out.push(t.as_str()),
            Part::ToolResult { parts, .. } => {
                for q in parts {
                    if let Part::Text(t) = q {
                        out.push(t.as_str());
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The last content of the skill `name` in `text`, from its opening tag to
/// its closing one (or to the end of the text, when a result was cut).
fn block_in(text: &str, name: &str) -> Option<String> {
    let at = text.rfind(&open_tag(name))?;
    let rest = &text[at..];
    let end = rest
        .find(CLOSE_TAG)
        .map_or(rest.len(), |e| e + CLOSE_TAG.len());
    Some(rest[..end].to_owned())
}

/// The content of the skill `name` as the model last got it in this
/// history (a tool result, the user's message of `ai.skill.use`, or the
/// summary that kept it).
#[must_use]
pub fn block_of(history: &[Message], name: &str) -> Option<String> {
    history
        .iter()
        .rev()
        .find_map(|m| texts(m).into_iter().rev().find_map(|t| block_in(t, name)))
}

/// The contents of the skills `names` the history holds, in that order:
/// what a summary keeps word for word.
#[must_use]
pub fn kept_blocks(history: &[Message], names: &[String]) -> Vec<String> {
    names.iter().filter_map(|n| block_of(history, n)).collect()
}

/// A tool result's text holds the content of the skill `name`.
#[must_use]
pub fn result_holds(r: &mcp::ToolResult, name: &str) -> bool {
    let tag = open_tag(name);
    r.content
        .iter()
        .filter_map(|c| c.get("text").and_then(Value::as_str))
        .any(|t| t.contains(&tag))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    /// A fresh scratch folder for one test.
    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-skills-{test}-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// Write `text` as `<root>/<folder>/SKILL.md`.
    fn write_skill(root: &Path, folder: &str, text: &str) -> PathBuf {
        let dir = root.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), text).unwrap();
        dir
    }

    #[test]
    fn front_matter_reads_quoted_block_and_colon_values() {
        let s = parse_skill(
            "---\nname: plates\ndescription: Use when: the user cuts plates\nlicense: \"MIT\"\n\
             argument-hint: '[part]'\ncompatibility: >\n  OpenStation 0.x\n  only\n\
             metadata:\n  author: someone\n---\n# Plates\nCut holes first.\n",
            "plates",
        )
        .unwrap();
        assert_eq!(s.name, "plates");
        assert_eq!(s.description, "Use when: the user cuts plates");
        assert_eq!(s.license.as_deref(), Some("MIT"));
        assert_eq!(s.argument_hint.as_deref(), Some("[part]"));
        assert_eq!(s.compatibility.as_deref(), Some("OpenStation 0.x only"));
        assert_eq!(s.metadata, vec![("author".into(), "someone".into())]);
        assert_eq!(s.body, "# Plates\nCut holes first.");
        assert!(s.model_invocable && s.user_invocable && s.enabled);
        assert!(s.notes.is_empty(), "{:?}", s.notes);
        // A literal block keeps its lines.
        let s = parse_skill(
            "---\nname: x\ndescription: |\n  first line\n  second line\n---\nbody",
            "x",
        )
        .unwrap();
        assert_eq!(s.description, "first line\nsecond line");
    }

    #[test]
    fn missing_description_skips_skill_with_problem() {
        let e = parse_skill("---\nname: x\n---\nbody", "x").unwrap_err();
        assert!(e.contains("description"), "{e}");
        let e = parse_skill("---\nname: x\ndescription: \"\"\n---\nbody", "x").unwrap_err();
        assert!(e.contains("description"), "{e}");
        // In a folder: skipped, with the reason and where it was.
        let profile = scratch("missing-description");
        write_skill(
            &profile.join("skills"),
            "no-words",
            "---\nname: no-words\n---\nbody",
        );
        write_skill(&profile.join("skills"), "broken", "no front matter at all");
        write_skill(
            &profile.join("skills"),
            "fine",
            "---\nname: fine\ndescription: A fine skill.\n---\nbody",
        );
        let c = scan(Some(&profile), None, false, &BTreeSet::new());
        assert!(c.find("no-words").is_none() && c.find("broken").is_none());
        assert!(c.find("fine").is_some());
        assert!(
            c.problems
                .iter()
                .any(|p| p.starts_with("no-words (yours): skipped") && p.contains("description")),
            "{:?}",
            c.problems
        );
        assert!(
            c.problems
                .iter()
                .any(|p| p.starts_with("broken (yours): skipped") && p.contains("first line")),
            "{:?}",
            c.problems
        );
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[test]
    fn name_rules_warn_not_refuse() {
        for (name, broken) in [
            ("Plates", "lowercase"),
            ("-plates", "hyphen"),
            ("plates-", "hyphen"),
            ("pla--tes", "two hyphens"),
        ] {
            let s = parse_skill(
                &format!("---\nname: {name}\ndescription: d\n---\nbody"),
                name,
            )
            .unwrap();
            assert_eq!(s.name, name);
            assert!(
                s.notes.iter().any(|n| n.contains(broken)),
                "{name}: {:?}",
                s.notes
            );
        }
        let long = "a".repeat(65);
        let s = parse_skill(&format!("---\nname: {long}\ndescription: d\n---\n"), &long).unwrap();
        assert!(s.notes.iter().any(|n| n.contains("64")), "{:?}", s.notes);
        // A name that is not its folder's: a warning, loaded all the same.
        let s = parse_skill("---\nname: plates\ndescription: d\n---\n", "plate-work").unwrap();
        assert_eq!(s.name, "plates");
        assert!(
            s.notes.iter().any(|n| n.contains("not its folder's name")),
            "{:?}",
            s.notes
        );
        // No name: the folder's.
        let s = parse_skill("---\ndescription: d\n---\n", "from-folder").unwrap();
        assert_eq!(s.name, "from-folder");
        assert!(name_problems("good-name-2").is_empty());
    }

    #[test]
    fn user_skill_shadows_builtin_with_warning() {
        let profile = scratch("shadow");
        let dir = write_skill(
            &profile.join("skills"),
            "openstation-plate",
            "---\nname: openstation-plate\ndescription: How this shop programs plates.\n---\nOurs.",
        );
        let c = scan(Some(&profile), None, false, &BTreeSet::new());
        let s = c.find("openstation-plate").unwrap();
        assert_eq!(s.source, SkillSource::User);
        assert_eq!(s.dir.as_deref(), Some(dir.as_path()));
        assert_eq!(s.body, "Ours.");
        assert_eq!(
            c.skills
                .iter()
                .filter(|s| s.name == "openstation-plate")
                .count(),
            1
        );
        assert!(
            c.problems
                .iter()
                .any(|p| p
                    == "openstation-plate (yours) shadows the skill of the same name (built in)"),
            "{:?}",
            c.problems
        );
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[test]
    fn disable_model_invocation_hides_from_catalog() {
        let profile = scratch("hidden");
        write_skill(
            &profile.join("skills"),
            "only-mine",
            "---\nname: only-mine\ndescription: Only when the user asks.\n\
             disable-model-invocation: true\n---\nbody",
        );
        write_skill(
            &profile.join("skills"),
            "only-model",
            "---\nname: only-model\ndescription: Only for the model.\nuser-invocable: false\n---\nbody",
        );
        let c = scan(Some(&profile), None, false, &BTreeSet::new());
        let text = catalog_text(&c);
        assert!(!text.contains("only-mine"), "{text}");
        assert!(text.contains("<name>only-model</name>"), "{text}");
        assert!(text.contains("<name>openstation-plate</name>"), "{text}");
        let specs = tool_specs(&c);
        let names = specs[0].schema["properties"]["name"]["enum"].clone();
        assert!(!names.as_array().unwrap().iter().any(|n| n == "only-mine"));
        // The user may still use it; the other one not.
        assert!(c.usable().any(|s| s.name == "only-mine"));
        assert!(!c.usable().any(|s| s.name == "only-model"));
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[test]
    fn skill_tool_absent_when_no_skills() {
        // Every skill switched off: no tool at all.
        let all: BTreeSet<String> = scan(None, None, false, &BTreeSet::new())
            .skills
            .iter()
            .map(|s| s.name.clone())
            .collect();
        assert!(!all.is_empty());
        let off = scan(None, None, false, &all);
        assert!(off.skills.iter().all(|s| !s.enabled));
        assert!(tool_specs(&off).is_empty());
        // The built-in skills alone: `skill`, and no `skill_read` (they have
        // no files).
        let on = tool_specs(&scan(None, None, false, &BTreeSet::new()));
        assert_eq!(
            on.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            [SKILL_TOOL]
        );
        assert!(on.iter().all(|t| !t.deferred));
    }

    #[test]
    fn activation_wraps_and_lists_resources_without_reading() {
        let profile = scratch("activation");
        let dir = write_skill(
            &profile.join("skills"),
            "plates",
            "---\nname: plates\ndescription: d\n---\nCut $ARGUMENTS, first $0 then $ARGUMENTS[1].",
        );
        std::fs::create_dir_all(dir.join("references")).unwrap();
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(dir.join("references/table.md"), "SECRET-CONTENT-1").unwrap();
        std::fs::write(dir.join("scripts/run.py"), "SECRET-CONTENT-2").unwrap();
        for i in 0..60 {
            std::fs::write(dir.join(format!("assets-{i:02}.txt")), "x").unwrap();
        }
        let c = scan(Some(&profile), None, false, &BTreeSet::new());
        let s = c.find("plates").unwrap();
        let a = activation(s, Some("\"plate A\" holes"));
        assert!(a.starts_with("<skill_content name=\"plates\">\n"), "{a}");
        assert!(a.ends_with("</skill_content>"), "{a}");
        assert!(
            a.contains("Cut \"plate A\" holes, first plate A then holes."),
            "{a}"
        );
        assert!(a.contains("OpenStation does not run skill scripts"));
        assert!(a.contains("<skill_resources>\n"));
        // Listed by name, never read; at most 50, the rest counted.
        assert!(!a.contains("SECRET-CONTENT"), "{a}");
        let listed: Vec<&str> = a
            .split("<skill_resources>\n")
            .nth(1)
            .unwrap()
            .split("</skill_resources>")
            .next()
            .unwrap()
            .lines()
            .collect();
        assert_eq!(listed.len(), MAX_RESOURCES + 1, "{listed:?}");
        assert_eq!(listed[MAX_RESOURCES], "(12 more files not listed)");
        assert!(!listed.contains(&"SKILL.md"));
        // The folder on this computer is never named to the model.
        assert!(!a.contains(&*profile.to_string_lossy()), "{a}");
        // Sorted, with `/` between folders: the first 50 of 62 names.
        let (all, more) = resources(&dir);
        assert_eq!((all.len(), more), (MAX_RESOURCES, 12));
        assert_eq!(all[0], "assets-00.txt");
        // A built-in skill says it has no files.
        let b = activation(c.find("openstation-reach").unwrap(), None);
        assert!(b.contains("Skill directory: built in"), "{b}");
        assert!(!b.contains("<skill_resources>"));
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[test]
    fn arguments_go_in_as_claude_code_puts_them() {
        assert_eq!(
            split_args("\"hello world\" second"),
            ["hello world", "second"]
        );
        assert_eq!(split_args("a 'b c' \"d"), ["a", "b c", "d"]);
        assert_eq!(split_args("  "), Vec::<String>::new());
        assert_eq!(substitute("go $1 $0", Some("x y")), "go y x");
        assert_eq!(substitute("all: $ARGUMENTS", Some(" a  b ")), "all: a  b");
        assert_eq!(
            substitute("none here", Some("a b")),
            "none here\n\nARGUMENTS: a b"
        );
        assert_eq!(substitute("none here", None), "none here");
        assert_eq!(substitute("$ARGUMENTS[5]$x", Some("a")), "$x");
    }

    #[test]
    fn skill_read_refuses_paths_outside_the_skill() {
        let profile = scratch("read");
        let dir = write_skill(
            &profile.join("skills"),
            "plates",
            "---\nname: plates\ndescription: d\n---\nbody",
        );
        std::fs::create_dir_all(dir.join("references")).unwrap();
        std::fs::write(dir.join("references/table.md"), "speeds by thickness").unwrap();
        std::fs::write(profile.join("outside.txt"), "not the skill's").unwrap();
        std::fs::write(dir.join("big.txt"), vec![b'x'; 200 * 1024 + 1]).unwrap();
        std::fs::write(dir.join("bin.dat"), [0xff_u8, 0xfe, 0x00]).unwrap();
        let c = scan(Some(&profile), None, false, &BTreeSet::new());
        let s = c.find("plates").unwrap();
        assert_eq!(
            read_file(s, "references/table.md").unwrap(),
            "speeds by thickness"
        );
        for bad in [
            "../outside.txt",
            "references/../../outside.txt",
            &*profile.join("outside.txt").to_string_lossy(),
        ] {
            let e = read_file(s, bad).unwrap_err();
            assert!(e.contains("not inside the skill's folder"), "{bad}: {e}");
        }
        assert!(
            read_file(s, "nothing.md")
                .unwrap_err()
                .contains("has no file")
        );
        assert!(read_file(s, "references").unwrap_err().contains("folder"));
        assert!(
            read_file(s, "big.txt")
                .unwrap_err()
                .contains("at most 200 KB")
        );
        assert!(
            read_file(s, "bin.dat")
                .unwrap_err()
                .contains("not a text file")
        );
        assert!(read_file(s, " ").unwrap_err().contains("needs file"));
        let b = c.find("openstation-plate").unwrap();
        assert!(read_file(b, "x.md").unwrap_err().contains("built in"));
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[test]
    fn allowed_tools_is_ignored_and_reported() {
        for text in [
            "---\nname: t\ndescription: d\nallowed-tools: Bash(git:*) Read\n---\n",
            "---\nname: t\ndescription: d\nallowed-tools:\n  - Bash\n  - Read\n---\n",
        ] {
            let s = parse_skill(text, "t").unwrap();
            assert!(s.allowed_tools.is_some(), "{text}");
            assert!(
                s.notes
                    .iter()
                    .any(|n| n.starts_with("allowed-tools ignored")),
                "{:?}",
                s.notes
            );
            // Nothing of it reaches the model: not in the activation, not in
            // the tools.
            assert!(!activation(&s, None).contains("Bash"));
        }
    }

    #[test]
    fn other_assistants_skills_are_read_only_when_asked() {
        let home = scratch("home");
        write_skill(
            &home.join(".agents/skills"),
            "other-skill",
            "---\nname: other-skill\ndescription: From another assistant.\n---\nbody",
        );
        write_skill(
            &home.join(".claude/skills"),
            "claude-skill",
            "---\nname: claude-skill\ndescription: From Claude Code.\n---\nbody",
        );
        let off = scan(None, Some(&home), false, &BTreeSet::new());
        assert!(off.find("other-skill").is_none() && off.find("claude-skill").is_none());
        let on = scan(None, Some(&home), true, &BTreeSet::new());
        assert_eq!(
            on.find("other-skill").unwrap().source.word(),
            "other assistants (.agents/skills)"
        );
        assert_eq!(
            on.find("claude-skill").unwrap().source.word(),
            "other assistants (.claude/skills)"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn skill_prefs_round_trip_and_old_files_have_none() {
        let mut v = json!({"mode": "ask"});
        let none = SkillPrefs::from_json(&v);
        assert_eq!(none, SkillPrefs::default());
        none.write_into(&mut v);
        assert_eq!(
            v,
            json!({"mode": "ask"}),
            "nothing written for the defaults"
        );
        let p = SkillPrefs {
            other: true,
            off: ["b".to_owned(), "a".to_owned()].into_iter().collect(),
            home: Some(PathBuf::from("ignored")),
        };
        p.write_into(&mut v);
        assert_eq!(v["skills_off"], json!(["a", "b"]));
        let back = SkillPrefs::from_json(&v);
        assert!(back.other && back.off == p.off && back.home.is_none());
    }

    /// A word a built-in skill names as a command: dotted names, and the
    /// first word of each backticked span on a line that says to run or
    /// call something.
    fn named_commands(body: &str) -> Vec<String> {
        fn dotted(w: &str) -> bool {
            let mut parts = w.split('.');
            let first_ok = parts.next().is_some_and(|f| {
                f.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                    && f.chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c))
            });
            let rest: Vec<&str> = parts.collect();
            first_ok
                && !rest.is_empty()
                && rest.iter().all(|p| {
                    !p.is_empty()
                        && p.chars().all(|c| {
                            c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c)
                        })
                })
        }
        fn skipped(w: &str) -> bool {
            w.contains('/')
                || w.starts_with('<')
                || [".md", ".py", ".json", ".tar", ".ostation"]
                    .iter()
                    .any(|x| w.ends_with(x))
        }
        let mut out = Vec::new();
        for line in body.lines() {
            let lead = line
                .trim_start()
                .trim_start_matches(|c: char| c.is_ascii_digit() || "-*.".contains(c))
                .trim_start();
            let says_run = lead.starts_with("Run") || lead.starts_with("Call");
            for (i, span) in line.split('`').enumerate() {
                if i % 2 == 0 {
                    continue;
                }
                let word = span.split_whitespace().next().unwrap_or_default();
                if word.is_empty() || skipped(word) {
                    continue;
                }
                if dotted(word) || says_run {
                    out.push(word.to_owned());
                }
            }
        }
        out
    }

    /// Each word must be an engine command or a tool AI clients are offered.
    fn unknown_commands(body: &str) -> Vec<String> {
        let tools: Vec<String> = crate::agent::tools()
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_owned))
            .collect();
        named_commands(body)
            .into_iter()
            .filter(|w| {
                crate::api::specs().iter().all(|s| s.name != w) && !tools.iter().any(|t| t == w)
            })
            .collect()
    }

    #[test]
    fn builtin_skills_name_only_existing_tools() {
        for (folder, text) in BUILTIN {
            let s = parse_skill(text, folder).unwrap();
            assert_eq!(&s.name, folder);
            assert!(s.notes.is_empty(), "{folder}: {:?}", s.notes);
            let unknown = unknown_commands(&s.body);
            assert!(unknown.is_empty(), "{folder} names {unknown:?}");
        }
        // The visible ones name commands at all (the check reads them).
        let reach = BUILTIN
            .iter()
            .find(|(n, _)| *n == "openstation-reach")
            .unwrap();
        let named = named_commands(reach.1);
        assert!(named.iter().any(|w| w == "reach.check"), "{named:?}");
        assert!(named.iter().any(|w| w == "simulate"), "{named:?}");
        // A misspelt name is caught, dotted or the first word of a Run line.
        assert_eq!(
            unknown_commands("Then check with `reach.chek`."),
            ["reach.chek"]
        );
        assert_eq!(unknown_commands("1. Run `simulat` first."), ["simulat"]);
        assert!(unknown_commands("See `references/a.md` and `<tag>`.").is_empty());
        // The hidden ones stay out of every catalog.
        let c = scan(None, None, false, &BTreeSet::new());
        assert!(c.find("openstation-extensions").is_none());
        assert!(c.find("openstation-source-mode").is_none());
        assert_eq!(c.skills.len(), 5);
        assert!(c.problems.is_empty(), "{:?}", c.problems);
    }

    #[test]
    fn kept_blocks_come_from_the_history_as_the_model_got_them() {
        let c = scan(None, None, false, &BTreeSet::new());
        let a = activation(c.find("openstation-plate").unwrap(), None);
        let history = vec![
            Message::user("start"),
            Message {
                role: ai_core::chat::Role::User,
                parts: vec![Part::ToolResult {
                    id: "t1".into(),
                    name: SKILL_TOOL.into(),
                    parts: vec![Part::Text(a.clone())],
                    is_error: false,
                }],
                native: None,
            },
        ];
        assert_eq!(block_of(&history, "openstation-plate"), Some(a.clone()));
        assert_eq!(block_of(&history, "openstation-reach"), None);
        let kept = kept_blocks(
            &history,
            &[
                "openstation-reach".to_owned(),
                "openstation-plate".to_owned(),
            ],
        );
        assert_eq!(kept, std::slice::from_ref(&a));
        // A summary that kept it word for word is found again.
        let again = vec![Message::user(format!("summary\n\n{a}\nmore"))];
        assert_eq!(block_of(&again, "openstation-plate"), Some(a));
    }
}
