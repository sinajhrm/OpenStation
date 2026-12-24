//! The perf check's commands (M2-b1, docs/plan/m2-perf.md):
//!
//! - `perf.model` writes the generated test torus as a `.glb` (works
//!   without a window);
//! - `perf.orbit` asks the window to turn the 3D view in each display mode
//!   with vsync off and record the frame intervals (window only);
//! - `perf.report` lists what this run of OpenStation measured.
//!
//! None of them opens a socket or starts a process.

use super::{ApiError, Args, Ctx, Outcome};
use crate::i18n::{WorkText as W, fill, tw};
use crate::perf::{ORBIT_MODES, PerfRequest, TRIANGLES_MAX, TRIANGLES_MIN};
use station_model::gltf_sample;

/// The longest an orbit counts per mode, s.
const SECONDS_MAX: f64 = 60.0;
/// The shortest, s.
const SECONDS_MIN: f64 = 0.1;

/// `perf.model`.
pub(super) fn model(_: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let file = std::path::PathBuf::from(a.need("file")?);
    let triangles = a.count_or("triangles", 1_000_000)? as u64;
    if !(TRIANGLES_MIN..=TRIANGLES_MAX).contains(&triangles) {
        return Err(ApiError::new(format!(
            "triangles={triangles} is outside {TRIANGLES_MIN}..={TRIANGLES_MAX}"
        )));
    }
    let indexed = a.flag_or("indexed", true)?;
    let n = gltf_sample::torus_n_for(triangles);
    let bytes = gltf_sample::torus_glb(n, indexed).map_err(|e| ApiError::new(e.to_string()))?;
    std::fs::write(&file, &bytes)
        .map_err(|e| ApiError::new(format!("cannot write {}: {e}", file.display())))?;
    let (t, v) = gltf_sample::torus_counts(n);
    let in_file = if indexed { v } else { 3 * t };
    let kind = if indexed { "indexed" } else { "unindexed" };
    Ok(Outcome {
        message: format!(
            "wrote {}: a torus of {t} triangles ({kind}, {} bytes)",
            file.display(),
            bytes.len()
        ),
        rows: vec![
            format!("n: {n} (quads around each way)"),
            format!("triangles: {t}"),
            format!("vertices: {v} distinct, {in_file} in the file"),
            format!("bytes: {}", bytes.len()),
        ],
        reloaded: false,
    })
}

/// The modes of a `modes=` list, in order, each once.
pub(super) fn orbit_modes(list: Option<&str>) -> Result<Vec<String>, ApiError> {
    let Some(list) = list else {
        return Ok(ORBIT_MODES.iter().map(|m| (*m).to_owned()).collect());
    };
    let mut out: Vec<String> = Vec::new();
    for word in list.split(',').map(str::trim).filter(|w| !w.is_empty()) {
        let w = word.to_ascii_lowercase();
        if !ORBIT_MODES.contains(&w.as_str()) {
            return Err(ApiError::new(format!(
                "modes: {word} is not one of {}",
                ORBIT_MODES.join(", ")
            )));
        }
        if !out.contains(&w) {
            out.push(w);
        }
    }
    if out.is_empty() {
        return Err(ApiError::new(format!(
            "modes= names no mode (one or more of {})",
            ORBIT_MODES.join(", ")
        )));
    }
    Ok(out)
}

/// `perf.orbit`.
pub(super) fn orbit(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    if ctx.settings.is_none() {
        return Err(ApiError::new(tw(W::PerfOrbitNeedsWindow)));
    }
    let seconds = a.num_or("seconds", 3.0)?;
    if !(SECONDS_MIN..=SECONDS_MAX).contains(&seconds) {
        return Err(ApiError::new(format!(
            "seconds={seconds} is outside {SECONDS_MIN}..={SECONDS_MAX}"
        )));
    }
    let modes = orbit_modes(a.text("modes"))?;
    let out = a.text("out").map(std::path::PathBuf::from);
    let said = fill(
        tw(W::PerfOrbitAsked),
        &[&modes.join(", "), &format!("{seconds}")],
    );
    ctx.app.perf_request = Some(PerfRequest::Orbit {
        seconds,
        modes,
        out,
    });
    Ok(Outcome::say(said))
}

/// `perf.report`.
pub(super) fn report(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let rows = ctx.app.perf.report_rows();
    if rows.is_empty() {
        return Ok(Outcome::say(tw(W::PerfNothingYet)));
    }
    Ok(Outcome {
        message: tw(W::PerfReportTitle).to_owned(),
        rows,
        reloaded: false,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn orbit_modes_default_to_all_and_refuse_unknown_words() {
        assert_eq!(orbit_modes(None).unwrap(), ORBIT_MODES);
        assert_eq!(
            orbit_modes(Some("points, Shaded,points")).unwrap(),
            ["points", "shaded"]
        );
        let e = orbit_modes(Some("shaded,flat")).unwrap_err();
        assert!(e.message.contains("flat is not one of"), "{}", e.message);
        assert!(orbit_modes(Some(" , ")).is_err());
    }
}
