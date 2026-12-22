//! Drawing layout `Item`s onto a krilla surface.
//!
//! Layout and krilla share one coordinate space (points, origin top-left, y down), so
//! positions are used as they are; krilla flips to PDF user space itself.

use std::ops::Range;

use aw_layout::{GlyphRun, Item, LineStyle, PathSeg, Rect, ShapePath, StrokeCap, StrokeJoin};
use aw_model::{ImageId, Rgb};
use aw_text::{SYNTHETIC_BOLD_STROKE_EM, SYNTHETIC_ITALIC_SKEW};
use krilla::color::rgb;
use krilla::geom::{self, PathBuilder, Point, Size, Transform};
use krilla::num::NormalizedF32;
use krilla::paint::{Fill, FillRule, LineCap, LineJoin, Stroke, StrokeDash};
use krilla::surface::Surface;
use krilla::text::{Glyph, GlyphId, KrillaGlyph};

use crate::fonts::FontCache;
use crate::images::ImageCache;

/// Coordinates beyond this (points) are treated as garbage and the item is skipped.
const COORD_LIMIT: f32 = 1.0e6;
/// Largest font size drawn (Word's maximum is 1638 pt).
const MAX_FONT_SIZE: f32 = 4000.0;
/// Runs smaller than this (points) are invisible and skipped: positions are written in
/// em units (`points / size`), which would overflow PDF number limits for tinier sizes.
/// Word's smallest size is 1 pt (about 0.65 pt as a superscript).
pub(crate) const MIN_FONT_SIZE: f32 = 0.1;
/// Longest source text (bytes) one glyph maps to. A cluster is a few characters; a longer
/// range (malformed layout) would become an over-long `/ActualText` string or ToUnicode
/// entry (PDF/A forbids strings over 32767 bytes, CMaps allow 512).
pub(crate) const MAX_CLUSTER_BYTES: usize = 256;
/// Glyphs per `draw_glyphs` call (one PDF string of 2-byte codes stays far below PDF/A's
/// 32767-byte string limit).
const MAX_GLYPHS_PER_DRAW: usize = 4096;
/// Widest line drawn (points).
const MAX_LINE_WIDTH: f32 = 500.0;

/// Dash patterns of `LineStyle`s, in multiples of the dash unit `max(width, MIN_DASH_UNIT)`.
pub(crate) const DOTTED_PATTERN: [f32; 2] = [1.0, 1.0];
pub(crate) const DASHED_PATTERN: [f32; 2] = [4.0, 2.0];
pub(crate) const DASH_DOT_PATTERN: [f32; 4] = [4.0, 2.0, 1.0, 2.0];
pub(crate) const MIN_DASH_UNIT: f32 = 0.5;
/// `LineStyle::Double`: two strokes of the item's width whose centres are this many widths
/// either side of the line (a gap of one width between them).
pub(crate) const DOUBLE_OFFSET: f32 = 1.0;
/// `LineStyle::Wavy`: half wavelength and peak offset from the line, in dash units
/// (half wavelength at least `WAVE_MIN_HALF_PERIOD` points).
pub(crate) const WAVE_HALF_PERIOD: f32 = 3.0;
pub(crate) const WAVE_MIN_HALF_PERIOD: f32 = 1.5;
pub(crate) const WAVE_AMPLITUDE: f32 = 1.0;
/// More half waves than this: draw a straight line instead.
const MAX_WAVE_SEGMENTS: usize = 20_000;

/// Box drawn instead of an image that cannot be embedded (EMF/WMF/SVG, corrupt data).
pub(crate) const PLACEHOLDER_FILL: Rgb = 0xE7E6E6;
pub(crate) const PLACEHOLDER_BORDER: Rgb = 0xA6A6A6;
const PLACEHOLDER_BORDER_WIDTH: f32 = 0.5;

#[cfg(test)]
thread_local! {
    /// Test hook: panic in `Painter::image` while its transform is pushed, the state in
    /// which a krilla panic would trip `Surface::drop`'s assertions.
    pub(crate) static PANIC_WHILE_TRANSFORMED: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// Draws items, using the export's font and image caches (borrowed for one attempt).
pub(crate) struct Painter<'a, 'f, 'i> {
    fonts: &'a mut FontCache<'f>,
    images: &'a mut ImageCache<'i>,
    pdfa: bool,
    glyphs: Vec<KrillaGlyph>,
}

impl<'a, 'f, 'i> Painter<'a, 'f, 'i> {
    pub(crate) fn new(
        fonts: &'a mut FontCache<'f>,
        images: &'a mut ImageCache<'i>,
        pdfa: bool,
    ) -> Self {
        Self {
            fonts,
            images,
            pdfa,
            glyphs: Vec::new(),
        }
    }

    /// Draw one item. `Item::Mark` (formatting marks, object placeholders) is screen-only.
    pub(crate) fn paint(&mut self, surface: &mut Surface<'_>, item: &Item) {
        match item {
            Item::Glyphs(run) => self.glyph_run(surface, run),
            Item::Fill { rect, color } => fill_rect(surface, rect, *color),
            Item::Line {
                x0,
                y0,
                x1,
                y1,
                width,
                color,
                style,
            } => line(surface, (*x0, *y0), (*x1, *y1), *width, *color, *style),
            Item::Image { rect, image } => self.image(surface, rect, *image),
            Item::Picture {
                rect, clip, image, ..
            } => self.picture(surface, rect, clip, *image),
            Item::Path(p) => shape_path(surface, p),
            Item::Mark { .. } => {}
        }
    }

    /// A cropped picture: the whole picture in `rect`, clipped to `clip`.
    fn picture(&mut self, surface: &mut Surface<'_>, rect: &Rect, clip: &Rect, id: ImageId) {
        let Some((x, y, w, h)) = normalized(clip) else {
            return;
        };
        let Some(path) = rect_path(x, y, w, h) else {
            return;
        };
        surface.push_clip_path(&path, &FillRule::NonZero);
        self.image(surface, rect, id);
        surface.pop();
    }

    fn glyph_run(&mut self, surface: &mut Surface<'_>, run: &GlyphRun) {
        if run.glyphs.is_empty() || !(run.size.is_finite() && run.size >= MIN_FONT_SIZE) {
            return;
        }
        let size = run.size.min(MAX_FONT_SIZE);
        let (Some(ox), Some(oy)) = (coord(run.origin.0), coord(run.origin.1)) else {
            return;
        };
        let Some(font) = self.fonts.get(run.face) else {
            return;
        };
        let (font, num_glyphs, outlined) = (font.font.clone(), font.num_glyphs, font.outlined);
        build_glyphs(
            run,
            size,
            num_glyphs,
            self.pdfa && !outlined,
            run.synthetic_italic,
            &mut self.glyphs,
        );
        if self.glyphs.is_empty() {
            return;
        }
        let paint = color(run.color);
        surface.set_fill(Some(Fill {
            paint: paint.into(),
            opacity: NormalizedF32::ONE,
            rule: FillRule::NonZero,
        }));
        // Synthetic bold: fill and stroke the outline, as the screen rasteriser does.
        surface.set_stroke(run.synthetic_bold.then(|| Stroke {
            paint: paint.into(),
            width: size * SYNTHETIC_BOLD_STROKE_EM,
            line_join: LineJoin::Round,
            ..Stroke::default()
        }));
        let draw = |surface: &mut Surface<'_>, (x, y): (f32, f32)| {
            let mut pen = 0.0;
            for chunk in chunks(&self.glyphs, MAX_GLYPHS_PER_DRAW) {
                surface.draw_glyphs(
                    Point::from_xy(x + pen, y),
                    chunk,
                    font.clone(),
                    &run.text,
                    size,
                    outlined,
                );
                pen += chunk.iter().map(|g| g.x_advance(size)).sum::<f32>();
            }
        };
        if run.synthetic_italic {
            // Shear about the baseline: x += skew * height above the baseline (y down).
            surface.push_transform(&Transform::from_row(
                1.0,
                0.0,
                -SYNTHETIC_ITALIC_SKEW,
                1.0,
                ox,
                oy,
            ));
            draw(surface, (0.0, 0.0));
            surface.pop();
        } else {
            draw(surface, (ox, oy));
        }
        surface.set_stroke(None);
    }

    fn image(&mut self, surface: &mut Surface<'_>, rect: &Rect, id: ImageId) {
        let Some((x, y, w, h)) = normalized(rect) else {
            return;
        };
        let (Some(image), Some(size)) = (self.images.get(id), Size::from_wh(w, h)) else {
            placeholder(surface, (x, y, w, h));
            return;
        };
        surface.push_transform(&Transform::from_translate(x, y));
        #[cfg(test)]
        if PANIC_WHILE_TRANSFORMED.with(std::cell::Cell::get) {
            panic!("simulated krilla panic");
        }
        surface.draw_image(image, size);
        surface.pop();
    }
}

/// Convert a run's glyphs to krilla glyphs (em units, advances + offsets from the pen).
///
/// `PlacedGlyph::x` is the absolute draw position relative to the run origin; krilla
/// advances a pen by `x_advance` and draws each glyph at `pen + x_offset`, so the offset
/// is `x - pen` and every glyph lands exactly where layout put it. Glyph ids outside the
/// font become `.notdef`; with `drop_notdef` (PDF/A) `.notdef` glyphs are left out.
///
/// `sheared`: the run is drawn under the synthetic-italic shear about its baseline. The
/// screen slants each glyph about its own origin and then offsets it, so a glyph raised by
/// `PlacedGlyph::y` is moved by `-SKEW * y` here to cancel the shear of the offset.
pub(crate) fn build_glyphs(
    run: &GlyphRun,
    size: f32,
    num_glyphs: u32,
    drop_notdef: bool,
    sheared: bool,
    out: &mut Vec<KrillaGlyph>,
) {
    out.clear();
    let mut pen = 0.0f32;
    for g in &run.glyphs {
        let gid = match u32::from(g.gid) {
            gid if gid < num_glyphs => gid,
            _ => 0,
        };
        if gid == 0 && drop_notdef {
            continue;
        }
        let advance = coord(g.advance).unwrap_or(0.0);
        let y = coord(g.y).unwrap_or(0.0);
        let mut x = coord(g.x).unwrap_or(pen);
        if sheared {
            // The shear maps (x, y) to (x - SKEW * y, y) (y down).
            x += SYNTHETIC_ITALIC_SKEW * y;
        }
        out.push(KrillaGlyph::new(
            GlyphId::new(gid),
            advance / size,
            (x - pen) / size,
            // krilla's y offset is y up; PlacedGlyph::y is y down.
            -y / size,
            0.0,
            text_range(&run.text, g.text_start, g.text_end),
            None,
        ));
        pen += advance;
    }
}

/// Consecutive pieces of at most about `max` glyphs, never splitting a cluster (glyphs
/// sharing one text range). One `draw_glyphs` call becomes one PDF text string, and PDF/A
/// forbids strings over 32767 bytes, so an absurdly long run is drawn in pieces.
pub(crate) fn chunks(glyphs: &[KrillaGlyph], max: usize) -> impl Iterator<Item = &[KrillaGlyph]> {
    let max = max.max(1);
    let mut rest = glyphs;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut end = max.min(rest.len());
        while end < rest.len() && rest[end].text_range() == rest[end - 1].text_range() {
            end += 1;
        }
        let (chunk, tail) = rest.split_at(end);
        rest = tail;
        Some(chunk)
    })
}

/// A valid byte range on char boundaries of `text` (krilla slices the text with it), at
/// most [`MAX_CLUSTER_BYTES`] long (plus the rest of a character cut at that limit).
pub(crate) fn text_range(text: &str, start: u32, end: u32) -> Range<usize> {
    let len = text.len();
    let (a, b) = (start as usize, end as usize);
    let (mut start, mut end) = (a.min(b).min(len), a.max(b).min(len));
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    end = end.min(start + MAX_CLUSTER_BYTES);
    while !text.is_char_boundary(end) {
        end += 1;
    }
    start..end
}

fn fill_rect(surface: &mut Surface<'_>, rect: &Rect, rgb: Rgb) {
    let Some((x, y, w, h)) = normalized(rect) else {
        return;
    };
    let Some(path) = rect_path(x, y, w, h) else {
        return;
    };
    surface.set_stroke(None);
    surface.set_fill(Some(Fill {
        paint: color(rgb).into(),
        opacity: NormalizedF32::ONE,
        rule: FillRule::NonZero,
    }));
    surface.draw_path(&path);
}

fn placeholder(surface: &mut Surface<'_>, (x, y, w, h): (f32, f32, f32, f32)) {
    let Some(path) = rect_path(x, y, w, h) else {
        return;
    };
    surface.set_fill(Some(Fill {
        paint: color(PLACEHOLDER_FILL).into(),
        opacity: NormalizedF32::ONE,
        rule: FillRule::NonZero,
    }));
    let inset = PLACEHOLDER_BORDER_WIDTH / 2.0;
    surface.draw_path(&path);
    surface.set_fill(None);
    if w > PLACEHOLDER_BORDER_WIDTH * 2.0
        && h > PLACEHOLDER_BORDER_WIDTH * 2.0
        && let Some(border) = rect_path(x + inset, y + inset, w - 2.0 * inset, h - 2.0 * inset)
    {
        surface.set_stroke(Some(Stroke {
            paint: color(PLACEHOLDER_BORDER).into(),
            width: PLACEHOLDER_BORDER_WIDTH,
            line_join: LineJoin::Miter,
            ..Stroke::default()
        }));
        surface.draw_path(&border);
        surface.set_stroke(None);
    }
}

/// Underlines, strikes, borders, separators. `(x0, y0)-(x1, y1)` is the centre line of the
/// stroke; `width` its thickness.
fn line(
    surface: &mut Surface<'_>,
    p0: (f32, f32),
    p1: (f32, f32),
    width: f32,
    rgb: Rgb,
    style: LineStyle,
) {
    let (Some(x0), Some(y0), Some(x1), Some(y1)) =
        (coord(p0.0), coord(p0.1), coord(p1.0), coord(p1.1))
    else {
        return;
    };
    if !(width.is_finite() && width > 0.0) {
        return;
    }
    let width = width.min(MAX_LINE_WIDTH);
    let (dx, dy) = (x1 - x0, y1 - y0);
    let len = dx.hypot(dy);
    if len < 1.0e-3 {
        return;
    }
    let u = (dx / len, dy / len);
    let n = (-u.1, u.0);
    let unit = width.max(MIN_DASH_UNIT);
    let mut pb = PathBuilder::new();
    let mut dash = None;
    match style {
        LineStyle::Solid => {
            pb.move_to(x0, y0);
            pb.line_to(x1, y1);
        }
        LineStyle::Double => {
            let off = width * DOUBLE_OFFSET;
            for side in [-1.0, 1.0] {
                let (ox, oy) = (n.0 * off * side, n.1 * off * side);
                pb.move_to(x0 + ox, y0 + oy);
                pb.line_to(x1 + ox, y1 + oy);
            }
        }
        LineStyle::Dotted => {
            pb.move_to(x0, y0);
            pb.line_to(x1, y1);
            dash = Some(DOTTED_PATTERN.iter().map(|k| k * unit).collect());
        }
        LineStyle::Dashed => {
            pb.move_to(x0, y0);
            pb.line_to(x1, y1);
            dash = Some(DASHED_PATTERN.iter().map(|k| k * unit).collect());
        }
        LineStyle::DashDot => {
            pb.move_to(x0, y0);
            pb.line_to(x1, y1);
            dash = Some(DASH_DOT_PATTERN.iter().map(|k| k * unit).collect());
        }
        LineStyle::Wavy => {
            pb.move_to(x0, y0);
            match wave_segments((x0, y0), u, len, width) {
                Some(segments) => {
                    for (c, e) in segments {
                        pb.quad_to(c.0, c.1, e.0, e.1);
                    }
                }
                None => pb.line_to(x1, y1),
            }
        }
    }
    let Some(path) = pb.finish() else {
        return;
    };
    surface.set_fill(None);
    surface.set_stroke(Some(Stroke {
        paint: color(rgb).into(),
        width,
        line_cap: LineCap::Butt,
        line_join: if style == LineStyle::Wavy {
            LineJoin::Round
        } else {
            LineJoin::Miter
        },
        dash: dash.map(|array| StrokeDash { array, offset: 0.0 }),
        ..Stroke::default()
    }));
    surface.draw_path(&path);
    surface.set_stroke(None);
}

/// One quadratic Bézier piece of a wavy line: `(control point, end point)`.
pub(crate) type WaveSegment = ((f32, f32), (f32, f32));

/// Quadratic Bézier segments `(control, end)` of a wavy line starting at `p0` along the
/// unit vector `u` for `len` points, centred on the line. The first half wave goes to the
/// left of the direction (up for a left-to-right line). `None` when absurdly long.
pub(crate) fn wave_segments(
    p0: (f32, f32),
    u: (f32, f32),
    len: f32,
    width: f32,
) -> Option<Vec<WaveSegment>> {
    let unit = width.max(MIN_DASH_UNIT);
    let half = (unit * WAVE_HALF_PERIOD).max(WAVE_MIN_HALF_PERIOD);
    let amp = unit * WAVE_AMPLITUDE;
    let count = (len / half).ceil();
    if !(count.is_finite() && count >= 1.0) || count as usize > MAX_WAVE_SEGMENTS {
        return None;
    }
    let n = (-u.1, u.0);
    let mut out = Vec::with_capacity(count as usize);
    let (mut t, mut sign) = (0.0f32, -1.0f32);
    while len - t > 1.0e-4 && out.len() < count as usize {
        let step = half.min(len - t);
        let (mid, end) = (t + step / 2.0, t + step);
        // A quadratic's peak is half its control offset; shorten the last partial wave.
        let k = sign * 2.0 * amp * (step / half);
        out.push((
            (p0.0 + u.0 * mid + n.0 * k, p0.1 + u.1 * mid + n.1 * k),
            (p0.0 + u.0 * end, p0.1 + u.1 * end),
        ));
        t = end;
        sign = -sign;
    }
    Some(out)
}

/// Most dash entries written for one stroke.
const MAX_DASH_ENTRIES: usize = 64;

fn opacity(alpha: u8) -> NormalizedF32 {
    NormalizedF32::new(f32::from(alpha) / 255.0).unwrap_or(NormalizedF32::ONE)
}

/// A filled and/or stroked vector shape of a drawing.
pub(crate) fn shape_path(surface: &mut Surface<'_>, p: &ShapePath) {
    let Some(path) = build_path(&p.segs) else {
        return;
    };
    let fill = p.fill.filter(|f| f.alpha > 0).map(|f| Fill {
        paint: color(f.color).into(),
        opacity: opacity(f.alpha),
        rule: if p.even_odd {
            FillRule::EvenOdd
        } else {
            FillRule::NonZero
        },
    });
    let stroke = p
        .stroke
        .as_ref()
        .filter(|s| s.paint.alpha > 0 && s.width.is_finite())
        .map(|s| {
            let dash = (!s.dash.is_empty()
                && s.dash.len() <= MAX_DASH_ENTRIES
                && s.dash
                    .iter()
                    .all(|d| d.is_finite() && *d >= 0.0 && *d < COORD_LIMIT)
                && s.dash.iter().any(|d| *d > 0.0))
            .then(|| StrokeDash {
                array: s.dash.clone(),
                offset: 0.0,
            });
            Stroke {
                paint: color(s.paint.color).into(),
                width: s.width.clamp(0.0, MAX_LINE_WIDTH),
                line_cap: match s.cap {
                    StrokeCap::Butt => LineCap::Butt,
                    StrokeCap::Round => LineCap::Round,
                    StrokeCap::Square => LineCap::Square,
                },
                line_join: match s.join {
                    StrokeJoin::Miter => LineJoin::Miter,
                    StrokeJoin::Round => LineJoin::Round,
                    StrokeJoin::Bevel => LineJoin::Bevel,
                },
                opacity: opacity(s.paint.alpha),
                dash,
                ..Stroke::default()
            }
        });
    if fill.is_none() && stroke.is_none() {
        return;
    }
    surface.set_fill(fill);
    surface.set_stroke(stroke);
    surface.draw_path(&path);
    surface.set_fill(None);
    surface.set_stroke(None);
}

/// A krilla path from layout path segments (`None` when empty or not finite).
pub(crate) fn build_path(segs: &[PathSeg]) -> Option<geom::Path> {
    let mut pb = PathBuilder::new();
    let mut started = false;
    for s in segs {
        match *s {
            PathSeg::MoveTo(x, y) => {
                pb.move_to(coord(x)?, coord(y)?);
                started = true;
            }
            PathSeg::LineTo(x, y) => {
                let (x, y) = (coord(x)?, coord(y)?);
                if started {
                    pb.line_to(x, y);
                } else {
                    pb.move_to(x, y);
                    started = true;
                }
            }
            PathSeg::QuadTo(a, b, x, y) => {
                let (a, b, x, y) = (coord(a)?, coord(b)?, coord(x)?, coord(y)?);
                if !started {
                    pb.move_to(a, b);
                    started = true;
                }
                pb.quad_to(a, b, x, y);
            }
            PathSeg::CubicTo(a, b, c, d, x, y) => {
                let (a, b, c, d) = (coord(a)?, coord(b)?, coord(c)?, coord(d)?);
                let (x, y) = (coord(x)?, coord(y)?);
                if !started {
                    pb.move_to(a, b);
                    started = true;
                }
                pb.cubic_to(a, b, c, d, x, y);
            }
            PathSeg::Close => {
                if started {
                    pb.close();
                }
            }
        }
    }
    pb.finish()
}

fn rect_path(x: f32, y: f32, w: f32, h: f32) -> Option<geom::Path> {
    let mut pb = PathBuilder::new();
    pb.push_rect(geom::Rect::from_xywh(x, y, w, h)?);
    pb.finish()
}

/// A rectangle with finite coordinates and positive extent (negative extents flipped).
fn normalized(rect: &Rect) -> Option<(f32, f32, f32, f32)> {
    let (mut x, mut y) = (coord(rect.x)?, coord(rect.y)?);
    let (mut w, mut h) = (coord(rect.w)?, coord(rect.h)?);
    if w < 0.0 {
        x += w;
        w = -w;
    }
    if h < 0.0 {
        y += h;
        h = -h;
    }
    (w > 0.0 && h > 0.0).then_some((x, y, w, h))
}

fn coord(v: f32) -> Option<f32> {
    (v.is_finite() && v.abs() <= COORD_LIMIT).then_some(v)
}

pub(crate) fn color(c: Rgb) -> rgb::Color {
    rgb::Color::new((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use aw_layout::PlacedGlyph;
    use aw_model::StoryId;
    use aw_text::FaceId;

    fn run(text: &str, glyphs: Vec<PlacedGlyph>) -> GlyphRun {
        GlyphRun {
            face: FaceId(1),
            size: 10.0,
            color: 0,
            origin: (72.0, 100.0),
            glyphs,
            text: text.into(),
            synthetic_bold: false,
            synthetic_italic: false,
            link: None::<Arc<aw_model::Hyperlink>>,
            story: StoryId::Body,
        }
    }

    fn g(gid: u16, x: f32, advance: f32, range: (u32, u32)) -> PlacedGlyph {
        PlacedGlyph {
            gid,
            x,
            y: 0.0,
            advance,
            text_start: range.0,
            text_end: range.1,
        }
    }

    #[test]
    fn text_ranges_are_clamped_to_char_boundaries() {
        let t = "aé€b"; // a=0, é=1..3, €=3..6, b=6..7
        assert_eq!(text_range(t, 0, 1), 0..1);
        assert_eq!(text_range(t, 2, 4), 1..6);
        assert_eq!(text_range(t, 6, 100), 6..7);
        assert_eq!(text_range(t, 100, 200), 7..7);
        assert_eq!(text_range(t, 3, 1), 1..3);
        assert_eq!(text_range("", 5, 9), 0..0);
        assert_eq!(text_range(t, u32::MAX, u32::MAX), 7..7);
    }

    #[test]
    fn over_long_cluster_ranges_are_capped() {
        let long = "x".repeat(40_000);
        assert_eq!(text_range(&long, 0, 40_000), 0..MAX_CLUSTER_BYTES);
        assert_eq!(text_range(&long, 100, 40_000), 100..100 + MAX_CLUSTER_BYTES);
        // The cap never splits a character.
        let wide = "€".repeat(200); // 3 bytes each
        let r = text_range(&wide, 0, 600);
        assert!(r.end >= MAX_CLUSTER_BYTES && r.end < MAX_CLUSTER_BYTES + 3);
        assert!(wide.is_char_boundary(r.end));
        // Ordinary clusters are untouched.
        assert_eq!(text_range("ffi", 0, 3), 0..3);
    }

    #[test]
    fn long_runs_are_drawn_in_whole_cluster_chunks() {
        let glyphs: Vec<PlacedGlyph> = (0..10u32)
            .map(|i| {
                // Glyphs 3 and 4 form one cluster (a ligature component pair).
                let start = if i == 4 { 3 } else { i };
                g(10, i as f32 * 5.0, 5.0, (start, start + 1))
            })
            .collect();
        let r = run("abcdefghij", glyphs);
        let mut out = Vec::new();
        build_glyphs(&r, 10.0, 100, false, false, &mut out);
        let sizes: Vec<usize> = chunks(&out, 4).map(<[KrillaGlyph]>::len).collect();
        assert_eq!(sizes, vec![5, 4, 1], "the 3/4 cluster stays together");
        assert_eq!(chunks(&out, 100).count(), 1);
        assert_eq!(chunks(&out, 0).map(<[KrillaGlyph]>::len).sum::<usize>(), 10);
        assert_eq!(chunks(&[], 4).count(), 0);
    }

    #[test]
    fn sheared_runs_keep_vertical_offsets_unslanted() {
        // A glyph raised 4 pt in a synthetic-italic run: its x is pre-compensated so the
        // baseline shear moves it back to where layout put it.
        let mut raised = g(10, 3.0, 5.0, (0, 1));
        raised.y = -4.0;
        let r = run("a", vec![raised]);
        let mut out = Vec::new();
        build_glyphs(&r, 10.0, 100, false, true, &mut out);
        let x_in = out[0].x_offset(10.0);
        assert!((x_in - (3.0 - SYNTHETIC_ITALIC_SKEW * 4.0)).abs() < 1e-5);
        let landed = x_in - SYNTHETIC_ITALIC_SKEW * -4.0;
        assert!((landed - 3.0).abs() < 1e-5, "{landed}");
        // Upright runs and glyphs on the baseline are unchanged.
        build_glyphs(&r, 10.0, 100, false, false, &mut out);
        assert!((out[0].x_offset(10.0) - 3.0).abs() < 1e-5);
    }

    #[test]
    fn glyph_positions_become_offsets_from_the_pen() {
        // Justified: the second glyph sits 2 pt further right than the first's advance.
        let r = run("ab", vec![g(10, 0.0, 5.0, (0, 1)), g(11, 7.0, 5.0, (1, 2))]);
        let mut out = Vec::new();
        build_glyphs(&r, 10.0, 100, false, false, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].x_advance(10.0), 5.0);
        assert_eq!(out[0].x_offset(10.0), 0.0);
        assert!((out[1].x_offset(10.0) - 2.0).abs() < 1e-5);
        // Draw positions: pen + offset reproduces PlacedGlyph::x.
        let mut pen = 0.0;
        for (k, expect) in out.iter().zip([0.0, 7.0]) {
            assert!((pen + k.x_offset(10.0) - expect).abs() < 1e-5);
            pen += k.x_advance(10.0);
        }
    }

    #[test]
    fn vertical_offsets_flip_to_y_up() {
        let mut glyph = g(10, 0.0, 5.0, (0, 1));
        glyph.y = -3.0; // raised 3 pt (superscript-like)
        let r = run("a", vec![glyph]);
        let mut out = Vec::new();
        build_glyphs(&r, 10.0, 100, false, false, &mut out);
        assert!((out[0].y_offset(10.0) - 3.0).abs() < 1e-5);
    }

    #[test]
    fn invalid_glyphs_are_repaired_or_dropped() {
        let r = run(
            "abc",
            vec![
                g(500, 0.0, 5.0, (0, 1)),
                g(0, f32::NAN, f32::INFINITY, (1, 2)),
                g(12, 10.0, 5.0, (2, 3)),
            ],
        );
        let mut out = Vec::new();
        build_glyphs(&r, 10.0, 100, false, false, &mut out);
        assert_eq!(out.len(), 3);
        assert_eq!(
            out[0].glyph_id(),
            GlyphId::new(0),
            "out-of-font gid -> notdef"
        );
        assert_eq!(out[1].x_advance(10.0), 0.0);
        assert_eq!(out[1].x_offset(10.0), 0.0);
        // PDF/A: notdef glyphs are dropped, the remaining glyph keeps its position.
        build_glyphs(&r, 10.0, 100, true, false, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].glyph_id(), GlyphId::new(12));
        assert!((out[0].x_offset(10.0) - 10.0).abs() < 1e-5);
        assert_eq!(out[0].text_range(), 2..3);
    }

    #[test]
    fn wave_covers_the_line_and_alternates() {
        let segs = wave_segments((0.0, 10.0), (1.0, 0.0), 10.0, 0.5).unwrap();
        // half period 1.5 pt -> ceil(10 / 1.5) = 7 segments, the last one partial.
        assert_eq!(segs.len(), 7);
        assert!((segs.last().unwrap().1.0 - 10.0).abs() < 1e-4);
        assert!(segs.iter().all(|(_, e)| (e.1 - 10.0).abs() < 1e-6));
        assert!(segs[0].0.1 < 10.0, "first half wave goes up");
        assert!(segs[1].0.1 > 10.0);
        // Vertical line: offsets are horizontal.
        let v = wave_segments((5.0, 0.0), (0.0, 1.0), 3.0, 1.0).unwrap();
        assert!(v.iter().all(|(_, e)| (e.0 - 5.0).abs() < 1e-6));
        assert!(v.iter().any(|(c, _)| (c.0 - 5.0).abs() > 0.5));
        assert!(wave_segments((0.0, 0.0), (1.0, 0.0), 1.0e9, 0.5).is_none());
    }

    #[test]
    fn rect_normalisation() {
        assert_eq!(
            normalized(&Rect::new(10.0, 10.0, -5.0, 4.0)),
            Some((5.0, 10.0, 5.0, 4.0))
        );
        assert_eq!(normalized(&Rect::new(10.0, 10.0, 0.0, 4.0)), None);
        assert_eq!(normalized(&Rect::new(f32::NAN, 10.0, 1.0, 4.0)), None);
        assert_eq!(normalized(&Rect::new(1.0e7, 10.0, 1.0, 4.0)), None);
    }

    #[test]
    fn rgb_unpacking() {
        assert_eq!(color(0x2E64E6), rgb::Color::new(0x2E, 0x64, 0xE6));
    }
}
