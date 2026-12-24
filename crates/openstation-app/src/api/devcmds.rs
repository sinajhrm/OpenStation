//! Source mode's commands (M8 stage 6, its core: [`crate::source`]):
//!
//! - `dev.source.init root=`: set source mode up for OpenStation's sources
//!   (a git checkout as it is, a folder without git history copied into a
//!   private repository);
//! - `dev.source.status`, `dev.source.list`: what is set up, the branches
//!   and their uncommitted changes;
//! - `dev.source.branch name= from=`: a new branch `my/<name>` in a folder
//!   of its own (a git worktree);
//! - `dev.source.read|search|write|edit`: the file tools, inside one
//!   branch's folder only;
//! - `dev.source.diff`: the branch's change since it started;
//! - `dev.source.commit message=`, `dev.source.abort-merge`: git in the
//!   branch's folder;
//! - `dev.source.delete name=`: a branch, its folder and its builds gone;
//! - `dev.source.exec program= args=`: any other program in the branch's
//!   folder (the built-in assistant always asks first).
//!
//! None is offered to MCP clients or extensions; the built-in assistant is
//! offered them only when source mode is set up, with the rules in
//! [`crate::agent`]. Nothing here contacts another computer. The full
//! story: docs/decisions.md, package M8-6a1.

use super::{ApiError, Args, Call, Ctx, Outcome};
use crate::hook::AppAutomation;
use crate::source::{
    self, Argv, Branch, Changed, GitCmd, Place, SourceEnv, StartError, State, TreeKind,
};
use std::path::{Path, PathBuf};

/// The refusal of `dev.source.init` while the Developer switch is off.
pub const SOURCE_DEV_OFF: &str = "the Developer section is off: switch it on first (dev.enable \
                                  on=true, or Preferences, Developer); source mode was not set up";

/// The most lines `dev.source.read` returns at once.
const READ_ROWS: usize = 2000;

/// The most lines `dev.source.search` returns.
const SEARCH_ROWS: usize = 200;

/// The most lines of a diff returned at once.
const DIFF_ROWS: usize = 400;

/// The most lines of a change a card shows.
const CARD_ROWS: usize = 60;

/// The most lines of a program's output `dev.source.exec` returns, per
/// stream.
const OUTPUT_ROWS: usize = 200;

/// The longest commit message.
const MAX_MESSAGE: usize = 10_000;

/// The source-mode commands whose every file stays inside the branch's own
/// folder: for the built-in assistant they follow the user's mode (Plan
/// proposes, Ask shows the change, Auto applies it). Every other
/// source-mode command that is not reading always asks.
#[must_use]
pub fn stays_in_branch(command: &str) -> bool {
    matches!(
        command.to_ascii_lowercase().as_str(),
        "dev.source.branch"
            | "dev.source.write"
            | "dev.source.edit"
            | "dev.source.commit"
            | "dev.source.abort-merge"
    )
}

fn err(s: String) -> ApiError {
    ApiError::new(s)
}

/// The folders for this run.
fn env_for(ctx: &Ctx<'_>) -> Result<SourceEnv, ApiError> {
    source::env_of(&ctx.app.source, ctx.settings.as_deref()).map_err(err)
}

/// The folders, git there, and the state (set up).
fn ready_in(env: SourceEnv) -> Result<(SourceEnv, State), ApiError> {
    source::require_git(&env).map_err(err)?;
    let st = State::load(&env)
        .map_err(err)?
        .ok_or_else(|| ApiError::new(source::NOT_SET_UP))?;
    Ok((env, st))
}

fn ready(ctx: &Ctx<'_>) -> Result<(SourceEnv, State), ApiError> {
    ready_in(env_for(ctx)?)
}

/// The Developer switch is on: the window's settings, else those on disk.
/// A run with source folders of its own and no settings (tests) has no
/// switch to read, and the user's settings are never read for it.
fn developer_on(ctx: &Ctx<'_>) -> Result<(), ApiError> {
    let on = match (ctx.settings.as_deref(), &ctx.app.source) {
        (Some(s), _) => s.dev_enabled(),
        (None, Place::At(_)) => true,
        (None, _) => crate::settings::default_store()
            .map(crate::settings::Settings::load)
            .is_some_and(|s| s.dev_enabled()),
    };
    if on {
        Ok(())
    } else {
        Err(ApiError::new(SOURCE_DEV_OFF))
    }
}

/// A program's arguments as a person reads them (quoted where they hold a
/// space): only shown, never run.
fn shown_argv(argv: &Argv) -> String {
    let word = |w: &str| {
        if w.is_empty() || w.contains(char::is_whitespace) || w.contains('"') {
            format!("\"{}\"", w.replace('"', "\"\""))
        } else {
            w.to_owned()
        }
    };
    let mut out = word(&argv.program.to_string_lossy());
    for a in &argv.args {
        out.push(' ');
        out.push_str(&word(&a.to_string_lossy()));
    }
    out
}

/// A count with its noun.
fn many(n: usize, one: &str, more: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {more}")
    }
}

/// What the changes of a worktree come to, in words.
fn changes_words(env: &SourceEnv, b: &Branch) -> String {
    if !b.worktree.is_dir() {
        return format!("its folder {} is missing", b.worktree.display());
    }
    let mut words = match source::changes(env, &b.worktree) {
        Ok(c) if c.is_empty() => "no uncommitted change".to_owned(),
        Ok(c) => {
            let conflicts = c.iter().filter(|x| x.conflicted()).count();
            let mut w = many(c.len(), "uncommitted change", "uncommitted changes");
            if conflicts > 0 {
                w.push_str(&format!(", {}", many(conflicts, "conflict", "conflicts")));
            }
            w
        }
        Err(e) => format!("its changes cannot be read ({e})"),
    };
    if source::merging(env, &b.worktree).unwrap_or(false) {
        words.push_str(", a merge in progress");
    }
    words
}

// ---- init, status, list --------------------------------------------------

/// `dev.source.init`.
pub(super) fn init(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let env = env_for(ctx)?;
    developer_on(ctx)?;
    source::require_git(&env).map_err(err)?;
    let root = init_root(&env, a)?;
    let done = source::init(&env, &root).map_err(err)?;
    let st = &done.state;
    let message = if done.again {
        format!("source mode is already set up for {}", st.root.display())
    } else {
        match st.kind {
            TreeKind::Git => format!(
                "source mode is set up for {} (a git checkout on {} at {}); dev.source.branch \
                 name=<name> starts a branch of your own",
                st.root.display(),
                st.official.reference,
                source::short(&st.official.commit)
            ),
            TreeKind::Imported => format!(
                "source mode is set up for {}: it has no git history, so its {} are kept in a \
                 private repository on the branch {} ({}); dev.source.branch name=<name> starts \
                 a branch of your own",
                st.root.display(),
                many(done.copied, "file", "files"),
                source::OFFICIAL_BRANCH,
                source::short(&st.official.commit)
            ),
        }
    };
    let mut rows = state_rows(&env, st);
    if let Some(aside) = &done.damaged {
        rows.push(format!(
            "the earlier state file could not be read: it is kept as {}; branches it listed are \
             no longer known to source mode (their folders stay under {})",
            aside.display(),
            env.local.join("work").display()
        ));
    }
    Ok(Outcome {
        message,
        rows,
        reloaded: false,
    })
}

/// The sources' folder `init` is given, or the one found from the official
/// program.
fn init_root(env: &SourceEnv, a: &Args<'_>) -> Result<PathBuf, ApiError> {
    match a.text("root") {
        Some(r) => Ok(PathBuf::from(r)),
        None => source::guess_root(env.official_exe.as_deref()).ok_or_else(|| {
            ApiError::new(
                "no folder of OpenStation's sources was found around this program: give root= \
                 (the folder with Cargo.toml and crates/openstation-app)",
            )
        }),
    }
}

/// The rows that describe a set-up state.
fn state_rows(env: &SourceEnv, st: &State) -> Vec<String> {
    let mut rows = vec![match st.kind {
        TreeKind::Git => format!("sources: {} (a git checkout)", st.root.display()),
        TreeKind::Imported => format!(
            "sources: {} (no git history; private repository {})",
            st.root.display(),
            env.private_repo().display()
        ),
    }];
    rows.push(format!(
        "official: {} at {}",
        st.official.reference,
        source::short(&st.official.commit)
    ));
    rows.push(match &st.official.exe {
        Some(exe) => format!("official program: {}", exe.display()),
        None => "official program: not recorded".to_owned(),
    });
    rows.push(format!(
        "branch folders: {}",
        env.local.join("work").display()
    ));
    rows
}

/// `dev.source.status`.
pub(super) fn status(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let env = env_for(ctx)?;
    source::require_git(&env).map_err(err)?;
    let Some(st) = State::load(&env).map_err(err)? else {
        return Ok(Outcome::say(source::NOT_SET_UP));
    };
    let mut rows = state_rows(&env, &st);
    rows.push(format!("running now: {}", st.current));
    for b in &st.branches {
        rows.push(format!(
            "{}: {} (folder {})",
            b.name,
            changes_words(&env, b),
            b.worktree.display()
        ));
    }
    Ok(Outcome {
        message: format!(
            "source mode: {}; running now: {}",
            many(st.branches.len(), "branch", "branches"),
            st.current
        ),
        rows,
        reloaded: false,
    })
}

/// `dev.source.list`.
pub(super) fn list(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let env = env_for(ctx)?;
    source::require_git(&env).map_err(err)?;
    let Some(st) = State::load(&env).map_err(err)? else {
        return Ok(Outcome::say(source::NOT_SET_UP));
    };
    if st.branches.is_empty() {
        return Ok(Outcome::say(
            "no branch yet: dev.source.branch name=<name> makes one",
        ));
    }
    let rows = st
        .branches
        .iter()
        .map(|b| {
            format!(
                "{}  from {}  {}  not built",
                b.name,
                source::short(&b.base),
                changes_words(&env, b)
            )
        })
        .collect();
    Ok(Outcome {
        message: many(st.branches.len(), "branch", "branches"),
        rows,
        reloaded: false,
    })
}

// ---- branch --------------------------------------------------------------

/// A branch about to be made.
struct BranchPlan {
    name: String,
    path: PathBuf,
    from: String,
    commit: String,
    repo: PathBuf,
}

fn plan_branch(env: &SourceEnv, st: &State, a: &Args<'_>) -> Result<BranchPlan, ApiError> {
    let name = source::check_branch_name(a.need("name")?).map_err(err)?;
    if st.branch(&name).is_some() {
        return Err(ApiError::new(format!(
            "there is already a branch {name} (dev.source.list shows them)"
        )));
    }
    let repo = st.repo(env);
    if source::commit_of(env, &repo, &format!("refs/heads/{name}")).is_ok() {
        return Err(ApiError::new(format!(
            "the repository already has a branch {name} that source mode did not make: choose \
             another name"
        )));
    }
    let from = match a.text("from") {
        Some(f) => source::check_revision(f).map_err(err)?.to_owned(),
        None => st.official.reference.clone(),
    };
    let commit = source::commit_of(env, &repo, &from)
        .map_err(|_| ApiError::new(format!("from={from} names no commit in the sources")))?;
    let path = env.work_dir(&name);
    if path.exists() {
        return Err(ApiError::new(format!(
            "the folder {} is already there: remove it, or choose another name",
            path.display()
        )));
    }
    Ok(BranchPlan {
        name,
        path,
        from,
        commit,
        repo,
    })
}

/// `dev.source.branch`.
pub(super) fn branch(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let (env, mut st) = ready(ctx)?;
    let p = plan_branch(&env, &st, a)?;
    if let Some(parent) = p.path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| ApiError::new(format!("{} cannot be made: {e}", parent.display())))?;
    }
    source::git_ok(
        &env,
        &p.repo,
        &GitCmd::WorktreeAdd {
            branch: p.name.clone(),
            path: p.path.clone(),
            from: p.commit.clone(),
        },
    )
    .map_err(err)?;
    st.branches.push(Branch {
        name: p.name.clone(),
        worktree: p.path.clone(),
        base: p.commit.clone(),
    });
    st.save(&env).map_err(err)?;
    Ok(Outcome::say(format!(
        "{} is ready in {} (from {} at {}); its changes stay there until you commit them",
        p.name,
        p.path.display(),
        p.from,
        source::short(&p.commit)
    )))
}

// ---- The file tools ------------------------------------------------------

/// `dev.source.read`.
pub(super) fn read(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let (_, st) = ready(ctx)?;
    let b = st.pick(a.text("branch")).map_err(err)?;
    let f = source::inside(&b.worktree, a.need("path")?).map_err(err)?;
    let text = source::read_text(&f).map_err(err)?;
    let range = a
        .text("lines")
        .map(source::parse_lines)
        .transpose()
        .map_err(err)?;
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    if total == 0 {
        return Ok(Outcome::say(format!("{} on {} is empty", f.rel, b.name)));
    }
    let (first, last) = range.unwrap_or((1, None));
    if first > total {
        return Err(ApiError::new(format!(
            "lines={first}-: {} has {} lines",
            f.rel, total
        )));
    }
    let asked_last = last.unwrap_or(total).min(total);
    let last = asked_last.min(first + READ_ROWS - 1);
    let rows = (first..=last)
        .map(|n| format!("{n:>5}  {}", lines[n - 1]))
        .collect();
    let more = if last < asked_last {
        format!("; lines={}- reads on", last + 1)
    } else {
        String::new()
    };
    Ok(Outcome {
        message: format!(
            "{} on {}: lines {first}-{last} of {total}{more}",
            f.rel, b.name
        ),
        rows,
        reloaded: false,
    })
}

/// `dev.source.search`.
pub(super) fn search(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let (_, st) = ready(ctx)?;
    let b = st.pick(a.text("branch")).map_err(err)?;
    let text = a.need("text")?;
    let (rows, total) = source::search(&b.worktree, text, a.text("glob"), SEARCH_ROWS);
    let message = match total {
        0 => format!("no line on {} holds that text", b.name),
        n if n > rows.len() => format!(
            "{} on {} (the first {} shown; glob= narrows it)",
            many(n, "line", "lines"),
            b.name,
            rows.len()
        ),
        n => format!("{} on {}", many(n, "line", "lines"), b.name),
    };
    Ok(Outcome {
        message,
        rows,
        reloaded: false,
    })
}

/// A whole file about to be written.
struct WritePlan {
    branch: String,
    file: source::Inside,
    old: Option<String>,
    new: String,
}

fn plan_write(st: &State, a: &Args<'_>) -> Result<WritePlan, ApiError> {
    let b = st.pick(a.text("branch")).map_err(err)?;
    let file = source::inside(&b.worktree, a.need("path")?).map_err(err)?;
    if file.abs.is_dir() {
        return Err(ApiError::new(format!(
            "{} is a folder, not a file",
            file.rel
        )));
    }
    let old = if file.abs.exists() {
        source::read_text(&file).ok()
    } else {
        None
    };
    // The value as given, not trimmed: a file's last line end counts.
    let new = a.call().get("text").unwrap_or_default().to_owned();
    Ok(WritePlan {
        branch: b.name.clone(),
        file,
        old,
        new,
    })
}

fn write_file(file: &source::Inside, text: &str) -> Result<(), ApiError> {
    if let Some(parent) = file.abs.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| ApiError::new(format!("{} cannot be made: {e}", parent.display())))?;
    }
    std::fs::write(&file.abs, text)
        .map_err(|e| ApiError::new(format!("{} cannot be written: {e}", file.rel)))
}

/// `dev.source.write`.
pub(super) fn write(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let (_, st) = ready(ctx)?;
    let p = plan_write(&st, a)?;
    let new_file = !p.file.abs.exists();
    write_file(&p.file, &p.new)?;
    Ok(Outcome::say(format!(
        "wrote {} on {} ({}{})",
        p.file.rel,
        p.branch,
        many(p.new.lines().count(), "line", "lines"),
        if new_file { ", a new file" } else { "" }
    )))
}

/// An exact replacement about to be made.
struct EditPlan {
    branch: String,
    file: source::Inside,
    old: String,
    new: String,
    places: usize,
}

fn plan_edit(st: &State, a: &Args<'_>) -> Result<EditPlan, ApiError> {
    let b = st.pick(a.text("branch")).map_err(err)?;
    let file = source::inside(&b.worktree, a.need("path")?).map_err(err)?;
    let text = source::read_text(&file).map_err(err)?;
    // The values as given, not trimmed: spaces and line ends must match.
    let old = a.call().get("old").unwrap_or_default();
    let new = a.call().get("new").unwrap_or_default();
    let all = a.flag_or("all", false)?;
    let (changed, places) = source::replace_text(&text, old, new, all)
        .map_err(|e| ApiError::new(format!("{}: {e}", file.rel)))?;
    Ok(EditPlan {
        branch: b.name.clone(),
        file,
        old: text,
        new: changed,
        places,
    })
}

/// `dev.source.edit`.
pub(super) fn edit(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let (_, st) = ready(ctx)?;
    let p = plan_edit(&st, a)?;
    write_file(&p.file, &p.new)?;
    Ok(Outcome::say(format!(
        "changed {} in {} on {}",
        many(p.places, "place", "places"),
        p.file.rel,
        p.branch
    )))
}

// ---- diff, commit, abort-merge -------------------------------------------

/// `dev.source.diff`.
pub(super) fn diff(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let (env, st) = ready(ctx)?;
    let b = st.pick(a.text("branch")).map_err(err)?;
    let only_stat = a.flag_or("stat", false)?;
    // Every change staged into a copy of the index, so new files show and
    // the real index (a merge's conflicts, what the user staged) stays as
    // it is: reading changes nothing.
    let kinds: &[(bool, bool)] = if only_stat {
        &[(true, false)]
    } else {
        &[(true, false), (false, false)]
    };
    let diffs = source::change_diffs(&env, &b.worktree, &b.base, kinds).map_err(err)?;
    let text = |i: usize| {
        diffs
            .get(i)
            .map(|d| String::from_utf8_lossy(d).into_owned())
            .unwrap_or_default()
    };
    let stat = text(0);
    let stat_lines: Vec<String> = stat.lines().map(str::to_owned).collect();
    if stat_lines.is_empty() {
        return Ok(Outcome::say(format!(
            "no change on {} since it started (from {})",
            b.name,
            source::short(&b.base)
        )));
    }
    let summary = stat_lines
        .last()
        .map(|l| l.trim().to_owned())
        .unwrap_or_default();
    let mut rows = stat_lines;
    if !only_stat {
        let full = text(1);
        rows.push(String::new());
        rows.extend(full.lines().map(str::to_owned));
    }
    let rows = source::cap_rows(rows, DIFF_ROWS);
    Ok(Outcome {
        message: format!(
            "the change on {} since {}: {summary}",
            b.name,
            source::short(&b.base)
        ),
        rows,
        reloaded: false,
    })
}

/// A conflict marker git leaves in a file (at the start of a line).
fn has_markers(text: &str) -> bool {
    text.lines()
        .any(|l| l.starts_with("<<<<<<< ") || l == "=======" || l.starts_with(">>>>>>> "))
}

/// The lines that open and close a conflict git left (a file may hold a
/// line of seven `=` for other reasons, so that one alone does not count).
fn has_conflict_ends(text: &str) -> bool {
    text.lines()
        .any(|l| l.starts_with("<<<<<<< ") || l.starts_with(">>>>>>> "))
}

/// A commit about to be made.
struct CommitPlan {
    branch: String,
    worktree: PathBuf,
    message: String,
    files: Vec<Changed>,
    merge: bool,
}

fn plan_commit(env: &SourceEnv, st: &State, a: &Args<'_>) -> Result<CommitPlan, ApiError> {
    let b = st.pick(a.text("branch")).map_err(err)?;
    let message = a.need("message")?;
    if message.chars().count() > MAX_MESSAGE || message.contains('\0') {
        return Err(ApiError::new(format!(
            "message= is longer than {MAX_MESSAGE} characters or holds a NUL"
        )));
    }
    if !source::has_identity(env, &b.worktree).map_err(err)? {
        return Err(ApiError::new(
            "git has no e-mail address for your commits: set your name and e-mail for git (git \
             config --global user.name \"Your Name\" and git config --global user.email \
             you@example.com), then commit again; source mode never makes one up",
        ));
    }
    let merge = source::merging(env, &b.worktree).map_err(err)?;
    let files = source::changes(env, &b.worktree).map_err(err)?;
    if files.is_empty() && !merge {
        return Err(ApiError::new(format!(
            "nothing to commit on {}: no file changed since its last commit",
            b.name
        )));
    }
    // A conflicted file is ready when no marker is left in it. The files
    // git still holds as unmerged are read for any marker; during a merge,
    // every other changed file too for the lines that open and close a
    // conflict (a conflict staged earlier, by the user or by an older
    // OpenStation, no longer shows as unmerged).
    let mut conflicted: Vec<String> = if merge {
        source::unmerged(env, &b.worktree).map_err(err)?
    } else {
        Vec::new()
    };
    for c in files.iter().filter(|c| c.conflicted()) {
        if !conflicted.contains(&c.path) {
            conflicted.push(c.path.clone());
        }
    }
    let read = |p: &str| std::fs::read_to_string(b.worktree.join(p)).ok();
    let mut left: Vec<&str> = conflicted
        .iter()
        .filter(|p| read(p).is_some_and(|t| has_markers(&t)))
        .map(String::as_str)
        .collect();
    if merge {
        for c in files.iter().filter(|c| !conflicted.contains(&c.path)) {
            if read(&c.path).is_some_and(|t| has_conflict_ends(&t)) {
                left.push(c.path.as_str());
            }
        }
    }
    if !left.is_empty() {
        return Err(ApiError::new(format!(
            "{} still hold conflict markers: resolve them (dev.source.read and \
             dev.source.edit), or dev.source.abort-merge; nothing was committed",
            left.join(", ")
        )));
    }
    Ok(CommitPlan {
        branch: b.name.clone(),
        worktree: b.worktree.clone(),
        message: message.to_owned(),
        files,
        merge,
    })
}

/// `dev.source.commit`.
pub(super) fn commit(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let (env, st) = ready(ctx)?;
    let p = plan_commit(&env, &st, a)?;
    source::git_ok(&env, &p.worktree, &GitCmd::AddAll).map_err(err)?;
    source::git_ok(
        &env,
        &p.worktree,
        &GitCmd::Commit {
            message: p.message.clone(),
            as_openstation: false,
        },
    )
    .map_err(err)?;
    let sha = source::commit_of(&env, &p.worktree, "HEAD").map_err(err)?;
    Ok(Outcome::say(format!(
        "committed {} on {} as {}{}",
        many(p.files.len(), "file", "files"),
        p.branch,
        source::short(&sha),
        if p.merge {
            " (the merge is complete)"
        } else {
            ""
        }
    )))
}

/// The branch of `abort-merge`, with a merge in progress.
fn plan_abort<'s>(env: &SourceEnv, st: &'s State, a: &Args<'_>) -> Result<&'s Branch, ApiError> {
    let b = st.pick(a.text("branch")).map_err(err)?;
    if !source::merging(env, &b.worktree).map_err(err)? {
        return Err(ApiError::new(format!(
            "no merge is in progress on {}",
            b.name
        )));
    }
    Ok(b)
}

/// `dev.source.abort-merge`.
pub(super) fn abort_merge(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let (env, st) = ready(ctx)?;
    let b = plan_abort(&env, &st, a)?;
    source::git_ok(&env, &b.worktree, &GitCmd::MergeAbort).map_err(err)?;
    Ok(Outcome::say(format!(
        "the merge on {} was aborted: its files are as they were before it",
        b.name
    )))
}

// ---- delete --------------------------------------------------------------

/// The branches `delete` names, each checked.
fn plan_delete(
    env: &SourceEnv,
    st: &State,
    a: &Args<'_>,
) -> Result<Vec<(Branch, usize)>, ApiError> {
    let force = a.flag_or("force", false)?;
    let mut out: Vec<(Branch, usize)> = Vec::new();
    for name in a
        .need("name")?
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        let full = source::full_branch_name(name);
        let b = st.branch(&full).cloned().ok_or_else(|| {
            ApiError::new(format!("there is no branch {full}; nothing was deleted"))
        })?;
        if out.iter().any(|(x, _)| x.name == b.name) {
            continue;
        }
        if st.current == b.name {
            return Err(ApiError::new(format!(
                "{full} is the build running now: go back to the official build first; nothing \
                 was deleted"
            )));
        }
        let dirty = if b.worktree.is_dir() {
            source::changes(env, &b.worktree).map_err(err)?.len()
        } else {
            0
        };
        if dirty > 0 && !force {
            return Err(ApiError::new(format!(
                "{full} has {}: commit them, or give force=true to delete them too; nothing was \
                 deleted",
                many(dirty, "uncommitted change", "uncommitted changes")
            )));
        }
        out.push((b, dirty));
    }
    Ok(out)
}

/// `<slug>-<7 hex>` or `<slug>-<7 hex>-dirty<n>`: a build folder of the
/// branch with this slug.
fn is_build_of(folder: &str, slug: &str) -> bool {
    let Some(rest) = folder.strip_prefix(slug).and_then(|r| r.strip_prefix('-')) else {
        return false;
    };
    // A name read from disk: cut only where a character ends (none of
    // these is a build's name otherwise).
    let (Some(sha), Some(tail)) = (rest.get(..7), rest.get(7..)) else {
        return false;
    };
    sha.chars().all(|c| c.is_ascii_hexdigit())
        && (tail.is_empty()
            || tail
                .strip_prefix("-dirty")
                .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())))
}

/// Remove a folder of source mode's own (under its folder only).
fn remove_own(env: &SourceEnv, dir: &Path) -> Result<bool, ApiError> {
    if !dir.starts_with(&env.local) || !dir.exists() {
        return Ok(false);
    }
    std::fs::remove_dir_all(dir)
        .map(|()| true)
        .map_err(|e| ApiError::new(format!("{} cannot be removed: {e}", dir.display())))
}

/// `dev.source.delete`.
pub(super) fn delete(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let (env, mut st) = ready(ctx)?;
    let plan = plan_delete(&env, &st, a)?;
    let force = a.flag_or("force", false)?;
    let repo = st.repo(&env);
    let mut rows = Vec::new();
    for (b, _) in &plan {
        if b.worktree.is_dir() {
            source::git_ok(
                &env,
                &repo,
                &GitCmd::WorktreeRemove {
                    path: b.worktree.clone(),
                    force,
                },
            )
            .map_err(err)?;
        } else {
            // Its folder went another way: git forgets it.
            source::git_ok(&env, &repo, &GitCmd::WorktreePrune).map_err(err)?;
        }
        source::git_ok(
            &env,
            &repo,
            &GitCmd::BranchDelete {
                branch: b.name.clone(),
            },
        )
        .map_err(err)?;
        let slug = source::slug(&b.name);
        let mut freed = Vec::new();
        if remove_own(&env, &env.target_dir(&b.name))? {
            freed.push("its build folder".to_owned());
        }
        if let Ok(entries) = std::fs::read_dir(env.builds_dir()) {
            for e in entries.flatten() {
                if is_build_of(&e.file_name().to_string_lossy(), &slug)
                    && remove_own(&env, &e.path())?
                {
                    freed.push(format!("build {}", e.file_name().to_string_lossy()));
                }
            }
        }
        st.branches.retain(|x| x.name != b.name);
        st.failed_starts.remove(&b.name);
        st.save(&env).map_err(err)?;
        rows.push(if freed.is_empty() {
            format!("{}: deleted", b.name)
        } else {
            format!("{}: deleted, with {}", b.name, freed.join(", "))
        });
    }
    Ok(Outcome {
        message: format!("deleted {}", many(plan.len(), "branch", "branches")),
        rows,
        reloaded: false,
    })
}

// ---- exec ----------------------------------------------------------------

/// The program `exec` would start, and where.
fn plan_exec(st: &State, a: &Args<'_>) -> Result<(String, Argv), ApiError> {
    let b = st.pick(a.text("branch")).map_err(err)?;
    let program = a.need("program")?;
    let lower = program.to_ascii_lowercase();
    if lower.ends_with(".bat") || lower.ends_with(".cmd") {
        return Err(ApiError::new(format!(
            "program={program} is a batch file, which Windows runs through cmd.exe with its own \
             reading of the arguments: name the program it starts instead"
        )));
    }
    let args = source::split_args(a.call().get("args").unwrap_or_default()).map_err(err)?;
    Ok((
        b.name.clone(),
        Argv {
            program: PathBuf::from(program),
            args: args.into_iter().map(Into::into).collect(),
            cwd: b.worktree.clone(),
        },
    ))
}

/// Up to `cap` lines of a stream, under a heading.
fn stream_rows(rows: &mut Vec<String>, heading: &str, text: &str, cap: usize) {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return;
    }
    rows.push(heading.to_owned());
    let skip = lines.len().saturating_sub(cap);
    if skip > 0 {
        rows.push(format!("  ... the first {skip} lines left out"));
    }
    rows.extend(lines[skip..].iter().map(|l| format!("  {l}")));
}

/// `dev.source.exec`.
pub(super) fn exec(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let (_, st) = ready(ctx)?;
    let (branch, argv) = plan_exec(&st, a)?;
    let program = argv.program.to_string_lossy().into_owned();
    let ran = source::run_program(&argv, &[], &[], source::EXEC_TIMEOUT).map_err(|e| match e {
        StartError::NotFound => ApiError::new(format!(
            "program={program} was not found: give its full path, or put it on the PATH"
        )),
        StartError::Other(why) => ApiError::new(why),
    })?;
    let mut rows = vec![format!("ran on {branch}: {}", shown_argv(&argv))];
    stream_rows(&mut rows, "output:", &ran.out(), OUTPUT_ROWS);
    stream_rows(&mut rows, "errors:", &ran.err(), OUTPUT_ROWS);
    if ran.held {
        rows.push(
            "a program it started still held its output when it ended: that program may still \
             be running (it was not ended), and what it writes later is not shown"
                .to_owned(),
        );
    }
    let message = if ran.timed_out {
        format!(
            "{program} did not end within {} s and was ended",
            source::EXEC_TIMEOUT.as_secs()
        )
    } else {
        match ran.code {
            Some(c) => format!("{program} ended with exit code {c}"),
            None => format!("{program} was ended before it finished"),
        }
    };
    Ok(Outcome {
        message,
        rows,
        reloaded: false,
    })
}

// ---- What the built-in assistant's card shows ----------------------------

/// What a source-mode command would do, for the built-in assistant's card,
/// worked out without changing anything: the change a write or an edit
/// makes, the branch about to be made, the files a commit takes, the exact
/// program `exec` starts.
///
/// # Errors
/// The refusal the command itself would give (a path outside the branch's
/// folder, a name already taken, ...).
pub fn preview(app: &AppAutomation, call: &Call) -> Result<Vec<String>, ApiError> {
    super::check_call(call)?;
    let a = Args { call };
    let env = source::env_of(&app.source, None).map_err(err)?;
    let name = call.name.to_ascii_lowercase();
    if name == "dev.source.init" {
        source::require_git(&env).map_err(err)?;
        let root = init_root(&env, &a)?;
        return Ok(vec![
            format!("set source mode up for {}", root.display()),
            format!(
                "its state and the branches' folders go into {}; sources without git history \
                 are copied into a private repository there",
                env.local.display()
            ),
        ]);
    }
    let (env, st) = ready_in(env)?;
    match name.as_str() {
        "dev.source.branch" => {
            let p = plan_branch(&env, &st, &a)?;
            Ok(vec![
                format!(
                    "new branch {} from {} ({})",
                    p.name,
                    p.from,
                    source::short(&p.commit)
                ),
                format!("in its own folder {}", p.path.display()),
            ])
        }
        "dev.source.write" => {
            let p = plan_write(&st, &a)?;
            let mut rows = vec![format!(
                "write {} on {}{}",
                p.file.rel,
                p.branch,
                if p.file.abs.exists() {
                    ""
                } else {
                    " (a new file)"
                }
            )];
            rows.extend(source::change_rows(
                p.old.as_deref().unwrap_or_default(),
                &p.new,
                CARD_ROWS,
            ));
            Ok(rows)
        }
        "dev.source.edit" => {
            let p = plan_edit(&st, &a)?;
            let mut rows = vec![format!(
                "change {} in {} on {}",
                many(p.places, "place", "places"),
                p.file.rel,
                p.branch
            )];
            rows.extend(source::change_rows(&p.old, &p.new, CARD_ROWS));
            Ok(rows)
        }
        "dev.source.commit" => {
            let p = plan_commit(&env, &st, &a)?;
            let first = p.message.lines().next().unwrap_or_default();
            let mut rows = vec![format!(
                "commit {} on {}: {first}",
                many(p.files.len(), "file", "files"),
                p.branch
            )];
            rows.extend(
                p.files
                    .iter()
                    .map(|c| format!("{} {}", c.status.trim(), c.path)),
            );
            Ok(source::cap_rows(rows, CARD_ROWS))
        }
        "dev.source.abort-merge" => {
            let b = plan_abort(&env, &st, &a)?;
            Ok(vec![format!(
                "abort the merge in progress on {}: its files go back to how they were before it",
                b.name
            )])
        }
        "dev.source.delete" => {
            let plan = plan_delete(&env, &st, &a)?;
            let mut rows = Vec::new();
            for (b, dirty) in plan {
                rows.push(format!(
                    "delete {}: its folder {}, the branch and its builds",
                    b.name,
                    b.worktree.display()
                ));
                if dirty > 0 {
                    rows.push(format!(
                        "  its {} are lost",
                        many(dirty, "uncommitted change", "uncommitted changes")
                    ));
                }
            }
            Ok(rows)
        }
        "dev.source.exec" => {
            let (branch, argv) = plan_exec(&st, &a)?;
            Ok(vec![
                format!("run a program in the folder of {branch}:"),
                shown_argv(&argv),
                format!("(stopped after {} s)", source::EXEC_TIMEOUT.as_secs()),
            ])
        }
        _ => Ok(vec![format!("run {}", call.masked())]),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::agent::{always_asks, is_reading, spec_of, tool_name};
    use crate::api::{self, CmdKind};

    /// The kinds of the plan's table, none offered to AI clients by the
    /// tool list, none an undo step.
    #[test]
    fn source_commands_have_the_kinds_of_the_plan_and_are_hidden() {
        let want = [
            ("dev.source.init", CmdKind::File),
            ("dev.source.status", CmdKind::Read),
            ("dev.source.branch", CmdKind::File),
            ("dev.source.list", CmdKind::Read),
            ("dev.source.read", CmdKind::Read),
            ("dev.source.search", CmdKind::Read),
            ("dev.source.write", CmdKind::File),
            ("dev.source.edit", CmdKind::File),
            ("dev.source.diff", CmdKind::Read),
            ("dev.source.commit", CmdKind::File),
            ("dev.source.delete", CmdKind::File),
            ("dev.source.abort-merge", CmdKind::File),
            ("dev.source.exec", CmdKind::File),
        ];
        let listed: Vec<&str> = api::specs()
            .iter()
            .filter(|s| s.name.starts_with("dev.source."))
            .map(|s| s.name)
            .collect();
        assert_eq!(listed, want.map(|(n, _)| n));
        for (name, kind) in want {
            let s = api::find(name).unwrap();
            assert_eq!(s.kind, kind, "{name}");
            assert!(!s.edits, "{name}");
            assert!(spec_of(&tool_name(name)).is_none(), "{name}");
            assert!(!is_reading(s), "{name}: hidden, so no AI client's reading");
            assert_eq!(always_asks(s), kind == CmdKind::File, "{name}");
            // Only the File commands that stay in a branch's folder follow
            // the mode; init, delete and exec do not.
            assert_eq!(
                stays_in_branch(name),
                matches!(
                    name,
                    "dev.source.branch"
                        | "dev.source.write"
                        | "dev.source.edit"
                        | "dev.source.commit"
                        | "dev.source.abort-merge"
                ),
                "{name}"
            );
        }
    }

    #[test]
    fn build_folders_are_matched_by_their_whole_name() {
        assert!(is_build_of("my-x-0123abc", "my-x"));
        assert!(is_build_of("my-x-0123abc-dirty2", "my-x"));
        assert!(!is_build_of("my-x-1234567-0123abc", "my-x-1"));
        assert!(!is_build_of("my-xy-0123abc", "my-x"));
        assert!(!is_build_of("my-x-0123ab", "my-x"));
        assert!(!is_build_of("my-x-0123abz", "my-x"));
        assert!(!is_build_of("my-x-0123abc-dirty", "my-x"));
        // Names that are not a build's, cut inside a character or too
        // short: no panic, no match.
        assert!(!is_build_of("my-x-abcdef\u{e9}", "my-x"));
        assert!(!is_build_of("my-x-abcdef\u{fffd}", "my-x"));
        assert!(!is_build_of("my-x-\u{e9}\u{e9}\u{e9}\u{e9}", "my-x"));
        assert!(!is_build_of("my-x-", "my-x"));
        assert!(!is_build_of("my-x-0123abc-dirty\u{e9}", "my-x"));
        assert!(has_conflict_ends("a\n>>>>>>> main\n"));
        assert!(!has_conflict_ends("Title\n=======\n"));
        assert!(has_markers(
            "a\n<<<<<<< HEAD\nb\n=======\nc\n>>>>>>> my/x\n"
        ));
        assert!(!has_markers("a\n<<<<<<<b\n"));
    }

    /// Every command refuses in a run that keeps away from the source
    /// folders (the default of a new facade), without touching anything.
    #[test]
    fn a_run_without_source_folders_refuses_every_source_command() {
        let mut app = AppAutomation::new(crate::state::AppState::demo());
        assert_eq!(app.source, Place::Off);
        for s in api::specs()
            .iter()
            .filter(|s| s.name.starts_with("dev.source."))
        {
            let mut call = Call::new(s.name);
            for p in s.params.iter().filter(|p| p.required) {
                call = call.with(p.key, "x");
            }
            let mut ctx = Ctx {
                app: &mut app,
                settings: None,
            };
            let e = api::run(&mut ctx, &call).unwrap_err();
            assert_eq!(e.message, source::NOT_HERE, "{}", s.name);
        }
        // Settings kept in memory never reach the user's folders either.
        app.source = Place::User;
        let mut settings = crate::settings::Settings::in_memory();
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut settings),
        };
        let e = api::run(&mut ctx, &Call::new("dev.source.status")).unwrap_err();
        assert_eq!(e.message, source::NOT_HERE);
    }
}
