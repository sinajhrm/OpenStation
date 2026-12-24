//! How lines look in the 3D view.
//!
//! Every line the view draws is made with a [`Pen`] — the kind of line it
//! is (a path, a target, the selection, the grid …). A pen has a width in
//! screen points and a way of showing the parts of it that solids hide
//! ([`Hidden`]). Every colour a line can take is a [`Role`] (MoveL, the
//! selection, the X axis …), coloured by a [`Scheme`] unless the user
//! chose their own colour.
//!
//! [`Strokes`] holds the user's choices (kept in the settings file). The
//! renderer reads the pens' widths every frame, so a width changes at
//! once; colours are read when lines are made, and caches of made lines
//! key on [`generation`], which changes whenever the look does.

use std::sync::RwLock;

/// The kinds of line the 3D view draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Pen {
    /// The floor grid.
    Grid = 0,
    /// The world axes through the origin.
    Axis = 1,
    /// Frames: work objects, the flange, the tool, a target's axes.
    Frame = 2,
    /// Targets' marks.
    Target = 3,
    /// Program paths (MoveJ, MoveL, MoveC).
    Path = 4,
    /// What is selected.
    Selected = 5,
    /// What is under the pointer.
    Hover = 6,
    /// See-through previews (Move window, patterns, drags).
    Preview = 7,
    /// The tool's trace.
    Trace = 8,
    /// Measurements.
    Measure = 9,
    /// The robot's reach envelope and bounding boxes.
    Envelope = 10,
    /// Marks the checks draw (CAD holes, approach lines).
    Marks = 11,
    /// The robot's tool and the move running now.
    Tool = 12,
    /// Parts' edges (Shaded with edges, Wireframe).
    Edge = 13,
}

/// How many pens there are (the renderer's table has room for 16).
pub const PENS: usize = 14;

impl Pen {
    /// Every pen, in the order Preferences lists them.
    pub const ALL: [Self; PENS] = [
        Self::Path,
        Self::Target,
        Self::Selected,
        Self::Hover,
        Self::Frame,
        Self::Edge,
        Self::Preview,
        Self::Trace,
        Self::Measure,
        Self::Tool,
        Self::Marks,
        Self::Axis,
        Self::Grid,
        Self::Envelope,
    ];

    /// The pen's word (settings file, commands).
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::Axis => "axis",
            Self::Frame => "frame",
            Self::Target => "target",
            Self::Path => "path",
            Self::Selected => "selected",
            Self::Hover => "hover",
            Self::Preview => "preview",
            Self::Trace => "trace",
            Self::Measure => "measure",
            Self::Envelope => "envelope",
            Self::Marks => "marks",
            Self::Tool => "tool",
            Self::Edge => "edge",
        }
    }

    /// The pen a word names.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|p| p.id().eq_ignore_ascii_case(id))
    }

    /// Its slot in the renderer's table.
    #[must_use]
    pub fn index(self) -> usize {
        self as usize
    }

    /// Width before the user's choices (screen points).
    #[must_use]
    pub fn default_width(self) -> f32 {
        match self {
            Self::Grid => 1.0,
            Self::Axis => 2.0,
            Self::Frame => 1.8,
            Self::Target => 1.8,
            Self::Path => 2.4,
            Self::Selected => 3.8,
            Self::Hover => 3.2,
            Self::Preview => 2.0,
            Self::Trace => 2.6,
            Self::Measure => 2.4,
            Self::Envelope => 1.2,
            Self::Marks => 2.0,
            Self::Tool => 2.4,
            Self::Edge => 1.2,
        }
    }

    /// What shows of it behind solids before the user's choices.
    #[must_use]
    pub fn default_hidden(self) -> Hidden {
        match self {
            Self::Grid | Self::Envelope | Self::Edge => Hidden::Hide,
            Self::Selected | Self::Hover | Self::Measure => Hidden::Show,
            Self::Axis
            | Self::Frame
            | Self::Target
            | Self::Path
            | Self::Preview
            | Self::Trace
            | Self::Marks
            | Self::Tool => Hidden::Dim,
        }
    }
}

/// What shows of a line where a solid is in front of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hidden {
    /// Nothing (as solids hide).
    Hide,
    /// The line, faint.
    Dim,
    /// The line, nearly as strong as in sight.
    Show,
}

impl Hidden {
    /// Every choice, in menu order.
    pub const ALL: [Self; 3] = [Self::Hide, Self::Dim, Self::Show];

    /// The word for it.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Hide => "hide",
            Self::Dim => "dim",
            Self::Show => "show",
        }
    }

    /// The choice a word names.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|h| h.id().eq_ignore_ascii_case(id))
    }

    /// How strong the hidden part is drawn (0 = not at all).
    #[must_use]
    pub fn alpha(self) -> f32 {
        match self {
            Self::Hide => 0.0,
            Self::Dim => 0.3,
            Self::Show => 0.8,
        }
    }
}

/// How heavy every line is, on top of each pen's own width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Weight {
    /// Thin lines.
    Thin,
    /// The usual weight.
    #[default]
    Normal,
    /// Bolder lines.
    Bold,
    /// Very bold lines (presentations, large screens).
    Heavy,
}

impl Weight {
    /// Every weight, in menu order.
    pub const ALL: [Self; 4] = [Self::Thin, Self::Normal, Self::Bold, Self::Heavy];

    /// The word for it.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Thin => "thin",
            Self::Normal => "normal",
            Self::Bold => "bold",
            Self::Heavy => "heavy",
        }
    }

    /// The weight a word names.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|w| w.id().eq_ignore_ascii_case(id))
    }

    /// The factor on every pen's width.
    #[must_use]
    pub fn factor(self) -> f32 {
        match self {
            Self::Thin => 0.7,
            Self::Normal => 1.0,
            Self::Bold => 1.5,
            Self::Heavy => 2.2,
        }
    }
}

/// A set of line colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scheme {
    /// Standard on dark backgrounds, Print on the light theme.
    #[default]
    Auto,
    /// The usual colours (on a dark background).
    Standard,
    /// Stronger, more saturated colours.
    Vivid,
    /// Colours told apart with the common colour-vision deficiencies (the
    /// Okabe–Ito palette).
    ColourBlind,
    /// Darker colours for a light background and for printing.
    Print,
}

impl Scheme {
    /// Every scheme, in menu order.
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::Standard,
        Self::Vivid,
        Self::ColourBlind,
        Self::Print,
    ];

    /// The word for it.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Standard => "standard",
            Self::Vivid => "vivid",
            Self::ColourBlind => "colourblind",
            Self::Print => "print",
        }
    }

    /// The scheme a word names (`colorblind` too).
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        if id.eq_ignore_ascii_case("colorblind") {
            return Some(Self::ColourBlind);
        }
        Self::ALL
            .into_iter()
            .find(|s| s.id().eq_ignore_ascii_case(id))
    }
}

/// The colours lines take.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// Minor grid lines.
    GridMinor,
    /// Major grid lines.
    GridMajor,
    /// X axes.
    AxisX,
    /// Y axes.
    AxisY,
    /// Z axes.
    AxisZ,
    /// MoveJ.
    Joint,
    /// MoveL.
    Linear,
    /// MoveC.
    Circular,
    /// The selection.
    Selected,
    /// Under the pointer.
    Hover,
    /// Targets' marks.
    Target,
    /// Previews.
    Preview,
    /// The trace where the tool has been.
    TraceDone,
    /// The trace still ahead.
    TraceAhead,
    /// Measurements.
    Measure,
    /// The reach envelope.
    Envelope,
    /// The tool and the move running now.
    Tool,
    /// Parts' edges (by default a darker shade of the part's colour).
    Edge,
    /// Bodies in contact (the collision check during playback, the live
    /// highlight): their tint, the cross at the contact. Last, so that the
    /// other roles keep their slots.
    Collision,
}

/// How many colour roles there are.
pub const ROLES: usize = 19;

impl Role {
    /// Every role, in the order Preferences lists them.
    pub const ALL: [Self; ROLES] = [
        Self::Joint,
        Self::Linear,
        Self::Circular,
        Self::Target,
        Self::Selected,
        Self::Hover,
        Self::Preview,
        Self::TraceDone,
        Self::TraceAhead,
        Self::Measure,
        Self::Tool,
        Self::Edge,
        Self::AxisX,
        Self::AxisY,
        Self::AxisZ,
        Self::GridMinor,
        Self::GridMajor,
        Self::Envelope,
        Self::Collision,
    ];

    /// The role's word (settings file, commands).
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::GridMinor => "grid_minor",
            Self::GridMajor => "grid_major",
            Self::AxisX => "axis_x",
            Self::AxisY => "axis_y",
            Self::AxisZ => "axis_z",
            Self::Joint => "movej",
            Self::Linear => "movel",
            Self::Circular => "movec",
            Self::Selected => "selected",
            Self::Hover => "hover",
            Self::Target => "target",
            Self::Preview => "preview",
            Self::TraceDone => "trace",
            Self::TraceAhead => "trace_ahead",
            Self::Measure => "measure",
            Self::Envelope => "envelope",
            Self::Tool => "tool",
            Self::Edge => "edge",
            Self::Collision => "collision",
        }
    }

    /// The role a word names.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|r| r.id().eq_ignore_ascii_case(id))
    }

    fn slot(self) -> usize {
        self as usize
    }
}

/// A scheme's colour for a role (sRGB). The edge role's alpha 0 means "a
/// darker shade of the part's own colour".
#[must_use]
pub fn scheme_color(scheme: Scheme, role: Role) -> [u8; 4] {
    use Role as R;
    let rgb: [u8; 3] = match scheme {
        Scheme::Auto | Scheme::Standard => match role {
            R::GridMinor => [70, 72, 76],
            R::GridMajor => [100, 103, 108],
            R::AxisX => [225, 64, 64],
            R::AxisY => [72, 205, 72],
            R::AxisZ => [72, 116, 240],
            R::Joint => [160, 170, 195],
            R::Linear => [70, 205, 240],
            R::Circular => [210, 125, 245],
            R::Selected => [255, 225, 60],
            R::Hover => [140, 205, 255],
            R::Target => [230, 230, 230],
            R::Preview => [70, 200, 255],
            R::TraceDone => [255, 150, 40],
            R::TraceAhead => [125, 95, 60],
            R::Measure => [255, 105, 205],
            R::Envelope => [95, 165, 225],
            R::Tool => [255, 190, 40],
            R::Edge => return [0, 0, 0, 0],
            R::Collision => [255, 45, 45],
        },
        Scheme::Vivid => match role {
            R::GridMinor => [78, 82, 90],
            R::GridMajor => [118, 124, 134],
            R::AxisX => [255, 50, 50],
            R::AxisY => [40, 235, 70],
            R::AxisZ => [60, 120, 255],
            R::Joint => [200, 210, 240],
            R::Linear => [0, 235, 255],
            R::Circular => [240, 100, 255],
            R::Selected => [255, 240, 0],
            R::Hover => [110, 225, 255],
            R::Target => [255, 255, 255],
            R::Preview => [0, 205, 255],
            R::TraceDone => [255, 135, 0],
            R::TraceAhead => [150, 105, 50],
            R::Measure => [255, 70, 190],
            R::Envelope => [80, 175, 255],
            R::Tool => [255, 200, 0],
            R::Edge => [10, 10, 12],
            R::Collision => [255, 15, 30],
        },
        // Okabe & Ito, "Color Universal Design" (2002/2008): orange
        // #E69F00, sky blue #56B4E9, bluish green #009E73, yellow #F0E442,
        // blue #0072B2, vermillion #D55E00, reddish purple #CC79A7.
        Scheme::ColourBlind => match role {
            R::GridMinor => [72, 72, 72],
            R::GridMajor => [104, 104, 104],
            R::AxisX => [213, 94, 0],
            R::AxisY => [0, 158, 115],
            R::AxisZ => [86, 180, 233],
            R::Joint => [175, 175, 175],
            R::Linear => [86, 180, 233],
            R::Circular => [204, 121, 167],
            R::Selected => [240, 228, 66],
            R::Hover => [0, 158, 115],
            R::Target => [240, 240, 240],
            R::Preview => [86, 180, 233],
            R::TraceDone => [230, 159, 0],
            R::TraceAhead => [120, 90, 40],
            R::Measure => [213, 94, 0],
            R::Envelope => [0, 114, 178],
            R::Tool => [230, 159, 0],
            R::Edge => return [0, 0, 0, 0],
            // The set's warning colour (vermillion).
            R::Collision => [213, 94, 0],
        },
        Scheme::Print => match role {
            R::GridMinor => [196, 198, 202],
            R::GridMajor => [160, 164, 170],
            R::AxisX => [200, 30, 30],
            R::AxisY => [20, 150, 40],
            R::AxisZ => [30, 80, 210],
            R::Joint => [90, 100, 125],
            R::Linear => [0, 115, 170],
            R::Circular => [140, 50, 180],
            R::Selected => [235, 120, 0],
            R::Hover => [0, 110, 220],
            R::Target => [40, 40, 40],
            R::Preview => [0, 140, 220],
            R::TraceDone => [210, 90, 0],
            R::TraceAhead => [190, 160, 130],
            R::Measure => [200, 0, 120],
            R::Envelope => [60, 120, 190],
            R::Tool => [200, 120, 0],
            R::Edge => [30, 30, 34],
            R::Collision => [200, 0, 0],
        },
    };
    [rgb[0], rgb[1], rgb[2], 255]
}

/// The user's choices for lines (Preferences ▸ 3D lines, View ▸ Lines,
/// `view.lines`).
#[derive(Debug, Clone, PartialEq)]
pub struct Strokes {
    /// The factor on every width.
    pub weight: Weight,
    /// The colour set.
    pub scheme: Scheme,
    /// A thin dark (light on a light theme) outline around lines, so they
    /// stand out on any background.
    pub halo: bool,
    /// Widths the user chose (screen points), by pen.
    pub widths: [Option<f32>; PENS],
    /// What shows behind solids, by pen.
    pub hidden: [Option<Hidden>; PENS],
    /// Colours the user chose (sRGB), by role.
    pub colors: [Option<[u8; 3]>; ROLES],
}

impl Default for Strokes {
    fn default() -> Self {
        Self {
            weight: Weight::Normal,
            scheme: Scheme::Auto,
            halo: true,
            widths: [None; PENS],
            hidden: [None; PENS],
            colors: [None; ROLES],
        }
    }
}

/// Thinnest and thickest pen (screen points, before the weight).
pub const WIDTH_RANGE: (f32, f32) = (0.5, 12.0);

fn clamp_width(w: f32) -> Option<f32> {
    w.is_finite().then(|| w.clamp(WIDTH_RANGE.0, WIDTH_RANGE.1))
}

/// `#rrggbb` (or `rrggbb`) as sRGB.
#[must_use]
pub fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let t = text.trim().trim_start_matches('#');
    if t.len() != 6 || !t.is_ascii() {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(t.get(i..i + 2)?, 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// sRGB as `#rrggbb`.
#[must_use]
pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

impl Strokes {
    /// The scheme actually used (Auto follows the light theme).
    #[must_use]
    pub fn scheme_for(&self, light: bool) -> Scheme {
        match self.scheme {
            Scheme::Auto if light => Scheme::Print,
            Scheme::Auto => Scheme::Standard,
            s => s,
        }
    }

    /// A pen's width before the weight (the user's or the default).
    #[must_use]
    pub fn base_width(&self, pen: Pen) -> f32 {
        self.widths
            .get(pen.index())
            .copied()
            .flatten()
            .unwrap_or_else(|| pen.default_width())
    }

    /// A pen's width on screen (points): its width times the weight.
    #[must_use]
    pub fn width(&self, pen: Pen) -> f32 {
        self.base_width(pen) * self.weight.factor()
    }

    /// What shows of a pen behind solids.
    #[must_use]
    pub fn hidden(&self, pen: Pen) -> Hidden {
        self.hidden
            .get(pen.index())
            .copied()
            .flatten()
            .unwrap_or_else(|| pen.default_hidden())
    }

    /// A role's colour (the user's, or the scheme's).
    #[must_use]
    pub fn color(&self, role: Role, light: bool) -> [u8; 4] {
        match self.colors.get(role.slot()).copied().flatten() {
            Some([r, g, b]) => [r, g, b, 255],
            None => scheme_color(self.scheme_for(light), role),
        }
    }

    /// Set a pen's width (`None`: back to its default).
    pub fn set_width(&mut self, pen: Pen, width: Option<f32>) {
        if let Some(slot) = self.widths.get_mut(pen.index()) {
            *slot = width.and_then(clamp_width);
        }
    }

    /// Set what shows of a pen behind solids (`None`: its default).
    pub fn set_hidden(&mut self, pen: Pen, hidden: Option<Hidden>) {
        if let Some(slot) = self.hidden.get_mut(pen.index()) {
            *slot = hidden;
        }
    }

    /// Set a role's colour (`None`: the scheme's).
    pub fn set_color(&mut self, role: Role, color: Option<[u8; 3]>) {
        if let Some(slot) = self.colors.get_mut(role.slot()) {
            *slot = color;
        }
    }

    /// Read one settings-file line (`lines.…`); false when it is not one.
    pub fn read_line(&mut self, name: &str, value: &str) -> bool {
        let Some(rest) = name.strip_prefix("lines.") else {
            return false;
        };
        match rest {
            "weight" => {
                if let Some(w) = Weight::from_id(value) {
                    self.weight = w;
                }
            }
            "scheme" => {
                if let Some(s) = Scheme::from_id(value) {
                    self.scheme = s;
                }
            }
            "halo" => self.halo = value != "off",
            _ => {
                if let Some(pen) = rest.strip_prefix("width.").and_then(Pen::from_id) {
                    if let Ok(w) = value.parse::<f32>() {
                        self.set_width(pen, Some(w));
                    }
                } else if let Some(pen) = rest.strip_prefix("hidden.").and_then(Pen::from_id) {
                    if let Some(h) = Hidden::from_id(value) {
                        self.set_hidden(pen, Some(h));
                    }
                } else if let Some(role) = rest.strip_prefix("color.").and_then(Role::from_id)
                    && let Some(c) = parse_hex(value)
                {
                    self.set_color(role, Some(c));
                }
            }
        }
        true
    }

    /// The settings-file lines for these choices.
    #[must_use]
    pub fn to_lines(&self) -> String {
        let mut text = format!(
            "lines.weight = {}\nlines.scheme = {}\nlines.halo = {}\n",
            self.weight.id(),
            self.scheme.id(),
            if self.halo { "on" } else { "off" }
        );
        for pen in Pen::ALL {
            if let Some(w) = self.widths.get(pen.index()).copied().flatten() {
                text.push_str(&format!("lines.width.{} = {w}\n", pen.id()));
            }
            if let Some(h) = self.hidden.get(pen.index()).copied().flatten() {
                text.push_str(&format!("lines.hidden.{} = {}\n", pen.id(), h.id()));
            }
        }
        for role in Role::ALL {
            if let Some(c) = self.colors.get(role.slot()).copied().flatten() {
                text.push_str(&format!("lines.color.{} = {}\n", role.id(), hex(c)));
            }
        }
        text
    }
}

/// The look in use: the choices and whether the theme is light.
#[derive(Debug, Clone, PartialEq)]
struct Current {
    strokes: Strokes,
    light: bool,
    generation: u64,
}

static CURRENT: RwLock<Option<Current>> = RwLock::new(None);

fn with<T>(f: impl FnOnce(&Strokes, bool) -> T) -> T {
    match CURRENT.read() {
        Ok(guard) => match guard.as_ref() {
            Some(c) => f(&c.strokes, c.light),
            None => f(&Strokes::default(), false),
        },
        Err(_) => f(&Strokes::default(), false),
    }
}

/// Use these choices from now on (the window calls this every frame; the
/// generation changes only when something did).
pub fn sync(strokes: &Strokes, light: bool) {
    let same = CURRENT.read().ok().is_some_and(|g| {
        g.as_ref()
            .is_some_and(|c| c.light == light && c.strokes == *strokes)
    });
    if same {
        return;
    }
    if let Ok(mut g) = CURRENT.write() {
        let generation = g.as_ref().map_or(1, |c| c.generation.wrapping_add(1));
        *g = Some(Current {
            strokes: strokes.clone(),
            light,
            generation,
        });
    }
}

/// Changes whenever the look does (caches of made lines key on it).
#[must_use]
pub fn generation() -> u64 {
    CURRENT
        .read()
        .ok()
        .and_then(|g| g.as_ref().map(|c| c.generation))
        .unwrap_or(0)
}

/// A role's colour in the look in use.
#[must_use]
pub fn color(role: Role) -> [u8; 4] {
    with(|s, light| s.color(role, light))
}

/// The colour of a body in contact: its own colour (`rgb`, as the 3D view
/// draws objects) halfway toward the collision role's colour, so the part
/// still reads as itself. The 3D view applies it before the selected and
/// hover tints.
#[must_use]
pub fn collision_tint(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = crate::render::plan::linear_from_srgb({
        let [r, g, b, _] = color(Role::Collision);
        [r, g, b]
    });
    [
        rgb[0] * 0.5 + r * 0.5,
        rgb[1] * 0.5 + g * 0.5,
        rgb[2] * 0.5 + b * 0.5,
    ]
}

/// A pen's width in the look in use (screen points).
#[must_use]
pub fn width(pen: Pen) -> f32 {
    with(|s, _| s.width(pen))
}

/// The renderer's pen table: per pen `[half width, halo width, hidden
/// alpha, 0]` (points).
#[must_use]
pub fn gpu_pens() -> [[f32; 4]; 16] {
    with(|s, _| {
        let mut out = [[1.0, 0.0, 0.0, 0.0]; 16];
        for pen in Pen::ALL {
            if let Some(slot) = out.get_mut(pen.index()) {
                let halo = if s.halo && pen != Pen::Grid && pen != Pen::Edge {
                    1.1
                } else {
                    0.0
                };
                *slot = [s.width(pen) * 0.5, halo, s.hidden(pen).alpha(), 0.0];
            }
        }
        out
    })
}

/// The outline's colour (linear RGB with alpha): dark on dark themes,
/// white on the light theme.
#[must_use]
pub fn halo_color() -> [f32; 4] {
    with(|_, light| {
        if light {
            [1.0, 1.0, 1.0, 0.75]
        } else {
            [0.0, 0.0, 0.0, 0.6]
        }
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn words_round_trip() {
        for p in Pen::ALL {
            assert_eq!(Pen::from_id(p.id()), Some(p));
        }
        for r in Role::ALL {
            assert_eq!(Role::from_id(r.id()), Some(r));
        }
        for w in Weight::ALL {
            assert_eq!(Weight::from_id(w.id()), Some(w));
        }
        for s in Scheme::ALL {
            assert_eq!(Scheme::from_id(s.id()), Some(s));
        }
        for h in Hidden::ALL {
            assert_eq!(Hidden::from_id(h.id()), Some(h));
        }
        assert_eq!(Scheme::from_id("colorblind"), Some(Scheme::ColourBlind));
        // Every pen fits the renderer's table, each in its own slot.
        let mut slots: Vec<usize> = Pen::ALL.iter().map(|p| p.index()).collect();
        slots.sort_unstable();
        slots.dedup();
        assert_eq!(slots.len(), PENS);
        assert!(slots.iter().all(|s| *s < 16));
        let mut roles: Vec<usize> = Role::ALL.iter().map(|r| r.slot()).collect();
        roles.sort_unstable();
        roles.dedup();
        assert_eq!(roles.len(), ROLES);
        // Nineteen roles since the collision highlight, which came last so
        // the others kept their slots.
        assert_eq!(ROLES, 19);
        assert_eq!(Role::Collision.slot(), ROLES - 1);
    }

    #[test]
    fn old_settings_without_collision_colour_still_load() {
        // A settings file written before the collision role existed: other
        // roles' colours, no `lines.color.collision`.
        let old = "lines.weight = bold\nlines.scheme = standard\nlines.halo = on\n\
                   lines.color.movel = #102030\nlines.color.edge = #405060\n";
        let mut s = Strokes::default();
        for line in old.lines() {
            let (n, v) = line.split_once('=').unwrap();
            assert!(s.read_line(n.trim(), v.trim()));
        }
        assert_eq!(s.weight, Weight::Bold);
        assert_eq!(s.color(Role::Linear, false), [0x10, 0x20, 0x30, 255]);
        assert_eq!(s.color(Role::Edge, false), [0x40, 0x50, 0x60, 255]);
        // The collision colour is the scheme's, a red, and distinct from
        // the selection and the hover colours in every scheme.
        assert_eq!(
            s.color(Role::Collision, false),
            scheme_color(Scheme::Standard, Role::Collision)
        );
        for scheme in Scheme::ALL {
            let c = scheme_color(scheme, Role::Collision);
            assert!(c[0] > c[1] && c[0] > c[2], "{scheme:?}: {c:?}");
            assert_ne!(c, scheme_color(scheme, Role::Selected), "{scheme:?}");
            assert_ne!(c, scheme_color(scheme, Role::Hover), "{scheme:?}");
        }
        // A file that names it keeps the user's colour, and writes it back.
        let mut chosen = s.clone();
        assert!(chosen.read_line("lines.color.collision", "#ff00ff"));
        assert_eq!(chosen.color(Role::Collision, false), [255, 0, 255, 255]);
        assert!(
            chosen
                .to_lines()
                .contains("lines.color.collision = #ff00ff")
        );
        assert!(!s.to_lines().contains("collision"));
    }

    #[test]
    fn choices_are_kept_as_text_and_checked() {
        let mut s = Strokes {
            weight: Weight::Bold,
            scheme: Scheme::ColourBlind,
            halo: false,
            ..Strokes::default()
        };
        s.set_width(Pen::Path, Some(4.0));
        s.set_width(Pen::Grid, Some(99.0));
        s.set_hidden(Pen::Target, Some(Hidden::Show));
        s.set_color(Role::Linear, Some([1, 2, 3]));
        assert_eq!(s.base_width(Pen::Grid), WIDTH_RANGE.1);
        assert!((s.width(Pen::Path) - 6.0).abs() < 1e-6);
        assert_eq!(s.color(Role::Linear, false), [1, 2, 3, 255]);
        let mut back = Strokes::default();
        for line in s.to_lines().lines() {
            let (n, v) = line.split_once('=').unwrap();
            assert!(back.read_line(n.trim(), v.trim()));
        }
        assert_eq!(back, s);
        // Bad values leave the defaults.
        let mut bad = Strokes::default();
        assert!(bad.read_line("lines.width.path", "NaN"));
        assert!(bad.read_line("lines.color.movel", "#12345"));
        assert!(bad.read_line("lines.weight", "huge"));
        assert!(!bad.read_line("theme", "dark"));
        assert_eq!(bad, Strokes::default());
    }

    #[test]
    fn auto_follows_the_light_theme_and_the_table_carries_the_widths() {
        let s = Strokes::default();
        assert_eq!(s.scheme_for(true), Scheme::Print);
        assert_eq!(s.scheme_for(false), Scheme::Standard);
        assert_eq!(
            s.color(Role::Selected, false),
            scheme_color(Scheme::Standard, Role::Selected)
        );
        assert_ne!(
            s.color(Role::Target, true),
            s.color(Role::Target, false),
            "targets must show on a light background"
        );
        // The selection is bolder than a path, which is bolder than the grid.
        assert!(s.width(Pen::Selected) > s.width(Pen::Path));
        assert!(s.width(Pen::Path) > s.width(Pen::Grid));
        assert_eq!(parse_hex("#46C8EB"), Some([0x46, 0xc8, 0xeb]));
        assert_eq!(hex([0x46, 0xc8, 0xeb]), "#46c8eb");
        assert_eq!(parse_hex("xyzxyz"), None);
    }
}
