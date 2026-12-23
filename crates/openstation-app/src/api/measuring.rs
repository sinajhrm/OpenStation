//! The engine's measuring, scaling, work-frame and line-style commands
//! (`measure…`, `scale`, `frame.work`, `view.lines`).

use super::refs;
use super::{ApiError, Args, Ctx, Outcome};
use crate::align::FrameChoice;
use crate::look::{self, Hidden, Pen, Role, Scheme, Weight};
use crate::measure::{self, Axis, LengthUnit, Measure, Units};
use crate::state::AppState;
use glam::DVec3;

/// The units: the user's (Preferences) unless `units=` says.
fn units(ctx: &Ctx<'_>, a: &Args<'_>) -> Result<Units, ApiError> {
    let mut u = ctx
        .settings
        .as_deref()
        .map(crate::settings::Settings::measure_units)
        .unwrap_or_default();
    if let Some(t) = a.text("units") {
        u.length = LengthUnit::from_id(t)
            .ok_or_else(|| ApiError::new(format!("{t} is not a unit: mm, cm, m, in, ft, um")))?;
    }
    Ok(u)
}

/// The frame readings are given in: `frame=` or the measuring frame.
fn read_frame(
    state: &AppState,
    a: &Args<'_>,
) -> Result<(FrameChoice, glam::DVec3, glam::DQuat), ApiError> {
    let f = match a.text("frame") {
        Some(t) => measure::parse_frame(state, t)?,
        None => state.measure_frame().0,
    };
    let pose = state
        .frame_pose(f)
        .ok_or_else(|| ApiError::new(crate::i18n::tw(crate::i18n::WorkText::MeasureGone)))?;
    Ok((f, pose.translation, pose.rotation))
}

/// One measurement's reading as a sentence and rows.
fn describe(state: &AppState, m: &Measure, frame: FrameChoice, units: &Units) -> Outcome {
    let pose = state
        .frame_pose(frame)
        .unwrap_or(station_model::scene::Pose::IDENTITY);
    match state.read_measure(m, pose) {
        Ok(r) => Outcome {
            message: format!("{}: {}", m.kind().label(), r.value_text(units)),
            rows: r
                .rows(units)
                .into_iter()
                .map(|(k, v)| format!("{k} = {v}"))
                .chain(std::iter::once(format!("in {}", state.frame_label(frame))))
                .collect(),
            reloaded: false,
        },
        Err(e) => Outcome::say(format!("{}: {e}", m.kind().label())),
    }
}

pub(super) fn measure_cmd(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let units = units(ctx, a)?;
    let keep = a.flag_or("keep", false)?;
    let state = &mut ctx.app.state;
    let m = measure::from_call(state, a.call())?;
    let (frame, _, _) = read_frame(state, a)?;
    let pose = state
        .frame_pose(frame)
        .unwrap_or(station_model::scene::Pose::IDENTITY);
    // A measurement that cannot be read is refused, not kept.
    state.read_measure(&m, pose)?;
    let mut out = describe(state, &m, frame, &units);
    if keep {
        let id = state.measures.add(m);
        out.message = format!("M{id} {}", out.message);
    }
    Ok(out)
}

pub(super) fn measure_list(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let units = units(ctx, a)?;
    let state = &ctx.app.state;
    let (frame, pose) = state.measure_frame();
    let rows: Vec<String> = state
        .measures
        .kept
        .iter()
        .map(|k| {
            let shown = if k.visible { "" } else { " (hidden)" };
            match state.read_measure(&k.measure, pose) {
                Ok(r) => {
                    let mut line = format!(
                        "{} {}: {}{shown}",
                        k.name(),
                        k.measure.kind().label(),
                        r.value_text(&units)
                    );
                    if let Some(d) = r.delta {
                        line.push_str(&format!(
                            " · X {} Y {} Z {}",
                            units.signed(d.x),
                            units.signed(d.y),
                            units.signed(d.z)
                        ));
                    }
                    line
                }
                Err(e) => format!("{} {}: {e}{shown}", k.name(), k.measure.kind().label()),
            }
        })
        .collect();
    Ok(Outcome {
        message: format!(
            "{} kept measurements, read in {}",
            rows.len(),
            state.frame_label(frame)
        ),
        rows,
        reloaded: false,
    })
}

/// The kept measurements an `ids=` list names (`M1,M3`, `all`).
fn ids(state: &AppState, list: &str) -> Result<Vec<u32>, ApiError> {
    let mut out = Vec::new();
    for e in list.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        if e.eq_ignore_ascii_case("all") || e.eq_ignore_ascii_case("@all") {
            out.extend(state.measures.kept.iter().map(|k| k.id));
            continue;
        }
        let id = measure::parse_id(e)
            .filter(|id| state.measures.get(*id).is_some())
            .ok_or_else(|| ApiError::new(format!("there is no kept measurement {e}")))?;
        if !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(out)
}

pub(super) fn measure_delete(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let state = &mut ctx.app.state;
    let list = ids(state, a.need("ids")?)?;
    for id in &list {
        state.measures.remove(*id);
    }
    Ok(Outcome::say(format!("{} measurements removed", list.len())))
}

pub(super) fn measure_show(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let state = &mut ctx.app.state;
    let list = ids(state, a.need("ids")?)?;
    let visible = a.flag_or("visible", true)?;
    for k in &mut state.measures.kept {
        if list.contains(&k.id) {
            k.visible = visible;
        }
    }
    Ok(Outcome::say(format!(
        "{} measurements {}",
        list.len(),
        if visible { "shown" } else { "hidden" }
    )))
}

pub(super) fn measure_frame(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let state = &mut ctx.app.state;
    let t = a.need("frame")?;
    state.measures.frame = if t.eq_ignore_ascii_case("work") {
        None
    } else {
        Some(measure::parse_frame(state, t)?)
    };
    let (f, _) = state.measure_frame();
    Ok(Outcome::say(format!(
        "measuring in {}",
        state.frame_label(f)
    )))
}

pub(super) fn measure_units(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let settings = ctx.settings.as_deref_mut().ok_or_else(|| {
        ApiError::new("settings are kept by the window; give units= to measure instead")
    })?;
    let mut u = settings.measure_units();
    if let Some(t) = a.text("length") {
        u.length = LengthUnit::from_id(t)
            .ok_or_else(|| ApiError::new(format!("{t} is not a unit: mm, cm, m, in, ft, um")))?;
    }
    if let Some(t) = a.text("angle") {
        u.angle = measure::AngleUnit::from_id(t)
            .ok_or_else(|| ApiError::new(format!("{t} is not an angle unit: deg, rad")))?;
    }
    if let Some(t) = a.text("decimals") {
        u.decimals = if t.eq_ignore_ascii_case("auto") {
            None
        } else {
            let d = a.count_or("decimals", 2)?;
            Some(u8::try_from(d.min(9)).unwrap_or(9))
        };
    }
    settings.set_measure_units(u)?;
    Ok(Outcome::say(format!(
        "lengths in {}, angles in {}",
        u.length.symbol(),
        u.angle.id()
    )))
}

pub(super) fn measure_export(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let units = units(ctx, a)?;
    let file = a.need("file")?;
    let text = measure::csv(&ctx.app.state, &units);
    std::fs::write(file, &text).map_err(|e| ApiError::new(format!("{file}: {e}")))?;
    Ok(Outcome::say(format!(
        "{} measurements written to {file}",
        ctx.app.state.measures.kept.len()
    )))
}

pub(super) fn frame_work(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let state = &mut ctx.app.state;
    let f = measure::parse_frame(state, a.need("frame")?)?;
    if matches!(f, FrameChoice::Tcp) {
        return Err(ApiError::new(
            "the work frame stays put: choose the world, the robot base, a work object, part or target",
        ));
    }
    state.work_frame = f;
    Ok(Outcome::say(format!(
        "work frame: {}",
        state.frame_label(f)
    )))
}

pub(super) fn scale(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let state = &mut ctx.app.state;
    let items = refs::move_items(state, a.text("targets"), a.text("objects"), a.text("paths"))?;
    let (_, origin, axes) = read_frame(state, a)?;
    let along = match a.text("along") {
        None => None,
        Some(t) if t.eq_ignore_ascii_case("all") => None,
        Some(t) => Some(
            Axis::from_id(t)
                .ok_or_else(|| ApiError::new(format!("{t} is not an axis: x, y, z or all")))?,
        ),
    };
    let factors = if let Some(by) = a.vec3("by")? {
        by
    } else if let Some(f) = a.num("factor")? {
        along.map_or(DVec3::splat(f), |ax| DVec3::ONE + ax.unit() * (f - 1.0))
    } else if let Some(to) = a.num("to")? {
        // As much as makes a kept measurement read `to`.
        let id = a
            .text("measure")
            .and_then(measure::parse_id)
            .ok_or_else(|| ApiError::new("to= needs measure=M… (the kept measurement to match)"))?;
        let k = state
            .measures
            .get(id)
            .ok_or_else(|| ApiError::new(format!("there is no kept measurement M{id}")))?
            .measure
            .clone();
        let r = state.read_measure(
            &k,
            station_model::scene::Pose {
                translation: origin,
                rotation: axes,
            },
        )?;
        if r.is_angle || r.value.abs() < 1e-9 {
            return Err(ApiError::new(format!("M{id} is not a length to scale to")));
        }
        let f = to / r.value;
        let axis = along.or(r.axis);
        axis.map_or(DVec3::splat(f), |ax| DVec3::ONE + ax.unit() * (f - 1.0))
    } else {
        return Err(ApiError::new(
            "scale needs factor=, by=x,y,z or to= with measure=",
        ));
    };
    let pivot = match a.text("about") {
        None => origin,
        Some(t) if t.eq_ignore_ascii_case("centre") || t.eq_ignore_ascii_case("center") => state
            .items_centre(&items)
            .ok_or_else(|| ApiError::new("nothing to scale"))?,
        Some(t) => measure::parse_anchor(state, t)?
            .point(state)
            .ok_or_else(|| ApiError::new(crate::i18n::tw(crate::i18n::WorkText::MeasureGone)))?,
    };
    let done = state.scale_items(&items, pivot, axes, factors, "Scale")?;
    let mut msg = format!(
        "scaled ×{:.4}, ×{:.4}, ×{:.4}: {} parts, {} moved",
        factors.x, factors.y, factors.z, done.parts, done.moved
    );
    if done.circles_dropped > 0 {
        msg.push_str(&format!(
            "; {} exact circles became ellipses and are no longer snapped to",
            done.circles_dropped
        ));
    }
    Ok(Outcome::say(msg))
}

pub(super) fn view_lines(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let settings = ctx
        .settings
        .as_deref_mut()
        .ok_or_else(|| ApiError::new("settings are kept by the window; there is none here"))?;
    let mut s = settings.strokes().clone();
    if let Some(r) = a.text("reset") {
        match r.to_ascii_lowercase().as_str() {
            "all" => s = look::Strokes::default(),
            "widths" => s.widths = [None; look::PENS],
            "hidden" => s.hidden = [None; look::PENS],
            "colors" | "colours" => s.colors = [None; look::ROLES],
            other => {
                return Err(ApiError::new(format!(
                    "reset={other}: all, widths, hidden or colors"
                )));
            }
        }
    }
    if let Some(w) = a.text("weight") {
        s.weight = Weight::from_id(w).ok_or_else(|| {
            ApiError::new(format!("{w} is not a weight: thin, normal, bold, heavy"))
        })?;
    }
    if let Some(t) = a.text("scheme") {
        s.scheme = Scheme::from_id(t).ok_or_else(|| {
            ApiError::new(format!(
                "{t} is not a scheme: auto, standard, vivid, colourblind, print"
            ))
        })?;
    }
    s.halo = a.flag_or("halo", s.halo)?;
    let pens: Vec<Pen> = match a.text("pen") {
        None => Vec::new(),
        Some(t) if t.eq_ignore_ascii_case("all") => Pen::ALL.to_vec(),
        Some(t) => t
            .split(',')
            .map(|p| {
                Pen::from_id(p.trim()).ok_or_else(|| {
                    let all: Vec<&str> = Pen::ALL.iter().map(|p| p.id()).collect();
                    ApiError::new(format!("{p} is not a pen: {}", all.join(", ")))
                })
            })
            .collect::<Result<_, _>>()?,
    };
    if let Some(w) = a.text("width") {
        if pens.is_empty() {
            return Err(ApiError::new("width= needs pen=… (or pen=all)"));
        }
        let width = if w.eq_ignore_ascii_case("default") {
            None
        } else {
            #[allow(clippy::cast_possible_truncation)]
            Some(a.num("width")?.unwrap_or(1.0) as f32)
        };
        for &p in &pens {
            s.set_width(p, width);
        }
    }
    if let Some(h) = a.text("hidden") {
        if pens.is_empty() {
            return Err(ApiError::new("hidden= needs pen=… (or pen=all)"));
        }
        let hidden =
            if h.eq_ignore_ascii_case("default") {
                None
            } else {
                Some(Hidden::from_id(h).ok_or_else(|| {
                    ApiError::new(format!("{h} is not hide, dim, show or default"))
                })?)
            };
        for &p in &pens {
            s.set_hidden(p, hidden);
        }
    }
    if let Some(c) = a.text("color") {
        let role = a.need("role")?;
        let roles: Vec<Role> = if role.eq_ignore_ascii_case("all") {
            Role::ALL.to_vec()
        } else {
            role.split(',')
                .map(|r| {
                    Role::from_id(r.trim()).ok_or_else(|| {
                        let all: Vec<&str> = Role::ALL.iter().map(|r| r.id()).collect();
                        ApiError::new(format!("{r} is not a colour role: {}", all.join(", ")))
                    })
                })
                .collect::<Result<_, _>>()?
        };
        let color = if c.eq_ignore_ascii_case("default") {
            None
        } else {
            Some(look::parse_hex(c).ok_or_else(|| {
                ApiError::new(format!(
                    "{c} is not a colour: rrggbb (or \"#rrggbb\") or default"
                ))
            })?)
        };
        for r in roles {
            s.set_color(r, color);
        }
    }
    settings.set_strokes(s)?;
    let s = settings.strokes();
    Ok(Outcome::say(format!(
        "lines {} · colours {} · outline {}",
        s.weight.id(),
        s.scheme.id(),
        if s.halo { "on" } else { "off" }
    )))
}
