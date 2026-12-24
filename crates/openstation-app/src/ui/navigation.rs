//! Turning, panning and zooming the 3D view with the mouse, in the mode
//! the user chose (Edit ▸ Preferences ▸ Mouse, or `settings.navigation`):
//! which buttons and keys do what, turning about the point under the
//! pointer (the part you look at stays put) and zooming toward it.

use super::{OpenStationApp, Tool};
use crate::i18n::{WorkText as W, tw};
use crate::settings::NavMode;
use eframe::egui;
use egui::PointerButton;
use glam::DVec2;

/// What a drag does to the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NavAct {
    /// Turn.
    Orbit,
    /// Slide.
    Pan,
    /// Zoom (drag up: in).
    Zoom,
}

/// What dragging with `button` and the keys `m` does in `mode`; `None`:
/// nothing (that button selects there).
#[must_use]
pub(super) fn drag_action(
    mode: NavMode,
    button: PointerButton,
    m: egui::Modifiers,
) -> Option<NavAct> {
    use NavAct::{Orbit, Pan, Zoom};
    use PointerButton::{Middle, Primary, Secondary};
    match mode {
        NavMode::Standard => match button {
            Primary if m.shift => Some(Pan),
            Primary if m.command => None,
            Primary => Some(Orbit),
            Secondary | Middle => Some(Pan),
            _ => None,
        },
        NavMode::CadMiddle => match button {
            Middle if m.command => Some(Pan),
            Middle if m.shift => Some(Zoom),
            Middle => Some(Orbit),
            _ => None,
        },
        NavMode::CtrlLeft => match button {
            Primary if m.command && m.shift => Some(Orbit),
            Primary if m.command => Some(Pan),
            Secondary if m.command => Some(Zoom),
            Middle => Some(Pan),
            _ => None,
        },
        NavMode::MiddleShift => match button {
            Middle if m.shift => Some(Pan),
            Middle if m.command => Some(Zoom),
            Middle => Some(Orbit),
            _ => None,
        },
        NavMode::AltButtons => match button {
            Primary if m.alt => Some(Orbit),
            Middle if m.alt => Some(Pan),
            Secondary if m.alt => Some(Zoom),
            Middle => Some(Pan),
            _ => None,
        },
    }
}

/// The button and keys that turn the view in `mode` with the Select tool
/// (what a scripted orbit presses): the first of the plain buttons, then
/// with Alt, then with Ctrl+Shift, that [`drag_action`] maps to a turn.
#[must_use]
pub(super) fn orbit_input(mode: NavMode) -> Option<(PointerButton, egui::Modifiers)> {
    let keys = [
        egui::Modifiers::NONE,
        egui::Modifiers::ALT,
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
    ];
    keys.into_iter().find_map(|m| {
        [
            PointerButton::Primary,
            PointerButton::Middle,
            PointerButton::Secondary,
        ]
        .into_iter()
        .find(|b| {
            drag_action(mode, *b, m) == Some(NavAct::Orbit)
                && !(*b == PointerButton::Primary && box_on_left(mode, m))
        })
        .map(|b| (b, m))
    })
}

/// A left-button drag with keys `m` draws a selection box (Select tool).
#[must_use]
pub(super) fn box_on_left(mode: NavMode, m: egui::Modifiers) -> bool {
    match mode {
        NavMode::Standard => m.command,
        NavMode::CtrlLeft => !m.command,
        NavMode::AltButtons => !m.alt,
        NavMode::CadMiddle | NavMode::MiddleShift => true,
    }
}

/// A mode's name in the lists.
#[must_use]
pub(super) fn mode_label(mode: NavMode) -> &'static str {
    tw(match mode {
        NavMode::Standard => W::NavStandard,
        NavMode::CadMiddle => W::NavCadMiddle,
        NavMode::CtrlLeft => W::NavCtrlLeft,
        NavMode::MiddleShift => W::NavMiddleShift,
        NavMode::AltButtons => W::NavAlt,
    })
}

/// What the buttons do, in a line (the 3D view's hint).
#[must_use]
pub(super) fn mode_hint(mode: NavMode) -> &'static str {
    tw(match mode {
        NavMode::Standard => W::NavHintStandard,
        NavMode::CadMiddle => W::NavHintCadMiddle,
        NavMode::CtrlLeft => W::NavHintCtrlLeft,
        NavMode::MiddleShift => W::NavHintMiddleShift,
        NavMode::AltButtons => W::NavHintAlt,
    })
}

impl OpenStationApp {
    /// Turn, pan and zoom from the pointer (unless the gizmo or a selection
    /// box has it).
    pub(super) fn navigate(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        rect: egui::Rect,
        vp: DVec2,
        taken: bool,
    ) {
        let mode = self.settings.nav();
        let (mods, press) = ui.input(|i| (i.modifiers, i.pointer.press_origin()));
        let drag = response.drag_delta();
        let local =
            |p: egui::Pos2| DVec2::new(f64::from(p.x - rect.min.x), f64::from(p.y - rect.min.y));
        let mut moved = false;
        if !taken {
            for button in [
                PointerButton::Primary,
                PointerButton::Secondary,
                PointerButton::Middle,
            ] {
                if !response.dragged_by(button) {
                    continue;
                }
                let act = if self.tool == Tool::BoxSelect {
                    // The left button draws the box; the others navigate
                    // (right turns in the standard mode, as before).
                    match (mode, button) {
                        (_, PointerButton::Primary) => None,
                        (NavMode::Standard, PointerButton::Secondary) if mods.shift => {
                            Some(NavAct::Pan)
                        }
                        (NavMode::Standard, PointerButton::Secondary) => Some(NavAct::Orbit),
                        _ => drag_action(mode, button, mods),
                    }
                } else {
                    drag_action(mode, button, mods)
                };
                match act {
                    Some(NavAct::Orbit) => {
                        // The pivot: the surface under the pointer where the
                        // drag began (else the view's centre).
                        if response.drag_started_by(button) {
                            self.orbit_pivot = None;
                            if self.settings.orbit_at_pointer()
                                && let Some(p) = press.filter(|p| rect.contains(*p))
                            {
                                let started = std::time::Instant::now();
                                self.orbit_pivot =
                                    self.automation.state.hit_at(local(p), vp).map(|h| h.point);
                                self.record_pick(started, "orbit pivot");
                            }
                        }
                        let (dy, dp) = (-f64::from(drag.x) * 0.01, f64::from(drag.y) * 0.01);
                        let cam = &mut self.automation.state.camera;
                        match self.orbit_pivot {
                            Some(pivot) => cam.orbit_about(pivot, dy, dp),
                            None => cam.orbit(dy, dp),
                        }
                        moved = true;
                    }
                    Some(NavAct::Pan) => {
                        self.automation.state.camera.pan(DVec2::new(
                            f64::from(drag.x) / vp.y,
                            -f64::from(drag.y) / vp.y,
                        ));
                        moved = true;
                    }
                    Some(NavAct::Zoom) => {
                        let factor = (f64::from(drag.y) * 0.005).exp();
                        let cam = &mut self.automation.state.camera;
                        match press.filter(|_| self.settings.zoom_at_pointer()) {
                            Some(p) => cam.zoom_at(factor, local(p), vp),
                            None => cam.zoom(factor),
                        }
                        moved = true;
                    }
                    None => {}
                }
                break;
            }
        }
        if !moved && !response.dragged() {
            self.orbit_pivot = None;
        }
        // The wheel zooms in every mode.
        if let Some(hover) = response.hover_pos() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                let sign = if self.settings.invert_zoom() {
                    1.0
                } else {
                    -1.0
                };
                let factor = f64::from(sign * scroll * 0.002).exp();
                let cam = &mut self.automation.state.camera;
                if self.settings.zoom_at_pointer() {
                    cam.zoom_at(factor, local(hover), vp);
                } else {
                    cam.zoom(factor);
                }
            }
        }
    }

    /// While turning about a point: a small mark on it.
    pub(super) fn pivot_overlay(&self, ui: &egui::Ui, rect: egui::Rect, vp: DVec2) {
        let Some(pivot) = self.orbit_pivot else {
            return;
        };
        let Some(p) = self.automation.state.camera.project(pivot, vp) else {
            return;
        };
        #[allow(clippy::cast_possible_truncation, reason = "screen coordinates")]
        let at = rect.min + egui::vec2(p.x as f32, p.y as f32);
        let painter = ui.painter_at(rect);
        let accent = ui.visuals().selection.bg_fill;
        painter.circle_stroke(at, 7.0, egui::Stroke::new(2.0, accent));
        painter.circle_filled(at, 2.5, accent);
    }

    /// The Preferences window's Mouse section.
    pub(super) fn navigation_prefs(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.strong(tw(W::NavPrefLabel));
        let mut mode = self.settings.nav();
        egui::ComboBox::from_id_salt("nav_mode")
            .selected_text(mode_label(mode))
            .width(300.0)
            .show_ui(ui, |ui| {
                for m in NavMode::ALL {
                    ui.selectable_value(&mut mode, m, mode_label(m))
                        .on_hover_text(mode_hint(m));
                }
            });
        ui.label(egui::RichText::new(mode_hint(mode)).small().weak());
        let mut orbit = self.settings.orbit_at_pointer();
        let mut zoom = self.settings.zoom_at_pointer();
        let mut invert = self.settings.invert_zoom();
        ui.checkbox(&mut orbit, tw(W::NavOrbitPointer))
            .on_hover_text(tw(W::NavOrbitPointerTip));
        ui.checkbox(&mut zoom, tw(W::NavZoomPointer));
        ui.checkbox(&mut invert, tw(W::NavInvertZoom));
        if (mode, orbit, zoom, invert)
            != (
                self.settings.nav(),
                self.settings.orbit_at_pointer(),
                self.settings.zoom_at_pointer(),
                self.settings.invert_zoom(),
            )
        {
            self.change_settings(ctx, |s| s.set_navigation(mode, orbit, zoom, invert));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_turns_pans_and_zooms_and_leaves_a_button_to_select() {
        let none = egui::Modifiers::NONE;
        let ctrl = egui::Modifiers::COMMAND;
        let shift = egui::Modifiers::SHIFT;
        let alt = egui::Modifiers::ALT;
        let cs = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        use PointerButton::{Middle, Primary, Secondary};
        let cases = [
            (NavMode::Standard, Primary, none, Some(NavAct::Orbit)),
            (NavMode::Standard, Secondary, none, Some(NavAct::Pan)),
            (NavMode::CadMiddle, Middle, none, Some(NavAct::Orbit)),
            (NavMode::CadMiddle, Middle, ctrl, Some(NavAct::Pan)),
            (NavMode::CadMiddle, Middle, shift, Some(NavAct::Zoom)),
            (NavMode::CadMiddle, Primary, none, None),
            (NavMode::CtrlLeft, Primary, cs, Some(NavAct::Orbit)),
            (NavMode::CtrlLeft, Primary, ctrl, Some(NavAct::Pan)),
            (NavMode::CtrlLeft, Secondary, ctrl, Some(NavAct::Zoom)),
            (NavMode::CtrlLeft, Primary, none, None),
            (NavMode::MiddleShift, Middle, shift, Some(NavAct::Pan)),
            (NavMode::MiddleShift, Middle, ctrl, Some(NavAct::Zoom)),
            (NavMode::AltButtons, Primary, alt, Some(NavAct::Orbit)),
            (NavMode::AltButtons, Secondary, alt, Some(NavAct::Zoom)),
        ];
        for (mode, b, m, want) in cases {
            assert_eq!(drag_action(mode, b, m), want, "{mode:?} {b:?} {m:?}");
        }
        // Where the left button does not navigate, it draws the box.
        assert!(box_on_left(NavMode::CadMiddle, none));
        assert!(box_on_left(NavMode::CtrlLeft, none));
        assert!(!box_on_left(NavMode::CtrlLeft, ctrl));
        assert!(box_on_left(NavMode::Standard, ctrl));
        assert!(!box_on_left(NavMode::Standard, none));
    }

    #[test]
    fn a_scripted_orbit_presses_what_turns_the_view_in_every_mode() {
        use PointerButton::{Middle, Primary};
        let cs = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        let cases = [
            (NavMode::Standard, Primary, egui::Modifiers::NONE),
            (NavMode::CadMiddle, Middle, egui::Modifiers::NONE),
            (NavMode::CtrlLeft, Primary, cs),
            (NavMode::MiddleShift, Middle, egui::Modifiers::NONE),
            (NavMode::AltButtons, Primary, egui::Modifiers::ALT),
        ];
        for (mode, button, keys) in cases {
            assert_eq!(orbit_input(mode), Some((button, keys)), "{mode:?}");
            assert_eq!(drag_action(mode, button, keys), Some(NavAct::Orbit));
        }
    }
}
