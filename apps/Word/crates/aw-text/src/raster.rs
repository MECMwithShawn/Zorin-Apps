//! Glyph coverage masks: skrifa unhinted outlines filled with vello_cpu (the technique epaint
//! 0.36 uses internally; research/rust-stack.md §2.8).

use std::panic::{AssertUnwindSafe, catch_unwind};

use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{GlyphId, MetadataProvider};
use vello_cpu::kurbo::{self, Affine, BezPath, Shape, Stroke};
use vello_cpu::peniko::Fill;

use crate::face::LoadedFace;
use crate::{GlyphBitmap, SYNTHETIC_BOLD_STROKE_EM, SYNTHETIC_ITALIC_SKEW};

/// Largest bitmap side we render (vello_cpu sizes are u16; anything this big is a bug or an
/// absurd zoom and would cost hundreds of MB).
const MAX_SIDE: f64 = 4096.0;

/// Pen that flips y (font y-up -> bitmap y-down) and shifts x by the subpixel offset.
struct FlipPen<'a> {
    path: &'a mut BezPath,
    dx: f64,
}

impl FlipPen<'_> {
    fn pt(&self, x: f32, y: f32) -> (f64, f64) {
        (f64::from(x) + self.dx, -f64::from(y))
    }
}

impl OutlinePen for FlipPen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = self.pt(x, y);
        self.path.move_to(p);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.pt(x, y);
        self.path.line_to(p);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (c, p) = (self.pt(cx0, cy0), self.pt(x, y));
        self.path.quad_to(c, p);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (c0, c1, p) = (self.pt(cx0, cy0), self.pt(cx1, cy1), self.pt(x, y));
        self.path.curve_to(c0, c1, p);
    }

    fn close(&mut self) {
        self.path.close_path();
    }
}

/// Render glyph `gid` of `face` at `ppem` pixels per em with the outline shifted right by
/// `subpixel_x` pixels. `None` for empty glyphs, missing outlines and absurd sizes.
pub(crate) fn rasterize(
    face: &LoadedFace,
    gid: u16,
    ppem: f32,
    subpixel_x: f32,
    synthetic_bold: bool,
    synthetic_italic: bool,
) -> Option<GlyphBitmap> {
    if !(ppem.is_finite() && ppem > 0.0) {
        return None;
    }
    catch_unwind(AssertUnwindSafe(|| {
        render(
            face,
            gid,
            ppem,
            subpixel_x,
            synthetic_bold,
            synthetic_italic,
        )
    }))
    .ok()
    .flatten()
}

fn render(
    face: &LoadedFace,
    gid: u16,
    ppem: f32,
    subpixel_x: f32,
    synthetic_bold: bool,
    synthetic_italic: bool,
) -> Option<GlyphBitmap> {
    let font = face.font_ref()?;
    let outlines = font.outline_glyphs();
    let glyph = outlines.get(GlyphId::new(u32::from(gid)))?;
    let mut path = BezPath::new();
    let settings = DrawSettings::unhinted(Size::new(ppem), LocationRef::default());
    glyph
        .draw(
            settings,
            &mut FlipPen {
                path: &mut path,
                dx: f64::from(subpixel_x),
            },
        )
        .ok()?;
    if path.elements().is_empty() {
        return None;
    }
    if synthetic_italic {
        // Shear about the baseline: x' = x - skew * y with y down, so points above the
        // baseline move right. The subpixel shift is a pure x offset and survives unchanged.
        let skew = f64::from(SYNTHETIC_ITALIC_SKEW);
        path.apply_affine(Affine::new([1.0, 0.0, -skew, 1.0, 0.0, 0.0]));
    }
    let stroke_width = if synthetic_bold {
        (f64::from(ppem) * f64::from(SYNTHETIC_BOLD_STROKE_EM)).max(0.5)
    } else {
        0.0
    };
    let bounds = path
        .bounding_box()
        .inflate(stroke_width / 2.0, stroke_width / 2.0)
        .expand();
    let (w, h) = (bounds.width(), bounds.height());
    if !(w >= 1.0 && h >= 1.0 && w <= MAX_SIDE && h <= MAX_SIDE) {
        return None;
    }
    let (wu, hu) = (w as u16, h as u16);
    let mut ctx = vello_cpu::RenderContext::new(wu, hu);
    ctx.set_transform(Affine::translate((-bounds.x0, -bounds.y0)));
    ctx.set_fill_rule(Fill::NonZero);
    ctx.set_paint(vello_cpu::color::OpaqueColor::<vello_cpu::color::Srgb>::WHITE);
    ctx.fill_path(&path);
    if synthetic_bold {
        ctx.set_stroke(Stroke::new(stroke_width).with_join(kurbo::Join::Round));
        ctx.stroke_path(&path);
    }
    let mut pixmap = vello_cpu::Pixmap::new(wu, hu);
    ctx.render(&mut pixmap, &mut vello_cpu::Resources::new());
    let alpha: Vec<u8> = pixmap
        .data_as_u8_slice()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p[3])
        .collect();
    if alpha.iter().all(|&a| a == 0) {
        return None;
    }
    Some(GlyphBitmap {
        width: u32::from(wu),
        height: u32::from(hu),
        left: bounds.x0 as i32,
        top: -bounds.y0 as i32,
        alpha,
    })
}
