//! The window's side of display changes. Every control that changes how
//! parts are displayed — the ribbon's Display list, the View menu, the
//! right-click menu, Properties, the Browser's checkboxes, the selection's
//! buttons — builds an engine command here (`display.set`,
//! `display.global`, `display.show-only`, `object.hide`, `object.show`) and
//! runs it as the Command line would: it is shown there, it is one undo
//! step, and it acts on every selected part.
//!
//! A slider or a colour being dragged changes many times a second. While
//! it is dragged the values go straight to
//! [`crate::state::AppState::set_display`] (what the command calls) with a
//! merge key, so the parts follow live. When the drag ends, what it did is
//! taken back and made again as one `display.set opacity=` / `color=`
//! command ([`drag_command`]): one line in the Command line, one undo
//! step, like every other display control.
//!
//! Parts are named to the engine so that exactly they are meant
//! ([`crate::api::object_list`]): `@sel`, a name that only that part has,
//! or `id:<n>` (two parts may share a name).

use super::shell::fill;
use super::{Focus, OpenStationApp};
use crate::api::Call;
use crate::display::DisplayEdit;
use crate::i18n::{EditText as E, Text, WorkText as W, te, tr, tw};
use crate::state::AppState;
use eframe::egui;
use station_model::scene::{DisplayMode, ObjectId, Rgba, Station};

/// The global display choices in the order the ribbon and the View menu
/// list them: each part as it is set, then every mode.
pub(super) const GLOBAL_CHOICES: [Option<DisplayMode>; 6] = [
    None,
    Some(DisplayMode::Shaded),
    Some(DisplayMode::ShadedEdges),
    Some(DisplayMode::Wireframe),
    Some(DisplayMode::Points),
    Some(DisplayMode::BoundingBox),
];

/// The merge key of a display property being dragged over these parts:
/// the same for every call of one drag, and never a number field's key
/// (those are object ids, far below the top bit).
fn merge_key(ids: &[ObjectId], change: &DisplayEdit) -> u64 {
    let tag: u64 = match change {
        DisplayEdit::Mode(_) => 1,
        DisplayEdit::Visible(_) => 2,
        DisplayEdit::Opacity(_) => 3,
        DisplayEdit::Color(_) => 4,
    };
    // FNV-1a over the property and the ids.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ tag;
    for id in ids {
        h = (h ^ id.0).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h | (1 << 63)
}

/// What several parts share of their display; `None` where they differ
/// (shown as mixed) or there is no part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SharedDisplay {
    /// The display mode all of them have.
    pub mode: Option<DisplayMode>,
    /// Whether all of them are shown (or all hidden).
    pub visible: Option<bool>,
}

impl SharedDisplay {
    /// Whether picking `mode` changes any of the parts: not when all of
    /// them already have it. With differing modes every pick does.
    pub(super) fn mode_pick_changes(self, mode: DisplayMode) -> bool {
        self.mode != Some(mode)
    }

    /// The Visible box's tick and whether it shows the mixed state. Mixed
    /// is unticked, so the first click shows every part.
    pub(super) fn visible_box(self) -> (bool, bool) {
        (self.visible == Some(true), self.visible.is_none())
    }
}

/// What these parts share of their display.
pub(super) fn shared_display(station: &Station, ids: &[ObjectId]) -> SharedDisplay {
    let mut shown = ids
        .iter()
        .filter_map(|id| station.object(*id))
        .map(|o| o.display);
    let Some(first) = shown.next() else {
        return SharedDisplay {
            mode: None,
            visible: None,
        };
    };
    let mut out = SharedDisplay {
        mode: Some(first.mode),
        visible: Some(first.visible),
    };
    for d in shown {
        if out.mode != Some(d.mode) {
            out.mode = None;
        }
        if out.visible != Some(d.visible) {
            out.visible = None;
        }
    }
    out
}

/// The command that sets one display property of exactly these parts.
fn display_call(
    state: &AppState,
    ids: &[ObjectId],
    key: &str,
    value: impl std::fmt::Display,
) -> Call {
    Call::new("display.set")
        .with("objects", crate::api::object_list(state, ids))
        .with(key, value)
}

/// A display property that was dragged and is not yet written as a
/// command: the drag goes on, or a value is still being typed.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct DisplayDrag {
    /// The parts it changes.
    ids: Vec<ObjectId>,
    /// The last value.
    change: DisplayEdit,
    /// The drag's merge key.
    key: u64,
    /// The journal's generation after the last value: when it has moved
    /// on, something else happened since and the drag stays as it is.
    generation: u64,
}

/// An opacity as the command line carries it: three decimals at most.
fn opacity_text(opacity: f32) -> String {
    ((opacity.clamp(0.0, 1.0) * 1000.0).round() / 1000.0).to_string()
}

/// A dragged value as `display.set` takes it: the parameter and its text.
/// The mode and Visible are not dragged.
fn drag_arg(change: DisplayEdit) -> Option<(&'static str, String)> {
    match change {
        DisplayEdit::Opacity(opacity) => Some(("opacity", opacity_text(opacity))),
        DisplayEdit::Color(Rgba([r, g, b, _])) => {
            Some(("color", crate::render::plan::hex_from_linear([r, g, b])))
        }
        DisplayEdit::Mode(_) | DisplayEdit::Visible(_) => None,
    }
}

/// A drag has ended: take back what it changed and return the one command
/// that makes the whole change (the caller runs it, so it is shown in the
/// Command line and is one undo step). `None`, and nothing touched, when
/// something else changed the station since the drag's last value.
fn drag_command(state: &mut AppState, drag: &DisplayDrag) -> Option<Call> {
    let (key, value) = drag_arg(drag.change)?;
    if state.journal.generation() != drag.generation || !state.take_back_merged(drag.key) {
        return None;
    }
    Some(display_call(state, &drag.ids, key, value))
}

impl OpenStationApp {
    /// What a global display choice is called.
    pub(super) fn global_display_label(mode: Option<DisplayMode>) -> &'static str {
        mode.map_or(tw(W::BtnDisplayAsSet), Self::mode_label)
    }

    /// The parts a display change made on `id` acts on: every selected
    /// part when `id` is one of them, else `id` alone.
    pub(super) fn display_subjects(&self, id: ObjectId) -> Vec<ObjectId> {
        let selected = &self.automation.state.selection.objects;
        if selected.len() > 1 && selected.contains(&id) {
            selected.clone()
        } else {
            vec![id]
        }
    }

    /// `objects=` for a command on exactly these parts: `@sel` when they
    /// are what is selected, else each by a name only it has or by its id.
    fn objects_arg(&self, ids: &[ObjectId]) -> String {
        crate::api::object_list(&self.automation.state, ids)
    }

    /// What the parts a display control acts on share (their mode, shown
    /// or hidden), to show a mixed state where they differ.
    pub(super) fn shared_display(&self, ids: &[ObjectId]) -> SharedDisplay {
        shared_display(&self.automation.state.station, ids)
    }

    /// One display property of these parts through the engine
    /// (`display.set`): one undo step. `false` when it was refused (the
    /// status bar says why).
    pub(super) fn set_display_call(
        &mut self,
        ids: &[ObjectId],
        key: &str,
        value: impl std::fmt::Display,
    ) -> bool {
        if ids.is_empty() {
            return false;
        }
        let call = display_call(&self.automation.state, ids, key, value);
        self.run_call(&call).is_ok()
    }

    /// The display mode of these parts (`display.set mode=`).
    pub(super) fn set_display_mode(&mut self, ids: &[ObjectId], mode: DisplayMode) {
        self.set_display_call(ids, "mode", crate::archive::mode_name(mode));
    }

    /// A display property being dragged (the opacity slider, the colour
    /// picker): the parts follow live, and when the drag ends it becomes
    /// one `display.set` command ([`OpenStationApp::settle_display_drag`]).
    pub(super) fn drag_display(&mut self, ids: &[ObjectId], change: DisplayEdit) {
        let key = merge_key(ids, &change);
        // Another property's drag still waiting (a value typed, then this
        // control): that one is written first.
        if self.display_drag.as_ref().is_some_and(|d| d.key != key) {
            self.finish_display_drag();
        }
        let state = &mut self.automation.state;
        match state.set_display(ids, change, Some(key)) {
            // A first value that changes nothing starts no drag.
            Ok(changed) => {
                if changed > 0 || self.display_drag.is_some() {
                    self.display_drag = Some(DisplayDrag {
                        ids: ids.to_vec(),
                        change,
                        key,
                        generation: state.journal.generation(),
                    });
                }
            }
            Err(why) => self.status = why,
        }
    }

    /// Once per frame, before anything else runs: a drag of a display
    /// property that has ended (the pointer is up, no value is being
    /// typed) is written as its command.
    pub(super) fn settle_display_drag(&mut self, ctx: &egui::Context) {
        if self.display_drag.is_none() {
            return;
        }
        // The frame the button comes up in may still bring the drag's last
        // value: the drag ends the frame after.
        let (down, released) = ctx.input(|i| (i.pointer.any_down(), i.pointer.any_released()));
        if released {
            ctx.request_repaint();
        }
        if !(down || released || ctx.text_edit_focused()) {
            self.finish_display_drag();
        }
    }

    /// Write the drag that is waiting, if any, as one `display.set`
    /// command: what the drag changed is taken back and the command makes
    /// the whole change, so it is in the Command line and is one undo step.
    pub(super) fn finish_display_drag(&mut self) {
        let Some(drag) = self.display_drag.take() else {
            return;
        };
        let Some(call) = drag_command(&mut self.automation.state, &drag) else {
            return;
        };
        if self.run_call(&call).is_err() {
            // The command refuses nothing a drag can give it; if it ever
            // does, the parts keep what was dragged.
            let _ = self
                .automation
                .state
                .set_display(&drag.ids, drag.change, None);
        }
    }

    /// The mode every part is drawn in, or each in its own
    /// (`display.global`).
    pub(super) fn set_global_display(&mut self, mode: Option<DisplayMode>) {
        let word = mode.map_or("own", crate::archive::mode_name);
        let _ = self.run_call(&Call::new("display.global").with("mode", word));
    }

    /// Hide these parts (`object.hide`).
    pub(super) fn hide_parts(&mut self, ids: &[ObjectId]) {
        if ids.is_empty() {
            self.status = tw(W::HideNeedsPart).to_owned();
            return;
        }
        let one = match ids {
            [id] => self
                .automation
                .state
                .station
                .object(*id)
                .map(|o| o.name.clone()),
            _ => None,
        };
        let call = Call::new("object.hide").with("objects", self.objects_arg(ids));
        if self.run_call(&call).is_ok() {
            self.status = match one {
                Some(name) => fill(te(E::CtxHidden), &[&name]),
                None => fill(tw(W::StatusHiddenMulti), &[&ids.len()]),
            };
        }
    }

    /// Show only these parts, with the robot and the work objects
    /// (`display.show-only`).
    pub(super) fn show_only_parts(&mut self, ids: &[ObjectId]) {
        if ids.is_empty() {
            return;
        }
        let one = match ids {
            [id] => self
                .automation
                .state
                .station
                .object(*id)
                .map(|o| o.name.clone()),
            _ => None,
        };
        let call = Call::new("display.show-only").with("objects", self.objects_arg(ids));
        if self.run_call(&call).is_ok()
            && let Some(name) = one
        {
            self.status = fill(te(E::CtxShownOnly), &[&name]);
        }
    }

    /// Show every part again (`object.show`).
    pub(super) fn show_everything(&mut self) {
        if self.run_call(&Call::new("object.show")).is_ok() {
            self.status = te(E::CtxShownAll).to_owned();
        }
    }

    /// After a command hid parts: what is hidden is no longer selected, and
    /// the focus follows.
    pub(super) fn after_hide(&mut self) {
        match self.focus {
            Focus::Object(id) => {
                let shown = self
                    .automation
                    .state
                    .station
                    .object(id)
                    .is_some_and(|o| o.display.visible);
                if !shown {
                    self.set_focus(Focus::None);
                }
            }
            Focus::Multi => self.apply_selection_sync(),
            _ => {}
        }
    }

    /// The global display modes as a list of choices under their title
    /// (the menu bar's View menu). Returns the one clicked.
    pub(super) fn display_modes_list(&self, ui: &mut egui::Ui) -> Option<Option<DisplayMode>> {
        let now = self.automation.state.station.global_mode;
        let mut chosen = None;
        ui.label(
            egui::RichText::new(tr(Text::PanelDisplayModes))
                .small()
                .color(ui.visuals().weak_text_color()),
        )
        .on_hover_text(tw(W::DisplayGlobalTip));
        for mode in GLOBAL_CHOICES {
            if ui
                .radio(now == mode, Self::global_display_label(mode))
                .clicked()
            {
                chosen = Some(mode);
                ui.close();
            }
        }
        chosen
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::api::{self, Ctx};
    use crate::hook::AppAutomation;
    use station_model::scene::{ObjectKind, Pose};

    /// Run a command the window built, as the window's `run_call` does.
    fn run(app: &mut AppAutomation, call: &Call) -> api::Outcome {
        let mut ctx = Ctx {
            app,
            settings: None,
        };
        api::run(&mut ctx, call).unwrap_or_else(|e| panic!("{}: {}", call.to_text(), e.message))
    }

    fn part(app: &mut AppAutomation, name: &str) -> ObjectId {
        app.state
            .station
            .add_object(name, ObjectKind::Part, Pose::IDENTITY, None)
            .unwrap()
    }

    fn hidden(app: &AppAutomation) -> Vec<ObjectId> {
        app.state
            .station
            .objects()
            .iter()
            .filter(|o| !o.display.visible)
            .map(|o| o.id)
            .collect()
    }

    #[test]
    fn the_visible_box_of_one_row_changes_that_part_only() {
        // What the Browser's Visible box sends for a row that is not
        // selected. Imported parts are named after their file, so two can
        // share a name, differ only in case, or have a comma in it: the
        // command must still mean the one row.
        let mut app = AppAutomation::new(AppState::demo());
        let demo_plate = app.state.object_by_name("Plate").unwrap();
        let rows = [
            // The same file imported twice, and once more in lower case
            // beside the demo's Plate.
            part(&mut app, "bracket"),
            part(&mut app, "bracket"),
            part(&mut app, "plate"),
            demo_plate,
            // A comma, a wildcard and the engine's own words as names.
            part(&mut app, "bracket, v2"),
            part(&mut app, "bracket*"),
            part(&mut app, "@all"),
            part(&mut app, "id:1"),
        ];
        assert_eq!(app.state.selected, None);
        assert!(app.state.selection.objects.is_empty());
        for id in rows {
            let steps = app.state.journal.undo_len();
            let call = display_call(&app.state, &[id], "visible", false);
            assert_eq!(
                call.get("objects"),
                Some(format!("id:{}", id.0).as_str()),
                "a name that is not this part's alone is not used"
            );
            run(&mut app, &call);
            assert_eq!(hidden(&app), [id], "{}", call.to_text());
            assert_eq!(app.state.journal.undo_len(), steps + 1);
            app.state.undo().unwrap();
            assert!(hidden(&app).is_empty());
            // Typed again from the Command line it is the same part.
            run(&mut app, &Call::parse(&call.to_text()).unwrap());
            assert_eq!(hidden(&app), [id], "{}", call.to_text());
            app.state.undo().unwrap();
        }

        // A name only one part has is written as the name.
        let table = app.state.object_by_name("Table").unwrap();
        let call = display_call(&app.state, &[table], "visible", false);
        assert_eq!(call.to_text(), "display.set objects=Table visible=false");
        run(&mut app, &call);
        assert_eq!(hidden(&app), [table]);
        app.state.undo().unwrap();

        // Exactly the selection is `@sel`; a part of it is not.
        app.state.selection.objects = vec![rows[0], table];
        let call = display_call(&app.state, &[table, rows[0]], "visible", false);
        assert_eq!(call.get("objects"), Some("@sel"));
        run(&mut app, &call);
        assert_eq!(hidden(&app), [table, rows[0]]);
        app.state.undo().unwrap();
        let call = display_call(&app.state, &[rows[1], table], "visible", false);
        assert_eq!(
            call.get("objects"),
            Some(format!("id:{},Table", rows[1].0).as_str())
        );
        run(&mut app, &call);
        assert_eq!(hidden(&app), [table, rows[1]]);
    }

    #[test]
    fn a_choice_the_focused_part_has_reaches_the_other_selected_parts() {
        // Properties shows the focused part's display but acts on every
        // selected part: Plate (shaded, focused) and Table (wireframe).
        let mut app = AppAutomation::new(AppState::demo());
        let plate = app.state.object_by_name("Plate").unwrap();
        let table = app.state.object_by_name("Table").unwrap();
        let both = [plate, table];
        app.state.selection.objects = both.to_vec();
        app.state
            .set_display(&[table], DisplayEdit::Mode(DisplayMode::Wireframe), None)
            .unwrap();
        let shared = shared_display(&app.state.station, &both);
        assert_eq!(shared.mode, None, "shown as mixed");
        assert_eq!(shared.visible, Some(true));
        // Picking the mode the focused part already has is sent …
        assert!(shared.mode_pick_changes(DisplayMode::Shaded));
        let word = crate::archive::mode_name(DisplayMode::Shaded);
        let call = display_call(&app.state, &both, "mode", word);
        run(&mut app, &call);
        let mode = |app: &AppAutomation, id| app.state.station.object(id).unwrap().display.mode;
        assert_eq!(mode(&app, plate), DisplayMode::Shaded);
        assert_eq!(mode(&app, table), DisplayMode::Shaded, "the other part");
        // … and once they all have it, only another mode is.
        let shared = shared_display(&app.state.station, &both);
        assert_eq!(shared.mode, Some(DisplayMode::Shaded));
        assert!(!shared.mode_pick_changes(DisplayMode::Shaded));
        assert!(shared.mode_pick_changes(DisplayMode::Points));

        // The Visible box: ticked when all are shown, half-ticked when
        // they differ, and then the first click shows them all.
        assert_eq!(shared.visible_box(), (true, false));
        app.state
            .set_display(&[table], DisplayEdit::Visible(false), None)
            .unwrap();
        let shared = shared_display(&app.state.station, &both);
        assert_eq!(shared.visible, None);
        let (mut tick, mixed) = shared.visible_box();
        assert!(mixed && !tick);
        tick = !tick; // the click
        let call = display_call(&app.state, &both, "visible", tick);
        run(&mut app, &call);
        assert!(hidden(&app).is_empty());
        app.state
            .set_display(&both, DisplayEdit::Visible(false), None)
            .unwrap();
        let shared = shared_display(&app.state.station, &both);
        assert_eq!(shared.visible_box(), (false, false));
        // No part: nothing shared.
        let none = shared_display(&app.state.station, &[]);
        assert_eq!((none.mode, none.visible), (None, None));
    }

    #[test]
    fn a_drag_ends_as_one_command_and_one_undo_step() {
        let mut app = AppAutomation::new(AppState::demo());
        let plate = app.state.object_by_name("Plate").unwrap();
        let table = app.state.object_by_name("Table").unwrap();
        let both = vec![plate, table];
        let opacity = |app: &AppAutomation, id| {
            let d = app.state.station.object(id).unwrap().display;
            d.opacity()
        };
        let steps = app.state.journal.undo_len();

        // The slider dragged over both parts; the pointer's release seals
        // the journal one value before the last.
        let key = merge_key(&both, &DisplayEdit::Opacity(0.0));
        let mut last = DisplayEdit::Opacity(1.0);
        for (value, sealed_before) in [(0.9_f32, false), (0.7, false), (0.4037, true)] {
            if sealed_before {
                app.state.journal.seal();
            }
            last = DisplayEdit::Opacity(value);
            app.state.set_display(&both, last, Some(key)).unwrap();
        }
        assert_eq!(opacity(&app, table), 0.4037, "the parts follow live");
        assert_eq!(app.state.journal.undo_len(), steps + 2);
        let drag = DisplayDrag {
            ids: both.clone(),
            change: last,
            key,
            generation: app.state.journal.generation(),
        };

        // The drag ends: what it did is taken back …
        let call = drag_command(&mut app.state, &drag).unwrap();
        assert_eq!(app.state.journal.undo_len(), steps);
        assert_eq!((opacity(&app, plate), opacity(&app, table)), (1.0, 1.0));
        // … and one command makes the whole change, as typed.
        assert_eq!(
            call.to_text(),
            "display.set objects=Plate,Table opacity=0.404"
        );
        let out = run(&mut app, &call);
        assert_eq!(out.message, "display of 2 parts: opacity 0.40");
        assert_eq!(app.state.journal.undo_len(), steps + 1, "one undo step");
        assert_eq!((opacity(&app, plate), opacity(&app, table)), (0.404, 0.404));
        assert!(app.state.is_dirty());
        app.state.undo().unwrap();
        assert_eq!((opacity(&app, plate), opacity(&app, table)), (1.0, 1.0));
        app.state.redo().unwrap();
        assert_eq!(opacity(&app, plate), 0.404);

        // Something else changed the station after the drag's last value
        // (an undo, another program's command): the drag stays as it is.
        let colour = |app: &AppAutomation| app.state.station.object(plate).unwrap().display.color;
        let dragged = Rgba([0.5, 0.25, 0.125, 1.0]);
        let change = DisplayEdit::Color(dragged);
        let key = merge_key(&[plate], &change);
        let before_drag = colour(&app);
        app.state.set_display(&[plate], change, Some(key)).unwrap();
        let drag = DisplayDrag {
            ids: vec![plate],
            change,
            key,
            generation: app.state.journal.generation(),
        };
        app.state
            .set_display(&[table], DisplayEdit::Mode(DisplayMode::Points), None)
            .unwrap();
        let steps = app.state.journal.undo_len();
        assert_eq!(drag_command(&mut app.state, &drag), None);
        assert_eq!(app.state.journal.undo_len(), steps);
        assert_eq!(colour(&app), dragged);
        // Also when the drag's step is the last one again.
        app.state.undo().unwrap();
        assert_eq!(drag_command(&mut app.state, &drag), None);
        assert_eq!(colour(&app), dragged);

        // A colour drag nothing came after: the command carries the colour
        // as sRGB hex, and sets the colour that hex names.
        let drag = DisplayDrag {
            generation: app.state.journal.generation(),
            ..drag
        };
        let call = drag_command(&mut app.state, &drag).unwrap();
        assert_eq!(colour(&app), before_drag);
        let hex = crate::render::plan::hex_from_linear([0.5, 0.25, 0.125]);
        assert_eq!(
            call.to_text(),
            format!("display.set objects=Plate color={hex}")
        );
        run(&mut app, &call);
        let Rgba([r, g, b, _]) = colour(&app);
        assert_eq!(
            crate::render::plan::srgb_from_linear([r, g, b]),
            crate::render::plan::srgb_from_linear([0.5, 0.25, 0.125])
        );

        // The mode and Visible are never dragged.
        assert_eq!(drag_arg(DisplayEdit::Visible(true)), None);
        assert_eq!(drag_arg(DisplayEdit::Mode(DisplayMode::Points)), None);
        assert_eq!(opacity_text(0.4), "0.4");
        assert_eq!(opacity_text(1.0), "1");
        assert_eq!(opacity_text(0.000_4), "0");
    }

    #[test]
    fn the_global_choices_are_as_set_then_every_mode() {
        assert_eq!(GLOBAL_CHOICES[0], None);
        let modes: Vec<DisplayMode> = GLOBAL_CHOICES.iter().flatten().copied().collect();
        assert_eq!(modes, DisplayMode::ALL);
    }

    #[test]
    fn a_drag_key_is_one_per_property_and_parts_and_no_number_fields_key() {
        let (a, b) = (ObjectId(1), ObjectId(2));
        let opacity = DisplayEdit::Opacity(0.5);
        // The same drag, whatever the value: one key.
        assert_eq!(
            merge_key(&[a, b], &opacity),
            merge_key(&[a, b], &DisplayEdit::Opacity(0.1))
        );
        // Another property or other parts: another key.
        let color = DisplayEdit::Color(station_model::scene::Rgba([0.0, 0.0, 0.0, 1.0]));
        assert_ne!(merge_key(&[a, b], &opacity), merge_key(&[a, b], &color));
        assert_ne!(merge_key(&[a, b], &opacity), merge_key(&[a], &opacity));
        assert_ne!(merge_key(&[a], &opacity), merge_key(&[b], &opacity));
        // Number fields merge on the object's id: never one of these.
        for key in [merge_key(&[a], &opacity), merge_key(&[], &opacity)] {
            assert!(key >= 1 << 63, "{key:#x}");
        }
    }
}
