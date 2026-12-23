//! The Paste window (Ctrl+V, Edit ▸ Paste, a right-click menu's Paste):
//! what was copied — parts, targets, paths with their targets, moves, a
//! backup's targets or routine — placed where the user says: where it
//! was, from one frame onto another (a work object, part or target; the
//! new targets go into the work object), or moved by an offset in a
//! frame; a path's or moves' targets copied or shared. It remembers the
//! last answer, so the next paste is Ctrl+V, Enter. The paste runs as the
//! engine's `paste` command (one undo step).

use super::OpenStationApp;
use super::shell::fill;
use crate::align::FrameChoice;
use crate::api::Call;
use crate::i18n::{WorkText as W, tw};
use crate::state::AppState;
use eframe::egui;
use glam::DVec3;

/// Where a paste puts things.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Place {
    /// Where it was.
    #[default]
    Same,
    /// On frame `to` as it sat on frame `from`.
    Frames,
    /// Moved by an offset in a frame.
    Offset,
}

/// The window's state (kept between pastes).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PasteUi {
    /// The window is open.
    pub open: bool,
    /// Copies of a path's targets (else the same targets).
    pub new_targets: bool,
    /// Where it goes.
    pub place: Place,
    /// The frame it sat on.
    pub from: FrameChoice,
    /// The frame it goes onto.
    pub to: FrameChoice,
    /// The offset (mm) and turn (deg).
    pub d: DVec3,
    pub r: DVec3,
    /// The offset's axes.
    pub frame: FrameChoice,
}

impl Default for PasteUi {
    fn default() -> Self {
        Self {
            open: false,
            new_targets: true,
            place: Place::Same,
            from: FrameChoice::World,
            to: FrameChoice::World,
            d: DVec3::ZERO,
            r: DVec3::ZERO,
            frame: FrameChoice::World,
        }
    }
}

/// A frame as the engine names it (`world`, a work object, part or target).
fn frame_name(state: &AppState, f: FrameChoice) -> Option<String> {
    match f {
        FrameChoice::World => Some("world".to_owned()),
        FrameChoice::Object(id) => state.station.object(id).map(|o| o.name.clone()),
        FrameChoice::Target(id) => state
            .station
            .targets()
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.name.clone()),
        FrameChoice::CellTarget(i) => state
            .cell
            .as_ref()
            .and_then(|c| c.build.targets.get(i))
            .map(|t| t.name.clone()),
        FrameChoice::CellFrame(i) => state
            .cell
            .as_ref()
            .and_then(|c| c.build.frames.get(i))
            .map(|f| f.name.clone()),
        FrameChoice::Picked(_) | FrameChoice::RobotBase | FrameChoice::Tcp => None,
    }
}

/// A frame chooser (World, work objects, parts, targets).
fn frame_combo(ui: &mut egui::Ui, salt: &str, state: &AppState, value: &mut FrameChoice) {
    egui::ComboBox::from_id_salt(salt)
        .selected_text(state.frame_label(*value))
        .width(220.0)
        .show_ui(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    for f in state.frame_choices() {
                        let label = state.frame_label(f);
                        ui.selectable_value(value, f, label);
                    }
                });
        });
}

impl OpenStationApp {
    /// Open the Paste window for what was copied.
    pub(super) fn open_paste_window(&mut self) {
        self.paste_ui.open = true;
    }

    /// The Paste command this window's answer makes.
    fn paste_call(&self) -> Call {
        let state = &self.automation.state;
        let p = &self.paste_ui;
        let mut call = Call::new("paste");
        if self
            .automation
            .clip
            .as_ref()
            .is_some_and(crate::clipboard::Clip::has_targets_choice)
        {
            call = call.with("targets", if p.new_targets { "new" } else { "same" });
        }
        match p.place {
            Place::Same => {}
            Place::Frames => {
                if let (Some(from), Some(to)) = (frame_name(state, p.from), frame_name(state, p.to))
                {
                    call = call.with("from", from).with("to", to);
                }
            }
            Place::Offset => {
                let v = |x: DVec3| format!("{},{},{}", x.x, x.y, x.z);
                if p.d != DVec3::ZERO {
                    call = call.with("d", v(p.d));
                }
                if p.r != DVec3::ZERO {
                    call = call.with("r", v(p.r));
                }
                if let Some(f) = frame_name(state, p.frame)
                    && f != "world"
                {
                    call = call.with("frame", f);
                }
            }
        }
        // Where paths and lines go: the picked path.
        if let Some(cell) = state.cell.as_ref() {
            if let Some(r) = self
                .cell_ui
                .selected_routine_index()
                .and_then(|r| cell.build.routines.get(r))
            {
                call = call.with("path", &r.name);
            }
        } else if let Some(path) = self
            .paste_at_path()
            .and_then(|i| state.program.paths.get(i))
        {
            call = call.with("path", &path.name);
        }
        call
    }

    /// The window, while open.
    #[allow(clippy::too_many_lines)]
    pub(super) fn paste_window(&mut self, ctx: &egui::Context) {
        if !self.paste_ui.open {
            return;
        }
        let Some(clip) = self.automation.clip.clone() else {
            self.paste_ui.open = false;
            return;
        };
        let mut open = true;
        let mut go = false;
        let mut cancel = false;
        let same_station = clip.from == self.automation.state.uid;
        let targets_choice = clip.has_targets_choice()
            && (same_station || matches!(clip.body, crate::clipboard::ClipBody::Cell(_)));
        let mut p = self.paste_ui.clone();
        let state = &self.automation.state;
        egui::Window::new(fill(tw(W::PasteTitle), &[&clip.describe()]))
            .id(egui::Id::unique("paste_window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                ui.set_max_width(470.0);
                if targets_choice {
                    ui.label(egui::RichText::new(tw(W::PasteTargetsHead)).strong());
                    ui.radio_value(&mut p.new_targets, true, tw(W::DupNew))
                        .on_hover_text(tw(W::DupNewTip));
                    ui.radio_value(&mut p.new_targets, false, tw(W::DupSame))
                        .on_hover_text(tw(W::DupSameTip));
                    ui.add_space(6.0);
                }
                ui.label(egui::RichText::new(tw(W::PastePlaceHead)).strong());
                let can_move = !targets_choice || p.new_targets;
                ui.radio_value(&mut p.place, Place::Same, tw(W::PasteSame));
                ui.add_enabled_ui(can_move, |ui| {
                    ui.radio_value(&mut p.place, Place::Frames, tw(W::PasteFrames));
                    if p.place == Place::Frames {
                        egui::Grid::new("paste_frames")
                            .num_columns(2)
                            .spacing([8.0, 4.0])
                            .show(ui, |ui| {
                                ui.label(tw(W::PasteFrom));
                                frame_combo(ui, "paste_from", state, &mut p.from);
                                ui.end_row();
                                ui.label(tw(W::PasteTo));
                                frame_combo(ui, "paste_to", state, &mut p.to);
                                ui.end_row();
                            });
                        let tip = if state.cell.is_some() {
                            W::PasteFramesTipBackup
                        } else {
                            W::PasteFramesTip
                        };
                        ui.label(egui::RichText::new(tw(tip)).small().weak());
                    }
                    ui.radio_value(&mut p.place, Place::Offset, tw(W::PasteOffset));
                    if p.place == Place::Offset {
                        ui.horizontal(|ui| {
                            for (label, v) in
                                [("X", &mut p.d.x), ("Y", &mut p.d.y), ("Z", &mut p.d.z)]
                            {
                                ui.label(label);
                                ui.add(super::kit::num(v).speed(1.0).suffix(" mm"));
                            }
                        });
                        ui.horizontal(|ui| {
                            for (label, v) in
                                [("Rx", &mut p.r.x), ("Ry", &mut p.r.y), ("Rz", &mut p.r.z)]
                            {
                                ui.label(label);
                                ui.add(super::kit::num(v).speed(0.5).suffix("°"));
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(tw(W::PasteOffsetIn));
                            frame_combo(ui, "paste_frame", state, &mut p.frame);
                        });
                    }
                });
                if !can_move {
                    ui.label(egui::RichText::new(tw(W::PasteSharedStays)).small().weak());
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if super::kit::primary(ui, tw(W::PasteGo), true).clicked() {
                        go = true;
                    }
                    if ui.button(tw(W::DupCancel)).clicked() {
                        cancel = true;
                    }
                });
            });
        if targets_choice && !p.new_targets {
            p.place = Place::Same;
        }
        // Enter pastes, Escape closes (no text field has the keyboard).
        if !ctx.egui_wants_keyboard_input() {
            if ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
        }
        self.paste_ui = p;
        if go {
            self.paste_ui.open = false;
            let call = self.paste_call();
            self.run_calls(vec![call]);
            self.after_change();
        } else if cancel || !open {
            self.paste_ui.open = false;
        }
    }
}
