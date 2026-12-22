//! Display list: one page's layout items turned into device-pixel primitives.
//!
//! Both back ends draw this list — the egui path builds meshes from it, the CPU path
//! (QA PNGs, thumbnails) rasterises it — so a QA render shows exactly the geometry the
//! screen draws: the same glyph masks at the same snapped positions, the same line
//! patterns, the same marks.
//!
//! Coordinates are device pixels with the page's top-left corner at (0, 0). Snapping:
//! glyph baselines to whole pixels, glyph pens to 1/4 px (the mask is rasterised at that
//! subpixel offset), rectangles and axis-aligned strokes to whole pixels (strokes at least
//! one pixel thick), as Word does on screen.
//!
//! Paint order follows `Page::items`, split into two layers: fills and pictures
//! (`Scene::under`) and everything else (`Scene::ink`). Fills in Word's model are always
//! backgrounds (shading, highlight, comment ranges), so drawing them first keeps text and
//! borders on top and leaves room for find/selection highlights between the two layers.

use aw_layout::{GlyphRun, Item, LineStyle, MarkKind, Page, Rect as LRect, ShapePath};
use aw_model::{ImageId, Rgb, StoryId};
use aw_text::{FaceId, FontSystem, SYNTHETIC_BOLD_STROKE_EM, SYNTHETIC_ITALIC_SKEW, ShapeFeatures};
use eframe::egui::{Color32, Rect, pos2};

use super::DimMode;
use super::atlas::{GlyphKey, Tone};
use super::shapes::{self, ShapePrim};

/// Glyphs above this many pixels per em are rasterised at this size and scaled.
pub(crate) const MAX_GLYPH_PPEM: f32 = 512.0;
/// Coordinates beyond this (device px) are treated as garbage and skipped.
const COORD_LIMIT: f32 = 1.0e6;
/// Logical pixels per point at 100 % zoom (Word: 96 px per inch).
pub(crate) const PX_PER_PT_100: f32 = 96.0 / 72.0;
/// Most dashes/dots one stroke is split into before it is drawn solid.
const MAX_DASHES: f32 = 100_000.0;

/// The white page.
pub(crate) const PAGE_COLOR: Color32 = Color32::WHITE;
/// The page in dark page mode.
pub(crate) const DARK_PAGE_COLOR: Color32 = Color32::from_rgb(0x26, 0x26, 0x26);
/// Picture placeholder fill and border (same as PDF export).
pub(crate) const PLACEHOLDER_FILL: Color32 = Color32::from_rgb(0xE7, 0xE6, 0xE6);
pub(crate) const PLACEHOLDER_BORDER: Color32 = Color32::from_rgb(0xA6, 0xA6, 0xA6);

/// One glyph to draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GlyphPrim {
    pub key: GlyphKey,
    /// Pen x in device px (whole pixels unless `scale != 1`).
    pub x: f32,
    /// Baseline y in device px (whole pixels unless `scale != 1`).
    pub baseline: f32,
    /// Quad scale: 1 draws the mask 1:1; larger for glyphs above [`MAX_GLYPH_PPEM`].
    pub scale: f32,
    pub color: Color32,
    /// Extra shear the renderer applies (`x += skew * height above the baseline`); 0 unless
    /// a run asks for synthetic italic its face does not apply.
    pub skew: f32,
}

/// A device-pixel primitive.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Prim {
    /// Axis-aligned solid rectangle (already snapped).
    Rect {
        rect: Rect,
        color: Color32,
    },
    Glyph(GlyphPrim),
    /// Anti-aliased polyline (wavy lines, diagonal strokes, icon outlines).
    Path {
        points: Vec<[f32; 2]>,
        width: f32,
        color: Color32,
    },
    /// A picture; `fade` is drawn over it (dimmed header/footer pictures). Only the part
    /// inside `clip` shows when it is set (cropped pictures of drawings).
    Image {
        rect: Rect,
        image: ImageId,
        fade: Option<Color32>,
        clip: Option<Rect>,
    },
    /// A vector shape of a drawing.
    Shape(Box<ShapePrim>),
}

/// The two paint layers of a page.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Scene {
    pub under: Vec<Prim>,
    pub ink: Vec<Prim>,
}

/// What the scene depends on besides the page.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SceneParams {
    /// Device pixels per point (`px_per_pt * pixels_per_point`).
    pub scale: f32,
    pub show_marks: bool,
    pub marks: super::MarkSet,
    pub dim: DimMode,
    pub dark_page: bool,
    pub mark_color: Color32,
}

// ---------------------------------------------------------------------------
// Colours
// ---------------------------------------------------------------------------

pub(crate) fn rgb(c: Rgb) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// Dark page mode: invert HSL lightness (keeping hue and saturation) so that white maps to
/// the dark page colour and black to white. Saved colours never change; only drawing does.
pub(crate) fn invert_lightness(c: Color32) -> Color32 {
    invert_lightness_capped(c, 1.0)
}

/// [`invert_lightness`] with the result's lightness capped at `max_l`. Fills (shading,
/// highlight) use a low cap so light text on them stays readable (yellow highlight becomes
/// a dark yellow instead of staying bright behind white text).
pub(crate) fn invert_lightness_capped(c: Color32, max_l: f32) -> Color32 {
    let bg_l = f32::from(DARK_PAGE_COLOR.r()) / 255.0;
    let [r, g, b] = [c.r(), c.g(), c.b()].map(|v| f32::from(v) / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let target = (bg_l + (1.0 - l) * (1.0 - bg_l)).min(max_l);
    let d = max - min;
    if d < 1e-6 {
        let v = (target * 255.0).round() as u8;
        return Color32::from_rgba_premultiplied(v, v, v, c.a());
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    let s = s.clamp(0.0, 1.0);
    let cc = (1.0 - (2.0 * target - 1.0).abs()) * s;
    let x = cc * (1.0 - (h.rem_euclid(2.0) - 1.0).abs());
    let m = target - cc / 2.0;
    let (r1, g1, b1) = match h as u32 {
        0 => (cc, x, 0.0),
        1 => (x, cc, 0.0),
        2 => (0.0, cc, x),
        3 => (0.0, x, cc),
        4 => (x, 0.0, cc),
        _ => (cc, 0.0, x),
    };
    let to = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(to(r1), to(g1), to(b1))
}

/// Blend an opaque colour toward `toward` by `t` (Word dims inactive stories to about half).
fn fade(c: Color32, toward: Color32, t: f32) -> Color32 {
    let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
    Color32::from_rgb(
        mix(c.r(), toward.r()),
        mix(c.g(), toward.g()),
        mix(c.b(), toward.b()),
    )
}

/// Lightness cap of fills in dark page mode.
pub(crate) const DARK_FILL_MAX_LIGHTNESS: f32 = 0.25;

/// How much inactive stories are faded toward the page.
const DIM_AMOUNT: f32 = 0.55;

// ---------------------------------------------------------------------------
// Mark glyphs
// ---------------------------------------------------------------------------

pub(crate) const PILCROW: char = '\u{00B6}';
pub(crate) const SPACE_DOT: char = '\u{00B7}';
pub(crate) const TAB_ARROW: char = '\u{2192}';
pub(crate) const LINE_BREAK: char = '\u{21B5}';
pub(crate) const CELL_END: char = '\u{00A4}';

/// Labels of break marks.
pub(crate) const PAGE_BREAK_LABEL: &str = "Page Break";
pub(crate) const SECTION_BREAK_LABEL: &str = "Section Break";
const LABELS: [&str; 8] = [
    PAGE_BREAK_LABEL,
    "Column Break",
    SECTION_BREAK_LABEL,
    "Section Break (Next Page)",
    "Section Break (Continuous)",
    "Section Break (Even Page)",
    "Section Break (Odd Page)",
    "Section Break (Next Column)",
];

/// Section-break label for the start type of the section that follows the break.
pub(crate) fn section_break_label(start: aw_model::SectionStart) -> &'static str {
    use aw_model::SectionStart as S;
    match start {
        S::NextPage => LABELS[3],
        S::Continuous => LABELS[4],
        S::EvenPage => LABELS[5],
        S::OddPage => LABELS[6],
        S::NextColumn => LABELS[7],
    }
}

#[derive(Clone, Copy, Debug)]
struct MarkGlyph {
    face: FaceId,
    gid: u16,
    /// Advance in em.
    advance: f32,
}

#[derive(Clone, Debug)]
struct Label {
    /// `(gid, x, y)` in em from the label's start on the baseline (y down).
    glyphs: Vec<(u16, f32, f32)>,
    width: f32,
}

/// Faces and shaped glyphs for formatting marks and break labels (Word draws them in the
/// document font; we use Calibri's substitute, with per-character fallback for the arrows).
#[derive(Clone, Debug)]
pub(crate) struct MarkFont {
    base: FaceId,
    cap_height: f32,
    chars: Vec<(char, MarkGlyph)>,
    labels: Vec<(&'static str, Label)>,
}

impl MarkFont {
    pub(crate) fn new(fonts: &FontSystem) -> Self {
        let base = fonts.resolve("Calibri", false, false);
        let feats = ShapeFeatures::default();
        let cap = fonts.line_metrics(base, 1.0, "Calibri").cap_height;
        let cap_height = if cap.is_finite() && cap > 0.05 && cap < 2.0 {
            cap
        } else {
            0.65
        };
        let chars = [PILCROW, SPACE_DOT, TAB_ARROW, LINE_BREAK, CELL_END]
            .into_iter()
            .map(|ch| {
                let face = if fonts.has_glyph(base, ch) {
                    base
                } else {
                    fonts.fallback(ch, base).unwrap_or(base)
                };
                let gid = fonts.glyph_id(face, ch);
                let advance = fonts
                    .shape(face, 1.0, ch.encode_utf8(&mut [0; 4]), &feats)
                    .first()
                    .map_or(0.5, |g| g.x_advance);
                (
                    ch,
                    MarkGlyph {
                        face,
                        gid,
                        advance: if advance.is_finite() { advance } else { 0.5 },
                    },
                )
            })
            .collect();
        let labels = LABELS
            .iter()
            .map(|&text| {
                let mut pen = 0.0f32;
                let glyphs = fonts
                    .shape(base, 1.0, text, &feats)
                    .iter()
                    .map(|g| {
                        let at = (g.gid, pen + g.x_offset, -g.y_offset);
                        pen += g.x_advance;
                        at
                    })
                    .collect();
                (text, Label { glyphs, width: pen })
            })
            .collect();
        Self {
            base,
            cap_height,
            chars,
            labels,
        }
    }

    fn glyph(&self, ch: char) -> Option<MarkGlyph> {
        self.chars.iter().find(|(c, _)| *c == ch).map(|(_, g)| *g)
    }

    fn label(&self, text: &str) -> Option<&Label> {
        self.labels.iter().find(|(t, _)| *t == text).map(|(_, l)| l)
    }
}

// ---------------------------------------------------------------------------
// Builder
// ---------------------------------------------------------------------------

/// Whether the rasteriser already applies synthetic bold / italic for a face
/// (`FaceInfo::synthetic_bold` / `synthetic_italic`).
pub(crate) type SynthLookup<'a> = &'a mut dyn FnMut(FaceId) -> (bool, bool);
/// Label for the section break that ends section `index`.
pub(crate) type SectionLabels<'a> = &'a dyn Fn(usize) -> &'static str;

/// Build the display list of `page`.
pub(crate) fn build(
    page: &Page,
    marks: &MarkFont,
    params: &SceneParams,
    synth: SynthLookup<'_>,
    section_label: SectionLabels<'_>,
) -> Scene {
    let mut b = Builder::new(page, marks, params);
    let mut section_breaks = 0usize;
    for item in &page.items {
        if b.hidden(item) {
            continue;
        }
        match item {
            Item::Glyphs(run) => b.run(run, synth),
            Item::Fill { rect, color } => {
                if let Some(r) = b.rect_px(rect) {
                    let dim = b.dims(b.hf_at(rect.y + rect.h / 2.0));
                    let color = b.fill_color(rgb(*color), dim);
                    b.out.under.push(Prim::Rect { rect: r, color });
                }
            }
            Item::Line {
                x0,
                y0,
                x1,
                y1,
                width,
                color,
                style,
            } => {
                let dim = b.dims(b.hf_at((y0 + y1) / 2.0));
                let color = b.color(rgb(*color), dim);
                b.line([*x0, *y0], [*x1, *y1], *width, color, *style);
            }
            Item::Image { rect, image } => {
                if let Some(r) = b.rect_px(rect) {
                    let fade = b
                        .dims(b.hf_at(rect.y + rect.h / 2.0))
                        .then(|| b.bg.gamma_multiply(DIM_AMOUNT));
                    b.out.under.push(Prim::Image {
                        rect: r,
                        image: *image,
                        fade,
                        clip: None,
                    });
                }
            }
            Item::Picture {
                rect,
                clip,
                image,
                story,
                behind,
            } => {
                if let (Some(r), Some(c)) = (b.rect_px(rect), b.rect_px(clip)) {
                    let fade = b
                        .dims(matches!(story, StoryId::HeaderFooter(_)))
                        .then(|| b.bg.gamma_multiply(DIM_AMOUNT));
                    let prim = Prim::Image {
                        rect: r,
                        image: *image,
                        fade,
                        clip: (c != r).then_some(c),
                    };
                    if *behind {
                        b.out.under.push(prim);
                    } else {
                        b.out.ink.push(prim);
                    }
                }
            }
            Item::Path(p) => b.shape(p),
            Item::Mark {
                kind,
                rect,
                baseline,
                size,
                story,
            } => {
                let label = if *kind == MarkKind::SectionBreak && *story == StoryId::Body {
                    let l = section_label(page.section.saturating_add(section_breaks));
                    section_breaks += 1;
                    l
                } else {
                    SECTION_BREAK_LABEL
                };
                b.mark(*kind, rect, *baseline, *size, story, label);
            }
        }
    }
    b.out
}

struct Builder<'a> {
    page: &'a Page,
    marks: &'a MarkFont,
    p: SceneParams,
    /// Device px per point.
    s: f32,
    /// Device px per logical px at 100 % zoom (dots, gaps, icon strokes scale with this).
    unit: f32,
    tone: Tone,
    bg: Color32,
    out: Scene,
}

fn finite(v: f32) -> bool {
    v.is_finite() && v.abs() < COORD_LIMIT
}

impl<'a> Builder<'a> {
    fn new(page: &'a Page, marks: &'a MarkFont, p: &SceneParams) -> Self {
        let s = if p.scale.is_finite() && p.scale > 0.0 {
            p.scale
        } else {
            1.0
        };
        Self {
            page,
            marks,
            p: *p,
            s,
            unit: (s / PX_PER_PT_100).max(0.05),
            tone: if p.dark_page {
                Tone::OnDark
            } else {
                Tone::OnLight
            },
            bg: if p.dark_page {
                DARK_PAGE_COLOR
            } else {
                PAGE_COLOR
            },
            out: Scene::default(),
        }
    }

    /// Is a non-text item at page y `y` (points) part of a header/footer?
    fn hf_at(&self, y: f32) -> bool {
        y < self.page.header.bottom() || y >= self.page.footer.y
    }

    fn dims(&self, header_footer: bool) -> bool {
        match self.p.dim {
            DimMode::HeaderFooter => header_footer,
            DimMode::Body => !header_footer,
            DimMode::None | DimMode::HideBody => false,
        }
    }

    /// The item belongs to the body while the body is hidden (Show Document Text off).
    fn hidden(&self, item: &Item) -> bool {
        if self.p.dim != DimMode::HideBody {
            return false;
        }
        let header_footer = match item {
            Item::Glyphs(run) => matches!(run.story, StoryId::HeaderFooter(_)),
            Item::Mark { story, .. } => matches!(story, StoryId::HeaderFooter(_)),
            Item::Fill { rect, .. } | Item::Image { rect, .. } => self.hf_at(rect.y + rect.h / 2.0),
            Item::Line { y0, y1, .. } => self.hf_at((y0 + y1) / 2.0),
            Item::Picture { story, .. } => matches!(story, StoryId::HeaderFooter(_)),
            Item::Path(p) => matches!(p.story, StoryId::HeaderFooter(_)),
        };
        !header_footer
    }

    fn color(&self, c: Color32, dim: bool) -> Color32 {
        self.color_capped(c, dim, 1.0)
    }

    /// Fills: in dark page mode their lightness is capped (see [`invert_lightness_capped`]).
    fn fill_color(&self, c: Color32, dim: bool) -> Color32 {
        self.color_capped(c, dim, DARK_FILL_MAX_LIGHTNESS)
    }

    fn color_capped(&self, c: Color32, dim: bool, max_l: f32) -> Color32 {
        let c = if self.p.dark_page {
            invert_lightness_capped(c, max_l)
        } else {
            c
        };
        if dim { fade(c, self.bg, DIM_AMOUNT) } else { c }
    }

    /// A layout rectangle in snapped device pixels (`None` when empty or invalid).
    fn rect_px(&self, r: &LRect) -> Option<Rect> {
        let s = self.s;
        let (xa, xb) = (r.x * s, (r.x + r.w) * s);
        let (ya, yb) = (r.y * s, (r.y + r.h) * s);
        if !(finite(xa) && finite(xb) && finite(ya) && finite(yb)) {
            return None;
        }
        let (xa, xb) = (xa.min(xb), xa.max(xb));
        let (ya, yb) = (ya.min(yb), ya.max(yb));
        if xb - xa < 0.05 || yb - ya < 0.05 {
            return None;
        }
        let (x0, y0) = (xa.round(), ya.round());
        let x1 = xb.round().max(x0 + 1.0);
        let y1 = yb.round().max(y0 + 1.0);
        Some(Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)))
    }

    fn push_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: Color32) {
        if x1 > x0 && y1 > y0 {
            self.out.ink.push(Prim::Rect {
                rect: Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)),
                color,
            });
        }
    }

    // -- drawings --------------------------------------------------------------

    /// A vector shape of a drawing: behind-text shapes join the fills, the others are
    /// drawn over the text.
    fn shape(&mut self, p: &ShapePath) {
        let contours = shapes::flatten(&p.segs, self.s);
        if contours.is_empty() {
            return;
        }
        let dim = self.dims(matches!(p.story, StoryId::HeaderFooter(_)));
        let paint = |this: &Self, c: aw_layout::ShapePaint, fill: bool| -> Color32 {
            let base = rgb(c.color);
            let c32 = if fill {
                this.fill_color(base, dim)
            } else {
                this.color(base, dim)
            };
            let [r, g, b, _] = c32.to_array();
            Color32::from_rgba_unmultiplied(r, g, b, c.alpha)
        };
        let fill = p.fill.map(|f| paint(self, f, true));
        let stroke = p.stroke.as_ref().and_then(|st| {
            let width = st.width * self.s;
            if !width.is_finite() {
                return None;
            }
            let dash: Vec<f32> = st.dash.iter().map(|d| (d * self.s).max(0.0)).collect();
            Some(shapes::StrokePrim {
                width: width.clamp(0.0, 500.0 * self.s),
                color: paint(self, st.paint, false),
                dash: if dash.iter().all(|d| d.is_finite()) && dash.iter().sum::<f32>() > 0.1 {
                    dash
                } else {
                    Vec::new()
                },
                cap: st.cap,
                join: st.join,
            })
        });
        if fill.is_none() && stroke.is_none() {
            return;
        }
        let prim = Prim::Shape(Box::new(ShapePrim {
            contours,
            fill,
            even_odd: p.even_odd,
            stroke,
        }));
        if p.behind {
            self.out.under.push(prim);
        } else {
            self.out.ink.push(prim);
        }
    }

    // -- text ----------------------------------------------------------------

    fn run(&mut self, run: &GlyphRun, synth: SynthLookup<'_>) {
        if !(run.size.is_finite() && run.size > 0.0) {
            return;
        }
        let ppem = run.size * self.s;
        if ppem < 0.25 {
            return;
        }
        let (face_bold, face_italic) = synth(run.face);
        let skew = if run.synthetic_italic && !face_italic {
            SYNTHETIC_ITALIC_SKEW
        } else {
            0.0
        };
        let embolden =
            (run.synthetic_bold && !face_bold).then_some(SYNTHETIC_BOLD_STROKE_EM * ppem);
        let dim = self.dims(matches!(run.story, StoryId::HeaderFooter(_)));
        let color = self.color(rgb(run.color), dim);
        let (ox, oy) = run.origin;
        for g in &run.glyphs {
            let x = (ox + g.x) * self.s;
            let y = (oy + g.y) * self.s;
            self.glyph(run.face, g.gid, x, y, ppem, color, skew);
            if let Some(dx) = embolden {
                self.glyph(run.face, g.gid, x + dx, y, ppem, color, skew);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn glyph(
        &mut self,
        face: FaceId,
        gid: u16,
        x: f32,
        y: f32,
        ppem: f32,
        color: Color32,
        skew: f32,
    ) {
        if !(finite(x) && finite(y) && ppem.is_finite() && ppem > 0.0) {
            return;
        }
        let (ppem_r, scale) = if ppem > MAX_GLYPH_PPEM {
            (MAX_GLYPH_PPEM, ppem / MAX_GLYPH_PPEM)
        } else {
            (ppem, 1.0)
        };
        let ppem_q = ((ppem_r * 4.0).round() as u32).max(1);
        let (px, bin, by) = if scale == 1.0 {
            let fl = x.floor();
            let raw = ((x - fl) * 4.0).round() as u8;
            if raw >= 4 {
                (fl + 1.0, 0, y.round())
            } else {
                (fl, raw, y.round())
            }
        } else {
            (x, 0, y)
        };
        self.out.ink.push(Prim::Glyph(GlyphPrim {
            key: GlyphKey {
                face,
                gid,
                ppem_q,
                bin,
                tone: self.tone,
            },
            x: px,
            baseline: by,
            scale,
            color,
            skew,
        }));
    }

    // -- strokes ---------------------------------------------------------------

    fn line(&mut self, a: [f32; 2], b: [f32; 2], width: f32, color: Color32, style: LineStyle) {
        if !(width.is_finite() && width > 0.0) {
            return;
        }
        let width = width.min(500.0);
        let s = self.s;
        let (ax, ay, bx, by) = (a[0] * s, a[1] * s, b[0] * s, b[1] * s);
        if !(finite(ax) && finite(ay) && finite(bx) && finite(by)) {
            return;
        }
        let w = width * s;
        // Dash unit as in PDF export (max(width, 0.5 pt)), at least one device pixel.
        let unit = (width.max(0.5) * s).max(1.0);
        if (ay - by).abs() < 0.01 && (bx - ax).abs() >= 0.01 {
            self.axis_line(ax.min(bx), ax.max(bx), ay, w, unit, color, style, true);
        } else if (ax - bx).abs() < 0.01 && (by - ay).abs() >= 0.01 {
            self.axis_line(ay.min(by), ay.max(by), ax, w, unit, color, style, false);
        } else if (bx - ax).hypot(by - ay) >= 0.01 {
            self.diagonal_line([ax, ay], [bx, by], w, unit, color, style);
        }
    }

    /// A horizontal (`horizontal`) or vertical stroke from `a` to `b` along the axis,
    /// centred on `c` across it.
    #[allow(clippy::too_many_arguments)]
    fn axis_line(
        &mut self,
        a: f32,
        b: f32,
        c: f32,
        w: f32,
        unit: f32,
        color: Color32,
        style: LineStyle,
        horizontal: bool,
    ) {
        let t = w.round().max(1.0);
        let lo = a.round();
        let hi = b.round().max(lo + 1.0);
        let seg = |this: &mut Self, s0: f32, s1: f32, across: f32| {
            if horizontal {
                this.push_rect(s0, across, s1, across + t, color);
            } else {
                this.push_rect(across, s0, across + t, s1, color);
            }
        };
        let top = (c - t / 2.0).round();
        let pattern: &[f32] = match style {
            LineStyle::Solid => &[],
            LineStyle::Double => {
                let off = w.max(t);
                let first = (c - off - t / 2.0).round();
                let second = (c + off - t / 2.0).round().max(first + t + 1.0);
                seg(self, lo, hi, first);
                seg(self, lo, hi, second);
                return;
            }
            LineStyle::Dotted => &[1.0, 1.0],
            LineStyle::Dashed => &[4.0, 2.0],
            LineStyle::DashDot => &[4.0, 2.0, 1.0, 2.0],
            LineStyle::Wavy => {
                let pts = wave_points(a, b, c, w / self.s, self.s, horizontal);
                self.out.ink.push(Prim::Path {
                    points: pts,
                    width: w.max(1.0),
                    color,
                });
                return;
            }
        };
        let period: f32 = pattern.iter().sum::<f32>() * unit;
        if pattern.is_empty() || (hi - lo) / period.max(1e-3) * pattern.len() as f32 > MAX_DASHES {
            seg(self, lo, hi, top);
            return;
        }
        let mut pos = lo;
        let mut i = 0usize;
        while pos < hi {
            let len = pattern[i % pattern.len()] * unit;
            if i.is_multiple_of(2) {
                let s0 = pos.round();
                let s1 = (pos + len)
                    .min(hi)
                    .round()
                    .max(s0 + 1.0)
                    .min(hi.max(s0 + 1.0));
                seg(self, s0, s1, top);
            }
            pos += len;
            i += 1;
        }
    }

    fn diagonal_line(
        &mut self,
        a: [f32; 2],
        b: [f32; 2],
        w: f32,
        unit: f32,
        color: Color32,
        style: LineStyle,
    ) {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = dx.hypot(dy);
        let u = [dx / len, dy / len];
        let n = [-u[1], u[0]];
        let width = w.max(1.0);
        let path = |pts: Vec<[f32; 2]>| Prim::Path {
            points: pts,
            width,
            color,
        };
        let pattern: &[f32] = match style {
            LineStyle::Solid => {
                self.out.ink.push(path(vec![a, b]));
                return;
            }
            LineStyle::Double => {
                for side in [-1.0, 1.0] {
                    let o = [n[0] * w * side, n[1] * w * side];
                    self.out.ink.push(path(vec![
                        [a[0] + o[0], a[1] + o[1]],
                        [b[0] + o[0], b[1] + o[1]],
                    ]));
                }
                return;
            }
            LineStyle::Wavy => {
                let half = (w / self.s * 3.0).max(1.5) * self.s;
                let amp = (w / self.s).max(0.5) * self.s;
                let pts = wave_along(a, u, len, half, amp);
                self.out.ink.push(path(pts));
                return;
            }
            LineStyle::Dotted => &[1.0, 1.0],
            LineStyle::Dashed => &[4.0, 2.0],
            LineStyle::DashDot => &[4.0, 2.0, 1.0, 2.0],
        };
        let period: f32 = pattern.iter().sum::<f32>() * unit;
        if len / period * pattern.len() as f32 > MAX_DASHES {
            self.out.ink.push(path(vec![a, b]));
            return;
        }
        let mut t = 0.0;
        let mut i = 0usize;
        while t < len {
            let l = pattern[i % pattern.len()] * unit;
            if i.is_multiple_of(2) {
                let e = (t + l).min(len);
                self.out.ink.push(path(vec![
                    [a[0] + u[0] * t, a[1] + u[1] * t],
                    [a[0] + u[0] * e, a[1] + u[1] * e],
                ]));
            }
            t += l;
            i += 1;
        }
    }

    // -- marks ---------------------------------------------------------------------

    fn mark_glyph(&mut self, ch: char, x: f32, baseline: f32, ppem: f32, color: Color32) {
        if let Some(g) = self.marks.glyph(ch) {
            self.glyph(g.face, g.gid, x, baseline, ppem, color, 0.0);
        }
    }

    fn mark(
        &mut self,
        kind: MarkKind,
        r: &LRect,
        baseline: f32,
        size: f32,
        story: &StoryId,
        section_label: &'static str,
    ) {
        let hf = matches!(story, StoryId::HeaderFooter(_));
        if kind == MarkKind::ObjectPlaceholder {
            let color = self.color(PLACEHOLDER_BORDER, self.dims(hf));
            self.object_placeholder(r, size, color);
            return;
        }
        if !self.p.show_marks && !self.p.marks.shows(kind) {
            return;
        }
        if kind == MarkKind::ObjectAnchor {
            let color = self.color(self.p.mark_color, self.dims(hf));
            self.object_placeholder(r, size, color);
            return;
        }
        let color = self.color(self.p.mark_color, self.dims(hf));
        let size = if size.is_finite() && size > 0.0 {
            size.min(1000.0)
        } else {
            11.0
        };
        let s = self.s;
        let ppem = size * s;
        let (x, w, base) = (r.x * s, r.w * s, baseline * s);
        if !(finite(x) && finite(w) && finite(base)) {
            return;
        }
        match kind {
            MarkKind::Pilcrow => self.mark_glyph(PILCROW, x, base, ppem, color),
            MarkKind::CellEnd => self.mark_glyph(CELL_END, x, base, ppem, color),
            MarkKind::LineBreak => self.mark_glyph(LINE_BREAK, x, base, ppem, color),
            MarkKind::Space | MarkKind::Tab => {
                let ch = if kind == MarkKind::Space {
                    SPACE_DOT
                } else {
                    TAB_ARROW
                };
                let adv = self.marks.glyph(ch).map_or(0.0, |g| g.advance * ppem);
                if w >= adv || adv <= 0.0 {
                    self.mark_glyph(ch, x + (w - adv).max(0.0) / 2.0, base, ppem, color);
                } else {
                    // A narrow tab: shrink the arrow into its extent (at least 40 %), raised
                    // so it stays centred on the x-height like the full-size arrow.
                    let k = (w / adv).max(0.4);
                    let lift = ppem * (1.0 - k) * 0.25;
                    self.mark_glyph(ch, x + (w - adv * k) / 2.0, base - lift, ppem * k, color);
                }
            }
            MarkKind::PageBreak => self.break_line(r, size, PAGE_BREAK_LABEL, false, color),
            MarkKind::SectionBreak => self.break_line(r, size, section_label, true, color),
            MarkKind::ObjectPlaceholder | MarkKind::ObjectAnchor => {}
        }
    }

    /// Dotted line across `r` with a centred label ("Page Break"; section breaks double).
    fn break_line(&mut self, r: &LRect, size: f32, label: &str, double: bool, color: Color32) {
        let s = self.s;
        let (x0, x1) = (r.x * s, (r.x + r.w.max(0.0)) * s);
        let yc = (r.y + r.h / 2.0) * s;
        if !(finite(x0) && finite(x1) && finite(yc)) {
            return;
        }
        let label_pt = (size * 0.8).clamp(6.0, 9.0);
        let lppem = label_pt * s;
        let marks = self.marks;
        let Some(lab) = marks
            .label(label)
            .or_else(|| marks.label(SECTION_BREAK_LABEL))
        else {
            return;
        };
        let lw = lab.width * lppem;
        let unit = self.unit.round().max(1.0);
        let gap = (3.0 * self.unit).round().max(2.0);
        let lx = x0 + ((x1 - x0) - lw) / 2.0;
        let rows: &[f32] = if double { &[-1.0, 1.0] } else { &[0.0] };
        let fits = x1 - x0 >= lw + 2.0 * gap + 2.0 * unit;
        for &row in rows {
            let top = (yc + row * unit - unit / 2.0).round();
            if fits {
                self.dots(x0, lx - gap, top, unit, color, true);
                self.dots(lx + lw + gap, x1, top, unit, color, true);
            } else {
                // No room for the label (the text reaches the margin): dots only, as Word.
                self.dots(x0, x1, top, unit, color, true);
            }
        }
        if !fits {
            return;
        }
        let by = (yc + marks.cap_height * lppem / 2.0).round();
        for &(gid, gx, gy) in &lab.glyphs {
            self.glyph(
                marks.base,
                gid,
                lx + gx * lppem,
                by + gy * lppem,
                lppem,
                color,
                0.0,
            );
        }
    }

    /// Square dots of `unit` with equal gaps from `a` to `b` along one axis at `across`.
    fn dots(&mut self, a: f32, b: f32, across: f32, unit: f32, color: Color32, horizontal: bool) {
        if a.is_nan() || b.is_nan() || b <= a || (b - a) / (2.0 * unit) > MAX_DASHES {
            return;
        }
        let mut p = a.round();
        while p + unit <= b.round() + 0.5 {
            if horizontal {
                self.push_rect(p, across, p + unit, across + unit, color);
            } else {
                self.push_rect(across, p, across + unit, p + unit, color);
            }
            p += 2.0 * unit;
        }
    }

    /// Dotted outline for an object we cannot draw (anchored drawings, unknown objects).
    fn object_placeholder(&mut self, r: &LRect, size: f32, color: Color32) {
        let fallback = if size.is_finite() && size > 0.0 {
            size.min(1000.0)
        } else {
            11.0
        };
        let r = if r.w > 0.0 && r.h > 0.0 {
            *r
        } else {
            LRect::new(r.x, r.y, r.w.max(fallback * 0.75), r.h.max(fallback))
        };
        let Some(px) = self.rect_px(&r) else {
            return;
        };
        let unit = self.unit.round().max(1.0);
        let (x0, y0, x1, y1) = (px.min.x, px.min.y, px.max.x - unit, px.max.y - unit);
        self.dots(x0, x1 + unit, y0, unit, color, true);
        self.dots(x0, x1 + unit, y1.max(y0), unit, color, true);
        self.dots(y0 + 2.0 * unit, y1, x0, unit, color, false);
        self.dots(y0 + 2.0 * unit, y1, x1.max(x0), unit, color, false);
    }
}

/// Points of a wavy line along an axis (aw-pdf's wave: quadratic half waves of
/// max(3u, 1.5 pt) with peaks ±u, u = max(width, 0.5 pt)), flattened.
fn wave_points(a: f32, b: f32, c: f32, width_pt: f32, s: f32, horizontal: bool) -> Vec<[f32; 2]> {
    let u_pt = width_pt.max(0.5);
    let half = (u_pt * 3.0).max(1.5) * s;
    let amp = u_pt * s;
    let (start, dir) = if horizontal {
        ([a, c], [1.0, 0.0])
    } else {
        ([c, a], [0.0, 1.0])
    };
    wave_along(start, dir, b - a, half, amp)
}

/// Flattened wave from `p0` along unit vector `u` for `len` device px.
pub(crate) fn wave_along(
    p0: [f32; 2],
    u: [f32; 2],
    len: f32,
    half: f32,
    amp: f32,
) -> Vec<[f32; 2]> {
    const STEPS: usize = 4;
    let half = half.max(0.5);
    let count = (len / half).ceil();
    if !(count.is_finite() && count >= 1.0) || count > 20_000.0 {
        return vec![p0, [p0[0] + u[0] * len, p0[1] + u[1] * len]];
    }
    let n = [-u[1], u[0]];
    let at = |t: f32, k: f32| [p0[0] + u[0] * t + n[0] * k, p0[1] + u[1] * t + n[1] * k];
    let mut pts = Vec::with_capacity(count as usize * STEPS + 1);
    pts.push(p0);
    let (mut t, mut sign) = (0.0f32, -1.0f32);
    while len - t > 1e-4 && pts.len() < count as usize * STEPS + 1 {
        let step = half.min(len - t);
        // Quadratic with control offset k peaks at k / 2.
        let k = sign * 2.0 * amp * (step / half);
        for i in 1..=STEPS {
            let q = i as f32 / STEPS as f32;
            // B(q) of (0,0) -> (step/2, k) -> (step, 0).
            let along = t + step * q;
            let off = 2.0 * (1.0 - q) * q * k;
            pts.push(at(along, off));
        }
        t += step;
        sign = -sign;
    }
    pts
}

/// Grey box with an image icon for a picture we cannot draw (EMF/WMF/SVG/TIFF, corrupt
/// data), in device px. `unit` = device px per logical px at 100 %.
pub(crate) fn image_placeholder(rect: Rect, unit: f32, dark: bool, out: &mut Vec<Prim>) {
    let map = |c: Color32| if dark { invert_lightness(c) } else { c };
    let fill = map(PLACEHOLDER_FILL);
    let line = map(PLACEHOLDER_BORDER);
    out.push(Prim::Rect { rect, color: fill });
    let t = (0.67 * unit).round().max(1.0);
    let (x0, y0, x1, y1) = (rect.min.x, rect.min.y, rect.max.x, rect.max.y);
    let edge = |x0: f32, y0: f32, x1: f32, y1: f32| Prim::Rect {
        rect: Rect::from_min_max(pos2(x0, y0), pos2(x1.max(x0), y1.max(y0))),
        color: line,
    };
    out.push(edge(x0, y0, x1, y0 + t));
    out.push(edge(x0, y1 - t, x1, y1));
    out.push(edge(x0, y0, x0 + t, y1));
    out.push(edge(x1 - t, y0, x1, y1));
    // Picture icon: frame, two hills and a sun, centred.
    let side = (rect.width().min(rect.height()) * 0.4).min(48.0 * unit);
    if side < 10.0 {
        return;
    }
    let lw = unit.max(1.0);
    let c = rect.center();
    let (w, h) = (side, side * 0.78);
    let (l, t0, r, b) = (c.x - w / 2.0, c.y - h / 2.0, c.x + w / 2.0, c.y + h / 2.0);
    out.push(Prim::Path {
        points: vec![[l, t0], [r, t0], [r, b], [l, b], [l, t0]],
        width: lw,
        color: line,
    });
    out.push(Prim::Path {
        points: vec![
            [l, b - h * 0.12],
            [l + w * 0.35, b - h * 0.62],
            [l + w * 0.58, b - h * 0.35],
            [l + w * 0.72, b - h * 0.48],
            [r, b - h * 0.12],
        ],
        width: lw,
        color: line,
    });
    let (sx, sy, sr) = (l + w * 0.72, t0 + h * 0.28, h * 0.11);
    let sun: Vec<[f32; 2]> = (0..=16)
        .map(|i| {
            let a = i as f32 / 16.0 * std::f32::consts::TAU;
            [sx + sr * a.cos(), sy + sr * a.sin()]
        })
        .collect();
    out.push(Prim::Path {
        points: sun,
        width: lw,
        color: line,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lightness_inversion_maps_page_and_ink() {
        assert_eq!(invert_lightness(Color32::WHITE), DARK_PAGE_COLOR);
        assert_eq!(invert_lightness(Color32::BLACK), Color32::WHITE);
        // Hue survives: a dark blue becomes a light blue.
        let c = invert_lightness(Color32::from_rgb(0x1F, 0x38, 0x64));
        assert!(c.b() > c.r() && c.b() > 150, "{c:?}");
        // Mid grey stays mid-ish.
        let g = invert_lightness(Color32::from_gray(128));
        assert!((100..180).contains(&g.r()));
        // Fills are capped dark: yellow highlight becomes a dark yellow.
        let y = invert_lightness_capped(Color32::from_rgb(255, 255, 0), DARK_FILL_MAX_LIGHTNESS);
        assert!(y.r() > 2 * y.b() && y.r() <= 130 && y.r() == y.g(), "{y:?}");
    }

    #[test]
    fn wave_has_expected_extent() {
        let pts = wave_along([0.0, 10.0], [1.0, 0.0], 40.0, 4.0, 1.0);
        assert!((pts.last().unwrap()[0] - 40.0).abs() < 1e-3);
        let (lo, hi) = pts.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
            (lo.min(p[1]), hi.max(p[1]))
        });
        assert!((hi - lo - 2.0).abs() < 0.2, "peaks ±1: {lo}..{hi}");
        // Absurd lengths fall back to a straight segment.
        assert_eq!(wave_along([0.0, 0.0], [1.0, 0.0], 1e9, 1.0, 1.0).len(), 2);
    }
}
