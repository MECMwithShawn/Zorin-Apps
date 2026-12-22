//! Relative content fragments.
//!
//! Paragraph lines, table rows and stories are laid out once in coordinates relative to
//! their own origin and then *placed*: copied into a page with a translation. Cached
//! layouts of top-level blocks do not know their block index (it changes when blocks are
//! inserted above them), so placement also rewrites the first element of every path.

use aw_model::BlockPath;

use crate::{CellBox, Item, LineBox, ObjectBox, Page, Rect};

/// Paint items and interaction geometry relative to an origin.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Frag {
    pub items: Vec<Item>,
    pub lines: Vec<LineBox>,
    pub objects: Vec<ObjectBox>,
    pub cells: Vec<CellBox>,
}

/// Where translated content goes: a fragment being built or a page.
pub(crate) trait Sink {
    fn items(&mut self) -> &mut Vec<Item>;
    fn lines(&mut self) -> &mut Vec<LineBox>;
    fn objects(&mut self) -> &mut Vec<ObjectBox>;
    fn cells(&mut self) -> &mut Vec<CellBox>;
}

impl Sink for Frag {
    fn items(&mut self) -> &mut Vec<Item> {
        &mut self.items
    }
    fn lines(&mut self) -> &mut Vec<LineBox> {
        &mut self.lines
    }
    fn objects(&mut self) -> &mut Vec<ObjectBox> {
        &mut self.objects
    }
    fn cells(&mut self) -> &mut Vec<CellBox> {
        &mut self.cells
    }
}

impl Sink for Page {
    fn items(&mut self) -> &mut Vec<Item> {
        &mut self.items
    }
    fn lines(&mut self) -> &mut Vec<LineBox> {
        &mut self.lines
    }
    fn objects(&mut self) -> &mut Vec<ObjectBox> {
        &mut self.objects
    }
    fn cells(&mut self) -> &mut Vec<CellBox> {
        &mut self.cells
    }
}

impl Frag {
    /// Copy this fragment into `sink`, translated by (dx, dy). When `top` is given, the
    /// first element of every block path is replaced with it.
    pub(crate) fn place<S: Sink>(&self, sink: &mut S, dx: f32, dy: f32, top: Option<u32>) {
        let items = sink.items();
        items.reserve(self.items.len());
        for it in &self.items {
            let mut it = it.clone();
            translate_item(&mut it, dx, dy);
            items.push(it);
        }
        let lines = sink.lines();
        lines.reserve(self.lines.len());
        for l in &self.lines {
            let mut l = l.clone();
            translate_line(&mut l, dx, dy);
            if let Some(t) = top {
                set_top(&mut l.path, t);
            }
            lines.push(l);
        }
        for o in &self.objects {
            let mut o = o.clone();
            o.rect = moved(o.rect, dx, dy);
            if let Some(t) = top {
                set_top(&mut o.path, t);
            }
            sink.objects().push(o);
        }
        for c in &self.cells {
            let mut c = c.clone();
            c.rect = moved(c.rect, dx, dy);
            if let Some(t) = top {
                set_top(&mut c.table, t);
            }
            sink.cells().push(c);
        }
    }

    /// Append `other` translated by (dx, dy) without path changes.
    pub(crate) fn append(&mut self, other: &Frag, dx: f32, dy: f32) {
        other.place(self, dx, dy, None);
    }
}

/// Replace the top-level block index of a path.
pub(crate) fn set_top(path: &mut BlockPath, top: u32) {
    match path.0.first_mut() {
        Some(first) => *first = top,
        None => path.0.push(top),
    }
}

#[inline]
pub(crate) fn moved(r: Rect, dx: f32, dy: f32) -> Rect {
    Rect::new(r.x + dx, r.y + dy, r.w, r.h)
}

pub(crate) fn translate_item(item: &mut Item, dx: f32, dy: f32) {
    match item {
        Item::Glyphs(run) => {
            run.origin.0 += dx;
            run.origin.1 += dy;
        }
        Item::Fill { rect, .. } | Item::Image { rect, .. } => *rect = moved(*rect, dx, dy),
        Item::Line { x0, y0, x1, y1, .. } => {
            *x0 += dx;
            *x1 += dx;
            *y0 += dy;
            *y1 += dy;
        }
        Item::Mark { rect, baseline, .. } => {
            *rect = moved(*rect, dx, dy);
            *baseline += dy;
        }
        Item::Path(p) => crate::float::translate_path(p, dx, dy),
        Item::Picture { rect, clip, .. } => {
            *rect = moved(*rect, dx, dy);
            *clip = moved(*clip, dx, dy);
        }
    }
}

pub(crate) fn translate_line(l: &mut LineBox, dx: f32, dy: f32) {
    l.rect = moved(l.rect, dx, dy);
    l.baseline += dy;
    l.text_top += dy;
    for c in &mut l.carets {
        c.1 += dx;
    }
    if let Some(cell) = &mut l.cell {
        *cell = moved(*cell, dx, dy);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aw_model::StoryId;

    #[test]
    fn place_translates_and_rewrites_paths() {
        let mut f = Frag::default();
        f.items.push(Item::Fill {
            rect: Rect::new(1.0, 2.0, 3.0, 4.0),
            color: 0,
        });
        f.lines.push(LineBox {
            story: StoryId::Body,
            path: BlockPath(vec![0, 1, 2, 3]),
            start: 0,
            end: 0,
            ends_paragraph: true,
            rect: Rect::new(0.0, 0.0, 10.0, 12.0),
            baseline: 9.0,
            text_top: 1.0,
            text_height: 10.0,
            carets: vec![(0, 5.0)],
            cell: Some(Rect::new(0.0, 0.0, 20.0, 20.0)),
        });
        let mut out = Frag::default();
        f.place(&mut out, 10.0, 100.0, Some(7));
        assert_eq!(
            out.items[0],
            Item::Fill {
                rect: Rect::new(11.0, 102.0, 3.0, 4.0),
                color: 0
            }
        );
        let l = &out.lines[0];
        assert_eq!(l.path, BlockPath(vec![7, 1, 2, 3]));
        assert_eq!(l.baseline, 109.0);
        assert_eq!(l.carets, vec![(0, 15.0)]);
        assert_eq!(l.cell, Some(Rect::new(10.0, 100.0, 20.0, 20.0)));
    }
}
