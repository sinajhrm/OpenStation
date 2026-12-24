//! `collision.check` and `collision.matrix`: the collision check of the
//! last run (a station's or an opened backup's) or of the robot where it
//! stands, and which pairs of bodies the check looks at.
//!
//! The check is [`crate::collision`]'s; this module reads the arguments,
//! keeps the report of a run with that run ([`AppAutomation::collisions`],
//! which the window's card shows) and says what was found in the words of
//! the card. The window runs every `collision.check` (of a run or of the
//! pose, typed, from a button, the local API or an AI client) in the
//! background: [`plan_check`] on its own thread, [`CheckJob::run`] on a
//! worker with progress and Cancel, then [`finish_check`].
//!
//! A matrix change is one undo step and is saved with the station; a pair
//! set back to its default leaves no entry, so a station whose pairs are
//! all at their defaults keeps its file as before. For the full story:
//! docs/decisions.md, package M3-b4a.

use super::commands::{names, show};
use super::refs;
use super::{ApiError, Args, Call, Ctx, Outcome};
use crate::collision::{
    self, CollisionEvent, CollisionJob, CollisionOptions, CollisionReport, CollisionSettings,
    DEFAULT_TIP_CLEARANCE_MM, PairHitNamed, PoseCheck, PoseJob,
};
use crate::hook::AppAutomation;
use crate::jobs::Progress;
use kine::collide::{BodyKey, CONTACT_TOL_MM, Matrix, OffReason};
use std::collections::BTreeSet;

/// The words of `collision.check what=`.
pub(super) const WHAT: &[&str] = &["run", "pose"];

/// A distance argument (mm): 0 or more.
fn distance(a: &Args<'_>, key: &str) -> Result<Option<f64>, ApiError> {
    match a.num(key)? {
        Some(v) if !v.is_finite() || v < 0.0 => Err(ApiError::new(format!(
            "{key}={v} is not a distance: give 0 mm or more"
        ))),
        other => Ok(other),
    }
}

/// How `collision.check` checks: the station's clearance unless
/// `clearance=` says otherwise, the default tip clearance unless `tip=`
/// does, every pair unless `bodies=` names some.
fn options(app: &AppAutomation, a: &Args<'_>) -> Result<CollisionOptions, ApiError> {
    let settings = &app.state.collision;
    let bodies = a
        .text("bodies")
        .map(|list| refs::bodies(&app.state, list))
        .transpose()?;
    Ok(CollisionOptions {
        clearance_mm: distance(a, "clearance")?.unwrap_or(settings.clearance_mm),
        tip_clearance_mm: distance(a, "tip")?.unwrap_or(DEFAULT_TIP_CLEARANCE_MM),
        bodies,
    })
}

/// The call is a collision check (of the last run or of the robot's pose):
/// what the window runs in the background, wherever the call comes from
/// (the Command line, a button, the local API, an AI client), since
/// building the scene and sweeping a run can take long.
#[must_use]
pub(crate) fn runs_in_background(call: &Call) -> bool {
    call.name.eq_ignore_ascii_case("collision.check")
}

/// A collision check a call asks for, gathered from the station when the
/// call was read and ready to run on any thread.
#[derive(Debug, Clone)]
pub(crate) enum CheckJob {
    /// The last run (`what=run`).
    Run(CollisionJob),
    /// The robot where it stands (`what=pose`).
    Pose(PoseJob),
}

/// What a [`CheckJob`] found, for [`finish_check`].
#[derive(Debug, Clone)]
pub(crate) enum CheckDone {
    /// A check of the last run.
    Run(CollisionReport),
    /// A check of the robot's pose, with the clearance it used.
    Pose(PoseCheck, f64),
}

impl CheckJob {
    /// Check (on any thread): `progress` (optional) gets the phase and, for
    /// a run, the chunks done; its Cancel stops a check of a run.
    #[must_use]
    pub(crate) fn run(&self, progress: Option<&Progress>) -> CheckDone {
        match self {
            Self::Run(job) => CheckDone::Run(job.check(progress)),
            Self::Pose(job) => CheckDone::Pose(job.check(progress), job.clearance_mm()),
        }
    }

    /// It checks the last run (the window's card shows its report).
    #[must_use]
    pub(crate) fn is_run(&self) -> bool {
        matches!(self, Self::Run(_))
    }
}

/// The check `call` (`collision.check`) asks for, read and gathered from
/// the station now: the same arguments and refusals as the command.
///
/// # Errors
/// [`ApiError`] for a bad argument, a body list that names nothing the
/// check holds, no run yet (`what=run`) or no robot (nothing has started
/// then).
pub(crate) fn plan_check(app: &AppAutomation, call: &Call) -> Result<CheckJob, ApiError> {
    let spec = super::find("collision.check")
        .ok_or_else(|| ApiError::new("there is no command collision.check in this build"))?;
    super::check_args(spec, call)?;
    plan_from_args(app, &Args { call })
}

fn plan_from_args(app: &AppAutomation, a: &Args<'_>) -> Result<CheckJob, ApiError> {
    let pose = a.choice("what", WHAT)?.as_deref() == Some("pose");
    let opts = options(app, a)?;
    if pose {
        PoseJob::for_current_pose(&app.state, &opts)
            .map(CheckJob::Pose)
            .map_err(ApiError::new)
    } else {
        CollisionJob::for_last_run(app, &opts)
            .map(CheckJob::Run)
            .map_err(ApiError::new)
    }
}

/// A finished check: a check of the last run is kept as that run's report
/// (the card shows it); either says what it found.
pub(crate) fn finish_check(app: &mut AppAutomation, done: CheckDone) -> Outcome {
    let backup = app.state.cell.is_some();
    match done {
        CheckDone::Run(report) => {
            let outcome = describe_run(&report, backup);
            app.collisions = Some(report);
            outcome
        }
        CheckDone::Pose(checked, clearance_mm) => describe_pose(&checked, backup, clearance_mm),
    }
}

/// `collision.check [what=run|pose] [clearance=] [tip=] [bodies=]`.
pub(super) fn check(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let job = plan_from_args(ctx.app, a)?;
    let done = job.run(None);
    Ok(finish_check(ctx.app, done))
}

/// Whether a `simulate` call asks for the collision check after a station
/// run (`collisions=`, true unless it says false). The window reads it
/// before its own run, which it checks in the background afterwards.
///
/// # Errors
/// A `collisions=` that is not true or false.
pub(crate) fn check_after_run(call: &Call) -> Result<bool, ApiError> {
    Args { call }.flag_or("collisions", true)
}

/// The collision check that follows a station run made by the engine's
/// `simulate` (decision D24: every station run is checked), as
/// `collision.check` makes it: the station's clearance, the default tip
/// clearance, every pair; the report is kept with the run. Returns what to
/// add to `simulate`'s message. An opened backup's run is not checked by
/// itself (the user runs `collision.check`); `asked` says `collisions=` was
/// given, and then the message says so.
pub(super) fn after_station_run(app: &mut AppAutomation, wanted: bool, asked: bool) -> String {
    if app.state.cell.is_some() {
        return if wanted && asked {
            "; an opened backup's run is not checked for collisions by itself: run collision.check"
                .to_owned()
        } else {
            String::new()
        };
    }
    if !wanted {
        return String::new();
    }
    let opts = CollisionOptions::from_settings(&app.state.collision);
    match CollisionJob::for_last_run(app, &opts) {
        Ok(job) => {
            let done = finish_check(app, CheckDone::Run(job.check(None)));
            format!("; {}", done.message)
        }
        Err(e) => format!("; no collision check: {e}"),
    }
}

/// `collision.live [on=true|false]`: the window's live highlight (a per-user
/// setting); with nothing, whether it is on.
pub(super) fn live(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let settings = ctx.settings.as_deref_mut().ok_or_else(|| {
        ApiError::new(
            "collision.live switches the window's live highlight, and there is no window here: \
             check where the robot stands with collision.check what=pose",
        )
    })?;
    let said = |on: bool| {
        if on {
            "live collision highlight on: bodies in contact are tinted while you jog the robot \
             and while a run plays"
        } else {
            "live collision highlight off"
        }
    };
    if a.text("on").is_none() {
        return Ok(Outcome::say(said(settings.collision_live())));
    }
    let on = a.flag_or("on", true)?;
    let message = match settings.set_collision_live(on) {
        Ok(()) => said(on).to_owned(),
        // On for this session all the same.
        Err(e) => format!("{} (not saved: {e})", said(on)),
    };
    Ok(Outcome::say(message))
}

/// Where, as the rows write it.
fn at(point: glam::DVec3) -> String {
    show(point)
}

/// One row of a run's report, as the card writes it: when, which two
/// bodies, contact or how near, where; until when, and how sure.
fn event_row(e: &CollisionEvent) -> String {
    let mut row = if e.contact {
        format!(
            "{:.3} s  {} - {}  contact at {}",
            e.t_contact.unwrap_or(e.t),
            e.a,
            e.b,
            at(e.point)
        )
    } else {
        format!(
            "{:.3} s  {} - {}  near miss, {:.2} mm (sampled) at {}",
            e.t,
            e.a,
            e.b,
            e.min_distance,
            at(e.point)
        )
    };
    let mut notes = Vec::new();
    if let Some(x) = e.t_exit {
        notes.push(format!("until {x:.3} s"));
    }
    if e.starts_in_contact {
        notes.push("already at the run's start".to_owned());
    }
    if e.approximate {
        notes.push("approximate time".to_owned());
    }
    if !notes.is_empty() {
        row.push_str(&format!(" ({})", notes.join(", ")));
    }
    row
}

/// What stood for the robot's tool in a check, for its notes.
#[derive(Debug, Clone, Copy)]
struct ToolNote {
    /// An opened backup's robot without a tool: the stub stood for one.
    stub: bool,
    /// A station's robot without a tool: no tool body.
    none: bool,
    /// With `none`: how much of link 6 before the flange's face was left
    /// out (`None`: link 6 whole).
    flange_cut: Option<collision::FlangeCut>,
}

/// The notes every report may carry, after its rows.
fn report_notes(rows: &mut Vec<String>, tool: ToolNote, backup: bool, clearance_mm: f64) {
    if clearance_mm > 0.0 {
        rows.push(format!(
            "note: pairs closer than {clearance_mm} mm are listed as near misses"
        ));
    }
    if tool.stub {
        rows.push(
            "note: no tool is mounted: a thin 50 mm stub on the flange stood for the tool the \
             backup's moves name"
                .to_owned(),
        );
    }
    if tool.none {
        let head = "note: no tool is mounted: the robot's base and links were checked, nothing \
                    beyond the flange";
        rows.push(match tool.flange_cut {
            Some(cut) if cut.pieces_left_out > 0 => format!(
                "{head}, and link 6's last {} mm before the flange's face (the TCP) were left \
                 out as a tool's tip is ({} of its {} pieces whole)",
                cut.tip_mm, cut.pieces_left_out, cut.pieces
            ),
            Some(cut) => format!(
                "{head}, and link 6's last {} mm before the flange's face (the TCP) were left \
                 out as a tool's tip is",
                cut.tip_mm
            ),
            None => format!("{head}; link 6 was checked whole, up to the flange's face"),
        });
    }
    if backup {
        rows.push(
            "note: a backup is checked with the station's mounted tool, not the tooldata each \
             move names, and with the robot where the station places it"
                .to_owned(),
        );
    }
    rows.push(
        "note: the shapes are the drawn ones (OpenStation's approximations of the robot), and \
         hidden objects are not checked"
            .to_owned(),
    );
}

/// The sentence and rows of a run's report.
fn describe_run(r: &CollisionReport, backup: bool) -> Outcome {
    let contacts = r.contacts();
    let near = r.events.len() - contacts;
    let near_misses = |n: usize| {
        if n == 1 {
            "1 near miss".to_owned()
        } else {
            format!("{n} near misses")
        }
    };
    let found = match (contacts, near) {
        (0, 0) => "no collision".to_owned(),
        (c, 0) => names(c, "collision"),
        (0, n) => format!("no collision, {}", near_misses(n)),
        (c, n) => format!("{} and {}", names(c, "collision"), near_misses(n)),
    };
    let mut message = format!("{found} in {} positions ({:.2} s)", r.samples, r.elapsed_s);
    if r.stopped {
        message.push_str("; cancelled: the run was checked up to where it stopped");
    }
    let mut rows: Vec<String> = r.events.iter().map(event_row).collect();
    if r.truncated {
        rows.push(format!(
            "note: there were more: the first {} are listed",
            r.events.len()
        ));
    }
    if r.ca_fallbacks > 0 {
        rows.push(format!(
            "note: {} stretches were sampled rather than proven: their times are approximate, \
             and a very short touch there may be missed",
            r.ca_fallbacks
        ));
    }
    if r.invalid_intervals > 0 {
        rows.push(format!(
            "note: {} intervals of the run could not be checked (a position that is not a number)",
            r.invalid_intervals
        ));
    }
    let tool = ToolNote {
        stub: r.tool_stub,
        none: r.no_tool_body,
        flange_cut: r.flange_cut,
    };
    report_notes(&mut rows, tool, backup, r.clearance_mm);
    Outcome {
        message,
        rows,
        reloaded: false,
    }
}

/// One row of a pose check.
fn hit_row(h: &PairHitNamed) -> String {
    if h.distance <= CONTACT_TOL_MM {
        format!("{} - {}  contact at {}", h.a, h.b, at(h.point))
    } else {
        format!(
            "{} - {}  {:.2} mm apart at {}",
            h.a,
            h.b,
            h.distance,
            at(h.point)
        )
    }
}

/// What `collision.check what=pose` found: the robot where it stood.
fn describe_pose(checked: &PoseCheck, backup: bool, clearance_mm: f64) -> Outcome {
    let contacts = checked
        .hits
        .iter()
        .filter(|h| h.distance <= CONTACT_TOL_MM)
        .count();
    let near = checked.hits.len() - contacts;
    let deg: Vec<String> = checked
        .joints
        .iter()
        .map(|j| format!("{:.2}", j.to_degrees()))
        .collect();
    let message = match (contacts, near) {
        (0, 0) => "no pair in contact at the robot's pose".to_owned(),
        (c, 0) => format!("{} in contact at the robot's pose", names(c, "pair")),
        (c, n) => format!(
            "{} in contact and {} closer than {} mm at the robot's pose",
            names(c, "pair"),
            n,
            clearance_mm
        ),
    };
    let mut rows: Vec<String> = checked.hits.iter().map(hit_row).collect();
    rows.push(format!("axes: {} deg", deg.join(", ")));
    let tool = ToolNote {
        stub: checked.tool_stub,
        none: checked.no_tool_body,
        flange_cut: checked.flange_cut,
    };
    report_notes(&mut rows, tool, backup, clearance_mm);
    Outcome {
        message,
        rows,
        reloaded: false,
    }
}

/// Why a pair is off, in words.
fn reason_words(why: OffReason) -> &'static str {
    match why {
        OffReason::Adjacent => "next to each other on the arm",
        OffReason::TouchAtHome => "they touch at the all-zero pose (approximate shapes)",
        OffReason::User => "you turned it off",
    }
}

/// The pairs that are off now, and the pairs turned on against their
/// default, as rows.
fn listing(app: &AppAutomation, default: &Matrix) -> Outcome {
    let state = &app.state;
    let settings = &state.collision;
    let name = |k: BodyKey| collision::body_name(state, k).0;
    let mut current = default.clone();
    // A pair of the tool kept from when one was mounted names no body on a
    // station whose robot has none now: it is not listed (it comes back
    // with a tool).
    let no_tool = collision::tool_body(state) == Some(collision::ToolBody::Absent);
    for &(x, y, on) in &settings.overrides {
        if !(no_tool && (x == BodyKey::Tool || y == BodyKey::Tool)) {
            current.set(x, y, on);
        }
    }
    let mut rows = Vec::new();
    let (mut by_default, mut by_user) = (0, 0);
    for (x, y, why) in current.off_pairs() {
        if why == OffReason::User {
            by_user += 1;
        } else {
            by_default += 1;
        }
        rows.push(format!(
            "{} - {}: off ({})",
            name(x),
            name(y),
            reason_words(why)
        ));
    }
    let mut turned_on = 0;
    for (x, y, why) in default.off_pairs() {
        if current.enabled(x, y) {
            turned_on += 1;
            rows.push(format!(
                "{} - {}: on (you turned it on; off by default: {})",
                name(x),
                name(y),
                reason_words(why)
            ));
        }
    }
    rows.push(format!(
        "clearance: {} mm{}",
        settings.clearance_mm,
        if settings.clearance_mm > 0.0 {
            " (closer pairs are near misses)"
        } else {
            " (contacts only)"
        }
    ));
    let mut message = format!(
        "{} off ({by_default} by default, {by_user} by you)",
        names(by_default + by_user, "pair")
    );
    if turned_on > 0 {
        message.push_str(&format!(", {turned_on} turned on against the default"));
    }
    message.push_str("; every other pair is checked");
    Outcome {
        message,
        rows,
        reloaded: false,
    }
}

/// The pairs `a` x `b` name (`b` none: every pair within `a`), each once,
/// ordered; and how many were left out because they are never checked.
fn pairs(a: &[BodyKey], b: Option<&[BodyKey]>) -> (Vec<(BodyKey, BodyKey)>, usize) {
    let mut set = BTreeSet::new();
    let mut skipped = BTreeSet::new();
    let mut take = |x: BodyKey, y: BodyKey| {
        let key = (x.min(y), x.max(y));
        if collision::never_checked(x, y) {
            skipped.insert(key);
        } else {
            set.insert(key);
        }
    };
    match b {
        Some(b) => {
            for &x in a {
                for &y in b {
                    take(x, y);
                }
            }
        }
        None => {
            for (i, &x) in a.iter().enumerate() {
                for &y in &a[i + 1..] {
                    take(x, y);
                }
            }
        }
    }
    (set.into_iter().collect(), skipped.len())
}

/// Set one pair in the user's overrides: any earlier entry of the pair
/// goes, and a new one is kept only when it differs from the default.
fn set_pair(settings: &mut CollisionSettings, default: &Matrix, x: BodyKey, y: BodyKey, on: bool) {
    let key = (x.min(y), x.max(y));
    settings
        .overrides
        .retain(|&(p, q, _)| (p.min(q), p.max(q)) != key);
    if default.enabled(x, y) != on {
        settings.overrides.push((key.0, key.1, on));
    }
}

/// `collision.matrix [a= [b=] on=] [reset=true] [clearance=]`: with
/// nothing, the pairs that are off; else one undo step.
pub(super) fn matrix(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let a_list = a.text("a");
    let b_list = a.text("b");
    let on = match a.text("on") {
        Some(_) => Some(a.flag_or("on", true)?),
        None => None,
    };
    let reset = a.flag_or("reset", false)?;
    let clearance = distance(a, "clearance")?;
    if b_list.is_some() && a_list.is_none() {
        return Err(ApiError::new(
            "b=… needs a=…: the pairs set are each body of a= with each body of b=",
        ));
    }
    if a_list.is_some() && on.is_none() {
        return Err(ApiError::new(
            "say on=true or on=false: whether the pairs between those bodies are checked",
        ));
    }
    if on.is_some() && a_list.is_none() {
        return Err(ApiError::new(
            "on=… needs a=…: the bodies whose pairs to turn on or off",
        ));
    }
    if reset && a_list.is_some() {
        return Err(ApiError::new(
            "reset=true puts every pair back to its default: it takes no a=… (set pairs in \
             another call)",
        ));
    }
    let default = collision::default_matrix(&ctx.app.state).map_err(ApiError::new)?;
    if a_list.is_none() && !reset && clearance.is_none() {
        return Ok(listing(ctx.app, &default));
    }
    let state = &ctx.app.state;
    let mut settings = state.collision.clone();
    let mut said = Vec::new();
    let mut rows = Vec::new();
    if reset {
        settings.overrides.clear();
        said.push("every pair back to its default".to_owned());
    }
    if let (Some(a_list), Some(on)) = (a_list, on) {
        let xs = refs::bodies(state, a_list)?;
        let ys = b_list.map(|l| refs::bodies(state, l)).transpose()?;
        let (set, skipped) = pairs(&xs, ys.as_deref());
        if set.is_empty() {
            return Err(ApiError::new(if skipped > 0 {
                "those pairs are never checked (a body with itself, two parts, or the robot's \
                 base and a part): nothing to turn on or off"
                    .to_owned()
            } else {
                format!(
                    "a={a_list} names one body: name the other side with b=…, or several bodies \
                     in a="
                )
            }));
        }
        let word = if on { "on" } else { "off" };
        for &(x, y) in &set {
            set_pair(&mut settings, &default, x, y, on);
            rows.push(format!(
                "{} - {}: {word}",
                collision::body_name(state, x).0,
                collision::body_name(state, y).0
            ));
        }
        let mut part = format!("{} turned {word}", names(set.len(), "pair"));
        if skipped > 0 {
            part.push_str(&format!(" ({skipped} left out: never checked)"));
        }
        said.push(part);
    }
    if let Some(c) = clearance {
        settings.clearance_mm = c;
        said.push(format!("clearance {c} mm"));
    }
    let label = format!("Collisions: {}", said.join(", "));
    let message = if ctx.app.state.set_collision_settings(settings, label) {
        said.join("; ")
    } else {
        format!("nothing changed: {}", said.join("; "))
    };
    Ok(Outcome {
        message,
        rows,
        reloaded: false,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn pairs_are_ordered_once_and_never_checked_ones_left_out() {
        let (l0, l3, t) = (BodyKey::Link(0), BodyKey::Link(3), BodyKey::Tool);
        let (p, q) = (BodyKey::Object(7), BodyKey::Object(9));
        // Within a: every pair once; two parts and the base with a part
        // are never checked.
        let (set, skipped) = pairs(&[t, p, l3, q, l0], None);
        assert_eq!(
            set,
            [(l0, l3), (l0, t), (l3, t), (l3, p), (l3, q), (t, p), (t, q)]
        );
        assert_eq!(skipped, 3, "p-q, l0-p, l0-q");
        // a x b, with a body on both sides (left out) and a pair twice.
        let (set, skipped) = pairs(&[t, p], Some(&[p, t, p]));
        assert_eq!(set, [(t, p)]);
        assert_eq!(skipped, 2, "t-t, p-p");
    }

    #[test]
    fn a_pair_set_back_to_its_default_leaves_no_entry() {
        let mut default = Matrix::new();
        default.set(BodyKey::Link(5), BodyKey::Link(6), false);
        let mut s = CollisionSettings::default();
        let wall = BodyKey::Object(4);
        set_pair(&mut s, &default, wall, BodyKey::Tool, false);
        assert_eq!(s.overrides, [(BodyKey::Tool, wall, false)]);
        set_pair(&mut s, &default, BodyKey::Tool, wall, true);
        assert!(s.overrides.is_empty());
        // A neighbour pair turned on is kept; off again, it goes.
        set_pair(&mut s, &default, BodyKey::Link(6), BodyKey::Link(5), true);
        assert_eq!(s.overrides, [(BodyKey::Link(5), BodyKey::Link(6), true)]);
        set_pair(&mut s, &default, BodyKey::Link(5), BodyKey::Link(6), false);
        assert!(s.overrides.is_empty());
    }

    #[test]
    fn every_collision_check_goes_to_the_background() {
        for (line, background) in [
            ("collision.check", true),
            ("collision.check what=run bodies=tool", true),
            ("collision.check what=RUN", true),
            ("collision.check what=pose", true),
            ("Collision.Check what=pose clearance=5", true),
            ("collision.matrix", false),
            ("simulate", false),
        ] {
            let call = Call::parse(line).unwrap();
            assert_eq!(runs_in_background(&call), background, "{line}");
        }
    }
}
