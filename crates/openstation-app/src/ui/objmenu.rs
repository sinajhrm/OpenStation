//! One right-click menu per kind of thing — path, move, target, work
//! object, part, module — with everything that kind can do, in the same
//! order wherever the thing is clicked: the station's tree, a backup's
//! tree, the Browser, the 3D view. A menu opened on something that is part
//! of the selection acts on everything of its kind that is selected.
//!
//! Each menu returns what was chosen ([`MenuAct`]); the window runs it
//! ([`OpenStationApp::run_menu`]) — edits as commands of the engine
//! (shown in the Command line), windows opened on what the menu was for.

use super::OpenStationApp;
use super::shell::Command;
use crate::api::Call;
use crate::i18n::{CellText as C, Text, WorkText as W, tc, tr, tw};
use crate::paths::fill;
use crate::selection::SelKey;
use eframe::egui;
use station_model::scene::ObjectId;

/// What a menu asks for.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum MenuAct {
    /// An edit, as a command of the engine.
    Call(Call),
    /// A window command on what the menu was for (cut, copy, paste,
    /// duplicate, export, work object from 3 points).
    Window(Command),
    /// Simulate a path (a backup's routine).
    Simulate(usize),
    /// Duplicate these paths: ask whether with new targets or the same.
    Duplicate(Vec<String>),
    /// Select these and open the Move window on them.
    Move(Vec<SelKey>),
    /// Select these and open the Move window's Align tab on them.
    Align(Vec<SelKey>),
    /// Repeat path (nest) for this path.
    Repeat(usize),
    /// The orientation optimizer on this path.
    Optimize(usize),
    /// Auto-configure this backup routine.
    AutoConf(usize),
    /// The station's reach and configuration check.
    Reach,
    /// Rename these (the Rename window: one name, or many from a
    /// template).
    Rename(Vec<String>),
    /// Rename the targets of these paths, or of these moves (`Path:3`).
    RenameTargets(Vec<String>),
    /// Earlier / later in main (a station path).
    PathUp(usize),
    PathDown(usize),
    /// The robot to this target.
    RobotTo(SelKey),
    /// A backup target's configurations (its Properties).
    Configurations(usize),
    /// A new target in this work object (`None`: the world).
    CreateTarget(Option<ObjectId>),
    /// Program a plate from this part.
    Plate(ObjectId),
    /// Paths from edges (the Edges tool).
    Edges,
    /// Open a backup module in the RAPID editor.
    OpenModule(usize),
    /// Frame these in the view.
    Fit(Vec<SelKey>),
    /// Delete these paths: ask about their calls and targets first.
    DeletePaths(Vec<String>),
    /// Delete these targets: ask about the moves that use them first.
    DeleteTargets(Vec<String>),
}

/// What a path menu is for.
pub(super) struct PathMenu<'a> {
    /// The path (a backup's routine index with a backup open).
    pub index: usize,
    /// The names of the paths it acts on: the selected ones when this one
    /// is selected, else this one.
    pub names: Vec<String>,
    /// Their keys, for the Move window.
    pub keys: Vec<SelKey>,
    /// This path's moves.
    pub moves: usize,
    /// A backup's routine.
    pub backup: bool,
    /// It can run on its own (no parameters).
    pub runnable: bool,
    /// Called from main (a station path).
    pub in_main: Option<bool>,
    /// Speed data offered (the program's own first).
    pub speeds: &'a [String],
    /// Zone data offered.
    pub zones: &'a [String],
}

fn list(names: &[String]) -> String {
    names.join(",")
}

fn all_moves(names: &[String]) -> String {
    names
        .iter()
        .map(|n| format!("{n}:*"))
        .collect::<Vec<_>>()
        .join(",")
}

/// A heading line in a menu: what it acts on.
fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).small().weak());
}

fn data_menu(
    ui: &mut egui::Ui,
    title: &str,
    options: &[String],
    current: Option<&str>,
    out: &mut Option<String>,
) {
    ui.menu_button(title, |ui| {
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .show(ui, |ui| {
                for o in options {
                    if ui.radio(current == Some(o.as_str()), o).clicked() {
                        *out = Some(o.clone());
                        ui.close();
                    }
                }
            });
    });
}

fn kind_menu(ui: &mut egui::Ui, title: &str, out: &mut Option<&'static str>) {
    ui.menu_button(title, |ui| {
        for (k, word) in [("j", "MoveJ"), ("l", "MoveL")] {
            if ui.button(word).clicked() {
                *out = Some(k);
                ui.close();
            }
        }
    });
}

/// Everything a path (or a backup's routine) can do.
pub(super) fn path_menu(ui: &mut egui::Ui, p: &PathMenu<'_>) -> Option<MenuAct> {
    let mut act = None;
    let several = p.names.len() > 1;
    if several {
        heading(ui, &fill(tw(W::MenuForPaths), &[&p.names.len()]));
    }
    if ui
        .add_enabled(
            p.runnable && !several,
            egui::Button::new(tw(W::SimulatePath)),
        )
        .clicked()
    {
        act = Some(MenuAct::Simulate(p.index));
    }
    ui.separator();
    // The moves of the path(s), all at once.
    let (mut speed, mut zone, mut kind) = (None, None, None);
    data_menu(ui, tw(W::SpeedForAll), p.speeds, None, &mut speed);
    data_menu(ui, tw(W::ZoneForAll), p.zones, None, &mut zone);
    kind_menu(ui, tw(W::MenuTypeForAll), &mut kind);
    let moves = all_moves(&p.names);
    if let Some(s) = speed {
        act = Some(MenuAct::Call(
            Call::new("moves.set")
                .with("moves", &moves)
                .with("speed", s),
        ));
    }
    if let Some(z) = zone {
        act = Some(MenuAct::Call(
            Call::new("moves.set").with("moves", &moves).with("zone", z),
        ));
    }
    if let Some(k) = kind {
        act = Some(MenuAct::Call(
            Call::new("moves.set").with("moves", &moves).with("kind", k),
        ));
    }
    ui.separator();
    // Where it goes.
    if ui.button(tw(W::MoveWinOpen)).clicked() {
        act = Some(MenuAct::Move(p.keys.clone()));
    }
    if ui
        .add_enabled(p.moves > 0, egui::Button::new(tw(W::MenuAlign)))
        .clicked()
    {
        act = Some(MenuAct::Align(p.keys.clone()));
    }
    if ui
        .add_enabled(p.moves >= 2, egui::Button::new(tw(W::ReversePath)))
        .clicked()
    {
        act = Some(MenuAct::Call(
            Call::new("path.reverse").with("paths", list(&p.names)),
        ));
    }
    if ui
        .add_enabled(
            p.moves > 0 && !several,
            egui::Button::new(tw(W::PatternMenu)),
        )
        .clicked()
    {
        act = Some(MenuAct::Repeat(p.index));
    }
    if !p.backup
        && ui
            .add_enabled(p.moves >= 2, egui::Button::new(tw(W::BtnOrientAlongPath)))
            .on_hover_text(tw(W::BtnOrientAlongPathTip))
            .clicked()
    {
        act = Some(MenuAct::Call(
            Call::new("path.orient").with("paths", list(&p.names)),
        ));
    }
    // What it uses.
    if ui
        .add_enabled(p.moves > 0, egui::Button::new(tw(W::MenuSelectTargets)))
        .on_hover_text(tw(W::MenuSelectTargetsTip))
        .clicked()
    {
        let refs: Vec<String> = p.names.iter().map(|n| format!("path:{n}")).collect();
        act = Some(MenuAct::Call(
            Call::new("select").with("targets", refs.join(",")),
        ));
    }
    ui.separator();
    // How the robot gets through it.
    if p.backup {
        if ui
            .add_enabled(
                p.moves > 0 && !several,
                egui::Button::new(tc(C::MenuAutoConf)),
            )
            .clicked()
        {
            act = Some(MenuAct::AutoConf(p.index));
        }
    } else if ui
        .button(tw(W::BtnReach))
        .on_hover_text(tw(W::BtnReachTip))
        .clicked()
    {
        act = Some(MenuAct::Reach);
    }
    if ui
        .add_enabled(p.moves > 0 && !several, egui::Button::new(tw(W::OptMenu)))
        .clicked()
    {
        act = Some(MenuAct::Optimize(p.index));
    }
    if let Some(on) = p.in_main {
        let mut main = on;
        if ui.checkbox(&mut main, tw(W::CalledFromMain)).changed() {
            act = Some(MenuAct::Call(
                Call::new("path.main")
                    .with("paths", list(&p.names))
                    .with("on", main),
            ));
        }
    }
    ui.separator();
    for (cmd, label) in clip_items() {
        if cmd == Command::Duplicate {
            if ui.button(tw(W::MenuDuplicatePath)).clicked() {
                act = Some(MenuAct::Duplicate(p.names.clone()));
            }
        } else if ui.button(label).clicked() {
            act = Some(MenuAct::Window(cmd));
        }
    }
    ui.separator();
    if ui.button(rename_label(p.names.len())).clicked() {
        act = Some(MenuAct::Rename(p.names.clone()));
    }
    if ui
        .add_enabled(
            p.moves > 0 || several,
            egui::Button::new(tw(W::RenameTargetsMenu)),
        )
        .on_hover_text(tw(W::RenameTargetsTip))
        .clicked()
    {
        act = Some(MenuAct::RenameTargets(p.names.clone()));
    }
    if !p.backup {
        if ui
            .add_enabled(!several, egui::Button::new(tw(W::PathUp)))
            .clicked()
        {
            act = Some(MenuAct::PathUp(p.index));
        }
        if ui
            .add_enabled(!several, egui::Button::new(tw(W::PathDown)))
            .clicked()
        {
            act = Some(MenuAct::PathDown(p.index));
        }
    }
    ui.separator();
    if ui.button(tw(W::MenuDeletePathAsk)).clicked() {
        act = Some(MenuAct::DeletePaths(p.names.clone()));
    }
    act
}

/// What a move menu is for.
pub(super) struct MoveMenu<'a> {
    /// The moves it acts on (`Path:3` each): the selected ones when this
    /// one is selected, else this one.
    pub refs: Vec<String>,
    /// This move's speed, zone and target key.
    pub speed: &'a str,
    pub zone: &'a str,
    pub target: Option<SelKey>,
    /// Speed and zone data offered.
    pub speeds: &'a [String],
    pub zones: &'a [String],
}

/// The engine part of a move's menu (speed, zone, type of every move it
/// acts on; the robot to its target); the tree adds its own reorder,
/// join and delete items after it.
pub(super) fn move_menu(ui: &mut egui::Ui, m: &MoveMenu<'_>) -> Option<MenuAct> {
    let mut act = None;
    let several = m.refs.len() > 1;
    if several {
        heading(ui, &fill(tw(W::MenuForMoves), &[&m.refs.len()]));
    }
    let moves = m.refs.join(",");
    let (mut speed, mut zone, mut kind) = (None, None, None);
    let current = |v: &str| (!several).then_some(v.to_owned());
    data_menu(
        ui,
        &fill(
            tw(W::TreeMoveSpeed),
            &[&if several { "…" } else { m.speed }],
        ),
        m.speeds,
        current(m.speed).as_deref(),
        &mut speed,
    );
    data_menu(
        ui,
        &fill(tw(W::TreeMoveZone), &[&if several { "…" } else { m.zone }]),
        m.zones,
        current(m.zone).as_deref(),
        &mut zone,
    );
    kind_menu(ui, tw(W::TreeMoveType), &mut kind);
    if let Some(s) = speed {
        act = Some(MenuAct::Call(
            Call::new("moves.set")
                .with("moves", &moves)
                .with("speed", s),
        ));
    }
    if let Some(z) = zone {
        act = Some(MenuAct::Call(
            Call::new("moves.set").with("moves", &moves).with("zone", z),
        ));
    }
    if let Some(k) = kind {
        act = Some(MenuAct::Call(
            Call::new("moves.set").with("moves", &moves).with("kind", k),
        ));
    }
    if let Some(t) = m.target
        && !several
        && ui.button(tr(Text::JogMoveToTarget)).clicked()
    {
        act = Some(MenuAct::RobotTo(t));
    }
    ui.separator();
    for (cmd, label) in clip_items() {
        if ui.button(label).clicked() {
            act = Some(MenuAct::Window(cmd));
        }
    }
    ui.separator();
    // A move is renamed by its target's name.
    if ui
        .add_enabled(
            m.target.is_some() || several,
            egui::Button::new(if several {
                fill(tw(W::RenameMovesTargets), &[&m.refs.len()])
            } else {
                tw(W::RenameMoveTarget).to_owned()
            }),
        )
        .clicked()
    {
        act = Some(MenuAct::Rename(m.refs.clone()));
    }
    act
}

/// "Rename…", or "Rename 3…" for several.
fn rename_label(n: usize) -> String {
    if n > 1 {
        fill(tw(W::RenameMenuMany), &[&n])
    } else {
        tw(W::RenameMenu).to_owned()
    }
}

/// What a target menu is for.
pub(super) struct TargetMenu {
    /// The names of the targets it acts on.
    pub names: Vec<String>,
    /// Their keys, for the Move window.
    pub keys: Vec<SelKey>,
    /// This target's key.
    pub key: SelKey,
    /// The paths it can be added to: (name, a station path).
    pub add_to: Option<String>,
    /// Moves that use it (deleting is refused when any do).
    pub used: usize,
    /// A backup's target.
    pub backup: bool,
}

/// Everything a target can do.
pub(super) fn target_menu(ui: &mut egui::Ui, t: &TargetMenu) -> Option<MenuAct> {
    let mut act = None;
    let several = t.names.len() > 1;
    if several {
        heading(ui, &fill(tw(W::MenuForTargets), &[&t.names.len()]));
    }
    let names = list(&t.names);
    if ui.button(tw(W::MoveWinOpen)).clicked() {
        act = Some(MenuAct::Move(t.keys.clone()));
    }
    if ui.button(tw(W::MenuAlign)).clicked() {
        act = Some(MenuAct::Align(t.keys.clone()));
    }
    // About the tool's own axes.
    if ui.button(tw(W::BtnFlipZ)).clicked() {
        act = Some(MenuAct::Call(
            Call::new("target.flip").with("targets", &names),
        ));
    }
    ui.menu_button(tw(W::BtnSpinZ), |ui| {
        for d in [90.0, -90.0, 180.0, 45.0, -45.0] {
            if ui.button(format!("{d:+.0}°")).clicked() {
                act = Some(MenuAct::Call(
                    Call::new("target.spin")
                        .with("targets", &names)
                        .with("deg", d),
                ));
                ui.close();
            }
        }
    });
    ui.menu_button(tw(W::MenuAlongToolZ), |ui| {
        for mm in [-50.0, -10.0, -1.0, 1.0, 10.0, 50.0] {
            if ui.button(format!("{mm:+.0} mm")).clicked() {
                act = Some(MenuAct::Call(
                    Call::new("target.standoff")
                        .with("targets", &names)
                        .with("mm", mm),
                ));
                ui.close();
            }
        }
    });
    ui.separator();
    // What uses it.
    let using: Vec<String> = t.names.iter().map(|n| format!("using:{n}")).collect();
    if ui
        .add_enabled(
            t.used > 0 || several,
            egui::Button::new(tw(W::MenuSelectPathsUsing)),
        )
        .clicked()
    {
        act = Some(MenuAct::Call(
            Call::new("select").with("paths", using.join(",")),
        ));
    }
    if ui
        .add_enabled(
            t.used > 0 || several,
            egui::Button::new(tw(W::MenuSelectMovesUsing)),
        )
        .clicked()
    {
        act = Some(MenuAct::Call(
            Call::new("select").with("moves", using.join(",")),
        ));
    }
    ui.separator();
    if !several && ui.button(tr(Text::JogMoveToTarget)).clicked() {
        act = Some(MenuAct::RobotTo(t.key));
    }
    if t.backup {
        if !several
            && let SelKey::CellTarget(i) = t.key
            && ui.button(tw(W::MenuConfigurations)).clicked()
        {
            act = Some(MenuAct::Configurations(i));
        }
    } else {
        if let Some(path) = &t.add_to {
            for (k, word) in [("j", "MoveJ"), ("l", "MoveL")] {
                if ui
                    .add_enabled(
                        !several,
                        egui::Button::new(fill(tw(W::AddToPath), &[&word, path])),
                    )
                    .clicked()
                    && let Some(n) = t.names.first()
                {
                    act = Some(MenuAct::Call(
                        Call::new("path.add")
                            .with("path", path)
                            .with("target", n)
                            .with("kind", k),
                    ));
                }
            }
        }
        if several && ui.button(tw(W::BtnCreatePathFromTargets)).clicked() {
            act = Some(MenuAct::Call(
                Call::new("path.from-targets")
                    .with("targets", &names)
                    .with("nearest", true),
            ));
        }
        if ui
            .button(tw(W::BtnReach))
            .on_hover_text(tw(W::BtnReachTip))
            .clicked()
        {
            act = Some(MenuAct::Reach);
        }
    }
    ui.separator();
    for (cmd, label) in clip_items() {
        if cmd != Command::Paste && ui.button(label).clicked() {
            act = Some(MenuAct::Window(cmd));
        }
    }
    ui.separator();
    if ui.button(rename_label(t.names.len())).clicked() {
        act = Some(MenuAct::Rename(t.names.clone()));
    }
    if ui
        .button(tw(W::MenuDeleteTargetAsk))
        .on_hover_text(tw(W::MenuDeleteTargetTip))
        .clicked()
    {
        act = Some(MenuAct::DeleteTargets(t.names.clone()));
    }
    act
}

/// Everything a work object can do (`id`: the station's; `None` with a
/// backup's).
pub(super) fn wobj_menu(
    ui: &mut egui::Ui,
    key: Option<SelKey>,
    station: Option<ObjectId>,
    name: &str,
) -> Option<MenuAct> {
    let mut act = None;
    // A station work object moves in the Move window (a backup's with the
    // gizmo, or its frame in Properties).
    if let Some(key) = key {
        if ui.button(tw(W::MoveWinOpen)).clicked() {
            act = Some(MenuAct::Move(vec![key]));
        }
        if ui.button(tw(W::MenuAlign)).clicked() {
            act = Some(MenuAct::Align(vec![key]));
        }
        ui.separator();
    }
    if let Some(id) = station
        && ui.button(tw(W::CreateTargetMenu)).clicked()
    {
        act = Some(MenuAct::CreateTarget(Some(id)));
    }
    if ui.button(tw(W::MenuTargetsOfWobj)).clicked() {
        act = Some(MenuAct::Call(
            Call::new("select").with("targets", format!("wobj:{name}")),
        ));
    }
    if ui.button(tw(W::Frame3Menu)).clicked() {
        act = Some(MenuAct::Window(Command::WorkObject3));
    }
    if ui.button(tw(W::RenameMenu)).clicked() {
        act = Some(MenuAct::Rename(vec![name.to_owned()]));
    }
    if ui.button(tw(W::RenameWobjTargets)).clicked() {
        act = Some(MenuAct::Rename(vec![format!("wobj:{name}")]));
    }
    if station.is_some() {
        ui.separator();
        if ui.button(tw(W::MenuDeleteObject)).clicked() {
            act = Some(MenuAct::Call(
                Call::new("object.delete").with("objects", name),
            ));
        }
    }
    act
}

/// Everything a part can do.
pub(super) fn part_menu(
    ui: &mut egui::Ui,
    keys: &[SelKey],
    names: &[String],
    id: ObjectId,
) -> Option<MenuAct> {
    let mut act = None;
    let several = names.len() > 1;
    if several {
        heading(ui, &fill(tw(W::MenuForParts), &[&names.len()]));
    }
    if ui.button(tw(W::MoveWinOpen)).clicked() {
        act = Some(MenuAct::Move(keys.to_vec()));
    }
    if ui.button(tw(W::MenuAlign)).clicked() {
        act = Some(MenuAct::Align(keys.to_vec()));
    }
    if ui.button(tw(W::MenuFit)).clicked() {
        act = Some(MenuAct::Fit(keys.to_vec()));
    }
    ui.separator();
    if !several && ui.button(tw(W::MenuPlate)).clicked() {
        act = Some(MenuAct::Plate(id));
    }
    if ui.button(tw(W::PathFromEdgesMenu)).clicked() {
        act = Some(MenuAct::Edges);
    }
    ui.separator();
    if ui.button(tw(W::BtnExportGeometry)).clicked() {
        act = Some(MenuAct::Window(Command::ExportGeometry));
    }
    for (cmd, label) in clip_items() {
        if cmd != Command::Paste && ui.button(label).clicked() {
            act = Some(MenuAct::Window(cmd));
        }
    }
    ui.separator();
    if ui.button(rename_label(names.len())).clicked() {
        act = Some(MenuAct::Rename(names.to_vec()));
    }
    if ui.button(tw(W::MenuDeleteObject)).clicked() {
        act = Some(MenuAct::Call(
            Call::new("object.delete").with("objects", list(names)),
        ));
    }
    act
}

/// Everything a backup's module can do.
pub(super) fn module_menu(ui: &mut egui::Ui, index: usize, file: &str) -> Option<MenuAct> {
    let mut act = None;
    if ui.button(tw(W::OpenInRapid)).clicked() {
        act = Some(MenuAct::OpenModule(index));
    }
    if ui.button(tw(W::NewPathHere)).clicked() {
        let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
        act = Some(MenuAct::Call(Call::new("path.new").with("module", stem)));
    }
    act
}

pub(super) fn clip_items() -> [(Command, &'static str); 4] {
    [
        (Command::Cut, tw(W::MenuCut)),
        (Command::Copy, tw(W::MenuCopy)),
        (Command::Paste, tw(W::MenuPaste)),
        (Command::Duplicate, tw(W::MenuDuplicate)),
    ]
}

impl OpenStationApp {
    /// The menu of these things when they are all of one kind (targets,
    /// moves, paths or parts — the station's or the backup's): the menu
    /// the trees show for them. `None` drawn when they are of several
    /// kinds; the outer `None` then.
    pub(super) fn menu_for_keys(
        &self,
        ui: &mut egui::Ui,
        keys: &[SelKey],
    ) -> Option<Option<MenuAct>> {
        let state = &self.automation.state;
        let first = *keys.first()?;
        if !keys.iter().all(|k| k.same_kind(first)) {
            return None;
        }
        let speeds_station = || -> Vec<String> {
            state
                .program
                .speeds
                .keys()
                .cloned()
                .chain(crate::program::SPEEDS.iter().map(|s| (*s).to_owned()))
                .collect()
        };
        let zones_station = || -> Vec<String> {
            crate::program::ZONES
                .iter()
                .map(|z| (*z).to_owned())
                .collect()
        };
        let cell_data = |ty: &str, predefined: &[&str]| -> Vec<String> {
            let mut out = state
                .cell
                .as_ref()
                .map(|c| c.declared_data_names(ty))
                .unwrap_or_default();
            for p in predefined {
                if !out.iter().any(|x| x.eq_ignore_ascii_case(p)) {
                    out.push((*p).to_owned());
                }
            }
            out
        };
        let chosen = match first {
            SelKey::Target(_) => {
                let names: Vec<String> = keys
                    .iter()
                    .filter_map(|k| match k {
                        SelKey::Target(t) => state
                            .station
                            .targets()
                            .iter()
                            .find(|x| x.id == *t)
                            .map(|x| x.name.clone()),
                        _ => None,
                    })
                    .collect();
                let used = match first {
                    SelKey::Target(t) => state.rows_using(t).unwrap_or(0),
                    _ => 0,
                };
                target_menu(
                    ui,
                    &TargetMenu {
                        names,
                        keys: keys.to_vec(),
                        key: first,
                        add_to: state
                            .program
                            .paths
                            .get(self.work.selected_path)
                            .map(|p| p.name.clone()),
                        used,
                        backup: false,
                    },
                )
            }
            SelKey::CellTarget(_) => {
                let cell = state.cell.as_ref()?;
                let names: Vec<String> = keys
                    .iter()
                    .filter_map(|k| match k {
                        SelKey::CellTarget(t) => cell.build.targets.get(*t).map(|x| x.name.clone()),
                        _ => None,
                    })
                    .collect();
                let used = match first {
                    SelKey::CellTarget(t) => cell.build.targets.get(t).map_or(0, |x| x.uses),
                    _ => 0,
                };
                target_menu(
                    ui,
                    &TargetMenu {
                        names,
                        keys: keys.to_vec(),
                        key: first,
                        add_to: None,
                        used,
                        backup: true,
                    },
                )
            }
            SelKey::Path(i) => {
                let p = state.program.paths.get(i)?;
                let (speeds, zones) = (speeds_station(), zones_station());
                path_menu(
                    ui,
                    &PathMenu {
                        index: i,
                        names: keys
                            .iter()
                            .filter_map(|k| match k {
                                SelKey::Path(j) => {
                                    state.program.paths.get(*j).map(|x| x.name.clone())
                                }
                                _ => None,
                            })
                            .collect(),
                        keys: keys.to_vec(),
                        moves: p.rows.len(),
                        backup: false,
                        runnable: true,
                        in_main: Some(p.in_main),
                        speeds: &speeds,
                        zones: &zones,
                    },
                )
            }
            SelKey::CellRoutine(r) => {
                let cell = state.cell.as_ref()?;
                let rt = cell.build.routines.get(r)?;
                let speeds = cell_data("speeddata", &crate::program::SPEEDS);
                let zones = cell_data("zonedata", &crate::program::ZONES);
                path_menu(
                    ui,
                    &PathMenu {
                        index: r,
                        names: keys
                            .iter()
                            .filter_map(|k| match k {
                                SelKey::CellRoutine(j) => {
                                    cell.build.routines.get(*j).map(|x| x.name.clone())
                                }
                                _ => None,
                            })
                            .collect(),
                        keys: keys.to_vec(),
                        moves: rt.moves.len(),
                        backup: true,
                        runnable: rt.runnable,
                        in_main: None,
                        speeds: &speeds,
                        zones: &zones,
                    },
                )
            }
            SelKey::Move(p, k) => {
                let row = state.program.paths.get(p)?.rows.get(k)?;
                let refs: Vec<String> = keys
                    .iter()
                    .filter_map(|key| match key {
                        SelKey::Move(a, b) => state
                            .program
                            .paths
                            .get(*a)
                            .map(|x| format!("{}:{}", x.name, b + 1)),
                        _ => None,
                    })
                    .collect();
                let (speeds, zones) = (speeds_station(), zones_station());
                move_menu(
                    ui,
                    &MoveMenu {
                        refs,
                        speed: &row.speed,
                        zone: &row.zone,
                        target: Some(SelKey::Target(row.target)),
                        speeds: &speeds,
                        zones: &zones,
                    },
                )
            }
            SelKey::CellMove(m) => {
                let cell = state.cell.as_ref()?;
                let mv = cell.build.moves.get(m)?;
                let refs: Vec<String> = keys
                    .iter()
                    .filter_map(|key| match key {
                        SelKey::CellMove(x) => {
                            let r = cell.build.routines.get(cell.build.moves.get(*x)?.routine)?;
                            Some(format!("{}:{}", r.name, x.checked_sub(r.moves.start)? + 1))
                        }
                        _ => None,
                    })
                    .collect();
                let speeds = cell_data("speeddata", &crate::program::SPEEDS);
                let zones = cell_data("zonedata", &crate::program::ZONES);
                move_menu(
                    ui,
                    &MoveMenu {
                        refs,
                        speed: &mv.speed,
                        zone: &mv.zone,
                        target: mv.target.map(SelKey::CellTarget),
                        speeds: &speeds,
                        zones: &zones,
                    },
                )
            }
            SelKey::Object(id) => {
                let o = state.station.object(id)?;
                let names: Vec<String> = keys
                    .iter()
                    .filter_map(|k| match k {
                        SelKey::Object(x) => state.station.object(*x).map(|o| o.name.clone()),
                        _ => None,
                    })
                    .collect();
                match o.kind {
                    station_model::scene::ObjectKind::WorkObject if keys.len() == 1 => {
                        wobj_menu(ui, Some(first), Some(id), &o.name)
                    }
                    station_model::scene::ObjectKind::Part
                    | station_model::scene::ObjectKind::Fixture
                    | station_model::scene::ObjectKind::Obstacle => part_menu(ui, keys, &names, id),
                    _ => return None,
                }
            }
        };
        Some(chosen)
    }

    /// Run what a menu asked for.
    pub(super) fn run_menu(&mut self, act: MenuAct) {
        let ctx = self.egui.clone();
        match act {
            MenuAct::Call(call) => {
                let _ = self.run_call_maybe_background(&call);
                // A path deleted: the selected one stays in range, the
                // picked rows go.
                let n = self.automation.state.program.paths.len();
                self.work.selected_path = self.work.selected_path.min(n.saturating_sub(1));
                if call.name.starts_with("path.delete") || call.name.starts_with("moves.delete") {
                    self.work.tree_pick = None;
                    self.automation.state.selection.clear();
                }
                self.after_change();
            }
            MenuAct::Window(cmd) => self.run_command(&ctx, cmd),
            MenuAct::Simulate(i) => {
                if self.automation.state.cell.is_some() {
                    self.cell_ui.select_routine_index(i);
                } else {
                    self.work.selected_path = i;
                }
                self.run_command(&ctx, Command::SimulatePath);
            }
            MenuAct::Move(keys) => {
                self.select_keys(&keys);
                self.open_move_window();
            }
            MenuAct::Align(keys) => {
                self.select_keys(&keys);
                self.open_move_tab(super::movewin::MoveTab::Align);
            }
            MenuAct::Repeat(i) => self.open_pattern_for(Some(i)),
            MenuAct::Duplicate(names) => self.dup_ask = Some(names),
            MenuAct::Optimize(i) => {
                if self.automation.state.cell.is_some() {
                    self.cell_ui.select_routine_index(i);
                } else {
                    self.work.selected_path = i;
                }
                self.run_command(&ctx, Command::Optimize);
            }
            MenuAct::AutoConf(i) => {
                self.cell_ui.select_routine_index(i);
                self.run_command(&ctx, Command::AutoConfigure);
            }
            MenuAct::Reach => self.reach_check_now(),
            MenuAct::Rename(refs) => self.ask_rename(refs),
            MenuAct::RenameTargets(paths) => self.ask_rename_targets(paths),
            MenuAct::PathUp(i) | MenuAct::PathDown(i) => {
                let up = matches!(act, MenuAct::PathUp(_));
                if self.automation.state.move_path(i, up) {
                    self.work.selected_path = if up { i - 1 } else { i + 1 };
                    self.after_change();
                }
            }
            MenuAct::RobotTo(key) => {
                self.select_keys(&[key]);
                self.run_command(&ctx, Command::RobotToTarget);
            }
            MenuAct::Configurations(t) => {
                if let Some(cell) = self.automation.state.cell.as_ref() {
                    self.cell_ui.select_target_index(&cell.build, t);
                    self.cell_ui.tab = super::cell::CellTab::Edit;
                }
                self.focus = super::Focus::Cell;
                self.show_properties = true;
            }
            MenuAct::CreateTarget(frame) => {
                self.set_work_frame(frame.map_or(
                    crate::align::FrameChoice::World,
                    crate::align::FrameChoice::Object,
                ));
                self.open_create_target();
            }
            MenuAct::Plate(id) => {
                self.select_keys(&[SelKey::Object(id)]);
                self.run_command(&ctx, Command::ProgramPlate);
            }
            MenuAct::Edges => self.run_command(&ctx, Command::Tool(super::Tool::Edges)),
            MenuAct::OpenModule(m) => self.cell_ui.open_module(m),
            MenuAct::Fit(keys) => {
                self.select_keys(&keys);
                self.run_command(&ctx, Command::FitSelected);
            }
            MenuAct::DeletePaths(names) => self.ask_delete_paths(names),
            MenuAct::DeleteTargets(names) => self.ask_delete_targets(names),
        }
    }

    /// Verification screenshots (`--demo-menu console|repeat|dupask|
    /// multitargets|tasks`), on the demo station or with `--sample-cell`.
    pub(super) fn demo_round(&mut self, scene: &str) {
        let cell = self.automation.state.cell.is_some();
        // A path to show things on: the backup's seam, the station's first.
        let path = if cell {
            "Seam_1".to_owned()
        } else {
            self.automation
                .state
                .program
                .paths
                .first()
                .map(|p| p.name.clone())
                .unwrap_or_default()
        };
        match scene {
            "console" => {
                self.console.show();
                let script = if cell {
                    format!(
                        "list what=paths; moves.set moves={path}:2-4 speed=v300 zone=z5; \
                         target.spin targets=pEdge,pBack deg=90; get name=pEdge"
                    )
                } else {
                    format!(
                        "list what=paths; moves.set moves={path}:1-2 speed=v300; \
                         target.spin targets=Target_10 deg=90*2; get name=Target_10"
                    )
                };
                // At once (the screenshot shows what they did).
                for (_, call) in crate::api::parse_script(&script).unwrap_or_default() {
                    let _ = self.run_call(&call);
                }
                self.console.input = "path.repeat path=".to_owned();
            }
            "repeat" => {
                let index = if cell {
                    self.automation
                        .state
                        .cell
                        .as_ref()
                        .and_then(|c| c.build.routine_by_name(&path))
                } else {
                    Some(0)
                };
                self.open_pattern_for(index);
                if let Some((_, p, _)) = self.work.pattern.as_mut() {
                    p.count_a = 3;
                    p.step_a = glam::DVec3::new(0.0, 160.0, 0.0);
                    p.count_b = 2;
                    p.step_b = glam::DVec3::new(-250.0, 0.0, 0.0);
                    // One copy left out (as a click on its dot does).
                    p.toggle(2, 1);
                }
            }
            "selecttargets" => {
                // What the path menu's "Select its targets" sends.
                let call = crate::api::Call::new("select").with("targets", format!("path:{path}"));
                self.run_menu(MenuAct::Call(call));
                self.show_properties = true;
            }
            "rename" => self.ask_rename(vec![path]),
            "batchrename" => {
                // Every path, and their targets numbered again in each.
                let paths: Vec<String> = match self.automation.state.cell.as_ref() {
                    Some(c) => c
                        .build
                        .routines
                        .iter()
                        .filter(|r| !r.name.eq_ignore_ascii_case("main") && !r.moves.is_empty())
                        .map(|r| r.name.clone())
                        .collect(),
                    None => self
                        .automation
                        .state
                        .program
                        .paths
                        .iter()
                        .map(|p| p.name.clone())
                        .collect(),
                };
                self.ask_rename_targets(paths);
                if let Some(ask) = self.rename_ask.as_mut() {
                    ask.items_too = true;
                    ask.template = "Cut_{n:2}".to_owned();
                }
            }
            "dupask" => self.dup_ask = Some(vec![path]),
            "delpath" => self.ask_delete_paths(vec![path]),
            "deltargets" => {
                let names: Vec<String> = match self.automation.state.cell.as_ref() {
                    Some(c) => c
                        .build
                        .routine_by_name(&path)
                        .map(|r| c.routine_targets(r))
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|t| c.build.targets.get(*t).map(|x| x.name.clone()))
                        .collect(),
                    None => {
                        let s = &self.automation.state;
                        s.paths_targets(&[0])
                            .iter()
                            .filter_map(|t| {
                                s.station
                                    .targets()
                                    .iter()
                                    .find(|x| x.id == *t)
                                    .map(|x| x.name.clone())
                            })
                            .collect()
                    }
                };
                self.ask_delete_targets(names);
            }
            "paste" => {
                let line = format!("copy paths={path}");
                if let Ok(call) = crate::api::Call::parse(&line) {
                    let _ = self.run_call(&call);
                }
                self.paste_ui.place = super::pastewin::Place::Frames;
                self.paste_ui.new_targets = true;
                if let Some(f) = self.automation.state.frame_choices().get(1).copied() {
                    self.paste_ui.to = f;
                }
                self.open_paste_window();
            }
            "multitargets" => {
                let keys: Vec<SelKey> = match self.automation.state.cell.as_ref() {
                    Some(c) => ["pStart", "pEdge", "pBack"]
                        .iter()
                        .filter_map(|n| c.build.target_by_name(n))
                        .map(SelKey::CellTarget)
                        .collect(),
                    None => self
                        .automation
                        .state
                        .station
                        .targets()
                        .iter()
                        .take(3)
                        .map(|t| SelKey::Target(t.id))
                        .collect(),
                };
                self.select_keys(&keys);
                self.show_properties = true;
            }
            "tasks" => {
                // Staged: a task that reports and waits (a screenshot of the
                // bar; it changes nothing).
                self.spawn_task("target.spin".to_owned(), false, |p| {
                    p.set_phase("Writing the targets");
                    p.set_total(1200);
                    p.set_done(540);
                    std::thread::sleep(std::time::Duration::from_secs(20));
                    Box::new(|_: &mut OpenStationApp| {})
                });
            }
            _ => {}
        }
    }

    /// Select exactly these (as a click in a tree would) and focus the
    /// first.
    pub(super) fn select_keys(&mut self, keys: &[SelKey]) {
        let mut sel = crate::selection::SelectionSet::default();
        for &k in keys {
            sel.insert(k);
        }
        self.automation.state.selection = sel;
        if let Some(&first) = keys.first() {
            self.tree_anchor = Some(first);
            match first {
                SelKey::Object(o) => {
                    self.automation.state.selected = Some(o);
                    self.focus = super::Focus::Object(o);
                }
                SelKey::Target(t) => self.focus = super::Focus::Target(t),
                SelKey::Path(p) | SelKey::Move(p, _) => self.work.selected_path = p,
                SelKey::CellTarget(t) => {
                    if let Some(cell) = self.automation.state.cell.as_ref() {
                        self.cell_ui.select_target_index(&cell.build, t);
                    }
                    self.focus = super::Focus::Cell;
                }
                SelKey::CellRoutine(r) => {
                    self.cell_ui.select_routine_index(r);
                    self.focus = super::Focus::Cell;
                }
                SelKey::CellMove(m) => {
                    if let Some(cell) = self.automation.state.cell.as_ref() {
                        self.cell_ui.select_move(&cell.build, m);
                    }
                    self.focus = super::Focus::Cell;
                }
            }
        }
        if keys.len() > 1 {
            self.focus = super::Focus::Multi;
        }
        // The backup's own pick changed here: not a new pick to follow.
        self.last_cell_pick = self.cell_ui.pick_key();
    }
}
