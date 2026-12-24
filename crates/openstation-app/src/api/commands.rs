//! The commands of the engine. Each is a [`Spec`]: its name, one line of
//! help, its arguments and the handler that runs it through the same
//! [`AppState`] calls the windows make. With a backup open the same
//! commands work on its targets, routines and work objects.

use super::refs::{self, Frame, Moves, Targets};
use super::{ApiError, Args, CmdKind, Ctx, Kind, Outcome, Param, Spec, opt, req};
use crate::align::{AlignOptions, MoveChange, OffsetFrame};
use crate::program::MoveKind;
use crate::state::AppState;
use automation_api::AutomationHook;
use glam::{DQuat, DVec3};
use program_ir::ir::MotionKind;
use station_model::scene::{ObjectKind, Pose};
use std::path::Path;

const TARGETS: Param = opt("targets", Kind::Targets, "targets to act on");
const OBJECTS: Param = opt("objects", Kind::Objects, "parts or work objects to act on");
const PATHS: Param = opt("paths", Kind::Paths, "paths whose targets to act on");
const STEP: Param = opt(
    "step",
    Kind::Integer,
    "a station path: insert before this step (1-based, moves and calls counted)",
);
const BEFORE: Param = opt("before", Kind::Moves, "insert before this move (Path:N)");
const AFTER: Param = opt("after", Kind::Moves, "insert after this move (Path:N)");
const FRAME: Param = opt(
    "frame",
    Kind::Frame,
    "axes: world (default), own, wobj, or a target, work object or part",
);
const AI_PROVIDER: Param = opt(
    "provider",
    Kind::Text,
    "the provider (default: the default one)",
);
/// The words of `program.runs from=` ([`crate::program::RunsFrom::word`]).
const RUNS_FROM: &[&str] = &["code", "paths"];

/// Every command, in the order `help` lists them.
///
/// Each one declares its [`CmdKind`]: the permission rules for AI clients
/// follow from it ([`crate::agent`]). How the kind is chosen:
///
/// - `Read`: it only reports; nothing in the program is different after.
/// - `Edit`: it changes the station or the backup as one undo step
///   (`edits: true`).
/// - `Setting`: it changes a preference, the view, the selection, the
///   clipboard, the kept measurements or the assistant: not an undo step.
/// - `File`: it reads or writes a file the caller names, or replaces the
///   station. These are the commands that ask in every mode.
/// - `Controller`: it moves the robot or runs the program on the virtual
///   controller without changing the saved station.
///
/// A command that fits none of these well takes the stricter kind, with a
/// comment that says why; when in doubt it is not `Read`.
pub(super) static SPECS: &[Spec] = &[
    // ---- Help and queries
    Spec {
        name: "help",
        summary: "List the commands, or show one with its arguments",
        params: &[opt("name", Kind::Text, "a command")],
        edits: false,
        kind: CmdKind::Read,
        run: help,
    },
    Spec {
        name: "list",
        summary: "List targets, paths, moves, parts, work objects or modules",
        params: &[
            req(
                "what",
                Kind::Choice(&[
                    "targets",
                    "paths",
                    "moves",
                    "parts",
                    "workobjects",
                    "modules",
                ]),
                "what to list",
            ),
            opt("path", Kind::Paths, "moves of this path only"),
        ],
        edits: false,
        kind: CmdKind::Read,
        run: list,
    },
    Spec {
        name: "get",
        summary: "A target's or part's pose in world coordinates",
        params: &[req("name", Kind::Text, "a target, work object or part")],
        edits: false,
        kind: CmdKind::Read,
        run: get,
    },
    // ---- Selection and history
    Spec {
        name: "select",
        summary: "Select targets, paths, moves or parts (add=true keeps the selection)",
        params: &[
            TARGETS,
            OBJECTS,
            opt("paths", Kind::Paths, "paths to select"),
            opt("moves", Kind::Moves, "moves to select"),
            opt("add", Kind::Bool, "add to what is selected"),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: select,
    },
    Spec {
        name: "select.clear",
        summary: "Select nothing",
        params: &[],
        edits: false,
        kind: CmdKind::Setting,
        run: select_clear,
    },
    Spec {
        name: "undo",
        summary: "Undo the last change",
        params: &[],
        edits: true,
        kind: CmdKind::Edit,
        run: undo,
    },
    Spec {
        name: "redo",
        summary: "Redo the last undone change",
        params: &[],
        edits: true,
        kind: CmdKind::Edit,
        run: redo,
    },
    // ---- Files
    // `station.new`, `open` and `import` are `File` and keep `edits: true`:
    // they replace the station or add a part to it from a file, so they ask
    // in every mode and are never tried on a copy.
    Spec {
        name: "station.new",
        summary: "A new empty station with a robot of the catalog (robot.models)",
        params: &[
            opt("name", Kind::Text, "its name"),
            opt("table", Kind::Bool, "a table in front of the robot"),
            opt(
                "robot",
                Kind::Text,
                "the robot: an id or name from robot.models (default irb4600-40-2.55)",
            ),
            opt(
                "robotware",
                Kind::Text,
                "the RobotWare its program is checked for (default 6.10.01)",
            ),
        ],
        edits: true,
        kind: CmdKind::File,
        run: station_new,
    },
    Spec {
        name: "station.robotware",
        summary: "Change the RobotWare the station's program is checked for; lists what is verified for it",
        params: &[req(
            "version",
            Kind::Text,
            "a RobotWare version such as 6.10.01 or 8.3 (a backup's own cannot be changed)",
        )],
        edits: true,
        kind: CmdKind::Edit,
        run: station_robotware,
    },
    Spec {
        name: "open",
        summary: "Open a station (.ostation) or a controller backup (folder or .tar)",
        params: &[req("path", Kind::File, "the file or folder")],
        edits: true,
        kind: CmdKind::File,
        run: open,
    },
    Spec {
        name: "save",
        summary: "Save the station (.ostation); path= saves as",
        params: &[opt(
            "path",
            Kind::File,
            "where (default: where it was opened)",
        )],
        edits: false,
        kind: CmdKind::File,
        run: save,
    },
    Spec {
        name: "import",
        summary: "Import a part (STEP, SAT, STL, OBJ, glTF); a STEP assembly as one part per placed part",
        params: &[
            req("path", Kind::File, "the file"),
            opt(
                "as",
                Kind::Choice(super::importcmds::IMPORT_AS),
                "a STEP assembly: parts (one part per placed part, the default) or one (one part of everything)",
            ),
        ],
        edits: true,
        kind: CmdKind::File,
        run: super::importcmds::import,
    },
    Spec {
        name: "import.check",
        summary: "Read a part file without importing it: faces read and skipped, notes, each placed part",
        params: &[req("path", Kind::File, "the file")],
        edits: false,
        // It reads a file the caller names: an AI client asks the user first.
        kind: CmdKind::File,
        run: super::importcmds::check,
    },
    Spec {
        name: "recent.list",
        summary: "The files opened or saved last (File > Open recent), newest first, numbered",
        params: &[],
        edits: false,
        // Not Read: the paths can name customers or projects, so an AI
        // client always asks the user first.
        kind: CmdKind::File,
        run: super::recentcmds::list,
    },
    Spec {
        name: "recent.open",
        summary: "Open a file of Open recent as open does; one that is gone leaves the list",
        params: &[req(
            "n",
            Kind::Integer,
            "which: 1 is the newest (recent.list numbers them)",
        )],
        // It replaces the station, as `open` does.
        edits: true,
        kind: CmdKind::File,
        run: super::recentcmds::open,
    },
    Spec {
        name: "recent.clear",
        summary: "Empty Open recent",
        params: &[],
        edits: false,
        kind: CmdKind::File,
        run: super::recentcmds::clear,
    },
    // ---- The bundled samples and the welcome card (REL-a5)
    Spec {
        name: "sample.open",
        summary: "Open a sample OpenStation carries, as a station not saved anywhere (Save asks where)",
        params: &[opt(
            "name",
            Kind::Choice(&crate::samples::SAMPLE_NAMES),
            "plasmacut-01 (the cutting demo: robot, table, plate, signals, program; the default), demo (the start station) or cell (a synthetic controller backup)",
        )],
        // It replaces the station, as `open` does.
        edits: true,
        kind: CmdKind::File,
        run: super::samplecmds::open,
    },
    Spec {
        name: "welcome",
        summary: "Show the welcome card when OpenStation starts, or not; in the window it opens or closes now",
        params: &[req(
            "show",
            Kind::Bool,
            "true shows it at start (until the sample's first run in the window), false not",
        )],
        edits: false,
        kind: CmdKind::Setting,
        run: super::samplecmds::welcome,
    },
    Spec {
        name: "export.backup",
        summary: "Write the opened backup with its edited modules (folder or .tar)",
        params: &[req("path", Kind::File, "where")],
        edits: false,
        kind: CmdKind::File,
        run: export_backup,
    },
    Spec {
        name: "export.program",
        summary: "Write the station's program as a program package (.tar)",
        params: &[req("path", Kind::File, "the .tar file")],
        edits: false,
        kind: CmdKind::File,
        run: export_program,
    },
    Spec {
        name: "export.geometry",
        summary: "Write parts as STL (or OBJ for a .obj path)",
        params: &[req("path", Kind::File, "the .stl or .obj file"), OBJECTS],
        edits: false,
        kind: CmdKind::File,
        run: export_geometry,
    },
    Spec {
        name: "export.package",
        summary: "Write a transfer package for a controller: modules, program file, TRANSFER.txt, station (File > Export transfer package)",
        params: &[req(
            "path",
            Kind::File,
            "the package folder (new or empty; one folder, not a list)",
        )],
        edits: false,
        kind: CmdKind::File,
        run: export_package,
    },
    Spec {
        name: "backup.create",
        summary: "Write a station backup (.osbackup): the station, its geometry, RAPID, the linked controller backup and the run settings in one checked file",
        params: &[
            req(
                "path",
                Kind::File,
                "the backup file to write (one file, not a list)",
            ),
            opt(
                "controller",
                Kind::Bool,
                "put the linked controller backup's files in (default true)",
            ),
        ],
        edits: false,
        kind: CmdKind::File,
        run: super::backupcmds::create,
    },
    Spec {
        name: "backup.verify",
        summary: "Check a station backup byte for byte without writing anything; names the byte or file at fault",
        params: &[req(
            "path",
            Kind::File,
            "the backup file (one file, not a list)",
        )],
        edits: false,
        kind: CmdKind::File,
        run: super::backupcmds::verify,
    },
    Spec {
        name: "backup.restore",
        summary: "Restore a station backup into a folder in one step, and open it",
        params: &[
            req("path", Kind::File, "the backup file (one file, not a list)"),
            req(
                "to",
                Kind::File,
                "the folder: new or empty, or with replace=true one OpenStation restored before",
            ),
            opt(
                "replace",
                Kind::Bool,
                "replace a folder OpenStation restored before (default false)",
            ),
            opt(
                "open",
                Kind::Bool,
                "open the restored station, robot at the backed-up run's start (default true)",
            ),
        ],
        // It replaces the station when it opens the restored one, as
        // `open` does.
        edits: true,
        kind: CmdKind::File,
        run: super::backupcmds::restore,
    },
    // ---- Moving things
    Spec {
        name: "move",
        summary: "Move and turn targets, parts or paths' targets by amounts in a frame's axes",
        params: &[
            TARGETS,
            OBJECTS,
            PATHS,
            FRAME,
            opt("d", Kind::Vec3, "mm along X,Y,Z"),
            opt("r", Kind::Vec3, "degrees about X,Y,Z (applied Z, Y, X)"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: move_by,
    },
    Spec {
        name: "place",
        summary: "Put the first target or part at a pose in a frame",
        params: &[
            TARGETS,
            OBJECTS,
            FRAME,
            req("at", Kind::Vec3, "position, mm"),
            opt("r", Kind::Vec3, "orientation, degrees about X,Y,Z"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: place,
    },
    Spec {
        name: "align",
        summary: "Carry targets, parts or paths as one body onto a frame",
        params: &[
            TARGETS,
            OBJECTS,
            PATHS,
            req("to", Kind::Frame, "the frame to align onto"),
            opt(
                "from",
                Kind::Frame,
                "the frame carried (default: the first item's)",
            ),
            opt("position", Kind::Bool, "carry the position (default true)"),
            opt(
                "orientation",
                Kind::Bool,
                "turn onto its axes (default true)",
            ),
            opt("flip", Kind::Bool, "half a turn about X first"),
            opt("turn", Kind::Number, "degrees about the frame's Z"),
            opt("offset", Kind::Number, "mm along the frame's Z"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: align,
    },
    // ---- Targets
    Spec {
        name: "target.create",
        summary: "Create a target at a pose in a work object",
        params: &[
            opt("name", Kind::Text, "its name (default Target_N)"),
            req("at", Kind::Vec3, "position in the work object, mm"),
            opt(
                "r",
                Kind::Vec3,
                "orientation, degrees about X,Y,Z (default: tool down)",
            ),
            opt("wobj", Kind::Text, "the work object (default: world)"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: target_create,
    },
    Spec {
        name: "target.snap",
        summary: "Place a target on the first surface a line of sight meets, snapped as the Place tool snaps (a backup: as a move of a routine)",
        params: &[
            req("at", Kind::Vec3, "a world point on or near the surface, mm"),
            opt(
                "dir",
                Kind::Vec3,
                "the direction looked along, through at (default 0,0,-1: straight down)",
            ),
            opt(
                "mode",
                Kind::Choice(super::snapcmds::SNAP_WORDS),
                "the snap for this target only (default: the snap mode set, see snap.mode)",
            ),
            opt("name", Kind::Text, "its name (default Target_N)"),
            opt(
                "wobj",
                Kind::Text,
                "a station: the work object it is expressed in (default: world)",
            ),
            opt(
                "path",
                Kind::Paths,
                "a backup: the routine it is added to as a move (needed there)",
            ),
            BEFORE,
            AFTER,
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: super::snapcmds::target_snap,
    },
    Spec {
        name: "target.flip",
        summary: "Turn targets half a turn about their own X (tool Z reversed)",
        params: &[req("targets", Kind::Targets, "the targets")],
        edits: true,
        kind: CmdKind::Edit,
        run: target_flip,
    },
    Spec {
        name: "target.spin",
        summary: "Turn targets about their own tool Z",
        params: &[
            req("targets", Kind::Targets, "the targets"),
            req("deg", Kind::Number, "degrees"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: target_spin,
    },
    Spec {
        name: "target.standoff",
        summary: "Move targets along their own tool Z",
        params: &[
            req("targets", Kind::Targets, "the targets"),
            req("mm", Kind::Number, "mm (negative: back out)"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: target_standoff,
    },
    Spec {
        name: "target.delete",
        summary: "Delete targets (moves=yes: with the moves that use them), one undo step",
        params: &[
            req("targets", Kind::Targets, "the targets"),
            opt(
                "moves",
                Kind::Bool,
                "also delete the moves that use them (else a used target refuses)",
            ),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: target_delete,
    },
    Spec {
        name: "target.conf",
        summary: "Give a backup's targets a configuration (cf1,cf4,cf6,cfx)",
        params: &[
            req("targets", Kind::Targets, "the targets"),
            req("conf", Kind::Text, "cf1,cf4,cf6,cfx"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: target_conf,
    },
    Spec {
        name: "robot.to",
        summary: "Move the robot to a station target",
        params: &[req("target", Kind::Targets, "one target")],
        edits: false,
        // It moves the robot; the saved station does not change.
        kind: CmdKind::Controller,
        run: robot_to,
    },
    // ---- Paths
    Spec {
        name: "path.new",
        summary: "A new empty path (a backup: a new routine in a module)",
        params: &[
            opt("name", Kind::Text, "its name"),
            opt(
                "module",
                Kind::Text,
                "a backup's module (default: the first)",
            ),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: path_new,
    },
    Spec {
        name: "path.add",
        summary: "Add MoveJ or MoveL moves to targets (one per target, in order) at the end of a path or at a place in it",
        params: &[
            req("path", Kind::Paths, "the path"),
            req(
                "target",
                Kind::Targets,
                "the targets (a list: one move each)",
            ),
            opt(
                "kind",
                Kind::Choice(&["j", "l"]),
                "j (MoveJ) or l (MoveL, default)",
            ),
            opt("speed", Kind::Text, "speed data"),
            opt("zone", Kind::Text, "zone data"),
            STEP,
            BEFORE,
            AFTER,
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: path_add,
    },
    Spec {
        name: "path.teach",
        summary: "Teach: a new target where the robot's TCP is now, added to one path as a move (a backup: a robtarget with the robot's configuration), one undo step",
        params: &[
            req("path", Kind::Paths, "the path (one)"),
            opt(
                "kind",
                Kind::Choice(&["j", "l"]),
                "j (MoveJ) or l (MoveL, default)",
            ),
            opt(
                "name",
                Kind::Text,
                "the new target's name (default Target_N)",
            ),
            opt(
                "wobj",
                Kind::Text,
                "the work object the target is in (a station: default the work frame; a backup: like the move it goes next to; wobj0 is the world)",
            ),
            opt(
                "speed",
                Kind::Text,
                "speed data (a station: v1000 for MoveJ, v200 for MoveL; a backup: like the move it goes next to)",
            ),
            opt(
                "zone",
                Kind::Text,
                "zone data (a station: z50 for MoveJ, z1 for MoveL; a backup: like the move it goes next to)",
            ),
            opt(
                "tool",
                Kind::Text,
                "a backup: the tooldata of the move (default: like the move it goes next to)",
            ),
            STEP,
            BEFORE,
            AFTER,
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: super::pathcmds::path_teach,
    },
    Spec {
        name: "path.repeat",
        summary: "Repeat a path (nest): copies with their own targets, shifted and turned",
        params: &[
            req("path", Kind::Paths, "the path"),
            opt(
                "count_a",
                Kind::Integer,
                "instances along A, the original counts (3)",
            ),
            opt("step_a", Kind::Vec3, "offset between them, mm (100,0,0)"),
            opt("count_b", Kind::Integer, "instances along B (1)"),
            opt("step_b", Kind::Vec3, "offset between them, mm (0,100,0)"),
            opt("turn", Kind::Number, "degrees about Z per step along A"),
            opt(
                "in_wobj",
                Kind::Bool,
                "offsets in the work object's axes (true)",
            ),
            opt("separate", Kind::Bool, "each copy its own path (true)"),
            opt(
                "skip",
                Kind::Text,
                "copies left out, a:b from 1 (2:1,3:2); 1:1 is the original",
            ),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: path_repeat,
    },
    Spec {
        name: "path.duplicate",
        summary: "Duplicate a path: its copy goes to new targets (copies) or the same targets",
        params: &[
            req("path", Kind::Paths, "the path"),
            req(
                "targets",
                Kind::Choice(&["new", "same"]),
                "new: copies of its targets at the same places; same: shared with it",
            ),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: path_duplicate,
    },
    Spec {
        name: "path.reverse",
        summary: "Reverse the order of a path's moves",
        params: &[req("paths", Kind::Paths, "the paths")],
        edits: true,
        kind: CmdKind::Edit,
        run: path_reverse,
    },
    Spec {
        name: "path.delete",
        summary: "Delete paths, with their calls and their own targets if asked (one undo step)",
        params: &[
            req("paths", Kind::Paths, "the paths"),
            opt(
                "calls",
                Kind::Bool,
                "also remove every call of them (else a called path refuses)",
            ),
            opt(
                "targets",
                Kind::Bool,
                "also delete the targets no other path uses",
            ),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: path_delete,
    },
    Spec {
        name: "path.uncall",
        summary: "Remove every call of paths (and take them out of main); the paths stay",
        params: &[req("paths", Kind::Paths, "the paths")],
        edits: true,
        kind: CmdKind::Edit,
        run: path_uncall,
    },
    Spec {
        name: "plate.program",
        summary: "Program a plate's face with a process template (outline + holes), its targets aligned if asked",
        params: &[
            req("part", Kind::Objects, "the plate (a part)"),
            opt(
                "point",
                Kind::Vec3,
                "a point on the face (default: the top face)",
            ),
            opt("normal", Kind::Vec3, "out of the face (default 0,0,1)"),
            opt(
                "template",
                Kind::Text,
                "a process template's name (default: the first)",
            ),
            opt(
                "name",
                Kind::Text,
                "the path's name (default: the next free)",
            ),
            opt(
                "x",
                Kind::Choice(&["template", "path", "+x", "-x", "+y", "-y", "robot", "away"]),
                "the tool's X: as the template, along the path, a world direction, toward or away from the robot",
            ),
            opt("lead", Kind::Number, "turn about the tool's Y (deg)"),
            opt("side", Kind::Number, "turn about the tool's X (deg)"),
            opt("spin", Kind::Number, "turn about the tool's Z (deg)"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: plate_program,
    },
    Spec {
        name: "steps.move",
        summary: "Move (or copy) steps of a station path — moves and calls — to another path or place",
        params: &[
            req("path", Kind::Paths, "the path they are in"),
            req("steps", Kind::Text, "1-based step positions: 2, 3-5, *"),
            req("to", Kind::Paths, "the path they go to"),
            STEP,
            opt("copy", Kind::Bool, "copy them (the originals stay)"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: steps_move,
    },
    Spec {
        name: "moves.move",
        summary: "Move (or copy) moves to another path or place, in order (station or backup)",
        params: &[
            req("moves", Kind::Moves, "the moves"),
            req("to", Kind::Paths, "the path they go to"),
            STEP,
            BEFORE,
            AFTER,
            opt("copy", Kind::Bool, "copy them (the originals stay)"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: moves_move,
    },
    Spec {
        name: "rename",
        summary: "Rename paths, targets, work objects and parts (a backup's routines and data too), one or many, with their paths' targets; every use follows, one undo step",
        params: &[
            req(
                "name",
                Kind::Text,
                "what to rename: names (* any run), @sel, moves Path:1-3 (their targets), path:P or wobj:W (their targets)",
            ),
            opt(
                "to",
                Kind::Text,
                "the new name, or new names A,B,C (one per thing named)",
            ),
            opt(
                "template",
                Kind::Text,
                "the new names: {name} {num} (its digits) {n} (the counter, {n:3} three digits) {path} {wobj}",
            ),
            opt("prefix", Kind::Text, "put in front of each name"),
            opt("suffix", Kind::Text, "put after each name"),
            opt("find", Kind::Text, "text to replace in each name"),
            opt(
                "replace",
                Kind::Text,
                "what find= becomes (empty: taken out)",
            ),
            opt("case", Kind::Bool, "find= only with the same capitals"),
            opt("start", Kind::Number, "the counter's first value (1)"),
            opt("step", Kind::Number, "what the counter goes up by (1)"),
            opt("digits", Kind::Number, "the counter's digits at least (0)"),
            opt(
                "targets",
                Kind::Text,
                "also rename the targets of the paths named, with this template (e.g. {path}_{n})",
            ),
            opt(
                "tstart",
                Kind::Number,
                "the targets' counter's first value (10)",
            ),
            opt(
                "tstep",
                Kind::Number,
                "what the targets' counter goes up by (10)",
            ),
            opt(
                "tdigits",
                Kind::Number,
                "the targets' counter's digits at least (0)",
            ),
            opt(
                "each",
                Kind::Bool,
                "the targets' counter starts again in each path (true)",
            ),
            opt("dry", Kind::Bool, "only say what each name would become"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: super::renaming::rename,
    },
    // ---- Clipboard
    Spec {
        name: "copy",
        summary: "Copy targets, paths (with their targets), moves or parts",
        params: &[
            TARGETS,
            OBJECTS,
            opt("paths", Kind::Paths, "paths to copy"),
            opt("moves", Kind::Moves, "moves of one path to copy"),
        ],
        edits: false,
        // It fills the clipboard: the station is as it was, but something
        // in the program is not, so it is not `Read`.
        kind: CmdKind::Setting,
        run: copy,
    },
    Spec {
        name: "paste",
        summary: "Paste what was copied: new or shared targets, moved from one frame onto another or by an offset",
        params: &[
            opt(
                "targets",
                Kind::Choice(&["new", "same"]),
                "paths and moves: copies of their targets (new, default) or the same targets",
            ),
            opt("from", Kind::Frame, "the frame it sat on (default: world)"),
            opt(
                "to",
                Kind::Frame,
                "put it on this frame as it sat on from= (a work object also takes the new targets)",
            ),
            opt("d", Kind::Vec3, "then an offset x,y,z (mm) along frame="),
            opt(
                "r",
                Kind::Vec3,
                "then a turn rx,ry,rz (deg) about frame='s axes",
            ),
            opt(
                "frame",
                Kind::Frame,
                "the axes of d= and r= (default: world)",
            ),
            opt(
                "path",
                Kind::Paths,
                "station: paths go after it, moves at its end; backup: lines at its end",
            ),
            opt(
                "module",
                Kind::Text,
                "a backup's module (default: the path's, else the first)",
            ),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: paste,
    },
    Spec {
        name: "path.rename",
        summary: "Rename a station path",
        params: &[
            req("path", Kind::Paths, "the path"),
            req("name", Kind::Text, "the new name"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: path_rename,
    },
    Spec {
        name: "path.main",
        summary: "Call station paths from main, or not",
        params: &[
            req("paths", Kind::Paths, "the paths"),
            opt("on", Kind::Bool, "called from main (true)"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: path_main,
    },
    Spec {
        name: "path.order",
        summary: "Put station paths earlier or later in the order main calls them, all at once (one undo step)",
        params: &[
            req("paths", Kind::Paths, "the paths"),
            opt("up", Kind::Bool, "one place earlier"),
            opt("down", Kind::Bool, "one place later"),
            opt(
                "to",
                Kind::Integer,
                "together from this place in the order (1 is first)",
            ),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: super::pathcmds::path_order,
    },
    Spec {
        name: "path.call",
        summary: "Add calls of paths (one per path, in order) at the end of another or at a place in it",
        params: &[
            req("from", Kind::Paths, "the caller"),
            req(
                "to",
                Kind::Paths,
                "the paths called (a list: one call each)",
            ),
            STEP,
            BEFORE,
            AFTER,
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: path_call,
    },
    Spec {
        name: "path.orient",
        summary: "Turn a station path's targets so their X follows the path",
        params: &[req("paths", Kind::Paths, "the paths")],
        edits: true,
        kind: CmdKind::Edit,
        run: path_orient,
    },
    Spec {
        name: "path.from-targets",
        summary: "A new station path through targets",
        params: &[
            req("targets", Kind::Targets, "the targets"),
            opt(
                "nearest",
                Kind::Bool,
                "order them nearest-first (else as given)",
            ),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: path_from_targets,
    },
    // ---- Moves
    Spec {
        name: "moves.set",
        summary: "Set speed, zone or type (MoveJ/MoveL) of moves",
        params: &[
            req("moves", Kind::Moves, "the moves"),
            opt("speed", Kind::Text, "speed data (v500)"),
            opt("zone", Kind::Text, "zone data (z10, fine)"),
            opt("kind", Kind::Choice(&["j", "l"]), "j (MoveJ) or l (MoveL)"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: moves_set,
    },
    Spec {
        name: "moves.delete",
        summary: "Delete moves",
        params: &[req("moves", Kind::Moves, "the moves")],
        edits: true,
        kind: CmdKind::Edit,
        run: moves_delete,
    },
    // ---- Parts
    Spec {
        name: "shape",
        summary: "Create a box, cylinder, cone or sphere",
        params: &[
            req(
                "kind",
                Kind::Choice(&["box", "cylinder", "cone", "sphere"]),
                "the shape",
            ),
            opt("size", Kind::Vec3, "box: X,Y,Z mm"),
            opt("radius", Kind::Number, "cylinder, sphere, cone bottom: mm"),
            opt("top", Kind::Number, "cone top radius, mm"),
            opt("height", Kind::Number, "cylinder, cone: mm"),
            opt("at", Kind::Vec3, "where, world mm"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: shape,
    },
    Spec {
        name: "workobject.create",
        summary: "Create a work object at a pose (a backup: declared in a module)",
        params: &[
            opt("name", Kind::Text, "its name"),
            req("at", Kind::Vec3, "origin, world mm"),
            opt("r", Kind::Vec3, "orientation, degrees about X,Y,Z"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: workobject_create,
    },
    // How parts are displayed. A part's own display (mode, shown or hidden,
    // opacity, colour) is saved in the station file, so changing it is an
    // undo step (`Edit`). The global mode is a setting of the view.
    Spec {
        name: "object.hide",
        summary: "Hide parts",
        params: &[req("objects", Kind::Objects, "the parts")],
        edits: true,
        kind: CmdKind::Edit,
        run: super::displaycmds::hide,
    },
    Spec {
        name: "object.show",
        summary: "Show everything again, or the parts named",
        params: &[opt(
            "objects",
            Kind::Objects,
            "show these parts (default: everything)",
        )],
        edits: true,
        kind: CmdKind::Edit,
        run: super::displaycmds::show,
    },
    Spec {
        name: "display.set",
        summary: "Set how parts are displayed: mode, shown or hidden, opacity, colour",
        params: &[
            opt(
                "objects",
                Kind::Objects,
                "the parts (default: what is selected)",
            ),
            opt(
                "mode",
                Kind::Choice(super::displaycmds::MODES),
                "how they are drawn (points: their vertices)",
            ),
            opt("visible", Kind::Bool, "shown (true) or hidden (false)"),
            opt("opacity", Kind::Number, "0 (invisible) to 1 (solid)"),
            opt(
                "color",
                Kind::Text,
                "sRGB colour as six hexadecimal digits rrggbb (ff8800)",
            ),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: super::displaycmds::set,
    },
    Spec {
        name: "display.global",
        summary: "Draw every part in one display mode, or each in its own",
        params: &[req(
            "mode",
            Kind::Choice(super::displaycmds::GLOBAL_MODES),
            "own (each part's own mode), or the mode for every part",
        )],
        edits: false,
        // A setting of the view: saved with the station, but not an undo
        // step and not unsaved work.
        kind: CmdKind::Setting,
        run: super::displaycmds::global,
    },
    Spec {
        name: "display.list",
        summary: "List how parts are displayed, and the global display mode",
        params: &[opt(
            "objects",
            Kind::Objects,
            "these parts (default: every object, the robot and its links too); a name two \
             objects share is listed with its id:N",
        )],
        edits: false,
        kind: CmdKind::Read,
        run: super::displaycmds::list,
    },
    Spec {
        name: "display.show-only",
        summary: "Show only these parts (with the robot and work objects); hide the others",
        params: &[req("objects", Kind::Objects, "the parts to keep shown")],
        edits: true,
        kind: CmdKind::Edit,
        run: super::displaycmds::show_only,
    },
    Spec {
        name: "object.delete",
        summary: "Delete parts or work objects",
        params: &[req("objects", Kind::Objects, "the parts")],
        edits: true,
        kind: CmdKind::Edit,
        run: object_delete,
    },
    // ---- Program
    Spec {
        name: "program.sync",
        summary: "Write the station's program as RAPID",
        params: &[],
        edits: true,
        kind: CmdKind::Edit,
        run: program_sync,
    },
    Spec {
        name: "program.runs",
        summary: "Choose what a station runs: its RAPID code as written, or the code its paths generate",
        params: &[req(
            "from",
            Kind::Choice(RUNS_FROM),
            "code (the RAPID as written, with its I/O, waits and handlers) or paths (as generated); a backup always runs its code",
        )],
        edits: true,
        kind: CmdKind::Edit,
        run: program_runs,
    },
    Spec {
        name: "program.check",
        summary: "Build the program and list its diagnostics; strict=true fails when it does not build",
        params: &[opt(
            "strict",
            Kind::Bool,
            "fail when the program does not build (for an export.before hook); default false",
        )],
        edits: false,
        // It builds the program to report its diagnostics; the build is
        // not kept.
        kind: CmdKind::Read,
        run: program_check,
    },
    Spec {
        name: "simulate",
        summary: "Run the program on the virtual controller (a window plays it back); a station's run is then checked for collisions",
        params: &[
            opt("entry", Kind::Text, "the routine to run (main)"),
            opt(
                "collisions",
                Kind::Bool,
                "check a station's run for collisions afterwards (default true; an opened backup's run: collision.check)",
            ),
            opt(
                "speed",
                Kind::Integer,
                "the speed override of this run in percent, 1 to 100 (100)",
            ),
            opt(
                "log",
                Kind::File,
                "write the run's execution log (its canonical text) to this file, also when the program stops with an error",
            ),
            opt(
                "report",
                Kind::File,
                "write a JSON report of the run (final joints, I/O, cycle time, the log's SHA-256, the error) to this file, also when the program stops with an error",
            ),
            opt(
                "allow_failure",
                Kind::Bool,
                "a program that stops with an error does not fail the command (default false)",
            ),
        ],
        edits: false,
        // It runs the program on the virtual controller and keeps the run
        // for playback; the saved station does not change. Its `log=` and
        // `report=` are files: an AI client is asked before it writes them
        // (`agent::names_files`).
        kind: CmdKind::Controller,
        run: simulate,
    },
    // The viewport playback of the last run (station or backup). A view of
    // the run: the shown robot moves as with the Run panels' slider; not
    // an undo step, not saved.
    Spec {
        name: "playback.seek",
        summary: "Show the last run at one moment (the robot where it was then) and pause",
        params: &[
            opt(
                "t",
                Kind::Number,
                "seconds from the run's start (clamped to the run)",
            ),
            opt(
                "at",
                Kind::Number,
                "a fraction of the run, 0 (start) to 1 (end); instead of t",
            ),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::playbackcmds::seek,
    },
    Spec {
        name: "playback.play",
        summary: "Play the last run in the 3D view, from the start when at the end (window only)",
        params: &[opt(
            "rate",
            Kind::Number,
            "robot seconds per second, above 0 (1 is real time; kept for later plays)",
        )],
        edits: false,
        kind: CmdKind::Setting,
        run: super::playbackcmds::play,
    },
    Spec {
        name: "playback.pause",
        summary: "Pause the playback of the last run where it is",
        params: &[],
        edits: false,
        kind: CmdKind::Setting,
        run: super::playbackcmds::pause,
    },
    Spec {
        name: "playback.rewind",
        summary: "Stop the playback and show the last run's start",
        params: &[],
        edits: false,
        kind: CmdKind::Setting,
        run: super::playbackcmds::rewind,
    },
    Spec {
        name: "motion.singularities",
        summary: "List the linear and circular moves of the last run that came near a singularity",
        params: &[
            opt("wrist", Kind::Number, "degrees (2)"),
            opt("shoulder", Kind::Number, "mm (50)"),
            opt("elbow", Kind::Number, "degrees (2)"),
        ],
        edits: false,
        // It reads the last run of the station or the open backup.
        kind: CmdKind::Read,
        run: motion_singularities,
    },
    Spec {
        name: "reach.check",
        summary: "Check reach and configurations of the station's program",
        params: &[opt(
            "apply",
            Kind::Bool,
            "apply the suggested configurations",
        )],
        edits: true,
        // Without apply= it only reports, but apply=true writes
        // configurations: the stricter kind.
        kind: CmdKind::Edit,
        run: reach_check,
    },
    Spec {
        name: "autoconf",
        summary: "Auto-configure a backup routine: write the suggested configurations",
        params: &[
            req("path", Kind::Paths, "the routine"),
            opt("apply", Kind::Bool, "write them (default: only list)"),
        ],
        edits: true,
        // As `reach.check`: apply=true writes configurations.
        kind: CmdKind::Edit,
        run: autoconf,
    },
    // ---- Robot and settings
    Spec {
        name: "robot.joints",
        summary: "Set the robot's axes, degrees",
        params: &[req("deg", Kind::Text, "six values a1,…,a6")],
        edits: false,
        kind: CmdKind::Controller,
        run: robot_joints,
    },
    Spec {
        name: "robot.home",
        summary: "Robot to its all-zero pose",
        params: &[],
        edits: false,
        kind: CmdKind::Controller,
        run: robot_home,
    },
    Spec {
        name: "robot.models",
        summary: "The robot models this build carries, with their sources; current marks the one in use",
        params: &[],
        edits: false,
        kind: CmdKind::Read,
        run: robot_models,
    },
    Spec {
        name: "settings.trace",
        summary: "The tool trace: stays, fades after some seconds, or until cleared",
        params: &[
            req(
                "mode",
                Kind::Choice(&["stay", "fade", "until_cleared"]),
                "how it behaves",
            ),
            opt("fade", Kind::Number, "seconds before it fades"),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: settings_trace,
    },
    Spec {
        name: "settings.navigation",
        summary: "How the mouse turns, pans and zooms the 3D view",
        params: &[
            opt(
                "mode",
                Kind::Choice(&["standard", "cad", "ctrl", "middle", "alt"]),
                "standard (left turns), cad (middle turns, Ctrl pans, Shift zooms), ctrl (Ctrl+Shift+left turns, Ctrl+left pans), middle (Shift+middle pans), alt (Alt with the buttons)",
            ),
            opt(
                "pivot",
                Kind::Choice(&["pointer", "centre"]),
                "turn about the point under the pointer or the view's centre",
            ),
            opt(
                "zoom",
                Kind::Choice(&["pointer", "centre"]),
                "zoom toward the pointer or the centre",
            ),
            opt("invert", Kind::Bool, "the wheel zooms the other way"),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: settings_navigation,
    },
    Spec {
        name: "snap.mode",
        summary: "Where a placed target lands on the surface under it: a corner, an edge's midpoint, the face's centre, a circle's centre, or the point itself",
        params: &[req(
            "mode",
            Kind::Choice(super::snapcmds::SNAP_WORDS),
            "vertex (nearest corner of the face), edge (midpoint of its nearest edge), face (its centre), circle (centre of the nearest exact circle), free (the point itself)",
        )],
        edits: false,
        // The Place tool's setting: not saved with the station, not an undo
        // step. (The gizmo's snap steps are another thing: `tool.snap`.)
        kind: CmdKind::Setting,
        run: super::snapcmds::snap_mode,
    },
    Spec {
        name: "view.lines",
        summary: "How lines look in 3D: weight, colours, outline, and per pen width and what shows behind solids",
        params: &[
            opt(
                "weight",
                Kind::Choice(&["thin", "normal", "bold", "heavy"]),
                "every line thinner or bolder",
            ),
            opt(
                "scheme",
                Kind::Choice(&["auto", "standard", "vivid", "colourblind", "print"]),
                "the colour set (auto: print on the light theme)",
            ),
            opt("halo", Kind::Bool, "a thin outline around lines"),
            opt(
                "pen",
                Kind::Text,
                "pens for width=/hidden=: path, target, selected, hover, frame, edge, preview, trace, measure, tool, marks, axis, grid, envelope, or all",
            ),
            opt(
                "width",
                Kind::Number,
                "the pens' width in screen points (0.5-12), or default",
            ),
            opt(
                "hidden",
                Kind::Choice(&["hide", "dim", "show", "default"]),
                "what shows of the pens behind solids",
            ),
            opt(
                "role",
                Kind::Text,
                "colour roles for color=: movej, movel, movec, target, selected, hover, preview, trace, trace_ahead, measure, tool, edge, axis_x, axis_y, axis_z, grid_minor, grid_major, envelope, or all",
            ),
            opt("color", Kind::Text, "rrggbb (or \"#rrggbb\"), or default"),
            opt(
                "reset",
                Kind::Choice(&["all", "widths", "hidden", "colors"]),
                "back to the defaults",
            ),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::measuring::view_lines,
    },
    // ---- Measuring and scaling
    Spec {
        name: "measure",
        summary: "Measure a distance, chain, angle, circle, point, frame to frame or clearance; keep=true keeps it in 3D",
        params: &[
            opt(
                "kind",
                Kind::Choice(&[
                    "distance",
                    "chain",
                    "angle",
                    "circle",
                    "point",
                    "frames",
                    "clearance",
                ]),
                "what to measure (else from the arguments given)",
            ),
            opt(
                "a",
                Kind::Text,
                "a point: x,y,z (world), on:Part:x,y,z (on a part, its frame), or a frame: world, base, tcp, work, target:T, wobj:W, part:P, or a name",
            ),
            opt("b", Kind::Text, "the second point (as a=)"),
            opt("vertex", Kind::Text, "an angle's corner (as a=)"),
            opt(
                "points",
                Kind::Text,
                "points separated by | (a chain; a circle through three)",
            ),
            opt(
                "closed",
                Kind::Bool,
                "a chain back to its first point (perimeter and area)",
            ),
            opt(
                "circle",
                Kind::Text,
                "Part:N (its Nth exact circle, from 0) or a point (the exact circle nearest to it)",
            ),
            opt(
                "part",
                Kind::Text,
                "clearance from a= to this part's surface",
            ),
            opt(
                "axis",
                Kind::Choice(&["x", "y", "z", "none"]),
                "a distance along this axis of the frame only",
            ),
            opt(
                "frame",
                Kind::Text,
                "read in this frame (default: the measuring frame, else the work frame)",
            ),
            opt(
                "units",
                Kind::Choice(&["mm", "cm", "m", "in", "ft", "um"]),
                "show lengths in this unit",
            ),
            opt("keep", Kind::Bool, "keep it in the 3D view (M1, M2 …)"),
        ],
        edits: false,
        // It reads, but keep=true adds a kept measurement (kept with the
        // station, not an undo step): the stricter kind.
        kind: CmdKind::Setting,
        run: super::measuring::measure_cmd,
    },
    Spec {
        name: "measure.list",
        summary: "The kept measurements and what they read now",
        params: &[opt(
            "units",
            Kind::Choice(&["mm", "cm", "m", "in", "ft", "um"]),
            "show lengths in this unit",
        )],
        edits: false,
        kind: CmdKind::Read,
        run: super::measuring::measure_list,
    },
    Spec {
        name: "measure.delete",
        summary: "Remove kept measurements",
        params: &[req("ids", Kind::Text, "M1,M3 … or all")],
        edits: false,
        // Kept measurements are kept with the station but are not undo
        // steps (`edits: false`), so this and the next three are `Setting`.
        kind: CmdKind::Setting,
        run: super::measuring::measure_delete,
    },
    Spec {
        name: "measure.show",
        summary: "Show or hide kept measurements in 3D",
        params: &[
            req("ids", Kind::Text, "M1,M3 … or all"),
            opt("visible", Kind::Bool, "shown (default) or hidden"),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::measuring::measure_show,
    },
    Spec {
        name: "measure.frame",
        summary: "The frame measurements are read in (work: follow the station's work frame)",
        params: &[req(
            "frame",
            Kind::Text,
            "world, base, tcp, work, target:T, wobj:W, part:P or a name",
        )],
        edits: false,
        kind: CmdKind::Setting,
        run: super::measuring::measure_frame,
    },
    Spec {
        name: "measure.units",
        summary: "The units measurements are shown in",
        params: &[
            opt(
                "length",
                Kind::Choice(&["mm", "cm", "m", "in", "ft", "um"]),
                "lengths",
            ),
            opt("angle", Kind::Choice(&["deg", "rad"]), "angles"),
            opt("decimals", Kind::Text, "0-9, or auto"),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::measuring::measure_units,
    },
    Spec {
        name: "measure.export",
        summary: "Write the kept measurements to a CSV file",
        params: &[
            req("file", Kind::File, "the .csv file"),
            opt(
                "units",
                Kind::Choice(&["mm", "cm", "m", "in", "ft", "um"]),
                "lengths in this unit",
            ),
        ],
        edits: false,
        kind: CmdKind::File,
        run: super::measuring::measure_export,
    },
    Spec {
        name: "frame.work",
        summary: "The station's work frame: new targets are taught in it, measurements read in it",
        params: &[req(
            "frame",
            Kind::Text,
            "world, base, wobj:W, part:P, target:T or a name",
        )],
        edits: false,
        // The work frame is kept with the station but is not an undo step.
        kind: CmdKind::Setting,
        run: super::measuring::frame_work,
    },
    Spec {
        name: "scale",
        summary: "Scale parts (their shape), work objects and targets about a point along a frame's axes",
        params: &[
            TARGETS,
            OBJECTS,
            PATHS,
            opt(
                "factor",
                Kind::Number,
                "the same on all axes (or on along=)",
            ),
            opt("by", Kind::Vec3, "factors along the frame's X, Y, Z"),
            opt(
                "along",
                Kind::Choice(&["x", "y", "z", "all"]),
                "factor= along this axis only",
            ),
            opt("to", Kind::Number, "make measure= read this length (mm)"),
            opt(
                "measure",
                Kind::Text,
                "the kept measurement to= matches (M1 …)",
            ),
            opt(
                "frame",
                Kind::Text,
                "the axes (default: the measuring frame, else the work frame)",
            ),
            opt(
                "about",
                Kind::Text,
                "the fixed point: centre, a point or a frame (default: the frame's origin)",
            ),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: super::measuring::scale,
    },
    // ---- The perf check (M2-b1): `super::perfcmds`
    Spec {
        name: "perf.model",
        summary: "Write the generated test torus (a .glb of about the triangles asked for)",
        params: &[
            req("file", Kind::File, "the .glb to write"),
            opt(
                "triangles",
                Kind::Integer,
                "at least this many triangles, 8 to 20000000 (default 1000000)",
            ),
            opt(
                "indexed",
                Kind::Bool,
                "shared vertices (true, default) or three vertices per triangle (false)",
            ),
        ],
        edits: false,
        // It writes the file the caller names.
        kind: CmdKind::File,
        run: super::perfcmds::model,
    },
    Spec {
        name: "perf.orbit",
        summary: "Turn the 3D view in each display mode with vsync off and time every frame \
                  (window only; Esc stops it)",
        params: &[
            opt(
                "seconds",
                Kind::Number,
                "seconds counted per mode, 0.1 to 60 (default 3)",
            ),
            opt(
                "modes",
                Kind::Text,
                "a comma list of shaded, shaded_edges, wireframe, points, bounding_box \
                 (default: all)",
            ),
            opt(
                "out",
                Kind::File,
                "also write the figures as JSON to this file",
            ),
        ],
        edits: false,
        // It turns the user's view and switches vsync for a while: never a
        // plain read.
        kind: CmdKind::Setting,
        run: super::perfcmds::orbit,
    },
    Spec {
        name: "perf.report",
        summary: "List what this run measured: the last import's load time, the last pick, \
                  the last orbit",
        params: &[],
        edits: false,
        kind: CmdKind::Read,
        run: super::perfcmds::report,
    },
    // ---- Describing the station (M8: what an AI client reads first)
    Spec {
        name: "overview",
        summary: "The station at a glance: robot, parts with sizes and top faces, work objects, paths, targets, the selection",
        params: &[],
        edits: false,
        kind: CmdKind::Read,
        run: super::inspect::overview,
    },
    Spec {
        name: "find",
        summary: "Things named like a word, best first (\"table\" finds Table_1)",
        params: &[
            req("text", Kind::Text, "the word"),
            opt(
                "kind",
                Kind::Choice(&[
                    "all",
                    "parts",
                    "fixtures",
                    "workobjects",
                    "targets",
                    "paths",
                    "modules",
                ]),
                "only things of this kind",
            ),
        ],
        edits: false,
        kind: CmdKind::Read,
        run: super::inspect::find,
    },
    Spec {
        name: "describe",
        summary: "One thing in detail: a part's faces, face frames and holes, a path's moves, a target's users",
        params: &[req(
            "name",
            Kind::Text,
            "a part, work object, path, routine or target",
        )],
        edits: false,
        kind: CmdKind::Read,
        run: super::inspect::describe,
    },
    Spec {
        name: "rapid.read",
        summary: "The RAPID of the station program, or of a backup module (no module: the list)",
        params: &[opt(
            "module",
            Kind::Text,
            "a backup module (file or MODULE name)",
        )],
        edits: false,
        kind: CmdKind::Read,
        run: super::inspect::rapid_read,
    },
    Spec {
        name: "rapid.write",
        summary: "Replace a backup module's RAPID (built at once), or make RAPID the station's program",
        params: &[
            req("text", Kind::Text, "the whole module text"),
            opt("module", Kind::Text, "the backup module it replaces"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: super::inspect::rapid_write,
    },
    // ---- Changes tried first (M8)
    Spec {
        name: "preview",
        summary: "Try a command on a copy of the station and say what it would change (apply makes it)",
        params: &[req("command", Kind::Text, "the command, as typed")],
        edits: false,
        // The station is as it was, but the change is kept under an id
        // for `apply` to make: not `Read`.
        kind: CmdKind::Setting,
        run: super::aicmds::preview,
    },
    Spec {
        name: "apply",
        summary: "Make a change tried with preview, if the station is as it was",
        params: &[req("id", Kind::Text, "the preview's id (p1, p2 …)")],
        edits: true,
        kind: CmdKind::Edit,
        run: super::aicmds::apply,
    },
    // ---- AI applications (M8; never offered to an AI client)
    // The `mcp.*` and `ai.*` commands below are the user's own switches:
    // `Setting`, except the two lists (`Read`). A few of them also write a
    // file the user names (`mcp.setup write=`, `ai.chat.export`,
    // `ai.usage path=`, `ai.prices path=`) or reach a provider
    // (`ai.provider.test` / `ai.test`, `ai.ask`). They are not `File` because `File` is exactly the set of
    // commands AI clients are asked about in every mode, and these are
    // never offered to an AI client; they are not `Read` either.
    Spec {
        name: "mcp.serve",
        summary: "Let AI applications on this computer connect over MCP (or not)",
        params: &[opt(
            "on",
            Kind::Bool,
            "true lets them connect (default), false stops it",
        )],
        edits: false,
        kind: CmdKind::Setting,
        run: super::aicmds::mcp_serve,
    },
    Spec {
        name: "mcp.mode",
        summary: "What AI clients may do without asking: plan, ask or auto",
        params: &[req(
            "mode",
            Kind::Choice(&["plan", "ask", "auto"]),
            "plan proposes, ask waits for you, auto applies",
        )],
        edits: false,
        kind: CmdKind::Setting,
        run: super::aicmds::mcp_mode,
    },
    Spec {
        name: "mcp.setup",
        summary: "How to add OpenStation to an AI application (write=true writes its settings file)",
        params: &[
            req(
                "client",
                Kind::Choice(&[
                    "claude-code",
                    "claude-desktop",
                    "codex",
                    "cursor",
                    "github-copilot",
                    "vscode",
                    "visual-studio",
                    "windows",
                ]),
                "the AI application",
            ),
            opt(
                "write",
                Kind::Bool,
                "write its settings file (default: only show)",
            ),
        ],
        edits: false,
        // write=true writes an AI application's settings file.
        kind: CmdKind::Setting,
        run: super::aicmds::mcp_setup,
    },
    // ---- The network (M8-3c1): the local API's switch (never offered to
    // AI clients: one must never open a listener) and what the network
    // guard saw (offered: it reads only).
    Spec {
        name: "api.serve",
        summary: "Let programs on this computer control OpenStation through the local API (or not), on a port",
        params: &[
            opt(
                "on",
                Kind::Bool,
                "true serves (default), false stops; a port alone keeps it as it is",
            ),
            opt("port", Kind::Integer, "the port, 1024 to 65535"),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::netcmds::api_serve,
    },
    Spec {
        name: "net.report",
        summary: "Every connection, listener and program start OpenStation tried in this session, allowed or refused",
        params: &[],
        edits: false,
        kind: CmdKind::Read,
        run: super::netcmds::net_report,
    },
    // ---- Diagnostics and the log (REL-a1): `super::diagcmds`
    Spec {
        name: "diagnostics",
        summary: "The diagnostics bundle for support: versions, system, settings, network counts, what is open, crash reports, the log's last lines (no keys, no full paths)",
        params: &[
            opt(
                "names",
                Kind::Bool,
                "also the names of parts, paths, modules and the file (default false)",
            ),
            opt(
                "lines",
                Kind::Integer,
                "lines of this run's log, 0 to 2000 (default 400)",
            ),
        ],
        edits: false,
        kind: CmdKind::Read,
        run: super::diagcmds::diagnostics,
    },
    Spec {
        name: "diagnostics.save",
        summary: "Write the diagnostics bundle to a text file (it is never sent anywhere)",
        params: &[
            req("path", Kind::File, "the text file to write"),
            opt(
                "names",
                Kind::Bool,
                "also the names of parts, paths, modules and the file (default false)",
            ),
            opt(
                "lines",
                Kind::Integer,
                "lines of this run's log, 0 to 2000 (default 400)",
            ),
        ],
        edits: false,
        // It writes the file the caller names.
        kind: CmdKind::File,
        run: super::diagcmds::diagnostics_save,
    },
    Spec {
        name: "log.level",
        summary: "How much the log keeps: error, warn, info (default), debug, trace or off",
        params: &[req(
            "level",
            Kind::Choice(&["error", "warn", "info", "debug", "trace", "off"]),
            "the detail",
        )],
        edits: false,
        kind: CmdKind::Setting,
        run: super::diagcmds::log_level,
    },
    Spec {
        name: "log.folder",
        summary: "Show the log folder in the file manager (in the window; elsewhere it names the folder)",
        params: &[],
        edits: false,
        // It starts the system's file manager: never a plain read.
        kind: CmdKind::Setting,
        run: super::diagcmds::log_folder,
    },
    Spec {
        name: "crash.list",
        summary: "The crash reports kept on this computer, newest first: when, the thread, the first line, the place (never sent anywhere)",
        params: &[opt(
            "pending",
            Kind::Bool,
            "only the stops of OpenStation not seen yet, as the next start offers them (default false)",
        )],
        edits: false,
        kind: CmdKind::Read,
        run: super::diagcmds::crash_list,
    },
    Spec {
        name: "crash.show",
        summary: "One crash report's text: the message, the place, the backtrace and the log's last lines (keys and folders left out)",
        params: &[req(
            "name",
            Kind::Text,
            "the report's file name as crash.list shows it (crash-<time>-<process>.txt)",
        )],
        edits: false,
        kind: CmdKind::Read,
        run: super::diagcmds::crash_show,
    },
    // ---- The assistant (M8 stage 2; never offered to AI clients)
    Spec {
        name: "ai.enable",
        summary: "Use the assistant (or not): it reaches its AI providers over the network only while on",
        params: &[opt(
            "on",
            Kind::Bool,
            "true switches it on (default), false off",
        )],
        edits: false,
        kind: CmdKind::Setting,
        run: super::netcmds::ai_enable,
    },
    Spec {
        name: "ai.provider.add",
        summary: "Set up an AI provider: a preset (ai.provider.list shows them) or kind/url/model",
        params: &[
            opt("preset", Kind::Text, "a preset's number, id or name"),
            opt("id", Kind::Text, "its name here"),
            opt(
                "kind",
                Kind::Choice(&["anthropic", "openai-responses", "openai-chat", "gemini"]),
                "the wire format",
            ),
            opt("url", Kind::Text, "its address"),
            opt("model", Kind::Text, "the model"),
            opt(
                "auth",
                Kind::Text,
                "key (kept in the credential store), none, env:VAR or helper:<command>",
            ),
            opt(
                "place",
                Kind::Text,
                "where the key goes: x-api-key, bearer, x-goog-api-key, header:NAME",
            ),
            opt(
                "effort",
                Kind::Choice(&["low", "medium", "high", "xhigh", "max"]),
                "how hard it thinks",
            ),
            opt("max_output", Kind::Integer, "most output tokens per turn"),
            opt("context", Kind::Integer, "its context window, tokens"),
            opt(
                "compact",
                Kind::Bool,
                "the small tool set (models with little context)",
            ),
            opt("default", Kind::Bool, "use it for new chats"),
            opt(
                "fallbacks",
                Kind::Text,
                "up to 3 models to try when it cannot answer or declines: model or provider:model, comma-separated",
            ),
            opt(
                "timeout",
                Kind::Integer,
                "seconds its answer may keep a turn waiting, 1 to 3600 (0 or none: 300, or 600 on this computer)",
            ),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::provider_add,
    },
    Spec {
        name: "ai.provider.list",
        summary: "The AI providers set up, and the presets",
        params: &[],
        edits: false,
        kind: CmdKind::Read,
        run: super::assistcmds::provider_list,
    },
    Spec {
        name: "ai.provider.remove",
        summary: "Remove an AI provider and its kept key",
        params: &[req("id", Kind::Text, "the provider")],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::provider_remove,
    },
    Spec {
        name: "ai.provider.use",
        summary: "Use this AI provider for new chats",
        params: &[req("id", Kind::Text, "the provider")],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::provider_use,
    },
    Spec {
        name: "ai.key",
        summary: "Keep a provider's API key in the system's credential store (no key: forget it)",
        params: &[
            req("provider", Kind::Text, "the provider"),
            opt("key", Kind::Text, "the key (hidden in the Command line)"),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::key,
    },
    Spec {
        name: "ai.model",
        summary: "Choose a provider's model and effort",
        params: &[
            opt(
                "provider",
                Kind::Text,
                "the provider (default: the default one)",
            ),
            opt("model", Kind::Text, "the model"),
            opt(
                "effort",
                Kind::Choice(&["low", "medium", "high", "xhigh", "max", "default"]),
                "how hard it thinks (default: the model's own; a change restarts the provider's cache)",
            ),
            opt(
                "tools",
                Kind::Choice(&["full", "deferred", "compact"]),
                "how new chats get the tools: all, found on demand (tool_search), or the small set",
            ),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::model,
    },
    // The documented name first (`help` lists it first), then the older
    // name: two specs, one run function (the engine has no aliases). Every
    // list of command names that holds one holds the other
    // (`super::DOCUMENTED_NAMES`).
    Spec {
        name: "ai.provider.test",
        summary: "Ask a provider for one word: is it set up right? (a few tokens)",
        params: &[AI_PROVIDER],
        edits: false,
        // It sends a request to the provider and spends a few tokens.
        kind: CmdKind::Setting,
        run: super::assistcmds::test,
    },
    Spec {
        name: "ai.test",
        summary: "Same as ai.provider.test: ask a provider for one word (a few tokens)",
        params: &[AI_PROVIDER],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::test,
    },
    Spec {
        name: "ai.ask",
        summary: "Ask the assistant (in the window: its panel; without one: Plan or Auto, the answer here)",
        params: &[
            req(
                "text",
                Kind::Text,
                "what to ask; @name adds a description of a thing",
            ),
            opt(
                "provider",
                Kind::Text,
                "the provider (default: the default one)",
            ),
            opt("max_turns", Kind::Integer, "most model turns (default 12)"),
            // Picture files go with the words (M8-2a9). The list is one
            // value, the paths separated by `;` (a file name may hold a
            // comma); each is read and checked against the limits.
            opt(
                "images",
                Kind::File,
                "picture files to send with it (PNG, JPEG, GIF, WebP; several separated by ;)",
            ),
            opt(
                "attached",
                Kind::Bool,
                "in the window: also send the pictures attached in the Assistant panel (dropped, pasted, the 3D view)",
            ),
        ],
        edits: false,
        // It runs the assistant, whose own tool calls go through the
        // permission rules one by one; the command itself is not an undo
        // step and is not tried on a copy.
        kind: CmdKind::Setting,
        run: super::assistcmds::ask,
    },
    Spec {
        name: "ai.compact",
        summary: "Summarize the open chat to free its context (focus: what to keep)",
        params: &[opt("focus", Kind::Text, "what to keep in particular")],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::window_only,
    },
    Spec {
        name: "ai.mode",
        summary: "What the assistant may change without asking: plan (proposes only), ask (waits for Apply), auto",
        params: &[req("mode", Kind::Text, "plan, ask or auto")],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::mode,
    },
    // The documented name first, then the older one (see `ai.provider.test`).
    Spec {
        name: "ai.chat.new",
        summary: "Start a new chat in the Assistant panel",
        params: &[AI_PROVIDER],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::window_only,
    },
    Spec {
        name: "ai.new",
        summary: "Same as ai.chat.new: start a new chat in the Assistant panel",
        params: &[AI_PROVIDER],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::window_only,
    },
    Spec {
        name: "ai.stop",
        summary: "Stop the assistant (what it has not run yet is not run)",
        params: &[],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::window_only,
    },
    Spec {
        name: "ai.continue",
        summary: "Let the open chat go on past the budget",
        params: &[],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::window_only,
    },
    Spec {
        name: "ai.pin",
        summary: "Pin a note to the open chat: kept word for word through compaction",
        params: &[req("text", Kind::Text, "the note")],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::window_only,
    },
    Spec {
        name: "ai.instructions",
        summary: "The open chat's own instructions (text= sets them, text=\"\" takes them away; none: shows them); they go with the next message",
        params: &[opt(
            "text",
            Kind::Text,
            "what the assistant should keep to in this chat",
        )],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::window_only,
    },
    Spec {
        name: "ai.chat.open",
        summary: "Open a kept chat in the Assistant panel and go on with it",
        params: &[req("id", Kind::Text, "the chat (ai.chat.list)")],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::window_only,
    },
    Spec {
        name: "ai.chat.list",
        summary: "The assistant's chats, newest first",
        params: &[],
        edits: false,
        kind: CmdKind::Read,
        run: super::assistcmds::chat_list,
    },
    Spec {
        name: "ai.chat.export",
        summary: "Write a chat as Markdown (or JSON for a .json path)",
        params: &[
            req("id", Kind::Text, "the chat"),
            req("path", Kind::File, "where"),
        ],
        edits: false,
        // It writes a file the user names (see the note above `mcp.serve`).
        kind: CmdKind::Setting,
        run: super::assistcmds::chat_export,
    },
    Spec {
        name: "ai.result",
        summary: "Write a long tool result the assistant cut (and kept whole) to a file, by its handle",
        params: &[
            req("id", Kind::Text, "the chat (ai.chat.list)"),
            req(
                "handle",
                Kind::Text,
                "the handle the cut result named (r1, r2 ...)",
            ),
            req("path", Kind::File, "where"),
        ],
        edits: false,
        // It writes a file the user names, like `ai.chat.export` (see the
        // note above `mcp.serve`).
        kind: CmdKind::Setting,
        run: super::assistcmds::result,
    },
    Spec {
        name: "ai.chat.delete",
        summary: "Delete a kept chat",
        params: &[req("id", Kind::Text, "the chat")],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::chat_delete,
    },
    Spec {
        name: "ai.usage",
        summary: "Tokens and money spent today, this month and per day, and each provider's last rate limits (path= writes every turn as CSV)",
        params: &[
            opt("path", Kind::File, "a .csv file"),
            opt(
                "days",
                Kind::Integer,
                "per-day rows for the last n days (default 7, at most 400)",
            ),
            opt(
                "provider",
                Kind::Text,
                "only this provider's spending and limits",
            ),
        ],
        edits: false,
        // It reports, but path= writes a file: not `Read`.
        kind: CmdKind::Setting,
        run: super::assistcmds::usage,
    },
    Spec {
        name: "ai.budget",
        summary: "Spending limits per chat, day and month, for all providers together or for one (provider=); 0 removes one, clear=true all of the scope's; compact_at: when to compact",
        params: &[
            opt(
                "provider",
                Kind::Text,
                "this provider's own limits (counting its spending only); without it the total",
            ),
            opt("clear", Kind::Bool, "remove every limit of the scope first"),
            opt("chat_usd", Kind::Number, "dollars per chat"),
            opt("day_usd", Kind::Number, "dollars per day"),
            opt("month_usd", Kind::Number, "dollars per month"),
            opt("chat_tokens", Kind::Integer, "tokens per chat"),
            opt("day_tokens", Kind::Integer, "tokens per day"),
            opt("month_tokens", Kind::Integer, "tokens per month"),
            opt(
                "compact_at",
                Kind::Number,
                "compact when the context is this full (% or 0–1)",
            ),
            // M8-2a10.
            opt(
                "summary",
                Kind::Text,
                "the model summaries go to: provider:model, or a model of the chat's provider; none (or empty) for the chat's own model",
            ),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::budget,
    },
    Spec {
        name: "ai.prices",
        summary: "The price table (US$ per million tokens, dated); path= writes it to edit",
        params: &[opt("path", Kind::File, "a .json file")],
        edits: false,
        // It reports, but path= writes a file: not `Read`.
        kind: CmdKind::Setting,
        run: super::assistcmds::prices,
    },
    Spec {
        name: "ai.fallback",
        summary: "A provider's fallback models, tried in order when it is overloaded, rate limited, out of credit, unreachable or declines (models= sets them, empty clears; none: lists them); reset=true takes the open chat back to its own provider; use=<id> (model=) asks another provider in the open chat now",
        params: &[
            opt(
                "provider",
                Kind::Text,
                "the provider (default: the default one)",
            ),
            opt(
                "models",
                Kind::Text,
                "up to 3, in order: model (the same provider) or provider:model, comma-separated; empty clears",
            ),
            opt(
                "reset",
                Kind::Bool,
                "the open chat goes back to its own provider after a decline moved it (the window)",
            ),
            opt(
                "use",
                Kind::Text,
                "the open chat's waiting request goes again now to this provider, the rest of the request with it (the window offers one on this computer when a provider cannot be reached)",
            ),
            opt(
                "model",
                Kind::Text,
                "the model use= asks (default: that provider's own model; the window's offer names the one it offers)",
            ),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::fallback,
    },
    // Allow rules, the sent-data log and the context (M8-2a7).
    Spec {
        name: "ai.allow",
        summary: "The changes the assistant makes without asking in Ask mode: name= adds a rule for a command (only changes tried on a copy; never files, the controller or settings), remove=true takes it away, none lists them; all=true applies the open chat's changes without asking until it ends",
        params: &[
            opt(
                "name",
                Kind::Text,
                "the command (target.spin) or its tool name (target_spin)",
            ),
            opt("remove", Kind::Bool, "take the rule for name= away"),
            opt(
                "all",
                Kind::Bool,
                "Apply all in this chat: the open chat's changes apply without asking (true) or wait for Apply again (false; the window)",
            ),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::allow,
    },
    Spec {
        name: "ai.sent",
        summary: "What the assistant sent in a chat: one row per request (when, provider, model, host, bytes, messages, tools), never a key or a header; path= writes it (.csv, else JSON lines)",
        params: &[
            opt(
                "id",
                Kind::Text,
                "the chat (ai.chat.list; the window: the open chat by default)",
            ),
            opt("path", Kind::File, "a .csv or .jsonl file"),
        ],
        edits: false,
        // It reports, but path= writes a file: not `Read`.
        kind: CmdKind::Setting,
        run: super::assistcmds::sent,
    },
    Spec {
        name: "ai.context",
        summary: "How full a chat's context is: the instructions, the tools loaded and deferred, the station, the messages, the pictures, the attachments, the window, when it is compacted and the provider's last count",
        params: &[opt(
            "id",
            Kind::Text,
            "the chat (ai.chat.list; the window: the open chat by default)",
        )],
        edits: false,
        kind: CmdKind::Read,
        run: super::assistcmds::context,
    },
    // ---- The assistant's skills (M8-5a1): `super::skillcmds`
    Spec {
        name: "ai.skill.list",
        summary: "The assistant's skills: built in, yours and (when switched on) other assistants', each on or off, with what could not be read",
        params: &[],
        edits: false,
        kind: CmdKind::Read,
        run: super::skillcmds::list,
    },
    Spec {
        name: "ai.skill.show",
        summary: "One skill whole: its front matter, where it comes from and its instructions",
        params: &[req("name", Kind::Text, "the skill (ai.skill.list)")],
        edits: false,
        kind: CmdKind::Read,
        run: super::skillcmds::show,
    },
    Spec {
        name: "ai.skill.new",
        summary: "Write a new skill of yours (a SKILL.md in your skills folder) to fill in; new chats offer it",
        params: &[
            req(
                "name",
                Kind::Text,
                "lowercase letters, numbers and hyphens, at most 64 characters",
            ),
            req(
                "description",
                Kind::Text,
                "what the skill does and when the assistant should load it",
            ),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::skillcmds::new,
    },
    Spec {
        name: "ai.skill.enable",
        summary: "Switch a skill on: new chats offer it",
        params: &[req("name", Kind::Text, "the skill (ai.skill.list)")],
        edits: false,
        kind: CmdKind::Setting,
        run: super::skillcmds::enable,
    },
    Spec {
        name: "ai.skill.disable",
        summary: "Switch a skill off: new chats do not offer it",
        params: &[req("name", Kind::Text, "the skill (ai.skill.list)")],
        edits: false,
        kind: CmdKind::Setting,
        run: super::skillcmds::disable,
    },
    Spec {
        name: "ai.skill.reload",
        summary: "Read the skills again (after editing them); others= also reads, or stops reading, other assistants' skills on this computer",
        params: &[opt(
            "others",
            Kind::Bool,
            "also read the skills in ~/.agents/skills and ~/.claude/skills (kept; off by default)",
        )],
        edits: false,
        kind: CmdKind::Setting,
        run: super::skillcmds::reload,
    },
    Spec {
        name: "ai.skill.use",
        summary: "Use a skill in the open chat now, as /name does in the Assistant panel: its instructions go with a message to the model",
        params: &[
            req("name", Kind::Text, "the skill (ai.skill.list)"),
            opt("args", Kind::Text, "what the skill should work on"),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::assistcmds::window_only,
    },
    Spec {
        name: "ai.skill.folder",
        summary: "Show your skills folder in the system's file manager (the window; made when missing); otherwise say where it is",
        params: &[],
        edits: false,
        kind: CmdKind::Setting,
        run: super::skillcmds::folder,
    },
    // ---- The assistant's memory (M8-5a2): `super::memorycmds`. Hidden from
    // AI clients; the built-in assistant proposes through its own tool.
    Spec {
        name: "ai.memory.show",
        summary: "The assistant's memory with numbered lines: yours (every chat) and the open station's (its chats), or one of them",
        params: &[opt(
            "scope",
            Kind::Text,
            "user (yours) or station (the open station's); both when left out",
        )],
        edits: false,
        kind: CmdKind::Read,
        run: super::memorycmds::show,
    },
    Spec {
        name: "ai.memory.add",
        summary: "Add a line to the assistant's memory; replace= replaces the one line that holds those words",
        params: &[
            req(
                "scope",
                Kind::Text,
                "user (yours, every chat) or station (the open station's; it must be saved)",
            ),
            req("text", Kind::Text, "the line to remember"),
            opt(
                "replace",
                Kind::Text,
                "words of the one line this line replaces",
            ),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::memorycmds::add,
    },
    Spec {
        name: "ai.memory.forget",
        summary: "Remove the one line of the assistant's memory that holds these words (refused when none or several do)",
        params: &[
            req(
                "scope",
                Kind::Text,
                "user (yours) or station (the open station's)",
            ),
            req("text", Kind::Text, "words of the line to remove"),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::memorycmds::forget,
    },
    Spec {
        name: "ai.memory.set",
        summary: "Set the whole text of the assistant's memory (the Memory editors' Save); text=\"\" forgets it all",
        params: &[
            req(
                "scope",
                Kind::Text,
                "user (yours) or station (the open station's)",
            ),
            opt("text", Kind::Text, "the whole memory, Markdown"),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::memorycmds::set,
    },
    Spec {
        name: "ai.memory.folder",
        summary: "Show the assistant's memory folder in the system's file manager (the window; made when missing); otherwise say where it is",
        params: &[],
        edits: false,
        kind: CmdKind::Setting,
        run: super::memorycmds::folder,
    },
    // ---- The assistant's subagents (M8-5b1): `super::agentcmds`
    Spec {
        name: "ai.agent.list",
        summary: "The assistant's subagents (read-only helpers): built in and yours, each with its tools, with what could not be read",
        params: &[],
        edits: false,
        kind: CmdKind::Read,
        run: super::agentcmds::list,
    },
    Spec {
        name: "ai.agent.run",
        summary: "Ask a subagent: it works on a copy of the station in Plan mode, changes nothing and answers (the window: in the open chat, which waits for it; otherwise here)",
        params: &[
            req("kind", Kind::Text, "the subagent (ai.agent.list)"),
            req("task", Kind::Text, "what it should find out, whole"),
            opt(
                "provider",
                Kind::Text,
                "the provider it asks (the default one; the window: the open chat's)",
            ),
        ],
        edits: false,
        // It spends money: the user's own setting, never reading.
        kind: CmdKind::Setting,
        run: super::agentcmds::run,
    },
    // ---- The user's hooks (M8-5b2): `super::hookcmds`. Hidden from AI
    // clients: only the user sets hooks.
    Spec {
        name: "hook.add",
        summary: "Add a hook: OpenStation commands run when something happens (a hook of the same name is replaced)",
        params: &[
            req("name", Kind::Text, "its name"),
            req(
                "event",
                Kind::Text,
                "when: station.opened, station.saved, export.before, simulation.finished or tool.before",
            ),
            req(
                "run",
                Kind::Text,
                "the commands, ; between them; ${name} words of the event in values (${path} …)",
            ),
            opt(
                "when",
                Kind::Text,
                "tool.before only: the tools it runs for, a pattern with * (target_* or target.*)",
            ),
            opt(
                "blocks",
                Kind::Bool,
                "export.before and tool.before: a failed command stops the export or the call",
            ),
        ],
        edits: false,
        kind: CmdKind::Setting,
        run: super::hookcmds::add,
    },
    Spec {
        name: "hook.list",
        summary: "The hooks: each with its event, what it runs, whether it blocks and is on; where they are kept",
        params: &[],
        edits: false,
        kind: CmdKind::Read,
        run: super::hookcmds::list,
    },
    Spec {
        name: "hook.remove",
        summary: "Remove a hook",
        params: &[req("name", Kind::Text, "the hook (hook.list)")],
        edits: false,
        kind: CmdKind::Setting,
        run: super::hookcmds::remove,
    },
    Spec {
        name: "hook.enable",
        summary: "Switch a hook on",
        params: &[req("name", Kind::Text, "the hook (hook.list)")],
        edits: false,
        kind: CmdKind::Setting,
        run: super::hookcmds::enable,
    },
    Spec {
        name: "hook.disable",
        summary: "Switch a hook off (kept, not run)",
        params: &[req("name", Kind::Text, "the hook (hook.list)")],
        edits: false,
        kind: CmdKind::Setting,
        run: super::hookcmds::disable,
    },
    Spec {
        name: "hook.test",
        summary: "Try a hook on a copy of the station with sample words: what it would run, and whether it would block",
        params: &[req("name", Kind::Text, "the hook (hook.list)")],
        edits: false,
        // It works on a copy and writes no file: it changes nothing.
        kind: CmdKind::Read,
        run: super::hookcmds::test,
    },
    // ---- Collisions (M3): `super::collisioncmds`
    Spec {
        name: "collision.check",
        summary: "Check the last run (station or backup) for collisions of the robot's base, links and tool with each other and the parts, with contact times; what=pose checks the robot where it stands",
        params: &[
            opt(
                "what",
                Kind::Choice(super::collisioncmds::WHAT),
                "run (the last run, default) or pose (the robot's axes now)",
            ),
            opt(
                "clearance",
                Kind::Number,
                "mm: pairs closer than this are near misses (default: the station's, 0)",
            ),
            opt(
                "tip",
                Kind::Number,
                "mm of the tool before its TCP left out (default 5)",
            ),
            opt(
                "bodies",
                Kind::Text,
                "only pairs with one of these: names (* any run), id:<n>, robot, links, tool, parts, @sel, @all",
            ),
        ],
        edits: false,
        // It reports; the report is kept with the run it is of (the
        // window's card shows it), like the run itself.
        kind: CmdKind::Read,
        run: super::collisioncmds::check,
    },
    Spec {
        name: "collision.matrix",
        summary: "Which pairs of bodies the collision check looks at: with nothing, the pairs that are off and why; a= [b=] on= turns pairs on or off, reset=true puts every pair back, clearance= the station's near-miss distance (one undo step, saved with the station)",
        params: &[
            opt(
                "a",
                Kind::Text,
                "bodies: names (* any run), id:<n>, robot, links, tool, parts, @sel, @all",
            ),
            opt(
                "b",
                Kind::Text,
                "the bodies on the other side of each pair (default: every pair within a=)",
            ),
            opt(
                "on",
                Kind::Bool,
                "true checks the pairs, false leaves them out",
            ),
            opt("reset", Kind::Bool, "every pair back to its default"),
            opt(
                "clearance",
                Kind::Number,
                "mm: the station's near-miss distance (0: contacts only)",
            ),
        ],
        edits: true,
        // With nothing it only lists, but every other form is an undo
        // step: the stricter kind.
        kind: CmdKind::Edit,
        run: super::collisioncmds::matrix,
    },
    Spec {
        name: "collision.live",
        summary: "The window's live collision highlight: bodies in contact are tinted while you jog the robot and while a run plays (a preference); with nothing, whether it is on",
        params: &[opt("on", Kind::Bool, "true switches it on, false off")],
        edits: false,
        // A per-user preference of the window, kept with the settings; it
        // changes nothing of the station.
        kind: CmdKind::Setting,
        run: super::collisioncmds::live,
    },
    // ---- The Developer section and the managed Python (M8-4a1; never
    // offered to AI clients: they change preferences or download programs).
    Spec {
        name: "dev.enable",
        summary: "The Developer section (or not): Python extensions run, and their Python may be set up, only while on",
        params: &[opt(
            "on",
            Kind::Bool,
            "true switches it on (default), false off",
        )],
        edits: false,
        kind: CmdKind::Setting,
        run: super::extcmds::dev_enable,
    },
    Spec {
        name: "ext.python",
        summary: "Python for extensions: status, install or update (downloads; needs yes=true without the window), or use another Python",
        params: &[
            opt(
                "action",
                Kind::Choice(&["status", "install", "update", "use"]),
                "what to do (default status)",
            ),
            opt(
                "path",
                Kind::File,
                "with action=use: the Python program (none: OpenStation's own again)",
            ),
            opt(
                "yes",
                Kind::Bool,
                "with install or update: go ahead with the download (the window asks with a card)",
            ),
        ],
        edits: false,
        // Install and Update download programs; `use` changes a preference.
        kind: CmdKind::Setting,
        run: super::extcmds::python,
    },
    Spec {
        name: "ext.mode",
        summary: "What runs of extensions you start may change without asking: plan, ask (Keep or Undo), auto",
        params: &[req(
            "mode",
            Kind::Choice(&["plan", "ask", "auto"]),
            "plan, ask or auto",
        )],
        edits: false,
        kind: CmdKind::Setting,
        run: super::extcmds::mode,
    },
    // ---- The extensions' processes and runs (M8-4a2-1; only with the
    // Developer section on). `ext.run` and `ext.reload` start Python
    // processes: the window runs them in the background.
    Spec {
        name: "ext.list",
        summary: "The Python extensions in the extensions folder: state, access, commands, and the files that do not load",
        params: &[],
        edits: false,
        kind: CmdKind::Read,
        run: super::extcmds::list,
    },
    Spec {
        name: "ext.enable",
        summary: "Switch a Python extension on (it starts when one of its commands runs)",
        params: &[req("name", Kind::Text, "the extension (ext.list)")],
        edits: false,
        // A preference, kept with the settings.
        kind: CmdKind::Setting,
        run: super::extcmds::enable,
    },
    Spec {
        name: "ext.disable",
        summary: "Switch a Python extension off: its process ends and its commands go",
        params: &[req("name", Kind::Text, "the extension (ext.list)")],
        edits: false,
        kind: CmdKind::Setting,
        run: super::extcmds::disable,
    },
    Spec {
        name: "ext.reload",
        summary: "Start Python extensions again (their files read anew, their crash count cleared)",
        params: &[opt(
            "name",
            Kind::Text,
            "the extension, several with commas, or @all (default)",
        )],
        edits: true,
        // It changes no station, but it ends and starts programs whose
        // commands then change: the stricter kind.
        kind: CmdKind::Edit,
        run: super::extcmds::reload,
    },
    Spec {
        name: "ext.run",
        summary: "Run a Python extension's command (x.<extension>.<command> key=value ...) or press its panel's button (panel <extension> <panel> <button>)",
        params: &[req(
            "line",
            Kind::Text,
            "the command as typed, in quotes, e.g. \"x.grid-tools.make-grid part=Table count=2\"",
        )],
        edits: true,
        kind: CmdKind::Edit,
        run: super::extcmds::run,
    },
    Spec {
        name: "ext.log",
        summary: "The end of a Python extension's log (what it printed, its tracebacks, OpenStation's notes)",
        params: &[
            req("name", Kind::Text, "the extension"),
            opt("lines", Kind::Integer, "how many lines (default 40)"),
        ],
        edits: false,
        kind: CmdKind::Read,
        run: super::extcmds::log,
    },
    // ---- Source mode (M8-6a1; never offered to MCP clients or extensions,
    // offered to the built-in assistant only when it is set up). Reading
    // commands are Read; every command that writes a file or starts a
    // program is File.
    Spec {
        name: "dev.source.init",
        summary: "Set source mode up for OpenStation's own sources: a git checkout as it is, a folder without git history copied into a private repository",
        params: &[opt(
            "root",
            Kind::File,
            "the folder of the sources, with Cargo.toml and crates/openstation-app (default: found around this program)",
        )],
        edits: false,
        kind: CmdKind::File,
        run: super::devcmds::init,
    },
    Spec {
        name: "dev.source.status",
        summary: "Source mode: the sources, the official build, what runs now, each branch's uncommitted changes and merge",
        params: &[],
        edits: false,
        kind: CmdKind::Read,
        run: super::devcmds::status,
    },
    Spec {
        name: "dev.source.branch",
        summary: "A new branch of your own (my/<name>) in a folder of its own, from the official sources or a branch or commit",
        params: &[
            req(
                "name",
                Kind::Text,
                "the branch's name: lower-case letters, digits and - (it becomes my/<name>)",
            ),
            opt(
                "from",
                Kind::Text,
                "where it starts: a branch or commit (default: the official sources)",
            ),
        ],
        edits: false,
        kind: CmdKind::File,
        run: super::devcmds::branch,
    },
    Spec {
        name: "dev.source.list",
        summary: "Your branches (my/*): where each started, its uncommitted changes, its last build",
        params: &[],
        edits: false,
        kind: CmdKind::Read,
        run: super::devcmds::list,
    },
    Spec {
        name: "dev.source.read",
        summary: "Read a file of a branch, with line numbers (inside the branch's folder only)",
        params: &[
            req(
                "path",
                Kind::File,
                "the file, from the branch's folder (crates/openstation-app/src/i18n.rs)",
            ),
            opt(
                "lines",
                Kind::Text,
                "a line range, 10-40 or 10- (default: from the start, at most 2000 lines)",
            ),
            opt(
                "branch",
                Kind::Text,
                "the branch (default: the one running now, or the only one)",
            ),
        ],
        edits: false,
        kind: CmdKind::Read,
        run: super::devcmds::read,
    },
    Spec {
        name: "dev.source.search",
        summary: "Find the lines of a branch's files that hold a text (plain text, case as given; target, dist and .git left out)",
        params: &[
            req("text", Kind::Text, "the text to find"),
            opt(
                "glob",
                Kind::Text,
                "only files matching this: *.rs, crates/**/i18n.rs",
            ),
            opt(
                "branch",
                Kind::Text,
                "the branch (default: the one running now, or the only one)",
            ),
        ],
        edits: false,
        kind: CmdKind::Read,
        run: super::devcmds::search,
    },
    Spec {
        name: "dev.source.write",
        summary: "Write a whole file of a branch (inside the branch's folder only; a new file and its folders are made)",
        params: &[
            req("path", Kind::File, "the file, from the branch's folder"),
            req("text", Kind::Text, "the file's whole new text"),
            opt(
                "branch",
                Kind::Text,
                "the branch (default: the one running now, or the only one)",
            ),
        ],
        edits: false,
        kind: CmdKind::File,
        run: super::devcmds::write,
    },
    Spec {
        name: "dev.source.edit",
        summary: "Replace an exact text in a file of a branch: old= must be found once, or all=true replaces every one",
        params: &[
            req("path", Kind::File, "the file, from the branch's folder"),
            req(
                "old",
                Kind::Text,
                "the exact text to replace (spaces and line ends too)",
            ),
            opt(
                "new",
                Kind::Text,
                "the text in its place (default: nothing)",
            ),
            opt(
                "all",
                Kind::Bool,
                "replace every place old= is found (default: it must be found once)",
            ),
            opt(
                "branch",
                Kind::Text,
                "the branch (default: the one running now, or the only one)",
            ),
        ],
        edits: false,
        kind: CmdKind::File,
        run: super::devcmds::edit,
    },
    Spec {
        name: "dev.source.diff",
        summary: "A branch's change since it started: the files and line counts, then the unified diff (new files included)",
        params: &[
            opt(
                "branch",
                Kind::Text,
                "the branch (default: the one running now, or the only one)",
            ),
            opt(
                "stat",
                Kind::Bool,
                "only the files and how many lines changed",
            ),
        ],
        edits: false,
        kind: CmdKind::Read,
        run: super::devcmds::diff,
    },
    Spec {
        name: "dev.source.commit",
        summary: "Commit every change of a branch with a message (completes a merge in progress); needs your git name and e-mail",
        params: &[
            req("message", Kind::Text, "the commit message"),
            opt(
                "branch",
                Kind::Text,
                "the branch (default: the one running now, or the only one)",
            ),
        ],
        edits: false,
        kind: CmdKind::File,
        run: super::devcmds::commit,
    },
    Spec {
        name: "dev.source.delete",
        summary: "Delete branches: each one's folder, the branch, its build folder and its builds",
        params: &[
            req(
                "name",
                Kind::Text,
                "the branches, comma-separated (my/ may be left out)",
            ),
            opt(
                "force",
                Kind::Bool,
                "also when they have uncommitted changes (those are lost)",
            ),
        ],
        edits: false,
        kind: CmdKind::File,
        run: super::devcmds::delete,
    },
    Spec {
        name: "dev.source.abort-merge",
        summary: "Abort the merge in progress on a branch: its files go back to how they were before it",
        params: &[opt(
            "branch",
            Kind::Text,
            "the branch (default: the one running now, or the only one)",
        )],
        edits: false,
        kind: CmdKind::File,
        run: super::devcmds::abort_merge,
    },
    Spec {
        name: "dev.source.exec",
        summary: "Run another program in a branch's folder, its arguments passed one by one (no shell); stopped after 120 s",
        params: &[
            req(
                "program",
                Kind::Text,
                "the program: its full path, or a name found on the PATH",
            ),
            opt(
                "args",
                Kind::Text,
                "its arguments, separated by spaces; double quotes keep spaces",
            ),
            opt(
                "branch",
                Kind::Text,
                "the branch (default: the one running now, or the only one)",
            ),
        ],
        edits: false,
        kind: CmdKind::File,
        run: super::devcmds::exec,
    },
    // ---- Simulated I/O (station and backup alike; `crate::io`). Each
    // change is one undo step on every listed signal, saved with the
    // station, used by the next run.
    Spec {
        name: "io.signals",
        summary: "The signals of the station or the opened backup: type, start value, where from (EIO.cfg or station), what uses them, problems",
        params: &[opt(
            "problems",
            Kind::Bool,
            "only signals with a problem (not listed, or of another type than the instruction that uses them)",
        )],
        edits: false,
        kind: CmdKind::Read,
        run: super::iocmds::signals,
    },
    Spec {
        name: "io.signal.add",
        summary: "Add signals to the list (several names at once)",
        params: &[
            req("names", Kind::Text, "new signal names, comma-separated"),
            req(
                "type",
                Kind::Choice(&crate::io::KIND_WORDS),
                "digital, analog or group, input or output",
            ),
            opt("initial", Kind::Number, "the value it starts with (0)"),
            opt("min", Kind::Number, "an analog signal's lowest value"),
            opt("max", Kind::Number, "an analog signal's highest value"),
            opt(
                "bits",
                Kind::Integer,
                "a group signal's width, 1 to 32 (23)",
            ),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: super::iocmds::signal_add,
    },
    Spec {
        name: "io.signal.edit",
        summary: "Change every listed signal: type, start value, limits, width (a backup's EIO.cfg signals: start value only)",
        params: &[
            req("names", Kind::Signals, "the signals"),
            opt(
                "type",
                Kind::Choice(&crate::io::KIND_WORDS),
                "digital, analog or group, input or output",
            ),
            opt("initial", Kind::Number, "the value it starts with"),
            opt("min", Kind::Number, "an analog signal's lowest value"),
            opt("max", Kind::Number, "an analog signal's highest value"),
            opt("bits", Kind::Integer, "a group signal's width, 1 to 32"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: super::iocmds::signal_edit,
    },
    Spec {
        name: "io.signal.delete",
        summary: "Delete signals from the list (not a backup's EIO.cfg signals)",
        params: &[
            req("names", Kind::Signals, "the signals"),
            opt(
                "rules",
                Kind::Bool,
                "also delete the scripted inputs that use them",
            ),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: super::iocmds::signal_delete,
    },
    Spec {
        name: "io.at",
        summary: "A scripted input at a time of the run: at t seconds set an input to a value",
        params: &[
            req("t", Kind::Number, "seconds from the run's start"),
            req("signal", Kind::Signals, "the input to set (one)"),
            req("value", Kind::Number, "its value"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: super::iocmds::at,
    },
    Spec {
        name: "io.react",
        summary: "A scripted input that reacts: when a signal becomes a value, some seconds later set an input",
        params: &[
            req("when", Kind::Signals, "the signal watched (one)"),
            req("becomes", Kind::Number, "the value it changes to"),
            opt("after", Kind::Number, "seconds after the change (0)"),
            req("signal", Kind::Signals, "the input to set (one)"),
            req("value", Kind::Number, "its value"),
            opt("nth", Kind::Integer, "only the n-th time (1 is the first)"),
            opt("from", Kind::Integer, "from the n-th time on"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: super::iocmds::react,
    },
    Spec {
        name: "io.rules",
        summary: "The scripted inputs, with their numbers",
        params: &[],
        edits: false,
        kind: CmdKind::Read,
        run: super::iocmds::rules,
    },
    Spec {
        name: "io.rule.delete",
        summary: "Delete scripted inputs by number (several at once)",
        params: &[req(
            "ids",
            Kind::Text,
            "numbers, comma-separated (io.rules)",
        )],
        edits: true,
        kind: CmdKind::Edit,
        run: super::iocmds::rule_delete,
    },
    Spec {
        name: "io.answer",
        summary: "The automatic answer: a wait on a signal no scripted input sets is answered after s seconds, or off",
        params: &[
            opt("s", Kind::Number, "seconds, 0 or more"),
            opt("off", Kind::Bool, "no automatic answer"),
        ],
        edits: true,
        kind: CmdKind::Edit,
        run: super::iocmds::answer,
    },
    Spec {
        name: "io.trace",
        summary: "The last run's signal changes, trap routines and the interrupts that waited or \
                  were ignored, in time order",
        params: &[],
        edits: false,
        kind: CmdKind::Read,
        run: super::iocmds::trace,
    },
    Spec {
        name: "io.value",
        summary: "A signal's value at a time of the last run",
        params: &[
            req("signal", Kind::Signals, "the signal (one)"),
            opt("t", Kind::Number, "seconds from the run's start (its end)"),
        ],
        edits: false,
        kind: CmdKind::Read,
        run: super::iocmds::value,
    },
    Spec {
        name: "io.force",
        summary: "Set a signal by hand on the controller's loaded program, now (a line of its \
                  execution log; the station's start values are not changed)",
        params: &[
            req("signal", Kind::Signals, "the signal (one)"),
            req("value", Kind::Number, "its value"),
        ],
        edits: false,
        kind: CmdKind::Controller,
        run: super::controlcmds::force,
    },
    // ---- Controller (M4): `super::controlcmds`. The execution services
    // of the virtual controller, for a station's program and an opened
    // backup's task alike. The names are shared with a real controller's
    // commands (`controller.log` and the connection commands are not
    // these). None is an undo step; none is tried on a copy.
    Spec {
        name: "controller.load",
        summary: "Build the open program (the station's, or the opened backup's task) and load it into the controller",
        params: &[opt(
            "entry",
            Kind::Text,
            "the routine the program pointer starts on (main)",
        )],
        edits: false,
        kind: CmdKind::Controller,
        run: super::controlcmds::load,
    },
    Spec {
        name: "controller.restart",
        summary: "Load the program again from the start: data and signals at their start values, program pointer on its entry, motors on",
        params: &[],
        edits: false,
        kind: CmdKind::Controller,
        run: super::controlcmds::restart,
    },
    Spec {
        name: "controller.start",
        summary: "Start the loaded program from the program pointer, or run one step of it",
        params: &[
            opt(
                "step",
                Kind::Choice(&super::controlcmds::STEPS),
                "one step: into a called routine, over it, out of this one, or to the next move",
            ),
            opt(
                "cycle",
                Kind::Choice(&super::controlcmds::CYCLES),
                "run main once (once), or again each time it ends (forever)",
            ),
        ],
        edits: false,
        kind: CmdKind::Controller,
        run: super::controlcmds::start,
    },
    Spec {
        name: "controller.stop",
        summary: "Stop the running program so that it can go on later",
        params: &[opt(
            "mode",
            Kind::Choice(&super::controlcmds::STOPS),
            "at once (stop, qstop), when its instruction is done (instr), at the end of main (cycle)",
        )],
        edits: false,
        kind: CmdKind::Controller,
        run: super::controlcmds::stop,
    },
    Spec {
        name: "controller.pp",
        summary: "Move the program pointer: to main, to a routine, or to a line of a routine",
        params: &[
            opt(
                "to",
                Kind::Text,
                "the routine (main; with line=, the routine that holds that line)",
            ),
            opt("module", Kind::Text, "the module that holds it"),
            opt(
                "line",
                Kind::Integer,
                "a line of the module's text inside the routine: the program pointer goes to its statement",
            ),
            opt("column", Kind::Integer, "the column on that line (1)"),
        ],
        edits: false,
        kind: CmdKind::Controller,
        run: super::controlcmds::pp,
    },
    Spec {
        name: "controller.speed",
        summary: "The speed override: the moves run at this share of their programmed speed",
        params: &[req("pct", Kind::Integer, "percent, 1 to 100")],
        edits: false,
        kind: CmdKind::Controller,
        run: super::controlcmds::speed,
    },
    Spec {
        name: "controller.motors",
        summary: "Switch the controller's motors on or off (off stops a running program)",
        params: &[req("on", Kind::Bool, "on or off")],
        edits: false,
        kind: CmdKind::Controller,
        run: super::controlcmds::motors,
    },
    Spec {
        name: "controller.opmode",
        summary: "The virtual controller's operating mode: automatic, manual (reduced speed) or manual full speed",
        params: &[req(
            "mode",
            Kind::Choice(&super::controlcmds::OPMODES),
            "auto, manual (the speed override is 25 % at the most) or manual-full",
        )],
        edits: false,
        kind: CmdKind::Controller,
        run: super::controlcmds::opmode,
    },
    Spec {
        name: "controller.pace",
        summary: "How fast the virtual controller's time runs against the clock (window only)",
        params: &[req(
            "rate",
            Kind::Text,
            "realtime, max, or robot seconds per second above 0 and up to 1000",
        )],
        edits: false,
        kind: CmdKind::Controller,
        run: super::controlcmds::pace,
    },
    Spec {
        name: "controller.state",
        summary: "Where the controller is: running or stopped and why, program pointer, motion pointer, speed override, motors, mode, virtual time",
        params: &[],
        edits: false,
        kind: CmdKind::Read,
        run: super::controlcmds::state,
    },
    Spec {
        name: "controller.watch",
        summary: "The values of watched program data as RAPID literals; add= and remove= change the watch list",
        params: &[
            opt("add", Kind::Text, "data names to watch, comma-separated"),
            opt(
                "remove",
                Kind::Text,
                "names to stop watching, comma-separated",
            ),
        ],
        edits: false,
        // It changes only which values the controller's view shows, never
        // the program or the station.
        kind: CmdKind::Read,
        run: super::controlcmds::watch,
    },
    Spec {
        name: "controller.execlog",
        summary: "The execution log of the loaded program: every executed statement and event with its virtual time, or its SHA-256",
        params: &[
            opt("from", Kind::Integer, "the first line to list, from 1 (1)"),
            opt("count", Kind::Integer, "how many lines (all)"),
            opt(
                "hash",
                Kind::Bool,
                "the SHA-256 of the whole log instead of its lines",
            ),
        ],
        edits: false,
        kind: CmdKind::Read,
        run: super::controlcmds::execlog,
    },
    Spec {
        name: "controller.execlog.export",
        summary: "Write the execution log to a text file",
        params: &[req("path", Kind::File, "the file to write")],
        edits: false,
        kind: CmdKind::File,
        run: super::controlcmds::execlog_export,
    },
    Spec {
        name: "controller.wait",
        summary: "Scripts only: let the started program run until it stops, or until a virtual time, where it is stopped",
        params: &[
            opt(
                "until",
                Kind::Text,
                "stopped, or a virtual time in seconds with up to 6 decimals, where the program is stopped and controller.start goes on; a program that runs in cycles needs a time, or a stop at the end of its cycle asked for first (stopped)",
            ),
            opt(
                "timeout",
                Kind::Number,
                "wall seconds to give up after (3600)",
            ),
        ],
        edits: false,
        // Without a window the program runs inside this command, so it
        // acts on the controller as controller.start does.
        kind: CmdKind::Controller,
        run: super::controlcmds::wait,
    },
    // ---- Checks of a run (M4-d1b): `crate::expect`
    Spec {
        name: "sim.expect",
        summary: "Check the last run against an expectations file (expected.json): build, error, final pose, I/O trace, cycle time, log, cuts on hole edges, pierce targets",
        params: &[req(
            "path",
            Kind::File,
            "the expectations file (format openstation-expect)",
        )],
        edits: false,
        // It reads a file the caller names (an AI client asks first); it
        // never changes the station.
        kind: CmdKind::File,
        run: sim_expect,
    },
    // ---- The providers' models lists (M8-2a10): `super::modelcmds`
    Spec {
        name: "ai.models",
        summary: "A provider's models as it last reported them (context, output, effort levels, pictures) and the date read; refresh=true reads them again from its models endpoint",
        params: &[
            AI_PROVIDER,
            opt(
                "refresh",
                Kind::Bool,
                "read the list again from the provider (it reaches the provider: the assistant must be on)",
            ),
        ],
        edits: false,
        // It reaches the provider (refresh=true) and keeps the list beside
        // the settings, like `ai.provider.test`.
        kind: CmdKind::Setting,
        run: super::modelcmds::models,
    },
];

/// `sim.expect path=`: the last run against an expectations file; fails
/// with every finding, one per line, so a script stops there.
fn sim_expect(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let path = Path::new(a.need("path")?);
    crate::expect::run_command(ctx.app, path)
        .map(Outcome::say)
        .map_err(ApiError::new)
}

// ---------------------------------------------------------------------------

fn state<'a>(ctx: &'a mut Ctx<'_>) -> &'a mut AppState {
    &mut ctx.app.state
}

fn station_only(ctx: &Ctx<'_>, what: &str) -> Result<(), ApiError> {
    if ctx.app.state.cell.is_some() {
        Err(ApiError::new(format!(
            "{what} works on station paths; a backup's are changed in its RAPID"
        )))
    } else {
        Ok(())
    }
}

fn backup_only(ctx: &Ctx<'_>, what: &str) -> Result<(), ApiError> {
    if ctx.app.state.cell.is_none() {
        Err(ApiError::new(format!("{what} works on an opened backup")))
    } else {
        Ok(())
    }
}

fn turn(r: Option<DVec3>) -> DQuat {
    r.map_or(DQuat::IDENTITY, |r| crate::align::turn_xyz([r.x, r.y, r.z]))
}

fn cell_err(e: crate::imported::CellError) -> ApiError {
    ApiError::new(e.to_string())
}

pub(super) fn names(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

// ---- Help and queries -----------------------------------------------------

fn help(_: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    if let Some(n) = a.text("name")
        && super::find(n).is_none()
    {
        return Err(ApiError::new(format!("there is no command {n}")));
    }
    Ok(super::help(a.text("name")))
}

fn list(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = &ctx.app.state;
    let what = a.choice(
        "what",
        &[
            "targets",
            "paths",
            "moves",
            "parts",
            "workobjects",
            "modules",
        ],
    )?;
    let mut rows = Vec::new();
    match (what.as_deref(), &s.cell) {
        (Some("targets"), Some(cell)) => {
            for t in &cell.build.targets {
                let at = t
                    .world
                    .map_or_else(|| "?".to_owned(), |w| show(w.translation));
                rows.push(format!("{}  {at}", t.name));
            }
        }
        (Some("targets"), None) => {
            for t in s.station.targets() {
                let at = s
                    .station
                    .target_world_pose(t.id)
                    .map_or_else(|| "?".to_owned(), |w| show(w.translation));
                rows.push(format!("{}  {at}", t.name));
            }
        }
        (Some("paths"), Some(cell)) => {
            for r in &cell.build.routines {
                rows.push(format!("{}  {} moves", r.name, r.moves.len()));
            }
        }
        (Some("paths"), None) => {
            for (i, p) in s.program.paths.iter().enumerate() {
                rows.push(format!(
                    "{}  {} moves{}",
                    p.name,
                    p.rows.len(),
                    if s.program.in_main(i) {
                        ", called from main"
                    } else {
                        ""
                    }
                ));
            }
        }
        (Some("moves"), Some(cell)) => {
            let only = a.text("path").map(|p| refs::paths(s, p)).transpose()?;
            for (ri, r) in cell.build.routines.iter().enumerate() {
                if only.as_ref().is_some_and(|o| !o.contains(&ri)) {
                    continue;
                }
                for (k, mv) in r.moves.clone().enumerate() {
                    let Some(m) = cell.build.moves.get(mv) else {
                        continue;
                    };
                    rows.push(format!(
                        "{}:{}  {} {} {} {}",
                        r.name,
                        k + 1,
                        word(m.kind),
                        cell.move_target_text(mv),
                        m.speed,
                        m.zone
                    ));
                }
            }
        }
        (Some("moves"), None) => {
            let only = a.text("path").map(|p| refs::paths(s, p)).transpose()?;
            for (pi, p) in s.program.paths.iter().enumerate() {
                if only.as_ref().is_some_and(|o| !o.contains(&pi)) {
                    continue;
                }
                for (k, r) in p.rows.iter().enumerate() {
                    let t = s
                        .station
                        .targets()
                        .iter()
                        .find(|t| t.id == r.target)
                        .map_or("?", |t| t.name.as_str());
                    let kind = match r.kind {
                        MoveKind::Joint => "MoveJ",
                        MoveKind::Linear => "MoveL",
                        MoveKind::Circular { .. } => "MoveC",
                    };
                    rows.push(format!(
                        "{}:{}  {kind} {t} {} {}",
                        p.name,
                        k + 1,
                        r.speed,
                        r.zone
                    ));
                }
            }
        }
        (Some("parts"), _) => {
            for o in s.station.objects() {
                if matches!(
                    o.kind,
                    ObjectKind::Part | ObjectKind::Fixture | ObjectKind::Obstacle
                ) {
                    rows.push(o.name.clone());
                }
            }
        }
        (Some("workobjects"), Some(cell)) => {
            for f in &cell.build.frames {
                rows.push(format!("{}  {}", f.name, show(f.world.translation)));
            }
        }
        (Some("workobjects"), None) => {
            for (_, n) in s.work_objects() {
                rows.push(n);
            }
        }
        (Some("modules"), Some(cell)) => {
            for m in &cell.modules {
                rows.push(m.file_name.clone());
            }
        }
        (Some("modules"), None) => rows.push(s.program.module_name.clone()),
        _ => {}
    }
    Ok(Outcome {
        message: names(
            rows.len(),
            what.as_deref().unwrap_or("row").trim_end_matches('s'),
        ),
        rows,
        reloaded: false,
    })
}

fn word(k: MotionKind) -> &'static str {
    match k {
        MotionKind::Joint => "MoveJ",
        MotionKind::Linear => "MoveL",
        MotionKind::Circular => "MoveC",
        MotionKind::JointAbsolute => "MoveAbsJ",
    }
}

pub(super) fn show(v: DVec3) -> String {
    format!("[{}, {}, {}]", fixed(v.x, 2), fixed(v.y, 2), fixed(v.z, 2))
}

/// A number with `places` decimals, never `-0.00` (a value that rounds
/// to zero is zero).
fn fixed(v: f64, places: usize) -> String {
    let s = format!("{v:.places$}");
    if s.trim_start_matches('-')
        .chars()
        .all(|c| c == '0' || c == '.')
    {
        s.trim_start_matches('-').to_owned()
    } else {
        s
    }
}

fn get(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = &ctx.app.state;
    let name = a.need("name")?;
    let Frame::Of(f) = refs::frame(s, name)? else {
        return Err(ApiError::new(format!(
            "{name} is not a target, work object or part"
        )));
    };
    let p = s
        .frame_pose(f)
        .ok_or_else(|| ApiError::new(format!("{name} cannot be placed")))?;
    let (z, y, x) = p.rotation.to_euler(glam::EulerRot::ZYX);
    let rows = vec![
        format!("at {}", show(p.translation)),
        format!(
            "r [{}, {}, {}] deg (about X, Y, Z)",
            fixed(x.to_degrees(), 3),
            fixed(y.to_degrees(), 3),
            fixed(z.to_degrees(), 3)
        ),
        format!(
            "q [{}, {}, {}, {}] (w, x, y, z)",
            fixed(p.rotation.w, 6),
            fixed(p.rotation.x, 6),
            fixed(p.rotation.y, 6),
            fixed(p.rotation.z, 6)
        ),
    ];
    Ok(Outcome {
        message: format!("{name} at {}", show(p.translation)),
        rows,
        reloaded: false,
    })
}

// ---- Selection and history ------------------------------------------------

fn select(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = state(ctx);
    let mut next = if a.flag_or("add", false)? {
        s.selection.clone()
    } else {
        crate::selection::SelectionSet::default()
    };
    if let Some(l) = a.text("targets") {
        match refs::targets(s, l)? {
            Targets::Station(v) => next.targets.extend(v),
            Targets::Cell(v) => next.cell_targets.extend(v),
        }
    }
    if let Some(l) = a.text("objects") {
        next.objects.extend(refs::objects(s, l)?);
    }
    if let Some(l) = a.text("paths") {
        let p = refs::paths(s, l)?;
        if s.cell.is_some() {
            next.cell_routines.extend(p);
        } else {
            next.paths.extend(p);
        }
    }
    if let Some(l) = a.text("moves") {
        match refs::moves(s, l)? {
            Moves::Station(v) => next.path_moves.extend(v),
            Moves::Cell(v) => next.cell_moves.extend(v),
        }
    }
    next.sort();
    s.selected = next.objects.first().copied();
    let n = next.len();
    s.selection = next;
    Ok(Outcome::say(format!("{} selected", names(n, "item"))))
}

fn select_clear(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = state(ctx);
    s.selection.clear();
    s.selected = None;
    Ok(Outcome::say("nothing selected"))
}

fn undo(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    Ok(Outcome::say(state(ctx).undo()?))
}

fn redo(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    Ok(Outcome::say(state(ctx).redo()?))
}

// ---- Files ------------------------------------------------------------------

fn station_new(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let defaults = crate::modeling::NewStation::default();
    let robot = match a.text("robot") {
        Some(key) => station_model::robots::find(key)
            .ok_or_else(|| ApiError::new(crate::archive::unknown_robot_model(key)))?,
        None => defaults.robot,
    };
    let spec = crate::modeling::NewStation {
        name: a.text("name").unwrap_or("Station_1").to_owned(),
        table: a.flag_or("table", false)?,
        robot,
        robotware: a
            .text("robotware")
            .map_or(defaults.robotware.clone(), str::to_owned),
        ..defaults
    };
    let fresh = AppState::new_station(&spec)?;
    ctx.app.state = fresh;
    ctx.app.last_sim = None;
    ctx.app.collisions = None;
    ctx.app.rewind_playback_state();
    Ok(Outcome {
        message: format!(
            "new station {} with an {}",
            spec.name,
            crate::modeling::robot_name(robot)
        ),
        rows: Vec::new(),
        reloaded: true,
    })
}

/// `station.robotware`: the station's target RobotWare (ADR-009), one undo
/// step. The rows are what this build verifies for it, one line per area
/// (`Target::notes`), so the caller sees at once what is checked for the
/// version it chose.
fn station_robotware(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let changed = ctx
        .app
        .state
        .set_robotware(a.need("version")?)
        .map_err(ApiError::new)?;
    let version = ctx.app.state.program.robotware.clone();
    let rows = rapid_core::target::Target::parse(&version)
        .map(|t| t.notes())
        .unwrap_or_default();
    let message = if changed {
        format!("target RobotWare {version}: the program is checked for it from now on")
    } else {
        format!("target RobotWare is already {version}")
    };
    Ok(Outcome {
        message,
        rows,
        reloaded: false,
    })
}

fn open(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let path = Path::new(a.need("path")?);
    open_path(ctx, path)
}

/// Open a station or backup (`open`, `recent.open`); the file goes on top
/// of Open recent.
pub(super) fn open_path(ctx: &mut Ctx<'_>, path: &Path) -> Result<Outcome, ApiError> {
    ctx.app
        .load_station(path)
        .map_err(|e| ApiError::new(e.to_string()))?;
    let mut message = format!("opened {}", path.display());
    super::remember_recent(&mut ctx.app.recent, path, &mut message);
    Ok(Outcome {
        message,
        rows: Vec::new(),
        reloaded: true,
    })
}

fn save(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = state(ctx);
    let path = match a.text("path") {
        Some(p) => std::path::PathBuf::from(p),
        None => s
            .station_path
            .clone()
            .ok_or_else(|| ApiError::new("the station has not been saved yet: give path=…"))?,
    };
    crate::archive::save_file(s, &path).map_err(|e| ApiError::new(e.to_string()))?;
    // The assistant's memory of the station goes along to a new name
    // (M8-5a2).
    let before = crate::assistant::memory::station_of(s);
    s.station_path = Some(path.clone());
    s.mark_saved();
    let mut message = format!("saved {}", path.display());
    if let Some(settings) = ctx.settings.as_deref()
        && settings.ai.memory_place().follow(before.as_deref(), &path)
    {
        message.push_str("; the assistant's memory of the station goes with it");
    }
    super::remember_recent(&mut ctx.app.recent, &path, &mut message);
    Ok(Outcome::say(message))
}

fn export_backup(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    backup_only(ctx, "export.backup")?;
    let dest = Path::new(a.need("path")?);
    let cell = ctx
        .app
        .state
        .cell
        .as_ref()
        .ok_or_else(|| ApiError::new("no backup is open"))?;
    let out = cell.export(dest).map_err(cell_err)?;
    // The window shows the change report in its Export tab.
    ctx.app.last_backup_export = Some((cell.revision(), out));
    Ok(Outcome::say(format!("wrote {}", dest.display())))
}

fn export_program(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    station_only(ctx, "export.program")?;
    let dest = Path::new(a.need("path")?);
    state(ctx).write_program_tar(dest)?;
    Ok(Outcome::say(format!("wrote {}", dest.display())))
}

fn export_geometry(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = state(ctx);
    let ids = match a.text("objects") {
        Some(l) => refs::objects(s, l)?,
        None => Vec::new(),
    };
    let dest = Path::new(a.need("path")?);
    let out = s.export_geometry(&ids, dest)?;
    Ok(Outcome::say(format!(
        "wrote {} parts, {} triangles to {}",
        out.parts,
        out.triangles,
        dest.display()
    )))
}

/// `export.package`: File > Export transfer package, for a station and with
/// a backup open (`archive::export_package` says what goes in). One package
/// in one folder: `path=` given twice, or a value that reads as several
/// paths joined with commas (as a list handed to a tool arrives), is
/// refused. The rows are the transfer list's lines.
fn export_package(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    use crate::i18n::{Text, WorkText, fill, tr, tw};
    let path = a.need("path")?;
    let given = a
        .call()
        .args
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("path"))
        .count();
    if given > 1 || reads_as_path_list(path) {
        return Err(ApiError::new(fill(
            tw(WorkText::PackageListsSeveral),
            &[path],
        )));
    }
    let dest = Path::new(path);
    let out = crate::archive::export_package(&ctx.app.state, dest)
        .map_err(|e| ApiError::new(fill(tr(Text::StatusPackageFailed), &[&e.to_string()])))?;
    let message = fill(
        tr(Text::StatusPackageExported),
        &[
            &dest.display().to_string(),
            &out.files.to_string(),
            &out.task,
        ],
    );
    let mut rows = vec![format!("task: {}", out.task)];
    rows.extend(out.modules.iter().map(|m| format!("module: {m}")));
    Ok(Outcome {
        message,
        rows,
        reloaded: false,
    })
}

/// True when `value` reads as several paths joined with commas: a comma
/// followed by the start of an absolute path (`/`, `\` or a drive letter).
/// A comma inside one folder name passes.
pub(super) fn reads_as_path_list(value: &str) -> bool {
    value.split(',').skip(1).any(|part| {
        let p = part.trim_start().as_bytes();
        matches!(p.first(), Some(b'/' | b'\\'))
            || (p.len() >= 2 && p[0].is_ascii_alphabetic() && p[1] == b':')
    })
}

// ---- Moving things ----------------------------------------------------------

fn offset_frame(s: &AppState, frame: Option<&str>) -> Result<OffsetFrame, ApiError> {
    Ok(match frame.map(|f| refs::frame(s, f)).transpose()? {
        None | Some(Frame::World) => OffsetFrame::Fixed(Pose::IDENTITY),
        Some(Frame::Own) => OffsetFrame::Own,
        Some(Frame::WorkObject) => OffsetFrame::WorkObject,
        Some(Frame::Of(f)) => OffsetFrame::Fixed(
            s.frame_pose(f)
                .ok_or_else(|| ApiError::new("that frame cannot be placed"))?,
        ),
    })
}

fn moved(n: usize) -> Outcome {
    Outcome::say(format!("{} moved", names(n, "item")))
}

fn move_by(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = state(ctx);
    let items = refs::move_items(s, a.text("targets"), a.text("objects"), a.text("paths"))?;
    let frame = offset_frame(s, a.text("frame"))?;
    let d = a.vec3("d")?.unwrap_or(DVec3::ZERO);
    let turn = turn(a.vec3("r")?);
    let n = s.apply_move(&items, MoveChange::Offset { frame, d, turn }, "Move")?;
    Ok(moved(n))
}

fn place(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = state(ctx);
    let items = refs::move_items(s, a.text("targets"), a.text("objects"), None)?;
    let frame = match a.text("frame").map(|f| refs::frame(s, f)).transpose()? {
        None | Some(Frame::World) => Pose::IDENTITY,
        Some(Frame::Of(f)) => s
            .frame_pose(f)
            .ok_or_else(|| ApiError::new("that frame cannot be placed"))?,
        Some(_) => return Err(ApiError::new("place: frame= is world or a named frame")),
    };
    let at = a.vec3("at")?.unwrap_or(DVec3::ZERO);
    let pose = frame.compose(Pose {
        translation: at,
        rotation: turn(a.vec3("r")?),
    });
    let n = s.apply_move(&items[..1], MoveChange::Place(pose), "Place")?;
    Ok(moved(n))
}

fn align(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = state(ctx);
    let items = refs::move_items(s, a.text("targets"), a.text("objects"), a.text("paths"))?;
    let to = match refs::frame(s, a.need("to")?)? {
        Frame::World => Pose::IDENTITY,
        Frame::Of(f) => s
            .frame_pose(f)
            .ok_or_else(|| ApiError::new("that frame cannot be placed"))?,
        _ => {
            return Err(ApiError::new(
                "to= is world or a target, work object or part",
            ));
        }
    };
    let from = match a.text("from").map(|f| refs::frame(s, f)).transpose()? {
        Some(Frame::Of(f)) => s
            .frame_pose(f)
            .ok_or_else(|| ApiError::new("that frame cannot be placed"))?,
        Some(Frame::World) => Pose::IDENTITY,
        Some(_) => return Err(ApiError::new("from= is world or a named frame")),
        None => s
            .move_item_poses(items[0])
            .map(|(w, _)| w)
            .ok_or_else(|| ApiError::new("the first item cannot be placed"))?,
    };
    let o = AlignOptions {
        position: a.flag_or("position", true)?,
        orientation: a.flag_or("orientation", true)?,
        flip: a.flag_or("flip", false)?,
        turn_deg: a.num_or("turn", 0.0)?,
        offset_mm: a.num_or("offset", 0.0)?,
    };
    let d = crate::align::alignment(from, to, &o);
    let n = s.apply_move(&items, MoveChange::Motion(d), "Align")?;
    Ok(moved(n))
}

// ---- Targets ------------------------------------------------------------------

fn target_create(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let at = a.vec3("at")?.unwrap_or(DVec3::ZERO);
    // Tool down by default: the robtarget orientation [0, 1, 0, 0].
    let rot = match a.vec3("r")? {
        Some(r) => turn(Some(r)),
        None => DQuat::from_rotation_x(std::f64::consts::PI),
    };
    let local = Pose {
        translation: at,
        rotation: rot,
    };
    let name = a.text("name").unwrap_or("");
    let s = state(ctx);
    if s.cell.is_some() {
        return Err(ApiError::new(
            "with a backup open, add a target with path.add or teach it in a routine",
        ));
    }
    let frame = match a.text("wobj") {
        None => None,
        Some(w) => match refs::frame(s, w)? {
            Frame::Of(crate::align::FrameChoice::Object(id)) => Some(id),
            Frame::World => None,
            _ => return Err(ApiError::new(format!("{w} is not a work object"))),
        },
    };
    let (_, name) = s.create_target(name, local, frame)?;
    Ok(Outcome::say(format!("created target {name}")))
}

fn own_change(
    ctx: &mut Ctx<'_>,
    list: &str,
    d: DVec3,
    r: DQuat,
    what: &str,
) -> Result<Outcome, ApiError> {
    let s = state(ctx);
    let items = refs::targets(s, list)?.items();
    let n = s.apply_move(
        &items,
        MoveChange::Offset {
            frame: OffsetFrame::Own,
            d,
            turn: r,
        },
        what,
    )?;
    Ok(Outcome::say(format!("{what}: {}", names(n, "target"))))
}

fn target_flip(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let r = DQuat::from_rotation_x(std::f64::consts::PI);
    own_change(ctx, a.need("targets")?, DVec3::ZERO, r, "Flip Z")
}

fn target_spin(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let deg = a.num_or("deg", 0.0)?;
    let r = DQuat::from_rotation_z(deg.to_radians());
    own_change(ctx, a.need("targets")?, DVec3::ZERO, r, "Spin Z")
}

fn target_standoff(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let mm = a.num_or("mm", 0.0)?;
    own_change(
        ctx,
        a.need("targets")?,
        DVec3::Z * mm,
        DQuat::IDENTITY,
        "Along tool Z",
    )
}

fn target_delete(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let with_moves = a.flag_or("moves", false)?;
    let s = state(ctx);
    let (t, m) = match refs::targets(s, a.need("targets")?)? {
        Targets::Station(v) => s.delete_targets(&v, with_moves)?,
        Targets::Cell(v) => s.edit_backup(|c| c.delete_targets(&v, with_moves))?,
    };
    let mut msg = format!("deleted {}", names(t, "target"));
    if m > 0 {
        msg.push_str(&format!(" and {}", names(m, "move")));
    }
    Ok(Outcome::say(msg))
}
fn target_conf(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    backup_only(ctx, "target.conf")?;
    let parts: Vec<Option<i64>> = a
        .need("conf")?
        .trim_matches(|c| c == '[' || c == ']')
        .split(',')
        .map(crate::calc::eval_int)
        .collect();
    let [Some(c1), Some(c4), Some(c6), Some(cx)] = parts.as_slice() else {
        return Err(ApiError::new("conf= is four whole numbers cf1,cf4,cf6,cfx"));
    };
    let small = |v: i64| i32::try_from(v).map_err(|_| ApiError::new("conf value out of range"));
    let conf = kine::ik::ConfData {
        cf1: small(*c1)?,
        cf4: small(*c4)?,
        cf6: small(*c6)?,
        cfx: small(*cx)?,
    };
    let s = state(ctx);
    let Targets::Cell(v) = refs::targets(s, a.need("targets")?)? else {
        return Err(ApiError::new("target.conf works on an opened backup"));
    };
    let list: Vec<(usize, kine::ik::ConfData)> = v.into_iter().map(|t| (t, conf)).collect();
    let n = s.edit_backup(|c| c.set_target_confs(&list))?;
    Ok(Outcome::say(format!(
        "{} given [{c1}, {c4}, {c6}, {cx}]",
        names(n, "target")
    )))
}

fn robot_to(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = state(ctx);
    let Targets::Station(v) = refs::targets(s, a.need("target")?)? else {
        return Err(ApiError::new("robot.to works on station targets"));
    };
    let [t] = v.as_slice() else {
        return Err(ApiError::new(format!(
            "name one target (that names {})",
            v.len()
        )));
    };
    let t = *t;
    s.move_robot_to_target(t)
        .map_err(|e| ApiError::new(e.to_string()))?;
    Ok(Outcome::say("the robot is at the target"))
}

// ---- Paths ----------------------------------------------------------------------

fn path_new(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = state(ctx);
    let name = a.text("name").unwrap_or("");
    if let Some(cell) = &s.cell {
        let module = match a.text("module") {
            Some(m) => cell
                .modules
                .iter()
                .position(|x| {
                    x.file_name.eq_ignore_ascii_case(m)
                        || x.file_name
                            .rsplit_once('.')
                            .is_some_and(|(stem, _)| stem.eq_ignore_ascii_case(m))
                })
                .ok_or_else(|| ApiError::new(format!("the backup has no module {m}")))?,
            None => cell.routine_module(0).unwrap_or(0),
        };
        let made = s.edit_backup(|c| c.add_path(module, name))?;
        return Ok(Outcome::say(format!("new routine {made}")));
    }
    let i = if name.is_empty() {
        s.add_path()
    } else {
        s.add_named_path(name)?
    };
    let made = s
        .program
        .paths
        .get(i)
        .map(|p| p.name.clone())
        .unwrap_or_default();
    Ok(Outcome::say(format!("new path {made}")))
}

fn motion_kind(a: &Args<'_>) -> Result<Option<bool>, ApiError> {
    Ok(a.choice("kind", &["j", "l"])?.map(|k| k == "j"))
}

/// Where new steps go in a path: a station step position (`None`: the
/// end), or a backup's insertion place.
pub(super) enum Place {
    Station(Option<usize>),
    Cell(crate::imported::InsertAt),
}

/// `step=`, `before=` or `after=` for path `p` (default: its end).
pub(super) fn insert_place(s: &AppState, p: usize, a: &Args<'_>) -> Result<Place, ApiError> {
    let given = ["step", "before", "after"]
        .iter()
        .filter(|k| a.text(k).is_some())
        .count();
    if given > 1 {
        return Err(ApiError::new("give one of step=, before= or after="));
    }
    let around = match (a.text("before"), a.text("after")) {
        (Some(m), _) => Some((m, true)),
        (_, Some(m)) => Some((m, false)),
        _ => None,
    };
    if let Some(cell) = &s.cell {
        if a.text("step").is_some() {
            return Err(ApiError::new(
                "step= is for station paths; name a move with before= or after=",
            ));
        }
        let Some((m, before)) = around else {
            return Ok(Place::Cell(crate::imported::InsertAt::End(p)));
        };
        let Moves::Cell(v) = refs::moves(s, m)? else {
            return Err(ApiError::new("name one of the backup's moves"));
        };
        let [mv] = v.as_slice() else {
            return Err(ApiError::new(format!("{m}: name one move")));
        };
        if cell.build.moves.get(*mv).map(|x| x.routine) != Some(p) {
            return Err(ApiError::new(format!("{m} is not a move of that path")));
        }
        return Ok(Place::Cell(if before {
            crate::imported::InsertAt::Before(*mv)
        } else {
            crate::imported::InsertAt::After(*mv)
        }));
    }
    let order = s
        .program
        .paths
        .get(p)
        .map(crate::program::ProgramPath::order)
        .unwrap_or_default();
    if a.text("step").is_some() {
        let k = a.count_or("step", 1)?;
        if k == 0 || k > order.len() + 1 {
            return Err(ApiError::new(format!(
                "step= is 1 to {} for that path",
                order.len() + 1
            )));
        }
        return Ok(Place::Station(Some(k - 1)));
    }
    let Some((m, before)) = around else {
        return Ok(Place::Station(None));
    };
    let Moves::Station(v) = refs::moves(s, m)? else {
        return Err(ApiError::new("name one of the station's moves"));
    };
    let [(mp, row)] = v.as_slice() else {
        return Err(ApiError::new(format!("{m}: name one move")));
    };
    if *mp != p {
        return Err(ApiError::new(format!("{m} is not a move of that path")));
    }
    let at = order
        .iter()
        .position(|r| *r == crate::program::StepRef::Move(*row))
        .ok_or_else(|| ApiError::new(format!("{m} is not a move of that path")))?;
    Ok(Place::Station(Some(if before { at } else { at + 1 })))
}

fn path_add(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let joint = motion_kind(a)?.unwrap_or(false);
    let s = state(ctx);
    let p = refs::path(s, a.need("path")?)?;
    let place = insert_place(s, p, a)?;
    match (refs::targets(s, a.need("target")?)?, place) {
        (Targets::Station(v), Place::Station(pos)) => {
            if v.is_empty() {
                return Err(ApiError::new("no target"));
            }
            let kind = if joint {
                MoveKind::Joint
            } else {
                MoveKind::Linear
            };
            let (speed, zone) = crate::paths::default_motion(kind);
            let steps: Vec<crate::program::PathStep> = v
                .iter()
                .map(|t| {
                    crate::program::PathStep::Move(crate::program::ProgramRow::new(
                        *t,
                        kind,
                        a.text("speed").unwrap_or(speed),
                        a.text("zone").unwrap_or(zone),
                    ))
                })
                .collect();
            let name = s
                .program
                .paths
                .get(p)
                .map(|x| x.name.clone())
                .unwrap_or_default();
            let label = crate::paths::fill(
                crate::i18n::tw(crate::i18n::WorkText::JournalAddMove),
                &[&name],
            );
            let n = s.insert_steps(p, pos, steps, &label)?;
            Ok(Outcome::say(format!("added {}", names(n, "move"))))
        }
        (Targets::Cell(v), Place::Cell(at)) => {
            let near = match at {
                crate::imported::InsertAt::Before(m) | crate::imported::InsertAt::After(m) => {
                    Some(m)
                }
                crate::imported::InsertAt::End(_) => None,
            };
            let mut style = s.backup_move_style(p, near).ok_or_else(|| {
                ApiError::new("the routine has no move to take tool and work object from")
            })?;
            style.kind = if joint {
                MotionKind::Joint
            } else {
                MotionKind::Linear
            };
            if let Some(v) = a.text("speed") {
                v.clone_into(&mut style.speed);
            }
            if let Some(z) = a.text("zone") {
                z.clone_into(&mut style.zone);
            }
            let frame = style.frame_ref();
            s.edit_backup(|c| {
                c.insert_target_moves(
                    at,
                    &v,
                    style.kind,
                    &style.speed,
                    &style.zone,
                    &style.tool,
                    &frame,
                )
            })?;
            Ok(Outcome::say(format!("added {}", names(v.len(), "move"))))
        }
        _ => Err(ApiError::new(
            "the targets and the path are not of one station or backup",
        )),
    }
}
/// `skip=2:1,3:2`: instances left out of a pattern, 1-based `a:b` (the
/// original is 1:1 and always stays).
fn skip_list(text: Option<&str>) -> Result<Vec<(usize, usize)>, ApiError> {
    let mut out = Vec::new();
    for e in text
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        let bad = || ApiError::new(format!("{e}: skip= takes a:b pairs from 1 (2:1,3:2)"));
        let (x, y) = e.split_once(':').ok_or_else(bad)?;
        let one = |s: &str| {
            crate::calc::eval_int(s.trim())
                .and_then(|k| usize::try_from(k).ok())
                .filter(|k| *k >= 1)
                .ok_or_else(bad)
        };
        let (x, y) = (one(x)? - 1, one(y)? - 1);
        if (x, y) != (0, 0) && !out.contains(&(x, y)) {
            out.push((x, y));
        }
    }
    Ok(out)
}

fn path_repeat(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let d = crate::workflow::Pattern::default();
    let p = crate::workflow::Pattern {
        count_a: a.count_or("count_a", d.count_a)?,
        step_a: a.vec3("step_a")?.unwrap_or(d.step_a),
        count_b: a.count_or("count_b", d.count_b)?,
        step_b: a.vec3("step_b")?.unwrap_or(d.step_b),
        turn_deg: a.num_or("turn", d.turn_deg)?,
        in_work_object: a.flag_or("in_wobj", d.in_work_object)?,
        separate: a.flag_or("separate", d.separate)?,
        skip: skip_list(a.text("skip"))?,
    };
    let s = state(ctx);
    let i = refs::path(s, a.need("path")?)?;
    let made = s.repeat_path(i, &p)?;
    Ok(Outcome {
        message: format!(
            "{} copies: {} new targets, {} new moves",
            p.count_a * p.count_b - 1,
            made.targets,
            made.moves
        ),
        rows: made.paths,
        reloaded: false,
    })
}

fn path_duplicate(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let new_targets = a.choice("targets", &["new", "same"])?.as_deref() == Some("new");
    let s = state(ctx);
    let i = refs::path(s, a.need("path")?)?;
    let name = s.duplicate_path(i, new_targets)?;
    Ok(Outcome {
        message: format!(
            "duplicated as {name} ({})",
            if new_targets {
                "with new targets"
            } else {
                "to the same targets"
            }
        ),
        rows: vec![name],
        reloaded: false,
    })
}

fn path_reverse(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = state(ctx);
    let list = refs::paths(s, a.need("paths")?)?;
    if s.cell.is_some() {
        s.edit_backup(|c| c.reverse_routines(&list))?;
    } else {
        // Every path named, one undo step.
        s.reverse_paths(&list);
    }
    Ok(Outcome::say(format!(
        "reversed {}",
        names(list.len(), "path")
    )))
}

fn path_delete(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let calls = a.flag_or("calls", false)?;
    let with_targets = a.flag_or("targets", false)?;
    let s = state(ctx);
    let list = refs::paths(s, a.need("paths")?)?;
    let (n, c, t) = if s.cell.is_some() {
        let made = s.edit_backup(|cell| cell.delete_routines(&list, calls, with_targets))?;
        (made.routines.len(), made.calls, made.targets)
    } else {
        let made = s.delete_paths(&list, calls, with_targets)?;
        (made.paths.len(), made.calls, made.targets)
    };
    let mut msg = format!("deleted {}", names(n, "path"));
    if c > 0 {
        msg.push_str(&format!(", {}", names(c, "call")));
    }
    if t > 0 {
        msg.push_str(&format!(", {}", names(t, "target")));
    }
    Ok(Outcome::say(msg))
}

fn steps_move(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    station_only(ctx, "steps.move")?;
    let copy = a.flag_or("copy", false)?;
    let s = state(ctx);
    let from = refs::path(s, a.need("path")?)?;
    let to = refs::path(s, a.need("to")?)?;
    let n = s.program.paths.get(from).map_or(0, |p| p.order().len());
    let mut positions = Vec::new();
    for e in a
        .need("steps")?
        .split(',')
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        for k in refs::positions(e, n)? {
            if !positions.contains(&k) {
                positions.push(k);
            }
        }
    }
    let Place::Station(pos) = insert_place(s, to, a)? else {
        return Err(ApiError::new("steps.move works on station paths"));
    };
    let moved = s.move_steps(from, &positions, to, pos, copy)?;
    Ok(Outcome::say(format!(
        "{} {}",
        if copy { "copied" } else { "moved" },
        names(moved, "step")
    )))
}

fn moves_move(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let copy = a.flag_or("copy", false)?;
    let s = state(ctx);
    let to = refs::path(s, a.need("to")?)?;
    let place = insert_place(s, to, a)?;
    match (refs::moves(s, a.need("moves")?)?, place) {
        (Moves::Station(v), Place::Station(pos)) => {
            let Some(&(from, _)) = v.first() else {
                return Err(ApiError::new("no move named"));
            };
            if v.iter().any(|(p, _)| *p != from) {
                return Err(ApiError::new(
                    "move the moves of one path at a time (several paths: one command each)",
                ));
            }
            let order = s
                .program
                .paths
                .get(from)
                .map(crate::program::ProgramPath::order)
                .unwrap_or_default();
            let positions: Vec<usize> = v
                .iter()
                .filter_map(|(_, k)| {
                    order
                        .iter()
                        .position(|r| *r == crate::program::StepRef::Move(*k))
                })
                .collect();
            let moved = s.move_steps(from, &positions, to, pos, copy)?;
            Ok(Outcome::say(format!(
                "{} {}",
                if copy { "copied" } else { "moved" },
                names(moved, "move")
            )))
        }
        (Moves::Cell(v), Place::Cell(at)) => {
            if v.is_empty() {
                return Err(ApiError::new("no move named"));
            }
            let n = if copy {
                let text = s
                    .cell
                    .as_ref()
                    .ok_or_else(|| ApiError::new("no backup is open"))?
                    .moves_text(&v)
                    .map_err(cell_err)?;
                s.edit_backup(|c| c.insert_lines(at, &text))?
            } else {
                s.edit_backup(|c| c.move_moves(&v, at))?
            };
            Ok(Outcome::say(format!(
                "{} {}",
                if copy { "copied" } else { "moved" },
                names(n, "move")
            )))
        }
        _ => Err(ApiError::new(
            "the moves and the path are not of one station or backup",
        )),
    }
}

// ---- Plates -------------------------------------------------------------------

fn plate_program(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    use crate::process::{AlignX, ProcessTemplate, TargetAlign};
    let parts = refs::objects(&ctx.app.state, a.need("part")?)?;
    let [part] = parts.as_slice() else {
        return Err(ApiError::new("name one part"));
    };
    let part = *part;
    let template: ProcessTemplate = {
        let mut all = ctx.app.templates.clone();
        all.push(ProcessTemplate::plasma_example());
        all.push(ProcessTemplate::trace_example());
        match a.text("template") {
            Some(n) => all
                .into_iter()
                .find(|t| t.name.eq_ignore_ascii_case(n))
                .ok_or_else(|| ApiError::new(format!("there is no process template {n}")))?,
            None => all
                .into_iter()
                .next()
                .ok_or_else(|| ApiError::new("there is no process template"))?,
        }
    };
    let normal = a.vec3("normal")?.unwrap_or(DVec3::Z);
    let n = normal
        .try_normalize()
        .ok_or_else(|| ApiError::new("normal= is not a direction"))?;
    let s = state(ctx);
    // The face: through the point given, else the part's farthest along
    // the normal.
    let point = match a.vec3("point")? {
        Some(p) => p,
        None => {
            let world = s
                .station
                .world_pose(part)
                .ok_or_else(|| ApiError::new("the part cannot be placed"))?;
            let mesh = s
                .station
                .object(part)
                .and_then(|o| o.mesh)
                .and_then(|m| s.station.mesh(m))
                .ok_or_else(|| ApiError::new("the part has no geometry"))?;
            mesh.positions()
                .iter()
                .map(|p| world.transform_point(p.as_dvec3()))
                .max_by(|x, y| x.dot(n).total_cmp(&y.dot(n)))
                .ok_or_else(|| ApiError::new("the part has no geometry"))?
        }
    };
    let asked = ["x", "lead", "side", "spin"]
        .iter()
        .any(|k| a.text(k).is_some());
    let align = if asked {
        Some(TargetAlign {
            x: match a
                .choice(
                    "x",
                    &["template", "path", "+x", "-x", "+y", "-y", "robot", "away"],
                )?
                .as_deref()
            {
                Some("path") => AlignX::AlongPath,
                Some("+x") => AlignX::Direction(DVec3::X),
                Some("-x") => AlignX::Direction(-DVec3::X),
                Some("+y") => AlignX::Direction(DVec3::Y),
                Some("-y") => AlignX::Direction(-DVec3::Y),
                Some("robot") => AlignX::TowardRobot,
                Some("away") => AlignX::AwayFromRobot,
                _ => AlignX::Template,
            },
            lead_deg: a.num_or("lead", 0.0)?,
            side_deg: a.num_or("side", 0.0)?,
            spin_deg: a.num_or("spin", 0.0)?,
        })
    } else {
        None
    };
    let f = s.plate_features(part, point, n)?;
    let made = s.program_plate_aligned(
        &f,
        &template,
        a.text("name").unwrap_or(""),
        None,
        align.as_ref(),
    )?;
    let mut msg = format!(
        "programmed {}: {} hole(s), {:.1} mm, {} at {}, {} move(s)",
        made.created.name,
        made.holes,
        made.thickness_mm,
        template.name,
        made.process_speed,
        made.created.moves
    );
    if made.pinned > 0 {
        msg.push_str(&format!(", {} configuration(s) pinned", made.pinned));
    }
    if made.created.unreachable > 0 {
        msg.push_str(&format!(
            ", {} move(s) out of reach",
            made.created.unreachable
        ));
    }
    Ok(Outcome {
        message: msg,
        rows: vec![made.created.name],
        reloaded: false,
    })
}
// ---- Clipboard ----------------------------------------------------------------

fn copy(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    use crate::clipboard::{CellClip, Clip};
    let s = &ctx.app.state;
    let clip: Clip = if let Some(cell) = &s.cell {
        if let Some(l) = a.text("targets") {
            let Targets::Cell(v) = refs::targets(s, l)? else {
                return Err(ApiError::new("name the backup's targets"));
            };
            crate::clipboard::cell_targets_clip(cell, &v)?
        } else if let Some(l) = a.text("paths") {
            let list = refs::paths(s, l)?;
            let mut all = Vec::with_capacity(list.len());
            for r in list {
                all.push(cell.routine_text(r).map_err(cell_err)?);
            }
            match all.len() {
                0 => return Err(ApiError::new("no path named")),
                1 => {
                    let (name, text) = all.remove(0);
                    Clip::cell(
                        CellClip::Routine {
                            name,
                            text: text.clone(),
                        },
                        text,
                    )
                }
                _ => {
                    let text = all
                        .iter()
                        .map(|(_, t)| t.as_str())
                        .collect::<Vec<_>>()
                        .join(
                            "
",
                        );
                    Clip::cell(CellClip::Routines(all), text)
                }
            }
        } else if let Some(l) = a.text("moves") {
            let Moves::Cell(v) = refs::moves(s, l)? else {
                return Err(ApiError::new("name the backup's moves"));
            };
            let text = cell.moves_text(&v).map_err(cell_err)?;
            Clip::cell(CellClip::Lines(text.clone()), text)
        } else {
            return Err(ApiError::new(
                "name what to copy: targets=, paths= or moves=",
            ));
        }
    } else if let Some(l) = a.text("targets") {
        let Targets::Station(v) = refs::targets(s, l)? else {
            return Err(ApiError::new("name the station's targets"));
        };
        s.copy_targets(&v)?
    } else if let Some(l) = a.text("paths") {
        s.copy_paths(&refs::paths(s, l)?)?
    } else if let Some(l) = a.text("objects") {
        s.copy_objects(&refs::objects(s, l)?)?
    } else if let Some(l) = a.text("moves") {
        let Moves::Station(v) = refs::moves(s, l)? else {
            return Err(ApiError::new("name the station's moves"));
        };
        let Some(&(p, _)) = v.first() else {
            return Err(ApiError::new("no move named"));
        };
        if v.iter().any(|(q, _)| *q != p) {
            return Err(ApiError::new("copy moves of one path at a time"));
        }
        let order = s
            .program
            .paths
            .get(p)
            .map(crate::program::ProgramPath::order)
            .unwrap_or_default();
        let positions: Vec<usize> = v
            .iter()
            .filter_map(|(_, k)| {
                order
                    .iter()
                    .position(|r| *r == crate::program::StepRef::Move(*k))
            })
            .collect();
        s.copy_steps(p, &positions)?
    } else {
        return Err(ApiError::new(
            "name what to copy: targets=, paths=, moves= or objects=",
        ));
    };
    let what = clip.describe();
    ctx.app.clip = Some(clip);
    Ok(Outcome::say(format!("copied {what}")))
}

/// A frame's world pose by name (`world`, a work object, part or target).
fn frame_world(s: &AppState, name: &str) -> Result<Pose, ApiError> {
    match refs::frame(s, name)? {
        Frame::World => Ok(Pose::IDENTITY),
        Frame::Of(f) => s
            .frame_pose(f)
            .ok_or_else(|| ApiError::new(format!("{name} cannot be placed"))),
        Frame::Own | Frame::WorkObject => Err(ApiError::new(format!(
            "{name}: name a frame (world, a work object, part or target)"
        ))),
    }
}

/// Where a paste goes: the world motion of `from=`/`to=` then `d=`/`r=`
/// in `frame=`, and the work object new targets go into.
fn paste_motion(
    s: &AppState,
    a: &Args<'_>,
) -> Result<(Pose, Option<Option<station_model::scene::ObjectId>>), ApiError> {
    let mut motion = Pose::IDENTITY;
    let mut into = None;
    if let Some(to) = a.text("to") {
        let from = frame_world(s, a.text("from").unwrap_or("world"))?;
        let onto = frame_world(s, to)?;
        motion = onto.compose(from.inverse());
        if let Frame::Of(crate::align::FrameChoice::Object(id)) = refs::frame(s, to)?
            && s.station
                .object(id)
                .is_some_and(|o| o.kind == ObjectKind::WorkObject)
        {
            into = Some(Some(id));
        }
    }
    let d = a.vec3("d")?;
    let r = a.vec3("r")?;
    if d.is_some() || r.is_some() {
        let f = frame_world(s, a.text("frame").unwrap_or("world"))?;
        let off = Pose {
            translation: d.unwrap_or(DVec3::ZERO),
            rotation: turn(r),
        };
        motion = f.compose(off).compose(f.inverse()).compose(motion);
    }
    Ok((motion, into))
}

/// A backup's module by name or file name.
fn cell_module(cell: &crate::imported::ImportedCell, m: &str) -> Result<usize, ApiError> {
    cell.modules
        .iter()
        .position(|x| {
            x.file_name.eq_ignore_ascii_case(m)
                || x.file_name
                    .rsplit_once('.')
                    .is_some_and(|(stem, _)| stem.eq_ignore_ascii_case(m))
        })
        .ok_or_else(|| ApiError::new(format!("the backup has no module {m}")))
}

fn paste(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    use crate::clipboard::{CellClip, ClipBody, PasteAt, PasteOptions};
    let clip = ctx
        .app
        .clip
        .clone()
        .ok_or_else(|| ApiError::new("nothing is copied (copy first)"))?;
    let new_targets = a.choice("targets", &["new", "same"])?.as_deref() != Some("same");
    let s = state(ctx);
    let (motion, into) = paste_motion(s, a)?;
    let path = a.text("path").map(|p| refs::path(s, p)).transpose()?;
    if let Some(cell) = &s.cell {
        // Station things go into a backup as their RAPID.
        let body = match &clip.body {
            ClipBody::Cell(c) => c.clone(),
            _ => CellClip::Lines(clip.text.clone()),
        };
        let module = match a.text("module") {
            Some(m) => cell_module(cell, m)?,
            None => path
                .and_then(|r| cell.routine_module(r))
                .or_else(|| cell.routine_module(0))
                .unwrap_or(0),
        };
        let message = match body {
            CellClip::Lines(text) => {
                let r =
                    path.ok_or_else(|| ApiError::new("name the path the lines go into: path="))?;
                let n =
                    s.edit_backup(|c| c.insert_lines(crate::imported::InsertAt::End(r), &text))?;
                format!("pasted {}", names(n, "line"))
            }
            CellClip::Routine { name, text } => {
                let made = s.edit_backup(|c| {
                    c.paste_routine_placed(module, path, &name, &text, new_targets, motion)
                })?;
                format!("pasted routine {made}")
            }
            CellClip::Routines(list) => {
                // Every routine, one undo step.
                let made = s.edit_backup(|c| {
                    let from = c.history_len();
                    let mut made = Vec::with_capacity(list.len());
                    for (name, text) in &list {
                        match c.paste_routine_placed(module, path, name, text, new_targets, motion)
                        {
                            Ok(m) => made.push(m),
                            Err(e) => {
                                c.discard_edits_since(from);
                                return Err(e);
                            }
                        }
                    }
                    c.join_edits_since(from);
                    Ok(made)
                })?;
                format!("pasted routines {}", made.join(", "))
            }
            CellClip::Targets(list) => {
                let list: Vec<(String, Pose)> =
                    list.into_iter().map(|t| (t.text, t.frame)).collect();
                let made = s.edit_backup(|c| c.paste_targets(module, &list, motion))?;
                format!("pasted {}", names(made.len(), "target"))
            }
            CellClip::Target { text, .. } => {
                let made =
                    s.edit_backup(|c| c.paste_targets(module, &[(text, Pose::IDENTITY)], motion))?;
                format!("pasted {}", names(made.len(), "target"))
            }
        };
        return Ok(Outcome::say(message));
    }
    let at = PasteAt { path, pos: None };
    let opts = PasteOptions {
        new_targets,
        motion,
        into,
    };
    let made = s.paste_with(&clip, at, &opts)?;
    let mut rows: Vec<String> = made
        .paths
        .iter()
        .filter_map(|i| s.program.paths.get(*i).map(|p| p.name.clone()))
        .collect();
    rows.extend(made.targets.iter().filter_map(|t| {
        s.station
            .targets()
            .iter()
            .find(|x| x.id == *t)
            .map(|x| x.name.clone())
    }));
    rows.extend(
        made.objects
            .iter()
            .filter_map(|o| s.station.object(*o).map(|x| x.name.clone())),
    );
    Ok(Outcome {
        message: made.message,
        rows,
        reloaded: false,
    })
}
fn path_uncall(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = state(ctx);
    let list = refs::paths(s, a.need("paths")?)?;
    let n = if s.cell.is_some() {
        s.edit_backup(|cell| cell.remove_calls_to(&list))?
    } else {
        s.remove_calls_to(&list)
    };
    Ok(Outcome::say(format!("removed {}", names(n, "call"))))
}
fn path_rename(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    station_only(ctx, "path.rename")?;
    let s = state(ctx);
    let i = refs::path(s, a.need("path")?)?;
    s.rename_path(i, a.need("name")?)?;
    Ok(Outcome::say("renamed"))
}

fn path_main(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    station_only(ctx, "path.main")?;
    let on = a.flag_or("on", true)?;
    let s = state(ctx);
    let list = refs::paths(s, a.need("paths")?)?;
    // Nothing calls a trap routine (the checker refuses a call of one, in
    // its words below). Refused before anything changes.
    if on {
        let traps: Vec<&str> = list
            .iter()
            .filter_map(|i| s.program.paths.get(*i))
            .filter(|p| p.kind == crate::program::PathKind::Trap)
            .map(|p| p.name.as_str())
            .collect();
        if !traps.is_empty() {
            return Err(ApiError::new(format!(
                "main cannot call {}: a trap routine runs via CONNECT and interrupts, \
                 not by calling it",
                traps.join(", ")
            )));
        }
    }
    // Every path named, one undo step.
    s.set_paths_in_main(&list, on);
    Ok(Outcome::say(format!(
        "{} {} from main",
        names(list.len(), "path"),
        if on { "called" } else { "not called" }
    )))
}

fn path_call(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = state(ctx);
    let from = refs::path(s, a.need("from")?)?;
    let callees = refs::paths(s, a.need("to")?)?;
    if callees.is_empty() {
        return Err(ApiError::new("name the paths to call"));
    }
    match insert_place(s, from, a)? {
        Place::Cell(at) => {
            let list: Vec<String> = s
                .cell
                .as_ref()
                .map(|cell| {
                    callees
                        .iter()
                        .filter_map(|i| cell.build.routines.get(*i).map(|r| r.name.clone()))
                        .collect()
                })
                .unwrap_or_default();
            let n = s.edit_backup(|c| c.insert_calls(at, &list))?;
            Ok(Outcome::say(format!("added {}", names(n, "call"))))
        }
        Place::Station(pos) => {
            let steps: Vec<crate::program::PathStep> = callees
                .iter()
                .filter_map(|i| s.program.paths.get(*i))
                .map(|x| crate::program::PathStep::Call(x.name.clone()))
                .collect();
            let into = s
                .program
                .paths
                .get(from)
                .map(|x| x.name.clone())
                .unwrap_or_default();
            let label = crate::paths::fill(
                crate::i18n::tw(crate::i18n::WorkText::JournalAddCall),
                &[&into, &format!("{} path(s)", steps.len())],
            );
            let wanted = steps.len();
            let n = s.insert_steps(from, pos, steps, &label)?;
            let mut msg = format!("added {}", names(n, "call"));
            if n < wanted {
                msg.push_str(&format!(
                    " ({} left out: a path cannot call itself or loop)",
                    wanted - n
                ));
            }
            Ok(Outcome::say(msg))
        }
    }
}
fn path_orient(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    station_only(ctx, "path.orient")?;
    let s = state(ctx);
    let mut n = 0;
    for i in refs::paths(s, a.need("paths")?)? {
        n += s.orient_path_along_tangent(i);
    }
    Ok(Outcome::say(format!("turned {}", names(n, "target"))))
}

fn path_from_targets(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    station_only(ctx, "path.from-targets")?;
    let nearest = a.flag_or("nearest", false)?;
    let s = state(ctx);
    let Targets::Station(v) = refs::targets(s, a.need("targets")?)? else {
        return Err(ApiError::new("path.from-targets works on station targets"));
    };
    let (_, name) = s
        .create_path_from_targets(&v, nearest)
        .ok_or_else(|| ApiError::new("no path: name at least one target that can be placed"))?;
    Ok(Outcome::say(format!("new path {name}")))
}

// ---- Moves ------------------------------------------------------------------------

fn moves_set(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let joint = motion_kind(a)?;
    let (speed, zone) = (a.text("speed"), a.text("zone"));
    if joint.is_none() && speed.is_none() && zone.is_none() {
        return Err(ApiError::new("moves.set needs speed=, zone= or kind="));
    }
    let s = state(ctx);
    match refs::moves(s, a.need("moves")?)? {
        Moves::Station(v) => {
            let kind = joint.map(|j| if j { MoveKind::Joint } else { MoveKind::Linear });
            let n = s.set_station_moves_props(&v, speed, zone, kind);
            Ok(Outcome::say(format!("{} changed", names(n, "move"))))
        }
        Moves::Cell(v) => {
            let mut n = 0;
            if speed.is_some() || zone.is_some() {
                n = s.edit_backup(|c| c.set_moves_motion(&v, speed, zone))?;
            }
            if let Some(j) = joint {
                let kind = if j {
                    MotionKind::Joint
                } else {
                    MotionKind::Linear
                };
                n = n.max(s.edit_backup(|c| c.set_moves_kind(&v, kind))?);
            }
            Ok(Outcome::say(format!("{} changed", names(n, "move"))))
        }
    }
}

fn moves_delete(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = state(ctx);
    match refs::moves(s, a.need("moves")?)? {
        Moves::Station(v) => {
            let n = s.delete_path_moves(&v);
            Ok(Outcome::say(format!("deleted {}", names(n, "move"))))
        }
        Moves::Cell(v) => {
            let n = s.edit_backup(|c| c.delete_moves(&v))?;
            Ok(Outcome::say(format!("deleted {}", names(n, "move"))))
        }
    }
}

// ---- Parts --------------------------------------------------------------------------

fn shape(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    use station_model::shapes::ShapeSpec;
    let r = a.num_or("radius", 50.0)?;
    let h = a.num_or("height", 100.0)?;
    let spec = match a
        .choice("kind", &["box", "cylinder", "cone", "sphere"])?
        .as_deref()
    {
        Some("cylinder") => ShapeSpec::Cylinder {
            radius: r,
            height: h,
        },
        Some("cone") => ShapeSpec::Cone {
            bottom_radius: r,
            top_radius: a.num_or("top", 0.0)?,
            height: h,
        },
        Some("sphere") => ShapeSpec::Sphere { radius: r },
        _ => ShapeSpec::Box {
            size: a.vec3("size")?.unwrap_or(DVec3::splat(100.0)),
        },
    };
    let at = a.vec3("at")?.unwrap_or(DVec3::ZERO);
    let (_, name) = state(ctx).add_shape(&spec, ObjectKind::Part, Pose::from_translation(at))?;
    Ok(Outcome::say(format!("created {name}")))
}

fn workobject_create(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let pose = Pose {
        translation: a.vec3("at")?.unwrap_or(DVec3::ZERO),
        rotation: turn(a.vec3("r")?),
    };
    let name = a.text("name").unwrap_or("").to_owned();
    let s = state(ctx);
    if s.cell.is_some() {
        let made = s.edit_backup(|c| c.add_work_object(0, &name, pose))?;
        return Ok(Outcome::say(format!("declared work object {made}")));
    }
    let (id, made) = s.add_work_object(pose)?;
    if !name.is_empty()
        && let Some(o) = s.station.object_mut(id)
    {
        o.name.clone_from(&name);
        return Ok(Outcome::say(format!("created work object {name}")));
    }
    Ok(Outcome::say(format!("created work object {made}")))
}

// `object.hide`, `object.show` and `display.*`: `super::displaycmds`.

fn object_delete(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = state(ctx);
    let list = refs::objects(s, a.need("objects")?)?;
    let gone = s.delete_objects(&list)?;
    Ok(Outcome::say(format!(
        "deleted {}",
        names(gone.len(), "part")
    )))
}

// ---- Program --------------------------------------------------------------------------

fn program_sync(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    station_only(ctx, "program.sync")?;
    state(ctx).sync_to_rapid()?;
    Ok(Outcome::say("the program is written as RAPID"))
}

/// `program.runs`: which text the station runs and builds, its RAPID code
/// as written or the text its paths generate (one undo step). With a
/// backup open only `code` is accepted, and changes nothing.
fn program_runs(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    use crate::program::RunsFrom;
    let word = a
        .choice("from", RUNS_FROM)?
        .ok_or_else(|| ApiError::new("program.runs needs from=code or from=paths"))?;
    let runs = RunsFrom::from_word(&word)
        .ok_or_else(|| ApiError::new("program.runs needs from=code or from=paths"))?;
    let changed = state(ctx).set_runs_from(runs).map_err(ApiError::new)?;
    let message = match (ctx.app.state.cell.is_some(), runs, changed) {
        (true, _, _) => crate::i18n::tw(crate::i18n::WorkText::RunsCodeBackup).to_owned(),
        (false, RunsFrom::Code, true) => {
            if ctx.app.state.rapid.is_some() {
                "the station runs its RAPID code as written from now on".to_owned()
            } else {
                "the station runs its RAPID code as written from now on; it has no code yet \
                 (rapid.write, or program.sync to start from the paths)"
                    .to_owned()
            }
        }
        (false, RunsFrom::Code, false) => {
            "the station already runs its RAPID code as written".to_owned()
        }
        (false, RunsFrom::Paths, true) => {
            "the station runs the code its paths generate from now on".to_owned()
        }
        (false, RunsFrom::Paths, false) => {
            "the station already runs the code its paths generate".to_owned()
        }
    };
    Ok(Outcome::say(message))
}

/// `program.check`: the program built (a station's, or the opened backup's
/// task) and its diagnostics listed. A program that does not build is an
/// answer, not a failure, unless `strict=true`: then it fails, so that a
/// blocking `export.before` hook stops the export (docs/decisions.md,
/// package M8-5b2).
fn program_check(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let strict = a.flag_or("strict", false)?;
    let report = ctx
        .app
        .build_program()
        .map_err(|e| ApiError::new(e.to_string()))?;
    if strict && !report.success {
        let first = report
            .diagnostics
            .iter()
            .find(|d| d.starts_with("error"))
            .or_else(|| report.diagnostics.first())
            .map_or_else(|| "none listed".to_owned(), Clone::clone);
        return Err(ApiError::new(format!(
            "does not build: {} diagnostics; first: {first}",
            report.diagnostics.len()
        )));
    }
    Ok(Outcome {
        message: if report.success {
            format!("builds ({} notes)", report.diagnostics.len())
        } else {
            format!("does not build ({} diagnostics)", report.diagnostics.len())
        },
        rows: report.diagnostics,
        reloaded: false,
    })
}

fn simulate(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    // Read before the run, so a bad value runs nothing.
    let collisions = a.flag_or("collisions", true)?;
    let allow_failure = a.flag_or("allow_failure", false)?;
    let files = RunFiles {
        log: a.text("log").map(std::path::PathBuf::from),
        report: a.text("report").map(std::path::PathBuf::from),
    };
    let request = automation_api::SimulationRequest {
        entry: a.text("entry").unwrap_or("main").to_owned(),
        timeout_s: 3600.0,
    };
    // The speed override of this run alone (100 % when not given): never
    // the controller's own, which belongs to the program loaded there.
    let speed = match a.text("speed") {
        None => 100,
        Some(_) => super::controlcmds::percent(a, "speed")?,
    };
    let run_id = |app: &crate::hook::AppAutomation| {
        app.last_sim
            .as_ref()
            .map(crate::program::Simulation::run_id)
    };
    let before = run_id(ctx.app);
    let result = ctx.app.simulate_with(&request, speed);
    let kept = run_id(ctx.app);
    let ran = kept.is_some() && kept != before;
    // The files first, whether or not the program stopped with an error
    // (a run that could not start has nothing to write).
    let written = if ran {
        files.write(ctx.app, &request.entry, speed)
    } else {
        Ok(String::new())
    };
    let at_speed = if speed == 100 {
        String::new()
    } else {
        format!(" at {speed} % speed")
    };
    let report = match result {
        Ok(report) => report,
        Err(e) => {
            // A run that stopped on a program error is kept, and checked
            // like any other (the robot moved until the error): the error
            // says what the check found (docs/decisions.md, package ENG-3).
            let checked = if ran {
                super::collisioncmds::after_station_run(
                    ctx.app,
                    collisions,
                    a.text("collisions").is_some(),
                )
            } else {
                String::new()
            };
            let stopped = ctx.app.last_sim.as_ref().filter(|_| ran).and_then(|s| {
                s.report
                    .error
                    .as_ref()
                    .map(|err| (err, s.report.cycle_time_s))
            });
            // Asked for: a program that stopped with an error is a run like
            // another (a failure-injection script goes on).
            if allow_failure && let Some((err, cycle)) = stopped {
                let said = format!(
                    "ran {}{at_speed}: the program stopped with {} after {cycle:.1} s of robot \
                     time{checked}",
                    request.entry, err.message
                );
                return said_with_files(said, written);
            }
            let mut message = format!("{e}{checked}");
            match written {
                Ok(wrote) => message.push_str(&wrote),
                Err(w) => {
                    message.push_str("; ");
                    message.push_str(&w.message);
                }
            }
            return Err(ApiError::new(message));
        }
    };
    // A station's run is checked for collisions at once (D24).
    let checked = super::collisioncmds::after_station_run(
        ctx.app,
        collisions,
        a.text("collisions").is_some(),
    );
    said_with_files(
        format!(
            "ran {}{at_speed}: {:.1} s of robot time{checked}",
            request.entry, report.cycle_time_s
        ),
        written,
    )
}

/// `simulate`'s answer for a run that went as asked: its sentence with what
/// was written; when a file could not be written the command fails, and
/// its error still says how the run went and what the collision check
/// found (the check ran and is kept), as a failed run's error does.
fn said_with_files(said: String, written: Result<String, ApiError>) -> Result<Outcome, ApiError> {
    match written {
        Ok(wrote) => Ok(Outcome::say(format!("{said}{wrote}"))),
        Err(w) => Err(ApiError::new(format!("{said}; {}", w.message))),
    }
}

/// The files `simulate` writes of its run (`log=`, `report=`).
struct RunFiles {
    log: Option<std::path::PathBuf>,
    report: Option<std::path::PathBuf>,
}

impl RunFiles {
    /// Write the last run's files: the canonical text of its execution log
    /// ([`crate::hook::AppAutomation::last_exec_log_text`]) and its report.
    /// Returns what to add to the command's sentence ("" when nothing was
    /// asked for).
    fn write(
        &self,
        app: &crate::hook::AppAutomation,
        entry: &str,
        speed: u8,
    ) -> Result<String, ApiError> {
        if self.log.is_none() && self.report.is_none() {
            return Ok(String::new());
        }
        let log = app.last_exec_log_text();
        let mut said = Vec::new();
        if let Some(path) = &self.log {
            let text = log.as_deref().ok_or_else(|| {
                ApiError::new(
                    "the run's execution log cannot be written: the text it ran no longer \
                     builds",
                )
            })?;
            write_run_file(path, text, "log")?;
            said.push(format!("log written to {}", path.display()));
        }
        if let Some(path) = &self.report {
            let sim = app
                .last_sim
                .as_ref()
                .ok_or_else(|| ApiError::new("there is no run to report on"))?;
            let text = run_report_json(&sim.report, entry, speed, log.as_deref())?;
            write_run_file(path, &text, "report")?;
            said.push(format!("report written to {}", path.display()));
        }
        Ok(format!("; {}", said.join(", ")))
    }
}

/// Write one of `simulate`'s files, making its folder first.
fn write_run_file(path: &Path, text: &str, what: &str) -> Result<(), ApiError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| {
            ApiError::new(format!(
                "the run's {what} could not be written: the folder {} cannot be made ({e})",
                parent.display()
            ))
        })?;
    }
    std::fs::write(path, text).map_err(|e| {
        ApiError::new(format!(
            "the run's {what} could not be written to {} ({e})",
            path.display()
        ))
    })
}

/// The JSON report of a run (`simulate report=`): what it was asked for,
/// its cycle time, its final joints (exact, in rad, and in degrees for
/// reading), its I/O trace with each change's source, the SHA-256 of its
/// execution log's canonical text, and its error.
fn run_report_json(
    report: &virtual_controller::exec::RunReport,
    entry: &str,
    speed: u8,
    log: Option<&str>,
) -> Result<String, ApiError> {
    use crate::jsonio::Json;
    let joints = |f: fn(f64) -> f64| {
        Json::Arr(
            report
                .final_joints
                .iter()
                .map(|j| Json::Num(f(*j)))
                .collect(),
        )
    };
    let io = report
        .io_trace
        .iter()
        .map(|e| {
            Json::Obj(vec![
                ("t".to_owned(), Json::Num(e.t)),
                ("signal".to_owned(), Json::Str(e.name.clone())),
                ("value".to_owned(), Json::Num(e.value)),
                (
                    "source".to_owned(),
                    Json::Str(crate::io::source_word(e.source)),
                ),
            ])
        })
        .collect();
    let doc = Json::Obj(vec![
        (
            "format".to_owned(),
            Json::Str("openstation-run-report".to_owned()),
        ),
        ("version".to_owned(), Json::Num(1.0)),
        ("entry".to_owned(), Json::Str(entry.to_owned())),
        ("speed_pct".to_owned(), Json::Num(f64::from(speed))),
        ("cycle_time_s".to_owned(), Json::Num(report.cycle_time_s)),
        ("final_joints_rad".to_owned(), joints(|j| j)),
        ("final_joints_deg".to_owned(), joints(f64::to_degrees)),
        ("io".to_owned(), Json::Arr(io)),
        (
            "log_sha256".to_owned(),
            log.map_or(Json::Null, |t| {
                Json::Str(backup::sha256::hex_digest(t.as_bytes()))
            }),
        ),
        (
            "error".to_owned(),
            report
                .error
                .as_ref()
                .map_or(Json::Null, |e| Json::Str(e.message.clone())),
        ),
    ]);
    crate::jsonio::write(&doc)
        .map_err(|e| ApiError::new(format!("the run's report cannot be written as JSON: {e}")))
}

/// `motion.singularities`: the moves of the last run (station or open
/// backup) whose closest approach to a singularity is below the limits, in
/// time order; the Run tabs list the same rows at the default limits.
fn motion_singularities(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    use crate::singularities::{self, LimitsAsTyped};
    let default = LimitsAsTyped::default();
    let limit = |key: &str, default: f64, unit: &str| -> Result<f64, ApiError> {
        let v = a.num_or(key, default)?;
        if v.is_finite() && v >= 0.0 {
            Ok(v)
        } else {
            Err(ApiError::new(format!(
                "{key}={} is not a limit: give 0 or more ({unit})",
                a.text(key).unwrap_or_default()
            )))
        }
    };
    let typed = LimitsAsTyped {
        wrist_deg: limit("wrist", default.wrist_deg, "degrees")?,
        shoulder_mm: limit("shoulder", default.shoulder_mm, "mm")?,
        elbow_deg: limit("elbow", default.elbow_deg, "degrees")?,
    };
    let run = singularities::last_run(ctx.app)
        .ok_or_else(|| ApiError::new("no simulation has run yet — run simulate first"))?;
    let rows = singularities::near_singularities(run.closest, &typed.limits());
    let mut message = if run.closest.is_empty() {
        "the last run has no linear or circular move (joint moves are not checked)".to_owned()
    } else {
        format!(
            "{} of {} came near a singularity in the last run (limits: {})",
            singularities::moves_named(&rows),
            names(run.closest.len(), "linear or circular move"),
            typed.text()
        )
    };
    if run.stale {
        message.push_str(" — the backup changed since this run; simulate again for current values");
    }
    Ok(Outcome {
        message,
        rows: rows
            .iter()
            .map(singularities::NearSingularity::row)
            .collect(),
        reloaded: false,
    })
}

fn reach_check(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    station_only(ctx, "reach.check")?;
    let apply = a.flag_or("apply", false)?;
    let s = state(ctx);
    let report = crate::reach::check_station(s, None)?;
    let mut message = report.summary();
    if apply {
        let n = s.apply_conf_suggestions(&report.suggestions());
        message = format!("{message} — applied {}", names(n, "configuration"));
    }
    Ok(Outcome::say(message))
}

fn autoconf(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    backup_only(ctx, "autoconf")?;
    let apply = a.flag_or("apply", false)?;
    let s = state(ctx);
    let r = refs::path(s, a.need("path")?)?;
    let seed = s.robot.as_ref().map_or([0.0; 6], |rb| rb.joints);
    let cell = s
        .cell
        .as_ref()
        .ok_or_else(|| ApiError::new("no backup is open"))?;
    let report = cell.auto_configure(r, &seed).map_err(cell_err)?;
    let suggested: Vec<(usize, kine::ik::ConfData)> = report
        .rows
        .iter()
        .filter(|row| row.suggested)
        .map(|row| (row.target, row.arrives))
        .collect();
    let rows: Vec<String> = report
        .rows
        .iter()
        .map(|row| {
            let name = cell
                .build
                .targets
                .get(row.target)
                .map_or("?", |t| t.name.as_str());
            format!(
                "{name}: arrives in {}{}",
                crate::reach::conf_text(row.arrives),
                if row.suggested { " (suggested)" } else { "" }
            )
        })
        .collect();
    let mut message = format!(
        "{} in another configuration, {} suggested",
        names(report.rows.len(), "target"),
        suggested.len()
    );
    if apply && !suggested.is_empty() {
        let n = s.edit_backup(|c| c.set_target_confs(&suggested))?;
        message = format!("{message} — wrote {}", names(n, "configuration"));
    }
    Ok(Outcome {
        message,
        rows,
        reloaded: false,
    })
}

// ---- Robot and settings --------------------------------------------------------------

fn robot_joints(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let values: Vec<Option<f64>> = a.need("deg")?.split(',').map(crate::calc::eval).collect();
    if values.len() != 6 || values.iter().any(Option::is_none) {
        return Err(ApiError::new("deg= is six numbers a1,…,a6"));
    }
    let s = state(ctx);
    if s.robot.is_none() {
        return Err(ApiError::new("the station has no robot"));
    }
    for (i, v) in values.into_iter().flatten().enumerate() {
        s.set_robot_joint(i, v.to_radians());
    }
    Ok(Outcome::say(
        "the robot's axes are set (clamped to their limits)",
    ))
}

fn robot_home(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    state(ctx).robot_home();
    Ok(Outcome::say("the robot is at its all-zero pose"))
}

/// One row per robot of the catalog: id, name, payload, reach, controller,
/// the product specification its numbers come from, that its shape is an
/// approximation, and `current` on the robot in use (the station's, else
/// an opened backup's). A backup whose robot line names no catalog robot
/// marks no row: its 3D robot is only a stand-in, and the message names
/// the backup's robot.
fn robot_models(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = state(ctx);
    let unmodelled = s.cell.as_ref().filter(|c| !c.robot_modeled);
    let current = match unmodelled {
        // The station robot of a backup that is not modelled is the
        // stand-in spawned from that backup: not the robot in use.
        Some(c) => s
            .robot
            .as_ref()
            .map(|r| r.description.id)
            .filter(|id| *id != c.robot_desc.id),
        None => s
            .robot
            .as_ref()
            .map(|r| r.description.id)
            .or_else(|| s.cell.as_ref().map(|c| c.robot_desc.id)),
    };
    let catalog = crate::modeling::robot_choices();
    let rows = catalog
        .iter()
        .map(|d| {
            let mut row = format!(
                "{}: {}, {} kg, {} m, {}, source {} rev {}, shape approximate",
                d.id,
                crate::modeling::robot_name(d),
                d.payload_kg,
                d.reach_m,
                d.controller,
                d.source.document,
                d.source.revision
            );
            if current == Some(d.id) {
                row.push_str(", current");
            }
            row
        })
        .collect();
    let mut message = crate::paths::fill(
        crate::i18n::tw(crate::i18n::WorkText::RobotModelsTitle),
        &[&catalog.len()],
    );
    if let Some(c) = unmodelled {
        message.push_str(&crate::paths::fill(
            crate::i18n::tw(crate::i18n::WorkText::RobotModelsBackupOther),
            &[&c.robot_type.as_deref().unwrap_or("?")],
        ));
    }
    Ok(Outcome {
        message,
        rows,
        reloaded: false,
    })
}

fn settings_trace(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    use crate::settings::TraceMode;
    let mode = match a
        .choice("mode", &["stay", "fade", "until_cleared"])?
        .as_deref()
    {
        Some("fade") => TraceMode::Fade,
        Some("until_cleared") => TraceMode::UntilCleared,
        _ => TraceMode::Stay,
    };
    let fade = a.num("fade")?;
    let settings = ctx
        .settings
        .as_deref_mut()
        .ok_or_else(|| ApiError::new("settings are kept by the window; there is none here"))?;
    settings.set_trace(mode)?;
    if let Some(f) = fade {
        settings.set_trace_fade_s(f)?;
    }
    Ok(Outcome::say("trace setting changed"))
}

fn settings_navigation(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    use crate::settings::NavMode;
    let settings = ctx
        .settings
        .as_deref_mut()
        .ok_or_else(|| ApiError::new("settings are kept by the window; there is none here"))?;
    let mode = match a.choice("mode", &["standard", "cad", "ctrl", "middle", "alt"])? {
        Some(m) => NavMode::from_id(&m).unwrap_or_default(),
        None => settings.nav(),
    };
    let pivot = match a.choice("pivot", &["pointer", "centre"])?.as_deref() {
        Some(p) => p == "pointer",
        None => settings.orbit_at_pointer(),
    };
    let zoom = match a.choice("zoom", &["pointer", "centre"])?.as_deref() {
        Some(z) => z == "pointer",
        None => settings.zoom_at_pointer(),
    };
    let invert = a.flag_or("invert", settings.invert_zoom())?;
    settings.set_navigation(mode, pivot, zoom, invert)?;
    Ok(Outcome::say(format!("mouse mode {}", mode.id())))
}
