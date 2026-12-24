//! The path commands the Paths & targets tree's menus and the Teach buttons
//! and keys run, besides those of [`super::commands`]:
//!
//! - `path.teach`: a new target where the robot's TCP is now, added to one
//!   path as a move, one undo step. On a station the target is expressed in
//!   a work object (the work frame unless `wobj=` names one); with a backup
//!   open it is a new robtarget with the configuration the robot is in,
//!   written like the move it is added next to: one edit of the backup and
//!   one build, as the Teach buttons make it.
//! - `path.order`: station paths earlier or later in the order `main`
//!   calls them, every path named at once, one undo step.

use super::commands::{Place, insert_place, names};
use super::refs::{self, Frame};
use super::{ApiError, Args, Ctx, Outcome};
use crate::align::FrameChoice;
use crate::imported::InsertAt;
use crate::paths::{PathOrder, TeachHow};
use crate::program::MoveKind;
use crate::state::AppState;
use program_ir::ir::MotionKind;

/// `MoveJ` or `MoveL`.
fn word(joint: bool) -> &'static str {
    if joint { "MoveJ" } else { "MoveL" }
}

/// `path.teach`.
pub(super) fn path_teach(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let joint = a.choice("kind", &["j", "l"])?.is_some_and(|k| k == "j");
    let name = a.text("name");
    let s = &mut ctx.app.state;
    let p = refs::path(s, a.need("path")?)?;
    match insert_place(s, p, a)? {
        Place::Station(step) => on_station(s, a, p, joint, name, step),
        Place::Cell(at) => on_backup(s, a, p, joint, name, at),
    }
}

/// `path.teach` on a station path.
fn on_station(
    s: &mut AppState,
    a: &Args<'_>,
    p: usize,
    joint: bool,
    name: Option<&str>,
    step: Option<usize>,
) -> Result<Outcome, ApiError> {
    if a.text("tool").is_some() {
        return Err(ApiError::new(
            "path.teach: tool= is for an opened backup; a station teaches with the robot's own \
             tool (the Robot tab)",
        ));
    }
    let frame = match a.text("wobj") {
        None => s.work_object(),
        // A station object's own name (exact) comes before the words
        // wobj0 / world / own / tool / wobj: a work object may be named
        // `World`, and then it is the frame taught in.
        Some(w) => match s.object_by_name(w) {
            Ok(id) => Some(id),
            Err(n) if n > 1 => {
                return Err(ApiError::new(format!(
                    "more than one station object is named {w}: rename one, or leave wobj= out \
                     to teach in the work frame"
                )));
            }
            Err(_) if w.eq_ignore_ascii_case("wobj0") => None,
            Err(_) => match refs::frame(s, w)? {
                Frame::World => None,
                Frame::Of(FrameChoice::Object(id)) => Some(id),
                _ => return Err(ApiError::new(format!("{w} is not a work object"))),
            },
        },
    };
    let kind = if joint {
        MoveKind::Joint
    } else {
        MoveKind::Linear
    };
    let how = TeachHow {
        name,
        step,
        speed: a.text("speed"),
        zone: a.text("zone"),
    };
    let (id, target) = s.teach_target_with(p, kind, frame, how)?;
    let path = s.program.paths.get(p);
    let (speed, zone) = path
        .and_then(|x| x.rows.iter().find(|r| r.target == id))
        .map(|r| (r.speed.clone(), r.zone.clone()))
        .unwrap_or_default();
    let wobj = frame
        .and_then(|f| s.station.object(f))
        .map_or_else(|| "the world".to_owned(), |o| o.name.clone());
    Ok(Outcome {
        message: format!(
            "taught {target} where the robot's TCP is, in {wobj}: a {} {speed} {zone} in {}",
            word(joint),
            path.map(|x| x.name.as_str()).unwrap_or_default()
        ),
        rows: vec![target],
        reloaded: false,
    })
}

/// `path.teach` on a routine of the opened backup.
fn on_backup(
    s: &mut AppState,
    a: &Args<'_>,
    p: usize,
    joint: bool,
    name: Option<&str>,
    at: InsertAt,
) -> Result<Outcome, ApiError> {
    let near = match at {
        InsertAt::Before(m) | InsertAt::After(m) => Some(m),
        InsertAt::End(_) => None,
    };
    let mut style = s.backup_move_style(p, near).ok_or_else(|| {
        ApiError::new("the routine has no move to take tool and work object from")
    })?;
    style.kind = if joint {
        MotionKind::Joint
    } else {
        MotionKind::Linear
    };
    if let Some(v) = a.text("speed") {
        v.clone_into(&mut style.speed);
    }
    if let Some(z) = a.text("zone") {
        z.clone_into(&mut style.zone);
    }
    if let Some(t) = a.text("tool") {
        t.clone_into(&mut style.tool);
    }
    if let Some(w) = a.text("wobj") {
        style.frame = backup_work_object(s, w)?;
    }
    let added = s.backup_teach_named(at, &style, name.unwrap_or(""))?;
    let (routine, wobj) = s.cell.as_ref().map_or_else(Default::default, |c| {
        let routine = c
            .build
            .routines
            .get(p)
            .map(|r| r.name.clone())
            .unwrap_or_default();
        (routine, c.frame_name(&style.frame_ref()))
    });
    Ok(Outcome {
        message: format!(
            "taught {} where the robot's TCP is, with its configuration: a {} {} {} {}\\WObj:={wobj} \
             in {routine}",
            added.target,
            word(joint),
            style.speed,
            style.zone,
            style.tool
        ),
        rows: vec![added.target],
        reloaded: false,
    })
}

/// A work object of the opened backup by name (`wobj0`: the world).
fn backup_work_object(s: &AppState, w: &str) -> Result<Option<usize>, ApiError> {
    if w.eq_ignore_ascii_case("wobj0") {
        return Ok(None);
    }
    s.cell
        .as_ref()
        .and_then(|c| {
            c.build
                .frames
                .iter()
                .position(|f| f.name.eq_ignore_ascii_case(w))
        })
        .map(Some)
        .ok_or_else(|| {
            ApiError::unknown_name(
                w,
                format!("the backup has no work object {w} (wobj0 is the world)"),
            )
        })
}

/// `path.order`.
pub(super) fn path_order(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = &mut ctx.app.state;
    if s.cell.is_some() {
        return Err(ApiError::new(
            "path.order works on station paths; a backup's routines run in the order its main \
             calls them (move the calls with moves.move, or edit main in its RAPID)",
        ));
    }
    let up = a.flag_or("up", false)?;
    let down = a.flag_or("down", false)?;
    let to = a.text("to").map(|_| a.count_or("to", 1)).transpose()?;
    let how = match (up, down, to) {
        (true, false, None) => PathOrder::Up,
        (false, true, None) => PathOrder::Down,
        (false, false, Some(k)) if k >= 1 => PathOrder::To(k - 1),
        (false, false, Some(_)) => {
            return Err(ApiError::new("to= is a place in main's order: 1 is first"));
        }
        _ => {
            return Err(ApiError::new(
                "path.order needs one of up=true, down=true or to=<place, 1 is first>",
            ));
        }
    };
    let list = refs::paths(s, a.need("paths")?)?;
    let named: Vec<String> = list
        .iter()
        .filter_map(|&i| s.program.paths.get(i).map(|p| p.name.clone()))
        .collect();
    let moved = s.order_paths(&list, how)?;
    if moved.is_empty() {
        let where_ = match how {
            PathOrder::Up => "first",
            PathOrder::Down => "last",
            PathOrder::To(_) => "at that place",
        };
        return Err(ApiError::new(format!(
            "nothing moved: {} already {where_} in main's order",
            named.join(", ")
        )));
    }
    let order: Vec<String> = s.program.paths.iter().map(|p| p.name.clone()).collect();
    Ok(Outcome {
        message: format!(
            "moved {}: the paths are now in the order {} (main calls the ones it calls in \
             this order)",
            names(named.len(), "path"),
            order.join(", ")
        ),
        rows: order,
        reloaded: false,
    })
}
