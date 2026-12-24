//! Programs for a hosted virtual controller: the open source (a station's
//! program, or an opened backup's task) built into what
//! [`virtual_controller::controller::VirtualController`] loads.
//!
//! The virtual controller takes IR only; this module is where the
//! application's RAPID build and its run options meet it:
//!
//! - a station: the text it runs ([`crate::program::station_source`]: its
//!   paths' text, or its code as written), built for the station's
//!   RobotWare, with the options of every station run
//!   ([`crate::program::station_options`]): exactly what `simulate` runs
//!   ([`crate::program::run_station`]);
//! - a backup: the task as the cell has built it (nothing is built
//!   again), with the options of the backup's own runs
//!   ([`crate::imported::ImportedCell::job_with_io`]) and the lines of each
//!   of its modules.
//!
//! So a run through the controller starts from what a plain run of the
//! same source starts from, apart from the speed override, which is the
//! controller's.

use std::sync::Arc;

use kine::model::RobotModel;
use station_model::scene::Pose;
use virtual_controller::controller::{BuiltProgram, SourceMap};
use virtual_controller::execlog::{ExecLog, MapModule, MapSegment, line_starts};

use crate::imported::{ImportedCell, RunSettings, SimJob};
use crate::program::{self, RunControls};
use crate::state::AppState;

/// A program built for a hosted controller, with what the controller's
/// robot is.
pub struct HostedProgram {
    /// The program, its lines, its run options and the hash of its text.
    pub built: BuiltProgram,
    /// The text the program's source ranges point into: the station's
    /// generated module, or the backup's task image. What a finished run
    /// is kept with.
    pub source: String,
    /// The robot it runs on.
    pub robot: RobotModel,
    /// Where the robot stands.
    pub base: Pose,
    /// The robot's joints now: where the run starts.
    pub start_joints: [f64; 6],
    /// The routine the program pointer starts on, as declared.
    pub entry: String,
    /// For a backup: the prepared run the cell's insights of a finished
    /// run are worked out from.
    pub job: Option<Box<SimJob>>,
}

/// The name after `MODULE` in a module's text (`Program` when there is
/// none).
fn module_name(text: &str) -> String {
    text.lines()
        .find_map(|l| {
            let t = l.trim_start();
            let rest = t
                .get(..6)
                .filter(|w| w.eq_ignore_ascii_case("MODULE"))
                .and_then(|_| t.get(6..))?;
            rest.split(|c: char| c.is_whitespace() || c == '(')
                .find(|w| !w.is_empty())
        })
        .unwrap_or("Program")
        .to_owned()
}

/// The lines of a station's generated module.
#[must_use]
pub fn station_map(source: &str) -> SourceMap {
    SourceMap::single(&module_name(source), source)
}

/// The lines of a backup's task: each module by its file name without the
/// extension, each stretch of the task image where the cell's build put
/// it.
#[must_use]
pub fn cell_map(cell: &ImportedCell) -> SourceMap {
    SourceMap {
        modules: cell
            .modules
            .iter()
            .map(|m| MapModule {
                name: m
                    .file_name
                    .rsplit_once('.')
                    .map_or(m.file_name.as_str(), |(stem, _)| stem)
                    .to_owned(),
                line_starts: line_starts(&m.text),
            })
            .collect(),
        segments: cell
            .build
            .image
            .segments
            .iter()
            .map(|s| MapSegment {
                module: s.module,
                merged: s.merged.clone(),
                local_start: s.local_start,
            })
            .collect(),
    }
}

/// A SHA-256 over module texts, each with its name, in order.
fn hash_of<'a>(modules: impl Iterator<Item = (&'a str, &'a str)>) -> [u8; 32] {
    let mut bytes = Vec::new();
    for (name, text) in modules {
        bytes.extend_from_slice(name.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(text.as_bytes());
        bytes.push(0);
    }
    backup::sha256::digest(&bytes)
}

/// The hash of the text a controller would be loaded with now (what
/// [`BuiltProgram::source_hash`] of a load made now would be): a line of
/// the text on screen names the loaded program's line only while the two
/// are equal. `None` when the station's text cannot be generated.
#[must_use]
pub fn open_source_hash(state: &AppState) -> Option<[u8; 32]> {
    match &state.cell {
        Some(cell) => Some(hash_of(
            cell.modules
                .iter()
                .map(|m| (m.path.as_str(), m.text.as_str())),
        )),
        None => {
            let source = program::station_source(state).ok()?;
            Some(hash_of(std::iter::once(("", source.as_str()))))
        }
    }
}

/// The open source as a program for a hosted controller, with the program
/// pointer on `entry`: the opened backup's task when there is one, else
/// the station's program.
///
/// # Errors
/// A sentence: no robot, no such routine, or what keeps the program from
/// building.
pub fn open_program(state: &AppState, entry: &str) -> Result<HostedProgram, String> {
    match &state.cell {
        Some(cell) => backup_program(state, cell, entry),
        None => station_program(state, entry, &RunControls::default()),
    }
}

/// The station's program for a hosted controller: the text the station
/// runs ([`program::station_source`]: its paths' text, or its code as
/// written; what `simulate` runs), built for the station's RobotWare, with
/// [`program::station_options`] at 100 %. `entry` is `main` or one of the
/// paths ([`program::station_entry`]).
///
/// # Errors
/// A sentence: the station has no robot, no path has the name, or the
/// program cannot be generated or does not build.
pub fn station_program(
    state: &AppState,
    entry: &str,
    controls: &RunControls,
) -> Result<HostedProgram, String> {
    let Some(robot) = state.robot.as_ref() else {
        return Err(
            "the station has no robot to run a program on (station.new robot=… adds one)"
                .to_owned(),
        );
    };
    // The entry, the text and the options as `program::run_station` takes
    // them, so a hosted run is the run `simulate` makes.
    let entry = match program::station_entry(state, entry) {
        Ok(entry) => entry,
        Err(program::ProgramError::UnknownPath(_)) => {
            return Err(format!(
                "the station's program has no path named '{entry}': its entry is main, and \
                 each path is a routine of its own"
            ));
        }
        Err(e) => return Err(format!("the station's program cannot run '{entry}': {e}")),
    };
    let source = program::station_source(state)
        .map_err(|e| format!("the station's program cannot be written as RAPID: {e}"))?;
    let built = program::build_source(source, &state.program.robotware)
        .map_err(|e| format!("the station's program cannot be built: {e}"))?;
    let Some(module) = built.module else {
        let errors: Vec<String> = built
            .diagnostics
            .iter()
            .filter(|d| d.severity == rapid_core::diag::Severity::Error)
            .take(3)
            .map(|d| d.message.clone())
            .collect();
        return Err(format!(
            "the station's program does not build: {} (program.check lists everything)",
            errors.join("; ")
        ));
    };
    let options = program::station_options(state, &program::RunConfig::new(&entry, 100), controls);
    Ok(HostedProgram {
        built: BuiltProgram {
            module: Arc::new(module),
            map: station_map(&built.source),
            robotware: Some(state.program.robotware.clone()),
            source_hash: hash_of(std::iter::once(("", built.source.as_str()))),
            options: options.clone(),
        },
        source: built.source,
        robot: robot.model.clone(),
        base: options.base_pose,
        start_joints: options.start_joints,
        entry,
        job: None,
    })
}

/// The opened backup's task for a hosted controller: the cell's own build
/// and the options of its runs, from the robot's joints now.
fn backup_program(
    state: &AppState,
    cell: &ImportedCell,
    entry: &str,
) -> Result<HostedProgram, String> {
    let start_joints = state.robot.as_ref().map_or([0.0; 6], |r| r.joints);
    let settings = RunSettings {
        entry: entry.to_owned(),
        start_joints,
        speed_override: 1.0,
        warm_start: false,
    };
    let job = cell
        .job_with_io(&settings, state.io.setup_for_run(Some(cell)))
        .map_err(|e| format!("the backup's program cannot be loaded: {e}"))?;
    let (module, robot, opts) = job.program_parts();
    let mut options = opts.clone();
    // A hosted run is stopped through its controller.
    options.stop = None;
    options.progress_ms = None;
    Ok(HostedProgram {
        built: BuiltProgram {
            module: Arc::new(module.clone()),
            map: cell_map(cell),
            robotware: cell.robotware.clone(),
            source_hash: hash_of(
                cell.modules
                    .iter()
                    .map(|m| (m.path.as_str(), m.text.as_str())),
            ),
            options: options.clone(),
        },
        source: cell.build.image.source.clone(),
        robot: robot.clone(),
        base: cell.base,
        start_joints,
        entry: options.entry,
        job: Some(Box::new(job)),
    })
}

/// The canonical text of `log`, the execution log of a run of `source`,
/// with `Module:line:col` places: through the opened backup's build when
/// the run was of its task image, else by building `source` as a station
/// program. `None` when that text does not build.
#[must_use]
pub fn canonical_log(state: &AppState, source: &str, log: &ExecLog) -> Option<String> {
    if let Some(cell) = &state.cell
        && cell.build.image.source == source
    {
        let module = cell.build.module.as_ref()?;
        return Some(log.canonical_text(module, Some(&cell_map(cell))));
    }
    let built = program::build_source(source.to_owned(), &state.program.robotware).ok()?;
    let module = built.module?;
    Some(log.canonical_text(&module, Some(&station_map(source))))
}
