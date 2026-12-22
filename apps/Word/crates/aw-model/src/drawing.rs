//! DrawingML graphics as the reader understood them: where a floating (anchored) or inline
//! drawing goes, and what it draws (pictures, preset and custom geometry, groups).
//!
//! A [`Drawing`] is kept *beside* the verbatim XML of its object (`InlineObject::Opaque`),
//! never instead of it: the writer always writes the XML, so an untouched drawing
//! round-trips byte for byte. The description is derived data for layout and painting,
//! which is why [`DrawingSlot`] compares equal and hashes alike whatever it holds.
//!
//! Units: EMU (914400 per inch, 12700 per point) for positions and sizes, 60000ths of a
//! degree for angles, 1000ths of a percent for percentages, as in the file.
//!
//! [`Shape::outline`] turns preset (`a:prstGeom`) and custom (`a:custGeom`) geometry into
//! paths in the shape's own coordinates (EMU, origin top-left, y down), evaluating the
//! DrawingML guide formulas, so every consumer draws the same outline.

use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::Arc;

use crate::color::Rgb;
use crate::doc::ImageId;
use crate::units::Emu;

// ---------------------------------------------------------------------------
// Slot kept in the model
// ---------------------------------------------------------------------------

/// What the reader understood of an object's drawing, if anything.
///
/// Derived from the object's verbatim XML (never written back), so two slots are always
/// equal and hash alike: equality of objects is decided by their XML.
#[derive(Clone, Debug, Default)]
pub struct DrawingSlot(pub Option<Arc<Drawing>>);

impl DrawingSlot {
    /// A slot holding `d`.
    pub fn new(d: Drawing) -> Self {
        Self(Some(Arc::new(d)))
    }

    /// The drawing, when the reader understood one.
    pub fn get(&self) -> Option<&Drawing> {
        self.0.as_deref()
    }

    /// The pictures the drawing draws (document image ids, in drawing order).
    pub fn images(&self) -> Vec<ImageId> {
        let mut out = Vec::new();
        if let Some(d) = self.get() {
            d.root.images_into(&mut out, 0);
        }
        out
    }

    /// Renumber the pictures the drawing draws (`f` gives each image's new id), as when
    /// the object moves to another document's image store (copy and paste).
    pub fn map_images(&mut self, mut f: impl FnMut(ImageId) -> ImageId) {
        if self.images().is_empty() {
            return;
        }
        if let Some(d) = self.0.as_mut() {
            Arc::make_mut(d).root.map_images(&mut f, 0);
        }
    }
}

impl PartialEq for DrawingSlot {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for DrawingSlot {}

impl std::hash::Hash for DrawingSlot {
    fn hash<H: std::hash::Hasher>(&self, _: &mut H) {}
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

/// One `wp:inline` / `wp:anchor` (from a `w:drawing`, or the DrawingML choice of an
/// `mc:AlternateContent`).
#[derive(Clone, Debug, PartialEq)]
pub struct Drawing {
    /// Inline (in the text line) or floating.
    pub placement: Placement,
    /// `wp:extent`: the object's size.
    pub cx: Emu,
    pub cy: Emu,
    /// `wp:effectExtent` l, t, r, b: room shadows/glow take outside the extent.
    pub effect: [Emu; 4],
    /// `wp:docPr/@hidden`.
    pub hidden: bool,
    /// The graphic. Its own transform is mapped onto the extent.
    pub root: Shape,
    /// Everything in the graphic can be drawn. `false` when some part was left out
    /// (text in text boxes, charts, unknown preset shapes, effects we do not draw...).
    pub complete: bool,
}

/// Inline or floating.
#[derive(Clone, Debug, PartialEq)]
pub enum Placement {
    Inline,
    Anchor(Box<Anchor>),
}

/// `wp:anchor` positioning and wrapping.
#[derive(Clone, Debug, PartialEq)]
pub struct Anchor {
    /// `simplePos="1"`: `wp:simplePos` x/y from the page's top-left corner.
    pub simple_pos: Option<(Emu, Emu)>,
    pub horizontal: AxisPos<HRel>,
    pub vertical: AxisPos<VRel>,
    pub wrap: Wrap,
    /// `distT`, `distB`, `distL`, `distR`.
    pub dist: [Emu; 4],
    pub behind_doc: bool,
    pub layout_in_cell: bool,
    pub allow_overlap: bool,
    pub locked: bool,
    /// `relativeHeight`: z-order among floating objects (higher is on top).
    pub z: u32,
    /// `wp14:sizeRelH` / `wp14:sizeRelV`: width/height as a percentage (1000ths) of an
    /// area, when non-zero.
    pub size_rel_h: Option<(SizeRel, i32)>,
    pub size_rel_v: Option<(SizeRel, i32)>,
}

/// One axis of an anchor position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisPos<R> {
    pub relative_from: R,
    pub pos: PosSpec,
}

/// `wp:posOffset`, `wp:align` or `wp14:pctPosHOffset` / `pctPosVOffset`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PosSpec {
    Offset(Emu),
    Align(PosAlign),
    /// 1000ths of a percent of the reference area's size.
    Percent(i32),
}

/// `ST_AlignH` / `ST_AlignV`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PosAlign {
    /// left / top
    Start,
    Center,
    /// right / bottom
    End,
    Inside,
    Outside,
}

/// `ST_RelFromH`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HRel {
    Page,
    Margin,
    Column,
    Character,
    LeftMargin,
    RightMargin,
    InsideMargin,
    OutsideMargin,
}

/// `ST_RelFromV`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VRel {
    Page,
    Margin,
    Paragraph,
    Line,
    TopMargin,
    BottomMargin,
    InsideMargin,
    OutsideMargin,
}

/// `ST_SizeRelFromH` / `ST_SizeRelFromV`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeRel {
    Page,
    Margin,
    LeftMargin,
    RightMargin,
    InsideMargin,
    OutsideMargin,
    TopMargin,
    BottomMargin,
}

/// How text wraps around a floating object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrap {
    /// `wp:wrapNone` (in front of or behind text, see `Anchor::behind_doc`).
    None,
    TopAndBottom,
    Square(WrapSide),
    Tight(WrapSide),
    Through(WrapSide),
}

/// `ST_WrapText`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrapSide {
    Both,
    Left,
    Right,
    Largest,
}

// ---------------------------------------------------------------------------
// Shapes
// ---------------------------------------------------------------------------

/// `a:xfrm` / `a:off`, `a:ext`, `rot`, `flipH`, `flipV`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Xfrm {
    pub x: Emu,
    pub y: Emu,
    pub cx: Emu,
    pub cy: Emu,
    /// Clockwise, 60000ths of a degree.
    pub rot: i32,
    pub flip_h: bool,
    pub flip_v: bool,
}

/// A node of the shape tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    /// Position in the parent's (child) coordinate space. For the root shape only the
    /// rotation and flips matter: it fills the drawing's extent.
    pub xfrm: Xfrm,
    pub kind: ShapeKind,
    pub geometry: Geometry,
    pub fill: Fill,
    pub line: Line,
    /// `wps:style` references (theme colours used when `fill`/`line` are not given).
    pub style: Option<ShapeStyle>,
    /// The shape has a text box (`wps:txbx`); its text is not drawn yet.
    pub has_text: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ShapeKind {
    /// `wps:wsp` (or a canvas background).
    Vector,
    /// `pic:pic`: `image` drawn in the geometry's bounds, `crop` = `a:srcRect` l, t, r, b
    /// (1000ths of a percent of the picture; negative values add space).
    Picture {
        image: Option<ImageId>,
        crop: [i32; 4],
    },
    /// `wpg:wgp` / `wpg:grpSp` / `wpc:wpc`: children placed in the child coordinate space
    /// `ch_off`..`ch_off + ch_ext` mapped onto the group's box.
    Group {
        ch_off: (Emu, Emu),
        ch_ext: (Emu, Emu),
        children: Vec<Shape>,
    },
}

impl Shape {
    /// An empty vector shape filling `xfrm`.
    pub fn new(kind: ShapeKind, xfrm: Xfrm) -> Self {
        Self {
            xfrm,
            kind,
            geometry: Geometry::Preset {
                name: "rect".into(),
                adjust: Vec::new(),
            },
            fill: Fill::Unset,
            line: Line::default(),
            style: None,
            has_text: false,
        }
    }

    /// Image ids of the pictures in this shape and its group's children, in order.
    fn images_into(&self, out: &mut Vec<ImageId>, depth: usize) {
        if depth > MAX_IMAGE_DEPTH {
            return;
        }
        match &self.kind {
            ShapeKind::Picture { image, .. } => out.extend(*image),
            ShapeKind::Group { children, .. } => {
                for c in children {
                    c.images_into(out, depth + 1);
                }
            }
            ShapeKind::Vector => {}
        }
    }

    fn map_images(&mut self, f: &mut dyn FnMut(ImageId) -> ImageId, depth: usize) {
        if depth > MAX_IMAGE_DEPTH {
            return;
        }
        match &mut self.kind {
            ShapeKind::Picture { image, .. } => {
                if let Some(id) = image {
                    *id = f(*id);
                }
            }
            ShapeKind::Group { children, .. } => {
                for c in children {
                    c.map_images(f, depth + 1);
                }
            }
            ShapeKind::Vector => {}
        }
    }
}

/// Deepest group nesting searched for pictures (the reader nests at most 32 groups).
const MAX_IMAGE_DEPTH: usize = 64;

/// `wps:style`: `a:lnRef` / `a:fillRef` index and colour.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShapeStyle {
    pub line: Option<(u32, Color)>,
    pub fill: Option<(u32, Color)>,
}

/// Shape outline: `a:prstGeom` or `a:custGeom`.
#[derive(Clone, Debug, PartialEq)]
pub enum Geometry {
    /// Preset name (`rect`, `ellipse`, `line`...) and `a:avLst` adjust values.
    Preset {
        name: String,
        adjust: Vec<(String, i64)>,
    },
    Custom(CustomGeometry),
}

/// `a:custGeom`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CustomGeometry {
    /// `a:avLst` and `a:gdLst` guides `(name, formula)`, in order.
    pub guides: Vec<(String, String)>,
    pub paths: Vec<GeomPath>,
}

/// `a:path`.
#[derive(Clone, Debug, PartialEq)]
pub struct GeomPath {
    /// Path coordinate space (`w`, `h`); 0 = the shape's size.
    pub w: i64,
    pub h: i64,
    /// `fill != "none"`.
    pub fill: bool,
    pub stroke: bool,
    pub cmds: Vec<PathCmd>,
}

/// A coordinate in a geometry: a number or a guide name.
#[derive(Clone, Debug, PartialEq)]
pub enum GeomVal {
    Lit(i64),
    Guide(String),
}

/// `a:moveTo`, `a:lnTo`, ... in path coordinates.
#[derive(Clone, Debug, PartialEq)]
pub enum PathCmd {
    MoveTo(GeomVal, GeomVal),
    LineTo(GeomVal, GeomVal),
    QuadTo([GeomVal; 4]),
    CubicTo([GeomVal; 6]),
    /// `wR`, `hR`, `stAng`, `swAng`.
    ArcTo([GeomVal; 4]),
    Close,
}

/// `a:noFill`, `a:solidFill`, `a:gradFill` (drawn as its average colour), ...
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Fill {
    /// Not given: the style's fill (if any) applies.
    #[default]
    Unset,
    None,
    Solid(Color),
    /// Gradient stops `(position in 1000ths of a percent, colour)`.
    Gradient(Vec<(i32, Color)>),
}

/// `a:ln`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    /// The shape had an `a:ln` element.
    pub present: bool,
    /// `w`, EMU.
    pub width: Option<Emu>,
    pub fill: Fill,
    pub dash: Dash,
    pub cap: LineCap,
    pub join: LineJoin,
    pub head: Option<Arrow>,
    pub tail: Option<Arrow>,
}

/// `a:prstDash` / `a:custDash`.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Dash {
    #[default]
    Solid,
    /// Preset name (`dash`, `sysDot`, `lgDashDot`...).
    Preset(String),
    /// `a:ds` dash/space pairs in 1000ths of a percent of the line width.
    Custom(Vec<(i32, i32)>),
}

impl Dash {
    /// Dash/gap lengths in multiples of the line width (empty = solid).
    pub fn pattern(&self) -> Vec<f32> {
        let p: &[f32] = match self {
            Dash::Solid => &[],
            Dash::Custom(v) => {
                return v
                    .iter()
                    .flat_map(|&(d, s)| [d as f32 / 100_000.0, s as f32 / 100_000.0])
                    .map(|x| x.clamp(0.0, 1000.0))
                    .collect();
            }
            Dash::Preset(name) => match name.as_str() {
                "dot" => &[1.0, 3.0],
                "dash" => &[4.0, 3.0],
                "lgDash" => &[8.0, 3.0],
                "dashDot" => &[4.0, 3.0, 1.0, 3.0],
                "lgDashDot" => &[8.0, 3.0, 1.0, 3.0],
                "lgDashDotDot" => &[8.0, 3.0, 1.0, 3.0, 1.0, 3.0],
                "sysDash" => &[3.0, 1.0],
                "sysDot" => &[1.0, 1.0],
                "sysDashDot" => &[3.0, 1.0, 1.0, 1.0],
                "sysDashDotDot" => &[3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
                _ => &[],
            },
        };
        p.to_vec()
    }
}

/// `a:ln/@cap`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineCap {
    #[default]
    Flat,
    Round,
    Square,
}

/// `a:round` / `a:bevel` / `a:miter`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineJoin {
    #[default]
    Round,
    Bevel,
    Miter,
}

/// `a:headEnd` / `a:tailEnd`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arrow {
    pub kind: ArrowKind,
    /// `w`: 0 small, 1 medium, 2 large.
    pub width: u8,
    /// `len`: 0 short, 1 medium, 2 long.
    pub length: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrowKind {
    Triangle,
    Stealth,
    Diamond,
    Oval,
    Arrow,
}

// ---------------------------------------------------------------------------
// Colours
// ---------------------------------------------------------------------------

/// A DrawingML colour: a base and its transforms.
#[derive(Clone, Debug, PartialEq)]
pub struct Color {
    pub base: ColorBase,
    pub mods: Vec<ColorMod>,
}

impl Color {
    pub fn rgb(rgb: Rgb) -> Self {
        Self {
            base: ColorBase::Rgb(rgb),
            mods: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorBase {
    /// `a:srgbClr`, `a:scrgbClr`, `a:prstClr`, `a:sysClr` (lastClr), `a:hslClr`.
    Rgb(Rgb),
    /// `a:schemeClr`: index into `Theme::colors` (dk1, lt1, dk2, lt2, accent1..6, hlink,
    /// folHlink); tx1/bg1/tx2/bg2 are mapped to dk1/lt1/dk2/lt2.
    Scheme(u8),
    /// `phClr`: the colour of the style reference that uses this fill/line.
    Placeholder,
}

/// Colour transforms, values in 1000ths of a percent (`hueMod`/`hueOff` in 60000ths of a
/// degree).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMod {
    LumMod(i32),
    LumOff(i32),
    SatMod(i32),
    SatOff(i32),
    HueMod(i32),
    HueOff(i32),
    Tint(i32),
    Shade(i32),
    Alpha(i32),
    AlphaMod(i32),
    AlphaOff(i32),
    Comp,
    Inv,
    Gray,
}

/// A colour ready to paint: RGB and alpha (0 transparent .. 255 opaque).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub rgb: Rgb,
    pub alpha: u8,
}

impl Color {
    /// The colour with the theme's scheme colours (`Theme::colors`) and `placeholder` for
    /// `phClr`.
    pub fn resolve(&self, scheme: &[Rgb; 12], placeholder: Option<Rgba>) -> Rgba {
        let (mut rgb, mut alpha) = match self.base {
            ColorBase::Rgb(c) => (c & 0xFF_FFFF, 1.0f64),
            ColorBase::Scheme(i) => (scheme.get(usize::from(i)).copied().unwrap_or(0), 1.0),
            ColorBase::Placeholder => placeholder
                .map(|p| (p.rgb, f64::from(p.alpha) / 255.0))
                .unwrap_or((0, 1.0)),
        };
        let pct = |v: i32| f64::from(v) / 100_000.0;
        // HSL transforms are applied together after the RGB ones that precede them, as
        // Office does for the usual lumMod/lumOff pairs.
        for m in &self.mods {
            match *m {
                ColorMod::LumMod(_)
                | ColorMod::LumOff(_)
                | ColorMod::SatMod(_)
                | ColorMod::SatOff(_)
                | ColorMod::HueMod(_)
                | ColorMod::HueOff(_) => {
                    let (h, s, l) = rgb_to_hsl(rgb);
                    let (mut h, mut s, mut l) = (h, s, l);
                    match *m {
                        ColorMod::LumMod(v) => l *= pct(v),
                        ColorMod::LumOff(v) => l += pct(v),
                        ColorMod::SatMod(v) => s *= pct(v),
                        ColorMod::SatOff(v) => s += pct(v),
                        ColorMod::HueMod(v) => h *= pct(v),
                        ColorMod::HueOff(v) => h += f64::from(v) / 60_000.0,
                        _ => {}
                    }
                    rgb = hsl_to_rgb(h.rem_euclid(360.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
                }
                ColorMod::Tint(v) => {
                    // Toward white by (1 - tint).
                    let t = pct(v).clamp(0.0, 1.0);
                    rgb = map_channels(rgb, |c| c * t + 255.0 * (1.0 - t));
                }
                ColorMod::Shade(v) => {
                    let t = pct(v).clamp(0.0, 1.0);
                    rgb = map_channels(rgb, |c| c * t);
                }
                ColorMod::Alpha(v) => alpha = pct(v).clamp(0.0, 1.0),
                ColorMod::AlphaMod(v) => alpha = (alpha * pct(v)).clamp(0.0, 1.0),
                ColorMod::AlphaOff(v) => alpha = (alpha + pct(v)).clamp(0.0, 1.0),
                ColorMod::Comp => {
                    let (h, s, l) = rgb_to_hsl(rgb);
                    rgb = hsl_to_rgb((h + 180.0).rem_euclid(360.0), s, l);
                }
                ColorMod::Inv => rgb = !rgb & 0xFF_FFFF,
                ColorMod::Gray => {
                    let [r, g, b] = channels(rgb);
                    let y = (0.299 * r + 0.587 * g + 0.114 * b)
                        .round()
                        .clamp(0.0, 255.0) as u32;
                    rgb = (y << 16) | (y << 8) | y;
                }
            }
        }
        Rgba {
            rgb,
            alpha: (alpha * 255.0).round().clamp(0.0, 255.0) as u8,
        }
    }
}

impl Fill {
    /// The paint of this fill (`None` for no fill or `Unset`); gradients give the average
    /// of their stops.
    pub fn resolve(&self, scheme: &[Rgb; 12], placeholder: Option<Rgba>) -> Option<Rgba> {
        match self {
            Fill::Unset | Fill::None => None,
            Fill::Solid(c) => Some(c.resolve(scheme, placeholder)),
            Fill::Gradient(stops) => {
                if stops.is_empty() {
                    return None;
                }
                let n = stops.len() as f64;
                let (mut r, mut g, mut b, mut a) = (0.0, 0.0, 0.0, 0.0);
                for (_, c) in stops {
                    let p = c.resolve(scheme, placeholder);
                    let [cr, cg, cb] = channels(p.rgb);
                    r += cr;
                    g += cg;
                    b += cb;
                    a += f64::from(p.alpha);
                }
                let to = |v: f64| (v / n).round().clamp(0.0, 255.0) as u32;
                Some(Rgba {
                    rgb: (to(r) << 16) | (to(g) << 8) | to(b),
                    alpha: to(a) as u8,
                })
            }
        }
    }
}

fn channels(rgb: Rgb) -> [f64; 3] {
    [
        f64::from((rgb >> 16) & 0xFF),
        f64::from((rgb >> 8) & 0xFF),
        f64::from(rgb & 0xFF),
    ]
}

fn map_channels(rgb: Rgb, f: impl Fn(f64) -> f64) -> Rgb {
    let [r, g, b] = channels(rgb).map(|c| f(c).round().clamp(0.0, 255.0) as u32);
    (r << 16) | (g << 8) | b
}

fn rgb_to_hsl(rgb: Rgb) -> (f64, f64, f64) {
    let [r, g, b] = channels(rgb).map(|c| c / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d < 1e-12 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-12);
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s.clamp(0.0, 1.0), l)
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> Rgb {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h / 60.0;
    let x = c * (1.0 - (hp.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let to = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    (to(r) << 16) | (to(g) << 8) | to(b)
}

/// `a:prstClr` names (the common ones; others are black).
pub fn preset_color(name: &str) -> Rgb {
    match name {
        "black" => 0x000000,
        "white" => 0xFFFFFF,
        "red" => 0xFF0000,
        "green" => 0x008000,
        "lime" => 0x00FF00,
        "blue" => 0x0000FF,
        "yellow" => 0xFFFF00,
        "cyan" | "aqua" => 0x00FFFF,
        "magenta" | "fuchsia" => 0xFF00FF,
        "gray" | "grey" => 0x808080,
        "silver" => 0xC0C0C0,
        "darkGray" | "dkGray" => 0xA9A9A9,
        "lightGray" | "ltGray" => 0xD3D3D3,
        "maroon" => 0x800000,
        "navy" => 0x000080,
        "olive" => 0x808000,
        "orange" => 0xFFA500,
        "purple" => 0x800080,
        "teal" => 0x008080,
        "brown" => 0xA52A2A,
        "pink" => 0xFFC0CB,
        "gold" => 0xFFD700,
        _ => 0x000000,
    }
}

/// `a:schemeClr/@val` to a `Theme::colors` index.
pub fn scheme_index(name: &str) -> Option<u8> {
    Some(match name {
        "dk1" | "tx1" => 0,
        "lt1" | "bg1" => 1,
        "dk2" | "tx2" => 2,
        "lt2" | "bg2" => 3,
        "accent1" => 4,
        "accent2" => 5,
        "accent3" => 6,
        "accent4" => 7,
        "accent5" => 8,
        "accent6" => 9,
        "hlink" => 10,
        "folHlink" => 11,
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Geometry evaluation
// ---------------------------------------------------------------------------

/// A resolved path command in shape coordinates (EMU as `f64`, origin top-left).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    Move(f64, f64),
    Line(f64, f64),
    Quad(f64, f64, f64, f64),
    Cubic(f64, f64, f64, f64, f64, f64),
    Close,
}

/// One outline path of a shape.
#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    pub segs: Vec<Seg>,
    pub fill: bool,
    pub stroke: bool,
}

/// Preset shapes [`Shape::outline`] draws exactly; others are drawn as their bounding
/// rectangle.
pub const PRESETS: &[&str] = &[
    "rect",
    "line",
    "straightConnector1",
    "bentConnector2",
    "bentConnector3",
    "curvedConnector3",
    "roundRect",
    "ellipse",
    "triangle",
    "rtTriangle",
    "diamond",
    "parallelogram",
    "trapezoid",
    "pentagon",
    "hexagon",
    "octagon",
    "plus",
    "star5",
    "rightArrow",
    "leftArrow",
    "upArrow",
    "downArrow",
    "leftRightArrow",
    "chevron",
    "homePlate",
    "round2SameRect",
    "snip1Rect",
    "frame",
    "donut",
    "flowChartProcess",
    "flowChartAlternateProcess",
    "flowChartDecision",
    "flowChartTerminator",
    "flowChartConnector",
];

/// Most commands a path may produce (guards absurd files).
const MAX_SEGS: usize = 100_000;

impl Geometry {
    /// Whether [`Shape::outline`] draws this geometry exactly.
    pub fn supported(&self) -> bool {
        match self {
            Geometry::Preset { name, .. } => PRESETS.contains(&name.as_str()),
            Geometry::Custom(_) => true,
        }
    }

    /// Outline paths for a shape of `w` x `h` EMU.
    pub fn outline(&self, w: f64, h: f64) -> Vec<Outline> {
        let w = if w.is_finite() { w.max(0.0) } else { 0.0 };
        let h = if h.is_finite() { h.max(0.0) } else { 0.0 };
        match self {
            Geometry::Preset { name, adjust } => preset(name, adjust, w, h),
            Geometry::Custom(c) => custom(c, w, h),
        }
    }
}

/// Built-in guide values for a shape of `w` x `h`.
fn builtin(name: &str, w: f64, h: f64) -> Option<f64> {
    let ss = w.min(h);
    let ls = w.max(h);
    Some(match name {
        "w" | "r" => w,
        "h" | "b" => h,
        "l" | "t" => 0.0,
        "hc" => w / 2.0,
        "vc" => h / 2.0,
        "ss" => ss,
        "ls" => ls,
        "cd2" => 10_800_000.0,
        "cd4" => 5_400_000.0,
        "cd8" => 2_700_000.0,
        "3cd4" => 16_200_000.0,
        "3cd8" => 8_100_000.0,
        "5cd8" => 13_500_000.0,
        "7cd8" => 18_900_000.0,
        _ => {
            let (base, div) = if let Some(d) = name.strip_prefix("wd") {
                (w, d)
            } else if let Some(d) = name.strip_prefix("hd") {
                (h, d)
            } else {
                (ss, name.strip_prefix("ssd")?)
            };
            let n: f64 = div.parse().ok()?;
            if n <= 0.0 {
                return None;
            }
            base / n
        }
    })
}

/// Angle in 60000ths of a degree to radians.
fn ang(v: f64) -> f64 {
    v / 60_000.0 * PI / 180.0
}

/// Guide evaluation context.
struct Guides<'c> {
    w: f64,
    h: f64,
    /// Guides evaluated so far, by name (a later guide of the same name replaces it).
    vals: HashMap<&'c str, f64>,
}

impl Guides<'_> {
    fn get(&self, name: &str) -> f64 {
        if let Ok(v) = name.parse::<f64>() {
            return v;
        }
        if let Some(v) = self.vals.get(name) {
            return *v;
        }
        builtin(name, self.w, self.h).unwrap_or(0.0)
    }

    fn val(&self, v: &GeomVal) -> f64 {
        match v {
            GeomVal::Lit(n) => *n as f64,
            GeomVal::Guide(g) => self.get(g),
        }
    }

    /// Evaluate one `fmla`.
    fn eval(&self, fmla: &str) -> f64 {
        let mut it = fmla.split_whitespace();
        let op = it.next().unwrap_or("");
        let args: Vec<f64> = it.map(|a| self.get(a)).collect();
        let a = |i: usize| args.get(i).copied().unwrap_or(0.0);
        let r = match op {
            "*/" => {
                if a(2) == 0.0 {
                    0.0
                } else {
                    a(0) * a(1) / a(2)
                }
            }
            "+-" => a(0) + a(1) - a(2),
            "+/" => {
                if a(2) == 0.0 {
                    0.0
                } else {
                    (a(0) + a(1)) / a(2)
                }
            }
            "?:" => {
                if a(0) > 0.0 {
                    a(1)
                } else {
                    a(2)
                }
            }
            "abs" => a(0).abs(),
            "at2" => a(1).atan2(a(0)).to_degrees() * 60_000.0,
            "cat2" => a(0) * a(2).atan2(a(1)).cos(),
            "sat2" => a(0) * a(2).atan2(a(1)).sin(),
            "cos" => a(0) * ang(a(1)).cos(),
            "sin" => a(0) * ang(a(1)).sin(),
            "tan" => a(0) * ang(a(1)).tan(),
            "max" => a(0).max(a(1)),
            "min" => a(0).min(a(1)),
            "mod" => (a(0) * a(0) + a(1) * a(1) + a(2) * a(2)).sqrt(),
            "pin" => {
                if a(1) < a(0) {
                    a(0)
                } else if a(1) > a(2) {
                    a(2)
                } else {
                    a(1)
                }
            }
            "sqrt" => a(0).max(0.0).sqrt(),
            "val" => a(0),
            _ => 0.0,
        };
        if r.is_finite() { r } else { 0.0 }
    }
}

/// Segments of an elliptical arc as cubic Béziers. The arc starts at the current point
/// `(x, y)`, which lies on the ellipse with radii `wr`, `hr` at visual angle `st`
/// (radians, clockwise in y-down coordinates), and sweeps `sw`. Returns the end point.
fn arc_to(out: &mut Vec<Seg>, x: f64, y: f64, wr: f64, hr: f64, st: f64, sw: f64) -> (f64, f64) {
    if !(wr.is_finite() && hr.is_finite() && st.is_finite() && sw.is_finite())
        || wr <= 0.0
        || hr <= 0.0
    {
        return (x, y);
    }
    // Visual angle -> parametric angle of the ellipse.
    let param = |a: f64| (wr * a.sin()).atan2(hr * a.cos());
    let two_pi = 2.0 * PI;
    let sw = sw.clamp(-16.0 * two_pi, 16.0 * two_pi);
    let t0 = param(st);
    // Whole turns, then the rest of the sweep in parametric angle, same direction.
    let full = (sw.abs() / two_pi).floor();
    let rem = sw - sw.signum() * full * two_pi;
    let raw = param(st + rem) - t0;
    let mut d = if rem > 1e-12 {
        let d = raw.rem_euclid(two_pi);
        if d > two_pi - 1e-9 { 0.0 } else { d }
    } else if rem < -1e-12 {
        let d = (-raw).rem_euclid(two_pi);
        if d > two_pi - 1e-9 { 0.0 } else { -d }
    } else {
        0.0
    };
    d += sw.signum() * full * two_pi;
    if d.abs() < 1e-12 {
        return (x, y);
    }
    let cx = x - wr * t0.cos();
    let cy = y - hr * t0.sin();
    let n = ((d.abs() / (PI / 2.0)).ceil() as usize).clamp(1, 16);
    let step = d / n as f64;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let mut t = t0;
    for _ in 0..n {
        let t2 = t + step;
        let (c0, s0, c1, s1) = (t.cos(), t.sin(), t2.cos(), t2.sin());
        out.push(Seg::Cubic(
            cx + wr * (c0 - k * s0),
            cy + hr * (s0 + k * c0),
            cx + wr * (c1 + k * s1),
            cy + hr * (s1 - k * c1),
            cx + wr * c1,
            cy + hr * s1,
        ));
        t = t2;
    }
    (cx + wr * t.cos(), cy + hr * t.sin())
}

fn custom(c: &CustomGeometry, w: f64, h: f64) -> Vec<Outline> {
    let mut g = Guides {
        w,
        h,
        vals: HashMap::new(),
    };
    for (name, fmla) in c.guides.iter().take(10_000) {
        let v = g.eval(fmla);
        g.vals.insert(name.as_str(), v);
    }
    let mut out = Vec::new();
    let mut total = 0usize;
    for p in &c.paths {
        let sx = if p.w > 0 { w / p.w as f64 } else { 1.0 };
        let sy = if p.h > 0 { h / p.h as f64 } else { 1.0 };
        let mut segs = Vec::with_capacity(p.cmds.len());
        let (mut cx, mut cy) = (0.0, 0.0);
        for cmd in &p.cmds {
            if total >= MAX_SEGS {
                break;
            }
            total += 1;
            let pt = |x: &GeomVal, y: &GeomVal| (g.val(x) * sx, g.val(y) * sy);
            match cmd {
                PathCmd::MoveTo(x, y) => {
                    (cx, cy) = pt(x, y);
                    segs.push(Seg::Move(cx, cy));
                }
                PathCmd::LineTo(x, y) => {
                    (cx, cy) = pt(x, y);
                    segs.push(Seg::Line(cx, cy));
                }
                PathCmd::QuadTo(v) => {
                    let (x1, y1) = pt(&v[0], &v[1]);
                    (cx, cy) = pt(&v[2], &v[3]);
                    segs.push(Seg::Quad(x1, y1, cx, cy));
                }
                PathCmd::CubicTo(v) => {
                    let (x1, y1) = pt(&v[0], &v[1]);
                    let (x2, y2) = pt(&v[2], &v[3]);
                    (cx, cy) = pt(&v[4], &v[5]);
                    segs.push(Seg::Cubic(x1, y1, x2, y2, cx, cy));
                }
                PathCmd::ArcTo(v) => {
                    let wr = g.val(&v[0]) * sx;
                    let hr = g.val(&v[1]) * sy;
                    let st = ang(g.val(&v[2]));
                    let sw = ang(g.val(&v[3]));
                    (cx, cy) = arc_to(&mut segs, cx, cy, wr, hr, st, sw);
                }
                PathCmd::Close => segs.push(Seg::Close),
            }
        }
        out.push(Outline {
            segs,
            fill: p.fill,
            stroke: p.stroke,
        });
    }
    out
}

/// Closed polygon through `pts`.
fn poly(pts: &[(f64, f64)]) -> Vec<Seg> {
    let mut segs = Vec::with_capacity(pts.len() + 1);
    for (i, &(x, y)) in pts.iter().enumerate() {
        segs.push(if i == 0 {
            Seg::Move(x, y)
        } else {
            Seg::Line(x, y)
        });
    }
    segs.push(Seg::Close);
    segs
}

/// Ellipse inscribed in the box as a closed path (clockwise from the right).
fn ellipse(x: f64, y: f64, w: f64, h: f64, reverse: bool) -> Vec<Seg> {
    let (rx, ry) = (w / 2.0, h / 2.0);
    let mut segs = vec![Seg::Move(x + w, y + ry)];
    let sw = if reverse { -2.0 * PI } else { 2.0 * PI };
    arc_to(&mut segs, x + w, y + ry, rx, ry, 0.0, sw);
    segs.push(Seg::Close);
    segs
}

/// Rounded rectangle path (corner radii clockwise from top-left).
fn round_rect(w: f64, h: f64, r: [f64; 4]) -> Vec<Seg> {
    let lim = (w.min(h) / 2.0).max(0.0);
    let [tl, tr, br, bl] = r.map(|v| v.clamp(0.0, lim));
    let mut s = vec![Seg::Move(tl, 0.0), Seg::Line(w - tr, 0.0)];
    // Each corner is a quarter turn clockwise; arcs with a zero radius add nothing.
    arc_to(&mut s, w - tr, 0.0, tr, tr, -PI / 2.0, PI / 2.0);
    s.push(Seg::Line(w, h - br));
    arc_to(&mut s, w, h - br, br, br, 0.0, PI / 2.0);
    s.push(Seg::Line(bl, h));
    arc_to(&mut s, bl, h, bl, bl, PI / 2.0, PI / 2.0);
    s.push(Seg::Line(0.0, tl));
    arc_to(&mut s, 0.0, tl, tl, tl, PI, PI / 2.0);
    s.push(Seg::Close);
    s
}

fn preset(name: &str, adjust: &[(String, i64)], w: f64, h: f64) -> Vec<Outline> {
    let adj = |n: &str, default: f64| -> f64 {
        adjust
            .iter()
            .find(|(k, _)| k == n)
            .map_or(default, |(_, v)| *v as f64)
    };
    let ss = w.min(h);
    let closed = |segs: Vec<Seg>| {
        vec![Outline {
            segs,
            fill: true,
            stroke: true,
        }]
    };
    let open = |segs: Vec<Seg>| {
        vec![Outline {
            segs,
            fill: false,
            stroke: true,
        }]
    };
    let rect = || poly(&[(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]);
    match name {
        "line" | "straightConnector1" => open(vec![Seg::Move(0.0, 0.0), Seg::Line(w, h)]),
        "bentConnector2" => open(vec![
            Seg::Move(0.0, 0.0),
            Seg::Line(w, 0.0),
            Seg::Line(w, h),
        ]),
        "bentConnector3" => {
            let x1 = w * adj("adj1", 50_000.0) / 100_000.0;
            open(vec![
                Seg::Move(0.0, 0.0),
                Seg::Line(x1, 0.0),
                Seg::Line(x1, h),
                Seg::Line(w, h),
            ])
        }
        "curvedConnector3" => {
            let x1 = w * adj("adj1", 50_000.0) / 100_000.0;
            open(vec![
                Seg::Move(0.0, 0.0),
                Seg::Cubic(x1 / 2.0, 0.0, x1, h / 4.0, x1, h / 2.0),
                Seg::Cubic(x1, h * 3.0 / 4.0, (x1 + w) / 2.0, h, w, h),
            ])
        }
        "roundRect" | "flowChartAlternateProcess" => {
            let a = if name == "roundRect" {
                adj("adj", 16_667.0)
            } else {
                16_667.0
            };
            let r = ss * a.clamp(0.0, 50_000.0) / 100_000.0;
            closed(round_rect(w, h, [r; 4]))
        }
        "round2SameRect" => {
            let r1 = ss * adj("adj1", 16_667.0).clamp(0.0, 50_000.0) / 100_000.0;
            let r2 = ss * adj("adj2", 0.0).clamp(0.0, 50_000.0) / 100_000.0;
            closed(round_rect(w, h, [r1, r1, r2, r2]))
        }
        "flowChartTerminator" => closed(round_rect(w, h, [ss / 2.0; 4])),
        "snip1Rect" => {
            let d = ss * adj("adj", 16_667.0).clamp(0.0, 50_000.0) / 100_000.0;
            closed(poly(&[(0.0, 0.0), (w - d, 0.0), (w, d), (w, h), (0.0, h)]))
        }
        "ellipse" | "flowChartConnector" => closed(ellipse(0.0, 0.0, w, h, false)),
        "triangle" => {
            let x = w * adj("adj", 50_000.0).clamp(0.0, 100_000.0) / 100_000.0;
            closed(poly(&[(x, 0.0), (w, h), (0.0, h)]))
        }
        "rtTriangle" => closed(poly(&[(0.0, 0.0), (w, h), (0.0, h)])),
        "diamond" | "flowChartDecision" => closed(poly(&[
            (w / 2.0, 0.0),
            (w, h / 2.0),
            (w / 2.0, h),
            (0.0, h / 2.0),
        ])),
        "parallelogram" => {
            let a = adj("adj", 25_000.0).clamp(0.0, 100_000.0 * w / ss.max(1e-9));
            let x = (ss * a / 100_000.0).min(w);
            closed(poly(&[(x, 0.0), (w, 0.0), (w - x, h), (0.0, h)]))
        }
        "trapezoid" => {
            let a = adj("adj", 25_000.0).clamp(0.0, 50_000.0 * w / ss.max(1e-9));
            let x = (ss * a / 100_000.0).min(w / 2.0);
            closed(poly(&[(x, 0.0), (w - x, 0.0), (w, h), (0.0, h)]))
        }
        "pentagon" => closed(poly(&[
            (w / 2.0, 0.0),
            (w, h * 0.382),
            (w * 0.809, h),
            (w * 0.191, h),
            (0.0, h * 0.382),
        ])),
        "hexagon" => {
            let x = (ss * adj("adj", 25_000.0).clamp(0.0, 100_000.0) / 100_000.0).min(w / 2.0);
            closed(poly(&[
                (x, 0.0),
                (w - x, 0.0),
                (w, h / 2.0),
                (w - x, h),
                (x, h),
                (0.0, h / 2.0),
            ]))
        }
        "octagon" => {
            let d = (ss * adj("adj", 29_289.0).clamp(0.0, 50_000.0) / 100_000.0).min(w / 2.0);
            closed(poly(&[
                (d, 0.0),
                (w - d, 0.0),
                (w, d),
                (w, h - d),
                (w - d, h),
                (d, h),
                (0.0, h - d),
                (0.0, d),
            ]))
        }
        "plus" => {
            let d = ss * adj("adj", 25_000.0).clamp(0.0, 50_000.0) / 100_000.0;
            closed(poly(&[
                (d, 0.0),
                (w - d, 0.0),
                (w - d, d),
                (w, d),
                (w, h - d),
                (w - d, h - d),
                (w - d, h),
                (d, h),
                (d, h - d),
                (0.0, h - d),
                (0.0, d),
                (d, d),
            ]))
        }
        "frame" => {
            let d = (ss * adj("adj1", 12_500.0).clamp(0.0, 50_000.0) / 100_000.0).min(ss / 2.0);
            let mut segs = poly(&[(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]);
            segs.extend(poly(&[(d, d), (d, h - d), (w - d, h - d), (w - d, d)]));
            closed(segs)
        }
        "donut" => {
            let d = (ss * adj("adj", 25_000.0).clamp(0.0, 50_000.0) / 100_000.0).min(ss / 2.0);
            let mut segs = ellipse(0.0, 0.0, w, h, false);
            segs.extend(ellipse(d, d, w - 2.0 * d, h - 2.0 * d, true));
            closed(segs)
        }
        "star5" => {
            let (cx, cy) = (w / 2.0, h / 2.0);
            let inner = adj("adj", 19_098.0).clamp(0.0, 50_000.0) / 50_000.0;
            let pts: Vec<(f64, f64)> = (0..10)
                .map(|i| {
                    let a = -PI / 2.0 + i as f64 * PI / 5.0;
                    let k = if i % 2 == 0 { 1.0 } else { inner };
                    (cx + cx * k * a.cos(), cy + cy * k * a.sin())
                })
                .collect();
            closed(poly(&pts))
        }
        "rightArrow" | "leftArrow" | "upArrow" | "downArrow" => {
            let vertical = matches!(name, "upArrow" | "downArrow");
            // Work in a frame where the arrow points right along the long axis.
            let (lw, lh) = if vertical { (h, w) } else { (w, h) };
            let a1 = adj("adj1", 50_000.0).clamp(0.0, 100_000.0);
            let a2 = adj("adj2", 50_000.0).clamp(0.0, 100_000.0 * lw / ss.max(1e-9));
            let half = lh * a1 / 200_000.0;
            let head = (ss * a2 / 100_000.0).min(lw);
            let x1 = lw - head;
            let pts = [
                (0.0, lh / 2.0 - half),
                (x1, lh / 2.0 - half),
                (x1, 0.0),
                (lw, lh / 2.0),
                (x1, lh),
                (x1, lh / 2.0 + half),
                (0.0, lh / 2.0 + half),
            ];
            let map = |(x, y): (f64, f64)| match name {
                "leftArrow" => (lw - x, y),
                "downArrow" => (y, x),
                "upArrow" => (y, lw - x),
                _ => (x, y),
            };
            let pts: Vec<(f64, f64)> = pts.into_iter().map(map).collect();
            closed(poly(&pts))
        }
        "leftRightArrow" => {
            let a1 = adj("adj1", 50_000.0).clamp(0.0, 100_000.0);
            let a2 = adj("adj2", 50_000.0).clamp(0.0, 50_000.0 * w / ss.max(1e-9));
            let half = h * a1 / 200_000.0;
            let head = (ss * a2 / 100_000.0).min(w / 2.0);
            closed(poly(&[
                (0.0, h / 2.0),
                (head, 0.0),
                (head, h / 2.0 - half),
                (w - head, h / 2.0 - half),
                (w - head, 0.0),
                (w, h / 2.0),
                (w - head, h),
                (w - head, h / 2.0 + half),
                (head, h / 2.0 + half),
                (head, h),
            ]))
        }
        "chevron" | "homePlate" => {
            let a = adj("adj", 50_000.0).clamp(0.0, 100_000.0 * w / ss.max(1e-9));
            let d = (ss * a / 100_000.0).min(w);
            if name == "chevron" {
                closed(poly(&[
                    (0.0, 0.0),
                    (w - d, 0.0),
                    (w, h / 2.0),
                    (w - d, h),
                    (0.0, h),
                    (d.min(w), h / 2.0),
                ]))
            } else {
                closed(poly(&[
                    (0.0, 0.0),
                    (w - d, 0.0),
                    (w, h / 2.0),
                    (w - d, h),
                    (0.0, h),
                ]))
            }
        }
        // rect, flowChartProcess and everything we do not know: the bounding box.
        _ => closed(rect()),
    }
}

impl Shape {
    /// Outline paths of this shape's geometry at its own size (`xfrm.cx` x `xfrm.cy`).
    pub fn outline(&self) -> Vec<Outline> {
        self.geometry
            .outline(self.xfrm.cx as f64, self.xfrm.cy as f64)
    }

    /// Every part of the tree can be drawn.
    pub fn drawable(&self) -> bool {
        let own = self.geometry.supported() && !self.has_text;
        match &self.kind {
            ShapeKind::Group { children, .. } => own && children.iter().all(Shape::drawable),
            ShapeKind::Picture { image, .. } => own && image.is_some(),
            ShapeKind::Vector => own,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(o: &[Outline]) -> (f64, f64, f64, f64) {
        let mut b = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        let mut add = |x: f64, y: f64| {
            b.0 = b.0.min(x);
            b.1 = b.1.min(y);
            b.2 = b.2.max(x);
            b.3 = b.3.max(y);
        };
        for p in o {
            for s in &p.segs {
                match *s {
                    Seg::Move(x, y) | Seg::Line(x, y) => add(x, y),
                    Seg::Quad(_, _, x, y) | Seg::Cubic(_, _, _, _, x, y) => add(x, y),
                    Seg::Close => {}
                }
            }
        }
        b
    }

    #[test]
    fn slot_never_decides_equality() {
        let a = DrawingSlot::default();
        let b = DrawingSlot::new(Drawing {
            placement: Placement::Inline,
            cx: 1,
            cy: 1,
            effect: [0; 4],
            hidden: false,
            root: Shape::new(ShapeKind::Vector, Xfrm::default()),
            complete: true,
        });
        assert_eq!(a, b);
        assert!(b.get().is_some() && a.get().is_none());
    }

    #[test]
    fn presets_fill_their_box() {
        for name in PRESETS {
            let g = Geometry::Preset {
                name: (*name).to_owned(),
                adjust: Vec::new(),
            };
            let o = g.outline(1000.0, 500.0);
            assert!(!o.is_empty(), "{name}");
            let (x0, y0, x1, y1) = bounds(&o);
            assert!(x0 >= -1.0 && y0 >= -1.0, "{name}: {x0},{y0}");
            assert!(x1 <= 1001.0 && y1 <= 501.0, "{name}: {x1},{y1}");
            assert!(x1 - x0 > 400.0 || y1 - y0 > 400.0, "{name} too small");
        }
        // Degenerate and absurd sizes do not panic.
        for name in PRESETS {
            let g = Geometry::Preset {
                name: (*name).to_owned(),
                adjust: vec![("adj".into(), i64::MAX), ("adj1".into(), i64::MIN)],
            };
            let _ = g.outline(0.0, 0.0);
            let _ = g.outline(f64::NAN, 1e300);
        }
    }

    #[test]
    fn custom_geometry_scales_path_units_and_evaluates_guides() {
        let c = CustomGeometry {
            guides: vec![
                ("half".into(), "*/ w 1 2".into()),
                ("q".into(), "+- half 0 10".into()),
            ],
            paths: vec![GeomPath {
                w: 100,
                h: 0,
                fill: false,
                stroke: true,
                cmds: vec![
                    PathCmd::MoveTo(GeomVal::Lit(0), GeomVal::Lit(0)),
                    PathCmd::LineTo(GeomVal::Lit(100), GeomVal::Guide("q".into())),
                ],
            }],
        };
        let o = Geometry::Custom(c).outline(400.0, 20.0);
        // x scaled by 400/100, y in shape units (path h = 0): q = 400/2 - 10.
        assert_eq!(o[0].segs[1], Seg::Line(400.0, 190.0));
        assert!(!o[0].fill && o[0].stroke);
    }

    #[test]
    fn many_guides_and_commands_stay_fast() {
        // The most guides and commands a drawing may have, every lookup missing (the
        // slowest case for a name search): the outline is recomputed on every layout, so
        // guide lookups must not scan the guide list.
        let guides: Vec<(String, String)> = (0..10_000)
            .map(|i| (format!("g{i}"), "+- missing other 1".to_owned()))
            .collect();
        let cmds: Vec<PathCmd> = (0..MAX_SEGS)
            .map(|_| {
                PathCmd::LineTo(
                    GeomVal::Guide("nowhere".into()),
                    GeomVal::Guide("g9999".into()),
                )
            })
            .collect();
        let c = CustomGeometry {
            guides,
            paths: vec![GeomPath {
                w: 0,
                h: 0,
                fill: false,
                stroke: true,
                cmds,
            }],
        };
        let t = std::time::Instant::now();
        let o = Geometry::Custom(c).outline(100.0, 100.0);
        let took = t.elapsed();
        assert_eq!(o[0].segs.len(), MAX_SEGS);
        assert_eq!(o[0].segs[0], Seg::Line(0.0, -1.0));
        assert!(took.as_secs_f64() < 2.0, "custom geometry took {took:?}");
    }

    #[test]
    fn slot_images_are_listed_and_renumbered() {
        let pic = |id: u32| {
            Shape::new(
                ShapeKind::Picture {
                    image: Some(ImageId(id)),
                    crop: [0; 4],
                },
                Xfrm::default(),
            )
        };
        let inner = Shape::new(
            ShapeKind::Group {
                ch_off: (0, 0),
                ch_ext: (1, 1),
                children: vec![pic(4), Shape::new(ShapeKind::Vector, Xfrm::default())],
            },
            Xfrm::default(),
        );
        let root = Shape::new(
            ShapeKind::Group {
                ch_off: (0, 0),
                ch_ext: (1, 1),
                children: vec![pic(2), inner],
            },
            Xfrm::default(),
        );
        let mut slot = DrawingSlot::new(Drawing {
            placement: Placement::Inline,
            cx: 1,
            cy: 1,
            effect: [0; 4],
            hidden: false,
            root,
            complete: true,
        });
        let shared = slot.clone();
        assert_eq!(slot.images(), vec![ImageId(2), ImageId(4)]);
        slot.map_images(|id| ImageId(id.0 + 10));
        assert_eq!(slot.images(), vec![ImageId(12), ImageId(14)]);
        // Copy on write: the slot it was cloned from keeps its ids.
        assert_eq!(shared.images(), vec![ImageId(2), ImageId(4)]);
        let mut empty = DrawingSlot::default();
        empty.map_images(|_| ImageId(0));
        assert!(empty.images().is_empty());
    }

    #[test]
    fn later_guides_override_earlier_ones_of_the_same_name() {
        let c = CustomGeometry {
            guides: vec![
                ("a".into(), "val 5".into()),
                ("b".into(), "+- a 1 0".into()),
                ("a".into(), "val 7".into()),
                ("c".into(), "+- a 0 0".into()),
            ],
            paths: vec![GeomPath {
                w: 0,
                h: 0,
                fill: false,
                stroke: true,
                cmds: vec![PathCmd::LineTo(
                    GeomVal::Guide("b".into()),
                    GeomVal::Guide("c".into()),
                )],
            }],
        };
        let o = Geometry::Custom(c).outline(10.0, 10.0);
        assert_eq!(o[0].segs[0], Seg::Line(6.0, 7.0));
    }

    #[test]
    fn arcs_become_cubics_ending_on_the_ellipse() {
        let c = CustomGeometry {
            guides: Vec::new(),
            paths: vec![GeomPath {
                w: 0,
                h: 0,
                fill: true,
                stroke: true,
                cmds: vec![
                    PathCmd::MoveTo(GeomVal::Lit(100), GeomVal::Lit(50)),
                    // Quarter turn clockwise from angle 0 on a 100 x 50 ellipse.
                    PathCmd::ArcTo([
                        GeomVal::Lit(100),
                        GeomVal::Lit(50),
                        GeomVal::Lit(0),
                        GeomVal::Lit(5_400_000),
                    ]),
                    PathCmd::Close,
                ],
            }],
        };
        let o = Geometry::Custom(c).outline(200.0, 100.0);
        let Seg::Cubic(_, _, _, _, x, y) = o[0].segs[1] else {
            panic!("{:?}", o[0].segs);
        };
        assert!(
            (x - 0.0).abs() < 1e-6 && (y - 100.0).abs() < 1e-6,
            "{x},{y}"
        );
    }

    #[test]
    fn colour_transforms() {
        let scheme = [
            0x000000, 0xFFFFFF, 0x0E2841, 0xE8E8E8, 0x156082, 0xE97132, 0x196B24, 0x0F9ED5,
            0xA02B93, 0x4EA72E, 0x467886, 0x96607D,
        ];
        let c = Color {
            base: ColorBase::Scheme(4),
            mods: vec![ColorMod::LumMod(50_000)],
        };
        let r = c.resolve(&scheme, None);
        assert!(r.rgb != 0x156082 && r.alpha == 255);
        let c = Color {
            base: ColorBase::Rgb(0x000000),
            mods: vec![ColorMod::Alpha(40_000)],
        };
        assert_eq!(c.resolve(&scheme, None).alpha, 102);
        let white = Color {
            base: ColorBase::Rgb(0x000000),
            mods: vec![ColorMod::LumMod(0), ColorMod::LumOff(100_000)],
        };
        assert_eq!(white.resolve(&scheme, None).rgb, 0xFFFFFF);
        let ph = Color {
            base: ColorBase::Placeholder,
            mods: vec![ColorMod::Shade(50_000)],
        };
        let p = ph.resolve(
            &scheme,
            Some(Rgba {
                rgb: 0xFF0000,
                alpha: 255,
            }),
        );
        assert_eq!(p.rgb, 0x800000);
        let g = Fill::Gradient(vec![
            (0, Color::rgb(0x000000)),
            (100_000, Color::rgb(0xFFFFFF)),
        ]);
        assert_eq!(g.resolve(&scheme, None).unwrap().rgb, 0x808080);
    }

    #[test]
    fn dash_patterns() {
        assert!(Dash::Solid.pattern().is_empty());
        assert_eq!(Dash::Preset("sysDot".into()).pattern(), vec![1.0, 1.0]);
        assert_eq!(
            Dash::Custom(vec![(300_000, 100_000)]).pattern(),
            vec![3.0, 1.0]
        );
    }
}
