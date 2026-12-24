//! The viewport playback of the last run (`playback.seek|play|pause|rewind`):
//! where the 3D view shows the robot along the run, the same for a
//! station's run and for an opened backup's.
//!
//! - `playback.seek` shows one moment (`t=` seconds or `at=` a fraction of
//!   the run) and pauses;
//! - `playback.play` lets the window's frame clock advance it (window
//!   only: without a window nothing advances, so it is refused and names
//!   `playback.seek`);
//! - `playback.pause` stops it where it is;
//! - `playback.rewind` stops it at the run's start.
//!
//! They are a view of the last run: they move the shown robot as the Run
//! panels' slider does, and are not undo steps. All four end in
//! [`AppAutomation::seek`] or the [`Playback`] it keeps, which the window's
//! Play button, slider and shortcuts use too.
//!
//! [`AppAutomation::seek`]: crate::hook::AppAutomation::seek
//! [`Playback`]: crate::hook::Playback

use super::{ApiError, Args, Ctx, Outcome};
use crate::hook::AppAutomation;

/// The answer to `playback.play` without a window.
pub(crate) const PLAY_NEEDS_WINDOW: &str = "playback runs in the OpenStation window; use \
     playback.seek here (t= seconds or at= a fraction of the run) to show one moment";

/// Where playback is, in words: "12.30 s of 24.60 s, paused".
fn position(app: &AppAutomation, cycle: f64) -> String {
    let p = app.playback;
    let how = if p.playing {
        format!("playing at {}x", p.rate)
    } else {
        "paused".to_owned()
    };
    format!("{:.2} s of {cycle:.2} s, {how}", p.t)
}

/// The robot's joints, degrees, as one row.
fn joints_row(joints: &[f64; 6]) -> String {
    let deg: Vec<String> = joints
        .iter()
        .map(|j| format!("{:.3}", j.to_degrees()))
        .collect();
    format!("joints (deg): {}", deg.join(", "))
}

/// The outcome of a command that showed a moment of the run.
fn shown(app: &AppAutomation, cycle: f64, joints: &[f64; 6]) -> Outcome {
    Outcome {
        message: format!("showing the last run at {}", position(app, cycle)),
        rows: vec![joints_row(joints)],
        reloaded: false,
    }
}

/// `playback.seek`.
pub(super) fn seek(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let cycle = ctx.app.playback_cycle_s()?;
    let t = match (a.num("t")?, a.num("at")?) {
        (Some(t), None) => t,
        (None, Some(at)) => {
            if !(0.0..=1.0).contains(&at) {
                return Err(ApiError::new(format!(
                    "at={at} is not a fraction of the run: give 0 (its start) to 1 (its end), \
                     or t= in seconds"
                )));
            }
            at * cycle
        }
        (Some(_), Some(_)) => {
            return Err(ApiError::new(
                "playback.seek takes t= (seconds) or at= (a fraction of the run), not both",
            ));
        }
        (None, None) => {
            return Err(ApiError::new(
                "playback.seek needs t= (seconds from the run's start) or at= (0 to 1 of the run)",
            ));
        }
    };
    ctx.app.playback.playing = false;
    let joints = ctx.app.seek(t)?;
    Ok(shown(ctx.app, cycle, &joints))
}

/// `playback.play`.
pub(super) fn play(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let cycle = ctx.app.playback_cycle_s()?;
    let rate = a.num("rate")?;
    if let Some(r) = rate
        && !(r.is_finite() && r > 0.0)
    {
        return Err(ApiError::new(format!(
            "rate={r} is not a playback speed: give robot seconds per second above 0 (1 is real \
             time)"
        )));
    }
    if ctx.settings.is_none() {
        return Err(ApiError::new(PLAY_NEEDS_WINDOW));
    }
    let samples = ctx
        .app
        .last_sim
        .as_ref()
        .map_or(0, |s| s.report.trajectory.len());
    if samples < 2 {
        return Err(ApiError::new(
            "the last run recorded no motion to play (simulate a program that moves the robot)",
        ));
    }
    if let Some(r) = rate {
        ctx.app.playback.rate = r;
    }
    // From the start when at the end, as the Play button does.
    let from = if ctx.app.playback.t >= cycle {
        0.0
    } else {
        ctx.app.playback.t
    };
    let joints = ctx.app.seek(from)?;
    ctx.app.playback.playing = true;
    Ok(shown(ctx.app, cycle, &joints))
}

/// `playback.pause`.
pub(super) fn pause(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let cycle = ctx.app.playback_cycle_s()?;
    ctx.app.playback.playing = false;
    Ok(Outcome::say(format!(
        "paused the last run at {}",
        position(ctx.app, cycle)
    )))
}

/// `playback.rewind`.
pub(super) fn rewind(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let cycle = ctx.app.playback_cycle_s()?;
    ctx.app.playback.playing = false;
    let joints = ctx.app.seek(0.0)?;
    Ok(shown(ctx.app, cycle, &joints))
}
