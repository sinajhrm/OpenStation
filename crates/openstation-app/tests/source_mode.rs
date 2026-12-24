//! Source mode's core (M8-6a1): setting up, branches in worktrees of their
//! own, the file tools, the diff, commits, and the built-in assistant's
//! rules for these commands.
//!
//! Every repository here is a fixture in a temporary folder of the test's
//! own; git runs with an empty global settings file
//! (`GIT_CONFIG_GLOBAL`), no system settings (`GIT_CONFIG_NOSYSTEM`), no
//! prompt (`GIT_TERMINAL_PROMPT=0`, set by source mode itself), a fixed
//! author, and a ceiling at the fixture's folder, so no test reads the
//! user's git settings or reaches a real repository. Nothing here uses the
//! network. Git is needed (it is on the CI runners of all three systems).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use mcp::{Map, ToolCall, ToolReply, Value, json};
use openstation_app::agent::{self, Env, Next};
use openstation_app::api::{self, ApiError, Call, Ctx, Outcome};
use openstation_app::assistant;
use openstation_app::hook::AppAutomation;
use openstation_app::settings::{PermissionMode, Settings};
use openstation_app::source::{self, GitCmd, Place, SourceEnv, State, TreeKind};
use openstation_app::state::AppState;
use std::path::{Path, PathBuf};

/// A fresh folder of this test's own.
fn scratch(name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "openstation-source-mode-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The variables that keep git away from the user's settings, with or
/// without a fixed author.
fn git_env(dir: &Path, author: bool) -> Vec<(String, String)> {
    let cfg = dir.join("gitconfig");
    std::fs::write(&cfg, "").unwrap();
    let mut v = vec![
        ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
        (
            "GIT_CONFIG_GLOBAL".to_owned(),
            cfg.to_string_lossy().into_owned(),
        ),
        (
            "GIT_CEILING_DIRECTORIES".to_owned(),
            dir.to_string_lossy().into_owned(),
        ),
    ];
    if author {
        for (k, val) in [
            ("GIT_AUTHOR_NAME", "OpenStation Test"),
            ("GIT_AUTHOR_EMAIL", "test@openstation.invalid"),
            ("GIT_COMMITTER_NAME", "OpenStation Test"),
            ("GIT_COMMITTER_EMAIL", "test@openstation.invalid"),
        ] {
            v.push((k.to_owned(), val.to_owned()));
        }
    }
    v
}

/// A folder that looks like OpenStation's sources (as a transfer archive
/// unpacks them), with a build folder and a program folder that are not
/// sources.
fn tree(dir: &Path) -> PathBuf {
    let root = dir.join("OpenStation");
    let app = root.join("crates").join("openstation-app").join("src");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.package]\nversion = \"9.8.7\"\n",
    )
    .unwrap();
    std::fs::write(
        app.join("i18n.rs"),
        "pub const HELLO: &str = \"Hello\";\npub const BYE: &str = \"Bye\";\n",
    )
    .unwrap();
    std::fs::write(root.join("CLAUDE.md"), "# Fixture\n").unwrap();
    std::fs::write(root.join("openstation.cmd"), "@echo off\r\n").unwrap();
    std::fs::write(
        root.join("TRANSFER.md"),
        "# Transfer\n\nMade 2026-12-24 from commit abc1234.\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("target").join("debug")).unwrap();
    std::fs::write(root.join("target").join("debug").join("big.bin"), "x").unwrap();
    std::fs::create_dir_all(root.join("bin").join("windows-x64")).unwrap();
    std::fs::write(
        root.join("bin")
            .join("windows-x64")
            .join("openstation-app.exe"),
        "x",
    )
    .unwrap();
    root
}

/// git run by the test itself in a fixture (to make history source mode
/// does not make: the first commit of a checkout, a merge).
fn git(env: &SourceEnv, dir: &Path, args: &[&str]) -> std::process::Output {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    for k in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        cmd.env_remove(k);
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    for (k, v) in &env.git_env {
        cmd.env(k, v);
    }
    cmd.stdin(std::process::Stdio::null());
    cmd.output().unwrap()
}

/// A git checkout of the fixture tree on `main` with one commit.
fn checkout(dir: &Path, env: &SourceEnv) -> PathBuf {
    let root = tree(dir);
    std::fs::write(root.join(".gitignore"), "target/\nbin/\n").unwrap();
    for args in [
        &["init", "-q"][..],
        &["symbolic-ref", "HEAD", "refs/heads/main"],
        &["add", "-A"],
        &["commit", "-q", "-m", "first"],
    ] {
        let out = git(env, &root, args);
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }
    root
}

/// A test's station with source mode in `dir`.
struct Fixture {
    dir: PathBuf,
    env: SourceEnv,
    app: AppAutomation,
    settings: Settings,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let dir = scratch(name);
        let mut env = SourceEnv::sandbox(dir.join("local"));
        env.git_env = git_env(&dir, true);
        let mut app = AppAutomation::new(AppState::demo());
        app.source = Place::At(env.clone());
        let mut settings = Settings::in_memory();
        settings.set_dev_enabled(true).unwrap();
        Self {
            dir,
            env,
            app,
            settings,
        }
    }

    fn run(&mut self, line: &str) -> Result<Outcome, ApiError> {
        self.call(&Call::parse(line).unwrap())
    }

    fn call(&mut self, call: &Call) -> Result<Outcome, ApiError> {
        let mut ctx = Ctx {
            app: &mut self.app,
            settings: Some(&mut self.settings),
        };
        api::run(&mut ctx, call)
    }

    fn ok(&mut self, line: &str) -> Outcome {
        self.run(line)
            .unwrap_or_else(|e| panic!("{line}: {}", e.message))
    }

    fn state(&self) -> State {
        State::load(&self.env).unwrap().unwrap()
    }

    /// Set up on a checkout and make `my/hello`: its folder.
    fn with_branch(&mut self) -> PathBuf {
        let root = checkout(&self.dir, &self.env);
        self.ok(&format!("dev.source.init root=\"{}\"", root.display()));
        self.ok("dev.source.branch name=hello");
        self.env.work_dir("my/hello")
    }

    /// The built-in assistant's tool call.
    fn assistant(&mut self, mode: PermissionMode, window: bool, tool: &str, args: Value) -> Next {
        let tc = ToolCall {
            name: tool.to_owned(),
            arguments: args.as_object().cloned().unwrap_or_default(),
            answers: Map::new(),
            can_ask: false,
            client: assistant::CLIENT.to_owned(),
        };
        agent::assistant_call(&mut self.app, &Env { mode, window }, &tc)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn subject(env: &SourceEnv, dir: &Path) -> String {
    source::git_ok(env, dir, &GitCmd::LastSubject)
        .unwrap()
        .out()
        .trim()
        .to_owned()
}

/// The text of a reply the assistant gets at once.
fn reply_text(n: &Next) -> (bool, String) {
    match n {
        Next::Reply(ToolReply::Done(r)) => {
            let text = r
                .content
                .iter()
                .filter_map(|c| c.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n");
            (r.is_error, text)
        }
        other => panic!("not a reply: {other:?}"),
    }
}

#[test]
fn init_makes_a_private_repo_for_an_imported_tree() {
    let mut f = Fixture::new("imported");
    let root = tree(&f.dir);
    // The Developer switch off: refused, nothing made.
    f.settings.set_dev_enabled(false).unwrap();
    let e = f
        .run(&format!("dev.source.init root=\"{}\"", root.display()))
        .unwrap_err();
    assert_eq!(e.message, api::SOURCE_DEV_OFF);
    assert!(!f.env.state_path().exists());
    f.settings.set_dev_enabled(true).unwrap();
    // Not the sources: refused with the folder named.
    let e = f
        .run(&format!("dev.source.init root=\"{}\"", f.dir.display()))
        .unwrap_err();
    assert!(
        e.message
            .contains("is not a folder of OpenStation's sources"),
        "{}",
        e.message
    );
    // Not set up yet: the reading commands say so.
    assert_eq!(f.ok("dev.source.status").message, source::NOT_SET_UP);
    assert_eq!(
        f.run("dev.source.diff").unwrap_err().message,
        source::NOT_SET_UP
    );
    let o = f.ok(&format!("dev.source.init root=\"{}\"", root.display()));
    assert!(o.message.contains("private repository"), "{}", o.message);
    let st = f.state();
    assert_eq!(st.kind, TreeKind::Imported);
    assert_eq!(st.official.reference, source::OFFICIAL_BRANCH);
    assert_eq!(st.current, "official");
    assert!(st.branches.is_empty());
    // The private repository: the sources committed on `official` with
    // the version and what the archive was made from; the build and
    // program folders left out; the user's folder untouched (no git).
    let repo = f.env.private_repo();
    assert_eq!(subject(&f.env, &repo), "official 9.8.7 (commit abc1234)");
    let branch = source::git_ok(&f.env, &repo, &GitCmd::CurrentBranch).unwrap();
    assert_eq!(branch.out().trim(), "official");
    assert!(repo.join("crates/openstation-app/src/i18n.rs").is_file());
    assert!(!repo.join("target").exists());
    assert!(!repo.join("bin").exists());
    assert!(!root.join(".git").exists());
    assert_eq!(
        source::commit_of(&f.env, &repo, "HEAD").unwrap(),
        st.official.commit
    );
    let rows = o.rows.join("\n");
    assert!(rows.contains("no git history"), "{rows}");
    // Again: already set up, nothing made anew.
    let o = f.ok(&format!("dev.source.init root=\"{}\"", root.display()));
    assert!(o.message.contains("already set up"), "{}", o.message);
    assert_eq!(f.state().official.commit, st.official.commit);
    // A branch works on the private repository as on a checkout.
    f.ok("dev.source.branch name=first-try");
    let wt = f.env.work_dir("my/first-try");
    assert!(wt.join("crates/openstation-app/src/i18n.rs").is_file());
    // Another folder while a branch exists: refused.
    let other = scratch("imported-other");
    let other_root = tree(&other);
    let e = f
        .run(&format!(
            "dev.source.init root=\"{}\"",
            other_root.display()
        ))
        .unwrap_err();
    assert!(e.message.contains("delete them first"), "{}", e.message);
    let _ = std::fs::remove_dir_all(&other);
}

#[test]
fn branch_creates_a_worktree_on_my_name() {
    let mut f = Fixture::new("branch");
    let root = checkout(&f.dir, &f.env);
    let o = f.ok(&format!("dev.source.init root=\"{}\"", root.display()));
    assert!(
        o.message.contains("a git checkout on main"),
        "{}",
        o.message
    );
    let st = f.state();
    assert_eq!(
        (st.kind, st.official.reference.as_str()),
        (TreeKind::Git, "main")
    );
    let o = f.ok("dev.source.branch name=hello");
    assert!(
        o.message.starts_with("my/hello is ready in"),
        "{}",
        o.message
    );
    let wt = f.env.work_dir("my/hello");
    assert_eq!(wt, f.dir.join("local").join("work").join("my-hello"));
    assert!(wt.join("crates/openstation-app/src/i18n.rs").is_file());
    let on = source::git_ok(&f.env, &wt, &GitCmd::CurrentBranch).unwrap();
    assert_eq!(on.out().trim(), "my/hello");
    let st = f.state();
    assert_eq!(st.branches.len(), 1);
    assert_eq!(st.branches[0].name, "my/hello");
    assert_eq!(st.branches[0].base, st.official.commit);
    // The user's checkout stays on its branch.
    let main = source::git_ok(&f.env, &root, &GitCmd::CurrentBranch).unwrap();
    assert_eq!(main.out().trim(), "main");
    // Names outside [a-z0-9-], a name taken, a start that names nothing.
    for (line, why) in [
        ("dev.source.branch name=Hello", "lower-case"),
        ("dev.source.branch name=../x", "lower-case"),
        ("dev.source.branch name=-x", "may not start or end"),
        ("dev.source.branch name=hello", "already a branch my/hello"),
        (
            "dev.source.branch name=other from=nowhere",
            "names no commit",
        ),
        (
            "dev.source.branch name=other from=--upload-pack=x",
            "not a branch or commit",
        ),
    ] {
        let e = f.run(line).unwrap_err();
        assert!(e.message.contains(why), "{line}: {}", e.message);
    }
    assert_eq!(f.state().branches.len(), 1);
    // From another branch.
    f.ok("dev.source.branch name=second from=my/hello");
    assert_eq!(f.state().branches.len(), 2);
    // Status and list.
    let o = f.ok("dev.source.status");
    assert!(o.message.contains("2 branches"), "{}", o.message);
    assert!(
        o.rows
            .iter()
            .any(|r| r.starts_with("my/hello: no uncommitted change")),
        "{:?}",
        o.rows
    );
    let o = f.ok("dev.source.list");
    assert_eq!(o.rows.len(), 2, "{:?}", o.rows);
    assert!(o.rows[0].contains("not built"), "{:?}", o.rows);
    // Two branches: a command that works on one must be told which.
    let e = f.run("dev.source.diff").unwrap_err();
    assert!(
        e.message.contains("name the branch with branch="),
        "{}",
        e.message
    );
    // Delete: refused with changes unless forced; then the folder, the
    // branch, its build folder and its builds go.
    std::fs::write(wt.join("scratch.txt"), "x").unwrap();
    std::fs::create_dir_all(f.env.target_dir("my/hello").join("release")).unwrap();
    let build = f.env.builds_dir().join("my-hello-0123abc");
    std::fs::create_dir_all(&build).unwrap();
    let other_build = f.env.builds_dir().join("my-hello2-0123abc");
    std::fs::create_dir_all(&other_build).unwrap();
    let e = f.run("dev.source.delete name=hello").unwrap_err();
    assert!(e.message.contains("1 uncommitted change"), "{}", e.message);
    assert!(wt.is_dir());
    let o = f.ok("dev.source.delete name=my/hello force=true");
    assert!(o.rows[0].contains("its build folder"), "{:?}", o.rows);
    assert!(!wt.exists());
    assert!(!f.env.target_dir("my/hello").exists());
    assert!(!build.exists());
    assert!(other_build.exists(), "another branch's build stays");
    assert!(source::commit_of(&f.env, &root, "refs/heads/my/hello").is_err());
    assert_eq!(f.state().branches.len(), 1);
    // The name is free again.
    f.ok("dev.source.branch name=hello");
}

#[test]
fn write_and_edit_show_in_the_diff() {
    let mut f = Fixture::new("diff");
    let wt = f.with_branch();
    let o = f.ok("dev.source.diff");
    assert!(
        o.message.starts_with("no change on my/hello"),
        "{}",
        o.message
    );
    // A new file, and an exact edit of the string.
    f.call(
        &Call::new("dev.source.write")
            .with("path", "crates/x/src/new.rs")
            .with("text", "pub fn new_thing() {}\n"),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(wt.join("crates/x/src/new.rs")).unwrap(),
        "pub fn new_thing() {}\n"
    );
    let o = f
        .call(
            &Call::new("dev.source.edit")
                .with("path", "crates\\openstation-app\\src\\i18n.rs")
                .with("old", "\"Hello\"")
                .with("new", "\"Hello, source mode\""),
        )
        .unwrap();
    assert!(o.message.starts_with("changed 1 place in"), "{}", o.message);
    // Found more than once: refused unless all=true.
    std::fs::write(wt.join("twice.txt"), "a\na\n").unwrap();
    let e = f
        .call(
            &Call::new("dev.source.edit")
                .with("path", "twice.txt")
                .with("old", "a"),
        )
        .unwrap_err();
    assert!(e.message.contains("2 times"), "{}", e.message);
    f.call(
        &Call::new("dev.source.edit")
            .with("path", "twice.txt")
            .with("old", "a\n")
            .with("all", true),
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(wt.join("twice.txt")).unwrap(), "");
    // The diff: both files, the new one included though git was never
    // told about it, with its lines.
    let o = f.ok("dev.source.diff stat=true");
    let stat = o.rows.join("\n");
    assert!(stat.contains("crates/x/src/new.rs"), "{stat}");
    assert!(
        stat.contains("crates/openstation-app/src/i18n.rs"),
        "{stat}"
    );
    assert!(o.message.contains("changed"), "{}", o.message);
    let o = f.ok("dev.source.diff");
    let full = o.rows.join("\n");
    assert!(full.contains("+pub fn new_thing() {}"), "{full}");
    assert!(
        full.contains("-pub const HELLO: &str = \"Hello\";"),
        "{full}"
    );
    assert!(
        full.contains("+pub const HELLO: &str = \"Hello, source mode\";"),
        "{full}"
    );
    // Read with line numbers, and search.
    let o = f.ok("dev.source.read path=crates/openstation-app/src/i18n.rs lines=1-1");
    assert_eq!(
        o.rows,
        ["    1  pub const HELLO: &str = \"Hello, source mode\";"]
    );
    assert!(o.message.contains("lines 1-1 of 2"), "{}", o.message);
    let o = f.ok("dev.source.search text=source glob=*.rs");
    assert_eq!(o.rows.len(), 1, "{:?}", o.rows);
    assert!(
        o.rows[0].starts_with("crates/openstation-app/src/i18n.rs:1:"),
        "{:?}",
        o.rows
    );
    assert!(
        f.ok("dev.source.search text=nowhere-at-all")
            .rows
            .is_empty()
    );
}

#[test]
fn commit_records_the_change() {
    let mut f = Fixture::new("commit");
    let wt = f.with_branch();
    let e = f.run("dev.source.commit message=nothing").unwrap_err();
    assert!(
        e.message.starts_with("nothing to commit on my/hello"),
        "{}",
        e.message
    );
    f.call(
        &Call::new("dev.source.edit")
            .with("path", "crates/openstation-app/src/i18n.rs")
            .with("old", "\"Bye\"")
            .with("new", "\"See you\""),
    )
    .unwrap();
    let o = f.ok("dev.source.commit \"message=M8: say see you\"");
    assert!(
        o.message.starts_with("committed 1 file on my/hello as"),
        "{}",
        o.message
    );
    assert_eq!(subject(&f.env, &wt), "M8: say see you");
    let o = f.ok("dev.source.status");
    assert!(
        o.rows
            .iter()
            .any(|r| r.starts_with("my/hello: no uncommitted change")),
        "{:?}",
        o.rows
    );
    // The diff against where the branch started still shows the change.
    assert!(
        f.ok("dev.source.diff")
            .rows
            .join("\n")
            .contains("+pub const BYE")
    );
    // No git identity (and none made up): refused, nothing committed.
    let mut anonymous = f.env.clone();
    anonymous.git_env = git_env(&f.dir, false);
    f.app.source = Place::At(anonymous);
    std::fs::write(wt.join("more.txt"), "x").unwrap();
    let e = f.run("dev.source.commit message=anon").unwrap_err();
    assert!(e.message.contains("no e-mail address"), "{}", e.message);
    assert_eq!(subject(&f.env, &wt), "M8: say see you");
    f.app.source = Place::At(f.env.clone());
    std::fs::remove_file(wt.join("more.txt")).unwrap();
    // A merge with a conflict (made by the test: merging is a later part
    // of source mode): the commit waits for the markers to go, and
    // abort-merge puts the branch back.
    let e = f.run("dev.source.abort-merge").unwrap_err();
    assert!(
        e.message.contains("no merge is in progress"),
        "{}",
        e.message
    );
    let root = f.state().root;
    let i18n = root.join("crates/openstation-app/src/i18n.rs");
    std::fs::write(
        &i18n,
        "pub const HELLO: &str = \"Hello\";\npub const BYE: &str = \"Ciao\";\n",
    )
    .unwrap();
    assert!(
        git(&f.env, &root, &["commit", "-q", "-am", "official ciao"])
            .status
            .success()
    );
    let merge = git(&f.env, &wt, &["merge", "--no-edit", "main"]);
    assert!(
        !merge.status.success(),
        "a conflict was expected: {merge:?}"
    );
    let o = f.ok("dev.source.status");
    assert!(
        o.rows
            .iter()
            .any(|r| r.contains("1 conflict") && r.contains("a merge in progress")),
        "{:?}",
        o.rows
    );
    let e = f.run("dev.source.commit message=merged").unwrap_err();
    assert!(
        e.message.contains("still hold conflict markers"),
        "{}",
        e.message
    );
    // Reading the change (a reading command, run in Plan mode too) stages
    // nothing: the conflict stays one, and the commit is still refused.
    let o = f.ok("dev.source.diff");
    assert!(o.rows.join("\n").contains("<<<<<<<"), "{:?}", o.rows);
    f.ok("dev.source.diff stat=true");
    let porcelain = git(&f.env, &wt, &["status", "--porcelain=v1"]);
    assert!(
        String::from_utf8_lossy(&porcelain.stdout)
            .contains("UU crates/openstation-app/src/i18n.rs"),
        "{porcelain:?}"
    );
    let o = f.ok("dev.source.status");
    assert!(
        o.rows.iter().any(|r| r.contains("1 conflict")),
        "{:?}",
        o.rows
    );
    let e = f.run("dev.source.commit message=merged").unwrap_err();
    assert!(
        e.message.contains("still hold conflict markers"),
        "{}",
        e.message
    );
    // A conflict staged by hand (git no longer calls it unmerged) is
    // refused too while its markers are there.
    assert!(git(&f.env, &wt, &["add", "-A"]).status.success());
    let e = f.run("dev.source.commit message=merged").unwrap_err();
    assert!(
        e.message.contains("crates/openstation-app/src/i18n.rs")
            && e.message.contains("still hold conflict markers"),
        "{}",
        e.message
    );
    assert!(source::merging(&f.env, &wt).unwrap());
    f.ok("dev.source.abort-merge");
    let o = f.ok("dev.source.status");
    assert!(
        o.rows
            .iter()
            .any(|r| r.starts_with("my/hello: no uncommitted change")),
        "{:?}",
        o.rows
    );
    assert!(
        std::fs::read_to_string(wt.join("crates/openstation-app/src/i18n.rs"))
            .unwrap()
            .contains("See you")
    );
    // Again, resolved this time: the commit completes the merge.
    assert!(
        !git(&f.env, &wt, &["merge", "--no-edit", "main"])
            .status
            .success()
    );
    f.call(
        &Call::new("dev.source.write")
            .with("path", "crates/openstation-app/src/i18n.rs")
            .with(
                "text",
                "pub const HELLO: &str = \"Hello\";\npub const BYE: &str = \"See you, ciao\";\n",
            ),
    )
    .unwrap();
    let o = f.ok("dev.source.commit \"message=merge official\"");
    assert!(o.message.contains("the merge is complete"), "{}", o.message);
    assert!(!source::merging(&f.env, &wt).unwrap());
}

#[test]
fn paths_outside_the_worktree_are_refused_not_asked() {
    let mut f = Fixture::new("outside");
    let wt = f.with_branch();
    let outside = f.dir.join("outside.txt");
    std::fs::write(&outside, "keep").unwrap();
    let abs = outside.to_string_lossy().into_owned();
    for (path, why) in [
        ("../../outside.txt", "'..'"),
        (abs.as_str(), "outside the branch's folder"),
        (".git", "git's own record"),
        ("crates/../../x", "'..'"),
    ] {
        for call in [
            Call::new("dev.source.read").with("path", path),
            Call::new("dev.source.write")
                .with("path", path)
                .with("text", "x"),
            Call::new("dev.source.edit")
                .with("path", path)
                .with("old", "keep")
                .with("new", "lost"),
        ] {
            // The engine refuses, naming the path and the reason.
            let e = f.call(&call).unwrap_err();
            assert!(e.message.contains(why), "{call:?}: {}", e.message);
            assert!(e.message.contains("is refused"), "{call:?}: {}", e.message);
        }
        // The assistant is told at once, in every mode, and nothing is
        // asked or done.
        for mode in [
            PermissionMode::Auto,
            PermissionMode::Ask,
            PermissionMode::Plan,
        ] {
            let n = f.assistant(
                mode,
                true,
                "dev_source_write",
                json!({"path": path, "text": "x"}),
            );
            let (error, text) = reply_text(&n);
            assert!(error, "{mode:?} {path}: {text}");
            assert!(text.contains(why), "{mode:?} {path}: {text}");
            let n = f.assistant(mode, true, "dev_source_read", json!({"path": path}));
            assert!(
                matches!(n, Next::Run { .. }),
                "reading runs (and the engine refuses): {n:?}"
            );
        }
    }
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
    assert!(
        !wt.join(".git").is_dir(),
        "a linked worktree has a .git file"
    );
}

#[test]
fn exec_always_asks() {
    let mut f = Fixture::new("exec");
    let wt = f.with_branch();
    let args = json!({"program": "git", "args": "--version"});
    // Auto in the window: a card with the exact program and arguments.
    let n = f.assistant(PermissionMode::Auto, true, "dev_source_exec", args.clone());
    let Next::Approve(a) = n else {
        panic!("exec in Auto: {n:?}")
    };
    assert!(a.files);
    assert!(a.rows.iter().any(|r| r == "git --version"), "{:?}", a.rows);
    assert!(!a.detail_rows().is_empty());
    // Plan: not run. Ask without a window and no way to ask: not done.
    let (error, text) =
        reply_text(&f.assistant(PermissionMode::Plan, true, "dev_source_exec", args.clone()));
    assert!(!error && text.starts_with("Plan mode: not run"), "{text}");
    let (error, text) =
        reply_text(&f.assistant(PermissionMode::Ask, false, "dev_source_exec", args.clone()));
    assert!(
        error && text.contains("needs the user's approval"),
        "{text}"
    );
    // init and delete keep the same rule, in Auto too.
    let root = f.state().root.to_string_lossy().into_owned();
    for (tool, a) in [
        ("dev_source_init", json!({"root": root})),
        ("dev_source_delete", json!({"name": "hello"})),
    ] {
        let n = f.assistant(PermissionMode::Auto, true, tool, a);
        assert!(
            matches!(n, Next::Approve(agent::Approval { files: true, .. })),
            "{tool}: {n:?}"
        );
    }
    // The user said yes: it runs in the branch's folder, through no shell.
    let mut tc = ToolCall {
        name: "dev_source_exec".to_owned(),
        arguments: args.as_object().cloned().unwrap(),
        answers: Map::new(),
        can_ask: false,
        client: assistant::CLIENT.to_owned(),
    };
    tc.answers.insert(
        "approve".into(),
        json!({"action": "accept", "content": {"approve": "Apply"}}),
    );
    let env = Env {
        mode: PermissionMode::Ask,
        window: false,
    };
    let Next::Run { call, .. } = agent::assistant_call(&mut f.app, &env, &tc) else {
        panic!("approved exec did not run")
    };
    let r = agent::run_live(&mut f.app, &call, &[]);
    assert!(!r.is_error, "{r:?}");
    let s = r.structured.unwrap();
    assert!(
        s["message"].as_str().unwrap().contains("exit code 0"),
        "{s}"
    );
    let rows = s["rows"].to_string();
    assert!(rows.contains("git version"), "{rows}");
    assert!(
        rows.contains(&wt.file_name().unwrap().to_string_lossy().to_string())
            || rows.contains("my/hello")
    );
    // What a shell would read stays one argument.
    let o = f
        .call(
            &Call::new("dev.source.exec")
                .with("program", "git")
                .with("args", "rev-parse --verify \"HEAD && echo hi\""),
        )
        .unwrap();
    assert!(o.message.contains("exit code"), "{}", o.message);
    assert!(!o.rows.iter().any(|r| r.trim() == "hi"), "{:?}", o.rows);
    // A batch file is refused; a program that is not there says so.
    let e = f.run("dev.source.exec program=build.cmd").unwrap_err();
    assert!(e.message.contains("batch file"), "{}", e.message);
    let e = f
        .run("dev.source.exec program=openstation-no-such-program-here")
        .unwrap_err();
    assert!(e.message.contains("was not found"), "{}", e.message);
}

#[test]
fn plan_mode_refuses_writes() {
    let mut f = Fixture::new("plan");
    let wt = f.with_branch();
    let n = f.assistant(
        PermissionMode::Plan,
        true,
        "dev_source_write",
        json!({"path": "crates/x/plan.rs", "text": "fn planned() {}\n"}),
    );
    let (error, text) = reply_text(&n);
    assert!(!error, "{text}");
    assert!(text.starts_with("Plan mode: not applied"), "{text}");
    assert!(text.contains("+ fn planned() {}"), "{text}");
    assert!(!wt.join("crates/x/plan.rs").exists());
    for (tool, args) in [
        ("dev_source_branch", json!({"name": "planned"})),
        (
            "dev_source_edit",
            json!({"path": "crates/openstation-app/src/i18n.rs", "old": "Hello", "new": "Hi"}),
        ),
    ] {
        let (_, text) = reply_text(&f.assistant(PermissionMode::Plan, true, tool, args));
        assert!(text.starts_with("Plan mode: not applied"), "{tool}: {text}");
    }
    assert_eq!(f.state().branches.len(), 1);
    assert!(
        std::fs::read_to_string(wt.join("crates/openstation-app/src/i18n.rs"))
            .unwrap()
            .contains("\"Hello\"")
    );
    // Reading runs in Plan too.
    for (tool, args) in [
        ("dev_source_status", json!({})),
        ("dev_source_list", json!({})),
        ("dev_source_diff", json!({})),
        ("dev_source_read", json!({"path": "CLAUDE.md"})),
        ("dev_source_search", json!({"text": "HELLO"})),
    ] {
        let n = f.assistant(PermissionMode::Plan, false, tool, args);
        let Next::Run { call, .. } = n else {
            panic!("{tool} in Plan: {n:?}")
        };
        let r = agent::run_live(&mut f.app, &call, &[]);
        assert!(!r.is_error, "{tool}: {r:?}");
    }
}

#[test]
fn auto_mode_applies_writes_inside_the_worktree() {
    let mut f = Fixture::new("auto");
    let wt = f.with_branch();
    let args = json!({"path": "crates/x/auto.rs", "text": "fn auto() {}\n"});
    let n = f.assistant(
        PermissionMode::Auto,
        false,
        "dev_source_write",
        args.clone(),
    );
    let Next::Run { call, changes } = n else {
        panic!("write in Auto: {n:?}")
    };
    assert!(changes.iter().any(|r| r == "+ fn auto() {}"), "{changes:?}");
    let r = agent::run_live(&mut f.app, &call, &changes);
    assert!(!r.is_error, "{r:?}");
    assert_eq!(
        std::fs::read_to_string(wt.join("crates/x/auto.rs")).unwrap(),
        "fn auto() {}\n"
    );
    // Ask in the window: a card with the change's lines.
    let n = f.assistant(
        PermissionMode::Ask,
        true,
        "dev_source_edit",
        json!({"path": "crates/x/auto.rs", "old": "auto", "new": "asked"}),
    );
    let Next::Approve(a) = n else {
        panic!("edit in Ask: {n:?}")
    };
    assert_eq!(
        a.detail_rows(),
        [
            "change 1 place in crates/x/auto.rs on my/hello",
            "@@ from line 1",
            "- fn auto() {}",
            "+ fn asked() {}"
        ]
    );
    // Nothing changed by asking.
    assert!(
        std::fs::read_to_string(wt.join("crates/x/auto.rs"))
            .unwrap()
            .contains("auto")
    );
    // Ask without a window and nobody to ask: not done.
    let (error, text) =
        reply_text(&f.assistant(PermissionMode::Ask, false, "dev_source_write", args));
    assert!(
        error && text.contains("needs the user's approval"),
        "{text}"
    );
    // A branch and a commit in Auto too: they stay in source mode's folders.
    let n = f.assistant(
        PermissionMode::Auto,
        false,
        "dev_source_branch",
        json!({"name": "second"}),
    );
    let Next::Run { call, .. } = n else {
        panic!("branch in Auto: {n:?}")
    };
    assert!(!agent::run_live(&mut f.app, &call, &[]).is_error);
    let n = f.assistant(
        PermissionMode::Auto,
        false,
        "dev_source_commit",
        json!({"message": "M8: auto", "branch": "hello"}),
    );
    let Next::Run { call, changes } = n else {
        panic!("commit in Auto: {n:?}")
    };
    assert!(
        changes[0].starts_with("commit 1 file on my/hello"),
        "{changes:?}"
    );
    assert!(!agent::run_live(&mut f.app, &call, &[]).is_error);
    assert_eq!(subject(&f.env, &wt), "M8: auto");
}

#[test]
fn mcp_clients_do_not_see_dev_commands() {
    let mut f = Fixture::new("mcp");
    let mcp_tc = |name: &str| ToolCall {
        name: name.to_owned(),
        arguments: Map::new(),
        answers: Map::new(),
        can_ask: true,
        client: "Claude Code".to_owned(),
    };
    let auto = Env {
        mode: PermissionMode::Auto,
        window: true,
    };
    // Not set up: the assistant is not offered them either.
    let n = f.assistant(PermissionMode::Auto, true, "dev_source_status", json!({}));
    assert!(matches!(n, Next::Reply(ToolReply::Unknown)), "{n:?}");
    f.with_branch();
    // Set up: the assistant is.
    let n = f.assistant(PermissionMode::Auto, true, "dev_source_status", json!({}));
    assert!(matches!(n, Next::Run { .. }), "{n:?}");
    // An MCP client (or an extension, which comes through the same tool
    // layer) never: not listed, not callable, whatever its name.
    let listed: Vec<String> = agent::tools()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    assert!(listed.len() > 60);
    assert!(!listed.iter().any(|n| n.starts_with("dev_")), "{listed:?}");
    for s in api::specs()
        .iter()
        .filter(|s| s.name.starts_with("dev.source."))
    {
        let tool = agent::tool_name(s.name);
        assert!(agent::spec_of(&tool).is_none(), "{tool}");
        let n = agent::call(&mut f.app, &auto, &mcp_tc(&tool));
        assert!(
            matches!(n, Next::Reply(ToolReply::Unknown)),
            "{tool}: {n:?}"
        );
        let mut spoof = mcp_tc(&tool);
        spoof.client = assistant::CLIENT.to_owned();
        let n = agent::call(&mut f.app, &auto, &spoof);
        assert!(
            matches!(n, Next::Reply(ToolReply::Unknown)),
            "{tool} by name: {n:?}"
        );
    }
    // The assistant's own tool list has them, one per command, with the
    // rule each follows.
    let specs = assistant::source_tool_specs();
    assert_eq!(specs.len(), 13);
    let write = specs.iter().find(|t| t.name == "dev_source_write").unwrap();
    assert!(
        write.description.contains("Auto applies it"),
        "{}",
        write.description
    );
    let exec = specs.iter().find(|t| t.name == "dev_source_exec").unwrap();
    assert!(
        exec.description.contains("always asked first"),
        "{}",
        exec.description
    );
}

#[test]
fn a_damaged_state_file_does_not_lock_init_out() {
    let mut f = Fixture::new("damaged");
    let root = checkout(&f.dir, &f.env);
    let init = format!("dev.source.init root=\"{}\"", root.display());
    f.ok(&init);
    std::fs::write(f.env.state_path(), "{ not json").unwrap();
    // Every command says what to do; init does it.
    let e = f.run("dev.source.status").unwrap_err();
    assert!(e.message.contains("dev.source.init"), "{}", e.message);
    let o = f.ok(&init);
    assert!(!o.message.contains("already set up"), "{}", o.message);
    let aside = f.env.local.join("source.json.damaged");
    assert!(
        o.rows
            .iter()
            .any(|r| r.contains(&aside.display().to_string())),
        "{:?}",
        o.rows
    );
    assert_eq!(std::fs::read_to_string(&aside).unwrap(), "{ not json");
    assert_eq!(f.state().kind, TreeKind::Git);
    assert!(f.ok("dev.source.status").message.contains("0 branches"));
}

/// The window's local API (Preferences, Automation) serves programs: it
/// keeps away from source mode as a `--serve` run does, while the window's
/// own Command line reaches it.
#[test]
fn the_windows_local_api_keeps_away_from_source_mode() {
    use openstation_app::ui::Startup;
    use openstation_app::ui::testkit::Headless;
    let mut f = Fixture::new("localapi");
    let wt = f.with_branch();
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    h.app.automation.source = Place::At(f.env.clone());
    let o = h.run("dev.source.status").unwrap();
    assert!(o.message.contains("1 branch"), "{}", o.message);
    for line in [
        "dev.source.status",
        "dev.source.exec program=git args=--version",
        "dev.source.write path=api.txt text=x",
        "dev.source.read path=CLAUDE.md",
    ] {
        let rx = h.api_request(line);
        let json = rx.try_recv().unwrap();
        assert!(json.contains("\"ok\":false"), "{line}: {json}");
        assert!(json.contains(source::NOT_HERE), "{line}: {json}");
    }
    assert!(!wt.join("api.txt").exists());
    // The window's own run reaches source mode again after each request.
    assert_eq!(h.app.automation.source, Place::At(f.env.clone()));
    assert!(h.run("dev.source.read path=CLAUDE.md").is_ok());
}

#[test]
fn git_missing_says_what_to_install() {
    let mut f = Fixture::new("nogit");
    let mut env = f.env.clone();
    env.git = PathBuf::from("openstation-no-such-git-program");
    f.app.source = Place::At(env);
    for s in api::specs()
        .iter()
        .filter(|s| s.name.starts_with("dev.source."))
    {
        let mut call = Call::new(s.name);
        for p in s.params.iter().filter(|p| p.required) {
            call = call.with(p.key, "x");
        }
        let e = f.call(&call).unwrap_err();
        assert_eq!(e.message, source::GIT_MISSING, "{}", s.name);
        // And as a preview for the assistant's card.
        assert_eq!(
            api::source_preview(&f.app, &call).unwrap_err().message,
            source::GIT_MISSING,
            "{}",
            s.name
        );
    }
    assert!(source::GIT_MISSING.contains("install Git"));
}
