//! The simulation manager (Simulation tab, station and backup alike): every
//! run being computed and every run computed — pause, resume and stop each
//! one or all of them, play an earlier run again, remove it — and the tool
//! trace in the 3D view: what stays of it (Edit ▸ Preferences ▸ Trace:
//! the whole path, a fading tail, or everything until Clear trace).
//!
//! One run plays at a time (there is one robot): the one playing is the
//! "active" run (`automation.last_sim`, `play_t`, `playing`); the others
//! wait in `parked` with their own position and rate. Backup runs are
//! computed on threads, several at once, each showing the robot time it has
//! reached; Stop ends a computation at its next instruction (the virtual
//! controller's stop flag), its result is dropped.

use super::OpenStationApp;
use super::kit;
use super::shell::fill;
use crate::api::Call;
use crate::hook::Playback;
use crate::i18n::{Text, WorkText as W, tr, tw};
use crate::imported::RunInsights;
use crate::program::Simulation;
use crate::render::geometry::{self, LineVertex};
use crate::settings::TraceMode;
use crate::state::AppState;
use eframe::egui;
use glam::{DVec3, Vec3};
use station_model::scene::Pose;

/// Runs kept besides the one playing (the oldest go first).
pub(super) const MAX_PARKED: usize = 6;
/// Backup runs computed at once.
pub(super) const MAX_JOBS: usize = 3;
/// Segments of earlier runs' traces kept (Until cleared; the oldest go).
const MAX_KEPT_SEGMENTS: usize = 400_000;
/// Trace points closer than this to the last drawn one are skipped (mm):
/// an hour-long production run samples far more often than the eye sees.
const TRACE_STEP_MM: f64 = 2.0;

/// A run waiting to be played again.
#[derive(Debug, Clone)]
pub(super) struct ParkedRun {
    pub id: u64,
    pub label: String,
    pub sim: Simulation,
    /// A backup run's insights (program pointer, statistics).
    pub insights: Option<RunInsights>,
    pub play_t: f64,
    pub rate: f64,
    /// Computed while another run played: not watched yet.
    pub fresh: bool,
}

/// The manager's state.
#[derive(Debug, Default)]
pub(super) struct SimManager {
    next_id: u64,
    /// The run playing (`automation.last_sim`): its id and name.
    pub active: Option<(u64, String)>,
    /// The other runs, newest first.
    pub parked: Vec<ParkedRun>,
    /// Earlier runs' traces (world segments), kept until Clear trace.
    pub kept: Vec<[Vec3; 2]>,
    /// The playing run's trace is drawn from this time on (Clear trace).
    pub from_t: f64,
    /// Computations abandoned with Stop that are still ending.
    pub abandoned: Vec<super::cell::JobHandle>,
}

impl SimManager {
    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
}

/// What a Run panel's playback row (Play/Pause and the slider) asked for in
/// this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PlayRowAct {
    Nothing,
    /// Play or Pause was clicked.
    Toggle,
    /// The slider moved to `playback.t`; `done` once it is let go (or it
    /// was clicked or moved by a key).
    Scrub {
        done: bool,
    },
}

/// The playback row of a Run panel, the same for a station's run and an
/// opened backup's: Play/Pause and the slider over the run's `dur` seconds.
/// The slider writes `playback.t`; what follows is
/// [`OpenStationApp::do_play_row`]'s.
pub(super) fn play_row(ui: &mut egui::Ui, playback: &mut Playback, dur: f64) -> PlayRowAct {
    let mut act = PlayRowAct::Nothing;
    ui.horizontal(|ui| {
        let label = if playback.playing {
            tr(Text::ProgramPause)
        } else {
            tr(Text::ProgramPlay)
        };
        if ui.button(label).clicked() {
            act = PlayRowAct::Toggle;
        }
        let resp = ui.add(kit::slider(&mut playback.t, 0.0..=dur.max(1e-9)).show_value(false));
        if resp.drag_stopped() || (resp.changed() && !resp.dragged()) {
            act = PlayRowAct::Scrub { done: true };
        } else if resp.changed() {
            act = PlayRowAct::Scrub { done: false };
        }
    });
    act
}

/// One drawn piece of a run's trace: from, to (world), the fastest speed
/// in it (mm/s; `None` for a jump between tools), the time it ends (s).
pub(super) type TraceSeg = (Vec3, Vec3, Option<f64>, f64);

/// A run's trace as drawn pieces (world) and its peak speed.
pub(super) fn trace_segments(state: &AppState, sim: &Simulation) -> (Vec<TraceSeg>, f64) {
    let trace = &sim.report.tcp_trace;
    let Some(robot) = &state.robot else {
        return (Vec::new(), 0.0);
    };
    if trace.len() < 2 {
        return (Vec::new(), 0.0);
    }
    // Trace points are in the robot's base frame (virtual controller).
    let base = state
        .station
        .world_pose(robot.base)
        .unwrap_or(Pose::IDENTITY);
    let world = |p: DVec3| {
        let w = base.rotation * p + base.translation;
        Vec3::new(w.x as f32, w.y as f32, w.z as f32)
    };
    // Speed arriving at each sample: an imported cell's run knows which
    // steps are motion (a tool change is a jump, not a speed); otherwise
    // from consecutive samples.
    let speeds: Vec<Option<f64>> = match state.cell.as_ref().and_then(|c| c.insights.as_ref()) {
        Some(ins) if ins.tcp_speed.len() == trace.len() => ins.tcp_speed.clone(),
        _ => std::iter::once(None)
            .chain(trace.windows(2).map(|w| match w {
                [a, b] if b.t - a.t > 1e-9 => Some((b.pos - a.pos).length() / (b.t - a.t)),
                _ => None,
            }))
            .collect(),
    };
    let mut segments = Vec::new();
    let mut last = &trace[0];
    let mut fastest: Option<f64> = None;
    for (i, sample) in trace.iter().enumerate().skip(1) {
        if let Some(v) = speeds.get(i).copied().flatten() {
            fastest = Some(fastest.map_or(v, |f| f.max(v)));
        }
        let d = (sample.pos - last.pos).length();
        if d < TRACE_STEP_MM && i + 1 < trace.len() {
            continue;
        }
        segments.push((world(last.pos), world(sample.pos), fastest.take(), sample.t));
        last = sample;
    }
    let peak = speeds.iter().flatten().fold(0.0_f64, |a, b| a.max(*b));
    (segments, peak)
}

/// How the trace is drawn this frame.
#[derive(Debug, Clone, Copy)]
pub(super) struct TraceLook {
    pub mode: TraceMode,
    pub fade_s: f64,
    pub play_t: f64,
    pub from_t: f64,
    pub by_speed: bool,
    /// The colour a fading trace fades to (about the background).
    pub fade_to: [u8; 3],
}

/// Where the tool has been (the look's colour).
fn trace_done() -> [u8; 4] {
    crate::look::color(crate::look::Role::TraceDone)
}
/// Where the tool is still to go.
fn trace_ahead() -> [u8; 4] {
    crate::look::color(crate::look::Role::TraceAhead)
}
const TRACE_JUMP: [u8; 4] = [150, 150, 150, 255];
/// Earlier runs' kept traces: the trace's colour, a little darker.
fn trace_kept() -> [u8; 4] {
    let [r, g, b, a] = trace_done();
    let d = |v: u8| (f32::from(v) * 0.8) as u8;
    [d(r), d(g), d(b), a]
}

fn mix(a: [u8; 4], b: [u8; 3], k: f64) -> [u8; 4] {
    let k = k.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (f64::from(x) * (1.0 - k) + f64::from(y) * k).round() as u8;
    [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2]), 255]
}

/// Which pieces of a run's trace are drawn and in what colour.
#[must_use]
pub(super) fn trace_colors(
    segments: &[TraceSeg],
    peak: f64,
    look: &TraceLook,
    speed_color: impl Fn(f64) -> [u8; 4],
) -> Vec<(Vec3, Vec3, [u8; 4])> {
    let mut out = Vec::with_capacity(segments.len());
    for &(a, b, v, t) in segments {
        let done = t <= look.play_t;
        // Before Clear trace: gone.
        if t < look.from_t {
            continue;
        }
        let base = if look.by_speed && peak > 0.0 {
            v.map_or(TRACE_JUMP, |v| speed_color(v / peak))
        } else {
            trace_done()
        };
        let color = match look.mode {
            TraceMode::Stay => {
                if done {
                    base
                } else if look.by_speed && peak > 0.0 {
                    [base[0] / 2, base[1] / 2, base[2] / 2, 255]
                } else {
                    trace_ahead()
                }
            }
            // Only behind the tool: the last seconds, fading out.
            TraceMode::Fade => {
                let age = look.play_t - t;
                if !done || age > look.fade_s {
                    continue;
                }
                mix(base, look.fade_to, age / look.fade_s.max(1e-9))
            }
            // Only where the tool went.
            TraceMode::UntilCleared => {
                if !done {
                    continue;
                }
                base
            }
        };
        out.push((a, b, color));
    }
    out
}

impl OpenStationApp {
    /// How the trace is drawn now.
    pub(super) fn trace_look(&self) -> TraceLook {
        // Fade toward the 3D view's background (the middle of a gradient).
        let theme = self.settings.theme();
        let fade_to = if self.settings.gradient() {
            let (top, bottom) = super::keys::viewport_gradient(theme);
            let mid = |a: u8, b: u8| ((u16::from(a) + u16::from(b)) / 2) as u8;
            [
                mid(top.r(), bottom.r()),
                mid(top.g(), bottom.g()),
                mid(top.b(), bottom.b()),
            ]
        } else {
            let [r, g, b, _] = super::keys::viewport_background(theme);
            let c = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
            [c(r), c(g), c(b)]
        };
        TraceLook {
            mode: self.settings.trace(),
            fade_s: self.settings.trace_fade_s(),
            play_t: self.automation.playback.t,
            from_t: self.sims.from_t,
            by_speed: self.trace_by_speed,
            fade_to,
        }
    }

    /// Draw the playing run's trace and the traces kept from earlier runs.
    pub(super) fn push_traces(&self, lines: &mut Vec<LineVertex>) {
        let state = &self.automation.state;
        let look = self.trace_look();
        if look.mode == TraceMode::UntilCleared {
            let kept = trace_kept();
            for [a, b] in &self.sims.kept {
                geometry::push_segment(lines, *a, *b, kept, crate::look::Pen::Trace);
            }
        }
        let Some(sim) = &self.automation.last_sim else {
            return;
        };
        let (segments, peak) = trace_segments(state, sim);
        for (a, b, c) in trace_colors(&segments, peak, &look, super::speed_color) {
            geometry::push_segment(lines, a, b, c, crate::look::Pen::Trace);
        }
    }

    /// The playing run's travelled trace, kept (Until cleared) before the
    /// run goes away.
    fn keep_travelled_trace(&mut self) {
        if self.settings.trace() != TraceMode::UntilCleared {
            return;
        }
        let Some(sim) = &self.automation.last_sim else {
            return;
        };
        let (segments, _) = trace_segments(&self.automation.state, sim);
        let (from, to) = (self.sims.from_t, self.automation.playback.t);
        self.sims.kept.extend(
            segments
                .iter()
                .filter(|s| s.3 >= from && s.3 <= to)
                .map(|s| [s.0, s.1]),
        );
        let n = self.sims.kept.len();
        if n > MAX_KEPT_SEGMENTS {
            self.sims.kept.drain(..n - MAX_KEPT_SEGMENTS);
        }
    }

    /// Put the playing run aside (it can be played again from the list).
    fn park_active(&mut self, fresh: bool) {
        self.keep_travelled_trace();
        let insights = self
            .automation
            .state
            .cell
            .as_ref()
            .and_then(|c| c.insights.clone());
        if let (Some(sim), Some((id, label))) =
            (self.automation.last_sim.take(), self.sims.active.take())
        {
            self.sims.parked.insert(
                0,
                ParkedRun {
                    id,
                    label,
                    sim,
                    insights,
                    play_t: self.automation.playback.t,
                    rate: self.automation.playback.rate,
                    fresh,
                },
            );
            self.sims.parked.truncate(MAX_PARKED);
        }
        self.automation.last_sim = None;
        // The collision check belongs to the run put aside.
        self.automation.collisions = None;
        self.automation.playback.playing = false;
    }

    /// A finished run: it plays now (the one playing is put aside), or —
    /// when it was computed while another run plays — it waits in the list.
    pub(super) fn install_run(
        &mut self,
        label: String,
        sim: Simulation,
        insights: Option<RunInsights>,
        rate: f64,
        take_over: bool,
    ) {
        crate::diag::log_run(&label, &sim.report);
        let id = self.sims.new_id();
        if !take_over && self.automation.playback.playing && self.automation.last_sim.is_some() {
            self.sims.parked.insert(
                0,
                ParkedRun {
                    id,
                    label: label.clone(),
                    sim,
                    insights,
                    play_t: 0.0,
                    rate,
                    fresh: true,
                },
            );
            self.sims.parked.truncate(MAX_PARKED);
            self.status = fill(tw(W::SimRunWaiting), &[&label]);
            return;
        }
        self.park_active(false);
        if let (Some(cell), Some(ins)) = (self.automation.state.cell.as_mut(), insights) {
            cell.record_run(ins);
        }
        self.automation.playback.t = 0.0;
        self.automation.playback.rate = rate;
        self.sims.from_t = 0.0;
        self.automation.playback.playing = sim.report.trajectory.len() > 1;
        self.automation.last_sim = Some(sim);
        self.sims.active = Some((id, label));
    }

    /// Play a run from the list (the one playing is put aside).
    pub(super) fn activate_run(&mut self, id: u64) {
        let Some(k) = self.sims.parked.iter().position(|r| r.id == id) else {
            return;
        };
        let run = self.sims.parked.remove(k);
        self.park_active(false);
        if let (Some(cell), Some(ins)) = (self.automation.state.cell.as_mut(), run.insights) {
            cell.record_run(ins);
        }
        let end = run.sim.report.cycle_time_s;
        self.automation.playback.t = if run.play_t >= end { 0.0 } else { run.play_t };
        self.automation.playback.rate = run.rate;
        self.sims.from_t = 0.0;
        self.automation.playback.playing = run.sim.report.trajectory.len() > 1;
        self.automation.last_sim = Some(run.sim);
        self.sims.active = Some((run.id, run.label.clone()));
        self.apply_playback();
        self.status = fill(tw(W::StatusSimPlaying), &[&run.label]);
    }

    /// The run being shown goes away (a station edit makes it stale); its
    /// travelled trace stays when traces are kept until cleared.
    pub(super) fn drop_active_run(&mut self) {
        self.keep_travelled_trace();
        self.automation.last_sim = None;
        self.automation.collisions = None;
        self.sims.active = None;
        self.automation.playback.playing = false;
    }

    /// Everything forgotten (another station or backup was opened).
    pub(super) fn forget_runs(&mut self) {
        let abandoned = std::mem::take(&mut self.sims.abandoned);
        self.sims = SimManager {
            next_id: self.sims.next_id,
            abandoned,
            ..SimManager::default()
        };
    }

    /// Pause or resume the playing run, through the engine
    /// (`playback.pause` / `playback.play`, which starts again from the
    /// beginning at the end): Play/Pause, the Run panels' button and the
    /// Simulations card. Without a run the status bar says to simulate.
    pub(super) fn toggle_play(&mut self) {
        let name = if self.automation.playback.playing {
            "playback.pause"
        } else {
            "playback.play"
        };
        let _ = self.run_call(&Call::new(name));
    }

    /// Rewind (the shortcut): `playback.rewind`, paused at the run's start.
    pub(super) fn rewind_playback(&mut self) {
        let _ = self.run_call(&Call::new("playback.rewind"));
    }

    /// What a Run panel's playback row asked for ([`play_row`]).
    pub(super) fn do_play_row(&mut self, act: PlayRowAct) {
        match act {
            PlayRowAct::Nothing => {}
            PlayRowAct::Toggle => self.toggle_play(),
            // While the slider is dragged the robot follows it at once (the
            // same seek the command makes); where it is let go is one
            // `playback.seek`, so the Command line shows one line per scrub.
            PlayRowAct::Scrub { done: false } => {
                self.automation.playback.playing = false;
                self.apply_playback();
            }
            PlayRowAct::Scrub { done: true } => {
                let t = self.automation.playback.t;
                let call = Call::new("playback.seek").with("t", format!("{t}"));
                let _ = self.run_call(&call);
            }
        }
    }

    /// Stop the playing run: paused, back at its start.
    pub(super) fn stop_active(&mut self) {
        self.keep_travelled_trace();
        self.automation.playback.playing = false;
        self.automation.playback.t = 0.0;
        self.sims.from_t = 0.0;
        self.apply_playback();
    }

    /// Stop every computation (abandoned) and the run playing.
    pub(super) fn stop_all(&mut self) {
        let n = self.abandon_jobs();
        if self.automation.last_sim.is_some() {
            self.stop_active();
        }
        for r in &mut self.sims.parked {
            r.play_t = 0.0;
        }
        self.status = fill(tw(W::StatusSimStoppedAll), &[&n]);
    }

    /// Abandon every backup run being computed. Returns how many.
    pub(super) fn abandon_jobs(&mut self) -> usize {
        let jobs = self.cell_ui.take_jobs();
        let n = jobs.len();
        self.sims.abandoned.extend(jobs);
        n
    }

    /// Forget abandoned computations that have ended.
    pub(super) fn reap_abandoned(&mut self) {
        self.sims.abandoned.retain(|h| !h.is_finished());
    }

    /// Clear trace: what was drawn goes; the trace starts again from where
    /// the tool is (the whole run's path in Stay mode comes back with the
    /// next run).
    pub(super) fn clear_trace(&mut self) {
        self.sims.kept.clear();
        self.sims.from_t = match self.settings.trace() {
            TraceMode::Stay => f64::INFINITY,
            TraceMode::Fade | TraceMode::UntilCleared => self.automation.playback.t,
        };
        self.status = tw(W::StatusTraceCleared).to_owned();
    }

    /// The Simulations card: what is computing, the run playing, the runs
    /// kept, and the trace setting.
    #[allow(clippy::too_many_lines)]
    pub(super) fn sim_manager_card(&mut self, ui: &mut egui::Ui) {
        enum Act {
            Toggle,
            Stop,
            StopAll,
            PauseAll,
            Resume,
            Play(u64),
            Remove(u64),
            StopJob(usize),
            ClearTrace,
            Trace(TraceMode),
            Fade(f64),
            ClearList,
        }
        let mut act: Option<Act> = None;
        let jobs = self.cell_ui.job_list();
        let active = self
            .automation
            .last_sim
            .as_ref()
            .map(|s| (s.report.cycle_time_s, s.report.error.is_some()));
        let playing = self.automation.playback.playing;
        let play_t = self.automation.playback.t;
        let mode = self.settings.trace();
        let mut fade = self.settings.trace_fade_s();
        kit::card(ui, tw(W::SimManagerTitle), |ui| {
            // Everything at once.
            ui.horizontal_wrapped(|ui| {
                let any = !jobs.is_empty() || active.is_some();
                if ui
                    .add_enabled(playing, egui::Button::new(tw(W::SimPauseAll)))
                    .on_hover_text(tw(W::SimPauseAllTip))
                    .clicked()
                {
                    act = Some(Act::PauseAll);
                }
                if ui
                    .add_enabled(
                        !playing && active.is_some(),
                        egui::Button::new(tw(W::SimResume)),
                    )
                    .clicked()
                {
                    act = Some(Act::Resume);
                }
                if ui
                    .add_enabled(any, egui::Button::new(tw(W::SimStopAll)))
                    .on_hover_text(tw(W::SimStopAllTip))
                    .clicked()
                {
                    act = Some(Act::StopAll);
                }
            });
            if jobs.is_empty() && active.is_none() && self.sims.parked.is_empty() {
                ui.label(egui::RichText::new(tw(W::SimNone)).weak());
            }
            // Computing (backup runs on threads).
            for (k, (entry, secs, sim)) in jobs.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(fill(
                        tw(W::SimComputingAt),
                        &[entry, &format!("{secs:.1}"), &format!("{sim:.1}")],
                    ));
                    if ui
                        .small_button(tw(W::SimStop))
                        .on_hover_text(tw(W::SimStopJobTip))
                        .clicked()
                    {
                        act = Some(Act::StopJob(k));
                    }
                });
            }
            if !self.sims.abandoned.is_empty() {
                ui.label(
                    egui::RichText::new(fill(tw(W::SimAbandoned), &[&self.sims.abandoned.len()]))
                        .small()
                        .weak(),
                );
            }
            // The run playing.
            if let Some((end, failed)) = active {
                let label = self
                    .sims
                    .active
                    .as_ref()
                    .map_or_else(|| tw(W::SimRunUnnamed).to_owned(), |(_, l)| l.clone());
                ui.separator();
                ui.horizontal(|ui| {
                    let state = if playing {
                        tw(W::SimStatePlaying)
                    } else if play_t <= 0.0 {
                        tw(W::SimStateStopped)
                    } else if play_t >= end {
                        tw(W::SimStateDone)
                    } else {
                        tw(W::SimStatePaused)
                    };
                    let mut text = egui::RichText::new(&label).strong();
                    if failed {
                        text = text.color(ui.visuals().warn_fg_color);
                    }
                    ui.label(text);
                    ui.label(egui::RichText::new(state).small());
                });
                ui.horizontal(|ui| {
                    let toggle = if playing {
                        tw(W::SimPause)
                    } else {
                        tw(W::SimPlay)
                    };
                    if ui.small_button(toggle).clicked() {
                        act = Some(Act::Toggle);
                    }
                    if ui
                        .small_button(tw(W::SimStop))
                        .on_hover_text(tw(W::SimStopTip))
                        .clicked()
                    {
                        act = Some(Act::Stop);
                    }
                    let frac = if end > 0.0 {
                        (play_t / end).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    ui.add(
                        egui::ProgressBar::new(frac as f32)
                            .desired_width(120.0)
                            .text(format!("{play_t:.1} / {end:.1} s")),
                    );
                });
            }
            // The runs kept.
            if !self.sims.parked.is_empty() {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(tw(W::SimKept)).small().strong());
                    if ui.small_button(tw(W::SimClearList)).clicked() {
                        act = Some(Act::ClearList);
                    }
                });
                for r in &self.sims.parked {
                    ui.horizontal(|ui| {
                        if ui
                            .small_button(tw(W::SimPlay))
                            .on_hover_text(tw(W::SimPlayKeptTip))
                            .clicked()
                        {
                            act = Some(Act::Play(r.id));
                        }
                        if ui
                            .small_button("×")
                            .on_hover_text(tw(W::SimRemove))
                            .clicked()
                        {
                            act = Some(Act::Remove(r.id));
                        }
                        let mut text = egui::RichText::new(&r.label);
                        if r.fresh {
                            text = text.strong();
                        }
                        ui.label(text);
                        ui.label(
                            egui::RichText::new(fill(
                                tw(W::SimKeptLine),
                                &[
                                    &format!("{:.1}", r.sim.report.cycle_time_s),
                                    &format!("{:.1}", r.play_t),
                                ],
                            ))
                            .small()
                            .weak(),
                        );
                    });
                }
            }
            // The tool trace.
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label(tw(W::TraceLabel));
                for m in TraceMode::ALL {
                    if ui
                        .selectable_label(mode == m, trace_mode_label(m))
                        .on_hover_text(trace_mode_tip(m))
                        .clicked()
                        && mode != m
                    {
                        act = Some(Act::Trace(m));
                    }
                }
            });
            ui.horizontal(|ui| {
                if mode == TraceMode::Fade {
                    ui.label(tw(W::TraceFadeLabel));
                    if ui
                        .add(
                            crate::ui::kit::num(&mut fade)
                                .range(
                                    crate::settings::TRACE_FADE_RANGE.0
                                        ..=crate::settings::TRACE_FADE_RANGE.1,
                                )
                                .speed(0.1)
                                .max_decimals(1)
                                .suffix(" s"),
                        )
                        .changed()
                    {
                        act = Some(Act::Fade(fade));
                    }
                }
                if ui
                    .button(tw(W::TraceClear))
                    .on_hover_text(tw(W::TraceClearTip))
                    .clicked()
                {
                    act = Some(Act::ClearTrace);
                }
            });
        });
        let Some(act) = act else { return };
        match act {
            Act::Toggle => self.toggle_play(),
            Act::Stop => self.stop_active(),
            Act::StopAll => self.stop_all(),
            Act::PauseAll => {
                self.automation.playback.playing = false;
                self.status = tw(W::StatusSimPausedAll).to_owned();
            }
            Act::Resume => self.toggle_play(),
            Act::Play(id) => self.activate_run(id),
            Act::Remove(id) => self.sims.parked.retain(|r| r.id != id),
            Act::ClearList => self.sims.parked.clear(),
            Act::StopJob(k) => {
                if let Some(h) = self.cell_ui.take_job(k) {
                    self.sims.abandoned.push(h);
                    self.status = tw(W::StatusSimJobStopped).to_owned();
                }
            }
            Act::ClearTrace => self.clear_trace(),
            Act::Trace(m) => {
                if let Err(e) = self.settings.set_trace(m) {
                    self.status = e;
                }
                self.sims.from_t = 0.0;
            }
            Act::Fade(s) => {
                if let Err(e) = self.settings.set_trace_fade_s(s) {
                    self.status = e;
                }
            }
        }
    }
}

impl OpenStationApp {
    /// Verification screenshot (`--demo-menu simman`): the station's
    /// program run, then its first path (the first run waits in the list),
    /// played to its middle with the trace fading (in memory: smoke runs
    /// keep their preferences there), the Simulation tab shown.
    pub(super) fn demo_sim_manager(&mut self) {
        self.run_simulation();
        if !self.automation.state.program.paths.is_empty() {
            self.run_path_simulation(0);
        }
        let _ = self.settings.set_trace(TraceMode::Fade);
        let _ = self.settings.set_trace_fade_s(2.0);
        if let Some(end) = self
            .automation
            .last_sim
            .as_ref()
            .map(|s| s.report.cycle_time_s)
        {
            self.automation.playback.t = end * 0.6;
        }
        self.automation.playback.playing = false;
        self.apply_playback();
        self.station_tab = super::StationTab::Simulation;
        self.show_properties = true;
    }
}

/// A trace mode's name.
pub(super) fn trace_mode_label(m: TraceMode) -> &'static str {
    tw(match m {
        TraceMode::Stay => W::TraceStay,
        TraceMode::Fade => W::TraceFade,
        TraceMode::UntilCleared => W::TraceUntilCleared,
    })
}

/// What a trace mode does.
pub(super) fn trace_mode_tip(m: TraceMode) -> &'static str {
    tw(match m {
        TraceMode::Stay => W::TraceStayTip,
        TraceMode::Fade => W::TraceFadeTip,
        TraceMode::UntilCleared => W::TraceUntilClearedTip,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn segs() -> Vec<TraceSeg> {
        (1..=10)
            .map(|i| {
                let x = i as f32;
                (
                    Vec3::new(x - 1.0, 0.0, 0.0),
                    Vec3::new(x, 0.0, 0.0),
                    Some(100.0),
                    f64::from(i),
                )
            })
            .collect()
    }

    fn look(mode: TraceMode, play_t: f64, from_t: f64) -> TraceLook {
        TraceLook {
            mode,
            fade_s: 3.0,
            play_t,
            from_t,
            by_speed: false,
            fade_to: [0, 0, 0],
        }
    }

    #[test]
    fn the_trace_stays_fades_or_waits_for_clear() {
        let s = segs();
        let red = |_: f64| [255, 0, 0, 255];
        // Stay: the whole run, the part travelled bright.
        let stay = trace_colors(&s, 100.0, &look(TraceMode::Stay, 5.0, 0.0), red);
        assert_eq!(stay.len(), 10);
        assert_eq!(stay[4].2, trace_done());
        assert_eq!(stay[5].2, trace_ahead());
        // Fade: only the last 3 s behind the tool, darker as it ages.
        let fade = trace_colors(&s, 100.0, &look(TraceMode::Fade, 5.0, 0.0), red);
        assert_eq!(fade.len(), 4, "t = 2..=5 are within 3 s of t = 5");
        assert_eq!(fade.last().unwrap().2, trace_done());
        assert!(fade[0].2[0] < fade[3].2[0], "older is darker");
        // Until cleared: only where the tool went; Clear trace at t = 3
        // keeps what came after.
        let kept = trace_colors(&s, 100.0, &look(TraceMode::UntilCleared, 5.0, 0.0), red);
        assert_eq!(kept.len(), 5);
        let after = trace_colors(&s, 100.0, &look(TraceMode::UntilCleared, 5.0, 3.0), red);
        assert_eq!(after.len(), 3);
        // Stay cleared: nothing until the next run.
        let hidden = trace_colors(&s, 100.0, &look(TraceMode::Stay, 5.0, f64::INFINITY), red);
        assert!(hidden.is_empty());
        // Coloured by speed: the speed colour, halved ahead of the tool.
        let mut l = look(TraceMode::Stay, 5.0, 0.0);
        l.by_speed = true;
        let by = trace_colors(&s, 100.0, &l, red);
        assert_eq!(by[0].2, [255, 0, 0, 255]);
        assert_eq!(by[9].2, [127, 0, 0, 255]);
    }
}
