//! The snap commands: where a placed target lands on a surface.
//!
//! - `snap.mode` sets the Place tool's snap mode (a setting, not an undo
//!   step);
//! - `target.snap` places a target as a click with the Place tool does,
//!   without a pointer: it looks along `dir=` through `at=` and snaps on
//!   the first visible surface. On a station the target is created (in the
//!   world, or in `wobj=`); with a backup open it is added to a routine as
//!   a move (`path=`, `before=`/`after=`), written like the move it is
//!   added next to. One undo step either way.
//!
//! Both end in the calls the window's click makes
//! ([`AppState::place_target_on_ray_in`],
//! [`AppState::backup_place_on_ray_as`]), so a script, an AI client and a
//! click give the same target.

use super::commands::{Place, insert_place, show};
use super::refs::{self, Frame};
use super::{ApiError, Args, Ctx, Outcome};
use crate::align::FrameChoice;
use crate::imported::InsertAt;
use crate::state::AppState;
use glam::DVec3;
use viewport::camera::Ray;
use viewport::snap::SnapMode;

/// The snap modes by the words the commands take, in the order the window
/// lists them ([`SnapMode::ALL`]).
pub(super) const SNAP_WORDS: &[&str] = &["vertex", "edge", "face", "circle", "free"];

/// How far in front of the scene a line of sight starts, mm.
const LOOK_FROM_CLEARANCE_MM: f64 = 1000.0;

/// The command word of a snap mode (the window builds `snap.mode` with it).
pub(crate) fn word_of(mode: SnapMode) -> &'static str {
    match mode {
        SnapMode::Vertex => "vertex",
        SnapMode::EdgeMidpoint => "edge",
        SnapMode::FaceOrigin => "face",
        SnapMode::CircleCentre => "circle",
        SnapMode::Free => "free",
    }
}

/// The snap mode a command word names.
fn mode_of(word: &str) -> Option<SnapMode> {
    SnapMode::ALL
        .into_iter()
        .find(|m| word_of(*m).eq_ignore_ascii_case(word))
}

/// Where a snap mode puts a target, in a few words.
fn lands(mode: SnapMode) -> &'static str {
    match mode {
        SnapMode::Vertex => "the nearest corner of the face",
        SnapMode::EdgeMidpoint => "the midpoint of the nearest edge of the face",
        SnapMode::FaceOrigin => "the centre of the face",
        SnapMode::CircleCentre => "the centre of the nearest exact circle",
        SnapMode::Free => "the point itself",
    }
}

/// `mode=` as a snap mode, when given.
fn mode_arg(a: &Args<'_>) -> Result<Option<SnapMode>, ApiError> {
    let Some(word) = a.choice("mode", SNAP_WORDS)? else {
        return Ok(None);
    };
    mode_of(&word).map(Some).ok_or_else(|| {
        ApiError::new(format!(
            "mode={word} is not one of {}",
            SNAP_WORDS.join(", ")
        ))
    })
}

/// `snap.mode`.
pub(super) fn snap_mode(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let mode = mode_arg(a)?.ok_or_else(|| ApiError::new("snap.mode needs mode=…"))?;
    ctx.app.state.snap_mode = mode;
    Ok(Outcome::say(format!(
        "snap mode {}: a placed target lands on {}",
        word_of(mode),
        lands(mode)
    )))
}

/// The line of sight through `at` along `dir`, starting in front of the
/// scene: back from `at` far enough that the start is outside the sphere
/// around the visible scene, so every visible surface on the line is ahead
/// of the start.
///
/// The brief's distance (the scene's diameter and a clearance) is enough
/// for an `at` inside the scene; adding how far `at` is from the scene's
/// centre keeps it so for an `at` given beyond the scene along `dir` too
/// (for example far under the floor, looking down the line through a part
/// above it), so where on the line `at` is does not change the result.
fn line_of_sight(s: &AppState, at: DVec3, dir: DVec3) -> Result<Ray, ApiError> {
    // Checks both values and makes the direction unit length.
    let look = crate::state::unit_ray(at, dir)?;
    let back = s.scene_bounds().map_or(LOOK_FROM_CLEARANCE_MM, |b| {
        let centre = b.center().as_dvec3();
        let radius = f64::from(b.bounding_radius());
        // Any point of the sphere on the line is at most this far behind
        // `at`: |at - centre| + radius.
        at.distance(centre) + radius + LOOK_FROM_CLEARANCE_MM
    });
    Ok(Ray {
        origin: at - look.dir * back,
        dir: look.dir,
    })
}

/// The name of a station object, for a message.
fn object_name(s: &AppState, id: station_model::scene::ObjectId) -> String {
    s.station
        .object(id)
        .map_or_else(|| "a part".to_owned(), |o| o.name.clone())
}

/// `target.snap`.
pub(super) fn target_snap(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let at = a
        .vec3("at")?
        .ok_or_else(|| ApiError::new("target.snap needs at=x,y,z"))?;
    let dir = a.vec3("dir")?.unwrap_or(DVec3::NEG_Z);
    let s = &mut ctx.app.state;
    let mode = mode_arg(a)?.unwrap_or(s.snap_mode);
    let ray = line_of_sight(s, at, dir)?;
    if s.cell.is_some() {
        on_backup(s, a, ray, mode)
    } else {
        on_station(s, a, ray, mode)
    }
}

/// `target.snap` on a station: a new target, in the world or a work object.
fn on_station(
    s: &mut AppState,
    a: &Args<'_>,
    ray: Ray,
    mode: SnapMode,
) -> Result<Outcome, ApiError> {
    if let Some(key) = ["path", "before", "after"]
        .into_iter()
        .find(|k| a.text(k).is_some())
    {
        return Err(ApiError::new(format!(
            "target.snap: {key}= is for an opened backup, where a target belongs to a routine. \
             On a station, place the target, then add it to a path with path.add path=… target=…"
        )));
    }
    let frame = match a.text("wobj") {
        None => None,
        Some(w) => match refs::frame(s, w)? {
            Frame::Of(FrameChoice::Object(id)) => Some(id),
            Frame::World => None,
            _ => return Err(ApiError::new(format!("{w} is not a work object"))),
        },
    };
    let placed = s.place_target_on_ray_in(ray, a.text("name"), frame, mode)?;
    Ok(Outcome::say(format!(
        "placed target {} at {} on {} ({} snap)",
        placed.name,
        show(placed.point),
        object_name(s, placed.object),
        word_of(mode)
    )))
}

/// `target.snap` with a backup open: a move to a new robtarget in a
/// routine, written like the move it is added next to.
fn on_backup(
    s: &mut AppState,
    a: &Args<'_>,
    ray: Ray,
    mode: SnapMode,
) -> Result<Outcome, ApiError> {
    if a.text("wobj").is_some() {
        return Err(ApiError::new(
            "target.snap: wobj= is for a station. With a backup open the new target is written \
             in the work object of the move it is added next to",
        ));
    }
    let path = a.text("path").ok_or_else(|| {
        ApiError::new(
            "with a backup open, target.snap needs path=<routine>: the new target is added to \
             that routine as a move (before= or after= one of its moves, else at its end)",
        )
    })?;
    let p = refs::path(s, path)?;
    let Place::Cell(place) = insert_place(s, p, a)? else {
        return Err(ApiError::new("name one of the backup's routines"));
    };
    let near = match place {
        InsertAt::Before(m) | InsertAt::After(m) => Some(m),
        InsertAt::End(_) => None,
    };
    let style = s.backup_move_style(p, near).ok_or_else(|| {
        ApiError::new("the routine has no move to take tool and work object from")
    })?;
    let placed =
        s.backup_place_on_ray_as(ray, place, &style, mode, a.text("name").unwrap_or(""))?;
    let routine = s
        .cell
        .as_ref()
        .and_then(|c| c.build.routines.get(p))
        .map(|r| r.name.clone())
        .unwrap_or_default();
    Ok(Outcome::say(format!(
        "added a move to the new target {} at {} on {} to {routine} ({} snap)",
        placed.added.target,
        show(placed.point),
        object_name(s, placed.object),
        word_of(mode)
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_snap_words_name_every_mode_in_the_windows_order() {
        assert_eq!(SNAP_WORDS.len(), SnapMode::ALL.len());
        for (word, mode) in SNAP_WORDS.iter().zip(SnapMode::ALL) {
            assert_eq!(word_of(mode), *word);
            assert_eq!(mode_of(word), Some(mode));
            assert_eq!(mode_of(&word.to_ascii_uppercase()), Some(mode));
            assert!(!lands(mode).is_empty());
        }
        assert_eq!(mode_of("corner"), None);
    }
}
