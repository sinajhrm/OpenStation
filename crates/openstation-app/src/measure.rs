//! Measuring in the 3D view: distances (with their parts along the axes of
//! a reference frame, or along one axis only), chains of points (length,
//! perimeter, enclosed area), angles, circles (exact CAD holes, or through
//! three points), coordinates, the pose of one frame seen from another,
//! and the clearance from a point to a part.
//!
//! What a measurement points at is an [`Anchor`]: a fixed point, a point
//! on a part (it moves with the part), the origin of a frame (a target, a
//! work object, a part, the robot's base or its TCP) — so a kept
//! measurement follows what it measures. Numbers are millimetres and
//! radians inside; [`Units`] says how they are shown (mm, cm, m, µm, in,
//! ft; degrees or radians). Readings are given in a reference frame: by
//! default the station's work frame ([`AppState::work_frame`]).
//!
//! Scaling by a measurement ([`AppState::scale_items`]) stretches parts,
//! work objects and targets about a point along the axes of a frame — the
//! same frame the measurement is read in.

use crate::align::{FrameChoice, MoveItem, movable_kind, relative_to};
use crate::i18n::{WorkText as W, tw};
use crate::journal::Step;
use crate::paths::fill;
use crate::state::AppState;
use glam::{DQuat, DVec3};
use station_model::scene::{ObjectId, Pose};

// ---- Units -----------------------------------------------------------------

/// A unit of length.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LengthUnit {
    /// Millimetres.
    #[default]
    Mm,
    /// Centimetres.
    Cm,
    /// Metres.
    M,
    /// Inches (25.4 mm exactly).
    In,
    /// Feet (304.8 mm exactly).
    Ft,
    /// Micrometres.
    Um,
}

impl LengthUnit {
    /// Every unit, in the order `U` steps through them.
    pub const ALL: [Self; 6] = [Self::Mm, Self::Cm, Self::M, Self::In, Self::Ft, Self::Um];

    /// The unit's word (settings, commands).
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Mm => "mm",
            Self::Cm => "cm",
            Self::M => "m",
            Self::In => "in",
            Self::Ft => "ft",
            Self::Um => "um",
        }
    }

    /// The unit a word names (`µm` too).
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        let id = id.trim();
        if id == "µm" {
            return Some(Self::Um);
        }
        Self::ALL
            .into_iter()
            .find(|u| u.id().eq_ignore_ascii_case(id))
    }

    /// Its symbol after a number.
    #[must_use]
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Mm => "mm",
            Self::Cm => "cm",
            Self::M => "m",
            Self::In => "in",
            Self::Ft => "ft",
            Self::Um => "µm",
        }
    }

    /// How many of this unit make a millimetre.
    #[must_use]
    pub fn per_mm(self) -> f64 {
        match self {
            Self::Mm => 1.0,
            Self::Cm => 0.1,
            Self::M => 0.001,
            Self::In => 1.0 / 25.4,
            Self::Ft => 1.0 / 304.8,
            Self::Um => 1000.0,
        }
    }

    /// Decimals shown unless the user chose.
    #[must_use]
    pub fn decimals(self) -> usize {
        match self {
            Self::Mm => 2,
            Self::Cm => 3,
            Self::M | Self::In => 4,
            Self::Ft => 5,
            Self::Um => 0,
        }
    }

    /// The next unit (`back`: the one before).
    #[must_use]
    pub fn step(self, back: bool) -> Self {
        let i = Self::ALL.iter().position(|u| *u == self).unwrap_or(0);
        let n = Self::ALL.len();
        let j = if back { (i + n - 1) % n } else { (i + 1) % n };
        Self::ALL.get(j).copied().unwrap_or_default()
    }
}

/// A unit of angle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AngleUnit {
    /// Degrees.
    #[default]
    Deg,
    /// Radians.
    Rad,
}

impl AngleUnit {
    /// The unit's word.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Deg => "deg",
            Self::Rad => "rad",
        }
    }

    /// The unit a word names.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "deg" | "°" | "degrees" => Some(Self::Deg),
            "rad" | "radians" => Some(Self::Rad),
            _ => None,
        }
    }
}

/// How measurements are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Units {
    /// Lengths.
    pub length: LengthUnit,
    /// Angles.
    pub angle: AngleUnit,
    /// Decimals (`None`: as many as suit the unit).
    pub decimals: Option<u8>,
}

impl Units {
    fn places(&self) -> usize {
        self.decimals
            .map_or_else(|| self.length.decimals(), |d| usize::from(d.min(9)))
    }

    /// A length (mm) as a number in the unit, without the symbol.
    #[must_use]
    pub fn number(&self, mm: f64) -> String {
        format!("{:.*}", self.places(), mm * self.length.per_mm())
    }

    /// A length (mm) with the unit's symbol.
    #[must_use]
    pub fn len(&self, mm: f64) -> String {
        format!("{} {}", self.number(mm), self.length.symbol())
    }

    /// A signed length with an explicit sign (`+12.30 mm`).
    #[must_use]
    pub fn signed(&self, mm: f64) -> String {
        let n = self.number(mm);
        if n.starts_with('-') {
            format!("{n} {}", self.length.symbol())
        } else {
            format!("+{n} {}", self.length.symbol())
        }
    }

    /// An area (mm²) in the unit squared.
    #[must_use]
    pub fn area(&self, mm2: f64) -> String {
        let k = self.length.per_mm();
        format!(
            "{:.*} {}²",
            self.places(),
            mm2 * k * k,
            self.length.symbol()
        )
    }

    /// An angle (radians) in the unit.
    #[must_use]
    pub fn angle(&self, rad: f64) -> String {
        match self.angle {
            AngleUnit::Deg => format!("{:.*}°", self.places().clamp(2, 4), rad.to_degrees()),
            AngleUnit::Rad => format!("{:.*} rad", self.places().clamp(4, 6), rad),
        }
    }

    /// A number typed in the length unit, in millimetres.
    #[must_use]
    pub fn to_mm(&self, value: f64) -> f64 {
        value / self.length.per_mm()
    }

    /// Read one settings-file line (`measure.…`); false when not one.
    pub fn read_line(&mut self, name: &str, value: &str) -> bool {
        match name {
            "measure.length" => {
                if let Some(u) = LengthUnit::from_id(value) {
                    self.length = u;
                }
            }
            "measure.angle" => {
                if let Some(u) = AngleUnit::from_id(value) {
                    self.angle = u;
                }
            }
            "measure.decimals" => {
                self.decimals = value.parse::<u8>().ok().map(|d| d.min(9));
            }
            _ => return false,
        }
        true
    }

    /// The settings-file lines.
    #[must_use]
    pub fn to_lines(&self) -> String {
        let mut text = format!(
            "measure.length = {}\nmeasure.angle = {}\n",
            self.length.id(),
            self.angle.id()
        );
        if let Some(d) = self.decimals {
            text.push_str(&format!("measure.decimals = {d}\n"));
        }
        text
    }
}

// ---- What a measurement points at ------------------------------------------

/// A point a measurement uses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Anchor {
    /// A fixed point in the world (mm).
    Point(DVec3),
    /// A point on a part, in the part's own frame: it moves with the part.
    On {
        /// The part.
        object: ObjectId,
        /// Where on it (its frame, mm).
        local: DVec3,
    },
    /// A frame's origin (and its axes, for frame-to-frame readings): a
    /// target, a work object, a part, the robot's base or TCP.
    Frame(FrameChoice),
}

impl Anchor {
    /// Where it is now (world, mm); `None` when what it hangs on is gone.
    #[must_use]
    pub fn point(&self, state: &AppState) -> Option<DVec3> {
        self.pose(state).map(|p| p.translation)
    }

    /// Its frame now: a frame's own, else its point with the world's axes
    /// (a point on a part: the part's axes).
    #[must_use]
    pub fn pose(&self, state: &AppState) -> Option<Pose> {
        match *self {
            Self::Point(p) => Some(Pose::from_translation(p)),
            Self::On { object, local } => {
                let w = state.station.world_pose(object)?;
                Some(Pose {
                    translation: w.transform_point(local),
                    rotation: w.rotation,
                })
            }
            Self::Frame(f) => state.frame_pose(f),
        }
    }

    /// What it is called in lists.
    #[must_use]
    pub fn label(&self, state: &AppState) -> String {
        match *self {
            Self::Point(p) => format!("[{:.2}, {:.2}, {:.2}]", p.x, p.y, p.z),
            Self::On { object, .. } => state.station.object(object).map_or_else(
                || "?".to_owned(),
                |o| fill(tw(W::MeasureOnPart), &[&o.name]),
            ),
            Self::Frame(f) => state.frame_label(f),
        }
    }

    /// The text the `measure` command reads back as this anchor.
    #[must_use]
    pub fn to_ref(&self, state: &AppState) -> String {
        let num = |v: f64| {
            let s = format!("{v:.6}");
            let s = s.trim_end_matches('0').trim_end_matches('.').to_owned();
            if s == "-0" { "0".to_owned() } else { s }
        };
        let vec = |p: DVec3| format!("{},{},{}", num(p.x), num(p.y), num(p.z));
        match *self {
            Self::Point(p) => vec(p),
            Self::On { object, local } => match state.station.object(object) {
                Some(o) => format!("on:{}:{}", o.name, vec(local)),
                None => self.point(state).map_or_else(|| "0,0,0".to_owned(), vec),
            },
            Self::Frame(f) => frame_ref(state, f)
                .unwrap_or_else(|| self.point(state).map_or_else(|| "0,0,0".to_owned(), vec)),
        }
    }
}

/// A frame's name as commands write it (`target:T`, `wobj:W`, `part:P`,
/// `world`, `base`, `tcp`); `None` for a picked frame.
#[must_use]
pub fn frame_ref(state: &AppState, f: FrameChoice) -> Option<String> {
    use station_model::scene::ObjectKind;
    Some(match f {
        FrameChoice::World => "world".to_owned(),
        FrameChoice::RobotBase => "base".to_owned(),
        FrameChoice::Tcp => "tcp".to_owned(),
        FrameChoice::Object(id) => {
            let o = state.station.object(id)?;
            if o.kind == ObjectKind::WorkObject {
                format!("wobj:{}", o.name)
            } else {
                format!("part:{}", o.name)
            }
        }
        FrameChoice::Target(id) => format!(
            "target:{}",
            state.station.targets().iter().find(|t| t.id == id)?.name
        ),
        FrameChoice::CellTarget(i) => {
            format!("target:{}", state.cell.as_ref()?.build.targets.get(i)?.name)
        }
        FrameChoice::CellFrame(i) => {
            format!("wobj:{}", state.cell.as_ref()?.build.frames.get(i)?.name)
        }
        FrameChoice::Picked(_) => return None,
    })
}

/// A frame by name: `world`, `base`, `tcp`, `work` (the station's work
/// frame), `target:T`, `wobj:W`, `part:P`, or a bare name (a target, then
/// a work object, then a part; the backup's first when one is open).
///
/// # Errors
/// A sentence naming what could not be found.
pub fn parse_frame(state: &AppState, text: &str) -> Result<FrameChoice, String> {
    use station_model::scene::ObjectKind;
    let t = text.trim();
    let lower = t.to_ascii_lowercase();
    match lower.as_str() {
        "world" => return Ok(FrameChoice::World),
        "base" | "robot" | "robotbase" => return Ok(FrameChoice::RobotBase),
        "tcp" | "tool" => return Ok(FrameChoice::Tcp),
        "work" | "station" => return Ok(state.work_frame),
        _ => {}
    }
    let (kind, name) = match t.split_once(':') {
        Some((k, n)) => (Some(k.to_ascii_lowercase()), n.trim()),
        None => (None, t),
    };
    let cell_target = || {
        state
            .cell
            .as_ref()
            .and_then(|c| c.build.target_by_name(name))
            .map(FrameChoice::CellTarget)
    };
    let cell_wobj = || {
        state.cell.as_ref().and_then(|c| {
            c.build
                .frames
                .iter()
                .position(|f| f.name.eq_ignore_ascii_case(name))
                .map(FrameChoice::CellFrame)
        })
    };
    let station_target = || state.target_by_name(name).map(FrameChoice::Target);
    let object = |wobj: Option<bool>| {
        state
            .station
            .objects()
            .iter()
            .find(|o| {
                o.name.eq_ignore_ascii_case(name)
                    && wobj.is_none_or(|w| (o.kind == ObjectKind::WorkObject) == w)
            })
            .map(|o| FrameChoice::Object(o.id))
    };
    let found = match kind.as_deref() {
        Some("target") => cell_target().or_else(station_target),
        Some("wobj" | "workobject") => cell_wobj().or_else(|| object(Some(true))),
        Some("part" | "object") => object(None),
        Some(_) => None,
        None => cell_target()
            .or_else(station_target)
            .or_else(cell_wobj)
            .or_else(|| object(Some(true)))
            .or_else(|| object(None)),
    };
    found.ok_or_else(|| fill(tw(W::MeasureNoSuchFrame), &[&t]))
}

/// An anchor from its text: `x,y,z` (world), `on:Part:x,y,z` (a point on a
/// part, its frame), or a frame (see [`parse_frame`]).
///
/// # Errors
/// A sentence naming what is wrong.
pub fn parse_anchor(state: &AppState, text: &str) -> Result<Anchor, String> {
    let t = text.trim();
    if let Some(v) = parse_vec(t) {
        return Ok(Anchor::Point(v));
    }
    if let Some(rest) = t.strip_prefix("on:")
        && let Some((name, at)) = rest.split_once(':')
    {
        let object = state
            .object_by_name(name.trim())
            .map_err(|_| fill(tw(W::MeasureNoSuchFrame), &[&name.trim()]))?;
        let local = parse_vec(at).ok_or_else(|| fill(tw(W::MeasureBadPoint), &[&t]))?;
        return Ok(Anchor::On { object, local });
    }
    parse_frame(state, t).map(Anchor::Frame)
}

fn parse_vec(t: &str) -> Option<DVec3> {
    let t = t.trim().trim_start_matches('[').trim_end_matches(']');
    let parts: Vec<Option<f64>> = t.split(',').map(crate::calc::eval).collect();
    match parts.as_slice() {
        [Some(x), Some(y), Some(z)] => Some(DVec3::new(*x, *y, *z)),
        _ => None,
    }
}

// ---- Kinds -----------------------------------------------------------------

/// What is measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    /// Between two points.
    #[default]
    Distance,
    /// Along a chain of points (length; closed: perimeter and area).
    Chain,
    /// The angle at a corner of three points.
    Angle,
    /// A circle: an exact CAD hole, or through three points.
    Circle,
    /// A point's coordinates.
    Point,
    /// Where one frame is seen from another (position and turn).
    Frames,
    /// From a point to the nearest surface of a part.
    Clearance,
}

impl Kind {
    /// Every kind, in the order the tool offers them.
    pub const ALL: [Self; 7] = [
        Self::Distance,
        Self::Chain,
        Self::Angle,
        Self::Circle,
        Self::Point,
        Self::Frames,
        Self::Clearance,
    ];

    /// Its word (commands).
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Distance => "distance",
            Self::Chain => "chain",
            Self::Angle => "angle",
            Self::Circle => "circle",
            Self::Point => "point",
            Self::Frames => "frames",
            Self::Clearance => "clearance",
        }
    }

    /// The kind a word names.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|k| k.id().eq_ignore_ascii_case(id))
    }

    /// Its name in the interface.
    #[must_use]
    pub fn label(self) -> &'static str {
        tw(match self {
            Self::Distance => W::MeasureKindDistance,
            Self::Chain => W::MeasureKindChain,
            Self::Angle => W::MeasureKindAngle,
            Self::Circle => W::MeasureKindCircle,
            Self::Point => W::MeasureKindPoint,
            Self::Frames => W::MeasureKindFrames,
            Self::Clearance => W::MeasureKindClearance,
        })
    }

    /// How many points it takes (`None`: any number, a chain).
    #[must_use]
    pub fn points(self) -> Option<usize> {
        match self {
            Self::Point | Self::Clearance => Some(1),
            Self::Distance | Self::Frames => Some(2),
            Self::Angle | Self::Circle => Some(3),
            Self::Chain => None,
        }
    }
}

/// An axis of the reference frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// X.
    X,
    /// Y.
    Y,
    /// Z.
    Z,
}

impl Axis {
    /// The axis a letter names.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "x" => Some(Self::X),
            "y" => Some(Self::Y),
            "z" => Some(Self::Z),
            _ => None,
        }
    }

    /// Its letter.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
            Self::Z => "z",
        }
    }

    /// Its unit vector (in its frame).
    #[must_use]
    pub fn unit(self) -> DVec3 {
        match self {
            Self::X => DVec3::X,
            Self::Y => DVec3::Y,
            Self::Z => DVec3::Z,
        }
    }

    fn of(self, v: DVec3) -> f64 {
        match self {
            Self::X => v.x,
            Self::Y => v.y,
            Self::Z => v.z,
        }
    }
}

/// Where a circle comes from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CircleSource {
    /// An exact circle of a CAD part (index into its mesh's circles).
    Cad {
        /// The part.
        object: ObjectId,
        /// Which of its circles.
        index: usize,
    },
    /// Through three points.
    Through([Anchor; 3]),
}

/// One measurement.
#[derive(Debug, Clone, PartialEq)]
pub enum Measure {
    /// Between two points; `axis`: only along that axis of the frame.
    Distance {
        /// From.
        a: Anchor,
        /// To.
        b: Anchor,
        /// Only along this axis of the reference frame.
        axis: Option<Axis>,
    },
    /// Along a chain of points; `closed` back to the first.
    Chain {
        /// The points.
        points: Vec<Anchor>,
        /// Back to the first point.
        closed: bool,
    },
    /// At `vertex`, between the arms to `a` and `b`.
    Angle {
        /// One arm's end.
        a: Anchor,
        /// The corner.
        vertex: Anchor,
        /// The other arm's end.
        b: Anchor,
    },
    /// A circle.
    Circle(CircleSource),
    /// A point's coordinates.
    Point {
        /// The point.
        at: Anchor,
    },
    /// `b` seen from `a`.
    Frames {
        /// The frame looked from.
        a: Anchor,
        /// The frame looked at.
        b: Anchor,
    },
    /// From a point to the nearest surface of a part.
    Clearance {
        /// The point.
        from: Anchor,
        /// The part.
        object: ObjectId,
    },
}

impl Measure {
    /// Its kind.
    #[must_use]
    pub fn kind(&self) -> Kind {
        match self {
            Self::Distance { .. } => Kind::Distance,
            Self::Chain { .. } => Kind::Chain,
            Self::Angle { .. } => Kind::Angle,
            Self::Circle(_) => Kind::Circle,
            Self::Point { .. } => Kind::Point,
            Self::Frames { .. } => Kind::Frames,
            Self::Clearance { .. } => Kind::Clearance,
        }
    }

    /// The `measure` command that makes it again.
    #[must_use]
    pub fn to_call(&self, state: &AppState) -> crate::api::Call {
        use crate::api::Call;
        let call = Call::new("measure").with("kind", self.kind().id());
        let r = |a: &Anchor| a.to_ref(state);
        match self {
            Self::Distance { a, b, axis } => call
                .with("a", r(a))
                .with("b", r(b))
                .with_opt("axis", axis.map(Axis::id)),
            Self::Chain { points, closed } => call
                .with("points", points.iter().map(r).collect::<Vec<_>>().join("|"))
                .with("closed", closed),
            Self::Angle { a, vertex, b } => call
                .with("a", r(a))
                .with("vertex", r(vertex))
                .with("b", r(b)),
            Self::Circle(CircleSource::Cad { object, index }) => call.with(
                "circle",
                format!(
                    "{}:{index}",
                    state
                        .station
                        .object(*object)
                        .map_or("?", |o| o.name.as_str())
                ),
            ),
            Self::Circle(CircleSource::Through(p)) => {
                call.with("points", p.iter().map(r).collect::<Vec<_>>().join("|"))
            }
            Self::Point { at } => call.with("a", r(at)),
            Self::Frames { a, b } => call.with("a", r(a)).with("b", r(b)),
            Self::Clearance { from, object } => call.with("a", r(from)).with(
                "part",
                state
                    .station
                    .object(*object)
                    .map_or("?", |o| o.name.as_str()),
            ),
        }
    }
}

/// A measurement from the `measure` command's arguments (see
/// [`Measure::to_call`]); the kind is taken from `kind=` or from which
/// arguments are given.
///
/// # Errors
/// A sentence naming the argument that is missing or wrong.
pub fn from_call(state: &AppState, call: &crate::api::Call) -> Result<Measure, String> {
    let get = |k: &str| {
        call.args
            .iter()
            .rev()
            .find(|(n, _)| n.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.as_str())
    };
    let need = |k: &str| get(k).ok_or_else(|| fill(tw(W::MeasureNeeds), &[&k]));
    let anchor = |k: &str| need(k).and_then(|t| parse_anchor(state, t));
    let list = |k: &str| -> Result<Vec<Anchor>, String> {
        need(k)?
            .split('|')
            .filter(|s| !s.trim().is_empty())
            .map(|s| parse_anchor(state, s))
            .collect()
    };
    let kind = match get("kind") {
        Some(k) => Kind::from_id(k).ok_or_else(|| fill(tw(W::MeasureBadKind), &[&k]))?,
        None if get("circle").is_some() => Kind::Circle,
        None if get("part").is_some() => Kind::Clearance,
        None if get("vertex").is_some() => Kind::Angle,
        None if get("points").is_some() => Kind::Chain,
        None if get("b").is_some() => Kind::Distance,
        None => Kind::Point,
    };
    Ok(match kind {
        Kind::Distance => Measure::Distance {
            a: anchor("a")?,
            b: anchor("b")?,
            axis: match get("axis") {
                None | Some("") => None,
                Some(t) if t.eq_ignore_ascii_case("none") => None,
                Some(t) => {
                    Some(Axis::from_id(t).ok_or_else(|| fill(tw(W::MeasureBadAxis), &[&t]))?)
                }
            },
        },
        Kind::Chain => {
            let points = list("points")?;
            if points.len() < 2 {
                return Err(tw(W::MeasureNeedPoints).to_owned());
            }
            let closed = get("closed").is_some_and(|t| {
                matches!(t.to_ascii_lowercase().as_str(), "true" | "yes" | "1" | "on")
            });
            Measure::Chain { points, closed }
        }
        Kind::Angle => Measure::Angle {
            a: anchor("a")?,
            vertex: anchor("vertex")?,
            b: anchor("b")?,
        },
        Kind::Circle => {
            if let Some(c) = get("circle") {
                let cad = c.rsplit_once(':').and_then(|(name, index)| {
                    let index: usize = index.trim().parse().ok()?;
                    Some((name, index))
                });
                if let Some((name, index)) = cad {
                    let object = state
                        .object_by_name(name.trim())
                        .map_err(|_| fill(tw(W::MeasureNoSuchFrame), &[&name.trim()]))?;
                    let count = state
                        .station
                        .object(object)
                        .and_then(|o| o.mesh)
                        .map_or(0, |m| state.station.circles(m).len());
                    if index >= count {
                        return Err(fill(tw(W::MeasureBadCircle), &[&c]));
                    }
                    Measure::Circle(CircleSource::Cad { object, index })
                } else {
                    // The exact circle nearest to a point.
                    let at = parse_anchor(state, c)?
                        .point(state)
                        .ok_or_else(|| tw(W::MeasureGone).to_owned())?;
                    let (object, index, _) = state
                        .nearest_circle(at)
                        .ok_or_else(|| tw(W::MeasureNoCircles).to_owned())?;
                    Measure::Circle(CircleSource::Cad { object, index })
                }
            } else {
                match list("points")?.as_slice() {
                    [a, b, c] => Measure::Circle(CircleSource::Through([*a, *b, *c])),
                    _ => return Err(tw(W::MeasureThreePoints).to_owned()),
                }
            }
        }
        Kind::Point => Measure::Point { at: anchor("a")? },
        Kind::Frames => Measure::Frames {
            a: anchor("a")?,
            b: anchor("b")?,
        },
        Kind::Clearance => {
            let part = need("part")?;
            let object = state
                .object_by_name(part.trim())
                .map_err(|_| fill(tw(W::MeasureNoSuchFrame), &[&part.trim()]))?;
            if state.station.object(object).and_then(|o| o.mesh).is_none() {
                return Err(fill(tw(W::MeasureNoShape), &[&part.trim()]));
            }
            Measure::Clearance {
                from: anchor("a")?,
                object,
            }
        }
    })
}

// ---- Readings --------------------------------------------------------------

/// A circle in the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldCircle {
    /// Centre (mm).
    pub centre: DVec3,
    /// Unit normal of its plane.
    pub axis: DVec3,
    /// Radius (mm).
    pub radius: f64,
}

/// What a measurement reads now.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    /// Its kind.
    pub kind: Kind,
    /// The main value: mm, or radians for an angle.
    pub value: f64,
    /// The value is an angle.
    pub is_angle: bool,
    /// The way from the first point to the last along the reference
    /// frame's axes (mm), where that means something.
    pub delta: Option<DVec3>,
    /// The axis the distance was taken along.
    pub axis: Option<Axis>,
    /// World points to draw (in order).
    pub points: Vec<DVec3>,
    /// A circle to draw.
    pub circle: Option<WorldCircle>,
    /// Frames to draw (frame-to-frame).
    pub poses: Vec<Pose>,
    /// A closed chain's area (mm²).
    pub area: Option<f64>,
    /// The second frame seen from the first: position (mm) and turn about
    /// X, Y, Z (radians, applied Z, Y, X), and the whole turn's angle.
    pub relative: Option<(DVec3, DVec3, f64)>,
    /// A point's coordinates in the reference frame (mm).
    pub coords: Option<DVec3>,
}

impl Reading {
    fn new(kind: Kind, value: f64) -> Self {
        Self {
            kind,
            value,
            is_angle: false,
            delta: None,
            axis: None,
            points: Vec::new(),
            circle: None,
            poses: Vec::new(),
            area: None,
            relative: None,
            coords: None,
        }
    }

    /// The main value as text.
    #[must_use]
    pub fn value_text(&self, units: &Units) -> String {
        if self.is_angle {
            units.angle(self.value)
        } else if self.kind == Kind::Circle {
            format!("Ø {}", units.len(self.value))
        } else {
            units.len(self.value)
        }
    }

    /// The details as name/value rows.
    #[must_use]
    pub fn rows(&self, units: &Units) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        let row = |k: W, v: String| (tw(k).to_owned(), v);
        if let Some(d) = self.delta {
            out.push(row(W::MeasureDx, units.signed(d.x)));
            out.push(row(W::MeasureDy, units.signed(d.y)));
            out.push(row(W::MeasureDz, units.signed(d.z)));
            if self.kind == Kind::Distance {
                if self.axis.is_some() {
                    out.push(row(W::MeasureDirect, units.len(d.length())));
                }
                out.push(row(W::MeasureInXy, units.len(d.truncate().length())));
                out.push(row(
                    W::MeasureInYz,
                    units.len(DVec3::new(0.0, d.y, d.z).length()),
                ));
                out.push(row(
                    W::MeasureInZx,
                    units.len(DVec3::new(d.x, 0.0, d.z).length()),
                ));
                let len = d.length();
                if len > 1e-9 {
                    // How steep the line is against the frame's XY plane.
                    let elev = (d.z / len).clamp(-1.0, 1.0).asin();
                    out.push(row(W::MeasureElevation, units.angle(elev)));
                }
            }
        }
        if let Some(c) = self.coords {
            out.push(row(W::MeasureX, units.number(c.x)));
            out.push(row(W::MeasureY, units.number(c.y)));
            out.push(row(W::MeasureZ, units.number(c.z)));
        }
        if let Some(c) = self.circle {
            out.push(row(W::MeasureDiameter, units.len(c.radius * 2.0)));
            out.push(row(W::MeasureRadius, units.len(c.radius)));
            out.push(row(
                W::MeasureCircumference,
                units.len(c.radius * std::f64::consts::TAU),
            ));
        }
        if let Some(a) = self.area {
            out.push(row(W::MeasureArea, units.area(a)));
        }
        if let Some((t, r, angle)) = self.relative {
            out.push(row(W::MeasureDx, units.signed(t.x)));
            out.push(row(W::MeasureDy, units.signed(t.y)));
            out.push(row(W::MeasureDz, units.signed(t.z)));
            out.push(row(W::MeasureRx, units.angle(r.x)));
            out.push(row(W::MeasureRy, units.angle(r.y)));
            out.push(row(W::MeasureRz, units.angle(r.z)));
            out.push(row(W::MeasureTurn, units.angle(angle)));
        }
        if self.kind == Kind::Angle {
            out.push(row(
                W::MeasureSupplement,
                units.angle(std::f64::consts::PI - self.value),
            ));
        }
        out
    }
}

/// The circle through three points (`None` when they are in a line).
#[must_use]
pub fn circle_through(a: DVec3, b: DVec3, c: DVec3) -> Option<WorldCircle> {
    let ab = b - a;
    let ac = c - a;
    let n = ab.cross(ac);
    let n2 = n.length_squared();
    if n2 < 1e-18 * ab.length_squared().max(1.0) * ac.length_squared().max(1.0) {
        return None;
    }
    let centre =
        a + (n.cross(ab) * ac.length_squared() + ac.cross(n) * ab.length_squared()) / (2.0 * n2);
    Some(WorldCircle {
        centre,
        axis: n.normalize(),
        radius: (centre - a).length(),
    })
}

/// The point of triangle `abc` nearest to `p` (Ericson, "Real-Time
/// Collision Detection", §5.1.5).
#[must_use]
pub fn closest_on_triangle(p: DVec3, a: DVec3, b: DVec3, c: DVec3) -> DVec3 {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = va + vb + vc;
    if denom.abs() < 1e-300 {
        return a;
    }
    let v = vb / denom;
    let w = vc / denom;
    a + ab * v + ac * w
}

/// The angle (radians, 0–π) between two directions.
fn angle_between(u: DVec3, v: DVec3) -> Option<f64> {
    let (lu, lv) = (u.length(), v.length());
    if lu < 1e-12 || lv < 1e-12 {
        return None;
    }
    // atan2 of |u×v| and u·v: accurate near 0 and π.
    Some(u.cross(v).length().atan2(u.dot(v)))
}

impl AppState {
    /// The work frame's station work object or part, if it is one (new
    /// targets are taught in it); `None`: the world.
    #[must_use]
    pub fn work_object(&self) -> Option<ObjectId> {
        match self.work_frame {
            FrameChoice::Object(id) if self.station.object(id).is_some() => Some(id),
            _ => None,
        }
    }

    /// The frame measurements are read in when none is chosen: the
    /// station's work frame, or the world when that is gone.
    #[must_use]
    pub fn default_measure_frame(&self) -> FrameChoice {
        if self.frame_pose(self.work_frame).is_some() {
            self.work_frame
        } else {
            FrameChoice::World
        }
    }

    /// The reference frame in use (the book's, else the work frame) and
    /// its pose now.
    #[must_use]
    pub fn measure_frame(&self) -> (FrameChoice, Pose) {
        let f = self
            .measures
            .frame
            .filter(|f| self.frame_pose(*f).is_some())
            .unwrap_or_else(|| self.default_measure_frame());
        (f, self.frame_pose(f).unwrap_or(Pose::IDENTITY))
    }

    /// What a measurement reads now, in `frame`.
    ///
    /// # Errors
    /// A sentence when what it measures is gone or cannot be measured
    /// (three points in a line for a circle …).
    pub fn read_measure(&self, m: &Measure, frame: Pose) -> Result<Reading, String> {
        self.read_measure_with(m, frame, &mut |o, p| self.nearest_on(o, p))
    }

    /// [`AppState::read_measure`] with the nearest point of a part found
    /// by `near` (the window keeps them: they search every triangle).
    ///
    /// # Errors
    /// As [`AppState::read_measure`].
    pub fn read_measure_with(
        &self,
        m: &Measure,
        frame: Pose,
        near: &mut dyn FnMut(ObjectId, DVec3) -> Option<DVec3>,
    ) -> Result<Reading, String> {
        let gone = || tw(W::MeasureGone).to_owned();
        let pt = |a: &Anchor| a.point(self).ok_or_else(gone);
        let inv = frame.rotation.normalize().inverse();
        match m {
            Measure::Distance { a, b, axis } => {
                let (pa, pb) = (pt(a)?, pt(b)?);
                let delta = inv * (pb - pa);
                let value = axis.map_or(delta.length(), |ax| ax.of(delta).abs());
                let mut r = Reading::new(Kind::Distance, value);
                r.delta = Some(delta);
                r.axis = *axis;
                r.points = vec![pa, pb];
                Ok(r)
            }
            Measure::Chain { points, closed } => {
                let pts: Vec<DVec3> = points.iter().map(pt).collect::<Result<_, _>>()?;
                if pts.len() < 2 {
                    return Err(tw(W::MeasureNeedPoints).to_owned());
                }
                let mut len: f64 = pts.windows(2).map(|w| w[0].distance(w[1])).sum();
                let mut r = Reading::new(Kind::Chain, 0.0);
                if *closed && pts.len() >= 3 {
                    if let (Some(first), Some(last)) = (pts.first(), pts.last()) {
                        len += first.distance(*last);
                    }
                    // Newell: half the length of the sum of edge crosses.
                    let mut n = DVec3::ZERO;
                    for (i, p) in pts.iter().enumerate() {
                        let q = pts[(i + 1) % pts.len()];
                        n += p.cross(q);
                    }
                    r.area = Some(n.length() * 0.5);
                }
                r.value = len;
                if let (Some(first), Some(last)) = (pts.first(), pts.last()) {
                    r.delta = Some(inv * (*last - *first));
                }
                r.points = pts;
                Ok(r)
            }
            Measure::Angle { a, vertex, b } => {
                let (pa, pv, pb) = (pt(a)?, pt(vertex)?, pt(b)?);
                let angle = angle_between(pa - pv, pb - pv)
                    .ok_or_else(|| tw(W::MeasureDegenerate).to_owned())?;
                let mut r = Reading::new(Kind::Angle, angle);
                r.is_angle = true;
                r.points = vec![pa, pv, pb];
                Ok(r)
            }
            Measure::Circle(src) => {
                let c = match src {
                    CircleSource::Cad { object, index } => {
                        let obj = self.station.object(*object).ok_or_else(gone)?;
                        let mesh = obj.mesh.ok_or_else(gone)?;
                        let local = self.station.circles(mesh).get(*index).ok_or_else(gone)?;
                        let w = self.station.world_pose(*object).ok_or_else(gone)?;
                        WorldCircle {
                            centre: w.transform_point(local.centre),
                            axis: (w.rotation * local.axis).normalize_or_zero(),
                            radius: local.radius,
                        }
                    }
                    CircleSource::Through([a, b, c]) => circle_through(pt(a)?, pt(b)?, pt(c)?)
                        .ok_or_else(|| tw(W::MeasureDegenerate).to_owned())?,
                };
                let mut r = Reading::new(Kind::Circle, c.radius * 2.0);
                r.circle = Some(c);
                r.points = vec![c.centre];
                r.coords = Some(relative_to(frame, Pose::from_translation(c.centre)).translation);
                Ok(r)
            }
            Measure::Point { at } => {
                let p = pt(at)?;
                let local = relative_to(frame, Pose::from_translation(p)).translation;
                let mut r = Reading::new(Kind::Point, local.length());
                r.coords = Some(local);
                r.points = vec![p];
                Ok(r)
            }
            Measure::Frames { a, b } => {
                let pa = a.pose(self).ok_or_else(gone)?;
                let pb = b.pose(self).ok_or_else(gone)?;
                let rel = relative_to(pa, pb);
                let (rz, ry, rx) = rel.rotation.normalize().to_euler(glam::EulerRot::ZYX);
                let (_, turn) = rel.rotation.normalize().to_axis_angle();
                let mut turn = turn.abs() % std::f64::consts::TAU;
                if turn > std::f64::consts::PI {
                    turn = std::f64::consts::TAU - turn;
                }
                let mut r = Reading::new(Kind::Frames, rel.translation.length());
                r.relative = Some((rel.translation, DVec3::new(rx, ry, rz), turn));
                r.points = vec![pa.translation, pb.translation];
                r.poses = vec![pa, pb];
                Ok(r)
            }
            Measure::Clearance { from, object } => {
                let p = pt(from)?;
                let near = near(*object, p).ok_or_else(gone)?;
                let mut r = Reading::new(Kind::Clearance, p.distance(near));
                r.delta = Some(inv * (near - p));
                r.points = vec![p, near];
                Ok(r)
            }
        }
    }

    /// The point of a part's surface nearest to a world point.
    #[must_use]
    pub fn nearest_on(&self, object: ObjectId, p: DVec3) -> Option<DVec3> {
        let obj = self.station.object(object)?;
        let mesh = self.station.mesh(obj.mesh?)?;
        let w = self.station.world_pose(object)?;
        let local = w.inverse().transform_point(p);
        let mut best: Option<(f64, DVec3)> = None;
        for i in 0..mesh.triangle_count() {
            let Some([a, b, c]) = mesh.triangle(i) else {
                continue;
            };
            let q = closest_on_triangle(local, a.as_dvec3(), b.as_dvec3(), c.as_dvec3());
            let d = q.distance_squared(local);
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, q));
            }
        }
        best.map(|(_, q)| w.transform_point(q))
    }

    /// The circle of a part nearest to a world point (exact CAD circles):
    /// `(object, index, distance from the rim)`.
    #[must_use]
    pub fn nearest_circle(&self, p: DVec3) -> Option<(ObjectId, usize, f64)> {
        let mut best: Option<(ObjectId, usize, f64)> = None;
        for obj in self.station.objects() {
            if !obj.display.visible {
                continue;
            }
            let (Some(mesh), Some(w)) = (obj.mesh, self.station.world_pose(obj.id)) else {
                continue;
            };
            for (i, c) in self.station.circles(mesh).iter().enumerate() {
                let centre = w.transform_point(c.centre);
                let axis = (w.rotation * c.axis).normalize_or_zero();
                let off = p - centre;
                let along = off.dot(axis);
                let radial = (off - axis * along).length();
                let d = ((radial - c.radius).powi(2) + along * along).sqrt();
                if best.is_none_or(|(_, _, bd)| d < bd) {
                    best = Some((obj.id, i, d));
                }
            }
        }
        best
    }
}

// ---- Kept measurements -----------------------------------------------------

/// A measurement kept in the scene.
#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    /// Its number (M1, M2 …), never reused while the station is open.
    pub id: u32,
    /// What it measures.
    pub measure: Measure,
    /// Drawn in the 3D view.
    pub visible: bool,
}

impl Kept {
    /// Its name (`M3`).
    #[must_use]
    pub fn name(&self) -> String {
        format!("M{}", self.id)
    }
}

/// The measurements kept in a station, and the frame they are read in.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Book {
    /// Kept measurements, oldest first.
    pub kept: Vec<Kept>,
    next: u32,
    /// The reference frame (`None`: the station's work frame).
    pub frame: Option<FrameChoice>,
}

impl Book {
    /// Keep a measurement; returns its number.
    pub fn add(&mut self, measure: Measure) -> u32 {
        self.next = self.next.saturating_add(1).max(1);
        let id = self.next;
        self.kept.push(Kept {
            id,
            measure,
            visible: true,
        });
        id
    }

    /// Drop a kept measurement; false when there is none of that number.
    pub fn remove(&mut self, id: u32) -> bool {
        let before = self.kept.len();
        self.kept.retain(|k| k.id != id);
        self.kept.len() != before
    }

    /// The kept measurement of that number.
    #[must_use]
    pub fn get(&self, id: u32) -> Option<&Kept> {
        self.kept.iter().find(|k| k.id == id)
    }
}

/// `M3`, `m3` or `3` as a number.
#[must_use]
pub fn parse_id(text: &str) -> Option<u32> {
    let t = text.trim();
    let t = t
        .strip_prefix('M')
        .or_else(|| t.strip_prefix('m'))
        .unwrap_or(t);
    t.parse().ok()
}

/// The kept measurements as CSV (name, kind, value, unit, ΔX, ΔY, ΔZ in
/// the reference frame, the frame), values in the units.
#[must_use]
pub fn csv(state: &AppState, units: &Units) -> String {
    let (f, frame) = state.measure_frame();
    let frame_name = state.frame_label(f).replace(',', " ");
    let mut out = String::from("name,kind,value,unit,dx,dy,dz,frame\n");
    for k in &state.measures.kept {
        let Ok(r) = state.read_measure(&k.measure, frame) else {
            out.push_str(&format!(
                "{},{},,,,,,{frame_name}\n",
                k.name(),
                k.measure.kind().id()
            ));
            continue;
        };
        let (value, unit) = if r.is_angle {
            match units.angle {
                AngleUnit::Deg => (format!("{:.6}", r.value.to_degrees()), "deg"),
                AngleUnit::Rad => (format!("{:.8}", r.value), "rad"),
            }
        } else {
            (units.number(r.value), units.length.id())
        };
        let d = r.delta.or(r.relative.map(|(t, _, _)| t)).or(r.coords);
        let (dx, dy, dz) = d.map_or_else(
            || (String::new(), String::new(), String::new()),
            |d| (units.number(d.x), units.number(d.y), units.number(d.z)),
        );
        out.push_str(&format!(
            "{},{},{value},{unit},{dx},{dy},{dz},{frame_name}\n",
            k.name(),
            k.measure.kind().id()
        ));
    }
    out
}

// ---- Scaling ---------------------------------------------------------------

/// What scaling did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Scaled {
    /// Parts whose geometry was scaled.
    pub parts: usize,
    /// Things moved (parts' origins, work objects, targets).
    pub moved: usize,
    /// Exact circles that became ellipses and were dropped.
    pub circles_dropped: usize,
}

/// `p` scaled about `pivot` by `factors` along the axes `axes`.
#[must_use]
pub fn scale_point(p: DVec3, pivot: DVec3, axes: DQuat, factors: DVec3) -> DVec3 {
    let axes = axes.normalize();
    pivot + axes * (factors * (axes.inverse() * (p - pivot)))
}

/// A part's factors along its own axes for `factors` along `axes`: equal
/// factors fit any part; else each of its axes must lie along one of the
/// frame's.
fn local_factors(part: DQuat, axes: DQuat, factors: DVec3) -> Option<DVec3> {
    let same = (factors.x - factors.y).abs() < 1e-12 && (factors.y - factors.z).abs() < 1e-12;
    if same {
        return Some(DVec3::splat(factors.x));
    }
    let mut out = DVec3::ONE;
    for (i, e) in [DVec3::X, DVec3::Y, DVec3::Z].into_iter().enumerate() {
        let along = part.normalize() * e;
        let j = [DVec3::X, DVec3::Y, DVec3::Z]
            .iter()
            .position(|f| (axes.normalize() * *f).dot(along).abs() > 1.0 - 1e-6)?;
        out[i] = factors[j];
    }
    Some(out)
}

impl AppState {
    /// The centre of the box around things (parts by their shape, the
    /// rest by their origin).
    #[must_use]
    pub fn items_centre(&self, items: &[MoveItem]) -> Option<DVec3> {
        let mut lo = DVec3::splat(f64::INFINITY);
        let mut hi = DVec3::splat(f64::NEG_INFINITY);
        let mut add = |p: DVec3| {
            lo = lo.min(p);
            hi = hi.max(p);
        };
        for &item in items {
            if let MoveItem::Object(id) = item
                && let Some(b) = self.station.world_bounds(id)
            {
                add(b.min.as_dvec3());
                add(b.max.as_dvec3());
            } else if let Some((pose, _)) = self.move_item_poses(item) {
                add(pose.translation);
            }
        }
        lo.is_finite().then(|| (lo + hi) * 0.5)
    }

    /// Scale things about `pivot` by `factors` along the axes `axes`
    /// (world): a part's geometry is scaled and its origin moves; work
    /// objects and targets move (their orientation stays). The station's
    /// changes are one undo step; a backup's targets one edit.
    ///
    /// # Errors
    /// A sentence when nothing can be scaled, a factor is not positive, or
    /// a part's axes are not along the frame's for unequal factors (nothing
    /// changes then).
    pub fn scale_items(
        &mut self,
        items: &[MoveItem],
        pivot: DVec3,
        axes: DQuat,
        factors: DVec3,
        label: &str,
    ) -> Result<Scaled, String> {
        if !(factors.is_finite() && factors.min_element() > 0.0 && pivot.is_finite())
            || !axes.is_finite()
        {
            return Err(tw(W::BadNumber).to_owned());
        }
        // Where everything goes, from where it all is now.
        struct Obj {
            id: ObjectId,
            depth: usize,
            after: Pose,
            local: Option<DVec3>,
        }
        let mut objs: Vec<Obj> = Vec::new();
        let mut targets = Vec::new();
        let mut cell = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for &item in items {
            if !seen.insert(item) {
                continue;
            }
            match item {
                MoveItem::Object(id) => {
                    let Some(o) = self.station.object(id) else {
                        continue;
                    };
                    if !movable_kind(o.kind) {
                        continue;
                    }
                    let Some(w) = self.station.world_pose(id) else {
                        continue;
                    };
                    let local = if o.mesh.is_some() {
                        Some(
                            local_factors(w.rotation, axes, factors)
                                .ok_or_else(|| fill(tw(W::ScaleNotAligned), &[&o.name]))?,
                        )
                    } else {
                        None
                    };
                    let mut depth = 0;
                    let mut p = o.parent;
                    while let Some(pid) = p {
                        depth += 1;
                        p = self.station.object(pid).and_then(|x| x.parent);
                        if depth > 64 {
                            break;
                        }
                    }
                    objs.push(Obj {
                        id,
                        depth,
                        after: Pose {
                            translation: scale_point(w.translation, pivot, axes, factors),
                            rotation: w.rotation,
                        },
                        local,
                    });
                }
                MoveItem::Target(id) => {
                    if let Some(w) = self.station.target_world_pose(id) {
                        targets.push((
                            id,
                            Pose {
                                translation: scale_point(w.translation, pivot, axes, factors),
                                rotation: w.rotation,
                            },
                        ));
                    }
                }
                MoveItem::CellTarget(i) => {
                    if let Some(w) = self
                        .cell
                        .as_ref()
                        .and_then(|c| c.build.targets.get(i))
                        .and_then(|t| t.world)
                    {
                        cell.push((
                            i,
                            Pose {
                                translation: scale_point(w.translation, pivot, axes, factors),
                                rotation: w.rotation,
                            },
                        ));
                    }
                }
            }
        }
        if objs.is_empty() && targets.is_empty() && cell.is_empty() {
            return Err(tw(W::ScaleNothing).to_owned());
        }
        // Parents before what hangs on them.
        objs.sort_by_key(|o| o.depth);
        let mut done = Scaled::default();
        let mut undo = Vec::new();
        for o in &objs {
            if let Some(f) = o.local {
                let Some(mesh_id) = self.station.object(o.id).and_then(|x| x.mesh) else {
                    continue;
                };
                let Some(mesh) = self.station.mesh(mesh_id) else {
                    continue;
                };
                let scaled = mesh.scaled(f).map_err(|e| e.to_string())?;
                let circles = self.station.circles(mesh_id);
                let kept: Vec<_> = circles.iter().filter_map(|c| c.scaled(f)).collect();
                done.circles_dropped += circles.len() - kept.len();
                let new_mesh = self.station.add_mesh_with_circles(scaled, kept);
                let old = self
                    .station
                    .set_object_mesh(o.id, Some(new_mesh))
                    .map_err(|e| e.to_string())?;
                undo.push(Step::ObjectMesh {
                    id: o.id,
                    mesh: old,
                });
                done.parts += 1;
            }
            let parent = self
                .station
                .object(o.id)
                .and_then(|x| x.parent)
                .and_then(|p| self.station.world_pose(p))
                .unwrap_or(Pose::IDENTITY);
            let local = relative_to(parent, o.after);
            if let Some(obj) = self.station.object_mut(o.id) {
                let was = std::mem::replace(&mut obj.local_pose, local);
                undo.push(Step::ObjectPose {
                    id: o.id,
                    pose: was,
                });
                done.moved += 1;
            }
        }
        for (id, after) in &targets {
            let Some((_, wobj)) = self.move_item_poses(MoveItem::Target(*id)) else {
                continue;
            };
            if let Some(was) = self.station.set_target_pose(*id, relative_to(wobj, *after)) {
                undo.push(Step::TargetPose { id: *id, pose: was });
                done.moved += 1;
            }
        }
        if !undo.is_empty() {
            self.journal
                .record(Step::Batch(undo), label.to_owned(), None);
        }
        if !cell.is_empty() {
            done.moved += self.edit_backup(|c| c.set_targets_world(&cell, label))?;
        }
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn units_convert_and_read_back() {
        let u = Units {
            length: LengthUnit::In,
            angle: AngleUnit::Rad,
            decimals: Some(3),
        };
        assert_eq!(u.len(25.4), "1.000 in");
        assert_eq!(u.signed(-50.8), "-2.000 in");
        assert_eq!(u.signed(0.0), "+0.000 in");
        assert!(close(u.to_mm(2.0), 50.8));
        assert_eq!(u.angle(std::f64::consts::PI), "3.1416 rad");
        let mm = Units::default();
        assert_eq!(mm.len(412.3649), "412.36 mm");
        assert_eq!(mm.angle(std::f64::consts::FRAC_PI_2), "90.00°");
        assert_eq!(
            Units {
                length: LengthUnit::Ft,
                ..Units::default()
            }
            .len(304.8),
            "1.00000 ft"
        );
        assert_eq!(
            Units {
                length: LengthUnit::Um,
                ..Units::default()
            }
            .len(0.25),
            "250 µm"
        );
        let mut back = Units::default();
        for line in u.to_lines().lines() {
            let (n, v) = line.split_once('=').unwrap();
            assert!(back.read_line(n.trim(), v.trim()));
        }
        assert_eq!(back, u);
        // U steps through every unit and comes back.
        let mut l = LengthUnit::Mm;
        for _ in 0..LengthUnit::ALL.len() {
            l = l.step(false);
        }
        assert_eq!(l, LengthUnit::Mm);
        assert_eq!(LengthUnit::Mm.step(true), LengthUnit::Um);
        assert_eq!(LengthUnit::from_id("µm"), Some(LengthUnit::Um));
    }

    #[test]
    fn a_circle_through_three_points_and_the_nearest_point_of_a_triangle() {
        let c = circle_through(
            DVec3::new(10.0, 0.0, 5.0),
            DVec3::new(0.0, 10.0, 5.0),
            DVec3::new(-10.0, 0.0, 5.0),
        )
        .unwrap();
        assert!(c.centre.distance(DVec3::new(0.0, 0.0, 5.0)) < 1e-9);
        assert!(close(c.radius, 10.0));
        assert!(c.axis.z.abs() > 1.0 - 1e-12);
        assert!(circle_through(DVec3::ZERO, DVec3::X, DVec3::X * 2.0).is_none());
        let (a, b, cc) = (DVec3::ZERO, DVec3::X * 10.0, DVec3::Y * 10.0);
        // Above the face, beyond a corner, beyond an edge.
        assert!(
            closest_on_triangle(DVec3::new(2.0, 2.0, 7.0), a, b, cc)
                .distance(DVec3::new(2.0, 2.0, 0.0))
                < 1e-12
        );
        assert!(closest_on_triangle(DVec3::new(-3.0, -3.0, 0.0), a, b, cc).distance(a) < 1e-12);
        assert!(
            closest_on_triangle(DVec3::new(5.0, -4.0, 1.0), a, b, cc)
                .distance(DVec3::new(5.0, 0.0, 0.0))
                < 1e-12
        );
    }

    #[test]
    fn readings_in_a_frame_follow_what_they_measure() {
        let mut state = AppState::demo();
        let plate = state.object_by_name("Plate").unwrap();
        let t = state.station.targets()[0].id;
        let tp = state.station.target_world_pose(t).unwrap().translation;
        // From the plate's origin to the target, in the world.
        let m = Measure::Distance {
            a: Anchor::Frame(FrameChoice::Object(plate)),
            b: Anchor::Frame(FrameChoice::Target(t)),
            axis: None,
        };
        let po = state.station.world_pose(plate).unwrap().translation;
        let r = state.read_measure(&m, Pose::IDENTITY).unwrap();
        assert!(close(r.value, po.distance(tp)));
        assert!(r.delta.unwrap().distance(tp - po) < 1e-9);
        // In a frame turned a quarter about Z, X along the world's Y.
        let turned = Pose {
            translation: DVec3::new(100.0, 0.0, 0.0),
            rotation: DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2),
        };
        let r = state.read_measure(&m, turned).unwrap();
        let d = tp - po;
        assert!(r.delta.unwrap().distance(DVec3::new(d.y, -d.x, d.z)) < 1e-9);
        // Only along the frame's X.
        let along = Measure::Distance {
            a: Anchor::Frame(FrameChoice::Object(plate)),
            b: Anchor::Frame(FrameChoice::Target(t)),
            axis: Some(Axis::X),
        };
        assert!(close(
            state.read_measure(&along, turned).unwrap().value,
            d.y.abs()
        ));
        // The plate moves 40 mm up: a kept measurement from a point on it
        // to a fixed point follows it.
        let on = Anchor::On {
            object: plate,
            local: DVec3::new(10.0, 20.0, 10.0),
        };
        let fixed = Anchor::Point(DVec3::new(0.0, 0.0, 2000.0));
        let id = state.measures.add(Measure::Distance {
            a: on,
            b: fixed,
            axis: Some(Axis::Z),
        });
        let k = state.measures.get(id).unwrap().measure.clone();
        let before = state.read_measure(&k, Pose::IDENTITY).unwrap().value;
        state
            .apply_move(
                &[MoveItem::Object(plate)],
                crate::align::MoveChange::Offset {
                    frame: crate::align::OffsetFrame::Fixed(Pose::IDENTITY),
                    d: DVec3::new(0.0, 0.0, 40.0),
                    turn: DQuat::IDENTITY,
                },
                "up",
            )
            .unwrap();
        let after = state.read_measure(&k, Pose::IDENTITY).unwrap().value;
        assert!(close(before - after, 40.0), "{before} → {after}");
        // Its text form reads back as the same anchor.
        assert!(on.to_ref(&state).starts_with("on:Plate:10,20,10"));
        assert_eq!(parse_anchor(&state, &on.to_ref(&state)).unwrap(), on);
        assert_eq!(parse_id("M7"), Some(7));
        assert!(state.measures.remove(id));
        assert!(!state.measures.remove(id));
    }

    #[test]
    fn angles_circles_points_frames_and_clearances() {
        let state = AppState::demo();
        let ang = Measure::Angle {
            a: Anchor::Point(DVec3::X * 5.0),
            vertex: Anchor::Point(DVec3::ZERO),
            b: Anchor::Point(DVec3::new(1.0, 1.0, 0.0)),
        };
        let r = state.read_measure(&ang, Pose::IDENTITY).unwrap();
        assert!(close(r.value, std::f64::consts::FRAC_PI_4));
        assert!(r.is_angle);
        let chain = Measure::Chain {
            points: vec![
                Anchor::Point(DVec3::ZERO),
                Anchor::Point(DVec3::X * 30.0),
                Anchor::Point(DVec3::new(30.0, 40.0, 0.0)),
            ],
            closed: true,
        };
        let r = state.read_measure(&chain, Pose::IDENTITY).unwrap();
        assert!(close(r.value, 120.0));
        assert!(close(r.area.unwrap(), 600.0));
        let point = Measure::Point {
            at: Anchor::Point(DVec3::new(110.0, 20.0, 3.0)),
        };
        let frame = Pose::from_translation(DVec3::new(100.0, 0.0, 0.0));
        let r = state.read_measure(&point, frame).unwrap();
        assert!(r.coords.unwrap().distance(DVec3::new(10.0, 20.0, 3.0)) < 1e-12);
        // Frame to frame: 30° about Z and 50 mm along X.
        let a = Pose::from_translation(DVec3::new(0.0, 0.0, 100.0));
        let b = a.compose(Pose {
            translation: DVec3::X * 50.0,
            rotation: DQuat::from_rotation_z(30f64.to_radians()),
        });
        let fm = Measure::Frames {
            a: Anchor::Frame(FrameChoice::Picked(a)),
            b: Anchor::Frame(FrameChoice::Picked(b)),
        };
        let r = state.read_measure(&fm, Pose::IDENTITY).unwrap();
        let (t, rot, turn) = r.relative.unwrap();
        assert!(t.distance(DVec3::X * 50.0) < 1e-9);
        assert!(close(rot.z.to_degrees(), 30.0));
        assert!(close(turn.to_degrees(), 30.0));
        // Clearance: a point 25 mm above the plate's top.
        let plate = state.object_by_name("Plate").unwrap();
        let w = state.station.world_pose(plate).unwrap();
        let above = w.transform_point(DVec3::new(150.0, 100.0, 35.0));
        let cl = Measure::Clearance {
            from: Anchor::Point(above),
            object: plate,
        };
        let r = state.read_measure(&cl, Pose::IDENTITY).unwrap();
        assert!((r.value - 25.0).abs() < 1e-6, "{}", r.value);
        // Commands that make them again read back the same.
        for m in [ang, chain, point, cl] {
            let call = m.to_call(&state);
            assert_eq!(call.name, "measure");
        }
    }

    #[test]
    fn scaling_stretches_parts_and_moves_targets_about_a_point_in_one_undo_step() {
        let mut state = AppState::demo();
        let plate = state.object_by_name("Plate").unwrap();
        let t = state.station.targets()[0].id;
        let w0 = state.station.world_pose(plate).unwrap();
        let size0 = state
            .station
            .mesh(state.station.object(plate).unwrap().mesh.unwrap())
            .unwrap()
            .bounds()
            .unwrap()
            .size();
        let t0 = state.station.target_world_pose(t).unwrap();
        let pivot = w0.translation;
        let done = state
            .scale_items(
                &[MoveItem::Object(plate), MoveItem::Target(t)],
                pivot,
                DQuat::IDENTITY,
                DVec3::new(2.0, 1.0, 1.0),
                "Scale",
            )
            .unwrap();
        assert_eq!(done.parts, 1);
        let size1 = state
            .station
            .mesh(state.station.object(plate).unwrap().mesh.unwrap())
            .unwrap()
            .bounds()
            .unwrap()
            .size();
        assert!((size1.x - size0.x * 2.0).abs() < 1e-3);
        assert!((size1.y - size0.y).abs() < 1e-3);
        let t1 = state.station.target_world_pose(t).unwrap();
        let expect = scale_point(
            t0.translation,
            pivot,
            DQuat::IDENTITY,
            DVec3::new(2.0, 1.0, 1.0),
        );
        assert!(t1.translation.distance(expect) < 1e-6);
        assert!(t1.rotation.dot(t0.rotation).abs() > 1.0 - 1e-12);
        // One undo puts everything back.
        state.undo().unwrap();
        assert!(
            state
                .station
                .target_world_pose(t)
                .unwrap()
                .translation
                .distance(t0.translation)
                < 1e-9
        );
        let size2 = state
            .station
            .mesh(state.station.object(plate).unwrap().mesh.unwrap())
            .unwrap()
            .bounds()
            .unwrap()
            .size();
        assert!((size2.x - size0.x).abs() < 1e-6);
        // Unequal factors along axes the part does not lie along: refused.
        let tilted = DQuat::from_rotation_z(0.3);
        assert!(
            state
                .scale_items(
                    &[MoveItem::Object(plate)],
                    pivot,
                    tilted,
                    DVec3::new(2.0, 1.0, 1.0),
                    "Scale",
                )
                .is_err()
        );
        // Equal factors fit any frame.
        assert!(
            state
                .scale_items(
                    &[MoveItem::Object(plate)],
                    pivot,
                    tilted,
                    DVec3::splat(1.5),
                    "Scale"
                )
                .is_ok()
        );
        assert!(
            state
                .scale_items(
                    &[MoveItem::Object(plate)],
                    pivot,
                    tilted,
                    DVec3::splat(0.0),
                    "Scale"
                )
                .is_err()
        );
    }
}
