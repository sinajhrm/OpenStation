//! The bundled samples and the first-run welcome card: `sample.open` and
//! `welcome` (docs/decisions.md, package REL-a5).
//!
//! `sample.open` replaces what is open as `open` does, with a station that
//! has no file path: nothing is written to the user's folders until they
//! save (the sample cell is written to the system's temporary folder, as
//! File > Open sample cell always did). `welcome` is the window's
//! preference; without a window there is nothing to set, and a script never
//! changes the user's settings.

use super::{ApiError, Args, Ctx, Outcome};
use crate::samples::{self, SAMPLE_NAMES, SampleId};

/// `sample.open [name=plasmacut-01|demo|cell]`: a bundled sample in place of
/// what is open.
pub(super) fn open(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let id = match a.choice("name", &SAMPLE_NAMES)? {
        Some(name) => SampleId::from_name(&name).ok_or_else(|| {
            ApiError::new(format!(
                "name={name} is not one of {}",
                SAMPLE_NAMES.join(", ")
            ))
        })?,
        None => SampleId::PlasmaCut01,
    };
    let state = samples::open_sample(id).map_err(ApiError::new)?;
    ctx.app.state = state;
    ctx.app.last_sim = None;
    ctx.app.collisions = None;
    ctx.app.rewind_playback_state();
    let message = match id {
        SampleId::PlasmaCut01 => {
            "opened the sample station PlasmaCut-01 (not saved anywhere: Save asks where); \
             simulate runs its cutting program"
        }
        SampleId::Demo => "opened the demo station (not saved anywhere: Save asks where)",
        SampleId::Cell => {
            "opened the sample cell, a synthetic controller backup (written to the system's \
             temporary folder; export.backup writes it elsewhere)"
        }
    };
    Ok(Outcome {
        message: message.to_owned(),
        rows: Vec::new(),
        reloaded: true,
    })
}

/// `welcome show=true|false`: whether the window shows its welcome card at
/// start; in a window the card also opens or closes now.
pub(super) fn welcome(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let show = a.flag_or("show", true)?;
    let settings = ctx.settings.as_deref_mut().ok_or_else(|| {
        ApiError::new(
            "welcome sets whether the window shows its welcome card at start, and there is no \
             window here (a script leaves the preferences as they are)",
        )
    })?;
    let said = if show {
        "the welcome card shows when OpenStation starts"
    } else {
        "the welcome card no longer shows at start (Help, Welcome shows it)"
    };
    let message = match settings.set_welcome(show) {
        Ok(()) => said.to_owned(),
        // Changed for this session all the same.
        Err(e) => format!("{said} (not saved: {e})"),
    };
    Ok(Outcome::say(message))
}
