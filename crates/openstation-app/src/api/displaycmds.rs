//! The display commands: how parts are drawn.
//!
//! - `display.set` changes the display mode, whether a part is shown, its
//!   opacity and its colour, for every part named (one undo step);
//! - `display.global` sets the mode every part is drawn in, whatever its
//!   own (a setting of the view, not an undo step);
//! - `display.list` reports both;
//! - `display.show-only`, `object.hide` and `object.show` hide and show
//!   parts (one undo step each).
//!
//! The mode words are the station file's ([`crate::archive`]), so the file
//! and the commands speak one vocabulary. Colours are typed as sRGB
//! `rrggbb` and stored linear ([`crate::render::plan`]).

use super::commands::names;
use super::{ApiError, Args, Ctx, Outcome, refs};
use crate::archive::{mode_from_name, mode_name};
use crate::display::DisplayEdit;
use crate::render::plan;
use crate::state::AppState;
use station_model::scene::{DisplayMode, ObjectId, Rgba};

/// The display modes a part can have, by the station file's words.
pub(super) const MODES: &[&str] = &[
    "shaded",
    "shaded_edges",
    "wireframe",
    "points",
    "bounding_box",
];

/// What `display.global` takes: `own` (each part in its own mode), or a
/// mode for every part.
pub(super) const GLOBAL_MODES: &[&str] = &[
    OWN,
    "shaded",
    "shaded_edges",
    "wireframe",
    "points",
    "bounding_box",
];

/// No global mode: each part is drawn in its own.
const OWN: &str = "own";

/// The mode a checked word names.
fn mode_of(word: &str) -> Result<DisplayMode, ApiError> {
    mode_from_name(word)
        .ok_or_else(|| ApiError::new(format!("{word} is not one of {}", MODES.join(", "))))
}

/// The parts a command acts on: those `objects=` names, or the selection.
/// Nothing to act on is refused, naming `objects=`.
fn subjects(s: &AppState, a: &Args<'_>, command: &str) -> Result<Vec<ObjectId>, ApiError> {
    let list = refs::objects(s, a.text("objects").unwrap_or("@sel"))?;
    if list.is_empty() {
        return Err(ApiError::new(format!(
            "{command}: nothing is selected; name the parts with objects=… \
             (objects=@all for every part and work object)"
        )));
    }
    Ok(list)
}

/// A few parts by name, more by their number.
fn listed(s: &AppState, ids: &[ObjectId]) -> String {
    if ids.len() > 4 {
        return names(ids.len(), "part");
    }
    ids.iter()
        .filter_map(|id| s.station.object(*id))
        .map(|o| o.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// `display.set`.
pub(super) fn set(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    // Every value is read and checked before anything changes.
    let mut edits = Vec::new();
    let mut said = Vec::new();
    if let Some(word) = a.choice("mode", MODES)? {
        edits.push(DisplayEdit::Mode(mode_of(&word)?));
        said.push(format!("mode {word}"));
    }
    if a.text("visible").is_some() {
        let visible = a.flag_or("visible", true)?;
        edits.push(DisplayEdit::Visible(visible));
        said.push(if visible { "shown" } else { "hidden" }.to_owned());
    }
    if let Some(opacity) = a.num("opacity")? {
        if !(0.0..=1.0).contains(&opacity) {
            return Err(ApiError::new(format!(
                "opacity={opacity} is not between 0 and 1 (0 is invisible, 1 is solid)"
            )));
        }
        edits.push(DisplayEdit::Opacity(opacity as f32));
        said.push(format!("opacity {opacity:.2}"));
    }
    if let Some(text) = a.text("color") {
        let srgb = plan::srgb_from_hex(text).ok_or_else(|| {
            ApiError::new(format!(
                "color={text} is not a colour: give six hexadecimal digits rrggbb \
                 (red, green, blue), for example ff8800"
            ))
        })?;
        let [r, g, b] = plan::linear_from_srgb(srgb);
        edits.push(DisplayEdit::Color(Rgba([r, g, b, 1.0])));
        said.push(format!("colour #{}", plan::hex_from_linear([r, g, b])));
    }
    if edits.is_empty() {
        return Err(ApiError::new(
            "display.set needs something to change: one or more of mode=, visible=, opacity=, \
             color=",
        ));
    }
    let s = &mut ctx.app.state;
    let list = subjects(s, a, "display.set")?;
    let changed = s.set_display_all(&list, &edits, None)?;
    let what = said.join(", ");
    Ok(Outcome::say(if changed == 0 {
        format!(
            "nothing to change: {} already {what}",
            names(list.len(), "part")
        )
    } else if changed == list.len() {
        format!("display of {}: {what}", names(changed, "part"))
    } else {
        format!(
            "display of {}: {what} ({} already so)",
            names(changed, "part"),
            list.len() - changed
        )
    }))
}

/// `display.global`.
pub(super) fn global(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let word = a
        .choice("mode", GLOBAL_MODES)?
        .ok_or_else(|| ApiError::new("display.global needs mode=…"))?;
    let mode = if word == OWN {
        None
    } else {
        Some(mode_of(&word)?)
    };
    ctx.app.state.set_global_display(mode);
    Ok(Outcome::say(match mode {
        None => "every part is drawn in its own display mode".to_owned(),
        Some(_) => format!(
            "every part is drawn {word} (display.global mode=own goes back to each part's own \
             mode)"
        ),
    }))
}

/// `display.list`.
pub(super) fn list(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = &ctx.app.state;
    let ids: Vec<ObjectId> = match a.text("objects") {
        Some(l) => refs::objects(s, l)?,
        // Every object, the robot and its links too (`@all` names only the
        // parts and work objects).
        None => s.station.objects().iter().map(|o| o.id).collect(),
    };
    let global = s.station.global_mode;
    let global_word = global.map_or(OWN, mode_name);
    let mut rows = vec![format!("global: {global_word}")];
    for o in ids.iter().filter_map(|id| s.station.object(*id)) {
        let d = o.display;
        let own = mode_name(d.mode);
        let mode = match global {
            Some(g) => format!("{} (own {own})", mode_name(g)),
            None => own.to_owned(),
        };
        let Rgba([r, g, b, _]) = d.color;
        // A name that does not name this object alone (another has it, or
        // it has a comma) is followed by what does: `Plate (id:7)`.
        let entry = refs::object_entry(s, o.id);
        let label = if entry == o.name {
            entry
        } else {
            format!("{} ({entry})", o.name)
        };
        rows.push(format!(
            "{label}: {mode}, {}, opacity {:.2}, #{}",
            if d.visible { "shown" } else { "hidden" },
            d.opacity(),
            plan::hex_from_linear([r, g, b])
        ));
    }
    Ok(Outcome {
        message: format!(
            "{}; the global display mode is {global_word}",
            names(rows.len() - 1, "part")
        ),
        rows,
        reloaded: false,
    })
}

/// `display.show-only`.
pub(super) fn show_only(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = &mut ctx.app.state;
    let list = refs::objects(s, a.need("objects")?)?;
    if list.is_empty() {
        return Err(ApiError::new(
            "display.show-only: nothing is selected; name the parts with objects=…",
        ));
    }
    let hidden = s.show_only(&list)?;
    Ok(Outcome::say(format!(
        "only {} shown, with the robot and the work objects; hid {}",
        listed(s, &list),
        names(hidden, "part")
    )))
}

/// `object.hide`.
pub(super) fn hide(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = &mut ctx.app.state;
    let list = refs::objects(s, a.need("objects")?)?;
    let hidden = s.hide_objects(&list);
    Ok(Outcome::say(if hidden == 0 && !list.is_empty() {
        format!("{} already hidden", names(list.len(), "part"))
    } else {
        format!("hid {}", names(hidden, "part"))
    }))
}

/// `object.show`: everything, or the parts named.
pub(super) fn show(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = &mut ctx.app.state;
    let shown = match a.text("objects") {
        Some(l) => {
            let list = refs::objects(s, l)?;
            s.set_display(&list, DisplayEdit::Visible(true), None)?
        }
        None => s.show_all(),
    };
    Ok(Outcome::say(format!("showed {}", names(shown, "part"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mode_words_are_the_station_files() {
        // One vocabulary: the Choice lists are the archive's words, in the
        // order the modes are listed everywhere.
        let file_words = DisplayMode::ALL.map(mode_name);
        assert_eq!(MODES, file_words.as_slice());
        assert_eq!(GLOBAL_MODES.first().copied(), Some(OWN));
        assert_eq!(GLOBAL_MODES.get(1..), Some(file_words.as_slice()));
        for (word, mode) in MODES.iter().zip(DisplayMode::ALL) {
            assert_eq!(mode_from_name(word), Some(mode));
            assert_eq!(mode_of(word).ok(), Some(mode));
        }
        // `own` is not a mode a part can have.
        assert_eq!(mode_from_name(OWN), None);
        assert!(mode_of(OWN).is_err());
    }
}
