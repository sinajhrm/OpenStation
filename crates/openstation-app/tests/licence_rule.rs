//! LIC-1: the licence rule as a test.
//!
//! The owner's rule (docs/decisions.md, "User decisions on the plan" and
//! "Licence audit against the 'free for commercial use' rule", 2026-12-23):
//! everything used to create OpenStation is free for commercial use or
//! written by the project. The one record of what that allows is
//! `packaging/licence-policy.txt`; its header explains every row.
//!
//! This test asks cargo for the crate graph of each system OpenStation is
//! built for (`cargo metadata --filter-platform`, which does not need the
//! target installed), walks it from the workspace's own crates along normal,
//! build and dev edges, and checks every crate's licence expression against
//! the policy. It also checks the files the policy pins by SHA-256 (the
//! fonts compiled into the program), that every exception is still used,
//! and that the policy's decisions exist in docs/decisions.md. It fails when
//! a crate under a licence outside the policy enters the tree, and when an
//! embedded font changes.
//!
//! The CI-only fuzz workspaces (`crates/*/fuzz/Cargo.toml`, package M1-a3)
//! go through the same check with scope `ci`, when they exist.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr
)]

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// The policy, relative to the workspace root.
const POLICY_FILE: &str = "packaging/licence-policy.txt";

/// The systems OpenStation is built for, as in docs/plan/licences.md.
const TRIPLES: [&str; 3] = [
    "x86_64-pc-windows-msvc",
    "x86_64-unknown-linux-gnu",
    "aarch64-apple-darwin",
];

/// The fuzz workspaces run only on GitHub's Linux runner (the `fuzz` job of
/// `nightly.yml`, docs/plan/m1-toolchain.md "M1-a3").
const FUZZ_TRIPLE: &str = "x86_64-unknown-linux-gnu";

/// Crates in Cargo.lock that no build of OpenStation compiles today. Both
/// are BSL-1.0 and come with eframe's clipboard feature, which ADR-012
/// refused (docs/plan/licences.md, "BSL-1.0, in the lock file only").
const LOCK_ONLY: [&str; 2] = ["clipboard-win", "error-code"];

// ---------------------------------------------------------------------------
// Scope: how far a crate reaches into what OpenStation ships.

/// How a crate is used, from the most remote to the closest. An `except`
/// row with a scope accepts its licence for a crate used that way or more
/// remotely.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Scope {
    /// Only by the CI-only fuzz workspaces.
    Ci,
    /// Only by tests (dev-dependencies).
    Dev,
    /// Only to build the program (build scripts, procedural macros).
    Build,
    /// Linked into the program.
    Linked,
}

impl Scope {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "ci" => Some(Self::Ci),
            "dev" => Some(Self::Dev),
            "build" => Some(Self::Build),
            "linked" => Some(Self::Linked),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Ci => "ci",
            Self::Dev => "dev",
            Self::Build => "build",
            Self::Linked => "linked",
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Self::Ci => "used only by a CI-only fuzz workspace",
            Self::Dev => "used only by tests",
            Self::Build => "used only to build the program (build script or procedural macro)",
            Self::Linked => "linked into the program",
        }
    }
}

// ---------------------------------------------------------------------------
// SPDX expressions: OR, AND, WITH, parentheses, and the old `/` read as OR.

/// One licence, possibly with an exception: `MIT`, `Apache-2.0 WITH
/// LLVM-exception`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Term {
    id: String,
    with: Option<String>,
}

impl fmt::Display for Term {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.with {
            Some(w) => write!(f, "{} WITH {w}", self.id),
            None => f.write_str(&self.id),
        }
    }
}

#[derive(Debug)]
enum Expr {
    Term(Term),
    And(Vec<Expr>),
    Or(Vec<Expr>),
}

/// One way to meet an expression: licences that all apply together
/// (sorted, no repeats).
type Side = Vec<Term>;

fn side_text(side: &[Term]) -> String {
    side.iter()
        .map(Term::to_string)
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn tokenize(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    for c in text.chars() {
        if c.is_whitespace() || matches!(c, '(' | ')' | '/') {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            if !c.is_whitespace() {
                out.push(c.to_string());
            }
        } else {
            word.push(c);
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

fn is_op(token: &str, op: &str) -> bool {
    token.eq_ignore_ascii_case(op)
}

fn is_keyword(token: &str) -> bool {
    ["AND", "OR", "WITH"].iter().any(|op| is_op(token, op)) || matches!(token, "(" | ")" | "/")
}

struct Parser {
    tokens: Vec<String>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&str> {
        self.tokens.get(self.at).map(String::as_str)
    }

    fn next(&mut self) -> Option<String> {
        let t = self.tokens.get(self.at).cloned();
        self.at += 1;
        t
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut parts = vec![self.and()?];
        while let Some(t) = self.peek() {
            if is_op(t, "OR") || t == "/" {
                self.at += 1;
                parts.push(self.and()?);
            } else {
                break;
            }
        }
        Ok(if parts.len() == 1 {
            parts.remove(0)
        } else {
            Expr::Or(parts)
        })
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut parts = vec![self.with()?];
        while let Some(t) = self.peek() {
            if is_op(t, "AND") {
                self.at += 1;
                parts.push(self.with()?);
            } else {
                break;
            }
        }
        Ok(if parts.len() == 1 {
            parts.remove(0)
        } else {
            Expr::And(parts)
        })
    }

    fn with(&mut self) -> Result<Expr, String> {
        let grouped = self.peek() == Some("(");
        let atom = self.atom()?;
        if let Some(t) = self.peek()
            && is_op(t, "WITH")
        {
            self.at += 1;
            // `(MIT) WITH x` and `(MIT WITH x) WITH y` are not SPDX.
            let (false, Expr::Term(term)) = (grouped, atom) else {
                return Err("WITH must follow a licence id, not a group in parentheses".into());
            };
            return match self.next() {
                Some(e) if !is_keyword(&e) => Ok(Expr::Term(Term {
                    id: term.id,
                    with: Some(e),
                })),
                Some(e) => Err(format!("expected an exception id after WITH, found `{e}`")),
                None => Err("the expression ends after WITH".into()),
            };
        }
        Ok(atom)
    }

    fn atom(&mut self) -> Result<Expr, String> {
        match self.next() {
            None => Err("the expression ends where a licence was expected".into()),
            Some(t) if t == "(" => {
                let inner = self.or()?;
                match self.next() {
                    Some(c) if c == ")" => Ok(inner),
                    Some(c) => Err(format!("expected `)`, found `{c}`")),
                    None => Err("a `(` is not closed".into()),
                }
            }
            Some(t) if is_keyword(&t) => Err(format!("expected a licence, found `{t}`")),
            Some(t) => Ok(Expr::Term(Term { id: t, with: None })),
        }
    }
}

/// Reads an SPDX licence expression as cargo's `license` field holds it.
fn parse_spdx(text: &str) -> Result<Expr, String> {
    let tokens = tokenize(text);
    if tokens.is_empty() {
        return Err("the expression is empty".into());
    }
    let mut p = Parser { tokens, at: 0 };
    let e = p.or()?;
    match p.peek() {
        Some(t) => Err(format!("unexpected `{t}`")),
        None => Ok(e),
    }
}

/// Every way to meet the expression, in the order the expression gives.
fn sides(e: &Expr) -> Vec<Side> {
    match e {
        Expr::Term(t) => vec![vec![t.clone()]],
        Expr::Or(parts) => {
            let mut out: Vec<Side> = Vec::new();
            for side in parts.iter().flat_map(sides) {
                if !out.contains(&side) {
                    out.push(side);
                }
            }
            out
        }
        Expr::And(parts) => {
            let mut acc: Vec<Side> = vec![Vec::new()];
            for part in parts {
                let choices = sides(part);
                let mut next: Vec<Side> = Vec::new();
                for a in &acc {
                    for c in &choices {
                        let mut merged = a.clone();
                        for t in c {
                            if !merged.contains(t) {
                                merged.push(t.clone());
                            }
                        }
                        merged.sort();
                        if !next.contains(&merged) {
                            next.push(merged);
                        }
                    }
                }
                acc = next;
            }
            acc
        }
    }
}

fn spdx_sides(text: &str) -> Result<Vec<Side>, String> {
    parse_spdx(text).map(|e| sides(&e))
}

fn same_sides(a: &[Side], b: &[Side]) -> bool {
    a.len() == b.len() && a.iter().all(|s| b.contains(s))
}

// ---------------------------------------------------------------------------
// The policy file.

struct WithRule {
    line: usize,
    exception: String,
    decision: String,
}

struct Except {
    line: usize,
    licence: String,
    crates: Vec<String>,
    scope: Scope,
    decision: String,
}

struct ChoiceRow {
    line: usize,
    crates: Vec<String>,
    expr: String,
    sides: Vec<Side>,
    take: Side,
    decision: Option<String>,
}

struct Content {
    line: usize,
    krate: String,
    version: String,
    file: String,
    sha256: String,
    decision: String,
}

struct FeatureOff {
    line: usize,
    krate: String,
    feature: String,
    reason: String,
    decision: String,
}

#[derive(Default)]
struct Policy {
    /// The project's list, in order of preference.
    allow: Vec<String>,
    with: Vec<WithRule>,
    except: Vec<Except>,
    choice: Vec<ChoiceRow>,
    content: Vec<Content>,
    feature_off: Vec<FeatureOff>,
}

/// The fields after a row's first one: positional ones, and `key=value`.
struct Fields<'a> {
    positional: Vec<&'a str>,
    named: BTreeMap<&'a str, &'a str>,
}

impl<'a> Fields<'a> {
    fn read(parts: &[&'a str]) -> Result<Self, String> {
        let mut f = Fields {
            positional: Vec::new(),
            named: BTreeMap::new(),
        };
        for part in parts {
            let named = part.split_once('=').filter(|(k, _)| {
                !k.is_empty()
                    && k.chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            });
            match named {
                Some((k, v)) => {
                    if f.named.insert(k, v.trim()).is_some() {
                        return Err(format!("`{k}=` is given twice"));
                    }
                }
                None if part.is_empty() => return Err("a field is empty".into()),
                None => f.positional.push(part),
            }
        }
        Ok(f)
    }

    /// Checks the row has exactly `positional` positional fields and only
    /// the keys in `required` (all of them) and `optional`.
    fn require(
        &self,
        positional: usize,
        required: &[&str],
        optional: &[&str],
    ) -> Result<(), String> {
        if self.positional.len() != positional {
            return Err(format!(
                "expected {positional} field(s) before the `key=value` fields, found {}",
                self.positional.len()
            ));
        }
        for (k, v) in &self.named {
            if !required.contains(k) && !optional.contains(k) {
                return Err(format!("unknown field `{k}=`"));
            }
            // An optional key, when given, must say something too.
            if v.is_empty() {
                return Err(format!("`{k}=` is empty"));
            }
        }
        for k in required {
            if !self.named.contains_key(k) {
                return Err(format!("`{k}=` is missing"));
            }
        }
        Ok(())
    }

    fn get(&self, key: &str) -> String {
        self.named
            .get(key)
            .map(|v| (*v).to_owned())
            .unwrap_or_default()
    }
}

fn single_id(s: &str, what: &str) -> Result<String, String> {
    if s.is_empty() || s.contains(char::is_whitespace) || is_keyword(s) {
        Err(format!("expected one {what}, found `{s}`"))
    } else {
        Ok(s.to_owned())
    }
}

fn crate_list(s: &str) -> Result<Vec<String>, String> {
    let list: Vec<String> = s.split(',').map(|c| c.trim().to_owned()).collect();
    if list.iter().any(String::is_empty) {
        return Err(format!(
            "`{s}` is not a comma-separated list of crate names"
        ));
    }
    Ok(list)
}

fn parse_row(line: usize, text: &str, p: &mut Policy) -> Result<(), String> {
    let parts: Vec<&str> = text.split('|').map(str::trim).collect();
    let head = parts[0];
    let (keyword, arg) = head
        .split_once(char::is_whitespace)
        .map_or((head, ""), |(k, a)| (k, a.trim()));
    let f = Fields::read(&parts[1..])?;
    match keyword {
        "allow" => {
            f.require(0, &[], &[])?;
            let id = single_id(arg, "SPDX licence id")?;
            if p.allow.contains(&id) {
                return Err(format!("`allow {id}` is given twice"));
            }
            p.allow.push(id);
        }
        "with" => {
            f.require(0, &["source", "decision"], &[])?;
            p.with.push(WithRule {
                line,
                exception: single_id(arg, "SPDX exception id")?,
                decision: f.get("decision"),
            });
        }
        "except" => {
            f.require(0, &["crates", "scope", "source", "decision"], &[])?;
            let scope = Scope::parse(&f.get("scope")).ok_or_else(|| {
                format!(
                    "scope=`{}` is not one of linked, build, dev, ci",
                    f.get("scope")
                )
            })?;
            p.except.push(Except {
                line,
                licence: single_id(arg, "SPDX licence id")?,
                crates: crate_list(&f.get("crates"))?,
                scope,
                decision: f.get("decision"),
            });
        }
        "choice" => {
            f.require(1, &["take", "source"], &["decision"])?;
            let expr = f.positional[0].to_owned();
            let all = spdx_sides(&expr).map_err(|e| format!("`{expr}`: {e}"))?;
            let take = spdx_sides(&f.get("take")).map_err(|e| format!("take=: {e}"))?;
            let [take] = <[Side; 1]>::try_from(take).map_err(|_| {
                "take= must be one side (licences joined by AND), not a choice".to_owned()
            })?;
            if !all.contains(&take) {
                return Err(format!(
                    "take=`{}` is not one side of `{expr}`",
                    side_text(&take)
                ));
            }
            let crates = crate_list(arg)?;
            if let Some(earlier) = p
                .choice
                .iter()
                .find(|r| same_sides(&r.sides, &all) && crates.iter().any(|c| r.crates.contains(c)))
            {
                return Err(format!(
                    "line {} already names the side taken in `{}` for one of these crates",
                    earlier.line, earlier.expr
                ));
            }
            p.choice.push(ChoiceRow {
                line,
                crates,
                expr,
                sides: all,
                take,
                decision: f.named.get("decision").map(|d| (*d).to_owned()),
            });
        }
        "content" => {
            f.require(2, &["sha256", "source", "decision"], &[])?;
            let (krate, version) = arg
                .split_once('@')
                .filter(|(c, v)| !c.is_empty() && !v.is_empty())
                .ok_or_else(|| format!("expected <crate>@<version>, found `{arg}`"))?;
            spdx_sides(f.positional[1]).map_err(|e| format!("`{}`: {e}", f.positional[1]))?;
            let sha = f.get("sha256").to_ascii_lowercase();
            if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err("sha256= must be 64 hexadecimal digits".into());
            }
            p.content.push(Content {
                line,
                krate: krate.to_owned(),
                version: version.to_owned(),
                file: f.positional[0].to_owned(),
                sha256: sha,
                decision: f.get("decision"),
            });
        }
        "feature-off" => {
            f.require(0, &["reason", "decision"], &[])?;
            let (krate, feature) = arg
                .split_once('/')
                .filter(|(c, v)| !c.is_empty() && !v.is_empty())
                .ok_or_else(|| format!("expected <crate>/<feature>, found `{arg}`"))?;
            p.feature_off.push(FeatureOff {
                line,
                krate: krate.to_owned(),
                feature: feature.to_owned(),
                reason: f.get("reason"),
                decision: f.get("decision"),
            });
        }
        other => {
            return Err(format!(
                "unknown row `{other}`; rows are allow, with, except, choice, content, feature-off"
            ));
        }
    }
    Ok(())
}

/// Reads the policy; every bad row is reported with its line.
fn parse_policy(text: &str) -> Result<Policy, String> {
    let mut p = Policy::default();
    let mut errors = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Err(e) = parse_row(i + 1, line, &mut p) {
            errors.push(format!("{POLICY_FILE} line {}: {e}", i + 1));
        }
    }
    if p.allow.is_empty() {
        errors.push(format!("{POLICY_FILE} has no `allow` row"));
    }
    if errors.is_empty() {
        Ok(p)
    } else {
        Err(errors.join("\n"))
    }
}

// ---------------------------------------------------------------------------
// The crate graph, from `cargo metadata`.

struct Pkg {
    name: String,
    version: String,
    license: Option<String>,
    license_file: Option<String>,
    /// The folder holding the crate's Cargo.toml.
    dir: PathBuf,
    proc_macro: bool,
    /// Whether the crate is a local path crate (the project's own code).
    local: bool,
    features: Vec<String>,
}

struct Graph {
    /// What the graph is of, for messages: the target triple, and the
    /// workspace when it is not the root one.
    label: String,
    members: BTreeSet<String>,
    pkgs: BTreeMap<String, Pkg>,
    /// The crates reached from the members, and how they are used.
    role: BTreeMap<String, Scope>,
    /// For each reached crate, the crate it was reached from.
    parent: BTreeMap<String, String>,
}

fn json_str(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// Whether the crate `manifest` really uses its dependency `to` (a package
/// name) of `kind`, given its features as cargo resolved them.
///
/// `cargo metadata` lists an optional dependency in the graph when another
/// feature names it only weakly (`arboard?/wayland-data-control` in
/// egui-winit's `wayland` feature), although cargo does not build it then:
/// `cargo tree -i clipboard-win` prints nothing while the graph's
/// `resolve` lists arboard under egui-winit (seen with cargo 1.100.1 on
/// 2026-12-23). So an optional dependency counts only when a resolved
/// feature turns it on: its implicit feature (the dependency's name), or a
/// feature that names it as `dep:<name>` or `<name>/<feature>` without `?`.
// ASSUMPTION: those three are every way cargo's feature syntax turns an
// optional dependency on (docs/decisions.md, package LIC-1); on this tree the
// result agrees with `cargo tree`.
fn dependency_is_active(
    manifest: &Value,
    enabled: Option<&Vec<String>>,
    to: &str,
    kind: Option<&str>,
) -> bool {
    let entries: Vec<&Value> = manifest
        .get("dependencies")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|d| {
            d.get("name").and_then(Value::as_str) == Some(to)
                && d.get("kind").and_then(Value::as_str) == kind
        })
        .collect();
    // No entry to judge by: count the edge, as cargo reported it.
    if entries.is_empty() {
        return true;
    }
    let enabled: &[String] = enabled.map_or(&[], Vec::as_slice);
    let table = manifest.get("features");
    entries.iter().any(|d| {
        if !d.get("optional").and_then(Value::as_bool).unwrap_or(false) {
            return true;
        }
        let local = d
            .get("rename")
            .and_then(Value::as_str)
            .unwrap_or(to)
            .to_owned();
        if enabled.contains(&local) {
            return true;
        }
        let turns_on = |v: &str| v == format!("dep:{local}") || v.starts_with(&format!("{local}/"));
        enabled.iter().any(|f| {
            table
                .and_then(|t| t.get(f))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .any(turns_on)
        })
    })
}

impl Graph {
    /// Builds the graph from `cargo metadata` output. No crate is given a
    /// closer use than `ceiling` (the fuzz workspaces are all `ci`).
    fn from_metadata(label: &str, meta: &Value, ceiling: Scope) -> Result<Self, String> {
        let packages = meta
            .get("packages")
            .and_then(Value::as_array)
            .ok_or("cargo metadata gave no `packages`")?;
        let resolve = meta
            .get("resolve")
            .filter(|r| !r.is_null())
            .ok_or("cargo metadata gave no dependency graph (`resolve`)")?;
        let nodes = resolve
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or("cargo metadata gave no `resolve.nodes`")?;
        let mut features: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for n in nodes {
            let id = json_str(n, "id").ok_or("a graph node has no id")?;
            let list = n
                .get("features")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|f| f.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            features.insert(id, list);
        }
        let mut pkgs = BTreeMap::new();
        for p in packages {
            let id = json_str(p, "id").ok_or("a package has no id")?;
            let manifest = json_str(p, "manifest_path").ok_or("a package has no manifest_path")?;
            let proc_macro = p
                .get("targets")
                .and_then(Value::as_array)
                .is_some_and(|ts| {
                    ts.iter().any(|t| {
                        t.get("kind")
                            .and_then(Value::as_array)
                            .is_some_and(|k| k.iter().any(|k| k == "proc-macro"))
                    })
                });
            let pkg = Pkg {
                name: json_str(p, "name").ok_or("a package has no name")?,
                version: json_str(p, "version").ok_or("a package has no version")?,
                license: json_str(p, "license"),
                license_file: json_str(p, "license_file"),
                dir: Path::new(&manifest)
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_default(),
                proc_macro,
                local: p.get("source").is_none_or(Value::is_null),
                features: features.get(&id).cloned().unwrap_or_default(),
            };
            pkgs.insert(id, pkg);
        }
        let members: BTreeSet<String> = meta
            .get("workspace_members")
            .and_then(Value::as_array)
            .ok_or("cargo metadata gave no `workspace_members`")?
            .iter()
            .filter_map(|m| m.as_str().map(str::to_owned))
            .collect();
        let manifests: BTreeMap<String, &Value> = packages
            .iter()
            .filter_map(|p| json_str(p, "id").map(|id| (id, p)))
            .collect();
        // The edges: (from, to, kind) with kind None for normal.
        let mut edges: BTreeMap<String, Vec<(String, Option<String>)>> = BTreeMap::new();
        for n in nodes {
            let from = json_str(n, "id").unwrap_or_default();
            for d in n
                .get("deps")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let to = json_str(d, "pkg").ok_or("a dependency has no `pkg`")?;
                let to_name = pkgs.get(&to).map_or("", |p: &Pkg| p.name.as_str());
                let kinds = d.get("dep_kinds").and_then(Value::as_array);
                for k in kinds.into_iter().flatten() {
                    let kind = k.get("kind").and_then(Value::as_str).map(str::to_owned);
                    let active = manifests.get(&from).is_none_or(|m| {
                        dependency_is_active(m, features.get(&from), to_name, kind.as_deref())
                    });
                    if active {
                        edges
                            .entry(from.clone())
                            .or_default()
                            .push((to.clone(), kind));
                    }
                }
            }
        }
        // Walk from the members; a crate's use only ever moves closer, so
        // each crate is visited at most once per scope.
        let mut role: BTreeMap<String, Scope> = BTreeMap::new();
        let mut parent: BTreeMap<String, String> = BTreeMap::new();
        let mut queue: VecDeque<String> = VecDeque::new();
        for m in &members {
            role.insert(m.clone(), Scope::Linked.min(ceiling));
            queue.push_back(m.clone());
        }
        while let Some(from) = queue.pop_front() {
            let from_role = role[&from];
            let from_member = members.contains(&from);
            for (to, kind) in edges.get(&from).into_iter().flatten() {
                let target_is_macro = pkgs.get(to).is_some_and(|p| p.proc_macro);
                let reached = match kind.as_deref() {
                    Some("dev") if !from_member => continue,
                    Some("dev") => from_role.min(Scope::Dev),
                    Some("build") => from_role.min(Scope::Build),
                    _ if target_is_macro => from_role.min(Scope::Build),
                    _ => from_role,
                }
                .min(ceiling);
                if role.get(to).is_none_or(|r| *r < reached) {
                    role.insert(to.clone(), reached);
                    parent.insert(to.clone(), from.clone());
                    queue.push_back(to.clone());
                }
            }
        }
        Ok(Graph {
            label: label.to_owned(),
            members,
            pkgs,
            role,
            parent,
        })
    }

    /// The chain of crates from a workspace crate down to `id`.
    fn path_to(&self, id: &str) -> String {
        let mut chain = vec![id.to_owned()];
        let mut at = id.to_owned();
        while let Some(p) = self.parent.get(&at) {
            if chain.contains(p) || chain.len() > 64 {
                break;
            }
            chain.push(p.clone());
            at = p.clone();
        }
        chain
            .iter()
            .rev()
            .map(|id| self.pkgs.get(id).map_or(id.as_str(), |p| p.name.as_str()))
            .collect::<Vec<_>>()
            .join(" -> ")
    }

    /// The reached crates, with their use.
    fn reached(&self) -> impl Iterator<Item = (&String, &Pkg, Scope)> {
        self.role
            .iter()
            .filter_map(|(id, r)| self.pkgs.get(id).map(|p| (id, p, *r)))
    }

    fn reached_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = (&'a Pkg, Scope)> + 'a {
        self.reached()
            .filter(move |(_, p, _)| p.name == name)
            .map(|(_, p, r)| (p, r))
    }
}

// ---------------------------------------------------------------------------
// The check.

/// One crate that breaks the rule, in one graph.
struct Finding {
    name: String,
    version: String,
    text: String,
    label: String,
    path: String,
    role: Scope,
}

#[derive(Default)]
struct Outcome {
    findings: Vec<Finding>,
    /// The side taken, with the crates (`name version`) that take it.
    taken: BTreeMap<String, BTreeSet<String>>,
    /// (except row index, crate name) pairs that some crate needed.
    used_except: BTreeSet<(usize, String)>,
    /// (choice row index, crate name) pairs that some crate needed.
    used_choice: BTreeSet<(usize, String)>,
    /// Exceptions after WITH seen in any expression.
    with_seen: BTreeSet<String>,
}

/// Why one licence is or is not accepted for a crate.
enum Verdict {
    /// On the list (or on the list with a `with` exception).
    Listed,
    /// Accepted by the `except` row at this index.
    Excepted(usize),
    No(String),
}

fn judge(p: &Policy, term: &Term, krate: &str, role: Scope) -> Verdict {
    let listed = p.allow.contains(&term.id);
    match &term.with {
        None if listed => return Verdict::Listed,
        Some(w) if listed && p.with.iter().any(|r| &r.exception == w) => return Verdict::Listed,
        _ => {}
    }
    let text = term.to_string();
    let mut narrow = None;
    for (i, row) in p.except.iter().enumerate() {
        if row.licence == text && row.crates.iter().any(|c| c == krate) {
            if role <= row.scope {
                return Verdict::Excepted(i);
            }
            narrow = Some(row);
        }
    }
    Verdict::No(match (narrow, &term.with) {
        (Some(row), _) => format!(
            "{text} is accepted for {krate} only where it is {} (scope={} in line {}), but here \
             it is {}",
            row.scope.describe(),
            row.scope.name(),
            row.line,
            role.describe()
        ),
        (None, Some(w)) if listed => format!("{text}: the exception {w} is not a `with` row"),
        (None, _) => {
            format!("{text} is not on the list and no `except` row accepts it for {krate}")
        }
    })
}

/// The rank of a side by the policy's order of preference (lower first).
fn preference(p: &Policy, side: &[Term]) -> Vec<usize> {
    let mut ranks: Vec<usize> = side
        .iter()
        .map(|t| {
            p.allow
                .iter()
                .position(|a| *a == t.id && t.with.is_none())
                .or_else(|| p.allow.iter().position(|a| *a == t.id).map(|i| i + 1))
                .unwrap_or(p.allow.len() + 1)
        })
        .collect();
    ranks.sort_unstable();
    ranks
}

const HOW_TO_FIX: &str = "Remove the dependency, or bring the licence to the owner; a row is \
                          added to packaging/licence-policy.txt only after the owner's decision \
                          is written in docs/decisions.md (docs/plan/licences.md has the audit).";

fn check_graph(p: &Policy, g: &Graph, out: &mut Outcome) {
    for (id, pkg, role) in g.reached() {
        let mut fail = |text: String| {
            out.findings.push(Finding {
                name: pkg.name.clone(),
                version: pkg.version.clone(),
                text,
                label: g.label.clone(),
                path: g.path_to(id),
                role,
            });
        };
        let who = format!("{} {}", pkg.name, pkg.version);
        for row in p.feature_off.iter().filter(|r| r.krate == pkg.name) {
            if pkg.features.contains(&row.feature) {
                fail(format!(
                    "its feature `{}` is on, which line {} of {POLICY_FILE} forbids: {}",
                    row.feature, row.line, row.reason
                ));
            }
        }
        let Some(expr) = &pkg.license else {
            let accepted = pkg.license_file.is_some()
                && p.except.iter().enumerate().any(|(i, r)| {
                    let hit = r.licence == "license-file"
                        && r.crates.contains(&pkg.name)
                        && role <= r.scope;
                    if hit {
                        out.used_except.insert((i, pkg.name.clone()));
                    }
                    hit
                });
            if !accepted {
                fail(if pkg.local {
                    "declares no licence: give it `license.workspace = true` (or `license = \"MIT \
                     OR Apache-2.0\"`) in its Cargo.toml"
                        .to_owned()
                } else {
                    format!(
                        "declares no licence expression (license-file: {}). {HOW_TO_FIX}",
                        pkg.license_file.as_deref().unwrap_or("none")
                    )
                });
            }
            continue;
        };
        let all = match spdx_sides(expr) {
            Ok(s) => s,
            Err(e) => {
                fail(format!("its licence field `{expr}` cannot be read: {e}"));
                continue;
            }
        };
        for t in all.iter().flatten() {
            if let Some(w) = &t.with {
                out.with_seen.insert(w.clone());
            }
        }
        // Each side: the except rows it needs, or why it is refused.
        let mut met: Vec<(&Side, Vec<usize>)> = Vec::new();
        let mut refused: Vec<(&Side, Vec<String>)> = Vec::new();
        for side in &all {
            let mut rows = Vec::new();
            let mut why = Vec::new();
            for t in side {
                match judge(p, t, &pkg.name, role) {
                    Verdict::Listed => {}
                    Verdict::Excepted(i) => rows.push(i),
                    Verdict::No(reason) => why.push(reason),
                }
            }
            if why.is_empty() {
                met.push((side, rows));
            } else {
                refused.push((side, why));
            }
        }
        if met.is_empty() {
            let why: Vec<String> = refused.into_iter().flat_map(|(_, w)| w).collect();
            fail(format!(
                "no side of `{expr}` is allowed: {}. {HOW_TO_FIX}",
                why.join("; ")
            ));
            continue;
        }
        let preferred = met
            .iter()
            .min_by_key(|(s, _)| preference(p, s))
            .map(|(s, r)| ((*s).clone(), r.clone()));
        let Some((mut side, mut rows)) = preferred else {
            continue;
        };
        if !refused.is_empty() {
            let outside: Vec<String> = refused.iter().map(|(s, _)| side_text(s)).collect();
            // Two versions of one crate may declare different choices, each
            // with its own row: take the row written for this expression.
            let named: Vec<(usize, &ChoiceRow)> = p
                .choice
                .iter()
                .enumerate()
                .filter(|(_, r)| r.crates.contains(&pkg.name))
                .collect();
            let row = named
                .iter()
                .find(|(_, r)| same_sides(&r.sides, &all))
                .or_else(|| named.first())
                .copied();
            match row {
                None => {
                    fail(format!(
                        "`{expr}` offers a side outside the policy ({}); name the side taken with \
                         a row `choice {} | {expr} | take={} | source=<its licence file>` in \
                         {POLICY_FILE}",
                        outside.join(", "),
                        pkg.name,
                        side_text(&side)
                    ));
                    continue;
                }
                Some((_, r)) if !same_sides(&r.sides, &all) => {
                    let written: Vec<String> = named
                        .iter()
                        .map(|(_, r)| format!("line {} for `{}`", r.line, r.expr))
                        .collect();
                    fail(format!(
                        "the `choice` rows for {} in {POLICY_FILE} were written for other \
                         expressions ({}), but the crate now declares `{expr}`: read its licence \
                         again and update the row (or add one when another version of {} still \
                         needs the old row)",
                        pkg.name,
                        written.join("; "),
                        pkg.name
                    ));
                    continue;
                }
                Some((i, r)) => match met.iter().find(|(s, _)| **s == r.take) {
                    Some((s, rs)) => {
                        out.used_choice.insert((i, pkg.name.clone()));
                        side = (*s).clone();
                        rows = rs.clone();
                    }
                    None => {
                        fail(format!(
                            "line {} of {POLICY_FILE} takes `{}`, which is not allowed for it",
                            r.line,
                            side_text(&r.take)
                        ));
                        continue;
                    }
                },
            }
        }
        for i in rows {
            out.used_except.insert((i, pkg.name.clone()));
        }
        out.taken.entry(side_text(&side)).or_default().insert(who);
    }
}

fn check_all(p: &Policy, graphs: &[Graph]) -> Outcome {
    let mut out = Outcome::default();
    for g in graphs {
        check_graph(p, g, &mut out);
    }
    out
}

/// The findings, grouped per crate and problem, for a person to read.
fn report(findings: &[Finding]) -> String {
    // Keyed by (crate, version, problem); the first finding gives the path,
    // and the graphs it occurs in are gathered.
    let mut groups: BTreeMap<(&str, &str, &str), (Vec<&str>, &Finding)> = BTreeMap::new();
    for f in findings {
        let e = groups
            .entry((&f.name, &f.version, &f.text))
            .or_insert_with(|| (Vec::new(), f));
        if !e.0.contains(&f.label.as_str()) {
            e.0.push(&f.label);
        }
    }
    groups
        .iter()
        .map(|((name, version, text), (labels, first))| {
            format!(
                "- {name} {version}: {text}\n    on: {}\n    brought in by: {} ({})",
                labels.join(", "),
                first.path,
                first.role.describe()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn sha256_hex(bytes: &[u8]) -> String {
    mcp::sign::sha256(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Problems with the pinned files: a changed file, a crate that is now
/// another version, or a version in the build whose files no row pins
/// (two versions of one crate can be in the build at once, and the `except`
/// rows match by crate name only).
fn content_problems(p: &Policy, graphs: &[Graph]) -> Vec<String> {
    let mut out = Vec::new();
    let mut crates: Vec<&str> = Vec::new();
    for row in &p.content {
        if !crates.contains(&row.krate.as_str()) {
            crates.push(&row.krate);
        }
    }
    for krate in crates {
        let rows: Vec<&Content> = p.content.iter().filter(|r| r.krate == krate).collect();
        let found: Vec<&Pkg> = graphs
            .iter()
            .flat_map(|g| g.reached_named(krate).map(|(pkg, _)| pkg))
            .collect();
        let reached: BTreeSet<&str> = found.iter().map(|pkg| pkg.version.as_str()).collect();
        let pinned: BTreeSet<&str> = rows.iter().map(|r| r.version.as_str()).collect();
        let reached_text = reached.iter().copied().collect::<Vec<_>>().join(", ");
        let mut stale = false;
        for row in &rows {
            if let Some(pkg) = found.iter().find(|pkg| pkg.version == row.version) {
                let path = pkg.dir.join(&row.file);
                match std::fs::read(&path) {
                    Ok(bytes) => {
                        let actual = sha256_hex(&bytes);
                        if actual != row.sha256 {
                            out.push(format!(
                                "line {}: {} of {}@{} has changed (SHA-256 {actual}; the row pins \
                                 {}). Read the file again; if what it carries is still accepted, \
                                 put the new hash in line {} of {POLICY_FILE}",
                                row.line, row.file, row.krate, row.version, row.sha256, row.line
                            ));
                        }
                    }
                    Err(e) => out.push(format!(
                        "line {}: {} of {}@{} cannot be read ({}): {e}",
                        row.line,
                        row.file,
                        row.krate,
                        row.version,
                        path.display()
                    )),
                }
            } else if reached.is_empty() {
                // Not in any graph: unused_rows reports it.
            } else if reached.is_subset(&pinned) {
                out.push(format!(
                    "line {}: {}@{} is no longer in the build ({} is, and has its own rows): \
                     remove line {} from {POLICY_FILE}",
                    row.line, row.krate, row.version, reached_text, row.line
                ));
            } else {
                stale = true;
                out.push(format!(
                    "line {}: {} is now {} in the build, but the row pins {}. Read {} in the new \
                     version, then update the version and sha256 in line {} of {POLICY_FILE}",
                    row.line, row.krate, reached_text, row.version, row.file, row.line
                ));
            }
        }
        // A stale row's message already names every version in the build.
        if stale {
            continue;
        }
        let lines = rows
            .iter()
            .map(|r| r.line.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        for version in reached.difference(&pinned) {
            out.push(format!(
                "{krate} {version} is in the build, but no `content` row pins its files (lines \
                 {lines} pin {}). Read its files, then add rows `content {krate}@{version} | \
                 <file> | ...` with their sha256 to {POLICY_FILE}",
                pinned.iter().copied().collect::<Vec<_>>().join(", ")
            ));
        }
    }
    out
}

/// Rows that no crate needs any more. Rows with scope `ci` are judged only
/// when the fuzz workspaces were read.
fn unused_rows(p: &Policy, graphs: &[Graph], out: &Outcome, ci_judged: bool) -> Vec<String> {
    let present = |name: &str| {
        graphs
            .iter()
            .any(|g| g.reached_named(name).next().is_some())
    };
    let mut msgs = Vec::new();
    for (i, row) in p.except.iter().enumerate() {
        if row.scope == Scope::Ci && !ci_judged {
            continue;
        }
        for c in &row.crates {
            if !out.used_except.contains(&(i, c.clone())) {
                msgs.push(format!(
                    "line {}: `except {}` names {c}, but {} in any graph: remove {c} from the row \
                     (and the row when it names no crate)",
                    row.line,
                    row.licence,
                    if present(c) {
                        format!("{c} does not need {}", row.licence)
                    } else {
                        format!("{c} is not")
                    }
                ));
            }
        }
    }
    for (i, row) in p.choice.iter().enumerate() {
        for c in &row.crates {
            if !out.used_choice.contains(&(i, c.clone())) {
                msgs.push(format!(
                    "line {}: the `choice` for {c} is not needed: {}",
                    row.line,
                    if present(c) {
                        "every side of its licence is allowed".to_owned()
                    } else {
                        format!("{c} is not in any graph")
                    }
                ));
            }
        }
    }
    for row in &p.with {
        if !out.with_seen.contains(&row.exception) {
            msgs.push(format!(
                "line {}: no crate's licence uses WITH {}",
                row.line, row.exception
            ));
        }
    }
    for row in &p.content {
        if !present(&row.krate) {
            msgs.push(format!(
                "line {}: {} is not in any graph: remove the row",
                row.line, row.krate
            ));
        }
    }
    for row in &p.feature_off {
        if !present(&row.krate) {
            msgs.push(format!(
                "line {}: {} is not in any graph: remove the row",
                row.line, row.krate
            ));
        }
    }
    msgs
}

/// Rows whose decision= is not a heading of docs/decisions.md.
fn decision_problems(p: &Policy, decisions_md: &str) -> Vec<String> {
    let headings: Vec<&str> = decisions_md
        .lines()
        .filter(|l| l.starts_with("## "))
        .collect();
    let mut rows: Vec<(usize, &str)> = Vec::new();
    rows.extend(p.with.iter().map(|r| (r.line, r.decision.as_str())));
    rows.extend(p.except.iter().map(|r| (r.line, r.decision.as_str())));
    rows.extend(
        p.choice
            .iter()
            .filter_map(|r| r.decision.as_deref().map(|d| (r.line, d))),
    );
    rows.extend(p.content.iter().map(|r| (r.line, r.decision.as_str())));
    rows.extend(p.feature_off.iter().map(|r| (r.line, r.decision.as_str())));
    rows.into_iter()
        .filter(|(_, d)| d.trim().is_empty() || !headings.iter().any(|h| h.contains(d)))
        .map(|(line, d)| {
            format!(
                "line {line}: decision=`{d}` is not part of any `## ` heading of docs/decisions.md"
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Reading the real graphs.

fn workspace_root() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    here.ancestors().nth(2).unwrap_or(here).to_path_buf()
}

/// Whether cargo is told to stay offline, as cargo itself reads it.
fn offline() -> bool {
    std::env::var("CARGO_NET_OFFLINE")
        .is_ok_and(|v| matches!(v.to_ascii_lowercase().as_str(), "true" | "1" | "yes"))
}

fn cargo_metadata(
    root: &Path,
    manifest: Option<&Path>,
    triple: &str,
    locked: bool,
) -> Result<Value, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut cmd = Command::new(&cargo);
    cmd.current_dir(root).args([
        "metadata",
        "--format-version",
        "1",
        "--filter-platform",
        triple,
    ]);
    if locked {
        cmd.arg("--locked");
    }
    if offline() {
        cmd.arg("--offline");
    }
    if let Some(m) = manifest {
        cmd.arg("--manifest-path").arg(m);
    }
    let what = manifest.map_or_else(|| "the workspace".to_owned(), |m| m.display().to_string());
    let out = cmd.output().map_err(|e| {
        format!(
            "cargo ({}) could not be started: {e}",
            Path::new(&cargo).display()
        )
    })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = err.lines().rev().take(12).collect();
        return Err(format!(
            "`cargo metadata --filter-platform {triple}` for {what} failed ({}):\n{}",
            out.status,
            tail.into_iter().rev().collect::<Vec<_>>().join("\n")
        ));
    }
    serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("`cargo metadata` for {what} gave output that is not JSON: {e}"))
}

/// The CI-only fuzz workspaces: `crates/<crate>/fuzz/Cargo.toml`
/// (docs/plan/m1-toolchain.md "M1-a3"; REL-a3c adds more in the same place).
fn fuzz_workspaces(root: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(root.join("crates"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("fuzz").join("Cargo.toml"))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found
}

struct Real {
    policy: Policy,
    graphs: Vec<Graph>,
    outcome: Outcome,
    ci_judged: bool,
    notes: Vec<String>,
    decisions: String,
}

fn load() -> Result<Real, String> {
    let root = workspace_root();
    let policy_path = root.join(POLICY_FILE);
    let text = std::fs::read_to_string(&policy_path)
        .map_err(|e| format!("{} cannot be read: {e}", policy_path.display()))?;
    let policy = parse_policy(&text)?;
    let decisions_path = root.join("docs").join("decisions.md");
    let decisions = std::fs::read_to_string(&decisions_path)
        .map_err(|e| format!("{} cannot be read: {e}", decisions_path.display()))?;

    // The three systems at once: each is one `cargo metadata` run.
    let metas: Vec<Result<Value, String>> = std::thread::scope(|s| {
        let handles: Vec<_> = TRIPLES
            .iter()
            .map(|t| {
                let root = &root;
                s.spawn(move || cargo_metadata(root, None, t, true))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err("a cargo metadata thread failed".into()))
            })
            .collect()
    });
    let mut graphs = Vec::new();
    for (triple, meta) in TRIPLES.iter().zip(metas) {
        graphs.push(Graph::from_metadata(triple, &meta?, Scope::Linked)?);
    }

    let mut notes = Vec::new();
    let fuzz = fuzz_workspaces(&root);
    let mut ci_judged = !fuzz.is_empty();
    if fuzz.is_empty() {
        notes.push(
            "no fuzz workspace (crates/*/fuzz/Cargo.toml) exists yet: rows with scope=ci are \
             not judged"
                .to_owned(),
        );
    }
    for manifest in fuzz {
        let rel = manifest
            .strip_prefix(&root)
            .unwrap_or(&manifest)
            .display()
            .to_string()
            .replace('\\', "/");
        // A fuzz workspace keeps no Cargo.lock in git, so cargo resolves it
        // afresh, which needs the registry index.
        match cargo_metadata(&root, Some(&manifest), FUZZ_TRIPLE, false) {
            Ok(meta) => graphs.push(Graph::from_metadata(
                &format!("{rel} ({FUZZ_TRIPLE})"),
                &meta,
                Scope::Ci,
            )?),
            // ASSUMPTION: offline, a fuzz workspace whose crates were never
            // downloaded cannot be resolved; it is then noted, not failed.
            // CI runs online and checks it (docs/decisions.md, package LIC-1).
            Err(e) if offline() => {
                ci_judged = false;
                notes.push(format!(
                    "{rel} was not checked: cargo is offline and could not resolve it ({e})"
                ));
            }
            Err(e) => return Err(e),
        }
    }
    let outcome = check_all(&policy, &graphs);
    Ok(Real {
        policy,
        graphs,
        outcome,
        ci_judged,
        notes,
        decisions,
    })
}

fn real() -> &'static Real {
    static REAL: OnceLock<Result<Real, String>> = OnceLock::new();
    match REAL.get_or_init(load) {
        Ok(r) => r,
        Err(e) => panic!("the licence check could not read its inputs:\n{e}"),
    }
}

// ---------------------------------------------------------------------------
// Tests on the real tree.

#[test]
fn every_crate_meets_the_licence_rule_on_windows_linux_and_macos() {
    let r = real();
    for note in &r.notes {
        eprintln!("note: {note}");
    }
    for triple in TRIPLES {
        let g = r
            .graphs
            .iter()
            .find(|g| g.label == triple)
            .unwrap_or_else(|| panic!("no graph for {triple}"));
        // The walk must reach the program: the app is a member, the UI
        // library is linked, a procedural macro counts as build-time.
        let role_of = |name: &str| g.reached_named(name).map(|(_, r)| r).max();
        assert!(
            g.members
                .iter()
                .any(|m| g.pkgs.get(m).is_some_and(|p| p.name == "openstation-app")),
            "{triple}: openstation-app is not a workspace member"
        );
        assert_eq!(role_of("eframe"), Some(Scope::Linked), "{triple}");
        assert_eq!(role_of("yoke-derive"), Some(Scope::Build), "{triple}");
        let linked = g
            .reached()
            .filter(|(_, p, r)| *r == Scope::Linked && !p.local)
            .count();
        assert!(
            linked > 100,
            "{triple}: only {linked} linked crates were reached"
        );
        eprintln!(
            "{triple}: {} crates reached, {linked} third-party crates linked",
            g.role.len()
        );
    }
    for (side, crates) in &r.outcome.taken {
        eprintln!("taken: {side}: {} crates", crates.len());
    }
    assert!(
        r.outcome.findings.is_empty(),
        "crates outside the licence rule:\n{}",
        report(&r.outcome.findings)
    );
}

#[test]
fn content_pins_match_the_files() {
    let r = real();
    let problems = content_problems(&r.policy, &r.graphs);
    assert!(
        problems.is_empty(),
        "pinned files in {POLICY_FILE} do not match:\n{}",
        problems.join("\n")
    );
    // The three fonts compiled into the program are among the pins, and
    // each was read and hashed above (a pin of a crate that is not in the
    // build is reported by `every_exception_is_still_used`).
    for font in [
        "fonts/Ubuntu-Light.ttf",
        "fonts/Hack-Regular.ttf",
        "fonts/egui-icons.ttf",
    ] {
        let row = r
            .policy
            .content
            .iter()
            .find(|c| c.krate == "epaint_default_fonts" && c.file == font)
            .unwrap_or_else(|| panic!("{POLICY_FILE} does not pin {font}"));
        let pkg = r
            .graphs
            .iter()
            .flat_map(|g| g.reached_named(&row.krate).map(|(p, _)| p))
            .find(|p| p.version == row.version)
            .unwrap_or_else(|| panic!("{}@{} is not in the build", row.krate, row.version));
        assert!(pkg.dir.join(font).is_file(), "{font} was not found");
    }
}

#[test]
fn every_exception_is_still_used() {
    let r = real();
    let unused = unused_rows(&r.policy, &r.graphs, &r.outcome, r.ci_judged);
    assert!(
        unused.is_empty(),
        "rows of {POLICY_FILE} that no crate needs any more:\n{}",
        unused.join("\n")
    );
}

#[test]
fn every_row_names_a_decision_of_record() {
    let r = real();
    let problems = decision_problems(&r.policy, &r.decisions);
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn the_lock_only_crates_stay_out() {
    let r = real();
    let mut found = Vec::new();
    for g in &r.graphs {
        for name in LOCK_ONLY {
            for (id, pkg, role) in g.reached().filter(|(_, p, _)| p.name == name) {
                found.push(format!(
                    "{name} {} entered the build on {} ({}), through {}. It is {}, which the \
                     policy does not allow: ask the owner for a decision on it, or turn off the \
                     feature that brings it (ADR-012 refused eframe's clipboard feature for this \
                     reason)",
                    pkg.version,
                    g.label,
                    role.describe(),
                    g.path_to(id),
                    pkg.license.as_deref().unwrap_or("without a licence")
                ));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

// ---------------------------------------------------------------------------
// Tests of the reader and the rule on small graphs, so each can be seen to
// fail.

#[test]
fn the_spdx_reader_reads_the_forms_in_the_lock_file() {
    let t = |id: &str| Term {
        id: id.to_owned(),
        with: None,
    };
    let llvm = Term {
        id: "Apache-2.0".into(),
        with: Some("LLVM-exception".into()),
    };
    assert_eq!(
        spdx_sides("MIT/Apache-2.0").unwrap(),
        vec![vec![t("MIT")], vec![t("Apache-2.0")]]
    );
    assert_eq!(
        spdx_sides("Apache-2.0 / MIT").unwrap(),
        vec![vec![t("Apache-2.0")], vec![t("MIT")]]
    );
    assert_eq!(
        spdx_sides("(MIT OR Apache-2.0) AND Unicode-3.0").unwrap(),
        vec![
            vec![t("MIT"), t("Unicode-3.0")],
            vec![t("Apache-2.0"), t("Unicode-3.0")]
        ]
    );
    assert_eq!(
        spdx_sides("Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT").unwrap(),
        vec![vec![llvm], vec![t("Apache-2.0")], vec![t("MIT")]]
    );
    assert_eq!(
        spdx_sides("Apache-2.0 OR GPL-2.0-only").unwrap(),
        vec![vec![t("Apache-2.0")], vec![t("GPL-2.0-only")]]
    );
    // AND binds tighter than OR, and a licence named twice is one licence.
    assert_eq!(
        spdx_sides("MIT OR Apache-2.0 AND MIT").unwrap(),
        vec![vec![t("MIT")], vec![t("Apache-2.0"), t("MIT")]]
    );
    assert_eq!(
        spdx_sides("(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0")
            .unwrap()
            .len(),
        2
    );
    for (bad, says) in [
        ("", "empty"),
        ("MIT AND", "ends"),
        ("(MIT OR Apache-2.0", "not closed"),
        ("MIT WITH", "after WITH"),
        ("(MIT) WITH LLVM-exception", "parentheses"),
        ("(MIT WITH LLVM-exception) WITH x", "parentheses"),
        ("MIT WITH LLVM-exception WITH x", "unexpected"),
        ("MIT WITH OR", "after WITH"),
        ("MIT Apache-2.0", "unexpected"),
        ("OR MIT", "expected a licence"),
    ] {
        let e = spdx_sides(bad)
            .err()
            .unwrap_or_else(|| panic!("`{bad}` was read"));
        assert!(e.contains(says), "`{bad}`: {e}");
    }
}

/// A small `cargo metadata` document: the first crate is the workspace
/// member; versions are 1.0.0 unless the name is `name@version`.
struct Fixture {
    dir: PathBuf,
    pkgs: Vec<FixturePkg>,
    edges: Vec<FixtureEdge>,
}

struct FixturePkg {
    name: String,
    version: String,
    license: Option<String>,
    proc_macro: bool,
    license_file: Option<String>,
    /// The features cargo resolved as on.
    features: Vec<String>,
    /// The crate's feature table: (feature, what it turns on).
    table: Vec<(String, Vec<String>)>,
}

struct FixtureEdge {
    from: String,
    to: String,
    kind: Option<&'static str>,
    optional: bool,
}

impl Fixture {
    fn new() -> Self {
        Fixture {
            dir: PathBuf::from("fixture"),
            pkgs: Vec::new(),
            edges: Vec::new(),
        }
    }

    fn split(name: &str) -> (String, String) {
        name.split_once('@')
            .map_or((name.to_owned(), "1.0.0".to_owned()), |(n, v)| {
                (n.to_owned(), v.to_owned())
            })
    }

    fn id(name: &str) -> String {
        let (n, v) = Self::split(name);
        format!("{n} {v}")
    }

    fn add(mut self, name: &str, license: Option<&str>, proc_macro: bool) -> Self {
        let (name, version) = Self::split(name);
        self.pkgs.push(FixturePkg {
            name,
            version,
            license: license.map(str::to_owned),
            proc_macro,
            license_file: None,
            features: Vec::new(),
            table: Vec::new(),
        });
        self
    }

    /// A crate that names a licence file in place of an expression.
    fn license_file(mut self, name: &str, file: &str) -> Self {
        if let Some(p) = self.find(name) {
            p.license = None;
            p.license_file = Some(file.to_owned());
        }
        self
    }

    fn pkg(self, name: &str, license: Option<&str>) -> Self {
        self.add(name, license, false)
    }

    fn proc_macro(self, name: &str, license: Option<&str>) -> Self {
        self.add(name, license, true)
    }

    fn find(&mut self, name: &str) -> Option<&mut FixturePkg> {
        let (n, _) = Self::split(name);
        self.pkgs.iter_mut().find(|p| p.name == n)
    }

    /// The features cargo resolved as on for `name`.
    fn features(mut self, name: &str, features: &[&str]) -> Self {
        if let Some(p) = self.find(name) {
            p.features = features.iter().map(|f| (*f).to_owned()).collect();
        }
        self
    }

    /// One row of `name`'s feature table.
    fn feature_row(mut self, name: &str, feature: &str, turns_on: &[&str]) -> Self {
        if let Some(p) = self.find(name) {
            let list = turns_on.iter().map(|f| (*f).to_owned()).collect();
            p.table.push((feature.to_owned(), list));
        }
        self
    }

    fn edge(mut self, from: &str, to: &str, kind: Option<&'static str>, optional: bool) -> Self {
        self.edges.push(FixtureEdge {
            from: Self::id(from),
            to: Self::id(to),
            kind,
            optional,
        });
        self
    }

    fn dep(self, from: &str, to: &str, kind: Option<&'static str>) -> Self {
        self.edge(from, to, kind, false)
    }

    fn optional_dep(self, from: &str, to: &str) -> Self {
        self.edge(from, to, None, true)
    }

    fn metadata(&self) -> Value {
        let name_of = |id: &str| id.split(' ').next().unwrap_or("").to_owned();
        let packages: Vec<Value> = self
            .pkgs
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let id = format!("{} {}", p.name, p.version);
                let kind = if p.proc_macro { "proc-macro" } else { "lib" };
                // The member is a local crate; the others come from a
                // registry, as cargo reports them.
                let source = if i == 0 {
                    Value::Null
                } else {
                    Value::from("registry+fixture")
                };
                let manifest = self
                    .dir
                    .join(format!("{}-{}", p.name, p.version))
                    .join("Cargo.toml");
                let dependencies: Vec<Value> = self
                    .edges
                    .iter()
                    .filter(|e| e.from == id)
                    .map(|e| {
                        serde_json::json!({
                            "name": name_of(&e.to),
                            "rename": null,
                            "optional": e.optional,
                            "kind": e.kind,
                        })
                    })
                    .collect();
                let table: serde_json::Map<String, Value> = p
                    .table
                    .iter()
                    .map(|(f, on)| (f.clone(), Value::from(on.clone())))
                    .collect();
                serde_json::json!({
                    "id": id,
                    "name": p.name,
                    "version": p.version,
                    "license": p.license,
                    "license_file": p.license_file,
                    "source": source,
                    "manifest_path": manifest.display().to_string(),
                    "targets": [{ "kind": [kind] }],
                    "dependencies": dependencies,
                    "features": table,
                })
            })
            .collect();
        let nodes: Vec<Value> = self
            .pkgs
            .iter()
            .map(|p| {
                let id = format!("{} {}", p.name, p.version);
                let deps: Vec<Value> = self
                    .edges
                    .iter()
                    .filter(|e| e.from == id)
                    .map(|e| {
                        serde_json::json!({
                            "pkg": e.to,
                            "dep_kinds": [{ "kind": e.kind, "target": null }],
                        })
                    })
                    .collect();
                serde_json::json!({ "id": id, "deps": deps, "features": p.features })
            })
            .collect();
        let member = self
            .pkgs
            .first()
            .map(|p| format!("{} {}", p.name, p.version));
        serde_json::json!({
            "packages": packages,
            "workspace_members": [member],
            "resolve": { "nodes": nodes, "root": null },
        })
    }

    fn graph(&self, ceiling: Scope) -> Graph {
        Graph::from_metadata("fixture", &self.metadata(), ceiling).unwrap()
    }
}

fn real_policy() -> Policy {
    let text = std::fs::read_to_string(workspace_root().join(POLICY_FILE)).unwrap();
    parse_policy(&text).unwrap()
}

const APP: Option<&str> = Some("MIT OR Apache-2.0");

#[test]
fn a_copyleft_only_crate_fails() {
    let p = real_policy();
    let g = Fixture::new()
        .pkg("app", APP)
        .pkg("middle", Some("MIT"))
        .pkg("gpl-thing", Some("GPL-3.0-only"))
        .pkg("bsl-thing", Some("BSL-1.0"))
        .dep("app", "middle", None)
        .dep("middle", "gpl-thing", None)
        .dep("app", "bsl-thing", Some("build"))
        .graph(Scope::Linked);
    let out = check_all(&p, &[g]);
    let text = report(&out.findings);
    assert_eq!(out.findings.len(), 2, "{text}");
    let gpl = out.findings.iter().find(|f| f.name == "gpl-thing").unwrap();
    assert!(gpl.text.contains("GPL-3.0-only"), "{text}");
    assert_eq!(gpl.path, "app -> middle -> gpl-thing");
    assert_eq!(gpl.role, Scope::Linked);
    // Build-time crates fall under the rule too.
    let bsl = out.findings.iter().find(|f| f.name == "bsl-thing").unwrap();
    assert!(bsl.text.contains("BSL-1.0"), "{text}");
    assert_eq!(bsl.role, Scope::Build);
    assert!(text.contains("gpl-thing 1.0.0") && text.contains("bsl-thing 1.0.0"));
    assert!(text.contains("docs/decisions.md"), "{text}");
    // The crates the list allows pass, and the side taken follows the
    // policy's order of preference.
    assert!(
        out.taken
            .get("MIT")
            .is_some_and(|c| c.contains("app 1.0.0"))
    );
}

#[test]
fn a_crate_without_a_licence_fails() {
    let p = real_policy();
    let g = Fixture::new()
        .pkg("app", None)
        .pkg("quiet", None)
        .dep("app", "quiet", None)
        .graph(Scope::Linked);
    let out = check_all(&p, &[g]);
    assert_eq!(out.findings.len(), 2, "{}", report(&out.findings));
    // The project's own crate is told how to declare its licence.
    let own = out.findings.iter().find(|f| f.name == "app").unwrap();
    assert!(
        own.text.contains("license.workspace = true"),
        "{}",
        own.text
    );
    let other = out.findings.iter().find(|f| f.name == "quiet").unwrap();
    assert!(
        other.text.contains("no licence expression"),
        "{}",
        other.text
    );

    // A crate that names only a licence file passes when an `except
    // license-file` row names it, within the row's scope.
    let p = parse_policy(
        "allow MIT\nexcept license-file | crates=filed | scope=build | source=filed/LICENSE | \
         decision=d\n",
    )
    .unwrap();
    for (kind, passes) in [(Some("build"), true), (None, false)] {
        let g = Fixture::new()
            .pkg("app", Some("MIT"))
            .pkg("filed", None)
            .license_file("filed", "LICENSE")
            .dep("app", "filed", kind)
            .graph(Scope::Linked);
        let out = check_all(&p, &[g]);
        assert_eq!(
            out.findings.is_empty(),
            passes,
            "{kind:?}: {}",
            report(&out.findings)
        );
        assert_eq!(out.used_except.contains(&(0, "filed".into())), passes);
        if !passes {
            assert!(out.findings[0].text.contains("license-file: LICENSE"));
        }
    }
}

/// An exception reaches only as far as its scope: libFuzzer's NCSA is
/// accepted in a CI-only fuzz workspace and nowhere closer; Unicode-3.0 is
/// accepted for yoke-derive as a procedural macro, not linked.
#[test]
fn an_exception_reaches_only_as_far_as_its_scope() {
    let p = real_policy();
    let fuzz = Fixture::new()
        .pkg("app-fuzz", APP)
        .pkg("libfuzzer-sys", Some("(MIT OR Apache-2.0) AND NCSA"))
        .dep("app-fuzz", "libfuzzer-sys", None);
    let out = check_all(&p, &[fuzz.graph(Scope::Ci)]);
    assert!(out.findings.is_empty(), "{}", report(&out.findings));
    assert!(out.used_except.iter().any(|(_, c)| c == "libfuzzer-sys"));

    for kind in [None, Some("build"), Some("dev")] {
        let shipped = Fixture::new()
            .pkg("app", APP)
            .pkg("libfuzzer-sys", Some("(MIT OR Apache-2.0) AND NCSA"))
            .dep("app", "libfuzzer-sys", kind);
        let out = check_all(&p, &[shipped.graph(Scope::Linked)]);
        assert_eq!(out.findings.len(), 1, "{kind:?}");
        let text = &out.findings[0].text;
        assert!(
            text.contains("NCSA") && text.contains("scope=ci"),
            "{kind:?}: {text}"
        );
    }

    let macros = Fixture::new()
        .pkg("app", APP)
        .pkg("zerovec", Some("MIT"))
        .proc_macro("yoke-derive", Some("Unicode-3.0"))
        .dep("app", "zerovec", None)
        .dep("zerovec", "yoke-derive", None);
    let out = check_all(&p, &[macros.graph(Scope::Linked)]);
    assert!(out.findings.is_empty(), "{}", report(&out.findings));
    let linked = Fixture::new()
        .pkg("app", APP)
        .pkg("yoke-derive", Some("Unicode-3.0"))
        .dep("app", "yoke-derive", None);
    let out = check_all(&p, &[linked.graph(Scope::Linked)]);
    assert_eq!(out.findings.len(), 1, "{}", report(&out.findings));
    assert!(out.findings[0].text.contains("scope=build"));
    // The same licence for a crate the row does not name is refused.
    let other = Fixture::new()
        .pkg("app", APP)
        .pkg("new-unicode-crate", Some("Unicode-3.0"))
        .dep("app", "new-unicode-crate", None);
    let out = check_all(&p, &[other.graph(Scope::Linked)]);
    assert_eq!(out.findings.len(), 1);
    assert!(out.findings[0].text.contains("no `except` row accepts it"));
}

/// Where a crate offers a side outside the list, the policy must name the
/// side taken; the row stops matching when the crate's licence changes.
#[test]
fn a_choice_with_a_side_outside_the_list_needs_a_choice_row() {
    let p = real_policy();
    let g = Fixture::new()
        .pkg("app", APP)
        .pkg("memchr", Some("Unlicense OR MIT"))
        .pkg("unlisted", Some("Unlicense OR MIT"))
        .pkg(
            "rustix",
            Some("Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT"),
        )
        .dep("app", "memchr", None)
        .dep("app", "unlisted", None)
        .dep("app", "rustix", None)
        .graph(Scope::Linked);
    let out = check_all(&p, &[g]);
    assert_eq!(out.findings.len(), 1, "{}", report(&out.findings));
    let f = &out.findings[0];
    assert_eq!(f.name, "unlisted");
    assert!(
        f.text
            .contains("choice unlisted | Unlicense OR MIT | take=MIT"),
        "{}",
        f.text
    );
    assert!(out.taken["MIT"].contains("memchr 1.0.0"));
    // All three sides of rustix's expression are allowed: no row needed.
    assert!(out.taken["MIT"].contains("rustix 1.0.0"));

    let changed = Fixture::new()
        .pkg("app", APP)
        .pkg("memchr", Some("Unlicense OR GPL-3.0-only OR MIT"))
        .dep("app", "memchr", None)
        .graph(Scope::Linked);
    let out = check_all(&p, &[changed]);
    assert_eq!(out.findings.len(), 1);
    assert!(
        out.findings[0].text.contains("now declares"),
        "{}",
        out.findings[0].text
    );

    // Two versions of one crate with different choices: each takes the row
    // written for its own expression.
    let p = parse_policy(
        "allow MIT\n\
         allow Apache-2.0\n\
         choice twin | Unlicense OR MIT | take=MIT | source=s\n\
         choice twin | Unlicense OR Apache-2.0 | take=Apache-2.0 | source=s\n",
    )
    .unwrap();
    let twins = Fixture::new()
        .pkg("app", Some("MIT"))
        .pkg("twin", Some("Unlicense OR MIT"))
        .pkg("twin@2.0.0", Some("Unlicense OR Apache-2.0"))
        .dep("app", "twin", None)
        .dep("app", "twin@2.0.0", None);
    let graphs = [twins.graph(Scope::Linked)];
    let out = check_all(&p, &graphs);
    assert!(out.findings.is_empty(), "{}", report(&out.findings));
    assert!(out.taken["MIT"].contains("twin 1.0.0"));
    assert!(out.taken["Apache-2.0"].contains("twin 2.0.0"));
    assert!(out.used_choice.contains(&(0, "twin".into())));
    assert!(out.used_choice.contains(&(1, "twin".into())));
    assert!(unused_rows(&p, &graphs, &out, false).is_empty());
    // A third expression that neither row was written for names both rows.
    let third = Fixture::new()
        .pkg("app", Some("MIT"))
        .pkg("twin@3.0.0", Some("Unlicense OR MIT OR Apache-2.0"))
        .dep("app", "twin@3.0.0", None)
        .graph(Scope::Linked);
    let out = check_all(&p, &[third]);
    assert_eq!(out.findings.len(), 1, "{}", report(&out.findings));
    let text = &out.findings[0].text;
    assert!(
        text.contains("now declares") && text.contains("line 3") && text.contains("line 4"),
        "{text}"
    );
}

#[test]
fn a_feature_that_must_stay_off_fails_when_turned_on() {
    let p = real_policy();
    let fonts = Some("(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0");
    let off = Fixture::new()
        .pkg("app", APP)
        .pkg("epaint_default_fonts", fonts)
        .features("epaint_default_fonts", &["default"])
        .dep("app", "epaint_default_fonts", None);
    let out = check_all(&p, &[off.graph(Scope::Linked)]);
    assert!(out.findings.is_empty(), "{}", report(&out.findings));
    let on = off.features(
        "epaint_default_fonts",
        &["default", "monochrome_emoji_fonts"],
    );
    let out = check_all(&p, &[on.graph(Scope::Linked)]);
    assert_eq!(out.findings.len(), 1, "{}", report(&out.findings));
    assert!(out.findings[0].text.contains("monochrome_emoji_fonts"));
    assert!(out.findings[0].text.contains("Noto Emoji"));
}

/// An optional crate that a feature names only weakly (`name?/feature`) is
/// listed by `cargo metadata` but not built; it is not counted. Turned on
/// by its implicit feature, by `dep:name` or by `name/feature`, it is.
#[test]
fn an_optional_crate_counts_only_when_a_feature_turns_it_on() {
    let p = real_policy();
    let base = || {
        Fixture::new()
            .pkg("app", APP)
            .pkg("windowing", Some("MIT"))
            .pkg("clipboard", Some("BSL-1.0"))
            .dep("app", "windowing", None)
            .optional_dep("windowing", "clipboard")
            .feature_row("windowing", "wayland", &["clipboard?/wayland"])
            .feature_row("windowing", "copy", &["dep:clipboard"])
            .feature_row("windowing", "paste", &["clipboard/paste"])
    };
    let weak = base().features("windowing", &["wayland"]);
    let out = check_all(&p, &[weak.graph(Scope::Linked)]);
    assert!(out.findings.is_empty(), "{}", report(&out.findings));
    for on in ["clipboard", "copy", "paste"] {
        let g = base().features("windowing", &["wayland", on]);
        let out = check_all(&p, &[g.graph(Scope::Linked)]);
        assert_eq!(out.findings.len(), 1, "{on}: {}", report(&out.findings));
        assert_eq!(
            out.findings[0].path, "app -> windowing -> clipboard",
            "{on}"
        );
    }
}

/// A pinned file that changes, or a crate that moves to a new version,
/// fails until a person reads the file again.
#[test]
fn a_changed_pinned_file_or_a_new_version_fails() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("licence_rule_pins");
    let font_dir = dir.join("somefont-1.0.0").join("fonts");
    std::fs::create_dir_all(&font_dir).unwrap();
    std::fs::write(font_dir.join("Some.ttf"), b"the font as it was read").unwrap();
    let good = sha256_hex(b"the font as it was read");
    let policy = |sha: &str, version: &str| {
        parse_policy(&format!(
            "allow MIT\ncontent somefont@{version} | fonts/Some.ttf | MIT | sha256={sha} | \
             source=x | decision=y\n"
        ))
        .unwrap()
    };
    let mut fx = Fixture::new()
        .pkg("app", APP)
        .pkg("somefont", Some("MIT"))
        .dep("app", "somefont", None);
    fx.dir = dir.clone();
    let g = [fx.graph(Scope::Linked)];
    assert_eq!(
        content_problems(&policy(&good, "1.0.0"), &g),
        Vec::<String>::new()
    );

    let stale = "0".repeat(64);
    let problems = content_problems(&policy(&stale, "1.0.0"), &g);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].contains("fonts/Some.ttf") && problems[0].contains("has changed"),
        "{problems:?}"
    );
    assert!(problems[0].contains(&good), "{problems:?}");

    let problems = content_problems(&policy(&good, "0.9.0"), &g);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].contains("is now 1.0.0") && problems[0].contains("pins 0.9.0"),
        "{problems:?}"
    );

    // A second version of the crate in the build: its files are compiled in
    // too, so they need rows of their own; the pinned version passing is
    // not enough.
    let new_dir = dir.join("somefont-1.1.0").join("fonts");
    std::fs::create_dir_all(&new_dir).unwrap();
    std::fs::write(new_dir.join("Some.ttf"), b"the font in its next version").unwrap();
    let new_good = sha256_hex(b"the font in its next version");
    let mut fx2 = Fixture::new()
        .pkg("app", APP)
        .pkg("somefont", Some("MIT"))
        .pkg("somefont@1.1.0", Some("MIT"))
        .dep("app", "somefont", None)
        .dep("app", "somefont@1.1.0", None);
    fx2.dir = dir.clone();
    let both = [fx2.graph(Scope::Linked)];
    let problems = content_problems(&policy(&good, "1.0.0"), &both);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].contains("somefont 1.1.0 is in the build")
            && problems[0].contains("no `content` row pins"),
        "{problems:?}"
    );
    let two_rows = |sha_new: &str| {
        parse_policy(&format!(
            "allow MIT\n\
             content somefont@1.0.0 | fonts/Some.ttf | MIT | sha256={good} | source=x | decision=y\n\
             content somefont@1.1.0 | fonts/Some.ttf | MIT | sha256={sha_new} | source=x | decision=y\n"
        ))
        .unwrap()
    };
    assert_eq!(
        content_problems(&two_rows(&new_good), &both),
        Vec::<String>::new()
    );
    // Each version's file is hashed: the second one changing fails.
    let problems = content_problems(&two_rows(&stale), &both);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].contains("line 3") && problems[0].contains("somefont@1.1.0 has changed"),
        "{problems:?}"
    );
    // A row for a version that left, while the other has its rows.
    let problems = content_problems(&two_rows(&new_good), &g);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].contains("line 3") && problems[0].contains("no longer in the build"),
        "{problems:?}"
    );

    // A file that is gone is an error, not a pass.
    std::fs::remove_file(font_dir.join("Some.ttf")).unwrap();
    let problems = content_problems(&policy(&good, "1.0.0"), &g);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("cannot be read"), "{problems:?}");
}

/// Rows that no crate needs are reported, so the list cannot rot.
#[test]
fn a_row_nobody_needs_is_reported() {
    let p = parse_policy(
        "allow MIT\n\
         with LLVM-exception | source=s | decision=d\n\
         except Unicode-3.0 | crates=used,gone | scope=linked | source=s | decision=d\n\
         except NCSA | crates=libfuzzer-sys | scope=ci | source=s | decision=d\n\
         choice old | Unlicense OR MIT | take=MIT | source=s\n\
         content vanished@1.0.0 | f | MIT | sha256=",
    );
    // The last row is cut: the reader names its line.
    let e = p.err().unwrap();
    assert!(e.contains("line 6") && e.contains("sha256="), "{e}");

    let p = parse_policy(&format!(
        "allow MIT\n\
         with LLVM-exception | source=s | decision=d\n\
         except Unicode-3.0 | crates=used,gone | scope=linked | source=s | decision=d\n\
         except NCSA | crates=libfuzzer-sys | scope=ci | source=s | decision=d\n\
         choice old | Unlicense OR MIT | take=MIT | source=s\n\
         content vanished@1.0.0 | f | MIT | sha256={} | source=s | decision=d\n\
         feature-off vanished/feat | reason=r | decision=d\n",
        "a".repeat(64)
    ))
    .unwrap();
    let g = Fixture::new()
        .pkg("app", Some("MIT"))
        .pkg("used", Some("Unicode-3.0"))
        .pkg("old", Some("MIT"))
        .dep("app", "used", None)
        .dep("app", "old", None)
        .graph(Scope::Linked);
    let graphs = [g];
    let out = check_all(&p, &graphs);
    assert!(out.findings.is_empty(), "{}", report(&out.findings));
    let unused = unused_rows(&p, &graphs, &out, false);
    let all = unused.join("\n");
    assert_eq!(unused.len(), 5, "{all}");
    assert!(
        all.contains("line 2: no crate's licence uses WITH LLVM-exception"),
        "{all}"
    );
    assert!(
        all.contains("line 3: `except Unicode-3.0` names gone"),
        "{all}"
    );
    assert!(!all.contains("names used"), "{all}");
    assert!(
        all.contains("line 5: the `choice` for old is not needed: every side"),
        "{all}"
    );
    assert!(
        all.contains("line 6: vanished is not in any graph"),
        "{all}"
    );
    assert!(
        all.contains("line 7: vanished is not in any graph"),
        "{all}"
    );
    // The ci row is judged once the fuzz workspaces were read.
    let unused = unused_rows(&p, &graphs, &out, true);
    assert_eq!(unused.len(), 6, "{}", unused.join("\n"));
    assert!(unused.iter().any(|u| u.contains("names libfuzzer-sys")));
}

#[test]
fn the_policy_reader_names_the_line_of_a_bad_row() {
    for (text, says) in [
        ("allow MIT\nallow MIT", "line 2: `allow MIT` is given twice"),
        (
            "allow MIT OR Apache-2.0",
            "line 1: expected one SPDX licence id",
        ),
        ("allow MIT\npermit BSD", "line 2: unknown row `permit`"),
        (
            "allow MIT\nexcept NCSA | crates=x | scope=shipped | source=s | decision=d",
            "scope=`shipped`",
        ),
        (
            "allow MIT\nexcept NCSA | crates=x | scope=ci | decision=d",
            "`source=` is missing",
        ),
        (
            "allow MIT\nexcept NCSA | crates=x | scope=ci | source=s | decision=d | note=n",
            "unknown field `note=`",
        ),
        (
            "allow MIT\nchoice x | Unlicense OR MIT | take=BSD-3-Clause | source=s",
            "is not one side",
        ),
        (
            "allow MIT\nchoice x | Unlicense OR MIT | take=MIT OR Unlicense | source=s",
            "must be one side",
        ),
        (
            "allow MIT\nchoice x | Unlicense OR MIT | take=MIT | source=s | decision=",
            "line 2: `decision=` is empty",
        ),
        (
            "allow MIT\nchoice x | Unlicense OR MIT | take=MIT | source=s\n\
             choice y, x | MIT OR Unlicense | take=MIT | source=s",
            "line 3: line 2 already names the side taken",
        ),
        (
            "allow MIT\ncontent x | f | MIT | sha256=00 | source=s | decision=d",
            "<crate>@<version>",
        ),
        (
            "allow MIT\ncontent x@1 | f | MIT | sha256=00 | source=s | decision=d",
            "64 hexadecimal digits",
        ),
        (
            "allow MIT\nfeature-off x | reason=r | decision=d",
            "<crate>/<feature>",
        ),
        ("# only a comment", "no `allow` row"),
    ] {
        let e = parse_policy(text)
            .err()
            .unwrap_or_else(|| panic!("`{text}` was accepted"));
        assert!(e.contains(says), "`{text}`: {e}");
    }
}

#[test]
fn a_decision_that_is_not_on_record_is_reported() {
    let p = parse_policy(
        "allow MIT\n\
         except NCSA | crates=x | scope=ci | source=s | decision=User decisions on the plan\n\
         except Unicode-3.0 | crates=y | scope=linked | source=s | decision=Something never decided\n",
    )
    .unwrap();
    let md = "# Decisions\n\n## User decisions on the plan - 2026-12-23\n\nUser decisions on \
              the plan, Something never decided (in a paragraph, not a heading)\n";
    let problems = decision_problems(&p, md);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].contains("line 3") && problems[0].contains("Something never decided"),
        "{problems:?}"
    );
}
