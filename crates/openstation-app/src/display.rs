//! How station objects are displayed: each object's display mode, whether
//! it is shown, its opacity and its colour, and the station's global mode.
//!
//! Every change to an object's display goes through
//! [`AppState::set_display_all`]: one undo step for all the objects it is
//! given, and unsaved work (these properties are saved in the station
//! file). The global mode ([`AppState::set_global_display`]) is a setting
//! of the view: it is saved with the station but is not an undo step and
//! does not make the station unsaved.
//!
//! The engine's `display.*`, `object.hide` and `object.show` commands and
//! the window's menus and Properties all end here. What a display state
//! draws is decided by [`crate::render::plan`].

use crate::i18n::{WorkText as W, tw};
use crate::journal::Step;
use crate::state::AppState;
use station_model::scene::{DisplayMode, DisplayProps, ObjectId, ObjectKind, Rgba};

/// One change to how an object is displayed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DisplayEdit {
    /// Draw it in this mode (unless the global mode overrides it).
    Mode(DisplayMode),
    /// Show it, or hide it.
    Visible(bool),
    /// Its opacity, 0 (invisible) to 1 (solid). A value outside that is
    /// refused, not clamped.
    Opacity(f32),
    /// Its colour, linear RGB with each channel 0 to 1 (the fourth channel
    /// is stored as given; what is drawn uses the opacity).
    Color(Rgba),
}

impl DisplayEdit {
    /// `props` with this change made.
    fn applied(self, mut props: DisplayProps) -> Result<DisplayProps, String> {
        match self {
            Self::Mode(mode) => props.mode = mode,
            Self::Visible(visible) => props.visible = visible,
            Self::Opacity(opacity) => {
                if !(0.0..=1.0).contains(&opacity) {
                    return Err(fill(W::DisplayBadOpacity, &opacity.to_string()));
                }
                props.set_opacity(opacity);
            }
            Self::Color(color) => {
                if let Some(bad) = color.0.iter().find(|c| !(0.0..=1.0).contains(*c)) {
                    return Err(fill(W::DisplayBadColor, &bad.to_string()));
                }
                props.color = color;
            }
        }
        Ok(props)
    }
}

/// A text with its one `{}` slot filled.
fn fill(key: W, value: &str) -> String {
    tw(key).replacen("{}", value, 1)
}

/// The kinds that stay shown when only some parts are: the robot with its
/// links and tool, and the work objects.
fn always_shown(kind: ObjectKind) -> bool {
    matches!(
        kind,
        ObjectKind::Robot | ObjectKind::RobotLink | ObjectKind::Tool | ObjectKind::WorkObject
    )
}

impl AppState {
    /// Change one display property of every object in `ids`, as one undo
    /// step ([`AppState::set_display_all`]).
    ///
    /// # Errors
    /// See [`AppState::set_display_all`].
    pub fn set_display(
        &mut self,
        ids: &[ObjectId],
        change: DisplayEdit,
        merge: Option<u64>,
    ) -> Result<usize, String> {
        self.set_display_all(ids, &[change], merge)
    }

    /// Make every change of `changes` to the display of every object in
    /// `ids`, as one undo step. Returns how many objects changed; objects
    /// that already look so are left alone, and when none changes nothing
    /// is recorded.
    ///
    /// `merge`: a key for a slider or colour being dragged. Calls with the
    /// same key fold into one undo step until the journal is sealed (the
    /// pointer released), as number fields do.
    ///
    /// # Errors
    /// A sentence when an object is not in the station, or a value cannot
    /// be used (an opacity or colour channel outside 0 to 1); nothing
    /// changes then.
    pub fn set_display_all(
        &mut self,
        ids: &[ObjectId],
        changes: &[DisplayEdit],
        merge: Option<u64>,
    ) -> Result<usize, String> {
        let mut planned: Vec<(ObjectId, DisplayProps, DisplayProps)> = Vec::new();
        for &id in ids {
            if planned.iter().any(|(seen, _, _)| *seen == id) {
                continue;
            }
            let before = self
                .station
                .object(id)
                .ok_or_else(|| tw(W::DisplayNoObject).to_owned())?
                .display;
            let mut after = before;
            for change in changes {
                after = change.applied(after)?;
            }
            planned.push((id, before, after));
        }
        let label_key = match changes {
            [DisplayEdit::Visible(false)] => W::JournalHide,
            [DisplayEdit::Visible(true)] => W::JournalShow,
            _ => W::JournalDisplay,
        };
        Ok(self.record_display(&planned, merge, |state, subjects| {
            fill(label_key, &state.named(subjects))
        }))
    }

    /// One object by its name, several by their number ("3 objects").
    fn named(&self, ids: &[ObjectId]) -> String {
        match ids {
            [one] => self
                .station
                .object(*one)
                .map(|o| o.name.clone())
                .unwrap_or_default(),
            many => fill(W::DisplayManyObjects, &many.len().to_string()),
        }
    }

    /// Apply planned display states (object, before, after) and record
    /// them as one undo step, labelled by `label` (given the objects the
    /// step covers). Returns how many objects changed; when none does,
    /// nothing is applied or recorded.
    fn record_display(
        &mut self,
        planned: &[(ObjectId, DisplayProps, DisplayProps)],
        merge: Option<u64>,
        label: impl FnOnce(&Self, &[ObjectId]) -> String,
    ) -> usize {
        let changed = planned
            .iter()
            .filter(|(_, before, after)| before != after)
            .count();
        if changed == 0 {
            return 0;
        }
        // The step holds what each changed object looked like. During a
        // drag it holds every object's first state, changed yet or not:
        // later calls of the drag fold into this step, and an object that
        // only changes then must still come back.
        let covered: Vec<&(ObjectId, DisplayProps, DisplayProps)> = planned
            .iter()
            .filter(|(_, before, after)| merge.is_some() || before != after)
            .collect();
        let subjects: Vec<ObjectId> = covered.iter().map(|(id, _, _)| *id).collect();
        let label = label(self, &subjects);
        let steps: Vec<Step> = covered
            .iter()
            .map(|(id, before, _)| Step::ObjectDisplay {
                id: *id,
                display: *before,
            })
            .collect();
        for (id, _, after) in planned {
            if let Some(obj) = self.station.object_mut(*id) {
                obj.display = *after;
            }
        }
        self.journal.record(Step::Batch(steps), label, merge);
        changed
    }

    /// Set the station's global display mode: every object is drawn in it,
    /// whatever its own mode (`None`: each in its own). A setting of the
    /// view, not an undo step. `false` when it was already so.
    pub fn set_global_display(&mut self, mode: Option<DisplayMode>) -> bool {
        let changed = self.station.global_mode != mode;
        self.station.global_mode = mode;
        changed
    }

    /// Hide one object (one undo step); it is no longer selected. Returns
    /// its name, or `None` when it is not in the station.
    pub fn hide_object(&mut self, id: ObjectId) -> Option<String> {
        let name = self.station.object(id)?.name.clone();
        self.hide_objects(&[id]);
        Some(name)
    }

    /// Hide several objects at once (one undo step); they are no longer
    /// selected. Returns how many were showing.
    pub fn hide_objects(&mut self, ids: &[ObjectId]) -> usize {
        let known: Vec<ObjectId> = ids
            .iter()
            .copied()
            .filter(|id| self.station.object(*id).is_some())
            .collect();
        // Every id is in the station and the value is valid: no error.
        let hidden = self
            .set_display(&known, DisplayEdit::Visible(false), None)
            .unwrap_or(0);
        for id in ids {
            if self.selected == Some(*id) {
                self.selected = None;
            }
            self.selection.objects.retain(|x| x != id);
        }
        hidden
    }

    /// Show only `ids` and what always stays shown — the robot with its
    /// links and tool, and the work objects — and hide every other object,
    /// as one undo step. Returns how many objects it hid.
    ///
    /// # Errors
    /// A sentence when `ids` is empty or names an object that is not in the
    /// station; nothing changes then.
    pub fn show_only(&mut self, ids: &[ObjectId]) -> Result<usize, String> {
        if ids.is_empty() {
            return Err(tw(W::DisplayShowOnlyNothing).to_owned());
        }
        if ids.iter().any(|id| self.station.object(*id).is_none()) {
            return Err(tw(W::DisplayNoObject).to_owned());
        }
        let planned: Vec<(ObjectId, DisplayProps, DisplayProps)> = self
            .station
            .objects()
            .iter()
            .map(|o| {
                let mut after = o.display;
                after.visible = ids.contains(&o.id) || always_shown(o.kind);
                (o.id, o.display, after)
            })
            .collect();
        let hidden = planned
            .iter()
            .filter(|(_, before, after)| before.visible && !after.visible)
            .count();
        // The label names what is shown, not what changed.
        self.record_display(&planned, None, |state, _| {
            fill(W::JournalShowOnly, &state.named(ids))
        });
        Ok(hidden)
    }

    /// Show every object again, as one undo step. Returns how many were
    /// hidden.
    pub fn show_all(&mut self) -> usize {
        let planned: Vec<(ObjectId, DisplayProps, DisplayProps)> = self
            .station
            .objects()
            .iter()
            .map(|o| {
                let mut after = o.display;
                after.visible = true;
                (o.id, o.display, after)
            })
            .collect();
        self.record_display(&planned, None, |_, _| tw(W::JournalShowAll).to_owned())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use viewport::camera::Ray;
    use viewport::pick;

    fn id(state: &AppState, name: &str) -> ObjectId {
        state.object_by_name(name).unwrap()
    }

    fn display(state: &AppState, name: &str) -> DisplayProps {
        state.station.object(id(state, name)).unwrap().display
    }

    #[test]
    fn display_change_is_one_undo_step_and_marks_unsaved() {
        let mut state = AppState::demo();
        let (plate, table) = (id(&state, "Plate"), id(&state, "Table"));
        let (plate_was, table_was) = (display(&state, "Plate"), display(&state, "Table"));
        assert!(!state.is_dirty());
        assert_eq!(state.journal.undo_len(), 0);

        // Two properties of two objects: one step.
        let changed = state
            .set_display_all(
                &[plate, table],
                &[
                    DisplayEdit::Mode(DisplayMode::Wireframe),
                    DisplayEdit::Opacity(0.5),
                ],
                None,
            )
            .unwrap();
        assert_eq!(changed, 2);
        assert_eq!(state.journal.undo_len(), 1);
        assert_eq!(state.journal.undo_label(), Some("Display of 2 objects"));
        assert!(state.is_dirty(), "a display change is unsaved work");
        for name in ["Plate", "Table"] {
            let d = display(&state, name);
            assert_eq!(d.mode, DisplayMode::Wireframe, "{name}");
            assert_eq!(d.opacity(), 0.5, "{name}");
        }
        // Each keeps what the change did not name.
        assert_eq!(display(&state, "Plate").color, plate_was.color);
        assert_eq!(display(&state, "Table").color, table_was.color);

        // One undo takes both back; one redo makes both again.
        state.undo().unwrap();
        assert_eq!(display(&state, "Plate"), plate_was);
        assert_eq!(display(&state, "Table"), table_was);
        assert_eq!(state.journal.undo_len(), 0);
        state.redo().unwrap();
        assert_eq!(display(&state, "Plate").mode, DisplayMode::Wireframe);
        assert_eq!(display(&state, "Table").opacity(), 0.5);

        // Saved, then one object's colour: unsaved again, labelled by name.
        state.mark_saved();
        assert!(!state.is_dirty());
        let red = Rgba([1.0, 0.0, 0.0, 1.0]);
        assert_eq!(
            state.set_display(&[plate], DisplayEdit::Color(red), None),
            Ok(1)
        );
        assert!(state.is_dirty());
        assert_eq!(state.journal.undo_label(), Some("Display of Plate"));
        assert_eq!(display(&state, "Plate").color, red);
        assert_eq!(display(&state, "Table").color, table_was.color);
    }

    #[test]
    fn unchanged_display_records_nothing() {
        let mut state = AppState::demo();
        let plate = id(&state, "Plate");
        let was = display(&state, "Plate");
        let generation = state.journal.generation();
        // The values the plate already has.
        for change in [
            DisplayEdit::Mode(was.mode),
            DisplayEdit::Visible(true),
            DisplayEdit::Opacity(was.opacity()),
            DisplayEdit::Color(was.color),
        ] {
            assert_eq!(
                state.set_display(&[plate], change, None),
                Ok(0),
                "{change:?}"
            );
        }
        assert_eq!(
            state.set_display(&[], DisplayEdit::Visible(false), None),
            Ok(0)
        );
        assert_eq!(state.journal.undo_len(), 0);
        assert_eq!(state.journal.generation(), generation);
        assert!(!state.is_dirty());
        assert_eq!(state.show_all(), 0);
        assert_eq!(state.journal.undo_len(), 0);

        // Of two objects only the one that differs is counted and undone.
        let table = id(&state, "Table");
        state
            .set_display(&[table], DisplayEdit::Mode(DisplayMode::Points), None)
            .unwrap();
        assert_eq!(
            state.set_display(
                &[plate, table, plate],
                DisplayEdit::Mode(DisplayMode::Points),
                None
            ),
            Ok(1)
        );
        assert_eq!(state.journal.undo_label(), Some("Display of Plate"));
        state.undo().unwrap();
        assert_eq!(display(&state, "Plate"), was);
        assert_eq!(display(&state, "Table").mode, DisplayMode::Points);
    }

    #[test]
    fn bad_values_and_missing_objects_change_nothing() {
        let mut state = AppState::demo();
        let (plate, table) = (id(&state, "Plate"), id(&state, "Table"));
        let before = (display(&state, "Plate"), display(&state, "Table"));
        for opacity in [-0.01_f32, 1.01, f32::NAN, f32::INFINITY] {
            let err = state
                .set_display(&[plate, table], DisplayEdit::Opacity(opacity), None)
                .unwrap_err();
            assert!(err.contains("between 0 and 1"), "{err}");
        }
        let err = state
            .set_display(
                &[plate],
                DisplayEdit::Color(Rgba([0.2, 1.5, 0.0, 1.0])),
                None,
            )
            .unwrap_err();
        assert!(err.contains("1.5"), "{err}");
        // A valid change with one object gone: the first is not changed
        // either.
        let err = state
            .set_display(
                &[plate, ObjectId(9999)],
                DisplayEdit::Mode(DisplayMode::Points),
                None,
            )
            .unwrap_err();
        assert!(err.contains("no longer in the station"), "{err}");
        // A valid first change followed by a bad one: neither is made.
        assert!(
            state
                .set_display_all(
                    &[plate],
                    &[
                        DisplayEdit::Mode(DisplayMode::Points),
                        DisplayEdit::Opacity(7.0)
                    ],
                    None
                )
                .is_err()
        );
        assert_eq!((display(&state, "Plate"), display(&state, "Table")), before);
        assert_eq!(state.journal.undo_len(), 0);
        assert!(!state.is_dirty());
        assert!(state.show_only(&[]).is_err());
        assert!(state.show_only(&[ObjectId(9999)]).is_err());
        assert_eq!(state.journal.undo_len(), 0);
    }

    #[test]
    fn opacity_drag_merges_until_sealed() {
        let mut state = AppState::demo();
        let (plate, table) = (id(&state, "Plate"), id(&state, "Table"));
        // The table starts where the drag first lands: unchanged by the
        // first call, changed by the later ones.
        state
            .set_display(&[table], DisplayEdit::Opacity(0.8), None)
            .unwrap();
        state.journal.seal();
        let table_was = display(&state, "Table");
        let plate_was = display(&state, "Plate");
        let steps = state.journal.undo_len();

        // A slider dragged through three values over both objects.
        const KEY: u64 = 0xD15B_0000_0000_0001;
        for opacity in [0.8_f32, 0.6, 0.4] {
            state
                .set_display(&[plate, table], DisplayEdit::Opacity(opacity), Some(KEY))
                .unwrap();
        }
        assert_eq!(state.journal.undo_len(), steps + 1, "one step for the drag");
        assert_eq!(display(&state, "Plate").opacity(), 0.4);
        assert_eq!(display(&state, "Table").opacity(), 0.4);

        // Released: the next change is a step of its own.
        state.journal.seal();
        state
            .set_display(&[plate, table], DisplayEdit::Opacity(0.2), Some(KEY))
            .unwrap();
        assert_eq!(state.journal.undo_len(), steps + 2);

        // Undo walks back one drag at a time, to each object's first state.
        state.undo().unwrap();
        assert_eq!(display(&state, "Plate").opacity(), 0.4);
        assert_eq!(display(&state, "Table").opacity(), 0.4);
        state.undo().unwrap();
        assert_eq!(display(&state, "Plate"), plate_was);
        assert_eq!(
            display(&state, "Table"),
            table_was,
            "the object the drag's first value did not change comes back too"
        );
        // And forward again.
        state.redo().unwrap();
        assert_eq!(display(&state, "Plate").opacity(), 0.4);
        assert_eq!(display(&state, "Table").opacity(), 0.4);
    }

    #[test]
    fn show_only_keeps_robot_and_work_objects() {
        let mut state = AppState::demo();
        let (plate, table) = (id(&state, "Plate"), id(&state, "Table"));
        let shown = |s: &AppState, name: &str| display(s, name).visible;
        let ray = Ray {
            origin: glam::DVec3::new(1600.0, 0.0, 2000.0),
            dir: glam::DVec3::NEG_Z,
        };
        let picked = |s: &AppState| pick::pick(&s.station, ray).map(|h| h.object);
        assert_eq!(picked(&state), Some(plate));
        // A hidden work object and robot link come back with Show only.
        let link = id(&state, "IRB4600_link3");
        let wobj = id(&state, "wobj_plate");
        state.hide_objects(&[link, wobj]);
        let steps = state.journal.undo_len();

        // Show only the table: the plate goes, the robot and frames stay.
        assert_eq!(state.show_only(&[table]), Ok(1));
        assert_eq!(state.journal.undo_len(), steps + 1, "one undo step");
        assert_eq!(state.journal.undo_label(), Some("Show only Table"));
        assert!(shown(&state, "Table"));
        assert!(!shown(&state, "Plate"));
        for name in [
            "IRB4600",
            "IRB4600_link1",
            "IRB4600_link3",
            "IRB4600_link6",
            "wobj_plate",
        ] {
            assert!(shown(&state, name), "{name} stays shown");
        }
        // Picking goes through what is hidden.
        assert_eq!(picked(&state), Some(table));
        // Again: nothing to do, nothing recorded.
        assert_eq!(state.show_only(&[table]), Ok(0));
        assert_eq!(state.journal.undo_len(), steps + 1);

        // One undo brings the plate back and hides the link and the frame
        // again, as they were.
        state.undo().unwrap();
        assert!(shown(&state, "Plate"));
        assert!(!shown(&state, "IRB4600_link3"));
        assert!(!shown(&state, "wobj_plate"));
        state.redo().unwrap();
        assert!(!shown(&state, "Plate"));

        // Several parts at once: both stay.
        assert_eq!(state.show_only(&[table, plate]), Ok(0));
        assert!(shown(&state, "Plate") && shown(&state, "Table"));
        assert_eq!(state.journal.undo_label(), Some("Show only 2 objects"));
    }

    #[test]
    fn hide_and_show_all_are_undo_steps_and_hiding_deselects() {
        let mut state = AppState::demo();
        let (plate, table) = (id(&state, "Plate"), id(&state, "Table"));
        let shown = |s: &AppState, name: &str| display(s, name).visible;

        // Hide the selected table: nothing selected any more.
        state.selected = Some(table);
        state.selection.objects = vec![table, plate];
        assert_eq!(state.hide_object(table).as_deref(), Some("Table"));
        assert_eq!(state.selected, None);
        assert_eq!(state.selection.objects, vec![plate]);
        assert!(!shown(&state, "Table"));
        assert_eq!(state.journal.undo_label(), Some("Hide Table"));
        assert!(state.is_dirty());
        assert_eq!(state.hide_object(ObjectId(9999)), None);

        // Hiding both: only the plate was showing.
        assert_eq!(state.hide_objects(&[table, plate]), 1);
        assert!(state.selection.objects.is_empty());
        assert_eq!(state.journal.undo_len(), 2);

        // Show everything: one step for both.
        assert_eq!(state.show_all(), 2);
        assert!(shown(&state, "Plate") && shown(&state, "Table"));
        assert_eq!(state.journal.undo_len(), 3);
        assert_eq!(state.journal.undo_label(), Some("Show everything"));
        assert_eq!(state.show_all(), 0);
        assert_eq!(state.journal.undo_len(), 3);
        state.undo().unwrap();
        assert!(!shown(&state, "Plate") && !shown(&state, "Table"));
        state.undo().unwrap();
        assert!(shown(&state, "Plate") && !shown(&state, "Table"));
        state.undo().unwrap();
        assert!(shown(&state, "Table"));
        assert!(state.undo().is_err());
    }

    #[test]
    fn the_global_mode_is_a_view_setting_not_an_undo_step() {
        let mut state = AppState::demo();
        let plate = id(&state, "Plate");
        let own = display(&state, "Plate").mode;
        assert!(state.set_global_display(Some(DisplayMode::Wireframe)));
        assert!(!state.set_global_display(Some(DisplayMode::Wireframe)));
        assert_eq!(
            state.station.effective_mode(plate),
            Some(DisplayMode::Wireframe)
        );
        assert_eq!(display(&state, "Plate").mode, own, "its own mode is kept");
        assert_eq!(state.journal.undo_len(), 0);
        assert!(!state.is_dirty());
        assert!(state.undo().is_err());
        assert!(state.set_global_display(None));
        assert_eq!(state.station.effective_mode(plate), Some(own));
    }
}
