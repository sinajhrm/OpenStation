//! OpenStation application: the thin UI layer over the domain crates
//! (`docs/architecture.md`) plus its test-automation facade.
//!
//! Stack per ADR-001 (approved 2026-12-03): `eframe`/`egui` with the `wgpu`
//! backend. Everything that is not drawing or input lives below this crate;
//! what must be testable without a window lives in [`state`] and [`hook`]
//! and is exercised headless by the integration tests.
//!
//! Modules:
//! - [`state`]: the domain-side application state (station, camera,
//!   selection, snap, program) — no UI types.
//! - [`program`]: the M5 slice — program rows → RAPID source → M1
//!   toolchain → M4 virtual controller, plus trajectory sampling.
//! - [`hook`]: `automation_api::AutomationHook` implemented over that state.
//! - [`render`]: the wgpu scene renderer and its CPU-side geometry.
//! - [`ui`]: the egui shell (panels, viewport, input, smoke driving).
//! - [`i18n`]: every user-visible string.
//! - [`shot`]: the dependency-free PNG writer for verification screenshots.
//! - [`holes`]: program targets checked against exact CAD hole centres.
//! - [`transform`]: the gizmo's drags (move, rotate, scale) on station
//!   things and a backup's targets and work objects.
//! - [`journal`]: undo/redo of station changes and program edits in one
//!   history.
//! - [`recent`]: the File ▸ Open recent list, kept between runs.
//! - [`paths`]: the station program's paths as the user edits them
//!   (create, rename, reorder, reverse, teach).
//! - [`modeling`]: a new station for a chosen robot, basic shapes, and
//!   moving parts by amounts, alignment and point to point.
//! - [`edgepath`]: paths made from the edges of parts, with leads,
//!   direction and approach, into the station program or a backup.
//! - [`cellpaths`]: programming an opened backup's paths — add, teach and
//!   place moves, move or turn a whole path.
//! - [`workflow`]: create targets, nest paths, synchronize to RAPID,
//!   write the program into a controller backup `.tar`.
//! - [`optimize`]: the orientation optimizer (tool spin per point,
//!   chosen for reach, limits and the wrist singularity).
//! - [`codeassist`]: the RAPID editor's declarations index, completions,
//!   go-to-definition and colours.
//! - [`collision`]: the robot's links and tool checked against each other
//!   and against parts along a run or at a pose (over `kine::collide`).
//! - [`settings`]: the user's theme and keyboard shortcuts, kept between
//!   runs.
//! - [`clipboard`]: copy, cut, paste and duplicate of station objects,
//!   targets, paths and moves, within a station and between stations.
//! - [`osclip`]: the system clipboard (text in and out of other
//!   programs, a picture in for the assistant).
//! - [`osconsole`]: the optimized Windows program, which opens no console
//!   window, attaches to the terminal that started it before printing.
//! - [`appicon`]: OpenStation's icon, drawn by code (the window's icon,
//!   and the files in `packaging/icons/` that `examples/make_icons.rs`
//!   writes).
//! - [`imgsize`]: the kind and size of a picture file from its header
//!   (PNG, JPEG, GIF, WebP), for pictures sent to the assistant.
//! - [`reach`]: the reach and configuration check run with each
//!   simulation, and the configurations the RAPID is written with.
//! - [`recovery`]: autosave of unsaved work, and recovery of what a run
//!   that did not end normally left behind.
//! - [`calc`]: arithmetic typed into number fields (`100+25`, `(400-12)/2`).
//! - [`jobs`]: progress of work on another thread (bars, Cancel).
//! - [`api`]: the command engine — every change to a station or backup as
//!   a command with a text form, run by the windows, the Command line,
//!   scripts and tests.
//! - [`look`]: how lines look in the 3D view (pens, widths, colours).
//! - [`measure`]: measurements in the 3D view (distances, angles, circles,
//!   frames, clearances), their units and reference frames, and scaling
//!   by them.
//! - [`agent`]: the station's tools for AI clients (M8): every engine
//!   command as a typed tool, the station described, changes previewed on
//!   a copy and approved, questions for the user.
//! - [`assistant`]: the built-in assistant's chats, settings, spending and
//!   the exchange without a window (M8 stage 2).
//! - [`faces`]: faces of parts as frames (`Table.top`) and as a summary.
//! - [`display`]: how parts are displayed (mode, shown or hidden, opacity,
//!   colour), each change one undo step, and the station's global mode.
//! - [`mcpserve`]: the MCP server's ways in (stdio, the window's local
//!   API, HTTP) and headless serving.
//! - [`singularities`]: which linear and circular moves of the last run
//!   came near a singularity (`motion.singularities`, both Run tabs).
//! - [`fsutil`]: whole-file writes that appear complete or not at all
//!   (`write_atomic`).
//! - [`station_backup`]: station backups (`.osbackup`): the station, its
//!   geometry, RAPID, linked controller backup and run settings in one
//!   checked file, restored into a folder in one step.
//! - [`diag`]: the log of every run, the diagnostics bundle (`diagnostics`,
//!   `diagnostics.save`) and the redaction both go through.
//! - [`io`]: the simulated I/O of the station or the opened backup (signal
//!   list, scripted inputs, automatic answer) that every run uses and the
//!   `io.*` commands change.
//! - [`controller_host`]: the host of a controller (the virtual one today):
//!   commands applied one at a time, a pump, and a view of what the
//!   controller shows; on a thread for the window, in place without one.
//!   The `controller.*` commands act through it.
//! - [`vcbuild`]: the open source (a station's program, an opened backup's
//!   task) built into what the hosted virtual controller loads, with the
//!   run options of a plain run of the same source.
//! - [`source`]: source mode's core (M8 stage 6): OpenStation's own
//!   sources, a git worktree per branch of the user's, the file tools, the
//!   diff and the allow-list of programs it starts.
//! - [`samples`]: the north-star demo stations, built by engine commands
//!   (the files under `e2e/northstar/` are what they save).
//! - [`expect`]: expectations of a run (`expected.json`) and the check of
//!   a run against them (`sim.expect`).

pub mod agent;
pub mod align;
pub mod api;
pub mod appicon;
pub mod archive;
pub mod assistant;
pub mod bulk;
pub mod calc;
pub mod cellpaths;
pub mod clipboard;
pub mod codeassist;
pub mod codesync;
pub mod collision;
pub mod controller_host;
pub mod diag;
pub mod display;
pub mod edgepath;
pub mod ext;
pub mod faces;
pub mod fsutil;
pub mod holes;
pub mod hook;
pub mod i18n;
pub mod imgsize;
pub mod imported;
pub mod io;
pub mod jobs;
pub mod journal;
pub mod jsonio;
pub mod look;
pub mod mcpserve;
pub mod measure;
pub mod modeling;
pub mod optimize;
pub mod osclip;
pub mod osconsole;
pub mod paths;
pub mod perf;
pub mod process;
pub mod program;
pub mod program_ops;
pub mod reach;
pub mod recent;
pub mod recovery;
pub mod rename;
pub mod render;
pub mod robot;
pub mod selection;
pub mod server;
pub mod settings;
pub mod shot;
pub mod singularities;
pub mod source;
pub mod state;
pub mod station_backup;
pub mod transform;
pub mod ui;
pub mod vcbuild;
pub mod workflow;

// The north-star demos (M4-d1b): their builders and the check of a run
// against an expectations file.
pub mod expect;
pub mod samples;

// The one event bus and the user's hooks (M8-5b2): `events` is the single
// way a moment is told (`events::emit`); `hooks` runs the user's commands
// on the hookable ones.
pub mod events;
pub mod hooks;

// One process tree per program OpenStation starts (decision D13, M8-4a2-1):
// a Windows job object per child, so ending it ends what it started.
pub mod procjob;
