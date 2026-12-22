//! Selection and find highlights between a page's fills and its text, as Word draws them
//! (the highlight covers shading, the text stays on top in its own colour).
//!
//! `paint_page` leaves an empty shape slot after the page's fill layer. A highlight
//! requested for the same page (same painter layer, page origin and egui pass):
//! * after `paint_page` goes straight into that slot;
//! * before `paint_page` is drawn at once as a provisional tint (correct on its own when
//!   the page is painted over it, or never painted) and moved into the slot when the page
//!   is painted, so both call orders give the same picture.
//!
//! Requests for a page painted elsewhere stay as the over-text tint: premultiplied so
//! that over white they give the exact highlight colour while black text stays nearly
//! black (multiply-like).

use eframe::egui::layers::ShapeIdx;
use eframe::egui::{LayerId, Painter, Pos2, Rect, Shape};

use super::overlay::{
    FIND_COLOR, FIND_COLOR_DARK, FIND_CURRENT_COLOR, FIND_CURRENT_COLOR_DARK, SELECTION_COLOR,
    SELECTION_COLOR_DARK, SELECTION_TINT,
};

/// A highlight request (logical points, already snapped).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Request {
    Selection(Vec<Rect>),
    Find { rect: Rect, current: bool },
}

impl Request {
    /// Opaque shapes for the under-text slot.
    fn under(&self, dark: bool) -> Vec<Shape> {
        match self {
            Self::Selection(rects) => {
                let c = if dark {
                    SELECTION_COLOR_DARK
                } else {
                    SELECTION_COLOR
                };
                rects
                    .iter()
                    .map(|r| Shape::rect_filled(*r, 0.0, c))
                    .collect()
            }
            Self::Find { rect, current } => {
                let c = match (*current, dark) {
                    (false, false) => FIND_COLOR,
                    (true, false) => FIND_CURRENT_COLOR,
                    (false, true) => FIND_COLOR_DARK,
                    (true, true) => FIND_CURRENT_COLOR_DARK,
                };
                vec![Shape::rect_filled(*rect, 0.0, c)]
            }
        }
    }

    /// Translucent shapes that work over text (and over a white or dark page).
    fn tint(&self) -> Vec<Shape> {
        match self {
            Self::Selection(rects) => rects
                .iter()
                .map(|r| Shape::rect_filled(*r, 0.0, SELECTION_TINT))
                .collect(),
            Self::Find { rect, current } => {
                let c = if *current {
                    FIND_CURRENT_COLOR
                } else {
                    FIND_COLOR
                };
                vec![Shape::rect_filled(*rect, 0.0, c.gamma_multiply(0.45))]
            }
        }
    }
}

struct Slot {
    layer: LayerId,
    pass: u64,
    origin: Pos2,
    dark: bool,
    idx: ShapeIdx,
    shapes: Vec<Shape>,
}

struct Pending {
    layer: LayerId,
    pass: u64,
    origin: Pos2,
    idx: ShapeIdx,
    request: Request,
}

fn same_page(a: Pos2, b: Pos2, ppp: f32) -> bool {
    let tol = 0.5 / ppp.max(0.01);
    (a.x - b.x).abs() < tol && (a.y - b.y).abs() < tol
}

/// Slots of the pages painted this pass and requests waiting for their page.
#[derive(Default)]
pub(crate) struct Underlays {
    slots: Vec<Slot>,
    pending: Vec<Pending>,
}

impl Underlays {
    pub(crate) fn clear(&mut self) {
        self.slots.clear();
        self.pending.clear();
    }

    /// Forget slots and requests of other passes (their shape indices are stale).
    pub(crate) fn keep_pass(&mut self, pass: u64) {
        self.slots.retain(|s| s.pass == pass);
        self.pending.retain(|p| p.pass == pass);
    }

    /// `paint_page` reserved `idx` after the fills of the page at `origin`: adopt the
    /// requests made for it earlier this pass.
    pub(crate) fn open_slot(
        &mut self,
        painter: &Painter,
        pass: u64,
        origin: Pos2,
        dark: bool,
        idx: ShapeIdx,
    ) {
        let layer = painter.layer_id();
        let ppp = painter.pixels_per_point();
        self.slots
            .retain(|s| !(s.layer == layer && same_page(s.origin, origin, ppp)));
        let mut shapes = Vec::new();
        self.pending.retain(|p| {
            if p.layer == layer && p.pass == pass && same_page(p.origin, origin, ppp) {
                painter.set(p.idx, Shape::Noop);
                shapes.extend(p.request.under(dark));
                false
            } else {
                true
            }
        });
        if !shapes.is_empty() {
            painter.set(idx, Shape::Vec(shapes.clone()));
        }
        self.slots.push(Slot {
            layer,
            pass,
            origin,
            dark,
            idx,
            shapes,
        });
    }

    /// Draw `request` for the page at `origin`.
    pub(crate) fn request(&mut self, painter: &Painter, pass: u64, origin: Pos2, request: Request) {
        let layer = painter.layer_id();
        let ppp = painter.pixels_per_point();
        if let Some(s) = self
            .slots
            .iter_mut()
            .find(|s| s.layer == layer && s.pass == pass && same_page(s.origin, origin, ppp))
        {
            s.shapes.extend(request.under(s.dark));
            painter.set(s.idx, Shape::Vec(s.shapes.clone()));
            return;
        }
        let idx = painter.add(Shape::Vec(request.tint()));
        self.pending.push(Pending {
            layer,
            pass,
            origin,
            idx,
            request,
        });
    }
}
