//! Which moves of the last run came near a singularity: the list behind the
//! engine command `motion.singularities` and the per-move rows of the Run
//! tabs' Closest approaches. One function ([`near_singularities`]) for both,
//! and one source of the run ([`last_run`]) for a station and for an opened
//! backup alike.
//!
//! The virtual controller measures, for every executed `MoveL` and `MoveC`,
//! its smallest distance to each singularity and when
//! ([`virtual_controller::exec::MoveClosest`]); this module only filters
//! those minima by limits and words them. Joint moves have none:
//! interpolating the axes passes a singular posture without trouble.
//!
//! The distances and the default limits (2°, 50 mm, 2°) are OpenStation's
//! choices (A-M3-6, [`kine::ik::SingularityLimits`]), not ABB's.

use crate::hook::AppAutomation;
use kine::ik::{SingularityKind, SingularityLimits};
use virtual_controller::exec::MoveClosest;

/// One move's closest approach to one singularity, below the limit asked
/// for.
#[derive(Debug, Clone, PartialEq)]
pub struct NearSingularity {
    /// Which move: its index in the run's list of closest approaches
    /// (execution order of the linear and circular moves).
    pub index: usize,
    /// Which singularity.
    pub kind: SingularityKind,
    /// "MoveL" or "MoveC".
    pub label: &'static str,
    /// The move's target as written in the program.
    pub target: String,
    /// Virtual time of the closest approach (s).
    pub t: f64,
    /// The smallest distance: radians for the wrist and the elbow,
    /// millimetres for the shoulder ([`kine::ik::SingularityDistance`]).
    pub distance: f64,
}

impl NearSingularity {
    /// The kind in one word: wrist, shoulder or elbow.
    #[must_use]
    pub fn kind_word(&self) -> &'static str {
        kind_word(self.kind)
    }

    /// The closest value with its unit and what it measures: "axis 5 0.43°
    /// from 0° or 180°", "wrist centre 30.2 mm from axis 1", "1.40° from
    /// straight or folded flat".
    #[must_use]
    pub fn value_text(&self) -> String {
        match self.kind {
            SingularityKind::Wrist => {
                format!("axis 5 {:.2}° from 0° or 180°", self.distance.to_degrees())
            }
            SingularityKind::Shoulder => {
                format!("wrist centre {:.1} mm from axis 1", self.distance)
            }
            SingularityKind::Elbow => format!(
                "{:.2}° from straight or folded flat",
                self.distance.to_degrees()
            ),
        }
    }

    /// One row of `motion.singularities`: time, instruction and target,
    /// kind and closest value.
    #[must_use]
    pub fn row(&self) -> String {
        format!(
            "t={:.3} s  {} {}  {}: {}",
            self.t,
            self.label,
            self.target,
            self.kind_word(),
            self.value_text()
        )
    }
}

/// A kind in one word: wrist, shoulder or elbow.
#[must_use]
pub fn kind_word(kind: SingularityKind) -> &'static str {
    match kind {
        SingularityKind::Wrist => "wrist",
        SingularityKind::Shoulder => "shoulder",
        SingularityKind::Elbow => "elbow",
    }
}

/// Every (move, kind) whose minimum is below its limit, in time order (a
/// move's kinds in the order wrist, shoulder, elbow when they share a
/// time).
#[must_use]
pub fn near_singularities(
    closest: &[MoveClosest],
    limits: &SingularityLimits,
) -> Vec<NearSingularity> {
    let mut out: Vec<NearSingularity> = closest
        .iter()
        .enumerate()
        .flat_map(|(index, m)| {
            SingularityKind::ALL.into_iter().filter_map(move |kind| {
                let (distance, t) = m.of(kind);
                (distance.is_finite() && limits.is_near(kind, distance)).then(|| NearSingularity {
                    index,
                    kind,
                    label: m.label,
                    target: m.target.clone(),
                    t,
                    distance,
                })
            })
        })
        .collect();
    // Stable: equal times keep the move order and the kind order.
    out.sort_by(|a, b| a.t.total_cmp(&b.t));
    out
}

/// How many moves `rows` name (a move near two singularities is one).
#[must_use]
pub fn moves_named(rows: &[NearSingularity]) -> usize {
    let mut moves: Vec<usize> = rows.iter().map(|r| r.index).collect();
    moves.sort_unstable();
    moves.dedup();
    moves.len()
}

/// Limits in the units people type: degrees for the wrist and the elbow,
/// millimetres for the shoulder.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LimitsAsTyped {
    /// Axis 5 from 0° or 180° (degrees).
    pub wrist_deg: f64,
    /// The wrist centre from the axis-1 line (mm).
    pub shoulder_mm: f64,
    /// The elbow from straight or folded flat (degrees).
    pub elbow_deg: f64,
}

impl Default for LimitsAsTyped {
    /// The report limits of [`SingularityLimits::default`]: 2°, 50 mm, 2°.
    fn default() -> Self {
        let d = SingularityLimits::default();
        Self {
            wrist_deg: round_degrees(d.wrist_rad),
            shoulder_mm: d.shoulder_mm,
            elbow_deg: round_degrees(d.elbow_rad),
        }
    }
}

/// Radians to degrees, rounded to a millionth of a degree so the default
/// 2° prints as 2.
fn round_degrees(rad: f64) -> f64 {
    (rad.to_degrees() * 1e6).round() / 1e6
}

impl LimitsAsTyped {
    /// The limits in the units of [`kine::ik::SingularityDistance`].
    #[must_use]
    pub fn limits(&self) -> SingularityLimits {
        SingularityLimits {
            wrist_rad: self.wrist_deg.to_radians(),
            shoulder_mm: self.shoulder_mm,
            elbow_rad: self.elbow_deg.to_radians(),
        }
    }

    /// "wrist 2°, shoulder 50 mm, elbow 2°".
    #[must_use]
    pub fn text(&self) -> String {
        format!(
            "wrist {}°, shoulder {} mm, elbow {}°",
            self.wrist_deg, self.shoulder_mm, self.elbow_deg
        )
    }
}

/// The last run's per-move minima, from what is open.
#[derive(Debug, Clone, Copy)]
pub struct LastRun<'a> {
    /// One entry per executed `MoveL` / `MoveC`, in execution order.
    pub closest: &'a [MoveClosest],
    /// The open backup changed since the run (its values are as it ran).
    pub stale: bool,
}

/// The last run of what is open: the backup's kept run when a backup is
/// open (stale when the backup changed since), otherwise the station's last
/// simulation. `None` when nothing has run yet.
#[must_use]
pub fn last_run(app: &AppAutomation) -> Option<LastRun<'_>> {
    match &app.state.cell {
        Some(cell) => cell.insights.as_ref().map(|ins| LastRun {
            closest: &ins.closest,
            stale: ins.revision != cell.revision(),
        }),
        None => app.last_sim.as_ref().map(|sim| LastRun {
            closest: &sim.report.closest,
            stale: false,
        }),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use program_ir::ir::Span;

    fn mv(target: &str, wrist: (f64, f64), shoulder: (f64, f64), elbow: (f64, f64)) -> MoveClosest {
        MoveClosest {
            span: Span::new(0, 1),
            label: "MoveL",
            target: target.to_owned(),
            wrist,
            shoulder,
            elbow,
        }
    }

    #[test]
    fn only_minima_below_their_limit_are_listed_in_time_order() {
        let far = (1.0, 0.0);
        let moves = [
            // Near the shoulder late, near the wrist early: two rows.
            mv("pA", (1f64.to_radians(), 2.0), (40.0, 3.0), (0.5, 2.5)),
            // Exactly at the limit is not below it.
            mv("pB", (2f64.to_radians(), 4.0), (500.0, 4.0), far),
            // Near the elbow, before pA's shoulder.
            mv("pC", far, (500.0, 5.0), (1f64.to_radians(), 2.8)),
            // A value that is not a number is never listed.
            mv("pD", (f64::NAN, 6.0), (500.0, 6.0), far),
        ];
        let limits = LimitsAsTyped::default().limits();
        let rows = near_singularities(&moves, &limits);
        let got: Vec<(&str, &str, f64)> = rows
            .iter()
            .map(|r| (r.target.as_str(), r.kind_word(), r.t))
            .collect();
        assert_eq!(
            got,
            [
                ("pA", "wrist", 2.0),
                ("pC", "elbow", 2.8),
                ("pA", "shoulder", 3.0)
            ]
        );
        assert_eq!(rows.iter().map(|r| r.index).collect::<Vec<_>>(), [0, 2, 0]);
        assert_eq!(moves_named(&rows), 2);
        assert_eq!(
            rows[0].row(),
            "t=2.000 s  MoveL pA  wrist: axis 5 1.00° from 0° or 180°"
        );
        assert_eq!(
            rows[1].row(),
            "t=2.800 s  MoveL pC  elbow: 1.00° from straight or folded flat"
        );
        assert_eq!(
            rows[2].row(),
            "t=3.000 s  MoveL pA  shoulder: wrist centre 40.0 mm from axis 1"
        );
        // A tighter wrist limit drops pA's wrist row; a wider shoulder one
        // adds every move's.
        let tight = LimitsAsTyped {
            wrist_deg: 0.5,
            shoulder_mm: 600.0,
            elbow_deg: 2.0,
        };
        let rows = near_singularities(&moves, &tight.limits());
        let got: Vec<(&str, &str)> = rows
            .iter()
            .map(|r| (r.target.as_str(), r.kind_word()))
            .collect();
        assert_eq!(
            got,
            [
                ("pC", "elbow"),
                ("pA", "shoulder"),
                ("pB", "shoulder"),
                ("pC", "shoulder"),
                ("pD", "shoulder")
            ]
        );
    }

    #[test]
    fn the_default_limits_read_as_typed() {
        let d = LimitsAsTyped::default();
        assert_eq!(d.text(), "wrist 2°, shoulder 50 mm, elbow 2°");
        assert_eq!(d.limits(), SingularityLimits::default());
    }

    #[test]
    fn nothing_has_run_in_a_new_station() {
        let app = AppAutomation::new(crate::state::AppState::demo());
        assert!(last_run(&app).is_none());
    }
}
