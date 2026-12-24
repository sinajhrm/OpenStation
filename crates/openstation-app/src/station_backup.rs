//! Station backups: one `.osbackup` file (the `backup` crate's station
//! backup format 1) holding a station and everything it needs to reopen
//! and run identically, made, checked and restored as a whole.
//!
//! # What goes in
//!
//! ```text
//! OSBACKUP.txt                      the format's description (backup::osbackup)
//! station/station.json              the .ostation text, each mesh replaced by {"geometry":"<hex>"};
//!                                   with a linked controller backup, backup.origin = "controller/<name>"
//! geometry/<hex>.json               one file per distinct mesh, <hex> = SHA-256 of the file
//! rapid/<task>/<file>               the RAPID code: a station's exported module, or every module of an
//!                                   opened backup's motion task with its current text in its own encoding
//! controller/<name>.tar             the linked controller backup's .tar, byte for byte, or
//! controller/<name>/...             the linked controller backup folder's files and folders
//! settings/simulation.txt           the run settings that change the run's log
//! MANIFEST.sha256                   the SHA-256 manifest (backup::osbackup)
//! ```
//!
//! The station JSON is handled without knowing its sections: [`split`] and
//! [`join`] touch only `meshes[i]` and `backup.origin`, and everything else
//! passes through as it is, so a section a later station version adds (or
//! one this build does not know) is carried byte for byte. A backup is only
//! written when `join(split(station))` gives the station file back byte for
//! byte.
//!
//! The controller backup comes from memory (what was read when it was
//! opened), not from its folder on disk: a backup that was moved or changed
//! on disk since does not change what is saved. Module edits not yet
//! written into it are in the station JSON (`backup.edits`).
//!
//! # Restore
//!
//! [`restore`] checks the whole file first (every byte, the `backup`
//! crate's order of checks), then writes the station file and the
//! controller backup into a folder in one step through the `backup` crate's
//! restore engine: the folder appears complete or stays as it was, and only
//! a folder OpenStation restored before can be replaced. `rapid/` and
//! `settings/` are checked but not written: the settings come back to the
//! caller, and `rapid/` is compared with what the restored station gives.
//! The restored station is loaded once, and [`restore_loaded`] hands it on
//! so that opening it does not load it again.
//!
//! In the window the work runs in the background: [`create_with`] and
//! [`restore_loaded`] report their steps to a [`Progress`] and read its
//! Cancel before they write; [`restore_folder`] tells the window which
//! question to ask about the folder chosen for a restore.
//!
//! The full story: docs/decisions.md, packages M7-a5 and M7-a8.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use backup::irc5::{self, Source};
use backup::osbackup::{self, GEOMETRY_DIR, Header};
use backup::restore::{self, Existing, Fault, RestoreError, Tree};
use backup::safe_path::{self, Limits};

use crate::hook::AppAutomation;
use crate::i18n::{WorkText, fill, tw};
use crate::imported::RunSettings;
use crate::jobs::Progress;
use crate::jsonio::{self, Json};
use crate::state::AppState;

/// The station file inside a backup.
pub const STATION_JSON: &str = "station/station.json";
/// The folder of the RAPID code.
pub const RAPID_DIR: &str = "rapid/";
/// The folder of the linked controller backup.
pub const CONTROLLER_DIR: &str = "controller/";
/// The run settings.
pub const SETTINGS_FILE: &str = "settings/simulation.txt";
/// The station's file name when it has none that can be used.
pub const DEFAULT_STATION_FILE: &str = "station.ostation";
/// The task folder of a station's RAPID code: the station's program runs
/// in the motion task `T_ROB1`, as its transfer package says.
const STATION_TASK: &str = "T_ROB1";
/// The controller backup's name when its own cannot be used.
const DEFAULT_CONTROLLER: &str = "backup";

/// The settings of a run that change its log, saved in a backup.
#[derive(Debug, Clone, PartialEq)]
pub struct SimulationSettings {
    /// Entry routine, start joints, speed override, warm start.
    pub run: RunSettings,
    /// The opened controller backup's response time of simulated inputs
    /// (`Some(None)`: an unanswered wait is an error); `None` without a
    /// controller backup.
    pub input_response_s: Option<Option<f64>>,
}

impl SimulationSettings {
    /// The settings the next run of `state` uses: `main`, from the robot's
    /// joints, full speed, no warm start, and the opened controller
    /// backup's input response.
    #[must_use]
    pub fn of_state(state: &AppState) -> Self {
        Self {
            run: RunSettings {
                start_joints: state.robot.as_ref().map_or([0.0; 6], |r| r.joints),
                ..RunSettings::default()
            },
            input_response_s: state.cell.as_ref().map(|c| c.response_s),
        }
    }

    /// The settings of the app's last run, when it recorded how it was
    /// started: its entry, start joints, speed override and warm start
    /// together (a run moves the robot to where it ends, so the robot's
    /// joints after it are not where it started). Otherwise
    /// [`SimulationSettings::of_state`]: start joints are never paired with
    /// settings of another run.
    #[must_use]
    pub fn of_app(app: &AppAutomation) -> Self {
        let mut settings = Self::of_state(&app.state);
        if let Some(run) = app.last_sim.as_ref().and_then(|s| s.run()) {
            settings.run = run.clone();
        }
        settings
    }

    /// `settings/simulation.txt`: `key: value` lines, numbers in Rust's
    /// shortest form that reads back to the same value.
    #[must_use]
    pub fn to_text(&self) -> String {
        let joints: Vec<String> = self.run.start_joints.iter().map(f64::to_string).collect();
        let mut text = format!(
            "entry: {}\nstart-joints-rad: {}\nspeed-override: {}\nwarm-start: {}\n",
            self.run.entry,
            joints.join(","),
            self.run.speed_override,
            self.run.warm_start
        );
        if let Some(response) = self.input_response_s {
            let value = response.map_or_else(|| "none".to_owned(), |s| s.to_string());
            text.push_str(&format!("input-response-s: {value}\n"));
        }
        text
    }

    /// Read [`SimulationSettings::to_text`]. Keys it does not know are
    /// passed over; a key that is missing keeps its default.
    ///
    /// # Errors
    /// The line that cannot be read and why.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut out = Self {
            run: RunSettings::default(),
            input_response_s: None,
        };
        let bad =
            |n: usize, why: &str| fill(tw(WorkText::BackupBadSetting), &[&n.to_string(), why]);
        let number = |n: usize, v: &str| -> Result<f64, String> {
            v.trim()
                .parse::<f64>()
                .ok()
                .filter(|x| x.is_finite())
                .ok_or_else(|| bad(n, &format!("{v:?} is not a number")))
        };
        for (i, line) in text.lines().enumerate() {
            let n = i + 1;
            let Some((key, value)) = line.split_once(": ") else {
                if line.trim().is_empty() {
                    continue;
                }
                return Err(bad(n, "it is not a key: value line"));
            };
            match key {
                "entry" if !value.trim().is_empty() => value.trim().clone_into(&mut out.run.entry),
                "entry" => return Err(bad(n, "the entry routine is empty")),
                "start-joints-rad" => {
                    let values: Vec<f64> = value
                        .split(',')
                        .map(|v| number(n, v))
                        .collect::<Result<_, _>>()?;
                    out.run.start_joints = <[f64; 6]>::try_from(values)
                        .map_err(|v| bad(n, &format!("{} joint values, not 6", v.len())))?;
                }
                "speed-override" => {
                    let v = number(n, value)?;
                    if !(v > 0.0 && v <= 1.0) {
                        return Err(bad(n, "the speed override is not above 0 and at most 1"));
                    }
                    out.run.speed_override = v;
                }
                "warm-start" => {
                    out.run.warm_start = match value.trim() {
                        "true" => true,
                        "false" => false,
                        other => return Err(bad(n, &format!("{other:?} is not true or false"))),
                    };
                }
                "input-response-s" => {
                    out.input_response_s = Some(match value.trim() {
                        "none" => None,
                        v => Some(number(n, v)?).filter(|s| *s >= 0.0).map_or_else(
                            || Err(bad(n, "the response time is below 0")),
                            |s| Ok(Some(s)),
                        )?,
                    });
                }
                _ => {}
            }
        }
        Ok(out)
    }
}

/// What [`create`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateSummary {
    /// Files in the backup (its description and manifest not counted).
    pub files: usize,
    /// Geometry files among them (distinct meshes).
    pub geometry: usize,
    /// RAPID modules among them.
    pub rapid: usize,
    /// Files of the linked controller backup among them (one for a `.tar`).
    pub controller_files: usize,
    /// Size of the backup file.
    pub bytes: u64,
}

/// What [`verify`] found in a sound backup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// What its `OSBACKUP.txt` says.
    pub header: Header,
    /// Its files (description and manifest not counted).
    pub files: usize,
    /// Geometry files among them.
    pub geometry: usize,
    /// It carries a controller backup.
    pub has_controller: bool,
}

/// What [`restore`] did.
#[derive(Debug, Clone, PartialEq)]
pub struct Restored {
    /// The restored station file.
    pub station: PathBuf,
    /// The restored controller backup, when the backup carries one.
    pub controller: Option<PathBuf>,
    /// The run settings saved with it (the defaults from the station when
    /// it holds none; a note says so).
    pub settings: SimulationSettings,
    /// Files written into the folder (the restore mark not counted).
    pub files: usize,
    /// A folder restored before was replaced.
    pub replaced: bool,
    /// The RAPID in the backup is what the restored station gives.
    pub rapid_matches: bool,
    /// Sentences for the user (RAPID differences, missing settings, the
    /// restore engine's notes).
    pub notes: Vec<String>,
}

/// Where `backup.origin` points in [`join`]'s output.
#[derive(Debug, Clone, Copy)]
enum Origin<'a> {
    /// As the station JSON has it.
    Keep,
    /// A relative `controller/...` origin made absolute under this folder.
    Under(&'a Path),
    /// This exact text (a `controller/...` origin only).
    Set(&'a str),
}

fn json_error(e: &jsonio::JsonError) -> String {
    fill(tw(WorkText::BackupBadJson), &[&e.to_string()])
}

/// The `backup.origin` member of a station document, when it has one.
fn origin_mut(doc: &mut Json) -> Option<&mut Json> {
    let Json::Obj(members) = doc else {
        return None;
    };
    let (_, backup) = members.iter_mut().find(|(k, _)| k == "backup")?;
    let Json::Obj(fields) = backup else {
        return None;
    };
    fields
        .iter_mut()
        .find(|(k, _)| k == "origin")
        .map(|(_, v)| v)
}

/// The station's `meshes` array, when it has one.
fn meshes_mut(doc: &mut Json) -> Option<&mut Vec<Json>> {
    let Json::Obj(members) = doc else {
        return None;
    };
    match members.iter_mut().find(|(k, _)| k == "meshes") {
        Some((_, Json::Arr(items))) => Some(items),
        _ => None,
    }
}

/// Take a station file apart: the station JSON with every mesh replaced by
/// `{"geometry":"<hex>"}`, and the geometry files (`geometry/<hex>.json`,
/// one per distinct mesh text, `<hex>` its SHA-256) by name. When `origin`
/// is given, `backup.origin` is set to it. Nothing else is touched: every
/// other section passes through as it is.
fn split(
    ostation: &str,
    origin: Option<&str>,
) -> Result<(String, BTreeMap<String, Vec<u8>>), String> {
    let mut doc = jsonio::parse(ostation).map_err(|e| json_error(&e))?;
    let mut geometry: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    if let Some(meshes) = meshes_mut(&mut doc) {
        for mesh in meshes.iter_mut() {
            let text = jsonio::write(mesh).map_err(|e| json_error(&e))?;
            let hex = backup::sha256::hex_digest(text.as_bytes());
            geometry
                .entry(format!("{GEOMETRY_DIR}{hex}.json"))
                .or_insert_with(|| text.into_bytes());
            *mesh = Json::Obj(vec![("geometry".to_owned(), Json::Str(hex))]);
        }
    }
    if let (Some(origin), Some(slot)) = (origin, origin_mut(&mut doc)) {
        *slot = Json::Str(origin.to_owned());
    }
    let station = jsonio::write(&doc).map_err(|e| json_error(&e))?;
    Ok((station, geometry))
}

/// Put a station file back together from [`split`]'s parts (`geometry`
/// keyed by archive path), with `backup.origin` as `origin` says.
fn join(
    station_json: &str,
    geometry: &BTreeMap<String, Vec<u8>>,
    origin: Origin<'_>,
) -> Result<String, String> {
    let mut doc = jsonio::parse(station_json).map_err(|e| json_error(&e))?;
    if let Some(meshes) = meshes_mut(&mut doc) {
        for mesh in meshes.iter_mut() {
            let hex = match mesh {
                Json::Obj(fields) if fields.len() == 1 && fields[0].0 == "geometry" => {
                    match &fields[0].1 {
                        Json::Str(hex) => hex.clone(),
                        _ => continue,
                    }
                }
                _ => continue,
            };
            let name = format!("{GEOMETRY_DIR}{hex}.json");
            let bytes = geometry
                .get(&name)
                .ok_or_else(|| fill(tw(WorkText::BackupMissingGeometry), &[&name]))?;
            let text = std::str::from_utf8(bytes)
                .map_err(|_| fill(tw(WorkText::BackupNotText), &[&name]))?;
            *mesh = jsonio::parse(text).map_err(|e| json_error(&e))?;
        }
    }
    if let Some(slot) = origin_mut(&mut doc)
        && let Json::Str(current) = slot
        && current.starts_with(CONTROLLER_DIR)
    {
        match origin {
            Origin::Keep => {}
            Origin::Set(text) => text.clone_into(current),
            Origin::Under(folder) => {
                let path = current
                    .split('/')
                    .filter(|p| !p.is_empty())
                    .fold(folder.to_path_buf(), |p, part| p.join(part));
                *current = path.to_string_lossy().into_owned();
            }
        }
    }
    jsonio::write(&doc).map_err(|e| json_error(&e))
}

/// The file name the station has, when it can be used as a file name in a
/// folder; else [`DEFAULT_STATION_FILE`].
fn station_file_name(state: &AppState) -> String {
    state
        .station_path
        .as_ref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .filter(|n| one_part(n))
        .map_or_else(|| DEFAULT_STATION_FILE.to_owned(), str::to_owned)
}

/// True when `name` is one safe file or folder name.
fn one_part(name: &str) -> bool {
    !name.contains('/') && safe_path::check(name, &Limits::DEFAULT).is_ok()
}

/// The RAPID code a station gives, as the backup holds it under `rapid/`:
/// with a controller backup open, every module of its motion task with its
/// current text in the module's own encoding; otherwise the station's
/// program as the code export writes it (its synchronized code, or the
/// generated code when it was never synchronized). Empty when the station
/// has no program that generates.
#[must_use]
pub fn rapid_files(state: &AppState) -> Vec<(String, Vec<u8>)> {
    if let Some(cell) = &state.cell {
        return cell
            .modules
            .iter()
            .map(|m| {
                let bytes = irc5::encode_text(&m.text, m.encoding)
                    .unwrap_or_else(|| m.text.clone().into_bytes());
                (
                    format!("{RAPID_DIR}{}/{}", cell.task_name, m.file_name),
                    bytes,
                )
            })
            .collect();
    }
    let code = state.rapid_for_export().ok().or_else(|| {
        crate::program::generate_source(&state.station, state.robot.as_ref(), &state.program).ok()
    });
    code.map(|code| {
        vec![(
            format!(
                "{RAPID_DIR}{STATION_TASK}/{}.mod",
                state.program.module_name
            ),
            code.into_bytes(),
        )]
    })
    .unwrap_or_default()
}

/// The linked controller backup as backup members: its files with their
/// bytes, its folders, and the `controller/...` path the station's origin
/// takes.
struct ControllerPart {
    origin: String,
    files: Vec<(String, Vec<u8>)>,
    dirs: Vec<String>,
}

fn controller_part(cell: &crate::imported::ImportedCell) -> ControllerPart {
    let raw = cell
        .origin
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let stem = raw
        .len()
        .checked_sub(4)
        .filter(|&i| raw.is_char_boundary(i) && raw[i..].eq_ignore_ascii_case(".tar"))
        .map_or(raw, |i| &raw[..i]);
    match cell.backup_source() {
        Source::Tar(bytes) => {
            let name = if one_part(raw) && raw.len() > stem.len() {
                raw.to_owned()
            } else if one_part(stem) {
                format!("{stem}.tar")
            } else {
                format!("{DEFAULT_CONTROLLER}.tar")
            };
            let path = format!("{CONTROLLER_DIR}{name}");
            ControllerPart {
                origin: path.clone(),
                files: vec![(path, bytes.to_vec())],
                dirs: Vec::new(),
            }
        }
        Source::Folder {
            prefix,
            files,
            dirs,
        } => {
            let name = if one_part(stem) {
                stem
            } else {
                DEFAULT_CONTROLLER
            };
            let root = format!("{CONTROLLER_DIR}{name}");
            let mut out_dirs: Vec<String> =
                dirs.iter().map(|d| format!("{root}/{prefix}{d}")).collect();
            if files.is_empty() {
                out_dirs.push(root.clone());
            }
            ControllerPart {
                files: files
                    .iter()
                    .map(|(k, v)| (format!("{root}/{prefix}{k}"), v.clone()))
                    .collect(),
                dirs: out_dirs,
                origin: root,
            }
        }
    }
}

/// The bytes of a station backup of `state` with `settings`, and what it
/// holds. With `controller` and a controller backup open, the controller
/// backup goes in and the station links it there.
///
/// # Errors
/// A sentence: the station cannot be saved, would not come back byte for
/// byte, or holds a name or size the backup format refuses.
pub fn build(
    state: &AppState,
    settings: &SimulationSettings,
    controller: bool,
) -> Result<(Vec<u8>, CreateSummary), String> {
    let text = crate::archive::save_text(state).map_err(|e| e.to_string())?;
    build_text(state, &text, settings, controller)
}

/// [`build`] with the station file's text given (`text` is what
/// [`crate::archive::save_text`] writes for `state`; tests give other
/// text to show that sections pass through).
fn build_text(
    state: &AppState,
    text: &str,
    settings: &SimulationSettings,
    controller: bool,
) -> Result<(Vec<u8>, CreateSummary), String> {
    let part = state
        .cell
        .as_ref()
        .filter(|_| controller)
        .map(controller_part);
    let (station_json, geometry) = split(text, part.as_ref().map(|p| p.origin.as_str()))?;
    // The station must come back byte for byte, its origin as it was.
    let original_origin = state
        .cell
        .as_ref()
        .map(|c| c.origin.to_string_lossy().into_owned());
    let back = join(
        &station_json,
        &geometry,
        original_origin
            .as_deref()
            .filter(|_| part.is_some())
            .map_or(Origin::Keep, Origin::Set),
    )?;
    if back != text {
        return Err(tw(WorkText::BackupRoundTrip).to_owned());
    }
    let rapid = rapid_files(state);
    let mut summary = CreateSummary {
        files: 0,
        geometry: geometry.len(),
        rapid: rapid.len(),
        controller_files: part.as_ref().map_or(0, |p| p.files.len()),
        bytes: 0,
    };
    let mut files: Vec<(String, Vec<u8>)> =
        Vec::with_capacity(3 + geometry.len() + rapid.len() + summary.controller_files);
    files.push((STATION_JSON.to_owned(), station_json.into_bytes()));
    files.extend(geometry);
    files.extend(rapid);
    files.push((SETTINGS_FILE.to_owned(), settings.to_text().into_bytes()));
    let mut dirs = Vec::new();
    if let Some(part) = part {
        files.extend(part.files);
        dirs = part.dirs;
    }
    summary.files = files.len();
    let robotware = state
        .cell
        .as_ref()
        .and_then(|c| c.robotware.clone())
        .or_else(|| Some(state.program.robotware.clone()))
        .filter(|rw| !rw.trim().is_empty() && !rw.contains(['\n', '\r']));
    let header = Header::new(station_file_name(state), robotware);
    let bytes =
        osbackup::create(&header, &files, &dirs, &Limits::DEFAULT).map_err(|e| e.to_string())?;
    summary.bytes = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    Ok((bytes, summary))
}

/// Write a station backup of `state` to the file `dest` (replacing an
/// existing file in one step: it holds the old backup or the new one,
/// never a part). See [`build`].
///
/// # Errors
/// As [`build`]; `dest` is a folder or cannot be written.
pub fn create(
    state: &AppState,
    settings: &SimulationSettings,
    dest: &Path,
    controller: bool,
) -> Result<CreateSummary, String> {
    create_with(state, settings, dest, controller, None)
}

/// [`create`] reporting its steps to `progress` (the window's background
/// task). Its Cancel is read once the backup is built, before the file is
/// written: a cancelled backup writes nothing.
///
/// # Errors
/// As [`create`]; cancelled before writing.
pub fn create_with(
    state: &AppState,
    settings: &SimulationSettings,
    dest: &Path,
    controller: bool,
    progress: Option<&Progress>,
) -> Result<CreateSummary, String> {
    if dest.is_dir() {
        return Err(fill(
            tw(WorkText::BackupDestIsFolder),
            &[&dest.display().to_string()],
        ));
    }
    phase(progress, WorkText::BackupPhaseBuild);
    let (bytes, summary) = build(state, settings, controller)?;
    if progress.is_some_and(Progress::cancelled) {
        return Err(tw(WorkText::BackupCancelled).to_owned());
    }
    phase(progress, WorkText::BackupPhaseWrite);
    crate::fsutil::write_atomic(dest, &bytes).map_err(|e| {
        fill(
            tw(WorkText::BackupWriteFailed),
            &[&dest.display().to_string(), &e.to_string()],
        )
    })?;
    Ok(summary)
}

/// Say what the work does now, when someone watches.
fn phase(progress: Option<&Progress>, what: WorkText) {
    if let Some(p) = progress {
        p.set_phase(tw(what));
    }
}

/// What a folder chosen for a restore is, by the restore engine's rule
/// (`backup::restore`): a missing folder or an empty one is restored into,
/// a folder that holds the restore mark only with Replace, and anything
/// else is refused. The window asks its question from this; the restore
/// itself decides again when it writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreFolder {
    /// Nothing there yet: the folder is made.
    Missing,
    /// An empty folder.
    Empty,
    /// A folder OpenStation restored before (it holds the restore mark):
    /// it can be replaced.
    Restored,
    /// A folder with content OpenStation did not restore: never replaced.
    Taken,
    /// A file or a link.
    NotAFolder,
    /// It could not be looked at or listed (no permission, a name the
    /// system refuses, …): the kind of error says why. Never replaced.
    Unreadable(std::io::ErrorKind),
}

impl RestoreFolder {
    /// A restore without Replace writes there.
    #[must_use]
    pub fn is_free(self) -> bool {
        matches!(self, Self::Missing | Self::Empty)
    }
}

/// [`RestoreFolder`] of `to`, looked at without following a link.
#[must_use]
pub fn restore_folder(to: &Path) -> RestoreFolder {
    let meta = match std::fs::symlink_metadata(to) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return RestoreFolder::Missing,
        Err(e) => return RestoreFolder::Unreadable(e.kind()),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return RestoreFolder::NotAFolder;
    }
    let mut entries = match std::fs::read_dir(to) {
        Ok(entries) => entries,
        Err(e) => return RestoreFolder::Unreadable(e.kind()),
    };
    if entries.next().is_none() {
        return RestoreFolder::Empty;
    }
    let marked = std::fs::symlink_metadata(to.join(restore::MARKER)).is_ok_and(|m| m.is_file());
    if marked {
        RestoreFolder::Restored
    } else {
        RestoreFolder::Taken
    }
}

/// Read and check a station backup file: every check of the format, then
/// that it holds a station.
fn open(path: &Path) -> Result<osbackup::Verified, String> {
    let verified = osbackup::open_file(path, &Limits::DEFAULT).map_err(|e| e.to_string())?;
    if !verified.files().contains_key(STATION_JSON) {
        return Err(tw(WorkText::BackupNoStation).to_owned());
    }
    Ok(verified)
}

/// Check a station backup file without writing anything.
///
/// # Errors
/// The precise reason it cannot be used (the region and byte offset, or
/// the file, at fault).
pub fn verify(path: &Path) -> Result<Checked, String> {
    let verified = open(path)?;
    let files = verified.files();
    Ok(Checked {
        header: verified.header().clone(),
        files: files.len(),
        geometry: files.keys().filter(|k| k.starts_with(GEOMETRY_DIR)).count(),
        has_controller: files.keys().any(|k| k.starts_with(CONTROLLER_DIR))
            || verified
                .dirs()
                .iter()
                .any(|d| format!("{d}/").starts_with(CONTROLLER_DIR)),
    })
}

/// Restore a station backup into the folder `to`: the station file and the
/// linked controller backup, written in one step (see the module comment).
/// `to` may be missing or an empty folder; with `replace`, also a folder an
/// earlier restore made. Anything else is refused and left as it was.
///
/// # Errors
/// The backup's precise fault, or why the folder was refused or could not
/// be written; the folder is as it was.
pub fn restore(path: &Path, to: &Path, replace: bool) -> Result<Restored, String> {
    restore_with(path, to, replace, Fault::None)
}

/// The restored station as [`restore_loaded`] loaded it, or why it could
/// not be loaded.
pub type Loaded = Result<AppState, String>;

/// [`restore`], also giving the restored station as the restore loaded it
/// (for its notes), so that opening it needs no second load: the station
/// file and its linked controller backup are read and built once.
/// `progress` gets the steps; its Cancel is read before the folder is
/// written (a cancelled restore writes nothing).
///
/// # Errors
/// As [`restore`]; cancelled before writing.
pub fn restore_loaded(
    path: &Path,
    to: &Path,
    replace: bool,
    progress: Option<&Progress>,
) -> Result<(Restored, Loaded), String> {
    restore_inner(path, to, replace, Fault::None, progress)
}

/// [`restore`] with a test fault in the restore engine.
///
/// # Errors
/// As [`restore`]; the fault's own error.
#[doc(hidden)]
pub fn restore_with(
    path: &Path,
    to: &Path,
    replace: bool,
    fault: Fault,
) -> Result<Restored, String> {
    restore_inner(path, to, replace, fault, None).map(|(restored, _)| restored)
}

fn restore_inner(
    path: &Path,
    to: &Path,
    replace: bool,
    fault: Fault,
    progress: Option<&Progress>,
) -> Result<(Restored, Loaded), String> {
    phase(progress, WorkText::BackupPhaseCheck);
    let verified = open(path)?;
    let (header, mut files, dirs) = verified.into_parts();
    let to = std::path::absolute(to).unwrap_or_else(|_| to.to_path_buf());
    let mut notes = Vec::new();
    let station_name = if one_part(&header.station) {
        header.station.clone()
    } else {
        notes.push(fill(
            tw(WorkText::BackupStationRenamed),
            &[&safe_path::shown(&header.station)],
        ));
        DEFAULT_STATION_FILE.to_owned()
    };
    let station_json = files
        .get(STATION_JSON)
        .map(|b| std::str::from_utf8(b))
        .transpose()
        .map_err(|_| fill(tw(WorkText::BackupNotText), &[STATION_JSON]))?
        .ok_or_else(|| tw(WorkText::BackupNoStation).to_owned())?;
    // The geometry files are looked up among all files by their path.
    let joined = join(station_json, &files, Origin::Under(&to))?;
    // The run settings are read before anything is written: every check
    // that can refuse the backup comes before the folder is touched.
    let saved_settings = files
        .get(SETTINGS_FILE)
        .map(|bytes| {
            let text = std::str::from_utf8(bytes)
                .map_err(|_| fill(tw(WorkText::BackupNotText), &[SETTINGS_FILE]))?;
            SimulationSettings::parse(text)
        })
        .transpose()?;

    // The folder: the station file and the controller backup, whose files
    // are moved out of `files` (not copied): the paths that start with
    // "controller/" are one range of keys, ending before "controller0"
    // ('0' follows '/').
    let mut tree_files = files.split_off(CONTROLLER_DIR);
    let mut after = tree_files.split_off("controller0");
    files.append(&mut after);
    let controller = tree_files
        .keys()
        .map(String::as_str)
        .chain(dirs.iter().map(String::as_str))
        .find_map(|p| {
            let rest = p.strip_prefix(CONTROLLER_DIR)?;
            rest.split('/').next().filter(|n| !n.is_empty())
        })
        .map(|name| to.join("controller").join(name));
    let tree_dirs: Vec<String> = dirs
        .iter()
        .filter(|d| format!("{d}/").starts_with(CONTROLLER_DIR))
        .cloned()
        .collect();
    tree_files.insert(station_name.clone(), joined.clone().into_bytes());
    let existing = if replace {
        Existing::Replace
    } else {
        Existing::Refuse
    };
    // The last moment a Cancel leaves everything as it was.
    if progress.is_some_and(Progress::cancelled) {
        return Err(tw(WorkText::BackupCancelled).to_owned());
    }
    phase(progress, WorkText::BackupPhaseRestore);
    let report = restore::restore_tree(
        &Tree::new(&tree_files, &tree_dirs),
        &to,
        existing,
        &Limits::DEFAULT,
        fault,
    )
    .map_err(|e| restore_error(&e, &to))?;
    notes.extend(report.notes);
    if let Some(left) = &report.leftover {
        notes.push(fill(
            tw(WorkText::BackupLeftover),
            &[&left.display().to_string()],
        ));
    }

    // The restored station, loaded once (it opens the restored controller
    // backup it links): the settings' defaults, the RAPID check, and the
    // station that `backup.restore open=true` opens.
    phase(progress, WorkText::BackupPhaseLoad);
    let loaded = crate::archive::load_text(&joined).map_err(|e| e.to_string());
    let settings = match saved_settings {
        Some(settings) => settings,
        None => {
            notes.push(tw(WorkText::BackupNoSettings).to_owned());
            match &loaded {
                Ok(state) => SimulationSettings::of_state(state),
                Err(_) => SimulationSettings {
                    run: RunSettings::default(),
                    input_response_s: None,
                },
            }
        }
    };

    // The RAPID in the backup against what the restored station gives.
    let saved: BTreeMap<&str, &[u8]> = files
        .iter()
        .filter(|(k, _)| k.starts_with(RAPID_DIR))
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let rapid_matches = match &loaded {
        Ok(state) => {
            let given: BTreeMap<String, Vec<u8>> = rapid_files(state).into_iter().collect();
            let before = notes.len();
            for (name, bytes) in &saved {
                match given.get(*name) {
                    Some(g) if g.as_slice() == *bytes => {}
                    Some(_) => notes.push(fill(tw(WorkText::BackupRapidDiffers), &[name])),
                    None => notes.push(fill(tw(WorkText::BackupRapidMissing), &[name])),
                }
            }
            for name in given.keys().filter(|k| !saved.contains_key(k.as_str())) {
                notes.push(fill(tw(WorkText::BackupRapidExtra), &[name]));
            }
            notes.len() == before
        }
        Err(e) => {
            notes.push(fill(tw(WorkText::BackupRapidUnchecked), &[e]));
            false
        }
    };
    let restored = Restored {
        station: to.join(&station_name),
        controller,
        settings,
        files: report.files,
        replaced: report.replaced,
        rapid_matches,
        notes,
    };
    Ok((restored, loaded))
}

/// A restore engine error in words, with the hint that a folder restored
/// before can be replaced.
fn restore_error(e: &RestoreError, to: &Path) -> String {
    let text = e.to_string();
    if matches!(e, RestoreError::DestNotEmpty(_)) && to.join(restore::MARKER).is_file() {
        return fill(tw(WorkText::BackupReplaceHint), &[&text]);
    }
    text
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::imported::write_sample_backup;

    /// A fresh folder of this test's own under the system temp folder.
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-osbackup-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn round_trip(text: &str) {
        let (station, geometry) = split(text, None).unwrap();
        let map: BTreeMap<String, Vec<u8>> = geometry.into_iter().collect();
        assert_eq!(join(&station, &map, Origin::Keep).unwrap(), text);
    }

    fn open_bytes(bytes: Vec<u8>) -> osbackup::Verified {
        osbackup::open(bytes, &Limits::DEFAULT).unwrap()
    }

    #[test]
    fn split_join_is_byte_identical_demo() {
        let state = AppState::demo();
        let text = crate::archive::save_text(&state).unwrap();
        round_trip(&text);
        let (station, geometry) = split(&text, None).unwrap();
        assert!(!geometry.is_empty(), "the demo station has meshes");
        assert!(!station.contains("\"positions\""), "a mesh stayed inline");
        for (name, bytes) in &geometry {
            let hex = backup::sha256::hex_digest(bytes);
            assert_eq!(*name, format!("geometry/{hex}.json"));
            assert!(station.contains(&format!("{{\"geometry\":\"{hex}\"}}")));
        }
    }

    #[test]
    fn split_join_step_plate_station() {
        let mut state = AppState::demo();
        state.add_demo_step_plate().unwrap();
        let text = crate::archive::save_text(&state).unwrap();
        assert!(text.contains("\"circles\"") && text.contains("\"outline\""));
        round_trip(&text);
        let (_, geometry) = split(&text, None).unwrap();
        // The plate's exact edges and circles are in its geometry file.
        assert!(geometry.iter().any(|(_, bytes)| {
            let t = std::str::from_utf8(bytes).unwrap();
            t.contains("\"circles\"") && t.contains("\"outline\"")
        }));
    }

    /// A section this build does not know (a later version's, or one
    /// another package adds to the station file) passes through a backup
    /// and its restore byte for byte, wherever it sits: split and join
    /// touch only the meshes and the controller backup's link.
    #[test]
    fn unknown_section_passes_through() {
        let dir = scratch("unknown-section");
        let state = AppState::demo();
        let text = crate::archive::save_text(&state).unwrap();
        // Written as the station file's own writer writes (jsonio).
        let section = jsonio::write(&Json::Obj(vec![(
            "future".to_owned(),
            Json::Obj(vec![
                (
                    "pairs".to_owned(),
                    Json::Arr(vec![Json::Obj(vec![
                        ("a".to_owned(), Json::Str("x".to_owned())),
                        (
                            "b".to_owned(),
                            Json::Arr(vec![Json::Num(1.5), Json::Num(-0.0), Json::Num(1e-7)]),
                        ),
                    ])]),
                ),
                (
                    "note".to_owned(),
                    Json::Str("caf\u{e9} \"q\"\n\u{1}".to_owned()),
                ),
                ("meshes".to_owned(), Json::Arr(vec![Json::Num(7.0)])),
            ]),
        )]))
        .unwrap();
        let inner = &section[1..section.len() - 1];
        let first = format!("{{{inner},{}", &text[1..]);
        let last = format!("{},{inner}}}", &text[..text.len() - 1]);
        for (i, doc) in [first, last].iter().enumerate() {
            round_trip(doc);
            let (bytes, _) =
                build_text(&state, doc, &SimulationSettings::of_state(&state), true).unwrap();
            let file = dir.join(format!("{i}.osbackup"));
            std::fs::write(&file, &bytes).unwrap();
            let restored = restore(&file, &dir.join(format!("ws{i}")), false).unwrap();
            assert_eq!(std::fs::read_to_string(&restored.station).unwrap(), *doc);
        }
        // Text the station writer would not write (another writer's number
        // and escape forms) cannot come back byte for byte: refused, never
        // saved changed.
        let foreign = format!("{{\"future\":[1e-7,\"caf\\u00e9\"],{}", &text[1..]);
        let err = build_text(
            &state,
            &foreign,
            &SimulationSettings::of_state(&state),
            true,
        )
        .unwrap_err();
        assert_eq!(err, tw(WorkText::BackupRoundTrip));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn meshes_deduplicated_by_content() {
        let mut state = AppState::demo();
        // A second mesh with the same content as a saved part's, under a
        // new part (robot meshes are generated, not saved).
        use station_model::scene::ObjectKind;
        let (mesh, circles) = {
            let obj = state
                .station
                .objects()
                .iter()
                .find(|o| {
                    o.mesh.is_some()
                        && !matches!(
                            o.kind,
                            ObjectKind::Robot | ObjectKind::RobotLink | ObjectKind::Tool
                        )
                })
                .unwrap();
            let id = obj.mesh.unwrap();
            (
                state.station.mesh(id).unwrap().clone(),
                state.station.circles(id).to_vec(),
            )
        };
        let copy = state.station.add_mesh_with_circles(mesh, circles);
        state
            .station
            .add_object(
                "Twin",
                ObjectKind::Part,
                station_model::scene::Pose::IDENTITY,
                Some(copy),
            )
            .unwrap();
        let text = crate::archive::save_text(&state).unwrap();
        let doc = jsonio::parse(&text).unwrap();
        let meshes = doc.get("meshes").and_then(Json::arr).unwrap().len();
        let (station, geometry) = split(&text, None).unwrap();
        assert_eq!(geometry.len(), meshes - 1, "the twin mesh is stored once");
        round_trip(&text);
        let (bytes, summary) = build(&state, &SimulationSettings::of_state(&state), true).unwrap();
        assert_eq!(summary.geometry, meshes - 1);
        let verified = open_bytes(bytes);
        assert_eq!(verified.files()[STATION_JSON], station.into_bytes());
    }

    #[test]
    fn linked_folder_backup_included_and_origin_rewritten() {
        let dir = scratch("linked-folder");
        let original = dir.join("Cell_1");
        write_sample_backup(&original).unwrap();
        let mut state = AppState::default();
        state.import_backup(&original).unwrap();
        let (bytes, summary) = build(&state, &SimulationSettings::of_state(&state), true).unwrap();
        let verified = open_bytes(bytes);
        // Every file of the folder, under controller/Cell_1/, byte for byte.
        let mut on_disk = 0;
        for entry in walk(&original) {
            let rel = entry.strip_prefix(&original).unwrap().to_string_lossy();
            let key = format!("controller/Cell_1/{}", rel.replace('\\', "/"));
            assert_eq!(
                verified.files()[&key],
                std::fs::read(&entry).unwrap(),
                "{key}"
            );
            on_disk += 1;
        }
        assert_eq!(summary.controller_files, on_disk);
        // The station links it there, not at its folder on this computer.
        let station = std::str::from_utf8(&verified.files()[STATION_JSON]).unwrap();
        assert!(
            station.contains("\"origin\":\"controller/Cell_1\""),
            "{station}"
        );
        assert!(!station.contains(&*original.to_string_lossy()));
        // Restored: the origin points into the restored folder, and the
        // station opens with its backup from there.
        let file = dir.join("ws.osbackup");
        create(&state, &SimulationSettings::of_state(&state), &file, true).unwrap();
        let to = dir.join("restored");
        let restored = restore(&file, &to, false).unwrap();
        let ctrl = to.join("controller").join("Cell_1");
        assert_eq!(restored.controller.as_deref(), Some(ctrl.as_path()));
        let back = crate::archive::load_file(&restored.station).unwrap();
        assert_eq!(back.cell.as_ref().unwrap().origin, ctrl);
        assert!(restored.rapid_matches, "{:?}", restored.notes);
        // controller=false leaves the files out and keeps the link.
        let (bytes, summary) = build(&state, &SimulationSettings::of_state(&state), false).unwrap();
        assert_eq!(summary.controller_files, 0);
        let verified = open_bytes(bytes);
        assert!(
            !verified
                .files()
                .keys()
                .any(|k| k.starts_with("controller/"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn walk(root: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    out.push(p);
                }
            }
        }
        out
    }

    /// A `.tar` controller backup of the synthetic sample, opened.
    fn tar_cell(dir: &Path) -> (PathBuf, AppState) {
        let folder = dir.join("sample");
        write_sample_backup(&folder).unwrap();
        let cell = crate::imported::ImportedCell::open(&folder).unwrap();
        let tar = dir.join("Cell_2.tar");
        cell.export(&tar).unwrap();
        let mut state = AppState::default();
        state.import_backup(&tar).unwrap();
        (tar, state)
    }

    #[test]
    fn linked_tar_backup_byte_identical() {
        let dir = scratch("linked-tar");
        let (tar, state) = tar_cell(&dir);
        let (bytes, summary) = build(&state, &SimulationSettings::of_state(&state), true).unwrap();
        assert_eq!(summary.controller_files, 1);
        let verified = open_bytes(bytes);
        assert_eq!(
            verified.files()["controller/Cell_2.tar"],
            std::fs::read(&tar).unwrap()
        );
        let file = dir.join("ws.osbackup");
        create(&state, &SimulationSettings::of_state(&state), &file, true).unwrap();
        let to = dir.join("restored");
        let restored = restore(&file, &to, false).unwrap();
        assert_eq!(
            std::fs::read(to.join("controller").join("Cell_2.tar")).unwrap(),
            std::fs::read(&tar).unwrap()
        );
        assert!(restored.rapid_matches, "{:?}", restored.notes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn controller_taken_from_memory_after_origin_removed() {
        let dir = scratch("from-memory");
        let (tar, mut state) = tar_cell(&dir);
        let read = std::fs::read(&tar).unwrap();
        // An edit not yet written into the controller backup.
        let cell = state.cell.as_mut().unwrap();
        let i = cell
            .modules
            .iter()
            .position(|m| m.file_name == "Seams.mod")
            .unwrap();
        let edited = format!("{}\n! a note\n", cell.modules[i].text);
        let edit = [(cell.modules[i].path.clone(), edited.clone())];
        cell.restore_module_texts(&edit);
        // The backup is gone from the disk.
        std::fs::remove_file(&tar).unwrap();
        let (bytes, _) = build(&state, &SimulationSettings::of_state(&state), true).unwrap();
        let verified = open_bytes(bytes);
        assert_eq!(verified.files()["controller/Cell_2.tar"], read);
        // The edit is in the station file and in the RAPID copy.
        let station = std::str::from_utf8(&verified.files()[STATION_JSON]).unwrap();
        assert!(station.contains("! a note"));
        let seams = &verified.files()["rapid/T_ROB1/Seams.mod"];
        assert!(String::from_utf8_lossy(seams).contains("! a note"));
        // Restored, the station opens with its backup and the edit.
        let file = dir.join("ws.osbackup");
        create(&state, &SimulationSettings::of_state(&state), &file, true).unwrap();
        let restored = restore(&file, &dir.join("restored"), false).unwrap();
        let back = crate::archive::load_file(&restored.station).unwrap();
        let cell = back.cell.as_ref().unwrap();
        assert!(cell.modules.iter().any(|m| m.text == edited));
        assert!(restored.rapid_matches, "{:?}", restored.notes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_round_trip() {
        let settings = SimulationSettings {
            run: RunSettings {
                entry: "Seam_1".to_owned(),
                start_joints: [0.1, -0.25, 1.0 / 3.0, 0.0, -0.0, 3.0e-17],
                speed_override: 0.35,
                warm_start: true,
            },
            input_response_s: Some(Some(0.125)),
        };
        let text = settings.to_text();
        assert_eq!(SimulationSettings::parse(&text).unwrap(), settings);
        let none = SimulationSettings {
            input_response_s: Some(None),
            ..settings.clone()
        };
        assert!(none.to_text().contains("input-response-s: none\n"));
        assert_eq!(SimulationSettings::parse(&none.to_text()).unwrap(), none);
        // Unknown keys are passed over; missing keys keep their default.
        let parsed = SimulationSettings::parse("future-key: 3\nentry: main\n").unwrap();
        assert_eq!(parsed.run, RunSettings::default());
        assert_eq!(parsed.input_response_s, None);
        // A value that cannot be read is refused with its line.
        for (bad, why) in [
            ("start-joints-rad: 1,2,3\n", "3 joint values"),
            ("entry: main\nspeed-override: 1.5\n", "line 2"),
            ("warm-start: maybe\n", "maybe"),
            ("start-joints-rad: 0,0,0,0,0,x\n", "\"x\""),
            ("just text\n", "line 1"),
        ] {
            let err = SimulationSettings::parse(bad).unwrap_err();
            assert!(err.contains(why), "{bad:?}: {err}");
        }
        // A backup holds what the app's last run started from.
        let mut app = AppAutomation::new(AppState::demo());
        let before = app.state.robot.as_ref().unwrap().joints;
        let report = automation_api::AutomationHook::simulate(
            &mut app,
            &automation_api::SimulationRequest {
                entry: "main".to_owned(),
                timeout_s: 60.0,
            },
        )
        .unwrap();
        let after = app.state.robot.as_ref().unwrap().joints;
        assert_ne!(after, before, "the run moved the robot");
        assert_eq!(report.final_joints[0].1.0.len(), 6);
        let recorded = SimulationSettings::of_app(&app).run;
        assert_eq!(recorded.start_joints, before);
        assert_eq!(
            (recorded.entry.as_str(), recorded.warm_start),
            ("main", false)
        );
    }

    /// A backup's run of another entry, at a lower speed and warm-started,
    /// is recorded with its own settings, never main at full speed with
    /// its start joints; a run that did not record them leaves the robot's
    /// joints.
    #[test]
    fn last_run_settings_go_together() {
        let dir = scratch("lastrun");
        let backup = dir.join("cell");
        write_sample_backup(&backup).unwrap();
        let mut state = AppState::default();
        state.cell = Some(crate::imported::ImportedCell::open(&backup).unwrap());
        let mut app = AppAutomation::new(state);
        let joints = SimulationSettings::of_state(&app.state).run.start_joints;
        let asked = RunSettings {
            entry: "seam_1".to_owned(),
            start_joints: joints,
            speed_override: 0.5,
            warm_start: true,
        };
        let cell = app.state.cell.as_ref().unwrap();
        let (report, insights) = cell.job(&asked).unwrap().run();
        // Recorded before the warm start's first run moved the start.
        assert_eq!(insights.settings.start_joints, joints);
        assert_eq!(insights.settings.entry, "Seam_1");
        app.last_sim = Some(crate::program::Simulation::new(
            String::new(),
            Vec::new(),
            report.clone(),
        ));
        assert_eq!(SimulationSettings::of_app(&app).run.entry, "main");
        assert_eq!(SimulationSettings::of_app(&app).run.speed_override, 1.0);
        app.last_sim = Some(
            crate::program::Simulation::new(String::new(), Vec::new(), report)
                .with_run(insights.settings.clone()),
        );
        let recorded = SimulationSettings::of_app(&app).run;
        assert_eq!(
            recorded,
            RunSettings {
                entry: "Seam_1".to_owned(),
                ..asked
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rapid_copy_matches_generated() {
        let state = AppState::demo();
        let rapid = rapid_files(&state);
        let code =
            crate::program::generate_source(&state.station, state.robot.as_ref(), &state.program)
                .unwrap();
        assert_eq!(
            rapid,
            [(
                "rapid/T_ROB1/MainModule.mod".to_owned(),
                code.clone().into_bytes()
            )]
        );
        let dir = scratch("rapid");
        let file = dir.join("demo.osbackup");
        create(&state, &SimulationSettings::of_state(&state), &file, true).unwrap();
        let verified = osbackup::open_file(&file, &Limits::DEFAULT).unwrap();
        assert_eq!(
            verified.files()["rapid/T_ROB1/MainModule.mod"],
            code.as_bytes()
        );
        let restored = restore(&file, &dir.join("a"), false).unwrap();
        assert!(
            restored.rapid_matches && restored.notes.is_empty(),
            "{:?}",
            restored.notes
        );
        // A RAPID copy that is not what the restored station gives, and one
        // it does not give at all, are each named in a note (a sound backup
        // written here with those copies).
        let (header, mut files, dirs) = verified.into_parts();
        files.insert(
            "rapid/T_ROB1/MainModule.mod".to_owned(),
            code.replacen('\n', "\n! changed\n", 1).into_bytes(),
        );
        files.insert(
            "rapid/T_ROB1/Extra.mod".to_owned(),
            b"MODULE Extra\nENDMODULE\n".to_vec(),
        );
        let files: Vec<(String, Vec<u8>)> = files.into_iter().collect();
        let odd = dir.join("odd.osbackup");
        std::fs::write(
            &odd,
            osbackup::create(&header, &files, &dirs, &Limits::DEFAULT).unwrap(),
        )
        .unwrap();
        let restored = restore(&odd, &dir.join("b"), false).unwrap();
        assert!(!restored.rapid_matches);
        assert_eq!(
            restored.notes,
            [
                fill(
                    tw(WorkText::BackupRapidMissing),
                    &["rapid/T_ROB1/Extra.mod"]
                ),
                fill(
                    tw(WorkText::BackupRapidDiffers),
                    &["rapid/T_ROB1/MainModule.mod"]
                ),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A sound backup whose run settings cannot be read is refused before
    /// anything is written: a missing folder stays missing, and an earlier
    /// restore asked to be replaced stays byte for byte as it was.
    #[test]
    fn unreadable_settings_refused_before_writing() {
        let dir = scratch("badsettings");
        let state = AppState::demo();
        let file = dir.join("demo.osbackup");
        create(&state, &SimulationSettings::of_state(&state), &file, true).unwrap();
        let ws = dir.join("ws");
        restore(&file, &ws, false).unwrap();
        let contents = |root: &Path| -> BTreeMap<PathBuf, Vec<u8>> {
            walk(root)
                .into_iter()
                .map(|p| {
                    let bytes = std::fs::read(&p).unwrap();
                    (p, bytes)
                })
                .collect()
        };
        let before = contents(&ws);
        let (header, files, dirs) = open(&file).unwrap().into_parts();
        for (tag, settings) in [
            ("zero", b"entry: main\nspeed-override: 0\n".to_vec()),
            ("seven", b"start-joints-rad: 0,0,0,0,0,0,0\n".to_vec()),
            ("bytes", vec![0xff, 0xfe, b'\n']),
        ] {
            let mut files = files.clone();
            files.insert(SETTINGS_FILE.to_owned(), settings);
            let files: Vec<(String, Vec<u8>)> = files.into_iter().collect();
            let odd = dir.join(format!("{tag}.osbackup"));
            std::fs::write(
                &odd,
                osbackup::create(&header, &files, &dirs, &Limits::DEFAULT).unwrap(),
            )
            .unwrap();
            // The format is sound: only the settings are at fault.
            verify(&odd).unwrap();
            let fresh = dir.join(format!("fresh-{tag}"));
            let err = restore(&odd, &fresh, false).unwrap_err();
            assert!(err.contains(SETTINGS_FILE), "{tag}: {err}");
            assert!(!fresh.exists(), "{tag}: nothing written");
            let err = restore(&odd, &ws, true).unwrap_err();
            assert!(err.contains(SETTINGS_FILE), "{tag}: {err}");
            assert_eq!(contents(&ws), before, "{tag}: the earlier restore is kept");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the window asks about a folder follows the restore engine's own
    /// rule: for each kind of folder, a restore without Replace writes
    /// exactly into the free ones, and one with Replace exactly into those
    /// and the folders OpenStation restored before.
    #[test]
    fn restore_folder_agrees_with_the_restore_engine() {
        let dir = scratch("folders");
        let state = AppState::demo();
        let file = dir.join("demo.osbackup");
        create(&state, &SimulationSettings::of_state(&state), &file, true).unwrap();
        // Each kind of folder, made fresh for each try.
        let make = |tag: &str, kind: RestoreFolder| -> PathBuf {
            let p = dir.join(tag);
            let _ = std::fs::remove_dir_all(&p);
            let _ = std::fs::remove_file(&p);
            match kind {
                RestoreFolder::Missing => {}
                RestoreFolder::Empty => std::fs::create_dir(&p).unwrap(),
                RestoreFolder::Restored => {
                    restore(&file, &p, false).unwrap();
                }
                RestoreFolder::Taken => {
                    std::fs::create_dir(&p).unwrap();
                    std::fs::write(p.join("notes.txt"), b"mine").unwrap();
                    // A mark that is a folder is no mark.
                    std::fs::create_dir(p.join(restore::MARKER)).unwrap();
                }
                RestoreFolder::NotAFolder => std::fs::write(&p, b"a file").unwrap(),
                // Made below, by a name no system takes.
                RestoreFolder::Unreadable(_) => unreachable!("not in this list"),
            }
            p
        };
        for kind in [
            RestoreFolder::Missing,
            RestoreFolder::Empty,
            RestoreFolder::Restored,
            RestoreFolder::Taken,
            RestoreFolder::NotAFolder,
        ] {
            let tag = format!("{kind:?}");
            assert_eq!(restore_folder(&make(&tag, kind)), kind, "{tag}");
            for replace in [false, true] {
                let to = make(&tag, kind);
                let wrote = restore(&file, &to, replace).is_ok();
                let expected = kind.is_free() || (replace && kind == RestoreFolder::Restored);
                assert_eq!(wrote, expected, "{tag}, replace={replace}");
            }
        }
        // A folder that cannot even be looked at is said to be unreadable,
        // with the reason, not a file or a link; it is never written. (A
        // name with a NUL byte is refused by every system's file calls; a
        // folder without list permission takes the same way.)
        let bad = dir.join("bad\0name");
        let kind = restore_folder(&bad);
        assert!(
            matches!(kind, RestoreFolder::Unreadable(k) if k != std::io::ErrorKind::NotFound),
            "{kind:?}"
        );
        assert!(!kind.is_free());
        assert!(restore(&file, &bad, true).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Cancel asked for before the write leaves nothing written: no
    /// backup file, no restored folder.
    #[test]
    fn cancelled_before_writing_writes_nothing() {
        let dir = scratch("cancelled");
        let state = AppState::demo();
        let settings = SimulationSettings::of_state(&state);
        let stopped = Progress::new();
        stopped.cancel();
        let file = dir.join("demo.osbackup");
        let err = create_with(&state, &settings, &file, true, Some(&stopped)).unwrap_err();
        assert_eq!(err, tw(WorkText::BackupCancelled));
        assert!(!file.exists());
        // Steps are reported to the progress.
        let watched = Progress::new();
        create_with(&state, &settings, &file, true, Some(&watched)).unwrap();
        assert_eq!(watched.phase(), tw(WorkText::BackupPhaseWrite));
        let ws = dir.join("ws");
        let err = restore_loaded(&file, &ws, false, Some(&stopped))
            .err()
            .unwrap();
        assert_eq!(err, tw(WorkText::BackupCancelled));
        assert!(!ws.exists());
        let watched = Progress::new();
        let (restored, loaded) = restore_loaded(&file, &ws, false, Some(&watched)).unwrap();
        assert_eq!(watched.phase(), tw(WorkText::BackupPhaseLoad));
        assert!(restored.station.is_file());
        assert_eq!(
            loaded.unwrap().station.objects().len(),
            state.station.objects().len()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_into_nonempty_needs_replace_and_marker() {
        let dir = scratch("nonempty");
        let state = AppState::demo();
        let file = dir.join("demo.osbackup");
        create(&state, &SimulationSettings::of_state(&state), &file, true).unwrap();
        // A folder with someone's file: refused with and without replace,
        // and left as it was.
        let theirs = dir.join("theirs");
        std::fs::create_dir(&theirs).unwrap();
        std::fs::write(theirs.join("notes.txt"), b"mine").unwrap();
        for replace in [false, true] {
            let err = restore(&file, &theirs, replace).unwrap_err();
            assert!(
                err.contains("not empty") || err.contains("did not restore"),
                "{replace}: {err}"
            );
            assert_eq!(walk(&theirs).len(), 1);
            assert_eq!(std::fs::read(theirs.join("notes.txt")).unwrap(), b"mine");
        }
        // A folder an earlier restore made: refused without replace (with
        // the hint), replaced with it.
        let ws = dir.join("ws");
        let first = restore(&file, &ws, false).unwrap();
        assert!(!first.replaced);
        assert!(ws.join(restore::MARKER).is_file());
        let err = restore(&file, &ws, false).unwrap_err();
        assert!(err.contains("replace=true"), "{err}");
        let again = restore(&file, &ws, true).unwrap();
        assert!(again.replaced);
        let mut names: Vec<String> = std::fs::read_dir(&ws)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, [restore::MARKER, DEFAULT_STATION_FILE]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
