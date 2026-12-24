//! The simulated I/O commands (`io.*`): the signal list, scripted inputs,
//! the automatic answer, and the last run's I/O trace, the same for a
//! station and an opened backup ([`crate::io`]).
//!
//! - `io.signals [problems=true]` lists every signal with its type, start
//!   value, where it comes from, what uses it and what is wrong;
//! - `io.signal.add|edit|delete` change the list (a backup's EIO.cfg rows
//!   keep their type; only their start value can be set);
//! - `io.at` and `io.react` add scripted inputs, `io.rules` lists them,
//!   `io.rule.delete` removes them;
//! - `io.answer` sets the automatic answer to waits;
//! - `io.trace` and `io.value` read the last run.
//!
//! Every change is one undo step, on every listed signal at once, and is
//! saved with the station. The next run uses it.

use super::{ApiError, Args, Ctx, Outcome};
use crate::io::{self, IoModel, RowSource, SignalRow};
use virtual_controller::io::{IoRule, IoSetup, Occurrence, SignalDef, Trigger};

/// What the commands call the open thing in messages.
fn place(ctx: &Ctx<'_>) -> &'static str {
    if ctx.app.state.cell.is_some() {
        "the backup"
    } else {
        "the station"
    }
}

/// The undo step's label: the command as typed.
fn label(a: &Args<'_>) -> String {
    a.call().masked()
}

/// The signal list of the station or the opened backup.
fn rows(ctx: &Ctx<'_>) -> Vec<SignalRow> {
    ctx.app.state.io.rows(ctx.app.state.cell.as_ref())
}

/// Up to four listed names that look like `typed`.
fn close_names(rows: &[SignalRow], typed: &str) -> Vec<String> {
    let t = typed.replace('*', "").to_ascii_lowercase();
    if t.is_empty() {
        return Vec::new();
    }
    let head: String = t.chars().take(3).collect();
    rows.iter()
        .map(|r| r.name.clone())
        .filter(|n| {
            let n = n.to_ascii_lowercase();
            n.contains(&t) || t.contains(&n) || n.starts_with(&head)
        })
        .take(4)
        .collect()
}

/// "the station has no signal doX (close: doA, doB); io.signals lists
/// them, io.signal.add adds one".
fn no_signal(where_: &str, rows: &[SignalRow], typed: &str) -> ApiError {
    let close = close_names(rows, typed);
    let close = if close.is_empty() {
        String::new()
    } else {
        format!(" (close: {})", close.join(", "))
    };
    ApiError::unknown_name(
        typed,
        format!(
            "{where_} has no signal {typed}{close}: io.signals lists them, io.signal.add adds one"
        ),
    )
}

/// The rows a `Kind::Signals` list names: names, `*` wildcards, `@all`,
/// comma-separated; each row once, in list order.
fn resolve(rows: &[SignalRow], list: &str, where_: &str) -> Result<Vec<usize>, ApiError> {
    let mut out: Vec<usize> = Vec::new();
    for e in list.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let found: Vec<usize> = if e.eq_ignore_ascii_case("@all") {
            (0..rows.len()).collect()
        } else {
            rows.iter()
                .enumerate()
                .filter(|(_, r)| super::glob(e, &r.name))
                .map(|(i, _)| i)
                .collect()
        };
        if found.is_empty() {
            return Err(no_signal(where_, rows, e));
        }
        for i in found {
            if !out.contains(&i) {
                out.push(i);
            }
        }
    }
    if out.is_empty() {
        return Err(ApiError::new("give at least one signal name"));
    }
    Ok(out)
}

/// One signal named for a rule: the listed spelling when it is listed,
/// else the name as typed (a backup, or a station without a list, takes
/// any name).
fn one_signal(rows: &[SignalRow], typed: &str, key: &str) -> Result<String, ApiError> {
    let typed = typed.trim();
    if typed.contains([',', '*']) {
        return Err(ApiError::new(format!(
            "{key}= names one signal, not a list or a pattern ({typed})"
        )));
    }
    Ok(rows
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(typed))
        .map_or_else(|| typed.to_owned(), |r| r.name.clone()))
}

/// `bits=`: a group's width, 1 to 32, when given.
fn bits(a: &Args<'_>) -> Result<Option<u8>, ApiError> {
    let Some(v) = a.text("bits") else {
        return Ok(None);
    };
    crate::calc::eval_int(v)
        .and_then(|n| u8::try_from(n).ok())
        .filter(|n| (1..=32).contains(n))
        .map(Some)
        .ok_or_else(|| ApiError::new(format!("bits={v} is not a width of 1 to 32 bits")))
}

/// A whole number of 1 or more for `key`, when given.
fn count(a: &Args<'_>, key: &str) -> Result<Option<u32>, ApiError> {
    let Some(v) = a.text(key) else {
        return Ok(None);
    };
    crate::calc::eval_int(v)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n >= 1)
        .map(Some)
        .ok_or_else(|| {
            ApiError::new(format!(
                "{key}={v} is not an occurrence: count from 1 (1 is the first time)"
            ))
        })
}

/// Whether the virtual controller would take `def` (its limits and start
/// value), with its own sentence when not.
fn check_def(def: &SignalDef) -> Result<(), ApiError> {
    IoSetup {
        signals: vec![def.clone()],
        ..IoSetup::default()
    }
    .validate()
    .map_err(ApiError::new)
}

/// Whether the virtual controller would take `rule` with the signals of
/// `model`, as the next run builds them.
fn check_rule(ctx: &Ctx<'_>, model: &IoModel, rule: &IoRule) -> Result<(), ApiError> {
    let setup = model.setup_for_run(ctx.app.state.cell.as_ref());
    IoSetup {
        rules: vec![rule.clone()],
        auto_answer_s: None,
        ..setup
    }
    .validate()
    .map_err(ApiError::new)
}

/// Make `model` the I/O model as one undo step; says so when nothing
/// changed.
fn store(ctx: &mut Ctx<'_>, model: IoModel, a: &Args<'_>) -> bool {
    ctx.app.state.set_io(model, label(a))
}

/// "doA, doB and 3 more".
fn listed(names: &[String]) -> String {
    if names.len() <= 6 {
        names.join(", ")
    } else {
        format!(
            "{} and {} more",
            names.get(..5).unwrap_or_default().join(", "),
            names.len() - 5
        )
    }
}

/// `io.signals`.
pub(super) fn signals(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let only_problems = a.flag_or("problems", false)?;
    let all = io::lines(&ctx.app.state);
    let with_problems = all.iter().filter(|l| !l.problems.is_empty()).count();
    let shown: Vec<String> = all
        .iter()
        .filter(|l| !only_problems || !l.problems.is_empty())
        .map(io::line_text)
        .collect();
    let listed_rows = all.iter().filter(|l| l.row.is_some()).count();
    let message = if only_problems {
        if with_problems == 0 {
            format!("no signal of {} has a problem", place(ctx))
        } else {
            format!(
                "{} of {} with a problem",
                super::commands::names(with_problems, "signal"),
                place(ctx)
            )
        }
    } else {
        format!(
            "{} listed in {}, {} with a problem",
            super::commands::names(listed_rows, "signal"),
            place(ctx),
            with_problems
        )
    };
    Ok(Outcome {
        message,
        rows: shown,
        reloaded: false,
    })
}

/// `io.signal.add`.
pub(super) fn signal_add(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let kind = a
        .choice("type", &io::KIND_WORDS)?
        .and_then(|w| io::kind_of_word(&w))
        .ok_or_else(|| {
            ApiError::new(format!(
                "io.signal.add needs type= ({})",
                io::KIND_WORDS.join(", ")
            ))
        })?;
    let initial = a.num_or("initial", 0.0)?;
    let (min, max, bits) = (a.num("min")?, a.num("max")?, bits(a)?);
    let existing = rows(ctx);
    let mut model = ctx.app.state.io.clone();
    let mut added = Vec::new();
    for name in a
        .need("names")?
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        crate::program::check_ident(name).map_err(|_| {
            ApiError::new(format!(
                "{name} is not a RAPID name: a letter, then letters, digits or _, at most 32"
            ))
        })?;
        if let Some(r) = existing.iter().find(|r| r.name.eq_ignore_ascii_case(name)) {
            return Err(ApiError::new(format!(
                "{} is already in the list ({}): io.signal.edit changes it",
                r.name,
                r.source.word()
            )));
        }
        if model
            .signals
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(name))
        {
            return Err(ApiError::new(format!("{name} is named twice")));
        }
        let def = SignalDef {
            name: name.to_owned(),
            kind,
            initial,
            min,
            max,
            bits,
        };
        check_def(&def)?;
        model.signals.push(def);
        added.push(name.to_owned());
    }
    if added.is_empty() {
        return Err(ApiError::new("io.signal.add needs names=…"));
    }
    store(ctx, model, a);
    Ok(Outcome::say(format!(
        "added {} ({}) to {}: {}",
        super::commands::names(added.len(), "signal"),
        kind.describe(),
        place(ctx),
        listed(&added)
    )))
}

/// `io.signal.edit`.
pub(super) fn signal_edit(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let kind = a
        .choice("type", &io::KIND_WORDS)?
        .and_then(|w| io::kind_of_word(&w));
    let initial = a.num("initial")?;
    let (min, max, width) = (a.num("min")?, a.num("max")?, bits(a)?);
    if kind.is_none() && initial.is_none() && min.is_none() && max.is_none() && width.is_none() {
        return Err(ApiError::new(
            "io.signal.edit needs type=, initial=, min=, max= or bits=",
        ));
    }
    let list = rows(ctx);
    let picked = resolve(&list, a.need("names")?, place(ctx))?;
    let mut model = ctx.app.state.io.clone();
    let mut names = Vec::new();
    for i in picked {
        let Some(row) = list.get(i) else { continue };
        match row.source {
            RowSource::Eio => {
                if kind.is_some() || min.is_some() || max.is_some() || width.is_some() {
                    return Err(ApiError::new(format!(
                        "{} comes from the backup's EIO.cfg: its type and limits are the \
                         backup's; only initial= can be set here",
                        row.name
                    )));
                }
                if let (Some(v), Some(k)) = (initial, row.kind) {
                    check_def(&SignalDef {
                        initial: v,
                        ..SignalDef::new(row.name.clone(), k)
                    })?;
                }
                if let Some(v) = initial {
                    model
                        .initial_overrides
                        .retain(|n, _| !n.eq_ignore_ascii_case(&row.name));
                    model.initial_overrides.insert(row.name.clone(), v);
                }
            }
            RowSource::Station => {
                let Some(def) = model
                    .signals
                    .iter_mut()
                    .find(|s| s.name.eq_ignore_ascii_case(&row.name))
                else {
                    continue;
                };
                if let Some(k) = kind {
                    def.kind = k;
                    // Limits the new kind has no use for go, unless given.
                    if !k.is_analog() {
                        def.min = None;
                        def.max = None;
                    }
                    if !k.is_group() {
                        def.bits = None;
                    }
                }
                if let Some(v) = initial {
                    def.initial = v;
                }
                if min.is_some() {
                    def.min = min;
                }
                if max.is_some() {
                    def.max = max;
                }
                if width.is_some() {
                    def.bits = width;
                }
                check_def(def)?;
            }
        }
        names.push(row.name.clone());
    }
    let changed = store(ctx, model, a);
    Ok(Outcome::say(if changed {
        format!(
            "changed {}: {}",
            super::commands::names(names.len(), "signal"),
            listed(&names)
        )
    } else {
        format!("{} already as asked", listed(&names))
    }))
}

/// The numbers of the scripted inputs that watch or set one of `names`.
fn rules_using(model: &IoModel, names: &[String]) -> Vec<u32> {
    let named = |n: &str| names.iter().any(|m| m.eq_ignore_ascii_case(n));
    model
        .rules
        .iter()
        .filter(|r| {
            named(&r.signal) || matches!(&r.trigger, Trigger::When { signal, .. } if named(signal))
        })
        .map(|r| r.id)
        .collect()
}

/// `io.signal.delete`.
pub(super) fn signal_delete(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let with_rules = a.flag_or("rules", false)?;
    let list = rows(ctx);
    let picked = resolve(&list, a.need("names")?, place(ctx))?;
    let mut names = Vec::new();
    for i in picked {
        let Some(row) = list.get(i) else { continue };
        if row.source == RowSource::Eio {
            return Err(ApiError::new(format!(
                "{} comes from the backup's EIO.cfg and stays in the list (OpenStation does not \
                 change EIO.cfg)",
                row.name
            )));
        }
        names.push(row.name.clone());
    }
    let mut model = ctx.app.state.io.clone();
    let using = rules_using(&model, &names);
    if !using.is_empty() && !with_rules {
        let ids: Vec<String> = using.iter().map(u32::to_string).collect();
        return Err(ApiError::new(format!(
            "scripted input{} {} use{} {}: give rules=true to delete {} too",
            if ids.len() == 1 { "" } else { "s" },
            ids.join(", "),
            if ids.len() == 1 { "s" } else { "" },
            listed(&names),
            if ids.len() == 1 { "it" } else { "them" }
        )));
    }
    model
        .signals
        .retain(|s| !names.iter().any(|n| n.eq_ignore_ascii_case(&s.name)));
    model.rules.retain(|r| !using.contains(&r.id));
    store(ctx, model, a);
    let mut message = format!(
        "deleted {}: {}",
        super::commands::names(names.len(), "signal"),
        listed(&names)
    );
    if !using.is_empty() {
        message.push_str(&format!(
            ", and {}",
            super::commands::names(using.len(), "scripted input")
        ));
    }
    Ok(Outcome::say(message))
}

/// Add `rule` (its number given here) as one undo step.
fn add_rule(ctx: &mut Ctx<'_>, a: &Args<'_>, trigger: Trigger) -> Result<Outcome, ApiError> {
    let list = rows(ctx);
    let signal = one_signal(&list, a.need("signal")?, "signal")?;
    let value = a
        .num("value")?
        .ok_or_else(|| ApiError::new(format!("{} needs value=…", a.call().name)))?;
    let mut model = ctx.app.state.io.clone();
    let id = model.fresh_rule_id();
    if model.rules.iter().any(|r| r.id == id) {
        return Err(ApiError::new(format!(
            "scripted input numbers end at {id}, and it is in use: io.rule.delete ids={id} \
             frees it"
        )));
    }
    let rule = IoRule {
        id,
        trigger,
        signal,
        value,
    };
    check_rule(ctx, &model, &rule)?;
    let text = io::rule_text(&rule);
    model.rules.push(rule);
    model.next_rule = id.saturating_add(1);
    store(ctx, model, a);
    Ok(Outcome::say(format!("scripted input {id}: {text}")))
}

/// `io.at`.
pub(super) fn at(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let t = a
        .num("t")?
        .ok_or_else(|| ApiError::new("io.at needs t=… (seconds from the run's start)"))?;
    add_rule(ctx, a, Trigger::At { t })
}

/// `io.react`.
pub(super) fn react(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let list = rows(ctx);
    let watched = one_signal(&list, a.need("when")?, "when")?;
    let becomes = a
        .num("becomes")?
        .ok_or_else(|| ApiError::new("io.react needs becomes=… (the value it watches for)"))?;
    let after_s = a.num_or("after", 0.0)?;
    let occurrence = match (count(a, "nth")?, count(a, "from")?) {
        (None, None) => Occurrence::Every,
        (Some(n), None) => Occurrence::Nth(n),
        (None, Some(n)) => Occurrence::FromNth(n),
        (Some(_), Some(_)) => {
            return Err(ApiError::new(
                "give nth= or from= (or neither: every time), not both",
            ));
        }
    };
    add_rule(
        ctx,
        a,
        Trigger::When {
            signal: watched,
            becomes,
            after_s,
            occurrence,
        },
    )
}

/// `io.rules`.
pub(super) fn rules(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let model = &ctx.app.state.io;
    let rows: Vec<String> = model
        .rules
        .iter()
        .map(|r| format!("{}  {}", r.id, io::rule_text(r)))
        .collect();
    Ok(Outcome {
        message: if rows.is_empty() {
            format!(
                "{} has no scripted inputs (io.at and io.react add them)",
                place(ctx)
            )
        } else {
            format!(
                "{} of {}",
                super::commands::names(rows.len(), "scripted input"),
                place(ctx)
            )
        },
        rows,
        reloaded: false,
    })
}

/// `io.rule.delete`.
pub(super) fn rule_delete(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let mut model = ctx.app.state.io.clone();
    let known: Vec<String> = model.rules.iter().map(|r| r.id.to_string()).collect();
    let mut ids = Vec::new();
    for e in a
        .need("ids")?
        .split(',')
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        let id = crate::calc::eval_int(e)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| ApiError::new(format!("{e} is not a scripted input's number")))?;
        if !model.rules.iter().any(|r| r.id == id) {
            return Err(ApiError::new(if known.is_empty() {
                format!("there is no scripted input {id}: {} has none", place(ctx))
            } else {
                format!(
                    "there is no scripted input {id} (io.rules lists them: {})",
                    known.join(", ")
                )
            }));
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    model.rules.retain(|r| !ids.contains(&r.id));
    store(ctx, model, a);
    let shown: Vec<String> = ids.iter().map(u32::to_string).collect();
    Ok(Outcome::say(format!(
        "deleted {}: {}",
        super::commands::names(ids.len(), "scripted input"),
        shown.join(", ")
    )))
}

/// `io.answer`.
pub(super) fn answer(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let off = a.flag_or("off", false)?;
    let s = a.num("s")?;
    let response = match (s, off) {
        (Some(_), true) => {
            return Err(ApiError::new(
                "io.answer takes s= (seconds) or off=true, not both",
            ));
        }
        (None, false) => {
            return Err(ApiError::new(
                "io.answer needs s= (seconds after which a wait on a signal no scripted input \
                 sets is answered) or off=true",
            ));
        }
        (Some(s), false) => {
            if !(s.is_finite() && s >= 0.0) {
                return Err(ApiError::new(format!(
                    "s={s} is not a time: give 0 s or more"
                )));
            }
            Some(s)
        }
        (None, true) => None,
    };
    let changed = if ctx.app.state.cell.is_some() {
        let label = label(a);
        ctx.app.state.set_cell_response(response, label)
    } else {
        let mut model = ctx.app.state.io.clone();
        model.answer_s = response;
        store(ctx, model, a)
    };
    let what = match response {
        Some(s) => format!(
            "a wait on a signal no scripted input sets is answered after {s:.3} s (a simulated \
             input)"
        ),
        None => "waits are not answered: a wait nothing ends stops the run".to_owned(),
    };
    Ok(Outcome::say(if changed {
        format!("{} from the next run: {what}", place(ctx))
    } else {
        format!("already so: {what}")
    }))
}

/// The last run, or the sentence that says to run first.
fn last_run<'a>(ctx: &'a Ctx<'_>) -> Result<&'a virtual_controller::exec::RunReport, ApiError> {
    ctx.app
        .last_sim
        .as_ref()
        .map(|s| &s.report)
        .ok_or_else(|| ApiError::new("no simulation has run yet: run simulate first"))
}

/// `io.trace`.
pub(super) fn trace(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let report = last_run(ctx)?;
    let rows = io::trace_lines(report);
    let message = if rows.is_empty() {
        format!(
            "the last run ({:.3} s) changed no signal and ran no trap routine",
            report.cycle_time_s
        )
    } else {
        let mut parts = vec![
            super::commands::names(report.io_trace.len(), "signal change"),
            super::commands::names(report.traps.len(), "trap routine run"),
        ];
        // The interrupts that did not run their trap routine when they
        // came, when there were any.
        let held = io::interrupt_counts(report);
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        if held.queued > 0 {
            parts.push(format!(
                "{} interrupt{} queued",
                held.queued,
                plural(held.queued)
            ));
        }
        if held.ignored > 0 {
            parts.push(format!(
                "{} interrupt{} ignored while asleep",
                held.ignored,
                plural(held.ignored)
            ));
        }
        let last = parts.pop().unwrap_or_default();
        format!(
            "{} and {last} in the last run ({:.3} s)",
            parts.join(", "),
            report.cycle_time_s
        )
    };
    Ok(Outcome {
        message,
        rows,
        reloaded: false,
    })
}

/// `io.value`.
pub(super) fn value(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let list = rows(ctx);
    let name = one_signal(&list, a.need("signal")?, "signal")?;
    let report = last_run(ctx)?;
    let t = a.num_or("t", report.cycle_time_s)?;
    if t.is_nan() {
        return Err(ApiError::new("t= is not a time"));
    }
    let initial = list
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(&name))
        .map(|r| r.initial);
    let driven = report
        .io_trace
        .iter()
        .any(|e| e.name.eq_ignore_ascii_case(&name));
    if initial.is_none() && !driven {
        return Err(no_signal(place(ctx), &list, &name));
    }
    let (v, by) = io::value_at(report, &name, t, initial.unwrap_or(0.0));
    let how = match by {
        Some(e) => format!("set at {:.3} s ({})", e.t, io::source_word(e.source)),
        None => "its start value: nothing changed it before".to_owned(),
    };
    Ok(Outcome::say(format!(
        "{name} was {} at {t:.3} s ({how})",
        io::fmt_value(v)
    )))
}

/// The kind of signal a change sets, for the facade (`SetSignal`): the
/// value a digital signal takes from a bool.
pub(crate) fn facade_value(v: automation_api::SignalValue) -> f64 {
    match v {
        automation_api::SignalValue::Digital(b) => f64::from(u8::from(b)),
        automation_api::SignalValue::Analog(x) => x,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use virtual_controller::io::SignalKind;

    fn row(name: &str) -> SignalRow {
        SignalRow {
            name: name.to_owned(),
            kind: Some(SignalKind::Do),
            type_label: "DO".to_owned(),
            initial: 0.0,
            min: None,
            max: None,
            bits: None,
            source: RowSource::Station,
            overridden: false,
        }
    }

    #[test]
    fn signal_lists_take_names_patterns_and_all() {
        let rows = [row("doTorch"), row("doLamp"), row("diArcOk")];
        assert_eq!(resolve(&rows, "do*", "the station").unwrap(), [0, 1]);
        assert_eq!(resolve(&rows, "DIARCOK,doTorch", "x").unwrap(), [2, 0]);
        assert_eq!(resolve(&rows, "@all,doLamp", "x").unwrap(), [0, 1, 2]);
        let err = resolve(&rows, "doTorhc", "the station").unwrap_err();
        assert_eq!(err.unknown.as_deref(), Some("doTorhc"));
        assert!(err.message.contains("close: doTorch"), "{}", err.message);
        assert!(resolve(&rows, " , ", "x").is_err());
        assert!(one_signal(&rows, "do*", "signal").is_err());
        assert_eq!(one_signal(&rows, "DOLAMP", "signal").unwrap(), "doLamp");
        assert_eq!(one_signal(&rows, "diNew", "signal").unwrap(), "diNew");
    }
}
