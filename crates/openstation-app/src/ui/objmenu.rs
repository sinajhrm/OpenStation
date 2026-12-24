//! One right-click menu per kind of thing — path, move, target, work
//! object, part, module — with everything that kind can do, in the same
//! order wherever the thing is clicked: the station's tree, a backup's
//! tree, the Browser, the 3D view. A menu opened on something that is part
//! of the selection acts on everything of its kind that is selected.
//!
//! Each menu returns what was chosen ([`MenuAct`]); the window runs it
//! ([`OpenStationApp::run_menu`]) — edits as commands of the engine
//! (shown in the Command line), windows opened on what the menu was for.
//!
//! What an entry of the path, move and target menus asks for is a pure
//! function of what the menu is for ([`path_entry_act`],
//! [`move_entry_act`], [`target_entry_act`]): the menus draw their entries
//! from it (an entry it answers `None` for is shown disabled), and tests
//! check every entry without egui. An entry that works on one thing is
//! disabled for several; the others act on every item the menu is for.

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

/// One entry of a menu: enabled when it has something to do (`act`),
/// which becomes the choice when it is clicked.
fn entry(
    ui: &mut egui::Ui,
    label: impl Into<egui::WidgetText>,
    tip: Option<&str>,
    act: Option<MenuAct>,
    out: &mut Option<MenuAct>,
) {
    let mut r = ui.add_enabled(act.is_some(), egui::Button::new(label));
    if let Some(tip) = tip {
        r = r.on_hover_text(tip);
    }
    if r.clicked()
        && let Some(a) = act
    {
        *out = Some(a);
    }
}

/// An entry of the path menu (a station's path or a backup's routine), in
/// the menu's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathEntry {
    /// Simulate this path on its own.
    Simulate,
    /// Speed for all its moves.
    SpeedAll(String),
    /// Zone for all its moves.
    ZoneAll(String),
    /// Type for all its moves: `j` (MoveJ) or `l` (MoveL).
    KindAll(&'static str),
    /// The Move window on it.
    MoveWindow,
    /// The Move window's Align tab on it.
    Align,
    /// Run it the other way round.
    Reverse,
    /// Repeat path (nest).
    Repeat,
    /// Turn its targets along it (a station's path).
    Orient,
    /// Select its targets.
    SelectTargets,
    /// Auto-configure (a backup's routine).
    AutoConfigure,
    /// The reach and configuration check (a station).
    Reach,
    /// The orientation optimizer.
    Optimize,
    /// Called from main, or not (a station's path).
    CalledFromMain(bool),
    /// Cut (the clipboard).
    Cut,
    /// Copy.
    Copy,
    /// Paste.
    Paste,
    /// Duplicate (asks: new targets or the same).
    Duplicate,
    /// Rename it.
    Rename,
    /// Rename its targets.
    RenameTargets,
    /// One place earlier in main (a station's path).
    Earlier,
    /// One place later in main (a station's path).
    Later,
    /// Delete it (asks about its calls and targets first).
    Delete,
}

/// What choosing `e` in path menu `p` asks for; `None` when the menu shows
/// it disabled (or not at all) for what it is for: an entry that works on
/// one path is disabled for several, the others act on every path named.
pub(super) fn path_entry_act(p: &PathMenu<'_>, e: PathEntry) -> Option<MenuAct> {
    use PathEntry as E;
    let several = p.names.len() > 1;
    let names = || list(&p.names);
    let moves_set = |key: &str, value: &str| {
        Some(MenuAct::Call(
            Call::new("moves.set")
                .with("moves", all_moves(&p.names))
                .with(key, value),
        ))
    };
    let call = |c: Call| Some(MenuAct::Call(c));
    match e {
        E::Simulate => (p.runnable && !several).then_some(MenuAct::Simulate(p.index)),
        E::SpeedAll(s) => moves_set("speed", &s),
        E::ZoneAll(z) => moves_set("zone", &z),
        E::KindAll(k) if matches!(k, "j" | "l") => moves_set("kind", k),
        E::MoveWindow => Some(MenuAct::Move(p.keys.clone())),
        E::Align => (p.moves > 0).then(|| MenuAct::Align(p.keys.clone())),
        E::Reverse if p.moves >= 2 => call(Call::new("path.reverse").with("paths", names())),
        E::Repeat => (p.moves > 0 && !several).then_some(MenuAct::Repeat(p.index)),
        E::Orient if !p.backup && p.moves >= 2 => {
            call(Call::new("path.orient").with("paths", names()))
        }
        E::SelectTargets if p.moves > 0 => {
            let refs: Vec<String> = p.names.iter().map(|n| format!("path:{n}")).collect();
            call(Call::new("select").with("targets", refs.join(",")))
        }
        E::AutoConfigure => {
            (p.backup && p.moves > 0 && !several).then_some(MenuAct::AutoConf(p.index))
        }
        E::Reach => (!p.backup).then_some(MenuAct::Reach),
        E::Optimize => (p.moves > 0 && !several).then_some(MenuAct::Optimize(p.index)),
        E::CalledFromMain(on) if p.in_main.is_some() => {
            call(Call::new("path.main").with("paths", names()).with("on", on))
        }
        E::Cut => Some(MenuAct::Window(Command::Cut)),
        E::Copy => Some(MenuAct::Window(Command::Copy)),
        E::Paste => Some(MenuAct::Window(Command::Paste)),
        E::Duplicate => Some(MenuAct::Duplicate(p.names.clone())),
        E::Rename => Some(MenuAct::Rename(p.names.clone())),
        E::RenameTargets => {
            (p.moves > 0 || several).then(|| MenuAct::RenameTargets(p.names.clone()))
        }
        // Every path named, one place: `path.order` moves them together.
        E::Earlier if !p.backup => call(
            Call::new("path.order")
                .with("paths", names())
                .with("up", true),
        ),
        E::Later if !p.backup => call(
            Call::new("path.order")
                .with("paths", names())
                .with("down", true),
        ),
        E::Delete => Some(MenuAct::DeletePaths(p.names.clone())),
        E::KindAll(_)
        | E::Reverse
        | E::Orient
        | E::SelectTargets
        | E::CalledFromMain(_)
        | E::Earlier
        | E::Later => None,
    }
}

/// Everything a path (or a backup's routine) can do.
pub(super) fn path_menu(ui: &mut egui::Ui, p: &PathMenu<'_>) -> Option<MenuAct> {
    use PathEntry as E;
    let mut act = None;
    let several = p.names.len() > 1;
    if several {
        heading(ui, &fill(tw(W::MenuForPaths), &[&p.names.len()]));
    }
    let at = |e: E| path_entry_act(p, e);
    entry(ui, tw(W::SimulatePath), None, at(E::Simulate), &mut act);
    ui.separator();
    // The moves of the path(s), all at once.
    let (mut speed, mut zone, mut kind) = (None, None, None);
    data_menu(ui, tw(W::SpeedForAll), p.speeds, None, &mut speed);
    data_menu(ui, tw(W::ZoneForAll), p.zones, None, &mut zone);
    kind_menu(ui, tw(W::MenuTypeForAll), &mut kind);
    let chosen = [
        speed.map(E::SpeedAll),
        zone.map(E::ZoneAll),
        kind.map(E::KindAll),
    ];
    if let Some(a) = chosen.into_iter().flatten().find_map(at) {
        act = Some(a);
    }
    ui.separator();
    // Where it goes.
    entry(ui, tw(W::MoveWinOpen), None, at(E::MoveWindow), &mut act);
    entry(ui, tw(W::MenuAlign), None, at(E::Align), &mut act);
    entry(ui, tw(W::ReversePath), None, at(E::Reverse), &mut act);
    entry(ui, tw(W::PatternMenu), None, at(E::Repeat), &mut act);
    if !p.backup {
        let tip = Some(tw(W::BtnOrientAlongPathTip));
        entry(ui, tw(W::BtnOrientAlongPath), tip, at(E::Orient), &mut act);
    }
    // What it uses.
    let tip = Some(tw(W::MenuSelectTargetsTip));
    entry(
        ui,
        tw(W::MenuSelectTargets),
        tip,
        at(E::SelectTargets),
        &mut act,
    );
    ui.separator();
    // How the robot gets through it.
    if p.backup {
        entry(
            ui,
            tc(C::MenuAutoConf),
            None,
            at(E::AutoConfigure),
            &mut act,
        );
    } else {
        entry(
            ui,
            tw(W::BtnReach),
            Some(tw(W::BtnReachTip)),
            at(E::Reach),
            &mut act,
        );
    }
    entry(ui, tw(W::OptMenu), None, at(E::Optimize), &mut act);
    if let Some(on) = p.in_main {
        let mut main = on;
        if ui.checkbox(&mut main, tw(W::CalledFromMain)).changed()
            && let Some(a) = at(E::CalledFromMain(main))
        {
            act = Some(a);
        }
    }
    ui.separator();
    for (cmd, label) in clip_items() {
        let (label, e) = match cmd {
            Command::Cut => (label, E::Cut),
            Command::Copy => (label, E::Copy),
            Command::Paste => (label, E::Paste),
            _ => (tw(W::MenuDuplicatePath), E::Duplicate),
        };
        entry(ui, label, None, at(e), &mut act);
    }
    ui.separator();
    entry(
        ui,
        rename_label(p.names.len()),
        None,
        at(E::Rename),
        &mut act,
    );
    let tip = Some(tw(W::RenameTargetsTip));
    entry(
        ui,
        tw(W::RenameTargetsMenu),
        tip,
        at(E::RenameTargets),
        &mut act,
    );
    if !p.backup {
        entry(ui, tw(W::PathUp), None, at(E::Earlier), &mut act);
        entry(ui, tw(W::PathDown), None, at(E::Later), &mut act);
    }
    ui.separator();
    entry(ui, tw(W::MenuDeletePathAsk), None, at(E::Delete), &mut act);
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
    use MoveEntry as E;
    let mut act = None;
    let several = m.refs.len() > 1;
    if several {
        heading(ui, &fill(tw(W::MenuForMoves), &[&m.refs.len()]));
    }
    let at = |e: E| move_entry_act(m, e);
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
    let chosen = [speed.map(E::Speed), zone.map(E::Zone), kind.map(E::Kind)];
    if let Some(a) = chosen.into_iter().flatten().find_map(at) {
        act = Some(a);
    }
    // Shown only for one move with a target (as before: not disabled).
    if let Some(a) = at(E::RobotTo)
        && ui.button(tr(Text::JogMoveToTarget)).clicked()
    {
        act = Some(a);
    }
    ui.separator();
    for (cmd, label) in clip_items() {
        let e = match cmd {
            Command::Cut => E::Cut,
            Command::Copy => E::Copy,
            Command::Paste => E::Paste,
            _ => E::Duplicate,
        };
        entry(ui, label, None, at(e), &mut act);
    }
    ui.separator();
    // A move is renamed by its target's name.
    let label = if several {
        fill(tw(W::RenameMovesTargets), &[&m.refs.len()])
    } else {
        tw(W::RenameMoveTarget).to_owned()
    };
    entry(ui, label, None, at(E::RenameTarget), &mut act);
    act
}

/// An entry of the move menu, in the menu's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveEntry {
    /// Speed of the moves.
    Speed(String),
    /// Zone of the moves.
    Zone(String),
    /// Type of the moves: `j` (MoveJ) or `l` (MoveL).
    Kind(&'static str),
    /// The robot to the move's target.
    RobotTo,
    /// Cut (the clipboard).
    Cut,
    /// Copy.
    Copy,
    /// Paste.
    Paste,
    /// Duplicate.
    Duplicate,
    /// Rename the moves' targets.
    RenameTarget,
}

/// What choosing `e` in move menu `m` asks for; `None` when it is disabled
/// (or not shown) for what the menu is for.
pub(super) fn move_entry_act(m: &MoveMenu<'_>, e: MoveEntry) -> Option<MenuAct> {
    use MoveEntry as E;
    let several = m.refs.len() > 1;
    let moves_set = |key: &str, value: &str| {
        Some(MenuAct::Call(
            Call::new("moves.set")
                .with("moves", m.refs.join(","))
                .with(key, value),
        ))
    };
    match e {
        E::Speed(s) => moves_set("speed", &s),
        E::Zone(z) => moves_set("zone", &z),
        E::Kind(k) if matches!(k, "j" | "l") => moves_set("kind", k),
        E::Kind(_) => None,
        E::RobotTo => m.target.filter(|_| !several).map(MenuAct::RobotTo),
        E::Cut => Some(MenuAct::Window(Command::Cut)),
        E::Copy => Some(MenuAct::Window(Command::Copy)),
        E::Paste => Some(MenuAct::Window(Command::Paste)),
        E::Duplicate => Some(MenuAct::Window(Command::Duplicate)),
        E::RenameTarget => (m.target.is_some() || several).then(|| MenuAct::Rename(m.refs.clone())),
    }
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
    use TargetEntry as E;
    let mut act = None;
    let several = t.names.len() > 1;
    if several {
        heading(ui, &fill(tw(W::MenuForTargets), &[&t.names.len()]));
    }
    let at = |e: E| target_entry_act(t, e);
    entry(ui, tw(W::MoveWinOpen), None, at(E::MoveWindow), &mut act);
    entry(ui, tw(W::MenuAlign), None, at(E::Align), &mut act);
    // About the tool's own axes.
    entry(ui, tw(W::BtnFlipZ), None, at(E::FlipZ), &mut act);
    ui.menu_button(tw(W::BtnSpinZ), |ui| {
        for d in [90.0, -90.0, 180.0, 45.0, -45.0] {
            if ui.button(format!("{d:+.0}°")).clicked() {
                act = at(E::SpinZ(d));
                ui.close();
            }
        }
    });
    ui.menu_button(tw(W::MenuAlongToolZ), |ui| {
        for mm in [-50.0, -10.0, -1.0, 1.0, 10.0, 50.0] {
            if ui.button(format!("{mm:+.0} mm")).clicked() {
                act = at(E::AlongToolZ(mm));
                ui.close();
            }
        }
    });
    ui.separator();
    // What uses it.
    entry(
        ui,
        tw(W::MenuSelectPathsUsing),
        None,
        at(E::SelectPathsUsing),
        &mut act,
    );
    entry(
        ui,
        tw(W::MenuSelectMovesUsing),
        None,
        at(E::SelectMovesUsing),
        &mut act,
    );
    ui.separator();
    // Shown only for one target (as before: not disabled).
    if let Some(a) = at(E::RobotTo)
        && ui.button(tr(Text::JogMoveToTarget)).clicked()
    {
        act = Some(a);
    }
    if t.backup {
        if let Some(a) = at(E::Configurations)
            && ui.button(tw(W::MenuConfigurations)).clicked()
        {
            act = Some(a);
        }
    } else {
        if let Some(path) = &t.add_to {
            for (k, word) in [("j", "MoveJ"), ("l", "MoveL")] {
                let label = fill(tw(W::AddToPath), &[&word, path]);
                entry(ui, label, None, at(E::AddToPath(k)), &mut act);
            }
        }
        if let Some(a) = at(E::PathFromTargets)
            && ui.button(tw(W::BtnCreatePathFromTargets)).clicked()
        {
            act = Some(a);
        }
        entry(
            ui,
            tw(W::BtnReach),
            Some(tw(W::BtnReachTip)),
            at(E::Reach),
            &mut act,
        );
    }
    ui.separator();
    for (cmd, label) in clip_items() {
        let e = match cmd {
            Command::Cut => E::Cut,
            Command::Copy => E::Copy,
            Command::Duplicate => E::Duplicate,
            // Nothing is pasted onto a target.
            _ => continue,
        };
        entry(ui, label, None, at(e), &mut act);
    }
    ui.separator();
    entry(
        ui,
        rename_label(t.names.len()),
        None,
        at(E::Rename),
        &mut act,
    );
    let tip = Some(tw(W::MenuDeleteTargetTip));
    entry(ui, tw(W::MenuDeleteTargetAsk), tip, at(E::Delete), &mut act);
    act
}

/// An entry of the target menu, in the menu's order.
#[derive(Debug, Clone, PartialEq)]
pub enum TargetEntry {
    /// The Move window on them.
    MoveWindow,
    /// The Move window's Align tab on them.
    Align,
    /// Half a turn about their own X (tool Z reversed).
    FlipZ,
    /// Turn about their own tool Z, degrees.
    SpinZ(f64),
    /// Move along their own tool Z, mm.
    AlongToolZ(f64),
    /// Select the paths that use them.
    SelectPathsUsing,
    /// Select the moves that use them.
    SelectMovesUsing,
    /// The robot to the target.
    RobotTo,
    /// A backup target's configurations.
    Configurations,
    /// Add it to the selected station path: `j` (MoveJ) or `l` (MoveL).
    AddToPath(&'static str),
    /// A new station path through them.
    PathFromTargets,
    /// The reach and configuration check (a station).
    Reach,
    /// Cut (the clipboard).
    Cut,
    /// Copy.
    Copy,
    /// Duplicate.
    Duplicate,
    /// Rename them.
    Rename,
    /// Delete them (asks about the moves that use them first).
    Delete,
}

/// What choosing `e` in target menu `t` asks for; `None` when it is
/// disabled (or not shown) for what the menu is for.
pub(super) fn target_entry_act(t: &TargetMenu, e: TargetEntry) -> Option<MenuAct> {
    use TargetEntry as E;
    let several = t.names.len() > 1;
    let names = || list(&t.names);
    let using = || {
        t.names
            .iter()
            .map(|n| format!("using:{n}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    let call = |c: Call| Some(MenuAct::Call(c));
    match e {
        E::MoveWindow => Some(MenuAct::Move(t.keys.clone())),
        E::Align => Some(MenuAct::Align(t.keys.clone())),
        E::FlipZ => call(Call::new("target.flip").with("targets", names())),
        E::SpinZ(d) => call(
            Call::new("target.spin")
                .with("targets", names())
                .with("deg", d),
        ),
        E::AlongToolZ(mm) => call(
            Call::new("target.standoff")
                .with("targets", names())
                .with("mm", mm),
        ),
        E::SelectPathsUsing if t.used > 0 || several => {
            call(Call::new("select").with("paths", using()))
        }
        E::SelectMovesUsing if t.used > 0 || several => {
            call(Call::new("select").with("moves", using()))
        }
        E::RobotTo => (!several).then_some(MenuAct::RobotTo(t.key)),
        E::Configurations => match t.key {
            SelKey::CellTarget(i) if t.backup && !several => Some(MenuAct::Configurations(i)),
            _ => None,
        },
        E::AddToPath(k) if !t.backup && !several && matches!(k, "j" | "l") => {
            let (path, target) = (t.add_to.as_ref()?, t.names.first()?);
            call(
                Call::new("path.add")
                    .with("path", path)
                    .with("target", target)
                    .with("kind", k),
            )
        }
        E::PathFromTargets if !t.backup && several => call(
            Call::new("path.from-targets")
                .with("targets", names())
                .with("nearest", true),
        ),
        E::Reach => (!t.backup).then_some(MenuAct::Reach),
        E::Cut => Some(MenuAct::Window(Command::Cut)),
        E::Copy => Some(MenuAct::Window(Command::Copy)),
        E::Duplicate => Some(MenuAct::Window(Command::Duplicate)),
        E::Rename => Some(MenuAct::Rename(t.names.clone())),
        E::Delete => Some(MenuAct::DeleteTargets(t.names.clone())),
        E::SelectPathsUsing | E::SelectMovesUsing | E::AddToPath(_) | E::PathFromTargets => None,
    }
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

/// The collision check's entries for several bodies (`bodies`, a body list
/// of `collision.matrix`): ignore or check every pair among them, one
/// step. Pairs the check never looks at (two parts, the base and a part)
/// are left out by the command, which says so.
pub(super) fn collision_entries(ui: &mut egui::Ui, bodies: &str) -> Option<MenuAct> {
    let mut act = None;
    for (label, on) in [
        (tw(W::MenuCollisionsIgnore), "false"),
        (tw(W::MenuCollisionsCheck), "true"),
    ] {
        if ui
            .button(label)
            .on_hover_text(tw(W::MenuCollisionsTip))
            .clicked()
        {
            act = Some(collision_call(bodies, on == "true"));
        }
    }
    act
}

/// `collision.matrix a=<bodies> on=…`: every pair among the bodies.
pub(super) fn collision_call(bodies: &str, on: bool) -> MenuAct {
    MenuAct::Call(
        Call::new("collision.matrix")
            .with("a", bodies)
            .with("on", if on { "true" } else { "false" }),
    )
}

/// Everything a part can do. `bodies`: with several selected, the body
/// list the collision entries act on.
pub(super) fn part_menu(
    ui: &mut egui::Ui,
    keys: &[SelKey],
    names: &[String],
    id: ObjectId,
    bodies: Option<&str>,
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
    if let Some(list) = bodies {
        ui.separator();
        if let Some(a) = collision_entries(ui, list) {
            act = Some(a);
        }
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
    /// What the path menu is for when it is opened on these paths (a
    /// station's paths, or a backup's routines; the first is the one
    /// clicked), without the speed and zone data it lists. `None` when the
    /// first is not a path or is gone.
    pub(super) fn path_menu_info(&self, keys: &[SelKey]) -> Option<PathMenu<'static>> {
        let state = &self.automation.state;
        match *keys.first()? {
            SelKey::Path(i) => {
                let p = state.program.paths.get(i)?;
                Some(PathMenu {
                    index: i,
                    names: keys
                        .iter()
                        .filter_map(|k| match k {
                            SelKey::Path(j) => state.program.paths.get(*j).map(|x| x.name.clone()),
                            _ => None,
                        })
                        .collect(),
                    keys: keys.to_vec(),
                    moves: p.rows.len(),
                    backup: false,
                    runnable: true,
                    in_main: Some(state.program.in_main(i)),
                    speeds: &[],
                    zones: &[],
                })
            }
            SelKey::CellRoutine(r) => {
                let cell = state.cell.as_ref()?;
                let rt = cell.build.routines.get(r)?;
                Some(PathMenu {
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
                    speeds: &[],
                    zones: &[],
                })
            }
            _ => None,
        }
    }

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
            SelKey::Path(_) => {
                let info = self.path_menu_info(keys)?;
                let (speeds, zones) = (speeds_station(), zones_station());
                path_menu(
                    ui,
                    &PathMenu {
                        speeds: &speeds,
                        zones: &zones,
                        ..info
                    },
                )
            }
            SelKey::CellRoutine(_) => {
                let info = self.path_menu_info(keys)?;
                let speeds = cell_data("speeddata", &crate::program::SPEEDS);
                let zones = cell_data("zonedata", &crate::program::ZONES);
                path_menu(
                    ui,
                    &PathMenu {
                        speeds: &speeds,
                        zones: &zones,
                        ..info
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
                // Several bodies: the collision entries act on every pair
                // among them.
                let ids: Vec<ObjectId> = keys
                    .iter()
                    .filter_map(|k| match k {
                        SelKey::Object(x) => Some(*x),
                        _ => None,
                    })
                    .collect();
                let bodies = (ids.len() > 1).then(|| crate::api::object_list(state, &ids));
                match o.kind {
                    station_model::scene::ObjectKind::WorkObject if keys.len() == 1 => {
                        wobj_menu(ui, Some(first), Some(id), &o.name)
                    }
                    station_model::scene::ObjectKind::Part
                    | station_model::scene::ObjectKind::Fixture
                    | station_model::scene::ObjectKind::Obstacle => {
                        part_menu(ui, keys, &names, id, bodies.as_deref())
                    }
                    station_model::scene::ObjectKind::Robot
                    | station_model::scene::ObjectKind::RobotLink
                    | station_model::scene::ObjectKind::Tool
                        if bodies.is_some() =>
                    {
                        heading(ui, &fill(tw(W::MenuForBodies), &[&names.len()]));
                        collision_entries(ui, bodies.as_deref().unwrap_or_default())
                    }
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
                let selected = self
                    .automation
                    .state
                    .program
                    .paths
                    .get(self.work.selected_path)
                    .map(|p| p.name.clone());
                let _ = self.run_call_maybe_background(&call);
                // Paths put in another order: the selected one is followed.
                if call.name.eq_ignore_ascii_case("path.order")
                    && let Some(i) =
                        selected.and_then(|n| self.automation.state.program.path_index(&n))
                {
                    self.work.selected_path = i;
                }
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use station_model::scene::TargetId;

    /// A menu's engine command, from its text form.
    fn call(line: &str) -> Option<MenuAct> {
        Some(MenuAct::Call(Call::parse(line).unwrap()))
    }

    fn station_paths(names: &[&str], moves: usize) -> PathMenu<'static> {
        PathMenu {
            index: 0,
            names: names.iter().map(|n| (*n).to_owned()).collect(),
            keys: (0..names.len()).map(SelKey::Path).collect(),
            moves,
            backup: false,
            runnable: true,
            in_main: Some(true),
            speeds: &[],
            zones: &[],
        }
    }

    /// Every entry of the path menu, with what it asks for.
    fn check_paths(p: &PathMenu<'_>, table: Vec<(PathEntry, Option<MenuAct>)>) {
        for (entry, want) in table {
            assert_eq!(
                path_entry_act(p, entry.clone()),
                want,
                "{entry:?} for {:?}",
                p.names
            );
        }
    }

    #[test]
    fn path_entries_map_to_engine_calls() {
        use PathEntry as E;
        // One station path with three moves: every entry, in menu order.
        let one = station_paths(&["Path_10"], 3);
        let keys = one.keys.clone();
        let names = one.names.clone();
        check_paths(
            &one,
            vec![
                (E::Simulate, Some(MenuAct::Simulate(0))),
                (
                    E::SpeedAll("v200".into()),
                    call("moves.set moves=Path_10:* speed=v200"),
                ),
                (
                    E::ZoneAll("fine".into()),
                    call("moves.set moves=Path_10:* zone=fine"),
                ),
                (E::KindAll("l"), call("moves.set moves=Path_10:* kind=l")),
                (E::KindAll("j"), call("moves.set moves=Path_10:* kind=j")),
                (E::KindAll("c"), None),
                (E::MoveWindow, Some(MenuAct::Move(keys.clone()))),
                (E::Align, Some(MenuAct::Align(keys))),
                (E::Reverse, call("path.reverse paths=Path_10")),
                (E::Repeat, Some(MenuAct::Repeat(0))),
                (E::Orient, call("path.orient paths=Path_10")),
                (E::SelectTargets, call("select targets=path:Path_10")),
                (E::AutoConfigure, None),
                (E::Reach, Some(MenuAct::Reach)),
                (E::Optimize, Some(MenuAct::Optimize(0))),
                (
                    E::CalledFromMain(false),
                    call("path.main paths=Path_10 on=false"),
                ),
                (E::Cut, Some(MenuAct::Window(Command::Cut))),
                (E::Copy, Some(MenuAct::Window(Command::Copy))),
                (E::Paste, Some(MenuAct::Window(Command::Paste))),
                (E::Duplicate, Some(MenuAct::Duplicate(names.clone()))),
                (E::Rename, Some(MenuAct::Rename(names.clone()))),
                (
                    E::RenameTargets,
                    Some(MenuAct::RenameTargets(names.clone())),
                ),
                (E::Earlier, call("path.order paths=Path_10 up=true")),
                (E::Later, call("path.order paths=Path_10 down=true")),
                (E::Delete, Some(MenuAct::DeletePaths(names))),
            ],
        );

        // Too few moves for some entries.
        let short = station_paths(&["Path_20"], 1);
        check_paths(
            &short,
            vec![
                (E::Reverse, None),
                (E::Orient, None),
                (E::Align, Some(MenuAct::Align(short.keys.clone()))),
            ],
        );
        let empty = station_paths(&["Path_20"], 0);
        check_paths(
            &empty,
            vec![
                (E::Align, None),
                (E::Repeat, None),
                (E::SelectTargets, None),
                (E::Optimize, None),
                (E::RenameTargets, None),
            ],
        );

        // Several paths: the entries for one path are disabled, the others
        // act on every path named, in one command.
        let two = station_paths(&["Path_10", "Path_20"], 3);
        let names = two.names.clone();
        check_paths(
            &two,
            vec![
                (E::Simulate, None),
                (E::Repeat, None),
                (E::Optimize, None),
                (
                    E::SpeedAll("v200".into()),
                    call("moves.set moves=Path_10:*,Path_20:* speed=v200"),
                ),
                (E::Reverse, call("path.reverse paths=Path_10,Path_20")),
                (E::Orient, call("path.orient paths=Path_10,Path_20")),
                (
                    E::SelectTargets,
                    call("select targets=path:Path_10,path:Path_20"),
                ),
                (
                    E::CalledFromMain(true),
                    call("path.main paths=Path_10,Path_20 on=true"),
                ),
                (E::Earlier, call("path.order paths=Path_10,Path_20 up=true")),
                (E::Later, call("path.order paths=Path_10,Path_20 down=true")),
                (E::Rename, Some(MenuAct::Rename(names.clone()))),
                (E::Delete, Some(MenuAct::DeletePaths(names))),
            ],
        );

        // A backup's routine: no station-only entries; Auto-configure.
        let routine = PathMenu {
            index: 4,
            names: vec!["Seam_1".to_owned()],
            keys: vec![SelKey::CellRoutine(4)],
            moves: 7,
            backup: true,
            runnable: true,
            in_main: None,
            speeds: &[],
            zones: &[],
        };
        check_paths(
            &routine,
            vec![
                (E::Simulate, Some(MenuAct::Simulate(4))),
                (E::KindAll("l"), call("moves.set moves=Seam_1:* kind=l")),
                (E::Reverse, call("path.reverse paths=Seam_1")),
                (E::Orient, None),
                (E::AutoConfigure, Some(MenuAct::AutoConf(4))),
                (E::Reach, None),
                (E::CalledFromMain(true), None),
                (E::Earlier, None),
                (E::Later, None),
                (E::Rename, Some(MenuAct::Rename(vec!["Seam_1".to_owned()]))),
            ],
        );
        // A routine with parameters cannot run on its own.
        let with_params = PathMenu {
            runnable: false,
            ..routine
        };
        check_paths(&with_params, vec![(E::Simulate, None)]);
    }

    #[test]
    fn move_entries_map_to_engine_calls() {
        use MoveEntry as E;
        let target = Some(SelKey::Target(TargetId(7)));
        let one = MoveMenu {
            refs: vec!["Path_10:2".to_owned()],
            speed: "v200",
            zone: "z1",
            target,
            speeds: &[],
            zones: &[],
        };
        let table = [
            (
                E::Speed("v500".into()),
                call("moves.set moves=Path_10:2 speed=v500"),
            ),
            (
                E::Zone("z10".into()),
                call("moves.set moves=Path_10:2 zone=z10"),
            ),
            (E::Kind("j"), call("moves.set moves=Path_10:2 kind=j")),
            (E::Kind("x"), None),
            (
                E::RobotTo,
                Some(MenuAct::RobotTo(SelKey::Target(TargetId(7)))),
            ),
            (E::Cut, Some(MenuAct::Window(Command::Cut))),
            (E::Copy, Some(MenuAct::Window(Command::Copy))),
            (E::Paste, Some(MenuAct::Window(Command::Paste))),
            (E::Duplicate, Some(MenuAct::Window(Command::Duplicate))),
            (E::RenameTarget, Some(MenuAct::Rename(one.refs.clone()))),
        ];
        for (entry, want) in table {
            assert_eq!(move_entry_act(&one, entry.clone()), want, "{entry:?}");
        }
        // Several moves (of a station path and a backup's routine alike):
        // the robot goes to one target only; the rest act on all.
        let several = MoveMenu {
            refs: vec!["Seam_1:2".to_owned(), "Seam_1:3".to_owned()],
            ..one
        };
        assert_eq!(move_entry_act(&several, E::RobotTo), None);
        assert_eq!(
            move_entry_act(&several, E::Speed("v100".into())),
            call("moves.set moves=Seam_1:2,Seam_1:3 speed=v100")
        );
        assert_eq!(
            move_entry_act(&several, E::RenameTarget),
            Some(MenuAct::Rename(several.refs.clone()))
        );
        // A move without a named target (an Offs(...) expression).
        let no_target = MoveMenu {
            refs: vec!["Seam_1:1".to_owned()],
            target: None,
            ..several
        };
        assert_eq!(move_entry_act(&no_target, E::RobotTo), None);
        assert_eq!(move_entry_act(&no_target, E::RenameTarget), None);
    }

    #[test]
    fn target_entries_map_to_engine_calls() {
        use TargetEntry as E;
        let key = SelKey::Target(TargetId(3));
        let one = TargetMenu {
            names: vec!["Target_10".to_owned()],
            keys: vec![key],
            key,
            add_to: Some("Path_10".to_owned()),
            used: 1,
            backup: false,
        };
        let table = [
            (E::MoveWindow, Some(MenuAct::Move(vec![key]))),
            (E::Align, Some(MenuAct::Align(vec![key]))),
            (E::FlipZ, call("target.flip targets=Target_10")),
            (E::SpinZ(90.0), call("target.spin targets=Target_10 deg=90")),
            (
                E::AlongToolZ(-10.0),
                call("target.standoff targets=Target_10 mm=-10"),
            ),
            (E::SelectPathsUsing, call("select paths=using:Target_10")),
            (E::SelectMovesUsing, call("select moves=using:Target_10")),
            (E::RobotTo, Some(MenuAct::RobotTo(key))),
            (E::Configurations, None),
            (
                E::AddToPath("j"),
                call("path.add path=Path_10 target=Target_10 kind=j"),
            ),
            (E::AddToPath("c"), None),
            (E::PathFromTargets, None),
            (E::Reach, Some(MenuAct::Reach)),
            (E::Cut, Some(MenuAct::Window(Command::Cut))),
            (E::Copy, Some(MenuAct::Window(Command::Copy))),
            (E::Duplicate, Some(MenuAct::Window(Command::Duplicate))),
            (E::Rename, Some(MenuAct::Rename(one.names.clone()))),
            (E::Delete, Some(MenuAct::DeleteTargets(one.names.clone()))),
        ];
        for (entry, want) in table {
            assert_eq!(target_entry_act(&one, entry.clone()), want, "{entry:?}");
        }
        // An unused target: nothing uses it to select.
        let unused = TargetMenu { used: 0, ..one };
        assert_eq!(target_entry_act(&unused, E::SelectPathsUsing), None);
        assert_eq!(target_entry_act(&unused, E::SelectMovesUsing), None);
        // Several: one-target entries are disabled; a path through them.
        let keys = vec![key, SelKey::Target(TargetId(4))];
        let two = TargetMenu {
            names: vec!["Target_10".to_owned(), "Target_20".to_owned()],
            keys: keys.clone(),
            ..unused
        };
        assert_eq!(target_entry_act(&two, E::RobotTo), None);
        assert_eq!(target_entry_act(&two, E::AddToPath("l")), None);
        assert_eq!(
            target_entry_act(&two, E::PathFromTargets),
            call("path.from-targets targets=Target_10,Target_20 nearest=true")
        );
        assert_eq!(
            target_entry_act(&two, E::FlipZ),
            call("target.flip targets=Target_10,Target_20")
        );
        assert_eq!(
            target_entry_act(&two, E::SelectMovesUsing),
            call("select moves=using:Target_10,using:Target_20")
        );
        assert_eq!(
            target_entry_act(&two, E::MoveWindow),
            Some(MenuAct::Move(keys))
        );
        // A backup's target: its configurations; no station-only entries.
        let cell = TargetMenu {
            names: vec!["pEdge".to_owned()],
            keys: vec![SelKey::CellTarget(1)],
            key: SelKey::CellTarget(1),
            add_to: None,
            used: 1,
            backup: true,
        };
        assert_eq!(
            target_entry_act(&cell, E::Configurations),
            Some(MenuAct::Configurations(1))
        );
        assert_eq!(target_entry_act(&cell, E::Reach), None);
        assert_eq!(target_entry_act(&cell, E::AddToPath("j")), None);
        assert_eq!(
            target_entry_act(&cell, E::SpinZ(-45.0)),
            call("target.spin targets=pEdge deg=-45")
        );
    }
}
