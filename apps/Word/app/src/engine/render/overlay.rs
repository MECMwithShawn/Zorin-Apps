//! Overlays drawn over (or between the layers of) a page: selection, caret, proofing
//! squiggles, find highlights, the page background and the header/footer frame.
//!
//! All take page coordinates in points plus the page's top-left `origin` (logical points)
//! and `px_per_pt`, and snap to device pixels like the page content.

use aw_layout::{CaretGeom, Page, Rect as LRect};
use eframe::egui::{
    self, Color32, CornerRadius, FontId, Mesh, Painter, Pos2, Rect, Shadow, Shape, Stroke, pos2,
    vec2,
};

use super::scene::{DARK_PAGE_COLOR, PAGE_COLOR, PX_PER_PT_100};

/// Word's selection colour (#C6DBF4), drawn opaque between the page's fill and text layers.
pub const SELECTION_COLOR: Color32 = Color32::from_rgb(0xC6, 0xDB, 0xF4);
/// The same selection drawn *over* text: premultiplied so that over white it gives exactly
/// #C6DBF4 and black text stays nearly black (0, 21, 46) — a multiply-like tint.
pub const SELECTION_TINT: Color32 = Color32::from_rgba_premultiplied(0, 21, 46, 57);
/// Selection on a dark page (under light text).
pub const SELECTION_COLOR_DARK: Color32 = Color32::from_rgb(0x2E, 0x4C, 0x78);
/// Find results on a dark page.
pub const FIND_COLOR_DARK: Color32 = Color32::from_rgb(0x6E, 0x66, 0x00);
pub const FIND_CURRENT_COLOR_DARK: Color32 = Color32::from_rgb(0x8A, 0x55, 0x00);
/// Spelling squiggle red.
pub const SPELLING_COLOR: Color32 = Color32::from_rgb(0xE8, 0x11, 0x23);
/// Grammar double underline blue.
pub const GRAMMAR_COLOR: Color32 = Color32::from_rgb(0x2B, 0x57, 0xD6);
/// Find results (Navigation pane "highlight all").
pub const FIND_COLOR: Color32 = Color32::from_rgb(0xFF, 0xF1, 0x00);
/// The current find result.
pub const FIND_CURRENT_COLOR: Color32 = Color32::from_rgb(0xFF, 0xB9, 0x00);
/// Header/footer separator and tab outline.
pub const HEADER_FOOTER_LINE: Color32 = Color32::from_rgb(0x55, 0x82, 0xD0);
/// Header/footer tab fill and text.
pub const HEADER_FOOTER_TAB: Color32 = Color32::from_rgb(0xDD, 0xE7, 0xF6);
pub const HEADER_FOOTER_TEXT: Color32 = Color32::from_rgb(0x2B, 0x3A, 0x55);

/// Round to the device pixel grid.
#[inline]
pub(crate) fn snap(v: f32, ppp: f32) -> f32 {
    (v * ppp).round() / ppp
}

pub(crate) fn snap_pos(p: Pos2, ppp: f32) -> Pos2 {
    pos2(snap(p.x, ppp), snap(p.y, ppp))
}

fn valid(v: f32) -> bool {
    v.is_finite() && v.abs() < 1.0e7
}

/// A page rectangle (points) on screen, snapped (`None` when empty or invalid).
pub(crate) fn page_rect(r: &LRect, origin: Pos2, px_per_pt: f32, ppp: f32) -> Option<Rect> {
    let x0 = origin.x + r.x * px_per_pt;
    let y0 = origin.y + r.y * px_per_pt;
    let x1 = origin.x + (r.x + r.w) * px_per_pt;
    let y1 = origin.y + (r.y + r.h) * px_per_pt;
    if !(valid(x0) && valid(y0) && valid(x1) && valid(y1)) {
        return None;
    }
    let (x0, x1) = (x0.min(x1), x0.max(x1));
    let (y0, y1) = (y0.min(y1), y0.max(y1));
    let px = 1.0 / ppp;
    let (sx0, sy0) = (snap(x0, ppp), snap(y0, ppp));
    let sx1 = snap(x1, ppp).max(sx0 + px);
    let sy1 = snap(y1, ppp).max(sy0 + px);
    (x1 - x0 > 0.01 && y1 - y0 > 0.01).then(|| Rect::from_min_max(pos2(sx0, sy0), pos2(sx1, sy1)))
}

/// Zoom factor (1.0 at 100 %) times device pixels per point: device px per 100 % px.
fn unit(px_per_pt: f32, ppp: f32) -> f32 {
    px_per_pt / PX_PER_PT_100 * ppp
}

/// White page + Word-like soft shadow (offset ~1 px, blur ~5 px, ~25 % black).
pub(crate) fn page_background(painter: &Painter, rect: Rect, dark_page: bool) {
    let ppp = painter.pixels_per_point();
    if !(rect.is_finite() && rect.is_positive() && ppp > 0.0) {
        return;
    }
    let r = Rect::from_min_max(snap_pos(rect.min, ppp), snap_pos(rect.max, ppp));
    let soft = Shadow {
        offset: [0, 1],
        blur: 6,
        spread: 0,
        color: Color32::from_black_alpha(52),
    };
    let edge = Shadow {
        offset: [0, 0],
        blur: 2,
        spread: 0,
        color: Color32::from_black_alpha(30),
    };
    painter.add(soft.as_shape(r, CornerRadius::ZERO));
    painter.add(edge.as_shape(r, CornerRadius::ZERO));
    let fill = if dark_page {
        DARK_PAGE_COLOR
    } else {
        PAGE_COLOR
    };
    painter.rect_filled(r, 0.0, fill);
}

/// Caret: 1 device px wide at 100 %, growing with zoom to at most 2 device px.
pub(crate) fn caret_rect(
    caret: &CaretGeom,
    origin: Pos2,
    px_per_pt: f32,
    ppp: f32,
) -> Option<Rect> {
    let x = origin.x + caret.x * px_per_pt;
    let top = origin.y + caret.top * px_per_pt;
    let bottom = origin.y + (caret.top + caret.height.max(0.0)) * px_per_pt;
    if !(valid(x) && valid(top) && valid(bottom)) {
        return None;
    }
    let w_dev = unit(px_per_pt, ppp).round().clamp(1.0, 2.0);
    let xd = (x * ppp).round();
    let (td, bd) = ((top * ppp).round(), (bottom * ppp).round());
    let bd = bd.max(td + 1.0);
    Some(Rect::from_min_max(
        pos2(xd / ppp, td / ppp),
        pos2((xd + w_dev) / ppp, bd / ppp),
    ))
}

/// Spelling squiggle: a triangle wave 3 device px tall with a 4 px period at 100 %
/// (Word's pattern), crisp pixel squares up to 150 %, an anti-aliased zigzag above.
pub(crate) fn squiggle_shape(
    x0: f32,
    x1: f32,
    baseline: f32,
    origin: Pos2,
    px_per_pt: f32,
    ppp: f32,
    color: Color32,
) -> Option<Shape> {
    let (a, b) = (x0.min(x1), x0.max(x1));
    let left = (origin.x + a * px_per_pt) * ppp;
    let right = (origin.x + b * px_per_pt) * ppp;
    let base = (origin.y + baseline * px_per_pt) * ppp;
    if !(valid(left) && valid(right) && valid(base)) || right - left < 0.5 {
        return None;
    }
    let u = unit(px_per_pt, ppp).max(1.0);
    let inv = 1.0 / ppp;
    // Top of the wave about 1.5 px below the baseline at 100 % (clear of the descenders'
    // feet in Word's default fonts, above the next line).
    let top = (base + 1.5 * u).round();
    if (right - left) / u > 50_000.0 {
        return None;
    }
    if u < 1.5 {
        let u = u.round().max(1.0);
        let mut mesh = Mesh::default();
        let rows = [2.0, 1.0, 0.0, 1.0];
        let mut x = left.round();
        let mut i = 0usize;
        while x + u <= right.round() + 0.5 {
            let y = top + rows[i % 4] * u;
            mesh.add_colored_rect(
                Rect::from_min_max(pos2(x * inv, y * inv), pos2((x + u) * inv, (y + u) * inv)),
                color,
            );
            x += u;
            i += 1;
        }
        return Some(Shape::mesh(mesh));
    }
    let half = 2.0 * u;
    let mut pts = Vec::new();
    let mut x = left;
    let mut up = false;
    while x < right {
        let y = if up { top + 0.5 * u } else { top + 2.5 * u };
        pts.push(pos2(x * inv, y * inv));
        x += half;
        up = !up;
    }
    let y = if up { top + 0.5 * u } else { top + 2.5 * u };
    pts.push(pos2(right * inv, y * inv));
    Some(Shape::line(pts, Stroke::new(u * inv, color)))
}

/// Grammar: Word's blue double underline (two 1 px lines, 1 px apart, at 100 %).
pub(crate) fn grammar_shapes(
    x0: f32,
    x1: f32,
    baseline: f32,
    origin: Pos2,
    px_per_pt: f32,
    ppp: f32,
    color: Color32,
) -> Vec<Shape> {
    let (a, b) = (x0.min(x1), x0.max(x1));
    let left = ((origin.x + a * px_per_pt) * ppp).round();
    let right = ((origin.x + b * px_per_pt) * ppp).round();
    let base = (origin.y + baseline * px_per_pt) * ppp;
    if !(valid(left) && valid(right) && valid(base)) || right <= left {
        return Vec::new();
    }
    let u = unit(px_per_pt, ppp).round().max(1.0);
    let inv = 1.0 / ppp;
    let top = (base + 1.5 * u).round();
    [top, top + 2.0 * u]
        .into_iter()
        .map(|y| {
            Shape::rect_filled(
                Rect::from_min_max(pos2(left * inv, y * inv), pos2(right * inv, (y + u) * inv)),
                0.0,
                color,
            )
        })
        .collect()
}

/// Dashed boundary with the "Header"/"Footer" tab while editing a header or footer.
pub(crate) fn header_footer_frame(
    painter: &Painter,
    page: &Page,
    origin: Pos2,
    px_per_pt: f32,
    footer: bool,
    label: &str,
) {
    let ppp = painter.pixels_per_point();
    if !(ppp > 0.0 && px_per_pt.is_finite() && px_per_pt > 0.0) {
        return;
    }
    let o = snap_pos(origin, ppp);
    let y_pt = if footer {
        page.footer.y
    } else {
        page.header.bottom()
    };
    let y = o.y + y_pt * px_per_pt;
    let (x0, x1) = (o.x, o.x + page.width * px_per_pt);
    if !(valid(y) && valid(x0) && valid(x1)) || x1 <= x0 {
        return;
    }
    let px = 1.0 / ppp;
    // A 1 device px line on whole pixels.
    let yd = (y * ppp).round() / ppp;
    let dash = 4.0_f32.max(4.0 * px);
    let gap = 3.0_f32.max(3.0 * px);
    let mut mesh = Mesh::default();
    let mut x = x0;
    while x < x1 {
        let e = (x + dash).min(x1);
        mesh.add_colored_rect(
            Rect::from_min_max(
                pos2(snap(x, ppp), yd),
                pos2(snap(e, ppp).max(snap(x, ppp) + px), yd + px),
            ),
            HEADER_FOOTER_LINE,
        );
        x += dash + gap;
    }
    painter.add(Shape::mesh(mesh));
    if label.is_empty() {
        return;
    }
    let font = FontId::proportional(11.0);
    let galley = painter.layout_no_wrap(label.to_owned(), font, HEADER_FOOTER_TEXT);
    let pad = vec2(6.0, 2.0);
    let size = galley.size() + 2.0 * pad;
    let left = snap(o.x + page.body.x * px_per_pt, ppp);
    let tab = if footer {
        Rect::from_min_size(
            pos2(left, yd - snap(size.y, ppp)),
            vec2(snap(size.x, ppp), snap(size.y, ppp)),
        )
    } else {
        Rect::from_min_size(
            pos2(left, yd + px),
            vec2(snap(size.x, ppp), snap(size.y, ppp)),
        )
    };
    painter.rect_filled(tab, CornerRadius::same(2), HEADER_FOOTER_TAB);
    painter.rect_stroke(
        tab,
        CornerRadius::same(2),
        Stroke::new(px, HEADER_FOOTER_LINE),
        egui::StrokeKind::Inside,
    );
    painter.galley(snap_pos(tab.min + pad, ppp), galley, HEADER_FOOTER_TEXT);
}

#[cfg(test)]
mod tests {
    use super::*;
    use aw_layout::LineIdx;

    #[test]
    fn caret_width_scales_with_zoom_up_to_two_pixels() {
        let c = CaretGeom {
            page: 0,
            x: 72.3,
            top: 100.0,
            height: 14.0,
            line: LineIdx { page: 0, line: 0 },
        };
        let w = |px_per_pt: f32, ppp: f32| {
            let r = caret_rect(&c, pos2(10.0, 10.0), px_per_pt, ppp).unwrap();
            (r.width() * ppp).round()
        };
        assert_eq!(w(PX_PER_PT_100, 1.0), 1.0);
        assert_eq!(w(PX_PER_PT_100 * 2.0, 1.0), 2.0);
        assert_eq!(w(PX_PER_PT_100 * 5.0, 1.0), 2.0);
        assert_eq!(w(PX_PER_PT_100 * 0.5, 1.0), 1.0);
        assert_eq!(w(PX_PER_PT_100, 2.0), 2.0);
        // x snapped to device pixels.
        let r = caret_rect(&c, pos2(10.0, 10.0), PX_PER_PT_100, 1.25).unwrap();
        let xd = r.min.x * 1.25;
        assert!((xd - xd.round()).abs() < 1e-3);
        let bad = CaretGeom { x: f32::NAN, ..c };
        assert!(caret_rect(&bad, Pos2::ZERO, 1.0, 1.0).is_none());
    }

    #[test]
    fn page_rects_snap_and_reject_garbage() {
        let r = page_rect(&LRect::new(10.0, 20.0, 30.0, 0.5), pos2(0.3, 0.0), 1.0, 1.0).unwrap();
        assert_eq!(r, Rect::from_min_max(pos2(10.0, 20.0), pos2(40.0, 21.0)));
        assert!(
            page_rect(
                &LRect::new(f32::INFINITY, 0.0, 1.0, 1.0),
                Pos2::ZERO,
                1.0,
                1.0
            )
            .is_none()
        );
        assert!(page_rect(&LRect::new(0.0, 0.0, 0.0, 1.0), Pos2::ZERO, 1.0, 1.0).is_none());
        // Negative sizes are normalised.
        assert!(page_rect(&LRect::new(10.0, 10.0, -5.0, -5.0), Pos2::ZERO, 1.0, 1.0).is_some());
    }

    #[test]
    fn squiggle_is_word_sized_at_100_percent() {
        let s = squiggle_shape(
            0.0,
            30.0,
            50.0,
            Pos2::ZERO,
            PX_PER_PT_100,
            1.0,
            SPELLING_COLOR,
        )
        .unwrap();
        let Shape::Mesh(m) = s else {
            panic!("pixel squiggle at 100 %");
        };
        let b = m.calc_bounds();
        assert_eq!(b.height(), 3.0);
        assert!(b.min.y > 50.0 * PX_PER_PT_100);
        // Zoomed: anti-aliased path.
        let z = squiggle_shape(
            0.0,
            30.0,
            50.0,
            Pos2::ZERO,
            PX_PER_PT_100 * 3.0,
            1.0,
            SPELLING_COLOR,
        );
        assert!(matches!(z, Some(Shape::Path(_))));
        assert!(squiggle_shape(0.0, 0.0, 50.0, Pos2::ZERO, 1.0, 1.0, SPELLING_COLOR).is_none());
        assert!(squiggle_shape(0.0, 1e30, 50.0, Pos2::ZERO, 1.0, 1.0, SPELLING_COLOR).is_none());
    }

    #[test]
    fn selection_tint_is_the_word_colour_over_white() {
        let over_white =
            |c: u8| c + ((255.0 * (255 - SELECTION_TINT.a()) as f32 / 255.0).round() as u8);
        assert_eq!(over_white(SELECTION_TINT.r()), SELECTION_COLOR.r());
        assert_eq!(over_white(SELECTION_TINT.g()), SELECTION_COLOR.g());
        assert_eq!(over_white(SELECTION_TINT.b()), SELECTION_COLOR.b());
    }
}
