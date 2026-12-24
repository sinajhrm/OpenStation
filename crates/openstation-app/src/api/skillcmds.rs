//! The skill commands (M8 stage 5): list the assistant's skills, show one,
//! write a new one, switch them on and off, read them again, show the
//! skills folder. Never offered to AI clients ([`crate::agent`] hides
//! `ai.*`). `ai.skill.use` needs the open chat: the window runs it.
//!
//! A new chat takes the skills as they are when it begins (its tools never
//! change); a chat already open keeps the ones it began with.

use super::assistcmds::with_ai;
use super::{ApiError, Args, Ctx, Outcome};
use crate::assistant::skills::{self, Skill};

/// One line of a skill for `ai.skill.list` and Preferences: its name, where
/// it comes from, on or off, who may use it, its description (short).
#[must_use]
pub fn row(s: &Skill) -> String {
    let mut who = String::new();
    if !s.model_invocable {
        who.push_str(", only when you use it");
    }
    if !s.user_invocable {
        who.push_str(", only for the model");
    }
    format!(
        "{}  {}  {}{who}  {}",
        s.name,
        s.source.word(),
        if s.enabled { "on" } else { "off" },
        crate::assistant::short(&s.description, 100)
    )
}

/// `ai.skill.list`.
pub(super) fn list(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    with_ai(ctx, false, |ai| {
        let c = ai.skill_catalog();
        let mut rows = Vec::new();
        for s in &c.skills {
            rows.push(row(s));
            rows.extend(s.notes.iter().map(|n| format!("  note: {n}")));
        }
        rows.extend(c.problems.iter().map(|p| format!("problem: {p}")));
        let on = c.skills.iter().filter(|s| s.enabled).count();
        let place = match ai.skills_dir() {
            Some(d) => format!("your skills folder: {}", d.display()),
            None => "settings in memory: no skills folder of yours".to_owned(),
        };
        let others = if ai.skills.other {
            "other assistants' skills on"
        } else {
            "other assistants' skills off"
        };
        Ok(Outcome {
            message: format!(
                "{} skills, {on} on ({place}; {others}); new chats offer the ones on",
                c.skills.len()
            ),
            rows,
            reloaded: false,
        })
    })
}

/// The skill `name` of the catalog, or a refusal that lists them.
fn find<'a>(c: &'a skills::Catalog, name: &str) -> Result<&'a Skill, ApiError> {
    c.find(name).ok_or_else(|| {
        ApiError::new(format!(
            "there is no skill {name} (ai.skill.list shows them: {})",
            c.skills
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })
}

/// `ai.skill.show`.
pub(super) fn show(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let name = a.need("name")?.to_owned();
    with_ai(ctx, false, |ai| {
        let c = ai.skill_catalog();
        let s = find(&c, &name)?;
        let yes = |b: bool| if b { "yes" } else { "no" };
        let mut rows = vec![
            format!("name: {}", s.name),
            format!("description: {}", s.description),
            format!("from: {}", s.source.word()),
            format!("state: {}", if s.enabled { "on" } else { "off" }),
            format!("the model may load it: {}", yes(s.model_invocable)),
            format!("you may use it (ai.skill.use): {}", yes(s.user_invocable)),
        ];
        if let Some(d) = &s.dir {
            rows.push(format!("folder: {}", d.display()));
        }
        for (k, v) in [
            ("license", &s.license),
            ("compatibility", &s.compatibility),
            ("argument-hint", &s.argument_hint),
        ] {
            if let Some(v) = v {
                rows.push(format!("{k}: {v}"));
            }
        }
        rows.extend(s.metadata.iter().map(|(k, v)| format!("metadata {k}: {v}")));
        if let Some(t) = &s.allowed_tools {
            rows.push(format!("allowed-tools: {t} (ignored)"));
        }
        rows.extend(s.notes.iter().map(|n| format!("note: {n}")));
        rows.push(String::new());
        rows.extend(s.body.lines().map(str::to_owned));
        Ok(Outcome {
            message: format!("skill {} ({})", s.name, s.source.word()),
            rows,
            reloaded: false,
        })
    })
}

/// A description as one YAML double-quoted scalar.
fn yaml_quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// `ai.skill.new`.
pub(super) fn new(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let name = a.need("name")?.to_owned();
    let description = a.need("description")?.to_owned();
    let problems = skills::name_problems(&name);
    if !problems.is_empty() {
        return Err(ApiError::new(format!(
            "{name} cannot name a skill: {}",
            problems.join("; ")
        )));
    }
    if description.chars().count() > skills::MAX_DESCRIPTION {
        return Err(ApiError::new(format!(
            "the description has {} characters: at most {}",
            description.chars().count(),
            skills::MAX_DESCRIPTION
        )));
    }
    with_ai(ctx, false, |ai| {
        let root = ai.skills_dir().ok_or_else(|| {
            ApiError::new(
                "this run keeps its settings in memory: there is no skills folder to write a skill in",
            )
        })?;
        let dir = root.join(&name);
        if dir.exists() {
            return Err(ApiError::new(format!(
                "your skills folder has {name} already ({}): edit its SKILL.md, or choose another name",
                dir.display()
            )));
        }
        let text = format!(
            "---\nname: {name}\ndescription: {}\n---\n\n# {name}\n\nWrite here, step by step, how the \
             assistant should do this kind of task: which commands to run and what to check. The \
             description above says when the assistant loads this skill.\n",
            yaml_quoted(&description)
        );
        std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::write(dir.join("SKILL.md"), text))
            .map_err(|e| ApiError::new(format!("{}: {e}", dir.display())))?;
        Ok(Outcome::say(format!(
            "skill {name} written to {}: edit its instructions there; new chats offer it",
            dir.join("SKILL.md").display()
        )))
    })
}

/// `ai.skill.enable` and `ai.skill.disable`.
fn switch(ctx: &mut Ctx<'_>, a: &Args<'_>, on: bool) -> Result<Outcome, ApiError> {
    let name = a.need("name")?.to_owned();
    with_ai(ctx, true, |ai| {
        let c = ai.skill_catalog();
        let s = find(&c, &name)?;
        let name = s.name.clone();
        if on {
            ai.skills.off.remove(&name);
        } else {
            ai.skills.off.insert(name.clone());
        }
        Ok(Outcome::say(if on {
            format!("{name} is on: new chats offer it")
        } else {
            format!("{name} is off: new chats do not offer it")
        }))
    })
}

/// `ai.skill.enable`.
pub(super) fn enable(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    switch(ctx, a, true)
}

/// `ai.skill.disable`.
pub(super) fn disable(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    switch(ctx, a, false)
}

/// `ai.skill.reload`.
pub(super) fn reload(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let others = match a.text("others") {
        None => None,
        Some(_) => Some(a.flag_or("others", false)?),
    };
    with_ai(ctx, others.is_some(), |ai| {
        if let Some(on) = others {
            ai.skills.other = on;
        }
        let c = ai.skill_catalog();
        let on = c.skills.iter().filter(|s| s.enabled).count();
        let mut message = format!(
            "{} skills read, {on} on, {} problems",
            c.skills.len(),
            c.problems.len()
        );
        if let Some(on) = others {
            message.push_str(if on {
                "; other assistants' skills on this computer are read too"
            } else {
                "; other assistants' skills are not read"
            });
        }
        message.push_str(": new chats offer them (a chat already open keeps its own)");
        Ok(Outcome {
            message,
            rows: c.problems.iter().map(|p| format!("problem: {p}")).collect(),
            reloaded: false,
        })
    })
}

/// `ai.skill.folder`: the window shows it in the system's file manager
/// (made when missing); otherwise it says where it is.
pub(super) fn folder(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let window = ctx.settings.is_some() && ctx.app.diag.as_ref().is_some_and(|d| d.window);
    with_ai(ctx, false, |ai| {
        let dir = ai.skills_dir().ok_or_else(|| {
            ApiError::new("this run keeps its settings in memory: there is no skills folder")
        })?;
        if window {
            crate::diag::open_folder(&dir).map_err(ApiError::new)?;
            Ok(Outcome::say(format!(
                "opened your skills folder ({})",
                dir.display()
            )))
        } else {
            Ok(Outcome::say(format!(
                "your skills folder is {}",
                dir.display()
            )))
        }
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::api::{self, Call};
    use crate::assistant::AiSettings;
    use std::sync::Arc;

    #[test]
    fn skill_commands_write_switch_and_list_in_the_settings_folder() {
        let dir = std::env::temp_dir().join(format!(
            "openstation-skillcmds-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let mut settings = crate::settings::Settings::in_memory();
        settings.ai = AiSettings::with_store(
            Some(dir.clone()),
            Arc::new(ai_core::secrets::MemoryStore::default()),
        );
        let mut app = crate::hook::AppAutomation::new(crate::state::AppState::demo());
        let mut run = |line: &str| {
            let mut ctx = Ctx {
                app: &mut app,
                settings: Some(&mut settings),
            };
            api::run(&mut ctx, &Call::parse(line).unwrap())
        };
        let made =
            run("ai.skill.new name=our-plates description=\"How we program plates: holes first.\"")
                .unwrap();
        assert!(
            made.message.starts_with("skill our-plates written to"),
            "{}",
            made.message
        );
        let text = std::fs::read_to_string(dir.join("skills/our-plates/SKILL.md")).unwrap();
        let s = skills::parse_skill(&text, "our-plates").unwrap();
        assert_eq!(s.description, "How we program plates: holes first.");
        assert!(s.notes.is_empty(), "{:?}", s.notes);
        // Listed as yours, on.
        let list = run("ai.skill.list").unwrap();
        assert!(
            list.rows
                .iter()
                .any(|r| r.starts_with("our-plates  yours  on  How we program plates")),
            "{:?}",
            list.rows
        );
        assert!(
            list.message.starts_with("6 skills, 6 on"),
            "{}",
            list.message
        );
        // Off and on again, kept in ai.json.
        run("ai.skill.disable name=our-plates").unwrap();
        let kept = std::fs::read_to_string(dir.join("ai.json")).unwrap();
        assert!(kept.contains("\"skills_off\""), "{kept}");
        assert!(
            AiSettings::load(Some(dir.clone()))
                .skills
                .off
                .contains("our-plates")
        );
        let list = run("ai.skill.list").unwrap();
        assert!(
            list.rows
                .iter()
                .any(|r| r.starts_with("our-plates  yours  off"))
        );
        run("ai.skill.enable name=our-plates").unwrap();
        assert!(
            !AiSettings::load(Some(dir.clone()))
                .skills
                .off
                .contains("our-plates")
        );
        // Shown whole.
        let shown = run("ai.skill.show name=openstation-plate").unwrap();
        assert!(
            shown.rows.contains(&"from: built in".to_owned()),
            "{:?}",
            shown.rows
        );
        assert!(shown.rows.iter().any(|r| r.contains("plate.program")));
        // Refusals in words.
        for (line, says) in [
            ("ai.skill.new name=Bad_Name description=d", "lowercase"),
            (
                "ai.skill.new name=our-plates description=d",
                "has our-plates already",
            ),
            ("ai.skill.show name=nope", "there is no skill nope"),
            ("ai.skill.disable name=nope", "there is no skill nope"),
            ("ai.skill.reload others=maybe", "not true or false"),
        ] {
            let e = run(line).unwrap_err();
            assert!(e.message.contains(says), "{line}: {}", e.message);
        }
        // Other assistants' skills: switched on, kept.
        let r = run("ai.skill.reload others=true").unwrap();
        assert!(r.message.contains("read too"), "{}", r.message);
        assert!(AiSettings::load(Some(dir.clone())).skills.other);
        // Without a window the folder is said, not opened.
        let f = run("ai.skill.folder").unwrap();
        assert!(
            f.message.starts_with("your skills folder is"),
            "{}",
            f.message
        );
        // ai.skill.use needs the open chat.
        assert!(run("ai.skill.use name=our-plates").is_err());
        let _ = std::fs::remove_dir_all(&dir);
        // In memory: no folder to write in.
        let mut mem = crate::settings::Settings::in_memory();
        let mut ctx = Ctx {
            app: &mut crate::hook::AppAutomation::default(),
            settings: Some(&mut mem),
        };
        let e = api::run(
            &mut ctx,
            &Call::parse("ai.skill.new name=x description=d").unwrap(),
        )
        .unwrap_err();
        assert!(e.message.contains("in memory"), "{}", e.message);
    }
}
