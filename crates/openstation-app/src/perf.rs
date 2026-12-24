//! Frame timing, for finding what makes the window slow
//! (`--perf-log FILE`). Off unless switched on: then every named part of a
//! frame is timed, and each frame slower than [`SLOW_FRAME`] is written
//! to the file with its slowest parts. Long edits are timed the same way
//! ([`span`] works on any thread; only the window's thread writes frames).
//!
//! The perf check's figures live here too (M2-b1, docs/plan/m2-perf.md):
//! [`FrameStats`] per display mode of an orbit, [`percentile`]s of the frame
//! intervals, the empty-scene floor that tells a vsync cap
//! ([`capped_floor`]), the last import's load time ([`LoadResult`]) and
//! [`PerfResults`], which `perf.report` lists. The window records them
//! (`ui/perfrun.rs`); nothing here measures time on its own, so all of it
//! is tested without a clock.
//!
//! Station loads (M2-b6): [`LoadResult::station`] from the archive's
//! timing, its own budget [`STATION_LOAD_BUDGET_S`], and the sample
//! stations the perf check opens ([`sample_stations`]).

use std::cell::RefCell;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A frame slower than this is written to the log.
pub const SLOW_FRAME: Duration = Duration::from_millis(12);

static ON: AtomicBool = AtomicBool::new(false);
static LOG: OnceLock<Mutex<std::fs::File>> = OnceLock::new();

thread_local! {
    static SPANS: RefCell<Vec<(&'static str, Duration)>> = const { RefCell::new(Vec::new()) };
}

/// Switch timing on, writing to `path` (created or emptied).
///
/// # Errors
/// The file cannot be created.
pub fn start(path: &std::path::Path) -> std::io::Result<()> {
    let file = std::fs::File::create(path)?;
    let _ = LOG.set(Mutex::new(file));
    ON.store(true, Ordering::Relaxed);
    Ok(())
}

/// Timing is on.
#[must_use]
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Times a named part until dropped (nothing when timing is off).
#[must_use = "the part is timed until the guard is dropped"]
pub struct Span {
    name: &'static str,
    start: Option<Instant>,
}

/// Time the part `name` until the guard is dropped.
pub fn span(name: &'static str) -> Span {
    Span {
        name,
        start: on().then(Instant::now),
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some(start) = self.start {
            let took = start.elapsed();
            SPANS.with(|s| s.borrow_mut().push((self.name, took)));
        }
    }
}

/// Write one line to the log (when timing is on).
pub fn note(line: &str) {
    if !on() {
        return;
    }
    if let Some(log) = LOG.get()
        && let Ok(mut f) = log.lock()
    {
        let _ = write_line(&mut *f, line);
    }
}

/// One log line, scrubbed of every registered secret (defence in depth:
/// only timing text reaches the log today, but a file name or a call
/// passed later must not carry a key into it).
fn write_line(out: &mut dyn Write, line: &str) -> std::io::Result<()> {
    writeln!(out, "{}", ai_core::secrets::Redactor::scrub(line))
}

/// End of a frame that took `total`: a slow one is written with its parts
/// (summed by name, slowest first); the parts are cleared either way.
pub fn frame_end(frame: u64, total: Duration) {
    if !on() {
        return;
    }
    let spans = SPANS.with(|s| std::mem::take(&mut *s.borrow_mut()));
    if total < SLOW_FRAME {
        return;
    }
    let mut sums: Vec<(&'static str, Duration)> = Vec::new();
    for (name, d) in spans {
        match sums.iter_mut().find(|(n, _)| *n == name) {
            Some((_, sum)) => *sum += d,
            None => sums.push((name, d)),
        }
    }
    sums.sort_by_key(|s| std::cmp::Reverse(s.1));
    let parts: Vec<String> = sums
        .iter()
        .filter(|(_, d)| *d >= Duration::from_micros(500))
        .map(|(n, d)| format!("{n} {:.1}", d.as_secs_f64() * 1000.0))
        .collect();
    note(&format!(
        "frame {frame}: {:.1} ms | {}",
        total.as_secs_f64() * 1000.0,
        parts.join(", ")
    ));
}

// ---- The perf check's figures ------------------------------------------

/// The frame budget: 60 frames a second (docs/quality.md: "60 fps viewport
/// at 1M triangles"), as the p95 frame interval, ms.
pub const FRAME_BUDGET_MS: f32 = 16.7;
/// The load budget of a 1M-triangle glTF (docs/milestones/m2-3d-station.md,
/// Acceptance 1: "loads in under 5 s"), s.
pub const LOAD_BUDGET_S: f64 = 5.0;
/// Refresh periods a vsync cap would show as the empty-scene floor
/// (60, 32 and 30 Hz), ms.
pub const REFRESH_PERIODS_MS: [f32; 3] = [16.7, 31.2, 33.3];
/// Frames not counted after a run or a mode starts (the surface is
/// reconfigured before the next paint; the new mode's first frames build
/// what it draws).
pub const SKIP_FRAMES: usize = 10;
/// The display modes an orbit runs in, by `display.global`'s words.
pub const ORBIT_MODES: [&str; 5] = [
    "shaded",
    "shaded_edges",
    "wireframe",
    "points",
    "bounding_box",
];
/// The empty-scene floor's name in the results.
pub const FLOOR: &str = "empty scene";
/// The fewest triangles the generated model is asked for.
pub const TRIANGLES_MIN: u64 = 8;
/// The most: 20 million, twenty times the acceptance model.
pub const TRIANGLES_MAX: u64 = 20_000_000;

/// What one phase of an orbit recorded, frame by frame, in ms.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameStats {
    /// The wall time between successive `ui()` entries.
    pub intervals: Vec<f32>,
    /// eframe's CPU time of the frame before (`IntegrationInfo::cpu_usage`:
    /// `App::ui` and rendering, without the vsync wait), when it gives one.
    pub cpu: Vec<f32>,
    /// The `ui()` time of the frame before.
    pub ui: Vec<f32>,
}

impl FrameStats {
    /// One frame.
    pub fn push(&mut self, interval_ms: f32, cpu_ms: Option<f32>, ui_ms: f32) {
        self.intervals.push(interval_ms);
        if let Some(c) = cpu_ms {
            self.cpu.push(c);
        }
        self.ui.push(ui_ms);
    }

    /// The figures of these frames under the name `mode`.
    #[must_use]
    pub fn summary(&self, mode: &str) -> ModeResult {
        let sorted = sorted_of(&self.intervals);
        let p50 = percentile(&sorted, 50.0);
        ModeResult {
            mode: mode.to_owned(),
            frames: sorted.len(),
            p50_ms: p50,
            p95_ms: percentile(&sorted, 95.0),
            p99_ms: percentile(&sorted, 99.0),
            max_ms: sorted.last().copied().unwrap_or(0.0),
            fps_p50: if p50 > 0.0 { 1000.0 / p50 } else { 0.0 },
            over_budget: sorted.iter().filter(|&&x| x > FRAME_BUDGET_MS).count(),
            cpu_p50_ms: (!self.cpu.is_empty()).then(|| percentile(&sorted_of(&self.cpu), 50.0)),
            ui_p50_ms: percentile(&sorted_of(&self.ui), 50.0),
        }
    }
}

fn sorted_of(v: &[f32]) -> Vec<f32> {
    let mut s = v.to_vec();
    s.sort_by(f32::total_cmp);
    s
}

/// The `p`-th percentile (0–100) of sorted values, nearest rank: the
/// smallest value with at least `p` % of the values at or below it. 0 for
/// no values.
#[must_use]
pub fn percentile(sorted: &[f32], p: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a rank among at most a few million frames"
    )]
    let rank = ((p.clamp(0.0, 100.0) / 100.0) * sorted.len() as f32).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

/// An empty-scene floor this close to a refresh period (within 10 %) means
/// the frames wait for the display: the run is "capped", not a pass.
#[must_use]
pub fn capped_floor(p50_ms: f32) -> bool {
    REFRESH_PERIODS_MS
        .iter()
        .any(|period| (p50_ms - period).abs() <= 0.1 * period)
}

/// The figures of one display mode of an orbit.
#[derive(Debug, Clone, PartialEq)]
pub struct ModeResult {
    /// `display.global`'s word, or [`FLOOR`].
    pub mode: String,
    /// Frames counted.
    pub frames: usize,
    /// Frame interval percentiles and the longest, ms.
    pub p50_ms: f32,
    /// 95th percentile, ms.
    pub p95_ms: f32,
    /// 99th percentile, ms.
    pub p99_ms: f32,
    /// The longest, ms.
    pub max_ms: f32,
    /// Frames a second at the median interval.
    pub fps_p50: f32,
    /// Frames longer than [`FRAME_BUDGET_MS`].
    pub over_budget: usize,
    /// Median CPU time (eframe's), when eframe gave one.
    pub cpu_p50_ms: Option<f32>,
    /// Median `ui()` time.
    pub ui_p50_ms: f32,
}

/// The graphics adapter wgpu chose (its `AdapterInfo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    /// Its name.
    pub name: String,
    /// Vulkan, DX12, Metal, GL.
    pub backend: String,
    /// Discrete, integrated, virtual, CPU.
    pub device_type: String,
    /// The driver.
    pub driver: String,
}

/// What an orbit ran on.
#[derive(Debug, Clone, PartialEq)]
pub struct OrbitContext {
    /// The present mode asked for during the run (the one the system's
    /// fallback chose is not reported by wgpu); `None`: the window has no
    /// wgpu surface to set (the test harness), so the intervals measure
    /// nothing real.
    pub present_mode: Option<String>,
    /// The adapter, when there is a wgpu renderer.
    pub adapter: Option<Adapter>,
    /// The window's size, points.
    pub window: [f32; 2],
    /// An optimized build.
    pub optimized: bool,
    /// Triangles and vertices of the visible parts.
    pub triangles: usize,
    /// Vertices of the visible parts.
    pub vertices: usize,
}

/// An orbit of the 3D view in some display modes.
#[derive(Debug, Clone, PartialEq)]
pub struct OrbitResult {
    /// What it ran on.
    pub context: OrbitContext,
    /// The empty scene first (the parts not drawn): the floor.
    pub floor: Option<ModeResult>,
    /// Each mode in turn.
    pub modes: Vec<ModeResult>,
    /// Stopped before the end (Esc).
    pub cancelled: bool,
}

impl OrbitResult {
    /// The floor is near a refresh period: the display caps the frames.
    #[must_use]
    pub fn capped(&self) -> bool {
        self.floor.as_ref().is_some_and(|f| capped_floor(f.p50_ms))
    }

    /// Why the orbit does not pass, one sentence each (empty: it passes).
    #[must_use]
    pub fn failures(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.cancelled {
            out.push("the run was stopped before the end".to_owned());
        }
        if self.context.present_mode.is_none() {
            out.push(
                "present mode not controllable (no wgpu window): the intervals are not a \
                 measurement"
                    .to_owned(),
            );
        }
        match &self.floor {
            None => out.push("no empty-scene floor was measured".to_owned()),
            Some(f) if capped_floor(f.p50_ms) => out.push(format!(
                "capped: the empty-scene floor p50 {:.1} ms is within 10 % of a refresh period \
                 (16.7, 31.2 or 33.3 ms), so the display limits the frames",
                f.p50_ms
            )),
            Some(_) => {}
        }
        for m in &self.modes {
            if m.frames == 0 {
                out.push(format!("{}: no frames counted", m.mode));
            } else if m.p95_ms > FRAME_BUDGET_MS {
                out.push(format!(
                    "{} p95 {:.1} ms > {FRAME_BUDGET_MS} ms",
                    m.mode, m.p95_ms
                ));
            }
        }
        out
    }
}

/// How long something took to load until it was drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadResult {
    /// The file.
    pub what: String,
    /// Triangles and vertices it added.
    pub triangles: usize,
    /// Vertices it added.
    pub vertices: usize,
    /// Its phases in order, s (an import: `read`, `parse`, `weld` and
    /// `convert` = the reader's phases on the background thread; `add` =
    /// into the station on the window's thread; `draw` = the rest of the
    /// total, handing the part to the window's thread included, until the
    /// renderer held it).
    pub phases: Vec<(String, f64)>,
    /// From before the file was read to the first frame after the renderer
    /// held the mesh, s; `None` without a renderer.
    pub total_s: Option<f64>,
}

impl LoadResult {
    /// One line: total, phases, counts.
    #[must_use]
    pub fn line(&self) -> String {
        let phases: Vec<String> = self
            .phases
            .iter()
            .map(|(n, s)| format!("{n} {s:.3}"))
            .collect();
        let total = self.total_s.map_or_else(
            || "not drawn (no renderer)".to_owned(),
            |s| format!("{s:.3} s"),
        );
        format!(
            "{}: {total} ({}); {} triangles, {} vertices",
            self.what,
            phases.join(", "),
            self.triangles,
            self.vertices
        )
    }

    /// Why the load misses its budget (none: it passes).
    #[must_use]
    pub fn failure(&self) -> Option<String> {
        match self.total_s {
            None => Some("load time not measured (no renderer)".to_owned()),
            Some(s) if s >= LOAD_BUDGET_S => Some(format!("load {s:.2} s >= {LOAD_BUDGET_S} s")),
            Some(_) => None,
        }
    }
}

/// The budget of a station load (docs/quality.md: "Station load under
/// 1 s."), s. It is a quality budget, not an acceptance box: the perf
/// check prints its verdict per station beside the glTF verdict, and the
/// exit code stays the glTF run's.
pub const STATION_LOAD_BUDGET_S: f64 = 1.0;

impl LoadResult {
    /// A station load as the archive timed it (`read`, `parse`, `meshes`,
    /// `build`, `cell`), not drawn yet; the window adds `swap` (putting the
    /// station in its place) and `upload` (until the renderer held every
    /// mesh) when it has drawn it. Triangles and vertices of every mesh the
    /// station's objects use, each mesh once (the robot's links included).
    #[must_use]
    pub fn station(
        path: &std::path::Path,
        timing: &crate::archive::LoadTiming,
        state: &crate::state::AppState,
    ) -> Self {
        let station = &state.station;
        let meshes: std::collections::BTreeSet<usize> = station
            .objects()
            .iter()
            .filter_map(|o| o.mesh)
            .map(|m| m.0)
            .collect();
        let (mut triangles, mut vertices) = (0, 0);
        for m in meshes {
            if let Some(mesh) = station.mesh(station_model::scene::MeshId(m)) {
                triangles += mesh.triangle_count();
                vertices += mesh.positions().len();
            }
        }
        Self {
            what: path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            ),
            triangles,
            vertices,
            phases: timing
                .phases()
                .iter()
                .map(|(n, d)| ((*n).to_owned(), d.as_secs_f64()))
                .collect(),
            total_s: None,
        }
    }

    /// Why a station load misses its budget of [`STATION_LOAD_BUDGET_S`]
    /// (none: it passes).
    #[must_use]
    pub fn station_failure(&self) -> Option<String> {
        match self.total_s {
            None => Some("load time not measured (no renderer)".to_owned()),
            Some(s) if s >= STATION_LOAD_BUDGET_S => Some(format!(
                "station {}: load {s:.2} s >= {STATION_LOAD_BUDGET_S} s",
                self.what
            )),
            Some(_) => None,
        }
    }

    /// The perf check's line for a station: `station <name>: load X s
    /// (phases) - pass|miss`.
    #[must_use]
    pub fn station_line(&self) -> String {
        let verdict = if self.station_failure().is_none() {
            "pass"
        } else {
            "miss"
        };
        format!(
            "station {} - {verdict} (budget < {STATION_LOAD_BUDGET_S} s)",
            self.line()
        )
    }
}

/// A station the perf check opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SampleStation {
    /// What it holds, in a word or two.
    pub name: String,
    /// Its `.ostation` file.
    pub path: PathBuf,
}

/// The sample stations, written into a folder of their own that is removed
/// with the set (when it is dropped).
#[derive(Debug)]
pub struct SampleSet {
    dir: PathBuf,
    /// The stations, in the order they are opened.
    pub stations: Vec<SampleStation>,
}

impl SampleSet {
    /// The folder they are in.
    #[must_use]
    pub fn dir(&self) -> &std::path::Path {
        &self.dir
    }
}

impl Drop for SampleSet {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The most triangles the `demo with torus` sample station is asked for,
/// whatever `--triangles` says: the station is generated, saved and read
/// back on the window's thread, and its text grows by about 48 MB per
/// million triangles (the M2-b6 notes), so a 20M torus (the glTF half's
/// limit) would make a file near the 1 GiB read limit
/// ([`crate::archive::MAX_LOAD_BYTES`])
/// and a JSON tree several times larger. 1M is the brief's big station.
pub const STATION_TORUS_MAX_TRIANGLES: u64 = 1_000_000;
// Within what `--triangles` accepts.
const _: () = assert!(
    STATION_TORUS_MAX_TRIANGLES >= TRIANGLES_MIN && STATION_TORUS_MAX_TRIANGLES < TRIANGLES_MAX
);

/// The triangles the `demo with torus` station is asked for when the check
/// is asked for `asked`: the same, up to [`STATION_TORUS_MAX_TRIANGLES`]
/// (its station line says what it got).
#[must_use]
pub fn station_torus_triangles(asked: u64) -> u64 {
    asked.min(STATION_TORUS_MAX_TRIANGLES)
}

/// Write the stations the perf check opens into `dir` (made empty first;
/// removed when the set is dropped), all generated, nothing private:
///
/// - `demo`: the demo station;
/// - `demo with backup`: the demo station linked to the synthetic sample
///   backup (`--sample-cell`'s, written beside it), so the load reopens and
///   builds a backup;
/// - `demo with torus`: the demo station plus the generated indexed torus
///   of at least `triangles` triangles (`perf.model`'s), at most
///   [`STATION_TORUS_MAX_TRIANGLES`] asked for ([`station_torus_triangles`]),
///   imported as the window imports a part.
///
/// The north-star stations join this list when the app has them (they do
/// not exist yet).
///
/// # Errors
/// A sentence naming what could not be written or built.
pub fn sample_stations(dir: &std::path::Path, triangles: u64) -> Result<SampleSet, String> {
    let triangles = station_torus_triangles(triangles);
    use crate::archive::save_text;
    use crate::state::AppState;
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    // From here the folder goes when the set goes, also on an error.
    let mut set = SampleSet {
        dir: dir.to_path_buf(),
        stations: Vec::new(),
    };
    let save = |set: &mut SampleSet, name: &str, file: &str, state: &AppState| {
        let path = dir.join(file);
        let text = save_text(state).map_err(|e| format!("cannot save the {name} station: {e}"))?;
        std::fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        set.stations.push(SampleStation {
            name: name.to_owned(),
            path,
        });
        Ok::<(), String>(())
    };
    save(&mut set, "demo", "demo.ostation", &AppState::demo())?;

    let backup = dir.join("sample-cell");
    crate::imported::write_sample_backup(&backup)
        .map_err(|e| format!("cannot write the sample backup: {e}"))?;
    let mut linked = AppState::demo();
    linked.cell = Some(
        crate::imported::ImportedCell::open(&backup)
            .map_err(|e| format!("cannot open the sample backup: {e}"))?,
    );
    save(
        &mut set,
        "demo with backup",
        "demo-backup.ostation",
        &linked,
    )?;

    let n = station_model::gltf_sample::torus_n_for(triangles);
    let glb = dir.join("torus.glb");
    let bytes = station_model::gltf_sample::torus_glb(n, true)
        .map_err(|e| format!("cannot generate the torus: {e}"))?;
    std::fs::write(&glb, bytes).map_err(|e| format!("cannot write {}: {e}", glb.display()))?;
    let mut big = AppState::demo();
    let read = crate::state::read_part(&glb).map_err(|e| format!("cannot read the torus: {e}"))?;
    big.add_read_part(&glb, read, crate::state::ImportAs::Parts)
        .map_err(|e| format!("cannot add the torus: {e}"))?;
    let _ = std::fs::remove_file(&glb);
    save(&mut set, "demo with torus", "demo-torus.ostation", &big)?;
    Ok(set)
}

/// How long a pick took.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PickTime {
    /// ms.
    pub ms: f64,
    /// What it was for (hover, orbit pivot).
    pub what: &'static str,
}

/// What was measured in this run of OpenStation (`perf.report`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PerfResults {
    /// The last part imported, until it was drawn.
    pub last_import: Option<LoadResult>,
    /// The last station opened: by the window until it was drawn (its
    /// phases with `swap` and `upload`), by `open` without a window until
    /// it was built ([`LoadResult::station`]).
    pub last_station_load: Option<LoadResult>,
    /// The last pick in the 3D view.
    pub last_pick: Option<PickTime>,
    /// The last orbit.
    pub last_orbit: Option<OrbitResult>,
}

impl PerfResults {
    /// `perf.report`'s rows (none when nothing was measured).
    #[must_use]
    pub fn report_rows(&self) -> Vec<String> {
        let mut rows = Vec::new();
        if let Some(l) = &self.last_import {
            rows.push(format!("last import: {}", l.line()));
        }
        if let Some(l) = &self.last_station_load {
            rows.push(format!("last station load: {}", l.line()));
        }
        if let Some(p) = &self.last_pick {
            rows.push(format!("last pick ({}): {:.2} ms", p.what, p.ms));
        }
        if let Some(o) = &self.last_orbit {
            rows.push("last orbit:".to_owned());
            rows.extend(summary_lines(o, None).into_iter().map(|l| format!("  {l}")));
        }
        rows
    }
}

/// A window run `perf.orbit` asked for (`AppAutomation::perf_request`).
#[derive(Debug, Clone, PartialEq)]
pub enum PerfRequest {
    /// Orbit the 3D view in each mode with vsync off.
    Orbit {
        /// Seconds counted per mode (and for the floor).
        seconds: f64,
        /// [`ORBIT_MODES`] words, in order.
        modes: Vec<String>,
        /// Where to write the JSON summary.
        out: Option<PathBuf>,
    },
}

/// What `--perf-check` runs: the generated torus's size and kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckSpec {
    /// Triangles asked for (the torus has at least as many).
    pub triangles: u64,
    /// Indexed (one vertex per grid point) or three vertices per triangle.
    pub indexed: bool,
    /// Where to write the JSON summary.
    pub out: Option<PathBuf>,
}

impl Default for CheckSpec {
    fn default() -> Self {
        Self {
            triangles: 1_000_000,
            indexed: true,
            out: None,
        }
    }
}

/// What a `--perf-check` run found: lines to print and the verdict.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckOutcome {
    /// The summary, one line each.
    pub lines: Vec<String>,
    /// Every figure within its budget.
    pub passed: bool,
}

static CHECK_OUTCOME: Mutex<Option<CheckOutcome>> = Mutex::new(None);

/// Keep what the check found for `main` (it prints after the window closed).
pub fn set_check_outcome(outcome: CheckOutcome) {
    if let Ok(mut slot) = CHECK_OUTCOME.lock() {
        *slot = Some(outcome);
    }
}

/// What the check found, once.
#[must_use]
pub fn take_check_outcome() -> Option<CheckOutcome> {
    CHECK_OUTCOME.lock().ok().and_then(|mut slot| slot.take())
}

/// Why the orbit and the load (when given) do not pass (empty: pass).
#[must_use]
pub fn failures(orbit: &OrbitResult, load: Option<&LoadResult>) -> Vec<String> {
    let mut out: Vec<String> = load.and_then(LoadResult::failure).into_iter().collect();
    out.extend(orbit.failures());
    out
}

fn mode_line(m: &ModeResult) -> String {
    let verdict = if m.mode == FLOOR {
        if capped_floor(m.p50_ms) {
            "capped"
        } else {
            "not capped"
        }
    } else if m.frames > 0 && m.p95_ms <= FRAME_BUDGET_MS {
        "pass"
    } else {
        "miss"
    };
    let cpu = m
        .cpu_p50_ms
        .map_or_else(String::new, |c| format!("  cpu p50 {c:.1}"));
    format!(
        "{:<13} frames {:>5}  p50 {:.1}  p95 {:.1}  p99 {:.1}  max {:.1} ms  fps(p50) {:.0}  \
         over {FRAME_BUDGET_MS} ms: {}  ui p50 {:.1}{cpu} - {verdict}",
        m.mode,
        m.frames,
        m.p50_ms,
        m.p95_ms,
        m.p99_ms,
        m.max_ms,
        m.fps_p50,
        m.over_budget,
        m.ui_p50_ms
    )
}

/// The summary, one line each: what it ran on, the load (when given), the
/// floor, each mode, the verdict.
#[must_use]
pub fn summary_lines(orbit: &OrbitResult, load: Option<&LoadResult>) -> Vec<String> {
    let c = &orbit.context;
    let adapter = c.adapter.as_ref().map_or_else(
        || "no wgpu adapter".to_owned(),
        |a| {
            format!(
                "adapter {} ({}, {}, driver {})",
                a.name, a.backend, a.device_type, a.driver
            )
        },
    );
    let present = c.present_mode.as_deref().map_or_else(
        || "present mode not controllable".to_owned(),
        |p| format!("present mode {p} (requested)"),
    );
    let mut out = vec![
        format!(
            "{} build | {adapter} | {present} | window {:.0}x{:.0}",
            if c.optimized { "optimized" } else { "debug" },
            c.window[0],
            c.window[1]
        ),
        format!("scene: {} triangles, {} vertices", c.triangles, c.vertices),
    ];
    if let Some(l) = load {
        let verdict = if l.failure().is_none() {
            "pass"
        } else {
            "miss"
        };
        out.push(format!(
            "load {} - {verdict} (budget < {LOAD_BUDGET_S} s)",
            l.line()
        ));
    }
    if let Some(f) = &orbit.floor {
        out.push(mode_line(f));
    }
    out.extend(orbit.modes.iter().map(mode_line));
    let failed = failures(orbit, load);
    out.push(if failed.is_empty() {
        "PASS".to_owned()
    } else {
        format!("FAIL - {}", failed.join("; "))
    });
    out
}

fn mode_json(m: &ModeResult) -> serde_json::Value {
    serde_json::json!({
        "mode": m.mode,
        "frames": m.frames,
        "p50_ms": m.p50_ms,
        "p95_ms": m.p95_ms,
        "p99_ms": m.p99_ms,
        "max_ms": m.max_ms,
        "fps_p50": m.fps_p50,
        "over_budget": m.over_budget,
        "cpu_p50_ms": m.cpu_p50_ms,
        "ui_p50_ms": m.ui_p50_ms,
    })
}

/// The summary as JSON (`perf.orbit out=`).
#[must_use]
pub fn summary_json(orbit: &OrbitResult, load: Option<&LoadResult>) -> String {
    serde_json::to_string_pretty(&summary_value(orbit, load)).unwrap_or_default()
}

fn load_json(l: &LoadResult) -> serde_json::Value {
    serde_json::json!({
        "what": l.what,
        "triangles": l.triangles,
        "vertices": l.vertices,
        "total_s": l.total_s,
        "phases": l.phases.iter().map(|(n, s)| serde_json::json!({"phase": n, "s": s})).collect::<Vec<_>>(),
    })
}

/// The `--perf-check` summary as JSON (`--perf-out`): [`summary_json`]'s
/// figures and each sample station's load with its own verdict
/// (`"stations"`, budget [`STATION_LOAD_BUDGET_S`]); `"pass"` stays the
/// glTF run's.
#[must_use]
pub fn check_json(
    orbit: &OrbitResult,
    load: Option<&LoadResult>,
    stations: &[LoadResult],
) -> String {
    let mut value = summary_value(orbit, load);
    if let Some(map) = value.as_object_mut() {
        let list: Vec<serde_json::Value> = stations
            .iter()
            .map(|s| {
                let mut v = load_json(s);
                if let Some(m) = v.as_object_mut() {
                    m.insert(
                        "pass".to_owned(),
                        serde_json::Value::Bool(s.station_failure().is_none()),
                    );
                }
                v
            })
            .collect();
        map.insert("stations".to_owned(), serde_json::Value::Array(list));
        map.insert(
            "station_budget_s".to_owned(),
            serde_json::json!(STATION_LOAD_BUDGET_S),
        );
    }
    serde_json::to_string_pretty(&value).unwrap_or_default()
}

fn summary_value(orbit: &OrbitResult, load: Option<&LoadResult>) -> serde_json::Value {
    let c = &orbit.context;
    let failed = failures(orbit, load);
    serde_json::json!({
        "context": {
            "present_mode": c.present_mode.as_deref().unwrap_or("not controllable"),
            "adapter": c.adapter.as_ref().map(|a| serde_json::json!({
                "name": a.name,
                "backend": a.backend,
                "device_type": a.device_type,
                "driver": a.driver,
            })),
            "window": c.window,
            "optimized": c.optimized,
            "triangles": c.triangles,
            "vertices": c.vertices,
        },
        "load": load.map(load_json),
        "floor": orbit.floor.as_ref().map(mode_json),
        "capped": orbit.capped(),
        "modes": orbit.modes.iter().map(mode_json).collect::<Vec<_>>(),
        "cancelled": orbit.cancelled,
        "budgets": { "frame_p95_ms": FRAME_BUDGET_MS, "load_s": LOAD_BUDGET_S },
        "pass": failed.is_empty(),
        "failures": failed,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn spans_cost_nothing_and_record_nothing_when_off() {
        assert!(!on() || LOG.get().is_some());
        let s = span("x");
        assert!(s.start.is_none() || on());
        drop(s);
        frame_end(1, Duration::from_millis(1));
    }

    #[test]
    fn a_perf_log_line_holds_no_registered_secret() {
        use ai_core::secrets::Redactor;
        let planted = "osk-perf-log-3c9e1a7b5d2f-planted";
        assert_eq!(Redactor::scrub(planted), planted, "registered before");
        Redactor::register(planted);
        let mut out = Vec::new();
        write_line(&mut out, &format!("load {planted}.glb: 12.0 ms")).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "load ••••.glb: 12.0 ms\n");
    }

    #[test]
    fn percentiles_of_known_series() {
        let v: Vec<f32> = (1..=100).map(|x| x as f32).collect();
        assert_eq!(percentile(&v, 50.0), 50.0);
        assert_eq!(percentile(&v, 95.0), 95.0);
        assert_eq!(percentile(&v, 99.0), 99.0);
        assert_eq!(percentile(&v, 100.0), 100.0);
        assert_eq!(percentile(&v, 0.0), 1.0);
        assert_eq!(percentile(&[], 50.0), 0.0);
        // Nearest rank on a short series: 4 values, p50 is the 2nd.
        assert_eq!(percentile(&[1.0, 2.0, 3.0, 4.0], 50.0), 2.0);
        assert_eq!(percentile(&[1.0, 2.0, 3.0, 4.0], 95.0), 4.0);
        // The summary sorts first: shuffled input, same figures.
        let mut stats = FrameStats::default();
        for x in (1..=100).rev() {
            stats.push(x as f32, None, 1.0);
        }
        let m = stats.summary("shaded");
        assert_eq!(
            (m.frames, m.p50_ms, m.p95_ms, m.p99_ms, m.max_ms),
            (100, 50.0, 95.0, 99.0, 100.0)
        );
        assert_eq!(m.fps_p50, 20.0);
        // 17..=100 are over 16.7 ms.
        assert_eq!(m.over_budget, 84);
        assert_eq!(m.cpu_p50_ms, None);
    }

    fn orbit(floor_ms: f32, p95s: &[(&str, f32)], present: bool) -> OrbitResult {
        let series = |ms: f32| {
            let mut s = FrameStats::default();
            for _ in 0..20 {
                s.push(ms, Some(ms / 2.0), ms / 3.0);
            }
            s
        };
        OrbitResult {
            context: OrbitContext {
                present_mode: present.then(|| "AutoNoVsync".to_owned()),
                adapter: Some(Adapter {
                    name: "Test adapter".to_owned(),
                    backend: "Vulkan".to_owned(),
                    device_type: "DiscreteGpu".to_owned(),
                    driver: "1.0".to_owned(),
                }),
                window: [1280.0, 800.0],
                optimized: true,
                triangles: 1_002_528,
                vertices: 501_264,
            },
            floor: Some(series(floor_ms).summary(FLOOR)),
            modes: p95s.iter().map(|(m, ms)| series(*ms).summary(m)).collect(),
            cancelled: false,
        }
    }

    #[test]
    fn stats_json_has_every_mode_and_the_context() {
        let all: Vec<(&str, f32)> = ORBIT_MODES.iter().map(|m| (*m, 4.0)).collect();
        let o = orbit(2.0, &all, true);
        let load = LoadResult {
            what: "torus.glb".to_owned(),
            triangles: 1_002_528,
            vertices: 501_264,
            phases: vec![
                ("read".to_owned(), 0.4),
                ("add".to_owned(), 0.1),
                ("draw".to_owned(), 0.3),
            ],
            total_s: Some(0.8),
        };
        let v: serde_json::Value = serde_json::from_str(&summary_json(&o, Some(&load))).unwrap();
        let modes: Vec<&str> = v["modes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["mode"].as_str().unwrap())
            .collect();
        assert_eq!(modes, ORBIT_MODES);
        assert_eq!(v["modes"][0]["p95_ms"], 4.0);
        assert_eq!(v["floor"]["mode"], FLOOR);
        let c = &v["context"];
        assert_eq!(c["present_mode"], "AutoNoVsync");
        assert_eq!(c["adapter"]["name"], "Test adapter");
        assert_eq!(c["adapter"]["backend"], "Vulkan");
        assert_eq!(c["window"][0], 1280.0);
        assert_eq!(c["optimized"], true);
        assert_eq!(c["triangles"], 1_002_528);
        assert_eq!(c["vertices"], 501_264);
        assert_eq!(v["load"]["total_s"], 0.8);
        assert_eq!(v["load"]["phases"][2]["phase"], "draw");
        assert_eq!(v["pass"], true);
        assert_eq!(v["capped"], false);
        let lines = summary_lines(&o, Some(&load));
        assert_eq!(lines.last().map(String::as_str), Some("PASS"));
        assert!(
            lines.iter().any(|l| l.starts_with("wireframe")),
            "{lines:#?}"
        );

        // A slow mode and a missing surface fail, each named.
        let o = orbit(2.0, &[("shaded", 4.0), ("wireframe", 21.0)], false);
        let failed = failures(&o, Some(&load));
        assert_eq!(failed.len(), 2, "{failed:?}");
        assert!(failed[0].starts_with("present mode not controllable"));
        assert_eq!(failed[1], "wireframe p95 21.0 ms > 16.7 ms");
        let v: serde_json::Value = serde_json::from_str(&summary_json(&o, None)).unwrap();
        assert_eq!(v["pass"], false);
        assert_eq!(v["context"]["present_mode"], "not controllable");
        // A load of 5 s or more misses.
        let slow = LoadResult {
            total_s: Some(5.0),
            ..load
        };
        assert_eq!(slow.failure().as_deref(), Some("load 5.00 s >= 5 s"));
    }

    #[test]
    fn capped_floor_is_detected() {
        assert!(capped_floor(31.0));
        assert!(capped_floor(16.7));
        assert!(capped_floor(33.3));
        assert!(!capped_floor(5.0));
        assert!(!capped_floor(24.0));
        // A capped floor fails the orbit even when every mode is fast.
        let o = orbit(16.6, &[("shaded", 16.6)], true);
        assert!(o.capped());
        assert!(o.failures()[0].starts_with("capped"), "{:?}", o.failures());
        assert!(!orbit(3.0, &[("shaded", 4.0)], true).capped());
    }

    /// The torus station follows `--triangles` up to its limit and stays
    /// there for the glTF half's larger sizes (a 20M station would be a file
    /// near the 1 GiB read limit, built on the window's thread).
    #[test]
    fn the_torus_station_is_capped_whatever_the_check_is_asked_for() {
        assert_eq!(station_torus_triangles(20_000), 20_000);
        assert_eq!(station_torus_triangles(1_000_000), 1_000_000);
        assert_eq!(station_torus_triangles(1_000_001), 1_000_000);
        assert_eq!(station_torus_triangles(TRIANGLES_MAX), 1_000_000);
    }

    /// M2-b6: the three sample stations are written, each opens, the
    /// linked one reopens its backup (a cell phase), the big one holds the
    /// generated torus exactly (n = 100 for 20 000 triangles), and the
    /// folder goes with the set.
    #[test]
    fn sample_stations_are_generated_and_load() {
        let dir = std::env::temp_dir().join(format!(
            "openstation-perf-samples-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let set = sample_stations(&dir, 20_000).unwrap();
        assert_eq!(set.dir(), dir.as_path());
        let names: Vec<&str> = set.stations.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["demo", "demo with backup", "demo with torus"]);
        let demo = crate::state::AppState::demo();
        let demo_triangles: usize = demo
            .station
            .objects()
            .iter()
            .filter_map(|o| o.mesh)
            .collect::<std::collections::BTreeSet<_>>()
            .iter()
            .filter_map(|&m| demo.station.mesh(m))
            .map(station_model::mesh::Mesh::triangle_count)
            .sum();
        // Nothing is left beside the stations and the linked backup (the
        // glb the torus was read from is gone).
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "demo-backup.ostation",
                "demo-torus.ostation",
                "demo.ostation",
                "sample-cell"
            ]
        );
        assert_eq!(station_model::gltf_sample::torus_n_for(20_000), 100);
        let (t, v) = station_model::gltf_sample::torus_counts(100);
        assert_eq!((t, v), (20_000, 10_000));
        for (i, s) in set.stations.iter().enumerate() {
            let (state, timing) = crate::archive::load_file_timed(&s.path);
            let state = state.unwrap_or_else(|e| panic!("{}: {e}", s.name));
            assert!(
                state.load_notes.is_empty(),
                "{}: {:?}",
                s.name,
                state.load_notes
            );
            let load = LoadResult::station(&s.path, &timing, &state);
            assert_eq!(load.what, s.path.file_name().unwrap().to_string_lossy());
            assert_eq!(load.total_s, None);
            match i {
                0 => {
                    assert!(state.cell.is_none());
                    assert_eq!(timing.cell, Duration::ZERO);
                    assert_eq!(load.triangles, demo_triangles);
                }
                1 => {
                    assert!(state.cell.is_some());
                    assert!(timing.cell > Duration::ZERO);
                    assert_eq!(load.triangles, demo_triangles);
                }
                _ => {
                    assert!(state.cell.is_none());
                    let id = state.object_by_name("torus").unwrap();
                    let mesh = state.station.object(id).and_then(|o| o.mesh).unwrap();
                    let mesh = state.station.mesh(mesh).unwrap();
                    assert_eq!(
                        (mesh.triangle_count(), mesh.positions().len()),
                        (t as usize, v as usize)
                    );
                    assert_eq!(load.triangles, demo_triangles + t as usize);
                }
            }
        }
        drop(set);
        assert!(!dir.exists(), "the folder goes with the set");
    }

    /// A station's verdict: under 1 s passes, 1 s or more misses, not drawn
    /// is not a measurement; the line names the station and its phases.
    #[test]
    fn a_station_load_has_its_own_budget_and_line() {
        let load = |total: Option<f64>| LoadResult {
            what: "big.ostation".to_owned(),
            triangles: 12,
            vertices: 8,
            phases: vec![("read".to_owned(), 0.25), ("upload".to_owned(), 0.5)],
            total_s: total,
        };
        assert_eq!(load(Some(0.75)).station_failure(), None);
        assert_eq!(
            load(Some(0.75)).station_line(),
            "station big.ostation: 0.750 s (read 0.250, upload 0.500); 12 triangles, 8 vertices \
             - pass (budget < 1 s)"
        );
        assert_eq!(
            load(Some(1.0)).station_failure().as_deref(),
            Some("station big.ostation: load 1.00 s >= 1 s")
        );
        assert!(
            load(Some(1.0))
                .station_line()
                .ends_with("- miss (budget < 1 s)")
        );
        assert!(load(None).station_failure().is_some());
        // The glTF budget is another: 1.0 s passes there.
        assert_eq!(load(Some(1.0)).failure(), None);
    }

    #[test]
    fn the_check_json_lists_each_station_with_its_verdict() {
        let all: Vec<(&str, f32)> = ORBIT_MODES.iter().map(|m| (*m, 4.0)).collect();
        let o = orbit(2.0, &all, true);
        let station = |what: &str, total: f64| LoadResult {
            what: what.to_owned(),
            triangles: 1,
            vertices: 3,
            phases: vec![("read".to_owned(), total)],
            total_s: Some(total),
        };
        let stations = [station("demo.ostation", 0.5), station("big.ostation", 1.5)];
        let v: serde_json::Value = serde_json::from_str(&check_json(&o, None, &stations)).unwrap();
        assert_eq!(v["stations"][0]["what"], "demo.ostation");
        assert_eq!(v["stations"][0]["pass"], true);
        assert_eq!(v["stations"][1]["total_s"], 1.5);
        assert_eq!(v["stations"][1]["pass"], false);
        assert_eq!(v["station_budget_s"], 1.0);
        // The verdict of the glTF run is its own.
        assert_eq!(v["pass"], true);
        assert_eq!(v["modes"].as_array().unwrap().len(), ORBIT_MODES.len());
    }

    #[test]
    fn the_check_outcome_is_taken_once() {
        set_check_outcome(CheckOutcome {
            lines: vec!["PASS".to_owned()],
            passed: true,
        });
        assert_eq!(take_check_outcome().map(|o| o.passed), Some(true));
        assert_eq!(take_check_outcome(), None);
    }
}
