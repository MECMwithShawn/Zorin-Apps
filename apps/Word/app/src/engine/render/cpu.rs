//! CPU back end: rasterise a display list into RGBA pixels (QA renders, thumbnails).
//!
//! Glyph masks come from the same `FontSystem::rasterize` calls (same keys, same tone
//! curve) the atlas uses, and blending is done like egui's: premultiplied sRGB values,
//! `out = src + dst * (1 - src_alpha)`. So a CPU render matches the screen pixel for pixel
//! apart from the GPU's own rounding.

use aw_model::ImageStore;
use aw_text::FontSystem;
use eframe::egui::{Color32, Rect};
use vello_cpu::kurbo::{self, BezPath, Stroke};

use super::atlas::tone_lut;
use super::images::{classify, decode};
use super::scene::{self, GlyphPrim, Prim};
use super::shapes::ShapePrim;
use aw_layout::{StrokeCap, StrokeJoin};

/// Largest canvas side.
pub(crate) const MAX_CANVAS_SIDE: u32 = 16_384;
/// Largest canvas area (pixels).
pub(crate) const MAX_CANVAS_PIXELS: u64 = 120_000_000;

#[inline]
fn mul(a: u8, b: u8) -> u8 {
    ((u32::from(a) * u32::from(b) + 127) / 255) as u8
}

/// An RGBA canvas (premultiplied; opaque once the background is filled).
pub(crate) struct Canvas {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Canvas {
    pub(crate) fn new(width: u32, height: u32, background: Color32) -> Self {
        let n = width as usize * height as usize;
        let mut rgba = Vec::with_capacity(n * 4);
        for _ in 0..n {
            rgba.extend_from_slice(&background.to_array());
        }
        Self {
            width,
            height,
            rgba,
        }
    }

    /// Blend premultiplied `c` scaled by coverage `cov` onto pixel (x, y).
    #[inline]
    fn blend(&mut self, x: i64, y: i64, c: Color32, cov: u8) {
        if x < 0 || y < 0 || x >= i64::from(self.width) || y >= i64::from(self.height) || cov == 0 {
            return;
        }
        let i = (y as usize * self.width as usize + x as usize) * 4;
        let [r, g, b, a] = c.to_array();
        let (r, g, b, a) = if cov == 255 {
            (r, g, b, a)
        } else {
            (mul(r, cov), mul(g, cov), mul(b, cov), mul(a, cov))
        };
        let inv = 255 - a;
        let d = &mut self.rgba[i..i + 4];
        d[0] = r.saturating_add(mul(d[0], inv));
        d[1] = g.saturating_add(mul(d[1], inv));
        d[2] = b.saturating_add(mul(d[2], inv));
        d[3] = a.saturating_add(mul(d[3], inv));
    }

    /// Fill a rectangle in device px (fractional edges get partial coverage).
    pub(crate) fn rect(&mut self, r: Rect, c: Color32) {
        let x0 = r.min.x.max(0.0);
        let y0 = r.min.y.max(0.0);
        let x1 = r.max.x.min(self.width as f32);
        let y1 = r.max.y.min(self.height as f32);
        if !(x1 > x0 && y1 > y0) {
            return;
        }
        let cover = |lo: f32, hi: f32, p: f32| {
            ((hi.min(p + 1.0) - lo.max(p)).clamp(0.0, 1.0) * 255.0).round() as u8
        };
        for y in y0.floor() as i64..y1.ceil() as i64 {
            let cy = cover(y0, y1, y as f32);
            for x in x0.floor() as i64..x1.ceil() as i64 {
                let cx = cover(x0, x1, x as f32);
                self.blend(x, y, c, mul(cx, cy));
            }
        }
    }

    /// Blit a coverage mask with its top-left at (x0, y0), scaled by `scale`, sheared by
    /// `skew` about `baseline`.
    #[allow(clippy::too_many_arguments)]
    fn mask(
        &mut self,
        alpha: &[u8],
        w: u32,
        h: u32,
        x0: f32,
        y0: f32,
        scale: f32,
        skew: f32,
        baseline: f32,
        c: Color32,
    ) {
        if w == 0 || h == 0 || alpha.len() < (w * h) as usize {
            return;
        }
        if scale == 1.0 && skew == 0.0 && x0.fract() == 0.0 && y0.fract() == 0.0 {
            let (ox, oy) = (x0 as i64, y0 as i64);
            for row in 0..h {
                for col in 0..w {
                    let a = alpha[(row * w + col) as usize];
                    self.blend(ox + i64::from(col), oy + i64::from(row), c, a);
                }
            }
            return;
        }
        // General case: sample the mask bilinearly at each destination pixel centre.
        let dw = w as f32 * scale;
        let dh = h as f32 * scale;
        let shear_max = skew.abs() * (dh + (baseline - y0).abs());
        let bx0 = (x0 - shear_max).floor() as i64;
        let bx1 = (x0 + dw + shear_max).ceil() as i64;
        let by0 = y0.floor() as i64;
        let by1 = (y0 + dh).ceil() as i64;
        let sample = |u: f32, v: f32| -> f32 {
            let (u, v) = (u - 0.5, v - 0.5);
            let (iu, iv) = (u.floor(), v.floor());
            let (fu, fv) = (u - iu, v - iv);
            let at = |x: f32, y: f32| -> f32 {
                if x < 0.0 || y < 0.0 || x >= w as f32 || y >= h as f32 {
                    0.0
                } else {
                    f32::from(alpha[(y as u32 * w + x as u32) as usize])
                }
            };
            let top = at(iu, iv) * (1.0 - fu) + at(iu + 1.0, iv) * fu;
            let bottom = at(iu, iv + 1.0) * (1.0 - fu) + at(iu + 1.0, iv + 1.0) * fu;
            top * (1.0 - fv) + bottom * fv
        };
        for y in by0.max(0)..by1.min(i64::from(self.height)) {
            let py = y as f32 + 0.5;
            let shift = skew * (baseline - py);
            for x in bx0.max(0)..bx1.min(i64::from(self.width)) {
                let px = x as f32 + 0.5 - shift;
                let a = sample((px - x0) / scale, (py - y0) / scale);
                self.blend(x, y, c, a.round().clamp(0.0, 255.0) as u8);
            }
        }
    }

    /// Stroke a polyline (anti-aliased, butt caps, round joins) via vello_cpu.
    pub(crate) fn path(&mut self, points: &[[f32; 2]], width: f32, c: Color32) {
        if points.len() < 2 || !(width.is_finite() && width > 0.0) {
            return;
        }
        let pad = width + 2.0;
        let (mut lx, mut ly, mut hx, mut hy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in points {
            if !(p[0].is_finite() && p[1].is_finite()) {
                return;
            }
            lx = lx.min(p[0]);
            ly = ly.min(p[1]);
            hx = hx.max(p[0]);
            hy = hy.max(p[1]);
        }
        let x0 = ((lx - pad).floor()).max(0.0);
        let y0 = ((ly - pad).floor()).max(0.0);
        let x1 = ((hx + pad).ceil()).min(self.width as f32);
        let y1 = ((hy + pad).ceil()).min(self.height as f32);
        if !(x1 > x0 && y1 > y0) || x1 - x0 > 8192.0 || y1 - y0 > 8192.0 {
            return;
        }
        let (bw, bh) = ((x1 - x0) as u16, (y1 - y0) as u16);
        let mut path = BezPath::new();
        path.move_to((f64::from(points[0][0] - x0), f64::from(points[0][1] - y0)));
        for p in &points[1..] {
            path.line_to((f64::from(p[0] - x0), f64::from(p[1] - y0)));
        }
        let mut ctx = vello_cpu::RenderContext::new(bw, bh);
        ctx.set_paint(vello_cpu::color::OpaqueColor::<vello_cpu::color::Srgb>::WHITE);
        ctx.set_stroke(
            Stroke::new(f64::from(width))
                .with_caps(kurbo::Cap::Butt)
                .with_join(kurbo::Join::Round),
        );
        ctx.stroke_path(&path);
        let mut pixmap = vello_cpu::Pixmap::new(bw, bh);
        ctx.render(&mut pixmap, &mut vello_cpu::Resources::new());
        let data = pixmap.data_as_u8_slice();
        let (ox, oy) = (x0 as i64, y0 as i64);
        for row in 0..i64::from(bh) {
            for col in 0..i64::from(bw) {
                let a = data[((row * i64::from(bw) + col) * 4 + 3) as usize];
                self.blend(ox + col, oy + row, c, a);
            }
        }
    }

    /// Draw straight-alpha RGBA scaled into `r` (bilinear), only inside `clip` if set.
    fn image(&mut self, r: Rect, rgba: &[u8], w: u32, h: u32, clip: Option<Rect>) {
        if w == 0 || h == 0 || rgba.len() < (w * h * 4) as usize {
            return;
        }
        let (rw, rh) = (r.width(), r.height());
        if !(rw > 0.0 && rh > 0.0) {
            return;
        }
        let px = |x: u32, y: u32| -> [f32; 4] {
            let i = ((y.min(h - 1) * w + x.min(w - 1)) * 4) as usize;
            let a = f32::from(rgba[i + 3]) / 255.0;
            // Premultiply.
            [
                f32::from(rgba[i]) * a,
                f32::from(rgba[i + 1]) * a,
                f32::from(rgba[i + 2]) * a,
                f32::from(rgba[i + 3]),
            ]
        };
        let vis = clip.map_or(r, |c| r.intersect(c));
        if !vis.is_positive() {
            return;
        }
        let y_lo = vis.min.y.floor().max(0.0) as i64;
        let y_hi = (vis.max.y.ceil() as i64).min(i64::from(self.height));
        let x_lo = vis.min.x.floor().max(0.0) as i64;
        let x_hi = (vis.max.x.ceil() as i64).min(i64::from(self.width));
        for y in y_lo..y_hi {
            let v = ((y as f32 + 0.5 - r.min.y) / rh * h as f32 - 0.5).clamp(0.0, h as f32 - 1.0);
            let (iv, fv) = (v.floor() as u32, v.fract());
            for x in x_lo..x_hi {
                let u =
                    ((x as f32 + 0.5 - r.min.x) / rw * w as f32 - 0.5).clamp(0.0, w as f32 - 1.0);
                let (iu, fu) = (u.floor() as u32, u.fract());
                let (a, b, c, d) = (
                    px(iu, iv),
                    px(iu + 1, iv),
                    px(iu, iv + 1),
                    px(iu + 1, iv + 1),
                );
                let mut out = [0u8; 4];
                for k in 0..4 {
                    let top = a[k] * (1.0 - fu) + b[k] * fu;
                    let bottom = c[k] * (1.0 - fu) + d[k] * fu;
                    out[k] = (top * (1.0 - fv) + bottom * fv).round().clamp(0.0, 255.0) as u8;
                }
                let color = Color32::from_rgba_premultiplied(out[0], out[1], out[2], out[3]);
                self.blend(x, y, color, 255);
            }
        }
    }

    /// Fill and stroke a vector shape (anti-aliased) via vello_cpu.
    pub(crate) fn shape(&mut self, s: &ShapePrim) {
        let b = s.bounds();
        if !b.is_positive() {
            return;
        }
        let x0 = b.min.x.floor().max(0.0);
        let y0 = b.min.y.floor().max(0.0);
        let x1 = b.max.x.ceil().min(self.width as f32);
        let y1 = b.max.y.ceil().min(self.height as f32);
        if !(x1 > x0 && y1 > y0) || x1 - x0 > 8192.0 || y1 - y0 > 8192.0 {
            return;
        }
        let (bw, bh) = ((x1 - x0) as u16, (y1 - y0) as u16);
        let path = |closed_only: bool| {
            let mut path = BezPath::new();
            for c in &s.contours {
                if closed_only && c.points.len() < 3 {
                    continue;
                }
                let mut pts = c.points.iter();
                let Some(first) = pts.next() else {
                    continue;
                };
                path.move_to((f64::from(first[0] - x0), f64::from(first[1] - y0)));
                for p in pts {
                    path.line_to((f64::from(p[0] - x0), f64::from(p[1] - y0)));
                }
                if c.closed || closed_only {
                    path.close_path();
                }
            }
            path
        };
        let coverage =
            |this: &mut Self, draw: &dyn Fn(&mut vello_cpu::RenderContext), c: Color32| {
                let mut ctx = vello_cpu::RenderContext::new(bw, bh);
                ctx.set_paint(vello_cpu::color::OpaqueColor::<vello_cpu::color::Srgb>::WHITE);
                draw(&mut ctx);
                let mut pixmap = vello_cpu::Pixmap::new(bw, bh);
                ctx.render(&mut pixmap, &mut vello_cpu::Resources::new());
                let data = pixmap.data_as_u8_slice();
                let (ox, oy) = (x0 as i64, y0 as i64);
                for row in 0..i64::from(bh) {
                    for col in 0..i64::from(bw) {
                        let a = data[((row * i64::from(bw) + col) * 4 + 3) as usize];
                        this.blend(ox + col, oy + row, c, a);
                    }
                }
            };
        if let Some(fill) = s.fill {
            let p = path(true);
            let rule = if s.even_odd {
                vello_cpu::peniko::Fill::EvenOdd
            } else {
                vello_cpu::peniko::Fill::NonZero
            };
            coverage(
                self,
                &|ctx| {
                    ctx.set_fill_rule(rule);
                    ctx.fill_path(&p);
                },
                fill,
            );
        }
        if let Some(st) = &s.stroke {
            let p = path(false);
            let mut stroke = Stroke::new(f64::from(st.width.max(1.0)))
                .with_caps(match st.cap {
                    StrokeCap::Butt => kurbo::Cap::Butt,
                    StrokeCap::Round => kurbo::Cap::Round,
                    StrokeCap::Square => kurbo::Cap::Square,
                })
                .with_join(match st.join {
                    StrokeJoin::Miter => kurbo::Join::Miter,
                    StrokeJoin::Round => kurbo::Join::Round,
                    StrokeJoin::Bevel => kurbo::Join::Bevel,
                });
            if !st.dash.is_empty() {
                stroke = stroke.with_dashes(0.0, st.dash.iter().map(|d| f64::from(*d)));
            }
            coverage(
                self,
                &|ctx| {
                    ctx.set_stroke(stroke.clone());
                    ctx.stroke_path(&p);
                },
                st.color,
            );
        }
    }

    fn glyph(&mut self, fonts: &FontSystem, g: &GlyphPrim) {
        let k = &g.key;
        let Some(bm) = fonts.rasterize(k.face, k.gid, k.ppem(), k.subpixel()) else {
            return;
        };
        let lut = tone_lut(k.tone);
        let alpha: Vec<u8> = bm.alpha.iter().map(|&a| lut[a as usize]).collect();
        let x0 = g.x + bm.left as f32 * g.scale;
        let y0 = g.baseline - bm.top as f32 * g.scale;
        self.mask(
            &alpha, bm.width, bm.height, x0, y0, g.scale, g.skew, g.baseline, g.color,
        );
    }
}

/// Draw `prims` onto `canvas`. `unit` = device px per logical px at 100 % (placeholders).
pub(crate) fn draw(
    canvas: &mut Canvas,
    prims: &[Prim],
    fonts: &FontSystem,
    images: &ImageStore,
    unit: f32,
    dark: bool,
) {
    for p in prims {
        match p {
            Prim::Rect { rect, color } => canvas.rect(*rect, *color),
            Prim::Glyph(g) => canvas.glyph(fonts, g),
            Prim::Path {
                points,
                width,
                color,
            } => canvas.path(points, *width, *color),
            Prim::Image {
                rect,
                image,
                fade,
                clip,
            } => {
                let drawn = images.get(*image).and_then(|e| {
                    let format = classify(&e.bytes, &e.ext)?;
                    // Huge rectangles (heavily cropped pictures) decode no larger than
                    // the canvas allows.
                    let side = |v: f32| v.round().clamp(1.0, MAX_CANVAS_SIDE as f32) as u32;
                    let target = [side(rect.width()), side(rect.height())];
                    decode(&e.bytes, format, target).ok()
                });
                let shown = clip.map_or(*rect, |c| rect.intersect(c));
                match drawn {
                    Some(d) => canvas.image(*rect, &d.rgba, d.width, d.height, *clip),
                    None if shown.is_positive() => {
                        let mut ph = Vec::new();
                        scene::image_placeholder(shown, unit, dark, &mut ph);
                        draw(canvas, &ph, fonts, images, unit, dark);
                    }
                    None => {}
                }
                if let Some(f) = fade
                    && shown.is_positive()
                {
                    canvas.rect(shown, *f);
                }
            }
            Prim::Shape(shape) => canvas.shape(shape),
        }
    }
}

/// Clamp a requested canvas size; `None` when it cannot be drawn.
pub(crate) fn canvas_size(w: f32, h: f32) -> Option<(u32, u32)> {
    if !(w.is_finite() && h.is_finite() && w >= 0.5 && h >= 0.5) {
        return None;
    }
    let (w, h) = (w.round().max(1.0), h.round().max(1.0));
    if w > MAX_CANVAS_SIDE as f32 || h > MAX_CANVAS_SIDE as f32 {
        return None;
    }
    let (w, h) = (w as u32, h as u32);
    (u64::from(w) * u64::from(h) <= MAX_CANVAS_PIXELS).then_some((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn rect_blends_premultiplied_like_egui() {
        let mut c = Canvas::new(4, 1, Color32::WHITE);
        c.rect(
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::BLACK,
        );
        // Half coverage on pixel 1.
        c.rect(
            Rect::from_min_max(pos2(1.5, 0.0), pos2(2.0, 1.0)),
            Color32::BLACK,
        );
        // Translucent premultiplied colour on pixel 3.
        c.rect(
            Rect::from_min_max(pos2(3.0, 0.0), pos2(4.0, 1.0)),
            Color32::from_rgba_premultiplied(0, 21, 46, 57),
        );
        assert_eq!(&c.rgba[0..4], &[0, 0, 0, 255]);
        assert_eq!(c.rgba[4], 127);
        assert_eq!(&c.rgba[8..12], &[255, 255, 255, 255]);
        assert_eq!(
            &c.rgba[12..15],
            &[198, 219, 244],
            "selection tint over white = #C6DBF4"
        );
    }

    #[test]
    fn path_and_images_do_not_panic_on_edges() {
        let mut c = Canvas::new(8, 8, Color32::WHITE);
        c.path(&[[-50.0, -50.0], [100.0, 100.0]], 1.0, Color32::RED);
        c.path(&[[f32::NAN, 0.0], [1.0, 1.0]], 1.0, Color32::RED);
        c.path(&[[0.0, 0.0]], 1.0, Color32::RED);
        c.image(
            Rect::from_min_max(pos2(-4.0, -4.0), pos2(20.0, 20.0)),
            &[255, 0, 0, 255],
            1,
            1,
            None,
        );
        assert_eq!(&c.rgba[0..4], &[255, 0, 0, 255]);
        c.image(Rect::NOTHING, &[], 0, 0, None);
        c.mask(&[255; 4], 2, 2, 7.5, 7.5, 3.0, 0.21, 9.0, Color32::BLACK);
    }

    #[test]
    fn canvas_size_limits() {
        assert_eq!(canvas_size(816.0, 1056.0), Some((816, 1056)));
        assert_eq!(canvas_size(0.1, 10.0), None);
        assert_eq!(canvas_size(f32::NAN, 10.0), None);
        assert_eq!(canvas_size(20_000.0, 10.0), None);
        assert_eq!(canvas_size(16_000.0, 16_000.0), None);
    }
}
