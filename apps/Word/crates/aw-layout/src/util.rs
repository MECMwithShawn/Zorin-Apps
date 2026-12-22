//! Small shared helpers: unit conversion, colours, borders, float hygiene.

use aw_model::{Border, Document, Rgb, Twips};

use crate::{Item, LineStyle};

/// Tolerance for "fits" comparisons (points).
pub(crate) const EPS: f32 = 0.01;

/// Largest page/column dimension we accept from a file (points, about 2.8 m). Values beyond
/// this come from malformed documents and are clamped so arithmetic stays finite.
pub(crate) const MAX_EXTENT: f32 = 8000.0;

/// Pale yellow behind commented text (research/GAPS.md §2.12: no balloons in P0).
pub(crate) const COMMENT_FILL: Rgb = 0xFFF2B3;

/// Red change bar for tracked changes (Simple Markup).
pub(crate) const CHANGE_BAR: Rgb = 0xC00000;

/// Twips to points, clamped to a sane magnitude.
#[inline]
pub(crate) fn tw(t: Twips) -> f32 {
    clamp_len(t as f32 / 20.0)
}

/// Clamp a length to `[-MAX_EXTENT, MAX_EXTENT]`, mapping NaN to 0.
#[inline]
pub(crate) fn clamp_len(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(-MAX_EXTENT, MAX_EXTENT)
    } else {
        0.0
    }
}

/// A non-negative finite length.
#[inline]
pub(crate) fn pos_len(v: f32) -> f32 {
    clamp_len(v).max(0.0)
}

/// Relative luminance (0 = black, 1 = white) of an RGB colour.
pub(crate) fn luminance(rgb: Rgb) -> f32 {
    let lin = |c: u32| {
        let c = c as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin((rgb >> 16) & 0xFF) + 0.7152 * lin((rgb >> 8) & 0xFF) + 0.0722 * lin(rgb & 0xFF)
}

/// Word's `auto` text colour: black, or white on dark shading.
pub(crate) fn auto_color(bg: Option<Rgb>) -> Rgb {
    match bg {
        Some(bg) if luminance(bg) < 0.18 => 0xFFFFFF,
        _ => 0x000000,
    }
}

/// A border edge ready to draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Edge {
    /// Total stroke width in points (for `double`, both strokes and the gap).
    pub width: f32,
    pub color: Rgb,
    pub style: LineStyle,
    /// Two parallel strokes (`double` and its variants).
    pub double: bool,
    /// Distance from text in points (`w:space`), used by paragraph borders.
    pub space: f32,
}

impl Edge {
    /// Resolve a model border; `None` for `nil`/`none`/zero-width borders.
    pub(crate) fn from_border(doc: &Document, b: &Border) -> Option<Edge> {
        if !b.is_visible() {
            return None;
        }
        let sz = (f32::from(b.size) / 8.0).clamp(0.25, 12.0);
        let style = b.style.as_str();
        let (line, double) = match style {
            "double"
            | "triple"
            | "thinThickSmallGap"
            | "thickThinSmallGap"
            | "thinThickMediumGap"
            | "thickThinMediumGap"
            | "thinThickLargeGap"
            | "thickThinLargeGap"
            | "thinThickThinSmallGap"
            | "thinThickThinMediumGap"
            | "thinThickThinLargeGap"
            | "doubleWave" => (LineStyle::Solid, true),
            "dotted" => (LineStyle::Dotted, false),
            "dashed" | "dashSmallGap" => (LineStyle::Dashed, false),
            "dotDash" | "dotDotDash" | "dashDotStroked" => (LineStyle::DashDot, false),
            "wave" => (LineStyle::Wavy, false),
            _ => (LineStyle::Solid, false),
        };
        let width = if double { sz * 3.0 } else { sz };
        Some(Edge {
            width,
            color: doc.color_rgb(&b.color).unwrap_or(0x000000),
            style: line,
            double,
            space: f32::from(b.space).min(31.0),
        })
    }

    /// Conflict resolution between two candidate edges: the heavier one wins (ties keep
    /// `self`).
    pub(crate) fn heavier(a: Option<Edge>, b: Option<Edge>) -> Option<Edge> {
        match (a, b) {
            (Some(a), Some(b)) => Some(if b.width > a.width { b } else { a }),
            (a, b) => a.or(b),
        }
    }
}

/// Push the strokes of a border edge running from (x0, y0) to (x1, y1); the edge is centred
/// on that line.
pub(crate) fn push_edge(items: &mut Vec<Item>, e: &Edge, x0: f32, y0: f32, x1: f32, y1: f32) {
    if e.double {
        let stroke = e.width / 3.0;
        let off = stroke;
        let horizontal = (y1 - y0).abs() < (x1 - x0).abs();
        let (dx, dy) = if horizontal { (0.0, off) } else { (off, 0.0) };
        for s in [-1.0f32, 1.0] {
            items.push(Item::Line {
                x0: x0 + dx * s,
                y0: y0 + dy * s,
                x1: x1 + dx * s,
                y1: y1 + dy * s,
                width: stroke,
                color: e.color,
                style: LineStyle::Solid,
            });
        }
    } else {
        items.push(Item::Line {
            x0,
            y0,
            x1,
            y1,
            width: e.width,
            color: e.color,
            style: e.style,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_color_contrast() {
        assert_eq!(auto_color(None), 0x000000);
        assert_eq!(auto_color(Some(0xFFFFFF)), 0x000000);
        assert_eq!(auto_color(Some(0xC1E4F5)), 0x000000);
        assert_eq!(auto_color(Some(0x000080)), 0xFFFFFF);
        assert_eq!(auto_color(Some(0x000000)), 0xFFFFFF);
    }

    #[test]
    fn clamps() {
        assert_eq!(clamp_len(f32::NAN), 0.0);
        assert_eq!(clamp_len(1e9), MAX_EXTENT);
        assert_eq!(pos_len(-5.0), 0.0);
        assert_eq!(tw(1440), 72.0);
        assert_eq!(tw(i32::MAX), MAX_EXTENT);
    }

    #[test]
    fn heavier_edge_wins() {
        let thin = Edge {
            width: 0.5,
            color: 0,
            style: LineStyle::Solid,
            double: false,
            space: 0.0,
        };
        let thick = Edge { width: 2.0, ..thin };
        assert_eq!(Edge::heavier(Some(thin), Some(thick)), Some(thick));
        assert_eq!(Edge::heavier(Some(thick), Some(thin)), Some(thick));
        assert_eq!(Edge::heavier(None, Some(thin)), Some(thin));
        assert_eq!(Edge::heavier(None, None), None);
    }
}
