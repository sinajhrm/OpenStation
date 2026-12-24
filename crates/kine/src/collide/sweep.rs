//! Contact times along a run: conservative advancement between the run's
//! samples, exit times, chunks of a run and their merge.
//!
//! # The motion that is checked
//!
//! A run is a list of [`Sample`]s. Between two samples the joints move in
//! a straight line in joint space, which is exactly what playback shows.
//! Contact times are exact for that motion (within the tolerances below);
//! they do not depend on where the samples fall.
//!
//! # Conservative advancement
//!
//! Over one interval, with `u` from 0 to 1, no point of a body travels
//! further than `mu * (u2 - u1)` between `u1` and `u2`, where `mu` is the
//! scene's motion bound for the interval (see [`super::scene`]). If the
//! pair is `d` apart at `u`, it cannot be closer than `clearance` before
//! `u + (d - clearance) / mu`, so the check may jump there (Zhang, Redon,
//! Lee, Kim, "Continuous Collision Detection for Articulated Models using
//! Taylor Models and Temporal Culling", SIGGRAPH 2007, section 3.4). `d`
//! is always a lower bound of the distance (GJK's `lower_bound`, never its
//! upper bound), so the jump is safe. The pair enters when a tested `d`
//! is at most `clearance + tolerance`.
//!
//! The guarantee, for every event that is not marked
//! [`Event::approximate`]: the reported time is never later than the first
//! time the true distance falls to the clearance, and at the reported
//! time the distance is at most the clearance plus the tolerance (as far
//! as GJK's two bounds agree: to a millionth of the distance or better).
//!
//! What the method costs: a pair that closes much more slowly than its
//! motion bound allows (the tool creeping towards a part while the wrist
//! turns a lot, or sliding along a surface a fraction of a millimetre
//! away) needs many jumps. After 256 jumps in one interval the rest of
//! the interval is sampled instead; what is found that way is marked
//! approximate and counted in [`SweepReport::ca_fallbacks`].
//!
//! # Stretches
//!
//! After a pair entered, the in-contact rule (distance, or a piece inside
//! a closed part) is tested at the following samples. At the first clear
//! sample the exit is bisected, and advancement goes on from there: a pair
//! that comes in again is a new event, unless it is back within the exit
//! tolerance, which is the same stretch. What is not seen: a pair in
//! contact at two neighbouring samples that parted and met again in
//! between stays one stretch. A ninth stretch of one pair inside one
//! interval is not followed (counted in [`SweepReport::ca_fallbacks`]).
//!
//! With a clearance, a stretch begins when the pair comes within the
//! clearance. Whether the pair then touches, and when, is found by the
//! same advancement inside the stretch ([`Event::t_contact`]): a contact
//! between two samples is never taken for a near miss. Once a stretch
//! has touched, it is not searched for a touch again.
//!
//! # Samples that cannot be checked
//!
//! An interval with a sample that holds a value that is not a number is
//! skipped ([`SweepReport::invalid_intervals`]). Nothing is assumed
//! across it: a stretch that lasts up to the last sample before it ends
//! at that sample, where the pair is still within the clearance (the one
//! case in which [`Event::t_exit`] is not a time at which the pair is
//! clear), and a pair within the clearance at the first sample after it
//! begins a new event there. The sample before it is tested as a pose,
//! because no interval follows that would test it as its start.
//!
//! # Chunks
//!
//! [`CollisionScene::sweep_range`] checks a range of samples and
//! [`merge_chunks`] joins the results. What happens to a pair in one
//! interval depends only on that interval and on two things about the
//! interval's first sample: whether the pair is within the clearance
//! there, which is the in-contact rule at that sample, and whether its
//! stretch has touched before. A chunk cannot know the second for the
//! stretches it finds at its first sample, so it keeps both answers
//! ([`Chunk::continued`]) and the merge takes the one that applies. So a
//! run checked in several chunks (neighbours sharing one sample,
//! [`chunk_ranges`]) gives the same report as the run checked in one, and
//! the chunks may be checked on several threads.

use super::aabb::Aabb;
use super::scene::{
    BodyKey, CONTACT_TOL_MM, CollisionScene, Near, Other, Pair, Posed, sane_clearance,
};
use glam::DVec3;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

// ASSUMPTION: the numbers below and the defaults of `SweepOptions` are
// OpenStation's choices (the collision brief's values where it gives
// them). They go into `docs/decisions.md` with the collision assumptions.

/// Distance tests of one conservative-advancement walk before it gives up
/// and samples the rest of the interval (the event is then approximate).
const CA_MAX_STEPS: u32 = 256;
/// Equal steps the rest of an interval is sampled in after a walk gave up.
const FALLBACK_STEPS: u32 = 64;
/// How finely (in `u`) a sampled hit is bisected.
const FALLBACK_U_TOL: f64 = 1e-6;
/// The finest exit bisection, in `u`, whatever the interval's length.
const EXIT_U_TOL_MIN: f64 = 1e-6;
/// Stretches of one pair that are followed inside one interval. A pair
/// that comes in again after that many is left alone until the next
/// sample; the last event is marked approximate and the report counts it.
/// (A pair at the very limit could otherwise go in and out for as long
/// as the exit bisection can tell two times apart.)
const MAX_CYCLES: u32 = 8;
/// Margin (mm) of the box test that decides whether a pair needs a
/// distance test in an interval: far above the rounding of a moved box.
const BROAD_PAD_MM: f64 = 1e-6;

/// One sample of a run: the joints at a time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    /// Time (s).
    pub t: f64,
    /// Joint angles (rad), axes 1 to 6.
    pub joints: [f64; 6],
}

/// How a run is checked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SweepOptions {
    /// Report pairs that come closer than this (mm), as near misses when
    /// they do not touch. 0 reports contacts only. Negative or non-finite
    /// values are taken as 0.
    pub clearance_mm: f64,
    /// Bodies this close (mm) count as touching. Values that are not
    /// positive numbers are taken as the default; the smallest used is
    /// 1e-6.
    pub tol_mm: f64,
    /// How finely (s) the end of a contact is found. Values that are not
    /// positive numbers are taken as the default.
    pub exit_tol_s: f64,
    /// The most events a report keeps: the earliest ones.
    pub max_events: usize,
}

impl Default for SweepOptions {
    fn default() -> Self {
        Self {
            clearance_mm: 0.0,
            tol_mm: CONTACT_TOL_MM,
            exit_tol_s: 1e-4,
            max_events: 200,
        }
    }
}

/// One stretch during which a pair is closer than the clearance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Event {
    /// The smaller key of the pair.
    pub a: BodyKey,
    /// The larger key of the pair.
    pub b: BodyKey,
    /// When the pair comes within the clearance (s). Unless the event is
    /// [`Self::approximate`], never later than the first time the true
    /// distance falls to the clearance. With no clearance this is the
    /// contact time.
    pub t_enter: f64,
    /// When the pair is clear again (s), found to
    /// [`SweepOptions::exit_tol_s`]: at this time it is clear. `None`
    /// while it lasts to the end of what was checked. A stretch that
    /// lasts up to a sample that could not be checked ends at the sample
    /// before it, where the pair is still within the clearance (see
    /// [`SweepReport::invalid_intervals`]).
    pub t_exit: Option<f64>,
    /// When the pair first touches inside the stretch (s), never late
    /// like [`Self::t_enter`]. `None` for a near miss. Equal to
    /// `t_enter` when there is no clearance.
    pub t_contact: Option<f64>,
    /// Where (world, mm): at the contact, midway between the nearest
    /// points or a point of the piece inside the part; for a near miss,
    /// midway between the nearest points when the stretch began.
    pub point: DVec3,
    /// The smallest distance (mm) seen at the stretch's start, at the
    /// contact and at the samples inside the stretch. It is sampled: the
    /// true minimum may be smaller. 0 when the bodies overlap.
    pub min_distance: f64,
    /// The pair touches during the stretch (`t_contact` is set). `false`
    /// is a near miss: closer than the clearance, never touching.
    pub contact: bool,
    /// The pair was already within the clearance at the first sample of
    /// the run (in a [`Chunk`]: of the range).
    pub starts_in_contact: bool,
    /// Part of this event rests on sampling inside an interval, not on
    /// conservative advancement: its start or its contact time may be
    /// late (a touch shorter than a sampling step may have been missed
    /// before it), or, for a near miss, a touch that short may have been
    /// missed altogether.
    pub approximate: bool,
}

/// What an event that begins at a range's first sample adds to a stretch
/// that touched in an earlier chunk, for [`merge_chunks`].
///
/// A stretch that has touched is not searched for a touch again. A chunk
/// cannot know whether the stretch it finds at its first sample has
/// touched before: it searches, and keeps here what the event's sampled
/// figures are without that search.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Continued {
    /// The smaller key of the pair.
    pub a: BodyKey,
    /// The larger key of the pair.
    pub b: BodyKey,
    /// [`Event::min_distance`] without the distance at a touch that the
    /// search found between two samples.
    pub min_distance: f64,
    /// [`Event::approximate`] without the mark of a search for a touch
    /// that had to sample.
    pub approximate: bool,
}

/// The result of checking one range of a run, for [`merge_chunks`].
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    /// The samples that were checked (clipped to the run).
    pub range: Range<usize>,
    /// The events that begin in this range, by time. Events that begin
    /// at the range's first sample come with
    /// [`Event::starts_in_contact`], and are all kept; of the others the
    /// earliest [`SweepOptions::max_events`] are kept.
    pub events: Vec<Event>,
    /// One entry for each event that begins at the range's first sample,
    /// by pair. Where a pair has none, [`merge_chunks`] takes the event's
    /// own figures.
    pub continued: Vec<Continued>,
    /// The pairs still within the clearance at the last sample.
    pub open_at_end: Vec<(BodyKey, BodyKey)>,
    /// The stop flag ended the check before the range's end.
    pub stopped: bool,
    /// Events were dropped because there were more than
    /// [`SweepOptions::max_events`].
    pub truncated: bool,
    /// Intervals in which a pair needed distance tests, summed over the
    /// pairs.
    pub pairs_tested: u64,
    /// Intervals that were gone through.
    pub intervals: usize,
    /// Of those, intervals that could not be checked because a sample
    /// holds a value that is not a number.
    pub invalid_intervals: usize,
    /// See [`SweepReport::ca_fallbacks`].
    pub ca_fallbacks: u64,
}

/// The collisions of a run.
#[derive(Debug, Clone, PartialEq)]
pub struct SweepReport {
    /// The events by time, then by pair: at most the earliest
    /// `max_events`.
    pub events: Vec<Event>,
    /// Intervals that were gone through.
    pub intervals: usize,
    /// Intervals in which a pair needed distance tests, summed over the
    /// pairs.
    pub pairs_tested: u64,
    /// There were more events than `max_events`.
    pub truncated: bool,
    /// The stop flag ended a check early: the report is partial.
    pub stopped: bool,
    /// Intervals that could not be checked because a sample holds a
    /// value that is not a number. Not 0 means the report has holes: an
    /// event that lasts up to one ends at the last sample before it, and
    /// what happened in it is not known.
    pub invalid_intervals: usize,
    /// How often the check of a pair in an interval was not carried
    /// through by conservative advancement. Not 0 means the report is not
    /// a proof for those intervals.
    ///
    /// Either advancement gave up looking for the start of a stretch (a
    /// pair coming closer much more slowly than its motion bound allows)
    /// and the rest of the interval was sampled instead: an event found
    /// that way is [`Event::approximate`], and when nothing was found a
    /// touch shorter than a sampling step (a 64th of what was left of the
    /// interval) could have been missed. Or a pair came in for a ninth
    /// time inside one interval and the rest of that interval was left
    /// out: the last event there is approximate.
    pub ca_fallbacks: u64,
}

/// The options as the sweep uses them.
struct Tuning {
    clearance: f64,
    tol: f64,
    /// `clearance + tol`.
    threshold: f64,
    exit_tol_s: f64,
    max_events: usize,
}

impl Tuning {
    fn new(opts: &SweepOptions) -> Self {
        let positive = |x: f64| x.is_finite() && x > 0.0;
        let defaults = SweepOptions::default();
        let clearance = sane_clearance(opts.clearance_mm);
        let tol = if positive(opts.tol_mm) {
            opts.tol_mm.max(1e-6)
        } else {
            defaults.tol_mm
        };
        Self {
            clearance,
            tol,
            threshold: clearance + tol,
            exit_tol_s: if positive(opts.exit_tol_s) {
                opts.exit_tol_s
            } else {
                defaults.exit_tol_s
            },
            max_events: opts.max_events,
        }
    }
}

/// The stretch between two samples.
struct Interval {
    q0: [f64; 6],
    q1: [f64; 6],
    t0: f64,
    t1: f64,
}

impl Interval {
    fn dq(&self) -> [f64; 6] {
        std::array::from_fn(|k| self.q1[k] - self.q0[k])
    }

    /// The joints at `u`: the samples themselves at the two ends, bit for
    /// bit, so that a sample is the same pose from both of its intervals.
    fn q(&self, u: f64) -> [f64; 6] {
        if u <= 0.0 {
            self.q0
        } else if u >= 1.0 {
            self.q1
        } else {
            std::array::from_fn(|k| self.q0[k] + u * (self.q1[k] - self.q0[k]))
        }
    }

    /// Two samples at the same time with different joints: a jump.
    /// Playback shows the later sample at that time.
    fn is_jump(&self) -> bool {
        self.t1 - self.t0 <= f64::EPSILON
    }

    /// The time at `u`. Everything inside a jump happens at its time.
    fn t(&self, u: f64) -> f64 {
        if self.is_jump() || u <= 0.0 {
            self.t0
        } else if u >= 1.0 {
            self.t1
        } else {
            self.t0 + u * (self.t1 - self.t0)
        }
    }
}

/// What the box test needs of one sample.
struct Frame {
    posed: Posed,
    /// World boxes per moving body and piece.
    pieces: Vec<Vec<Aabb>>,
    /// World box per moving body; `None` for a body without pieces.
    bodies: Vec<Option<Aabb>>,
}

/// What counts as a hit: the pair within `clearance + tol`.
#[derive(Clone, Copy)]
struct Limit {
    clearance: f64,
    tol: f64,
}

/// A hit inside an interval.
struct Hit {
    u: f64,
    near: Near,
    approximate: bool,
}

/// What a search for the first hit in a span came to.
struct Search {
    hit: Option<Hit>,
    /// Advancement gave up and the rest of the span was sampled: a hit
    /// is approximate, and no hit is not a proof.
    sampled: bool,
}

/// One interval with what is fixed while its pairs are gone through.
struct Step<'a> {
    iv: Interval,
    f0: &'a Frame,
    f1: &'a Frame,
    tun: &'a Tuning,
    /// The first interval of the range.
    first: bool,
    /// The last interval of the range.
    last: bool,
}

/// A lower bound of a distance over an interval, from lower bounds `g0`
/// and `g1` at its two ends and the most `mu` it can change: at `u` the
/// distance is at least `g0 - mu u` and at least `g1 - mu (1 - u)`.
fn interval_floor(g0: f64, g1: f64, mu: f64) -> f64 {
    (g0 - mu).max(g1 - mu).max(0.5 * (g0 + g1 - mu))
}

fn sort_events(events: &mut [Event]) {
    // Stable: events of one pair at one time keep the order they came in.
    events.sort_by(|x, y| {
        x.t_enter
            .total_cmp(&y.t_enter)
            .then(x.a.cmp(&y.a))
            .then(x.b.cmp(&y.b))
    });
}

/// A stretch while it is followed: its event, and the two figures of the
/// event that a search for the first touch can change, as they are
/// without that search (see [`Continued`]).
#[derive(Debug, Clone, Copy)]
struct Stretch {
    event: Event,
    /// `event.min_distance` over the distances at samples and at the
    /// times the stretch began or came in again.
    min_distance: f64,
    /// `event.approximate` for reasons other than a search for a touch.
    approximate: bool,
}

impl Stretch {
    fn new(event: Event) -> Self {
        Self {
            event,
            min_distance: event.min_distance,
            approximate: event.approximate,
        }
    }

    /// Takes in a distance seen at a sample or where the stretch came in
    /// again: one that is seen whether or not the stretch has touched.
    fn absorb(&mut self, t: f64, near: &Near, tol: f64) {
        self.min_distance = self.min_distance.min(near.dist);
        absorb(&mut self.event, t, near, tol);
    }

    /// Marks the stretch approximate for a reason that stands whether or
    /// not it has touched.
    fn mark_approximate(&mut self) {
        self.approximate = true;
        self.event.approximate = true;
    }

    fn continued(&self) -> Continued {
        Continued {
            a: self.event.a,
            b: self.event.b,
            min_distance: self.min_distance,
            approximate: self.approximate,
        }
    }
}

/// The finished events of a chunk, capped.
struct Sink {
    /// Events that began at the range's first sample: never dropped,
    /// because the merge needs each to continue an earlier chunk's event.
    starts: Vec<Stretch>,
    rest: Vec<Event>,
    max: usize,
    truncated: bool,
    /// Searches for the start of a stretch that had to sample.
    ca_fallbacks: u64,
}

impl Sink {
    fn new(max: usize) -> Self {
        Self {
            starts: Vec::new(),
            rest: Vec::new(),
            max,
            truncated: false,
            ca_fallbacks: 0,
        }
    }

    fn push(&mut self, stretch: Stretch) {
        if stretch.event.starts_in_contact {
            self.starts.push(stretch);
        } else {
            self.rest.push(stretch.event);
            if self.rest.len() > self.max.saturating_mul(2).saturating_add(64) {
                self.cap();
            }
        }
    }

    /// Keeps the earliest `max` of the events that began inside the range.
    fn cap(&mut self) {
        sort_events(&mut self.rest);
        if self.rest.len() > self.max {
            self.rest.truncate(self.max);
            self.truncated = true;
        }
    }

    /// The events by time, the entries for the merge by pair, and whether
    /// events were dropped.
    fn finish(mut self) -> (Vec<Event>, Vec<Continued>, bool) {
        self.cap();
        let mut continued: Vec<Continued> = self.starts.iter().map(Stretch::continued).collect();
        continued.sort_by(|x, y| x.a.cmp(&y.a).then(x.b.cmp(&y.b)));
        let mut all: Vec<Event> = self.starts.iter().map(|stretch| stretch.event).collect();
        all.append(&mut self.rest);
        sort_events(&mut all);
        (all, continued, self.truncated)
    }
}

fn new_stretch(pair: &Pair, t: f64, hit: &Hit, tol: f64, starts: bool) -> Stretch {
    let contact = hit.near.dist <= tol;
    Stretch::new(Event {
        a: pair.keys.0,
        b: pair.keys.1,
        t_enter: t,
        t_exit: None,
        t_contact: contact.then_some(t),
        point: hit.near.point,
        min_distance: hit.near.dist,
        contact,
        starts_in_contact: starts,
        approximate: hit.approximate,
    })
}

/// Takes a distance seen at time `t` into an event; the first one within
/// the tolerance is the contact.
fn absorb(event: &mut Event, t: f64, near: &Near, tol: f64) {
    event.min_distance = event.min_distance.min(near.dist);
    if !event.contact && near.dist <= tol {
        event.contact = true;
        event.t_contact = Some(t);
        event.point = near.point;
    }
}

impl CollisionScene {
    /// Checks the whole run and returns its collisions: one
    /// [`Self::sweep_range`] over every sample, merged.
    #[must_use]
    pub fn sweep(
        &self,
        traj: &[Sample],
        opts: &SweepOptions,
        stop: Option<&AtomicBool>,
    ) -> SweepReport {
        let chunk = self.sweep_range(traj, 0..traj.len(), opts, stop);
        merge_chunks(vec![chunk], opts.max_events)
    }

    /// Checks the samples `range` of a run (clipped to the run): every
    /// interval between two neighbouring samples of the range, for every
    /// pair the matrix has on. A range of one sample checks that pose.
    ///
    /// To check a run in parts, give neighbouring ranges one sample in
    /// common ([`chunk_ranges`]) and hand the chunks, in order, to
    /// [`merge_chunks`]. `stop` is read once per interval; when it is set
    /// the check ends there and the chunk is marked stopped.
    ///
    /// Samples must be in time order. An interval with a sample that
    /// holds a value that is not a number is skipped and counted in
    /// [`Chunk::invalid_intervals`]; the stretches that last up to it end
    /// at the sample before it (see the module text).
    #[must_use]
    pub fn sweep_range(
        &self,
        traj: &[Sample],
        range: Range<usize>,
        opts: &SweepOptions,
        stop: Option<&AtomicBool>,
    ) -> Chunk {
        let tun = Tuning::new(opts);
        let end = range.end.min(traj.len());
        let start = range.start.min(end);
        let mut chunk = Chunk {
            range: start..end,
            events: Vec::new(),
            continued: Vec::new(),
            open_at_end: Vec::new(),
            stopped: false,
            truncated: false,
            pairs_tested: 0,
            intervals: 0,
            invalid_intervals: 0,
            ca_fallbacks: 0,
        };
        let Some(samples) = traj.get(start..end) else {
            return chunk;
        };
        let Some(first) = samples.first() else {
            return chunk;
        };
        let pairs = self.pairs();
        let mut open: Vec<Option<Stretch>> = vec![None; pairs.len()];
        let mut sink = Sink::new(tun.max_events);
        let mut f0 = self.frame(first);
        if samples.len() == 1 {
            // One sample: the pose itself.
            if let Some(frame) = &f0 {
                for (pair, slot) in pairs.iter().zip(&mut open) {
                    *slot = self.pose_stretch(pair, frame, first.t, &tun, true);
                }
            }
        }
        let last_interval = samples.len().saturating_sub(2);
        for (k, two) in samples.windows(2).enumerate() {
            if stop.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                chunk.stopped = true;
                break;
            }
            let [s0, s1] = two else {
                break;
            };
            let f1 = self.frame(s1);
            if let (Some(a), Some(b)) = (&f0, &f1) {
                let step = Step {
                    iv: Interval {
                        q0: s0.joints,
                        q1: s1.joints,
                        t0: s0.t,
                        t1: s1.t,
                    },
                    f0: a,
                    f1: b,
                    tun: &tun,
                    first: k == 0,
                    last: k == last_interval,
                };
                for (pair, slot) in pairs.iter().zip(&mut open) {
                    if self.step_pair(pair, &step, slot, &mut sink) {
                        chunk.pairs_tested += 1;
                    }
                }
            } else {
                chunk.invalid_intervals += 1;
                if let Some(frame) = &f0 {
                    // The last sample before one that cannot be checked.
                    // Nothing is known beyond it, so the stretches that
                    // last up to it end here. A pair with no stretch is
                    // tested as a pose: advancement stopped short of this
                    // sample, and no interval follows that would test it
                    // as its start. (A pair that left a stretch in the
                    // interval before is clear here, and is not found.)
                    for (pair, slot) in pairs.iter().zip(&mut open) {
                        let stretch = slot
                            .take()
                            .or_else(|| self.pose_stretch(pair, frame, s0.t, &tun, k == 0));
                        if let Some(mut stretch) = stretch {
                            stretch.event.t_exit = Some(s0.t);
                            sink.push(stretch);
                        }
                    }
                }
            }
            chunk.intervals += 1;
            f0 = f1;
        }
        for (pair, slot) in pairs.iter().zip(open) {
            if let Some(stretch) = slot {
                chunk.open_at_end.push(pair.keys);
                sink.push(stretch);
            }
        }
        chunk.ca_fallbacks = sink.ca_fallbacks;
        (chunk.events, chunk.continued, chunk.truncated) = sink.finish();
        chunk
    }

    /// The stretch of a pair that is within the clearance at a sample
    /// that is checked as a pose. `starts`: it is the range's first.
    fn pose_stretch(
        &self,
        pair: &Pair,
        frame: &Frame,
        t: f64,
        tun: &Tuning,
        starts: bool,
    ) -> Option<Stretch> {
        let near = self.contact_at(pair, &frame.posed, tun.threshold)?;
        let hit = Hit {
            u: 0.0,
            near,
            approximate: false,
        };
        Some(new_stretch(pair, t, &hit, tun.tol, starts))
    }

    /// The boxes of one sample; `None` when it holds a value that is not
    /// a number.
    fn frame(&self, sample: &Sample) -> Option<Frame> {
        if !sample.t.is_finite() || sample.joints.iter().any(|x| !x.is_finite()) {
            return None;
        }
        let posed = self.posed(&sample.joints);
        let pieces = self.piece_boxes(&posed);
        let bodies = pieces
            .iter()
            .map(|boxes| boxes.iter().copied().reduce(Aabb::union))
            .collect();
        Some(Frame {
            posed,
            pieces,
            bodies,
        })
    }

    /// The broad phase: whether the pair can come within `threshold`
    /// during the interval, from the boxes at its two ends and the most
    /// the pair can move (`mu`). `false` is a proof that it cannot: a box
    /// gap is never above the distance, and a piece inside a part has a
    /// gap of 0.
    fn may_touch(&self, pair: &Pair, f0: &Frame, f1: &Frame, mu: f64, threshold: f64) -> bool {
        let limit = threshold + BROAD_PAD_MM;
        // Written so that a NaN counts as "may touch".
        let near = |g0: f64, g1: f64| {
            interval_floor(g0, g1, mu).partial_cmp(&limit) != Some(std::cmp::Ordering::Greater)
        };
        let (Some(a0), Some(a1)) = (f0.bodies[pair.a], f1.bodies[pair.a]) else {
            return false;
        };
        let (pieces0, pieces1) = (&f0.pieces[pair.a], &f1.pieces[pair.a]);
        match pair.other {
            Other::Static(s) => {
                let part = self.static_box(s);
                near(a0.distance(part), a1.distance(part))
                    && pieces0
                        .iter()
                        .zip(pieces1)
                        .any(|(p0, p1)| near(p0.distance(part), p1.distance(part)))
            }
            Other::Moving(b) => {
                let (Some(b0), Some(b1)) = (f0.bodies[b], f1.bodies[b]) else {
                    return false;
                };
                near(a0.distance(&b0), a1.distance(&b1))
                    && pieces0.iter().zip(pieces1).any(|(p0, p1)| {
                        f0.pieces[b]
                            .iter()
                            .zip(&f1.pieces[b])
                            .any(|(o0, o1)| near(p0.distance(o0), p1.distance(o1)))
                    })
            }
        }
    }

    /// The first `u` in `span` (its end left out) at which the pair is
    /// within `limit.clearance + limit.tol`, by conservative advancement.
    ///
    /// At the span's start the full in-contact rule is tested (a piece
    /// inside a closed part counts). After that only surfaces are tested:
    /// a piece cannot get inside without crossing the surface first.
    fn first_hit(
        &self,
        pair: &Pair,
        iv: &Interval,
        span: Range<f64>,
        limit: Limit,
        mu: f64,
    ) -> Search {
        let exact = |hit: Option<Hit>| Search {
            hit,
            sampled: false,
        };
        let Limit { clearance, tol } = limit;
        let threshold = clearance + tol;
        let to = span.end;
        let mut u = span.start;
        let mut posed = self.posed(&iv.q(u));
        if let Some(near) = self.contact_at(pair, &posed, threshold) {
            return exact(Some(Hit {
                u,
                near,
                approximate: false,
            }));
        }
        // A bound that is not a positive number means the pair does not
        // move against itself: the test at the start was the whole check.
        if mu.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) || u >= to {
            return exact(None);
        }
        let mut steps = 0;
        loop {
            // Nothing further away than this can arrive before `to`, so
            // the search for the nearest point may stop there.
            let reach = threshold + mu * (to - u);
            let distance = match self.nearest(pair, &posed, reach) {
                Some(near) if near.dist <= threshold => {
                    return exact(Some(Hit {
                        u,
                        near,
                        approximate: false,
                    }));
                }
                Some(near) => near.dist,
                None => reach,
            };
            if steps == CA_MAX_STEPS {
                break;
            }
            steps += 1;
            // The pair is `distance` apart (or more) and closes by at
            // most `mu` per unit of `u`: it stays further apart than
            // `clearance` until `next`.
            let next = u + (distance - clearance) / mu;
            if next.partial_cmp(&to) != Some(std::cmp::Ordering::Less) {
                return exact(None);
            }
            if next <= u {
                break;
            }
            u = next;
            posed = self.posed(&iv.q(u));
        }
        Search {
            hit: self.sampled_hit(pair, iv, u, to, threshold),
            sampled: true,
        }
    }

    /// The fallback when conservative advancement gave up at `from`
    /// (known clear): the in-contact rule at equal steps up to `to`, the
    /// first hit bisected. The result is approximate: it may be late, and
    /// a contact shorter than a step can be missed.
    fn sampled_hit(
        &self,
        pair: &Pair,
        iv: &Interval,
        from: f64,
        to: f64,
        threshold: f64,
    ) -> Option<Hit> {
        let at = |u: f64| self.contact_at(pair, &self.posed(&iv.q(u)), threshold);
        let mut lo = from;
        for s in 1..FALLBACK_STEPS {
            let u = from + (to - from) * f64::from(s) / f64::from(FALLBACK_STEPS);
            let Some(found) = at(u) else {
                lo = u;
                continue;
            };
            let (mut hi, mut near) = (u, found);
            while hi - lo > FALLBACK_U_TOL {
                let mid = 0.5 * (lo + hi);
                if mid <= lo || mid >= hi {
                    break;
                }
                match at(mid) {
                    Some(found) => {
                        hi = mid;
                        near = found;
                    }
                    None => lo = mid,
                }
            }
            return Some(Hit {
                u: hi,
                near,
                approximate: true,
            });
        }
        None
    }

    /// Where a stretch that is in contact at `from` and clear at the
    /// interval's end leaves: the clear end of a bisection of the
    /// in-contact rule, as fine as the exit tolerance.
    fn exit_u(&self, pair: &Pair, iv: &Interval, from: f64, tun: &Tuning) -> f64 {
        let u_tol = if iv.is_jump() {
            1.0
        } else {
            (tun.exit_tol_s / (iv.t1 - iv.t0)).clamp(EXIT_U_TOL_MIN, 1.0)
        };
        let (mut lo, mut hi) = (from, 1.0);
        while hi - lo > u_tol {
            let mid = 0.5 * (lo + hi);
            if mid <= lo || mid >= hi {
                break;
            }
            let posed = self.posed(&iv.q(mid));
            if self.contact_at(pair, &posed, tun.threshold).is_some() {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        hi
    }

    /// Takes one pair through one interval. `open` is the pair's stretch
    /// that lasts into the interval (if any) and, on return, the one that
    /// lasts out of it; stretches that end go to `sink`. Returns whether
    /// the pair needed distance tests.
    fn step_pair(
        &self,
        pair: &Pair,
        step: &Step<'_>,
        open: &mut Option<Stretch>,
        sink: &mut Sink,
    ) -> bool {
        let (iv, tun) = (&step.iv, step.tun);
        // Within the clearance, and touching.
        let (within, touching) = (
            Limit {
                clearance: tun.clearance,
                tol: tun.tol,
            },
            Limit {
                clearance: 0.0,
                tol: tun.tol,
            },
        );
        let mu = self.pair_motion_bound(pair, &iv.dq());
        if open.is_none() && !self.may_touch(pair, step.f0, step.f1, mu, tun.threshold) {
            return false;
        }
        let mut u = 0.0;
        // The stretch that ended in this interval, kept back in case the
        // pair is in again at once.
        let mut closed: Option<Stretch> = None;
        // A stretch was open at some time in this interval.
        let mut entered = open.is_some();
        let mut cycles = 0;
        loop {
            if open.is_none() {
                let search = self.first_hit(pair, iv, u..1.0, within, mu);
                sink.ca_fallbacks += u64::from(search.sampled);
                let Some(hit) = search.hit else {
                    break;
                };
                if cycles >= MAX_CYCLES {
                    // One stretch too many in this interval: this one and
                    // the rest of the interval are left out, and the
                    // report says so.
                    if let Some(stretch) = closed.as_mut() {
                        stretch.mark_approximate();
                    }
                    sink.ca_fallbacks += 1;
                    break;
                }
                let t = iv.t(hit.u);
                // Out and in again within the exit tolerance is one
                // stretch: a pair hovering at the limit does not flicker.
                let at_once = closed
                    .as_ref()
                    .and_then(|stretch| stretch.event.t_exit)
                    .is_some_and(|exit| t - exit <= tun.exit_tol_s);
                let stretch = match closed.take() {
                    Some(mut stretch) if at_once => {
                        stretch.event.t_exit = None;
                        if hit.approximate {
                            stretch.mark_approximate();
                        }
                        stretch.absorb(t, &hit.near, tun.tol);
                        stretch
                    }
                    earlier => {
                        if let Some(stretch) = earlier {
                            sink.push(stretch);
                        }
                        let starts = step.first && !entered && hit.u <= 0.0;
                        new_stretch(pair, t, &hit, tun.tol, starts)
                    }
                };
                *open = Some(stretch);
                entered = true;
                u = hit.u;
            }
            let Some(stretch) = open.as_mut() else {
                break;
            };
            // In contact from `u`. Does it last to the next sample?
            let at_end = self.contact_at(pair, &step.f1.posed, tun.threshold);
            let until = if at_end.is_some() {
                1.0
            } else {
                self.exit_u(pair, iv, u, tun)
            };
            if !stretch.event.contact {
                // Within the clearance, not touching yet: the first
                // touch inside the stretch, if there is one. A search
                // that had to sample leaves the event approximate
                // whatever it found: its "no touch" is not a proof.
                //
                // This is the one place where what is done depends on
                // what happened before the interval (a stretch that has
                // touched is not searched). What the search gives goes
                // into the event only, not into the stretch's own
                // figures: see `Continued`.
                let search = self.first_hit(pair, iv, u..until, touching, mu);
                stretch.event.approximate |= search.sampled;
                if let Some(hit) = search.hit {
                    absorb(&mut stretch.event, iv.t(hit.u), &hit.near, tun.tol);
                }
            }
            match at_end {
                Some(near) => {
                    stretch.absorb(iv.t1, &near, tun.tol);
                    break;
                }
                None => {
                    stretch.event.t_exit = Some(iv.t(until));
                    cycles += 1;
                    closed = open.take();
                    u = until;
                    if u >= 1.0 {
                        break;
                    }
                }
            }
        }
        if let Some(stretch) = closed {
            sink.push(stretch);
        }
        if step.last && !entered {
            // Advancement stops short of the interval's end, and the next
            // interval normally tests that sample as its start. After the
            // last interval nothing does, so test it here.
            *open = self.pose_stretch(pair, step.f1, iv.t1, tun, false);
        }
        true
    }
}

/// Splits a run of `samples` samples into at most `chunks` ranges for
/// [`CollisionScene::sweep_range`]: neighbours share one sample, so every
/// interval belongs to exactly one range. No samples give no ranges.
#[must_use]
pub fn chunk_ranges(samples: usize, chunks: usize) -> Vec<Range<usize>> {
    let Some(intervals) = samples.checked_sub(1) else {
        return Vec::new();
    };
    if intervals == 0 {
        // One sample: one range that holds it.
        return std::iter::once(0..1).collect();
    }
    let n = chunks.clamp(1, intervals);
    // Wide arithmetic: `intervals * i` could pass `usize` on a huge run.
    let cut = |i: usize| {
        usize::try_from((intervals as u128) * (i as u128) / (n as u128)).unwrap_or(intervals)
    };
    (0..n).map(|i| cut(i)..cut(i + 1) + 1).collect()
}

/// Joins the chunks of one run, given in order, into its report.
///
/// A stretch still open at the end of a chunk continues in the event that
/// begins at the first sample of the next chunk: the two become one event
/// with the earlier start, the later end and the smaller distance, and
/// approximate when either is. When the stretch touched in the earlier
/// chunk, the later chunk's search for a touch is one that a single pass
/// does not make, and the figures of [`Chunk::continued`] are taken in
/// place of the event's. The first chunk's events keep
/// [`Event::starts_in_contact`]; in later chunks that flag only marks the
/// events to join and is cleared. Then the earliest `max_events` events
/// are kept. The result is the report the run would get from one chunk.
///
/// A stopped chunk ends the report: the chunks after it are left out, so
/// a stopped report covers the run up to where the check stopped.
#[must_use]
pub fn merge_chunks(chunks: Vec<Chunk>, max_events: usize) -> SweepReport {
    let mut report = SweepReport {
        events: Vec::new(),
        intervals: 0,
        pairs_tested: 0,
        truncated: false,
        stopped: false,
        invalid_intervals: 0,
        ca_fallbacks: 0,
    };
    // Stretches open at the end of the chunks merged so far: the index of
    // each pair's event, or `None` when that event was dropped by the
    // chunk's cap (its continuation is dropped with it).
    let mut open: BTreeMap<(BodyKey, BodyKey), Option<usize>> = BTreeMap::new();
    for (i, chunk) in chunks.into_iter().enumerate() {
        if report.stopped {
            // What follows a stopped chunk cannot be joined to it.
            break;
        }
        report.intervals += chunk.intervals;
        report.pairs_tested += chunk.pairs_tested;
        report.truncated |= chunk.truncated;
        report.stopped |= chunk.stopped;
        report.invalid_intervals += chunk.invalid_intervals;
        report.ca_fallbacks += chunk.ca_fallbacks;
        let mut next_open = BTreeMap::new();
        for mut event in chunk.events {
            let pair = (event.a, event.b);
            let lasts = event.t_exit.is_none() && chunk.open_at_end.contains(&pair);
            let continued = if i > 0 && event.starts_in_contact {
                event.starts_in_contact = false;
                open.get(&pair).copied()
            } else {
                None
            };
            let index = match continued {
                Some(Some(at)) => {
                    if let Some(earlier) = report.events.get_mut(at) {
                        let own = chunk.continued.iter().find(|c| (c.a, c.b) == pair);
                        join(earlier, &event, own);
                    }
                    Some(at)
                }
                Some(None) => None,
                None => {
                    report.events.push(event);
                    Some(report.events.len() - 1)
                }
            };
            if lasts {
                next_open.insert(pair, index);
            }
        }
        // Open pairs whose event this chunk's cap dropped.
        for pair in chunk.open_at_end {
            next_open.entry(pair).or_insert(None);
        }
        open = next_open;
    }
    sort_events(&mut report.events);
    if report.events.len() > max_events {
        report.events.truncate(max_events);
        report.truncated = true;
    }
    report
}

/// Continues `earlier` with `later`, the same stretch seen from the next
/// chunk's first sample on. `own` is the later chunk's entry for the pair.
fn join(earlier: &mut Event, later: &Event, own: Option<&Continued>) {
    earlier.t_exit = later.t_exit;
    // `later` did not know whether the stretch had touched, and searched
    // for a touch. When it had, a single pass makes no such search: what
    // the search added to `later` is left out. What stays can still be
    // approximate (the stretch left, and was found again at once by
    // sampling, or came in for a ninth time in one interval). Without an
    // entry the event's own figures are taken: the mark is then kept
    // where it may not be needed, never lost.
    let (min_distance, approximate) = match own {
        Some(own) if earlier.contact => (own.min_distance, own.approximate),
        _ => (later.min_distance, later.approximate),
    };
    earlier.min_distance = earlier.min_distance.min(min_distance);
    earlier.approximate |= approximate;
    if !earlier.contact && later.contact {
        earlier.contact = true;
        earlier.t_contact = later.t_contact;
        earlier.point = later.point;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::super::scene::{MovingBody, StaticBody};
    use super::super::shape::ConvexPolytope;
    use super::super::testkit::{
        Lcg, axis1_run, box_corners, box_gap, box_part, cuboid, scripted_bodies, wall_part,
    };
    use super::super::trimesh::TriMesh;
    use super::*;
    use crate::fk;
    use crate::model::RobotModel;
    use glam::{Mat4, Vec3};
    use proptest::prelude::*;
    use station_model::mesh::Mesh;
    use station_model::scene::Pose;
    use std::sync::Arc;

    const TOOL: BodyKey = BodyKey::Tool;
    const WALL: BodyKey = BodyKey::Object(1);

    fn model() -> RobotModel {
        RobotModel::irb4600_40_255()
    }

    /// The scripted scene: the seven boxes and the wall at y 1000..1200.
    fn scripted_scene() -> CollisionScene {
        let model = model();
        CollisionScene::new(
            &model,
            Pose::IDENTITY,
            scripted_bodies(&model),
            vec![wall_part(1, 1000.0, 1200.0)],
        )
    }

    /// The scripted tool alone, against `parts`.
    fn tool_scene(parts: Vec<StaticBody>) -> CollisionScene {
        let model = model();
        let tool = MovingBody::tool(&model, &[cuboid([-20.0, -20.0, 0.0], [20.0, 20.0, 300.0])]);
        CollisionScene::new(&model, Pose::IDENTITY, vec![tool], parts)
    }

    /// The scripted tool's corners at the zero pose, base coordinates.
    fn tool_corners() -> [DVec3; 8] {
        box_corners(
            DVec3::new(1580.0, -20.0, 1745.0),
            DVec3::new(1880.0, 20.0, 1785.0),
        )
    }

    /// The angle about Z at which the point `(x, y)`, turning from angle
    /// 0, reaches the height `level` on its way up: `asin(level / r)`
    /// minus the point's own angle, both through `atan2`.
    fn angle_to_reach(p: DVec3, level: f64) -> Option<f64> {
        let r2 = p.x * p.x + p.y * p.y;
        (r2 >= level * level).then(|| level.atan2((r2 - level * level).sqrt()) - p.y.atan2(p.x))
    }

    /// When a box turning about Z first reaches the plane `y = level`:
    /// the smallest angle of its corners.
    fn enter_angle(corners: &[DVec3; 8], level: f64) -> Option<f64> {
        corners
            .iter()
            .filter_map(|c| angle_to_reach(*c, level))
            .reduce(f64::min)
    }

    /// When the box is wholly past the plane `y = level`: the largest
    /// angle of its corners (`None` when a corner never gets there).
    fn exit_angle(corners: &[DVec3; 8], level: f64) -> Option<f64> {
        corners
            .iter()
            .map(|c| angle_to_reach(*c, level))
            .try_fold(f64::NEG_INFINITY, |acc, a| a.map(|a| acc.max(a)))
    }

    fn events_of(report: &SweepReport, a: BodyKey, b: BodyKey) -> Vec<Event> {
        report
            .events
            .iter()
            .copied()
            .filter(|e| (e.a, e.b) == (a, b))
            .collect()
    }

    #[test]
    fn base_is_never_paired_with_static_bodies() {
        let model = model();
        let base = MovingBody::link(
            0,
            vec![cuboid([-300.0, -300.0, 0.0], [300.0, 300.0, 400.0])],
        );
        // A floor whose top is the plane the base stands on, and a wall
        // the tool will reach.
        let floor = box_part(5, [-2000.0, -2000.0, -50.0], [2000.0, 2000.0, 0.0]);
        // The base does touch the floor.
        let touch = floor
            .mesh
            .distance_to(&base.pieces[0], &base.pieces[0].aabb(), 10.0);
        assert_eq!(touch.distance, 0.0);
        let mut bodies = vec![base];
        bodies.extend(scripted_bodies(&model));
        let scene = CollisionScene::new(
            &model,
            Pose::IDENTITY,
            bodies,
            vec![floor, wall_part(1, 1000.0, 1200.0)],
        );
        assert!(scene.matrix.enabled(BodyKey::Link(0), BodyKey::Object(5)));
        // Not at a pose, not at the start of a run, not during it.
        assert_eq!(scene.check_pose(&[0.0; 6], 0.0), Vec::new());
        let report = scene.sweep(&axis1_run(0.5, 2.0, 0.02), &SweepOptions::default(), None);
        assert_eq!(report.events.len(), 4, "{:?}", report.events);
        assert!(
            report
                .events
                .iter()
                .all(|e| e.a != BodyKey::Link(0) && !e.starts_in_contact)
        );
        assert!(report.events.iter().all(|e| e.b == WALL));
        // A part that reaches a body that moves is checked: a slab 1 mm
        // into link 1's box (z from 380) reports that pair.
        let slab = box_part(5, [-2000.0, -2000.0, 331.0], [2000.0, 2000.0, 381.0]);
        let scene =
            CollisionScene::new(&model, Pose::IDENTITY, scene.moving().to_vec(), vec![slab]);
        let hits = scene.check_pose(&[0.0; 6], 0.0);
        let pairs: Vec<_> = hits.iter().map(|h| (h.a, h.b)).collect();
        // The base is inside that slab too, and is still not reported.
        assert_eq!(pairs, [(BodyKey::Link(1), BodyKey::Object(5))]);
    }

    #[test]
    fn touch_at_home_is_only_for_robot_pairs() {
        let model = model();
        // A block against the tool's end face (x = 1880) at the zero pose.
        let block = box_part(7, [1880.0, -50.0, 1700.0], [1980.0, 50.0, 1800.0]);
        let scene =
            CollisionScene::new(&model, Pose::IDENTITY, scripted_bodies(&model), vec![block]);
        let part = BodyKey::Object(7);
        assert!(scene.default_matrix().enabled(TOOL, part));
        assert_eq!(scene.default_matrix().reason(TOOL, part), None);
        // The robot stands still for a second, then turns away.
        let mut run = vec![
            Sample {
                t: 0.0,
                joints: [0.0; 6],
            },
            Sample {
                t: 1.0,
                joints: [0.0; 6],
            },
        ];
        run.extend((1..=25).map(|i| Sample {
            t: 1.0 + 0.02 * f64::from(i),
            joints: [-0.01 * f64::from(i), 0.0, 0.0, 0.0, 0.0, 0.0],
        }));
        let report = scene.sweep(&run, &SweepOptions::default(), None);
        assert_eq!(report.events.len(), 1, "{:?}", report.events);
        let e = report.events[0];
        assert_eq!((e.a, e.b), (TOOL, part));
        assert!(e.starts_in_contact && e.contact && !e.approximate);
        assert_eq!(e.t_enter, 0.0);
        assert_eq!(e.t_contact, Some(0.0));
        assert_eq!(e.min_distance, 0.0);
        assert!((e.point.x - 1880.0).abs() < 1e-6, "{}", e.point);
        // Turning about axis 1, the flat end face first digs a corner
        // into the block: the corner (1880, 20) is back at x = 1880 after
        // twice its own angle, atan2(20, 1880). It moves slowly there
        // (about 10 mm/s), so the 0.01 mm of the tolerance is 1 ms.
        let t_out = 1.0 + 2.0 * 20.0_f64.atan2(1880.0) / 0.5;
        let exit = e.t_exit.expect("the tool turns away from the block");
        assert!(
            exit >= t_out - 1e-9 && exit <= t_out + 2.5e-3,
            "{exit} against {t_out}"
        );
    }

    #[test]
    fn zero_length_interval_with_a_jump_is_checked() {
        let scene = scripted_scene();
        // The same time twice with the arm 1 rad further: it passes
        // through the wall in no time.
        let run = [
            Sample {
                t: 3.5,
                joints: [0.0; 6],
            },
            Sample {
                t: 3.5,
                joints: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            },
        ];
        let report = scene.sweep(&run, &SweepOptions::default(), None);
        let pairs: Vec<_> = report.events.iter().map(|e| (e.a, e.b)).collect();
        assert_eq!(
            pairs,
            [
                (BodyKey::Link(4), WALL),
                (BodyKey::Link(5), WALL),
                (BodyKey::Link(6), WALL),
                (TOOL, WALL)
            ]
        );
        for e in &report.events {
            assert_eq!(e.t_enter, 3.5, "{e:?}");
            assert_eq!(e.t_contact, Some(3.5));
            assert!(e.contact && !e.starts_in_contact && !e.approximate, "{e:?}");
        }
        // The tool and link 6 are through the wall at 1 rad; links 5 and
        // 4 are still in it.
        assert_eq!(events_of(&report, TOOL, WALL)[0].t_exit, Some(3.5));
        assert_eq!(
            events_of(&report, BodyKey::Link(6), WALL)[0].t_exit,
            Some(3.5)
        );
        assert_eq!(events_of(&report, BodyKey::Link(5), WALL)[0].t_exit, None);
        assert_eq!(events_of(&report, BodyKey::Link(4), WALL)[0].t_exit, None);
        // The same two poses with no jump between them (the arm stays):
        // nothing.
        let still = [
            run[0],
            Sample {
                t: 3.5,
                joints: [0.0; 6],
            },
        ];
        assert_eq!(
            scene.sweep(&still, &SweepOptions::default(), None).events,
            Vec::new()
        );
    }

    /// The one moving box of a wall case.
    #[derive(Debug, Clone, Copy)]
    enum Probe {
        /// The scripted tool on link 6: every joint moves it. Its motion
        /// bound is loose (the chain of anchors is longer than any lever
        /// the tool really has), so these cases leave the advancement
        /// room.
        Tool,
        /// A 20 mm cube on link 1, a metre out at the height of axis 1's
        /// anchor: only axis 1 moves it, and its motion bound is tight
        /// (1010.1 mm per radian against a true 1010.05). When it moves
        /// straight at the wall, a jump any longer than the rule allows
        /// lands inside the wall.
        Cube,
    }

    impl Probe {
        /// Corners at the zero pose, base coordinates.
        fn corners(self) -> [DVec3; 8] {
            match self {
                Self::Tool => tool_corners(),
                Self::Cube => box_corners(
                    DVec3::new(990.0, -10.0, -10.0),
                    DVec3::new(1010.0, 10.0, 10.0),
                ),
            }
        }

        fn link(self) -> u8 {
            match self {
                Self::Tool => 6,
                Self::Cube => 1,
            }
        }

        fn key(self) -> BodyKey {
            match self {
                Self::Tool => TOOL,
                Self::Cube => BodyKey::Link(1),
            }
        }

        fn scene(self, parts: Vec<StaticBody>) -> CollisionScene {
            let model = model();
            let body = MovingBody {
                key: self.key(),
                link: self.link(),
                pieces: vec![ConvexPolytope::new(self.corners().to_vec()).unwrap()],
            };
            CollisionScene::new(&model, Pose::IDENTITY, vec![body], parts)
        }

        /// The box's highest y at the joints `q`.
        fn top_y(self, model: &RobotModel, q: &[f64; 6]) -> f64 {
            let pose = fk::link_transforms(model, q)[usize::from(self.link())];
            self.corners()
                .iter()
                .map(|c| pose.transform_point(*c).y)
                .fold(f64::NEG_INFINITY, f64::max)
        }
    }

    /// What one wall case came to.
    struct WallCase {
        /// Advancement never gave up, so the strict checks applied.
        exact: bool,
        /// The check reported the pair.
        hit: bool,
        /// The first event, if any.
        first: Option<Event>,
        /// The wall's face, y = this.
        y0: f64,
    }

    /// One case of conservative advancement against a brute-force sweep
    /// with a fine step. One box (`probe`), all six joints moving from
    /// `q0` by `dq` over one interval of `span` seconds, beside a wall
    /// whose face is the plane y = y0, `offset` mm beyond the box's
    /// highest point at the start. The distance to the wall is
    /// `y0 - (the box's highest y)`: a formula that shares nothing with
    /// GJK or the advancement. `Err` says what is wrong.
    fn wall_case(
        probe: Probe,
        q0: [f64; 6],
        dq: [f64; 6],
        span: f64,
        offset: f64,
        clearance: f64,
    ) -> Result<WallCase, String> {
        let model = model();
        // The wall face, as the f32 the mesh stores.
        #[allow(clippy::cast_possible_truncation)]
        let y0_f32 = (probe.top_y(&model, &q0) + offset) as f32;
        let y0 = f64::from(y0_f32);
        // Wide and deep: the nearest point of the wall is always on its
        // face, and nothing gets through to the other side.
        let wall = box_part(
            1,
            [-6000.0, y0_f32, -6000.0],
            [6000.0, y0_f32 + 5000.0, 6000.0],
        );
        let scene = probe.scene(vec![wall]);
        let q1: [f64; 6] = std::array::from_fn(|k| q0[k] + dq[k]);
        let t0 = 10.0;
        let run = [
            Sample { t: t0, joints: q0 },
            Sample {
                t: t0 + span,
                joints: q1,
            },
        ];
        let opts = SweepOptions {
            clearance_mm: clearance,
            ..SweepOptions::default()
        };
        let tol = opts.tol_mm;
        let report = scene.sweep(&run, &opts, None);
        let gap_at = |u: f64| {
            let q: [f64; 6] = std::array::from_fn(|k| q0[k] + u * dq[k]);
            y0 - probe.top_y(&model, &q)
        };
        let u_of = |t: f64| ((t - t0) / span).clamp(0.0, 1.0);
        let check = |ok: bool, what: String| if ok { Ok(()) } else { Err(what) };

        check(
            report
                .events
                .iter()
                .all(|e| (e.a, e.b) == (probe.key(), WALL)),
            format!("a pair that is not in the scene: {:?}", report.events),
        )?;
        // Whatever was found, and however: at a reported time the pair is
        // within the limit that time stands for.
        for e in &report.events {
            let gap = gap_at(u_of(e.t_enter));
            check(
                gap <= clearance + tol + 1e-6,
                format!(
                    "entered at {} with a gap of {gap}, limit {}",
                    e.t_enter,
                    clearance + tol
                ),
            )?;
            check(
                e.contact == e.t_contact.is_some(),
                format!("contact flag: {e:?}"),
            )?;
            if let Some(t) = e.t_contact {
                let gap = gap_at(u_of(t));
                check(
                    gap <= tol + 1e-6,
                    format!("contact reported at {t} with a gap of {gap}"),
                )?;
                check(
                    t >= e.t_enter && e.min_distance <= tol,
                    format!("contact order: {e:?}"),
                )?;
            }
        }
        let first = report.events.first().copied();
        let exact = report.ca_fallbacks == 0 && report.events.iter().all(|e| !e.approximate);
        if !exact {
            // Advancement gave up and sampling took over: the times are
            // not promised (the events say so).
            return Ok(WallCase {
                exact,
                hit: first.is_some(),
                first,
                y0,
            });
        }

        // The reference: every 1e-5 s, the first time the gap is at most
        // the limit.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let n = (span / 1e-5).ceil() as u32;
        let first_dense = |limit: f64| {
            (0..=n)
                .map(|i| f64::from(i) / f64::from(n))
                .find(|u| gap_at(*u) <= limit)
        };
        // Never later than the first time the distance falls to the
        // clearance, and never missed.
        if let Some(u_ref) = first_dense(clearance) {
            let t_ref = t0 + u_ref * span;
            let Some(e) = first else {
                return Err(format!(
                    "missed: the fine sweep is within the clearance at {t_ref}"
                ));
            };
            check(
                e.t_enter <= t_ref + 1e-9,
                format!("late: entered at {}, the fine sweep at {t_ref}", e.t_enter),
            )?;
        }
        // The same for the touch inside the stretch.
        if let Some(u_ref) = first_dense(0.0) {
            let t_ref = t0 + u_ref * span;
            let Some(touch) = report.events.iter().find_map(|e| e.t_contact) else {
                return Err(format!("missed: the fine sweep touches at {t_ref}"));
            };
            check(
                touch <= t_ref + 1e-9,
                format!("late contact: {touch}, the fine sweep at {t_ref}"),
            )?;
        }
        // Already within the limit at the first sample (left alone when
        // the first gap is within 1e-6 mm of the limit).
        if let Some(e) = first {
            let first_gap = gap_at(0.0);
            if (first_gap - (clearance + tol)).abs() > 1e-6 {
                check(
                    e.starts_in_contact == (first_gap <= clearance + tol)
                        && e.starts_in_contact == (e.t_enter == t0),
                    format!("starts in contact: first gap {first_gap}, {e:?}"),
                )?;
            }
        }
        Ok(WallCase {
            exact,
            hit: first.is_some(),
            first,
            y0,
        })
    }

    #[test]
    fn a_slow_approach_under_much_joint_motion_is_sampled_and_says_so() {
        // A case the property test found. The tool closes on the wall by
        // 34 mm over the interval while its joints turn so much that the
        // motion bound is 1192 mm: each jump of the advancement takes off
        // a 35th of what is left, and going from 15 mm to the 0.01 mm
        // tolerance would take about 290 jumps. It gives up at 256, the
        // rest is sampled, and the event is marked approximate.
        let q0 = [
            0.0,
            0.0,
            0.0,
            0.540_077_102_538_210_5,
            -1.001_130_625_130_393_5,
            0.0,
        ];
        let dq = [
            0.019_065_152_258_527_493,
            0.0,
            -0.193_489_729_678_757_13,
            0.253_693_822_012_906_3,
            0.388_387_981_186_030_8,
            0.365_766_309_473_174_73,
        ];
        let (span, offset) = (0.004, 14.949_828_738_572_998);
        let outcome = wall_case(Probe::Tool, q0, dq, span, offset, 0.0).unwrap();
        assert!(!outcome.exact && outcome.hit);
        let e = outcome.first.unwrap();
        assert!(e.approximate && e.contact);
        // Here the sampled time is right all the same: the gap only
        // shrinks, so there is no earlier touch to miss. The reference is
        // the bisected root of gap = tolerance.
        let model = model();
        let gap_at = |u: f64| {
            let q: [f64; 6] = std::array::from_fn(|k| q0[k] + u * dq[k]);
            outcome.y0 - Probe::Tool.top_y(&model, &q)
        };
        assert!((0..100).all(|i| gap_at(f64::from(i + 1) / 100.0) < gap_at(f64::from(i) / 100.0)));
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..60 {
            let mid = 0.5 * (lo + hi);
            if gap_at(mid) > 0.01 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let u_event = (e.t_enter - 10.0) / span;
        // Bisected to 1e-6 of the interval, from the side in contact.
        assert!(
            u_event >= lo - 1e-9 && u_event <= hi + 2e-6,
            "{u_event} against {hi}"
        );
    }

    proptest! {
        /// Conservative advancement never reports a contact later than a
        /// brute-force sweep with a fine step finds it, and never misses
        /// one. See `wall_case` and `Probe`.
        #[test]
        fn ca_is_never_late(
            probe in prop_oneof![Just(Probe::Tool), Just(Probe::Cube)],
            q0 in prop::array::uniform6(-1.2_f64..1.2),
            dq in prop::array::uniform6(-0.4_f64..0.4),
            span in 0.004_f64..0.06,
            offset in prop_oneof![-5.0_f64..0.0, 0.0_f64..30.0, 0.0_f64..600.0],
            clearance in prop_oneof![Just(0.0_f64), 0.5_f64..20.0],
        ) {
            let outcome = wall_case(probe, q0, dq, span, offset, clearance);
            prop_assert!(outcome.is_ok(), "{}", outcome.err().unwrap_or_default());
        }
    }

    #[test]
    fn ca_battery_is_mostly_exact_and_often_hits() {
        // `wall_case` leaves the timing unchecked when advancement gave
        // up. This fixed battery shows that this is the exception, and
        // that the cases do reach the wall, so `ca_is_never_late` checks
        // what its name says.
        let mut rng = Lcg::new(0x00C0_111D_E5CE_4E01);
        let (mut exact, mut hits, mut exact_hits) = (0_u32, 0_u32, 0_u32);
        const CASES: u32 = 300;
        for case in 0..CASES {
            let q0: [f64; 6] = std::array::from_fn(|_| 1.2 * rng.unit());
            let dq: [f64; 6] = std::array::from_fn(|_| 0.4 * rng.unit());
            let span = 0.032 + 0.028 * rng.unit();
            let offset = match case % 3 {
                0 => -2.5 + 2.5 * rng.unit(),
                1 => 15.0 + 15.0 * rng.unit(),
                _ => 300.0 + 300.0 * rng.unit(),
            };
            let clearance = if case % 2 == 0 {
                0.0
            } else {
                10.25 + 9.75 * rng.unit()
            };
            let probe = if case % 4 < 2 {
                Probe::Tool
            } else {
                Probe::Cube
            };
            let outcome = wall_case(probe, q0, dq, span, offset, clearance)
                .unwrap_or_else(|what| panic!("case {case} ({probe:?}): {what}"));
            exact += u32::from(outcome.exact);
            hits += u32::from(outcome.hit);
            exact_hits += u32::from(outcome.exact && outcome.hit);
        }
        // Measured: 298 exact, 186 that reached the wall, 184 both.
        assert!(
            exact * 10 >= CASES * 9,
            "only {exact} of {CASES} cases ended without sampling"
        );
        assert!(
            hits * 3 >= CASES,
            "only {hits} of {CASES} cases reached the wall"
        );
        assert!(
            exact_hits * 4 >= CASES,
            "only {exact_hits} of {CASES} exact cases reached the wall"
        );
    }

    #[test]
    fn exit_time_is_bisected_to_tolerance() {
        let scene = scripted_scene();
        let run = axis1_run(0.5, 2.0, 0.02);
        // The tool is past the wall's far face (y = 1200) at this time.
        let exact = exit_angle(&tool_corners(), 1200.0).unwrap() / 0.5;
        assert!((exact - 1.750_196_9).abs() < 1e-6, "{exact}");
        // Leaving is seen once the gap is above the contact tolerance,
        // 0.01 mm at about 1 m/s: within 2e-5 s after the exact time.
        let lag = 2e-5;
        for exit_tol in [1e-4, 1e-6, 5e-3] {
            let opts = SweepOptions {
                exit_tol_s: exit_tol,
                ..SweepOptions::default()
            };
            let report = scene.sweep(&run, &opts, None);
            let tool = events_of(&report, TOOL, WALL);
            assert_eq!(tool.len(), 1);
            let exit = tool[0].t_exit.unwrap();
            assert!(
                exit >= exact - 1e-9 && exit <= exact + exit_tol + lag,
                "exit tolerance {exit_tol}: {exit} against {exact}"
            );
        }
        // A tolerance that is not a positive number is the default.
        let default = scene.sweep(&run, &SweepOptions::default(), None);
        for bad in [0.0, -1.0, f64::NAN] {
            let opts = SweepOptions {
                exit_tol_s: bad,
                ..SweepOptions::default()
            };
            assert_eq!(scene.sweep(&run, &opts, None), default);
        }
    }

    #[test]
    fn starts_in_contact_is_reported_at_t0() {
        let scene = scripted_scene();
        // From 0.6 rad on: the tool (in from 0.550 rad) is already in the
        // wall, link 6 (0.645 rad) is not yet.
        let run: Vec<Sample> = axis1_run(0.5, 0.4, 0.02)
            .into_iter()
            .map(|s| Sample {
                t: 7.0 + s.t,
                joints: [0.6 + s.joints[0], 0.0, 0.0, 0.0, 0.0, 0.0],
            })
            .collect();
        let report = scene.sweep(&run, &SweepOptions::default(), None);
        let tool = events_of(&report, TOOL, WALL);
        assert_eq!(tool.len(), 1);
        assert!(tool[0].starts_in_contact && tool[0].contact && !tool[0].approximate);
        assert_eq!(tool[0].t_enter, 7.0);
        assert_eq!(tool[0].t_contact, Some(7.0));
        assert_eq!(tool[0].min_distance, 0.0);
        let link6 = events_of(&report, BodyKey::Link(6), WALL);
        assert_eq!(link6.len(), 1);
        assert!(!link6[0].starts_in_contact);
        let exact = 7.0 + (enter_angle(&scripted_link6(), 1000.0).unwrap() - 0.6) / 0.5;
        assert!(
            link6[0].t_enter <= exact + 1e-9 && link6[0].t_enter >= exact - 1e-4,
            "{} against {exact}",
            link6[0].t_enter
        );
        // A run of one sample is that pose.
        let one = scene.sweep(&run[..1], &SweepOptions::default(), None);
        assert_eq!(one.intervals, 0);
        assert_eq!(one.events.len(), 1);
        assert_eq!((one.events[0].a, one.events[0].b), (TOOL, WALL));
        assert!(one.events[0].starts_in_contact);
        assert_eq!((one.events[0].t_enter, one.events[0].t_exit), (7.0, None));
    }

    fn scripted_link6() -> [DVec3; 8] {
        box_corners(
            DVec3::new(1552.0, -63.0, 1702.0),
            DVec3::new(1580.0, 63.0, 1828.0),
        )
    }

    #[test]
    fn near_miss_with_clearance_reports_min_distance() {
        let scene = scripted_scene();
        // Out to 0.54 rad and back: the tool stops short of the wall
        // (it would touch at 0.550 rad).
        let up = axis1_run(0.5, 1.08, 0.02);
        let mut run = up.clone();
        run.extend(up.iter().rev().skip(1).map(|s| Sample {
            t: 2.16 - s.t,
            joints: s.joints,
        }));
        let corner = DVec3::new(1880.0, 20.0, 0.0);
        let nearest = 1000.0 - (corner.x * 0.54_f64.sin() + corner.y * 0.54_f64.cos());
        assert!(nearest > 16.0 && nearest < 17.0, "{nearest}");
        // No clearance: nothing to report.
        assert_eq!(
            scene.sweep(&run, &SweepOptions::default(), None).events,
            Vec::new()
        );
        // A clearance the tool never gets inside: nothing either.
        let opts = SweepOptions {
            clearance_mm: 15.0,
            ..SweepOptions::default()
        };
        assert_eq!(scene.sweep(&run, &opts, None).events, Vec::new());
        // 20 mm: one near miss of the tool.
        let opts = SweepOptions {
            clearance_mm: 20.0,
            ..SweepOptions::default()
        };
        let report = scene.sweep(&run, &opts, None);
        assert_eq!(report.events.len(), 1, "{:?}", report.events);
        let e = report.events[0];
        assert_eq!((e.a, e.b), (TOOL, WALL));
        assert!(!e.contact && !e.starts_in_contact && !e.approximate);
        assert_eq!(e.t_contact, None);
        // The smallest distance is at the turning sample.
        assert!(
            (e.min_distance - nearest).abs() < 1e-6,
            "{} against {nearest}",
            e.min_distance
        );
        // In when the corner is 20 mm from the face, out when it is
        // 20.01 mm away again on the way back.
        let t_in = angle_to_reach(corner, 980.0).unwrap() / 0.5;
        assert!(
            e.t_enter <= t_in + 1e-9 && e.t_enter >= t_in - 1e-4,
            "{} against {t_in}",
            e.t_enter
        );
        let t_out = 2.16 - t_in;
        let exit = e.t_exit.unwrap();
        assert!(
            exit >= t_out - 1e-9 && exit <= t_out + 1e-4 + 2e-5,
            "{exit} against {t_out}"
        );
        // The place is midway between the tool's corner and the wall.
        assert!((e.point.y - 990.0).abs() < 0.02, "{}", e.point);
    }

    #[test]
    fn a_collision_inside_a_clearance_stretch_is_a_contact() {
        let scene = scripted_scene();
        // Two samples only: the tool goes through the wall between them,
        // and no sample falls inside the stretch.
        let run = [
            Sample {
                t: 0.0,
                joints: [0.0; 6],
            },
            Sample {
                t: 2.0,
                joints: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            },
        ];
        let opts = SweepOptions {
            clearance_mm: 5.0,
            ..SweepOptions::default()
        };
        let report = scene.sweep(&run, &opts, None);
        let tool = events_of(&report, TOOL, WALL);
        assert_eq!(tool.len(), 1);
        let e = tool[0];
        let corners = tool_corners();
        let t_near = enter_angle(&corners, 995.0).unwrap() / 0.5;
        let t_touch = enter_angle(&corners, 1000.0).unwrap() / 0.5;
        assert!(e.contact && !e.approximate, "{e:?}");
        assert!(
            e.t_enter <= t_near + 1e-9 && e.t_enter >= t_near - 1e-4,
            "{} against {t_near}",
            e.t_enter
        );
        let touch = e.t_contact.unwrap();
        assert!(
            touch <= t_touch + 1e-9 && touch >= t_touch - 1e-4,
            "{touch} against {t_touch}"
        );
        assert!(touch > e.t_enter + 1e-3);
        assert!(e.min_distance <= 0.01);
        // The place is the contact, on the wall's face, not where the
        // clearance was entered.
        assert!((e.point.y - 1000.0).abs() <= 0.02, "{}", e.point);
        // With no clearance the stretch is the contact itself.
        let plain = scene.sweep(&run, &SweepOptions::default(), None);
        let p = events_of(&plain, TOOL, WALL)[0];
        assert_eq!(p.t_contact, Some(p.t_enter));
        assert!(p.t_enter <= t_touch + 1e-9 && p.t_enter >= t_touch - 1e-4);
        // All four bodies that reach the wall are contacts.
        assert_eq!(report.events.len(), 4);
        assert!(report.events.iter().all(|e| e.contact));
    }

    #[test]
    fn stop_flag_returns_a_stopped_partial_report() {
        let scene = scripted_scene();
        let run = axis1_run(0.5, 2.0, 0.02);
        let opts = SweepOptions::default();
        let stop = AtomicBool::new(false);
        let full = scene.sweep(&run, &opts, Some(&stop));
        assert!(!full.stopped);
        assert_eq!((full.intervals, full.events.len()), (100, 4));
        stop.store(true, Ordering::Relaxed);
        let chunk = scene.sweep_range(&run, 0..run.len(), &opts, Some(&stop));
        assert!(chunk.stopped);
        assert_eq!(
            (chunk.intervals, chunk.events.len(), chunk.pairs_tested),
            (0, 0, 0)
        );
        // A stopped chunk among finished ones marks the whole report.
        let ranges = chunk_ranges(run.len(), 4);
        let chunks: Vec<Chunk> = ranges
            .iter()
            .enumerate()
            .map(|(i, r)| scene.sweep_range(&run, r.clone(), &opts, (i == 2).then_some(&stop)))
            .collect();
        let partial = merge_chunks(chunks, opts.max_events);
        assert!(partial.stopped);
        // The report ends with the stopped chunk: the two chunks before
        // it (0 to 1 s, no contact yet) and nothing of the one after it,
        // whose stretches could not be joined to their beginnings.
        assert_eq!(partial.intervals, 50);
        assert_eq!(partial.events, Vec::new());
        let chunks: Vec<Chunk> = ranges
            .iter()
            .enumerate()
            .map(|(i, r)| scene.sweep_range(&run, r.clone(), &opts, (i == 3).then_some(&stop)))
            .collect();
        let partial = merge_chunks(chunks, opts.max_events);
        assert!(partial.stopped);
        assert_eq!(partial.intervals, 75);
        assert_eq!(partial.events.len(), 4);
        // The fourth chunk would have found the two exits.
        assert!(partial.events.iter().all(|e| e.t_exit.is_none()));
    }

    #[test]
    fn self_collision_contact_time_is_never_late() {
        let model = model();
        let scene =
            CollisionScene::new(&model, Pose::IDENTITY, scripted_bodies(&model), Vec::new());
        let link4 = box_corners(
            DVec3::new(430.0, -100.0, 1680.0),
            DVec3::new(1460.0, 100.0, 1850.0),
        );
        let link6 = scripted_link6();
        // The wrist bends to 126 degrees in one second while axes 1 to 3
        // move as well (they carry both bodies and change nothing).
        let end = [0.4, -0.2, 0.3, 0.0, 2.2, 0.0];
        let q_at = |u: f64| -> [f64; 6] { std::array::from_fn(|k| u * end[k]) };
        let gap_at = |u: f64| {
            let t = fk::link_transforms(&model, &q_at(u));
            box_gap(
                &link4.map(|c| t[4].transform_point(c)),
                &link6.map(|c| t[6].transform_point(c)),
            )
        };
        // The reference: the first of 100 000 steps at which the boxes
        // overlap by the separating-axis test.
        let n = 100_000_u32;
        let u_ref = (0..=n)
            .map(|i| f64::from(i) / f64::from(n))
            .find(|u| gap_at(*u) <= 0.0)
            .expect("the flange reaches the fork");
        for samples in [2_u32, 51] {
            let run: Vec<Sample> = (0..samples)
                .map(|i| {
                    let u = f64::from(i) / f64::from(samples - 1);
                    Sample {
                        t: u,
                        joints: q_at(u),
                    }
                })
                .collect();
            let report = scene.sweep(&run, &SweepOptions::default(), None);
            assert_eq!(
                report.events.len(),
                1,
                "{samples} samples: {:?}",
                report.events
            );
            let e = report.events[0];
            assert_eq!((e.a, e.b), (BodyKey::Link(4), BodyKey::Link(6)));
            assert!(e.contact && !e.approximate && !e.starts_in_contact);
            assert!(
                e.t_enter <= u_ref + 1e-9,
                "{samples} samples: late, {} against {u_ref}",
                e.t_enter
            );
            // Not early: the boxes are within the tolerance then, and
            // were clear of each other a millisecond before.
            assert!(gap_at(e.t_enter) <= 0.01 + 1e-6, "{}", gap_at(e.t_enter));
            assert!(
                gap_at(e.t_enter - 1e-3) > 0.01,
                "{}",
                gap_at(e.t_enter - 1e-3)
            );
            assert_eq!(e.t_exit, None);
        }
    }

    /// One 20 mm cube on link 1, a metre out along X.
    fn cube_scene(parts: Vec<StaticBody>) -> CollisionScene {
        let model = model();
        let cube = MovingBody::link(
            1,
            vec![cuboid([990.0, -10.0, 490.0], [1010.0, 10.0, 510.0])],
        );
        CollisionScene::new(&model, Pose::IDENTITY, vec![cube], parts)
    }

    /// The cube's leading corner (highest y while turning up from 0) and
    /// its trailing corner (lowest y).
    const CUBE_FRONT: DVec3 = DVec3::new(1010.0, 10.0, 0.0);
    const CUBE_BACK: DVec3 = DVec3::new(990.0, -10.0, 0.0);

    #[test]
    fn a_touch_reached_at_the_last_sample_is_reported() {
        // The run ends with the cube 0.005 mm short of a wall: inside
        // the contact tolerance, so the last pose is a contact. The
        // advancement's last jump goes past the end of the interval
        // without testing it; the test of the last sample finds it.
        let scene = cube_scene(vec![box_part(
            1,
            [800.0, 300.0, 400.0],
            [1200.0, 350.0, 600.0],
        )]);
        let last = angle_to_reach(CUBE_FRONT, 300.0 - 0.005).unwrap();
        let pair = (BodyKey::Link(1), WALL);
        assert_eq!(
            scene
                .check_pose(&[last, 0.0, 0.0, 0.0, 0.0, 0.0], 0.0)
                .len(),
            1
        );
        for samples in [2_u32, 11] {
            let run: Vec<Sample> = (0..samples)
                .map(|i| {
                    let u = f64::from(i) / f64::from(samples - 1);
                    Sample {
                        t: u,
                        joints: [u * last, 0.0, 0.0, 0.0, 0.0, 0.0],
                    }
                })
                .collect();
            let report = scene.sweep(&run, &SweepOptions::default(), None);
            assert_eq!(
                report.events.len(),
                1,
                "{samples} samples: {:?}",
                report.events
            );
            let e = report.events[0];
            assert_eq!((e.a, e.b), pair);
            assert!(e.contact && !e.approximate && !e.starts_in_contact);
            assert_eq!(e.t_exit, None);
            // 0.01 mm from the wall is 1e-5 s before the end here.
            let first = angle_to_reach(CUBE_FRONT, 300.0 - 0.01).unwrap() / last;
            assert!(
                e.t_enter <= 1.0 && e.t_enter >= first - 1e-9,
                "{} against {first}",
                e.t_enter
            );
            assert!(
                e.min_distance > 0.0 && e.min_distance <= 0.01,
                "{}",
                e.min_distance
            );
            // In chunks the same report.
            for chunks in [2, 5] {
                if run.len() <= chunks {
                    continue;
                }
                let parts: Vec<Chunk> = chunk_ranges(run.len(), chunks)
                    .into_iter()
                    .map(|r| scene.sweep_range(&run, r, &SweepOptions::default(), None))
                    .collect();
                assert_eq!(merge_chunks(parts, 200), report);
            }
        }
    }

    #[test]
    fn a_second_entry_in_one_interval_is_a_new_event_unless_it_follows_at_once() {
        // Two thin walls in one part, 30 mm apart. The 20 mm cube goes
        // through the first, is clear for a moment, and goes through the
        // second, all between two samples.
        let mut mesh = Mesh::cuboid(
            Vec3::new(800.0, 100.0, 400.0),
            Vec3::new(1200.0, 105.0, 600.0),
        );
        mesh.append_transformed(
            &Mesh::cuboid(
                Vec3::new(800.0, 135.0, 400.0),
                Vec3::new(1200.0, 140.0, 600.0),
            ),
            Mat4::IDENTITY,
        )
        .unwrap();
        let part = StaticBody {
            key: WALL,
            mesh: Arc::new(TriMesh::new(Arc::new(mesh)).unwrap()),
            world: Pose::IDENTITY,
        };
        assert!(part.mesh.is_closed());
        let scene = cube_scene(vec![part]);
        let end = 0.156;
        let run = [
            Sample {
                t: 0.0,
                joints: [0.0; 6],
            },
            Sample {
                t: 1.0,
                joints: [end, 0.0, 0.0, 0.0, 0.0, 0.0],
            },
        ];
        let in_a = angle_to_reach(CUBE_FRONT, 100.0).unwrap() / end;
        let out_a = angle_to_reach(CUBE_BACK, 105.0).unwrap() / end;
        let in_b = angle_to_reach(CUBE_FRONT, 135.0).unwrap() / end;
        let out_b = angle_to_reach(CUBE_BACK, 140.0).unwrap() / end;
        assert!(in_a < out_a && out_a < in_b && in_b < out_b && out_b < 1.0);
        // The first step of the exit bisection lands in the gap between
        // the walls, so the first exit is found.
        let mid = 0.5 * (in_a + 1.0);
        assert!(
            mid > out_a + 0.01 && mid < in_b - 0.005,
            "{out_a} {mid} {in_b}"
        );
        assert!(in_b - out_a > 0.04 && in_b - out_a < 0.06);

        // Exits found to 0.01 s: the gap of 0.05 s separates two events.
        let opts = SweepOptions {
            exit_tol_s: 0.01,
            ..SweepOptions::default()
        };
        let report = scene.sweep(&run, &opts, None);
        assert_eq!(report.events.len(), 2, "{:?}", report.events);
        let (a, b) = (report.events[0], report.events[1]);
        assert!(
            a.t_enter <= in_a + 1e-9 && a.t_enter >= in_a - 1e-4,
            "{} against {in_a}",
            a.t_enter
        );
        let exit_a = a.t_exit.unwrap();
        assert!(
            exit_a >= out_a - 1e-9 && exit_a <= out_a + 0.01 + 1e-3,
            "{exit_a} against {out_a}"
        );
        assert!(
            b.t_enter <= in_b + 1e-9 && b.t_enter >= in_b - 1e-4,
            "{} against {in_b}",
            b.t_enter
        );
        let exit_b = b.t_exit.unwrap();
        assert!(
            exit_b >= out_b - 1e-9 && exit_b <= out_b + 0.01 + 1e-3,
            "{exit_b} against {out_b}"
        );
        assert!(!a.approximate && !b.approximate && a.contact && b.contact);

        // Exits found to 0.1 s only: the second wall follows the first
        // exit within that, so it is one stretch.
        let opts = SweepOptions {
            exit_tol_s: 0.1,
            ..SweepOptions::default()
        };
        let report = scene.sweep(&run, &opts, None);
        assert_eq!(report.events.len(), 1, "{:?}", report.events);
        let e = report.events[0];
        assert!(e.t_enter <= in_a + 1e-9 && e.t_enter >= in_a - 1e-4);
        let exit = e.t_exit.unwrap();
        assert!(
            exit >= out_b - 1e-9 && exit <= out_b + 0.1 + 1e-3,
            "{exit} against {out_b}"
        );
        assert!(!e.approximate && e.contact);
    }

    #[test]
    fn every_pass_through_a_comb_is_its_own_event() {
        // A comb of 150 walls, 1 mm thick and 4 mm apart, and a 1 mm cube
        // that goes through all of them.
        let mut mesh = Mesh::cuboid(Vec3::new(0.0, 100.0, -50.0), Vec3::new(1200.0, 101.0, 50.0));
        for k in 1..150_u8 {
            let y = 100.0 + 4.0 * f32::from(k);
            mesh.append_transformed(
                &Mesh::cuboid(Vec3::new(0.0, y, -50.0), Vec3::new(1200.0, y + 1.0, 50.0)),
                Mat4::IDENTITY,
            )
            .unwrap();
        }
        let comb = StaticBody {
            key: WALL,
            mesh: Arc::new(TriMesh::new(Arc::new(mesh)).unwrap()),
            world: Pose::IDENTITY,
        };
        let model = model();
        let cube = MovingBody::link(1, vec![cuboid([999.5, -0.5, -0.5], [1000.5, 0.5, 0.5])]);
        let scene = CollisionScene::new(&model, Pose::IDENTITY, vec![cube], vec![comb]);
        // To 0.8 rad: the cube's y goes from 0 to about 717, past every
        // wall (the last one ends at 697). In 2000 samples the cube moves
        // 0.4 mm or less between two samples, so a sample falls into
        // every 2 mm gap between two walls.
        let fine: Vec<Sample> = (0..=2000_u32)
            .map(|i| {
                let u = f64::from(i) / 2000.0;
                Sample {
                    t: u,
                    joints: [0.8 * u, 0.0, 0.0, 0.0, 0.0, 0.0],
                }
            })
            .collect();
        let report = scene.sweep(&fine, &SweepOptions::default(), None);
        assert_eq!((report.events.len(), report.ca_fallbacks), (150, 0));
        let front = DVec3::new(1000.5, 0.5, 0.0);
        for (k, e) in (0_u8..).zip(&report.events) {
            let exact = angle_to_reach(front, 100.0 + 4.0 * f64::from(k)).unwrap() / 0.8;
            assert!(
                e.t_enter <= exact + 1e-9 && e.t_enter >= exact - 1e-4,
                "wall {k}: {} against {exact}",
                e.t_enter
            );
            assert!(e.t_exit.is_some() && e.contact && !e.approximate);
        }
        // With two samples only, the walls are still found from the first
        // on and to the last, but the exit bisection steps over the gaps
        // between some of them: fewer, longer stretches.
        let run = [fine[0], fine[2000]];
        let coarse = scene.sweep(&run, &SweepOptions::default(), None);
        assert!(!coarse.events.is_empty() && coarse.events.len() < 150);
        let (first, last) = (coarse.events[0], coarse.events[coarse.events.len() - 1]);
        let first_wall = angle_to_reach(front, 100.0).unwrap() / 0.8;
        assert!(first.t_enter <= first_wall + 1e-9 && first.t_enter >= first_wall - 1e-4);
        let back = DVec3::new(999.5, -0.5, 0.0);
        let last_out = angle_to_reach(back, 697.0).unwrap() / 0.8;
        let exit = last.t_exit.unwrap();
        assert!(
            exit >= last_out - 1e-9 && exit <= last_out + 2e-4,
            "{exit} against {last_out}"
        );
    }

    #[test]
    fn a_ninth_stretch_in_one_interval_is_left_out_and_the_report_says_so() {
        // Nine thin walls, each nearer the end of the interval than the
        // one before by a factor of 2.2, so that every exit bisection
        // begins in the gap before the next wall and finds its own wall's
        // exit: nine separate stretches between two samples. Eight are
        // followed.
        let front = DVec3::new(1000.1, 0.1, 0.0);
        let back = DVec3::new(999.9, -0.1, 0.0);
        let end = 0.6_f64;
        let y_front = |u: f64| front.x * (end * u).sin() + front.y * (end * u).cos();
        let starts: Vec<f64> = (0..9_i32).map(|k| 1.0 - 0.9 / 2.2_f64.powi(k)).collect();
        let mut mesh: Option<Mesh> = None;
        let mut faces = Vec::new();
        for u in &starts {
            #[allow(clippy::cast_possible_truncation)]
            let y = y_front(*u) as f32;
            faces.push(f64::from(y));
            let wall = Mesh::cuboid(Vec3::new(0.0, y, -50.0), Vec3::new(1200.0, y + 0.2, 50.0));
            match mesh.as_mut() {
                Some(mesh) => mesh.append_transformed(&wall, Mat4::IDENTITY).unwrap(),
                None => mesh = Some(wall),
            }
        }
        let comb = StaticBody {
            key: WALL,
            mesh: Arc::new(TriMesh::new(Arc::new(mesh.unwrap())).unwrap()),
            world: Pose::IDENTITY,
        };
        let model = model();
        let cube = MovingBody::link(1, vec![cuboid([999.9, -0.1, -0.1], [1000.1, 0.1, 0.1])]);
        let scene = CollisionScene::new(&model, Pose::IDENTITY, vec![cube], vec![comb]);
        // When the cube reaches each wall and when it is past it.
        let t_in: Vec<f64> = faces
            .iter()
            .map(|y| angle_to_reach(front, *y).unwrap() / end)
            .collect();
        let t_out: Vec<f64> = faces
            .iter()
            .map(|y| angle_to_reach(back, *y + 0.2).unwrap() / end)
            .collect();
        for k in 0..8 {
            // The first step of wall k's exit bisection is clear of both
            // wall k and wall k + 1, by more than 0.05 mm of travel.
            let mid = 0.5 * (t_in[k] + 1.0);
            assert!(
                mid > t_out[k] + 1e-4 && mid < t_in[k + 1] - 1e-4,
                "wall {k}: {} {mid} {}",
                t_out[k],
                t_in[k + 1]
            );
        }
        assert!(t_out[8] < 1.0 - 1e-4);
        let run = [
            Sample {
                t: 0.0,
                joints: [0.0; 6],
            },
            Sample {
                t: 1.0,
                joints: [end, 0.0, 0.0, 0.0, 0.0, 0.0],
            },
        ];
        let opts = SweepOptions {
            exit_tol_s: 1e-5,
            ..SweepOptions::default()
        };
        let report = scene.sweep(&run, &opts, None);
        assert_eq!(report.events.len(), 8, "{:?}", report.events);
        assert_eq!(report.ca_fallbacks, 1);
        for (k, e) in report.events.iter().enumerate() {
            assert!(
                e.t_enter <= t_in[k] + 1e-9 && e.t_enter >= t_in[k] - 1e-4,
                "wall {k}: {} against {}",
                e.t_enter,
                t_in[k]
            );
            let exit = e.t_exit.unwrap();
            assert!(
                exit >= t_out[k] - 1e-9 && exit <= t_out[k] + 1e-4,
                "wall {k}: {exit}"
            );
            // Only the last one carries the mark.
            assert_eq!(e.approximate, k == 7, "wall {k}");
        }
        // In samples fine enough to hold one wall each (the last two are
        // 0.0011 s apart), all nine are found and nothing is left out.
        let fine: Vec<Sample> = (0..=2000_u32)
            .map(|i| {
                let u = f64::from(i) / 2000.0;
                Sample {
                    t: u,
                    joints: [end * u, 0.0, 0.0, 0.0, 0.0, 0.0],
                }
            })
            .collect();
        let report = scene.sweep(&fine, &opts, None);
        assert_eq!((report.events.len(), report.ca_fallbacks), (9, 0));
        assert!(report.events.iter().all(|e| !e.approximate));
    }

    #[test]
    fn cap_fallback_marks_the_event_approximate() {
        // The tool slides under a ceiling 0.02 mm above its top face:
        // clear, but so close that advancement creeps (each jump is 0.02
        // mm of a bound of over 3 m) and gives up. Past y = 600 the
        // ceiling is 0.005 mm above the tool: a contact, found by the
        // sampling that takes over, and marked approximate.
        let top = 1785.0_f32;
        let mut mesh = Mesh::cuboid(
            Vec3::new(0.0, -100.0, top + 0.02),
            Vec3::new(2500.0, 600.0, 1900.0),
        );
        mesh.append_transformed(
            &Mesh::cuboid(
                Vec3::new(0.0, 600.0, top + 0.005),
                Vec3::new(2500.0, 2500.0, 1900.0),
            ),
            Mat4::IDENTITY,
        )
        .unwrap();
        let part = StaticBody {
            key: WALL,
            mesh: Arc::new(TriMesh::new(Arc::new(mesh)).unwrap()),
            world: Pose::IDENTITY,
        };
        let scene = tool_scene(vec![part]);
        // The gaps as the f32 mesh has them.
        let (high, low) = (
            f64::from(top + 0.02) - 1785.0,
            f64::from(top + 0.005) - 1785.0,
        );
        assert!(high > 0.015 && low > 0.001 && low < 0.009, "{high} {low}");
        assert_eq!(scene.check_pose(&[0.0; 6], 0.0), Vec::new());
        let run = [
            Sample {
                t: 0.0,
                joints: [0.0; 6],
            },
            Sample {
                t: 1.0,
                joints: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            },
        ];
        let report = scene.sweep(&run, &SweepOptions::default(), None);
        assert_eq!(report.events.len(), 1, "{:?}", report.events);
        let e = report.events[0];
        assert!(e.approximate, "{e:?}");
        assert_eq!(report.ca_fallbacks, 1);
        assert!(e.contact && !e.starts_in_contact);
        // The tool's leading corner passes y = 600 at this angle; the
        // lower ceiling is within the tolerance a hair before that.
        let exact = angle_to_reach(DVec3::new(1880.0, 20.0, 0.0), 600.0).unwrap();
        assert!(
            (e.t_enter - exact).abs() < 1e-4,
            "{} against {exact}",
            e.t_enter
        );
        assert!(
            (e.min_distance - low).abs() < 1e-6,
            "{} against {low}",
            e.min_distance
        );
        // Only the high ceiling over the whole way: creeping, giving up,
        // sampling, and still no event.
        let high_only = box_part(1, [0.0, -100.0, top + 0.02], [2500.0, 2500.0, 1900.0]);
        let report = tool_scene(vec![high_only]).sweep(&run, &SweepOptions::default(), None);
        assert_eq!(report.events, Vec::new());
        // The report says that sampling stood in for the proof.
        assert_eq!((report.pairs_tested, report.ca_fallbacks), (1, 1));
        // 100 mm of air instead: advancement gets through on its own
        // (about 35 jumps of 100 mm against a bound of 3.5 m).
        let clear = box_part(1, [0.0, -100.0, top + 100.0], [2500.0, 2500.0, 1900.0]);
        let report = tool_scene(vec![clear]).sweep(&run, &SweepOptions::default(), None);
        assert_eq!(report.events, Vec::new());
        assert_eq!((report.pairs_tested, report.ca_fallbacks), (1, 0));
    }

    /// A run that swings axis 1 between 0.5 and 0.6 rad, so the tool
    /// (in the wall from 0.550 rad) goes in and out ten times.
    fn zigzag_run() -> Vec<Sample> {
        (0..=200_u32)
            .map(|i| {
                let phase = f64::from(i % 20) / 20.0;
                let swing = if phase <= 0.5 {
                    2.0 * phase
                } else {
                    2.0 - 2.0 * phase
                };
                Sample {
                    t: 0.02 * f64::from(i),
                    joints: [0.5 + 0.1 * swing, 0.0, 0.0, 0.0, 0.0, 0.0],
                }
            })
            .collect()
    }

    #[test]
    fn merge_joins_stretches_and_truncates_like_a_single_sweep() {
        let scene = scripted_scene();
        let run = zigzag_run();
        for clearance in [0.0, 5.0] {
            let opts = SweepOptions {
                clearance_mm: clearance,
                ..SweepOptions::default()
            };
            let single = scene.sweep(&run, &opts, None);
            assert_eq!(single.events.len(), 10, "{:?}", single.events);
            assert!(
                single
                    .events
                    .iter()
                    .all(|e| (e.a, e.b) == (TOOL, WALL) && e.contact)
            );
            assert!(
                single
                    .events
                    .iter()
                    .all(|e| e.t_exit.is_some() && !e.starts_in_contact)
            );
            assert!(!single.truncated);
            assert_eq!(single.intervals, 200);
            // Each stretch lasts about 0.2 s, ten intervals: with 50
            // chunks of four intervals every stretch spans several.
            for chunks in [2, 3, 7, 50, 200] {
                let parts: Vec<Chunk> = chunk_ranges(run.len(), chunks)
                    .into_iter()
                    .map(|r| scene.sweep_range(&run, r, &opts, None))
                    .collect();
                assert_eq!(parts.len(), chunks);
                if chunks == 50 {
                    // Stretches do cross chunk ends.
                    assert!(parts.iter().filter(|c| !c.open_at_end.is_empty()).count() > 10);
                }
                assert_eq!(
                    merge_chunks(parts, opts.max_events),
                    single,
                    "{chunks} chunks, clearance {clearance}"
                );
            }
            // A cap of three keeps the first three, in one chunk or many.
            let capped = SweepOptions {
                max_events: 3,
                ..opts
            };
            let few = scene.sweep(&run, &capped, None);
            assert!(few.truncated);
            assert_eq!(few.events, single.events[..3]);
            for chunks in [4, 50] {
                let parts: Vec<Chunk> = chunk_ranges(run.len(), chunks)
                    .into_iter()
                    .map(|r| scene.sweep_range(&run, r, &capped, None))
                    .collect();
                assert_eq!(merge_chunks(parts, 3), few, "{chunks} chunks");
            }
            // No events kept at all is still a truncated report.
            let none = scene.sweep(
                &run,
                &SweepOptions {
                    max_events: 0,
                    ..opts
                },
                None,
            );
            assert!(none.truncated && none.events.is_empty());
        }
    }

    #[test]
    fn a_chunk_cap_keeps_what_the_merge_needs() {
        // A cap of one, in chunks: the first chunk with events keeps one
        // and says it dropped some; later chunks keep the events that
        // continue a stretch, so the merge can still end it.
        let scene = scripted_scene();
        let run = axis1_run(0.5, 2.0, 0.02);
        let opts = SweepOptions {
            max_events: 1,
            ..SweepOptions::default()
        };
        let single = scene.sweep(&run, &opts, None);
        assert!(single.truncated);
        assert_eq!(single.events.len(), 1);
        assert_eq!((single.events[0].a, single.events[0].b), (TOOL, WALL));
        let exit = single.events[0].t_exit.unwrap();
        assert!((exit - 1.7502).abs() < 1e-3, "{exit}");
        for chunks in [2, 4, 10, 100] {
            let parts: Vec<Chunk> = chunk_ranges(run.len(), chunks)
                .into_iter()
                .map(|r| scene.sweep_range(&run, r, &opts, None))
                .collect();
            assert_eq!(merge_chunks(parts, 1), single, "{chunks} chunks");
        }
    }

    /// A ceiling over the tool as it turns about axis 1, in strips along
    /// y: each `(y0, y1, gap)` hangs `gap` mm above the tool's top face.
    fn strip_ceiling(strips: &[(f32, f32, f32)]) -> StaticBody {
        let top = 1785.0_f32;
        let mut mesh: Option<Mesh> = None;
        for &(y0, y1, gap) in strips {
            let strip = Mesh::cuboid(Vec3::new(0.0, y0, top + gap), Vec3::new(2500.0, y1, 1900.0));
            match mesh.as_mut() {
                Some(mesh) => mesh.append_transformed(&strip, Mat4::IDENTITY).unwrap(),
                None => mesh = Some(strip),
            }
        }
        StaticBody {
            key: WALL,
            mesh: Arc::new(TriMesh::new(Arc::new(mesh.unwrap())).unwrap()),
            world: Pose::IDENTITY,
        }
    }

    /// Axis 1 at `angle` at the time `t`.
    fn axis1_at(t: f64, angle: f64) -> Sample {
        Sample {
            t,
            joints: [angle, 0.0, 0.0, 0.0, 0.0, 0.0],
        }
    }

    /// The run checked in `chunks` chunks and merged.
    fn in_chunks(
        scene: &CollisionScene,
        run: &[Sample],
        opts: &SweepOptions,
        chunks: usize,
    ) -> SweepReport {
        let parts: Vec<Chunk> = chunk_ranges(run.len(), chunks)
            .into_iter()
            .map(|r| scene.sweep_range(run, r, opts, None))
            .collect();
        merge_chunks(parts, opts.max_events)
    }

    /// The tool's lowest and highest y with axis 1 at `angle`.
    fn tool_y_range(angle: f64) -> (f64, f64) {
        let ys = tool_corners().map(|c| c.x * angle.sin() + c.y * angle.cos());
        (
            ys.iter().copied().fold(f64::INFINITY, f64::min),
            ys.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        )
    }

    #[test]
    fn a_sampled_return_after_a_chunk_end_stays_approximate() {
        // The tool turns back under a ceiling of four strips: touching
        // (0.005 mm), clear by a hair (0.02 mm), touching, clear by a
        // hair. It touches at the first two samples. After the second it
        // leaves, creeps under the second strip (advancement gives up) and
        // is found again under the third by sampling, within the exit
        // tolerance: the same stretch, now approximate. The second sample
        // is where two chunks meet.
        let scene = tool_scene(vec![strip_ceiling(&[
            (600.0, 2500.0, 0.005),
            (300.0, 600.0, 0.02),
            (100.0, 300.0, 0.003),
            (-100.0, 100.0, 0.02),
        ])]);
        let run = [axis1_at(0.0, 1.0), axis1_at(1.0, 0.9), axis1_at(2.0, 0.0)];
        // Where the tool is at the samples and at the exit bisection's
        // two steps (u = 0.5 and 0.75 of the second interval).
        assert!(tool_y_range(0.9).0 > 610.0 && tool_y_range(0.45).0 > 610.0);
        let (lo, hi) = tool_y_range(0.225);
        assert!(lo > 310.0 && hi < 590.0, "{lo} {hi}");
        let (lo, hi) = tool_y_range(0.0);
        assert!(lo > -90.0 && hi < 90.0, "{lo} {hi}");
        let opts = SweepOptions {
            exit_tol_s: 0.3,
            ..SweepOptions::default()
        };
        let single = scene.sweep(&run, &opts, None);
        assert_eq!(single.events.len(), 1, "{:?}", single.events);
        let e = single.events[0];
        assert!(e.starts_in_contact && e.contact, "{e:?}");
        assert_eq!((e.t_enter, e.t_exit), (0.0, Some(2.0)));
        assert!(e.approximate, "{e:?}");
        assert_eq!(single.ca_fallbacks, 1);
        // The first chunk ends at the second sample; the mark is in the
        // second chunk's event and has to reach the merged one.
        assert_eq!(in_chunks(&scene, &run, &opts, 2), single);
    }

    #[test]
    fn a_stretch_that_touched_is_not_searched_again_in_any_chunking() {
        // The same ceiling with a 5 mm clearance: the tool is within the
        // clearance all the way, one stretch, touching from the start.
        // Its third sample is under the strip that is clear by a hair, and
        // between the third and the fourth it passes the strip at 0.003
        // mm. One pass does not look for a touch in a stretch that has
        // touched. A chunk that begins at the third sample cannot know
        // that: it looks, creeps, samples and finds the strip. None of
        // that may reach the merged event.
        let scene = tool_scene(vec![strip_ceiling(&[
            (600.0, 2500.0, 0.005),
            (300.0, 600.0, 0.02),
            (100.0, 300.0, 0.003),
            (-100.0, 100.0, 0.02),
        ])]);
        let run = [
            axis1_at(0.0, 1.0),
            axis1_at(1.0, 0.5),
            axis1_at(2.0, 0.25),
            axis1_at(3.0, 0.0),
        ];
        assert!(tool_y_range(0.5).0 > 610.0);
        let (lo, hi) = tool_y_range(0.25);
        assert!(lo > 310.0 && hi < 590.0, "{lo} {hi}");
        let opts = SweepOptions {
            clearance_mm: 5.0,
            ..SweepOptions::default()
        };
        let single = scene.sweep(&run, &opts, None);
        assert_eq!(single.events.len(), 1, "{:?}", single.events);
        let e = single.events[0];
        assert!(e.starts_in_contact && e.contact && !e.approximate, "{e:?}");
        assert_eq!((e.t_enter, e.t_contact, e.t_exit), (0.0, Some(0.0), None));
        // The smallest distance at the samples: the first strip's gap as
        // the f32 mesh has it.
        let first_strip = f64::from(1785.0_f32 + 0.005) - 1785.0;
        assert!(
            (e.min_distance - first_strip).abs() < 1e-6,
            "{} against {first_strip}",
            e.min_distance
        );
        assert_eq!(single.ca_fallbacks, 0);
        // The chunk of the last interval alone does find the lower strip,
        // by sampling, and keeps what its event is without that.
        let last = scene.sweep_range(&run, 2..4, &opts, None);
        assert_eq!(last.events.len(), 1);
        let found = last.events[0];
        assert!(found.approximate && found.contact && found.starts_in_contact);
        assert!(found.min_distance <= 0.01, "{found:?}");
        assert_eq!(last.continued.len(), 1);
        let kept = last.continued[0];
        assert_eq!((kept.a, kept.b, kept.approximate), (TOOL, WALL, false));
        let second_strip = f64::from(1785.0_f32 + 0.02) - 1785.0;
        assert!(
            (kept.min_distance - second_strip).abs() < 1e-6,
            "{} against {second_strip}",
            kept.min_distance
        );
        for chunks in 1..run.len() {
            assert_eq!(
                in_chunks(&scene, &run, &opts, chunks),
                single,
                "{chunks} chunks"
            );
        }

        // The smallest distance, the same way. A cube goes through two
        // thin fins, 1.6 mm of clearance. The first touch is found by a
        // jump from 1.6 mm away; the second sample is 0.4 mm short of the
        // second fin, and a chunk that begins there finds that fin by a
        // jump from 0.4 mm, which lands nearer. One pass never looks at
        // the second fin between the samples.
        let fin = |y: f32| Mesh::cuboid(Vec3::new(0.0, y, -50.0), Vec3::new(1200.0, y + 1.0, 50.0));
        let mut mesh = fin(100.0);
        mesh.append_transformed(&fin(126.0), Mat4::IDENTITY)
            .unwrap();
        let fins = StaticBody {
            key: WALL,
            mesh: Arc::new(TriMesh::new(Arc::new(mesh)).unwrap()),
            world: Pose::IDENTITY,
        };
        let scene = Probe::Cube.scene(vec![fins]);
        let run = [
            axis1_at(0.0, angle_to_reach(CUBE_FRONT, 90.0).unwrap()),
            axis1_at(1.0, angle_to_reach(CUBE_FRONT, 125.6).unwrap()),
            axis1_at(2.0, angle_to_reach(CUBE_BACK, 127.4).unwrap()),
        ];
        let opts = SweepOptions {
            clearance_mm: 1.6,
            ..SweepOptions::default()
        };
        let single = scene.sweep(&run, &opts, None);
        assert_eq!(single.events.len(), 1, "{:?}", single.events);
        let e = single.events[0];
        assert!(e.contact && !e.approximate && !e.starts_in_contact, "{e:?}");
        assert_eq!((e.t_exit, single.ca_fallbacks), (None, 0));
        let last = scene.sweep_range(&run, 1..3, &opts, None);
        assert_eq!((last.events.len(), last.continued.len()), (1, 1));
        let (found, kept) = (last.events[0], last.continued[0]);
        assert!(found.contact && !found.approximate, "{found:?}");
        // The later chunk's touch is the nearer one, by a wide margin...
        assert!(
            e.min_distance > 0.005 && found.min_distance < 0.004,
            "{} and {}",
            e.min_distance,
            found.min_distance
        );
        // ...and without it the chunk saw the two samples, 0.4 mm away.
        assert!(
            (kept.min_distance - 0.4).abs() < 1e-3,
            "{}",
            kept.min_distance
        );
        assert_eq!(in_chunks(&scene, &run, &opts, 2), single);
    }

    #[test]
    fn merge_takes_the_mark_of_a_continued_stretch() {
        // Built by hand: a contact still open at the end of the first
        // chunk, and the event at the first sample of the second.
        let pair = (TOOL, WALL);
        let event = |t_enter: f64, t_exit: Option<f64>, starts: bool, approximate: bool| Event {
            a: pair.0,
            b: pair.1,
            t_enter,
            t_exit,
            t_contact: Some(t_enter),
            point: DVec3::ZERO,
            min_distance: 0.0,
            contact: true,
            starts_in_contact: starts,
            approximate,
        };
        let chunk = |range: Range<usize>, events: Vec<Event>, open: bool| Chunk {
            range,
            events,
            continued: Vec::new(),
            open_at_end: if open { vec![pair] } else { Vec::new() },
            stopped: false,
            truncated: false,
            pairs_tested: 1,
            intervals: 1,
            invalid_intervals: 0,
            ca_fallbacks: 0,
        };
        let first = chunk(0..2, vec![event(0.5, None, false, false)], true);
        // No `continued` entry: the event's own mark counts.
        let second = chunk(1..3, vec![event(1.0, Some(1.5), true, true)], false);
        let report = merge_chunks(vec![first.clone(), second.clone()], 200);
        assert_eq!(report.events.len(), 1);
        let e = report.events[0];
        assert_eq!((e.t_enter, e.t_exit), (0.5, Some(1.5)));
        assert!(e.approximate && !e.starts_in_contact);
        // With an entry, the entry counts: a mark that stands without
        // the search for a touch is kept...
        let entry = |min_distance: f64, approximate: bool| Continued {
            a: pair.0,
            b: pair.1,
            min_distance,
            approximate,
        };
        let mut marked = second.clone();
        marked.continued = vec![entry(0.0, true)];
        let report = merge_chunks(vec![first.clone(), marked], 200);
        assert!(report.events[0].approximate);
        // ...and one that only the search for a touch gave is not, when
        // the stretch had touched before.
        let mut searched = second.clone();
        searched.continued = vec![entry(0.0, false)];
        let report = merge_chunks(vec![first.clone(), searched.clone()], 200);
        assert_eq!(report.events.len(), 1);
        assert!(!report.events[0].approximate);
        // It is kept when the stretch had not touched: then the search is
        // the one a single pass makes.
        let mut near_miss = first;
        near_miss.events[0].contact = false;
        near_miss.events[0].t_contact = None;
        near_miss.events[0].min_distance = 3.0;
        let report = merge_chunks(vec![near_miss, searched], 200);
        let e = report.events[0];
        assert!(e.approximate && e.contact);
        assert_eq!((e.t_contact, e.min_distance), (Some(1.0), 0.0));
    }

    #[test]
    fn a_sample_that_is_not_a_number_ends_the_stretches_before_it() {
        let scene = scripted_scene();
        let opts = SweepOptions::default();
        let run = axis1_run(0.5, 2.0, 0.02);
        let good = scene.sweep(&run, &opts, None);
        let good_tool = events_of(&good, TOOL, WALL);
        assert_eq!(good_tool.len(), 1);
        // The tool is in the wall from sample 55 to sample 87.
        assert!(good_tool[0].t_enter > run[54].t && good_tool[0].t_enter < run[56].t);
        let broken_at = |holes: &[usize]| {
            let mut broken = run.clone();
            for hole in holes {
                broken[*hole].joints[2] = f64::NAN;
            }
            broken
        };
        // Sample 60 is not a number: the stretch ends at sample 59, the
        // last one known, and a new one begins at sample 61.
        let report = scene.sweep(&broken_at(&[60]), &opts, None);
        assert_eq!(report.invalid_intervals, 2);
        let tool = events_of(&report, TOOL, WALL);
        assert_eq!(tool.len(), 2, "{tool:?}");
        assert_eq!(tool[0].t_enter, good_tool[0].t_enter);
        assert_eq!(tool[0].t_exit, Some(run[59].t));
        assert_eq!(tool[1].t_enter, run[61].t);
        assert_eq!(tool[1].t_exit, good_tool[0].t_exit);
        assert!(!tool[0].starts_in_contact && !tool[1].starts_in_contact);
        assert!(tool.iter().all(|e| e.contact && !e.approximate));
        // A sample alone between two that are not numbers is checked as a
        // pose.
        let report = scene.sweep(&broken_at(&[59, 61]), &opts, None);
        assert_eq!(report.invalid_intervals, 4);
        let tool = events_of(&report, TOOL, WALL);
        assert_eq!(tool.len(), 3, "{tool:?}");
        assert_eq!(tool[0].t_exit, Some(run[58].t));
        assert_eq!(
            (tool[1].t_enter, tool[1].t_exit),
            (run[60].t, Some(run[60].t))
        );
        assert_eq!(tool[2].t_enter, run[62].t);
        // In chunks the same report, wherever the chunks meet: at the
        // sample that is not a number (5 chunks meet at 60), beside it,
        // or at every sample (100 chunks).
        let cases: [&[usize]; 9] = [
            &[60],
            &[59],
            &[61],
            &[60, 61],
            &[59, 61],
            &[0],
            &[1],
            &[99],
            &[100],
        ];
        assert_eq!(chunk_ranges(run.len(), 5)[3], 60..81);
        for holes in cases {
            let broken = broken_at(holes);
            let single = scene.sweep(&broken, &opts, None);
            for chunks in [2, 3, 5, 10, 33, 100] {
                assert_eq!(
                    in_chunks(&scene, &broken, &opts, chunks),
                    single,
                    "{chunks} chunks, not numbers: {holes:?}"
                );
            }
        }

        // A run that begins in the wall, its second sample not a number:
        // the first sample is still reported.
        let inside: Vec<Sample> = axis1_run(0.5, 0.4, 0.02)
            .into_iter()
            .map(|s| axis1_at(7.0 + s.t, 0.6 + s.joints[0]))
            .collect();
        for hole in [1, 2] {
            let mut broken = inside.clone();
            broken[hole].t = f64::NAN;
            let single = scene.sweep(&broken, &opts, None);
            let tool = events_of(&single, TOOL, WALL);
            assert_eq!(tool.len(), 2, "{tool:?}");
            assert!(tool[0].starts_in_contact && !tool[1].starts_in_contact);
            assert_eq!(
                (tool[0].t_enter, tool[0].t_exit),
                (7.0, Some(inside[hole - 1].t))
            );
            assert_eq!(tool[1].t_enter, inside[hole + 1].t);
            for chunks in [2, 3, 7, 20] {
                assert_eq!(
                    in_chunks(&scene, &broken, &opts, chunks),
                    single,
                    "{chunks} chunks, sample {hole}"
                );
            }
        }

        // A touch reached exactly at the last sample before one that is
        // not a number: no interval after it tests that sample as its
        // start, so it is tested as a pose.
        let cube = cube_scene(vec![box_part(
            1,
            [800.0, 300.0, 400.0],
            [1200.0, 350.0, 600.0],
        )]);
        let last = angle_to_reach(CUBE_FRONT, 300.0 - 0.005).unwrap();
        let mut run: Vec<Sample> = (0..=10_u32)
            .map(|i| axis1_at(f64::from(i) / 10.0, f64::from(i) / 10.0 * last))
            .collect();
        run.push(axis1_at(1.1, f64::NAN));
        run.push(axis1_at(1.2, 0.0));
        let single = cube.sweep(&run, &opts, None);
        assert_eq!(single.events.len(), 1, "{:?}", single.events);
        let e = single.events[0];
        // 0.01 mm from the wall is 1e-5 s before that sample.
        assert!(e.t_enter <= 1.0 && e.t_enter > 1.0 - 2e-5, "{e:?}");
        assert_eq!(e.t_exit, Some(1.0));
        assert!(e.contact && !e.starts_in_contact && !e.approximate);
        for chunks in 2..run.len() {
            assert_eq!(
                in_chunks(&cube, &run, &opts, chunks),
                single,
                "{chunks} chunks"
            );
        }
    }

    #[test]
    fn chunk_ranges_cover_every_interval_once() {
        assert_eq!(chunk_ranges(0, 4), Vec::<Range<usize>>::new());
        assert_eq!(chunk_ranges(1, 4), vec![0..1]);
        assert_eq!(chunk_ranges(2, 4), vec![0..2]);
        assert_eq!(chunk_ranges(101, 4), vec![0..26, 25..51, 50..76, 75..101]);
        assert_eq!(chunk_ranges(5, 0), vec![0..5]);
        for (samples, chunks) in [(7, 3), (100, 7), (15_000, 64), (3, 9), (usize::MAX, 3)] {
            let ranges = chunk_ranges(samples, chunks);
            assert_eq!(ranges.len(), chunks.min(samples - 1));
            assert_eq!(ranges[0].start, 0);
            assert_eq!(ranges[ranges.len() - 1].end, samples);
            for pair in ranges.windows(2) {
                // Neighbours share exactly one sample.
                assert_eq!(pair[0].end, pair[1].start + 1);
            }
            assert!(ranges.iter().all(|r| r.end - r.start >= 2));
        }
    }

    #[test]
    fn bad_input_is_skipped_not_fatal() {
        let scene = scripted_scene();
        let opts = SweepOptions::default();
        // No samples, and ranges outside the run.
        let empty = scene.sweep(&[], &opts, None);
        assert_eq!((empty.events.len(), empty.intervals), (0, 0));
        let run = axis1_run(0.5, 2.0, 0.02);
        let outside = scene.sweep_range(&run, 500..900, &opts, None);
        assert_eq!((outside.range.clone(), outside.intervals), (101..101, 0));
        #[allow(clippy::reversed_empty_ranges)]
        let backwards = scene.sweep_range(&run, 60..40, &opts, None);
        assert_eq!(backwards.intervals, 0);
        let clipped = scene.sweep_range(&run, 90..500, &opts, None);
        assert_eq!((clipped.range.clone(), clipped.intervals), (90..101, 10));
        // A sample that is not a number: its two intervals are skipped
        // and counted, the rest of the run is checked.
        let mut broken = run.clone();
        broken[30].joints[2] = f64::NAN;
        let report = scene.sweep(&broken, &opts, None);
        assert_eq!(report.invalid_intervals, 2);
        assert_eq!(report.intervals, 100);
        let good = scene.sweep(&run, &opts, None);
        assert_eq!(good.invalid_intervals, 0);
        assert_eq!(report.events, good.events);
        let mut broken = run.clone();
        broken[100].t = f64::INFINITY;
        assert_eq!(scene.sweep(&broken, &opts, None).invalid_intervals, 1);
        // Options that are not numbers are taken as the defaults.
        let odd = SweepOptions {
            clearance_mm: f64::NAN,
            tol_mm: -1.0,
            exit_tol_s: f64::INFINITY,
            max_events: 200,
        };
        assert_eq!(scene.sweep(&run, &odd, None), good);
        // A scene with nothing to check.
        let model = model();
        let bare = CollisionScene::new(&model, Pose::IDENTITY, Vec::new(), Vec::new());
        let report = bare.sweep(&run, &opts, None);
        assert_eq!(
            (report.events.len(), report.pairs_tested, report.intervals),
            (0, 0, 100)
        );
    }

    #[test]
    fn interval_floor_is_a_lower_bound() {
        // Lines g0 - mu u and g1 - mu (1 - u): the floor is the lowest
        // point of the higher of the two over 0..1.
        for (g0, g1, mu) in [
            (10.0, 10.0, 4.0),
            (3.0, 50.0, 10.0),
            (50.0, 3.0, 10.0),
            (0.0, 0.0, 5.0),
            (7.0, 2.0, 0.0),
        ] {
            let lowest = (0..=1000)
                .map(|i| {
                    let u = f64::from(i) / 1000.0;
                    (g0 - mu * u).max(g1 - mu * (1.0 - u))
                })
                .fold(f64::INFINITY, f64::min);
            let floor = interval_floor(g0, g1, mu);
            assert!(
                floor <= lowest + 1e-12,
                "{g0} {g1} {mu}: {floor} above {lowest}"
            );
            assert!(
                floor >= lowest - mu * 1e-3 - 1e-12,
                "{g0} {g1} {mu}: {floor} far below {lowest}"
            );
        }
    }
}
