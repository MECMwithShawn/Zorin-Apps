//! Drawings: floating (`wp:anchor`) objects positioned on the page, and inline DrawingML
//! graphics drawn into the box their line reserved, turned into paint items.
//!
//! Positioning follows Word: each axis is relative to the page, the margins, the column,
//! the anchor character / paragraph / line (`relativeFrom`), by an offset, an alignment or
//! a percentage. An object anchored in a table cell with "layout in table cell" set is
//! positioned against that cell instead of the page, margins or column (Word's rule).
//! Paint order: objects behind text (`behindDoc`) before the text, the others after it,
//! each layer by `relativeHeight`. Text never wraps around objects yet (every wrap type
//! behaves like "in front of text" / "behind text").

use aw_model::drawing::{
    Anchor, ArrowKind, Drawing, Fill, Geometry, HRel, LineCap, LineJoin, Outline, Placement,
    PosAlign, PosSpec, Rgba, Seg, Shape, ShapeKind, SizeRel, VRel,
};
use aw_model::{Block, BlockPath, Document, Emu, InlineObject, Rgb, StoryId};

use crate::frag::Frag;
use crate::page::SectionGeom;
use crate::{
    Item, LineBox, LineStyle, ObjectBox, PathSeg, Rect, ShapePaint, ShapePath, ShapeStroke,
    StrokeCap, StrokeJoin,
};

/// EMU per point.
const EMU_PT: f64 = 12_700.0;
/// Objects further than this (points) off the page are not drawn.
const FAR: f32 = 50_000.0;
/// Deepest group nesting drawn.
const MAX_DEPTH: usize = 64;
/// Most paint items one drawing may produce.
const MAX_ITEMS: usize = 20_000;

/// The page facts drawings are positioned against.
#[derive(Clone, Debug)]
pub(crate) struct PageGeom {
    pub width: f32,
    pub height: f32,
    /// Text area of the page.
    pub body: Rect,
    /// Section margins: top, bottom.
    pub top: f32,
    pub bottom: f32,
    /// Columns: absolute x and width.
    pub columns: Vec<(f32, f32)>,
    /// Odd page (inside = left).
    pub odd: bool,
}

impl PageGeom {
    pub(crate) fn new(g: &SectionGeom, width: f32, height: f32, body: Rect, number: u32) -> Self {
        Self {
            width,
            height,
            body,
            top: g.top,
            bottom: g.bottom,
            columns: g.columns.iter().map(|&(x, w)| (body.x + x, w)).collect(),
            odd: number % 2 == 1,
        }
    }

    /// The margin area: `body` horizontally, the section margins vertically.
    fn margin(&self) -> Rect {
        let h = (self.height - self.top - self.bottom).max(0.0);
        Rect::new(self.body.x, self.top, self.body.w, h)
    }

    fn left_margin(&self) -> (f32, f32) {
        (0.0, self.body.x.max(0.0))
    }

    fn right_margin(&self) -> (f32, f32) {
        let r = self.body.right();
        (r, (self.width - r).max(0.0))
    }
}

/// Paint items of the drawings of one fragment, by layer.
#[derive(Debug, Default)]
pub(crate) struct Drawn {
    /// Floating objects behind the text.
    pub behind: Vec<Item>,
    /// Inline drawings (in their line boxes).
    pub inline: Vec<Item>,
    /// Floating objects in front of the text.
    pub front: Vec<Item>,
}

/// The drawings anchored or inline in `frag` (laid out on a page already), as paint items.
pub(crate) fn drawings(doc: &Document, pg: &PageGeom, frag: &Frag) -> Drawn {
    let mut out = Drawn::default();
    if frag.objects.is_empty() {
        return out;
    }
    // (behind, z, sequence, items)
    let mut floats: Vec<(bool, u32, usize, Vec<Item>)> = Vec::new();
    for (seq, o) in frag.objects.iter().enumerate() {
        let Some(para) = doc.paragraph(o.story, &o.path) else {
            continue;
        };
        let Some(InlineObject::Opaque {
            drawing, anchored, ..
        }) = para
            .object_index_at(o.offset)
            .and_then(|k| para.objects.get(k))
        else {
            continue;
        };
        let Some(d) = drawing.get() else {
            continue;
        };
        if d.hidden {
            continue;
        }
        match &d.placement {
            Placement::Anchor(a) if *anchored => {
                let Some(frame) = anchor_frame(doc, pg, frag, o, d, a) else {
                    continue;
                };
                let items = paint(doc, d, frame, o.story, a.behind_doc);
                floats.push((a.behind_doc, a.z, seq, items));
            }
            Placement::Inline if !*anchored => {
                let [l, t, _, _] = d.effect.map(emu_pt);
                let frame = Rect::new(o.rect.x + l, o.rect.y + t, emu_pt(d.cx), emu_pt(d.cy));
                out.inline.extend(paint(doc, d, frame, o.story, false));
            }
            _ => {}
        }
    }
    floats.sort_by_key(|f| (f.1, f.2));
    for (behind, _, _, items) in floats {
        if behind {
            out.behind.extend(items);
        } else {
            out.front.extend(items);
        }
    }
    out
}

fn emu_pt(e: Emu) -> f32 {
    (e as f64 / EMU_PT) as f32
}

fn finite(v: f32) -> bool {
    v.is_finite() && v.abs() < FAR
}

/// The line of `o`'s paragraph holding its offset, and the top of that paragraph on this
/// page.
fn anchor_line<'f>(frag: &'f Frag, o: &ObjectBox) -> (Option<&'f LineBox>, Option<f32>) {
    let mut line = None;
    let mut top: Option<f32> = None;
    for l in frag
        .lines
        .iter()
        .filter(|l| l.story == o.story && l.path == o.path)
    {
        top = Some(top.map_or(l.rect.y, |t| t.min(l.rect.y)));
        if line.is_none() && l.start <= o.offset && o.offset <= l.end {
            line = Some(l);
        }
    }
    (line, top)
}

/// Margins (top, right, bottom, left, points) of the table cell holding the paragraph
/// at `path`, as table layout resolves them: the cell's own `tcMar`, else the table's
/// (style chain, then direct), else Word's defaults.
fn cell_margins(doc: &Document, story: StoryId, path: &BlockPath) -> [f32; 4] {
    let default = [0.0, 5.4, 0.0, 5.4];
    let p = &path.0;
    if p.len() < 4 {
        return default;
    }
    let n = p.len();
    let (row, cell) = (p[n - 3] as usize, p[n - 2] as usize);
    let table_path = BlockPath(p[..n - 3].to_vec());
    let Some(Block::Table(t)) = doc.story(story).and_then(|s| s.block(&table_path)) else {
        return default;
    };
    let mut tm = aw_model::CellMargins::default();
    let mut merge = |m: &Option<aw_model::CellMargins>| {
        if let Some(m) = m {
            tm.top = m.top.or(tm.top);
            tm.right = m.right.or(tm.right);
            tm.bottom = m.bottom.or(tm.bottom);
            tm.left = m.left.or(tm.left);
        }
    };
    if let Some(id) = doc.table_style_of(t) {
        let mut chain = doc.styles.chain(id);
        chain.reverse();
        for st in chain {
            if let Some(ts) = &st.table {
                merge(&ts.table.cell_margins);
            }
        }
    }
    merge(&t.props.cell_margins);
    let cm = t
        .rows
        .get(row)
        .and_then(|r| r.cells.get(cell))
        .and_then(|c| c.props.margins.clone())
        .unwrap_or_default();
    let pick = |c: Option<i32>, t: Option<i32>, d: f32| {
        c.or(t).map_or(d, |v| (v as f32 / 20.0).clamp(0.0, 1584.0))
    };
    [
        pick(cm.top, tm.top, default[0]),
        pick(cm.right, tm.right, default[1]),
        pick(cm.bottom, tm.bottom, default[2]),
        pick(cm.left, tm.left, default[3]),
    ]
}

/// Where a floating object goes on the page.
fn anchor_frame(
    doc: &Document,
    pg: &PageGeom,
    frag: &Frag,
    o: &ObjectBox,
    d: &Drawing,
    a: &Anchor,
) -> Option<Rect> {
    let (line, para_top) = anchor_line(frag, o);
    // Objects laid out in a table cell are positioned against the cell: "page" means
    // the cell's box, "margin"/"column" its text area (inside the cell margins).
    let cell = line.and_then(|l| l.cell).filter(|_| a.layout_in_cell);
    let cell_text = cell.map(|c| {
        let [mt, mr, mb, ml] = cell_margins(doc, o.story, &o.path);
        Rect::new(
            c.x + ml,
            c.y + mt,
            (c.w - ml - mr).max(0.0),
            (c.h - mt - mb).max(0.0),
        )
    });
    let page = Rect::new(0.0, 0.0, pg.width, pg.height);
    let margin = pg.margin();

    // Size, possibly relative to an area.
    let mut w = emu_pt(d.cx);
    let mut h = emu_pt(d.cy);
    let rel_size = |rel: SizeRel, horizontal: bool| -> f32 {
        let (lm, rm) = (pg.left_margin().1, pg.right_margin().1);
        let (inside, outside) = if pg.odd { (lm, rm) } else { (rm, lm) };
        match (rel, horizontal) {
            (SizeRel::Page, true) => page.w,
            (SizeRel::Page, false) => page.h,
            (SizeRel::Margin, true) => margin.w,
            (SizeRel::Margin, false) => margin.h,
            (SizeRel::LeftMargin, _) => lm,
            (SizeRel::RightMargin, _) => rm,
            (SizeRel::InsideMargin, true) => inside,
            (SizeRel::OutsideMargin, true) => outside,
            (SizeRel::TopMargin, _) | (SizeRel::InsideMargin, false) => pg.top,
            (SizeRel::BottomMargin, _) | (SizeRel::OutsideMargin, false) => pg.bottom,
        }
    };
    if let Some((rel, pct)) = a.size_rel_h {
        w = rel_size(rel, true) * pct as f32 / 100_000.0;
    }
    if let Some((rel, pct)) = a.size_rel_v {
        h = rel_size(rel, false) * pct as f32 / 100_000.0;
    }
    if !(finite(w) && finite(h)) {
        return None;
    }

    if let Some((x, y)) = a.simple_pos {
        let r = Rect::new(emu_pt(x), emu_pt(y), w, h);
        return (finite(r.x) && finite(r.y)).then_some(r);
    }

    // Horizontal reference: (start, width).
    let column = || -> (f32, f32) {
        let x = line.map_or(pg.body.x, |l| l.rect.x + 0.5);
        pg.columns
            .iter()
            .copied()
            .find(|&(cx, cw)| x >= cx - 0.5 && x < cx + cw + 0.5)
            .or_else(|| pg.columns.first().copied())
            .unwrap_or((pg.body.x, pg.body.w))
    };
    let (inside_h, outside_h) = if pg.odd {
        (pg.left_margin(), pg.right_margin())
    } else {
        (pg.right_margin(), pg.left_margin())
    };
    let hrel = a.horizontal.relative_from;
    let (x0, xw) = match (hrel, cell) {
        (HRel::Character, _) => {
            let x = line
                .and_then(|l| l.carets.iter().find(|c| c.0 == o.offset).map(|c| c.1))
                .unwrap_or(o.rect.x);
            (x, 0.0)
        }
        (HRel::Margin | HRel::Column, Some(_)) => cell_text.map_or((0.0, 0.0), |t| (t.x, t.w)),
        (_, Some(c)) => (c.x, c.w),
        (HRel::Page, None) => (0.0, page.w),
        (HRel::Margin, None) => (margin.x, margin.w),
        (HRel::Column, None) => column(),
        (HRel::LeftMargin, None) => pg.left_margin(),
        (HRel::RightMargin, None) => pg.right_margin(),
        (HRel::InsideMargin, None) => inside_h,
        (HRel::OutsideMargin, None) => outside_h,
    };
    let x = place(a.horizontal.pos, x0, xw, w, pg.odd);

    // Vertical reference.
    let line_rect = line.map(|l| l.rect);
    let para_y = para_top.or(line_rect.map(|r| r.y)).unwrap_or(o.rect.y);
    let vrel = a.vertical.relative_from;
    let (inside_v, outside_v) = ((0.0, pg.top), (pg.height - pg.bottom, pg.bottom));
    let (y0, yh) = match (vrel, cell) {
        (VRel::Paragraph, _) => (para_y, 0.0),
        (VRel::Line, _) => line_rect.map_or((para_y, 0.0), |r| (r.y, r.h)),
        (VRel::Margin, Some(_)) => cell_text.map_or((0.0, 0.0), |t| (t.y, t.h)),
        (_, Some(c)) => (c.y, c.h),
        (VRel::Page, None) => (0.0, page.h),
        (VRel::Margin, None) => (margin.y, margin.h),
        (VRel::TopMargin, None) => (0.0, pg.top),
        (VRel::BottomMargin, None) => (pg.height - pg.bottom, pg.bottom),
        (VRel::InsideMargin, None) => {
            if pg.odd {
                inside_v
            } else {
                outside_v
            }
        }
        (VRel::OutsideMargin, None) => {
            if pg.odd {
                outside_v
            } else {
                inside_v
            }
        }
    };
    let y = match (vrel, a.vertical.pos) {
        // Alignment relative to a paragraph is not offered by Word; treat as offset 0.
        (VRel::Paragraph, PosSpec::Align(_)) => y0,
        (_, pos) => place(pos, y0, yh, h, true),
    };
    let r = Rect::new(x, y, w, h);
    (finite(r.x) && finite(r.y)).then_some(r)
}

/// Position on one axis inside the reference `start..start + len` for an object of `size`.
fn place(pos: PosSpec, start: f32, len: f32, size: f32, odd: bool) -> f32 {
    match pos {
        PosSpec::Offset(e) => start + emu_pt(e),
        PosSpec::Percent(p) => start + len * p as f32 / 100_000.0,
        PosSpec::Align(al) => {
            let al = match (al, odd) {
                (PosAlign::Inside, true) | (PosAlign::Outside, false) => PosAlign::Start,
                (PosAlign::Inside, false) | (PosAlign::Outside, true) => PosAlign::End,
                (a, _) => a,
            };
            match al {
                PosAlign::Center => start + (len - size) / 2.0,
                PosAlign::End => start + len - size,
                _ => start,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Painting a drawing
// ---------------------------------------------------------------------------

/// 2-D affine transform `x' = a x + c y + e`, `y' = b x + d y + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Affine {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    e: f64,
    f: f64,
}

impl Affine {
    const ID: Affine = Affine {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    fn translate(x: f64, y: f64) -> Self {
        Affine {
            e: x,
            f: y,
            ..Self::ID
        }
    }

    fn scale(x: f64, y: f64) -> Self {
        Affine {
            a: x,
            d: y,
            ..Self::ID
        }
    }

    /// Clockwise rotation (y down) by `deg` degrees.
    fn rotate(deg: f64) -> Self {
        let (s, c) = deg.to_radians().sin_cos();
        Affine {
            a: c,
            b: s,
            c: -s,
            d: c,
            ..Self::ID
        }
    }

    /// `self` after `o` (apply `o` first).
    fn then(self, o: Affine) -> Affine {
        Affine {
            a: self.a * o.a + self.c * o.b,
            b: self.b * o.a + self.d * o.b,
            c: self.a * o.c + self.c * o.d,
            d: self.b * o.c + self.d * o.d,
            e: self.a * o.e + self.c * o.f + self.e,
            f: self.b * o.e + self.d * o.f + self.f,
        }
    }

    fn apply(&self, x: f64, y: f64) -> (f32, f32) {
        (
            (self.a * x + self.c * y + self.e) as f32,
            (self.b * x + self.d * y + self.f) as f32,
        )
    }

    fn axis_aligned(&self) -> bool {
        self.b.abs() < 1e-9 && self.c.abs() < 1e-9
    }
}

struct Painter<'a> {
    scheme: &'a [Rgb; 12],
    story: StoryId,
    behind: bool,
    out: Vec<Item>,
}

/// Paint items of drawing `d` filling `frame` (page points).
pub(crate) fn paint(
    doc: &Document,
    d: &Drawing,
    frame: Rect,
    story: StoryId,
    behind: bool,
) -> Vec<Item> {
    let root = &d.root;
    let (cx, cy) = (root.xfrm.cx as f64, root.xfrm.cy as f64);
    let sx = if cx > 0.0 {
        f64::from(frame.w) / cx
    } else {
        1.0 / EMU_PT
    };
    let sy = if cy > 0.0 {
        f64::from(frame.h) / cy
    } else {
        1.0 / EMU_PT
    };
    let base =
        Affine::translate(f64::from(frame.x), f64::from(frame.y)).then(Affine::scale(sx, sy));
    let mut p = Painter {
        scheme: &doc.theme.colors,
        story,
        behind,
        out: Vec::new(),
    };
    p.shape(root, base, true, 0);
    p.out
}

/// Theme line widths of `a:lnRef` indexes 1..3 (Office 2013+ theme), EMU.
const STYLE_LINE_WIDTHS: [Emu; 3] = [6350, 12_700, 19_050];
/// DrawingML's default line width (0.75 pt).
const DEFAULT_LINE_WIDTH: Emu = 9525;

impl Painter<'_> {
    fn shape(&mut self, s: &Shape, parent: Affine, root: bool, depth: usize) {
        if depth > MAX_DEPTH || self.out.len() >= MAX_ITEMS {
            return;
        }
        let x = &s.xfrm;
        let (w, h) = (x.cx as f64, x.cy as f64);
        let (ox, oy) = if root {
            (0.0, 0.0)
        } else {
            (x.x as f64, x.y as f64)
        };
        let flip = Affine::scale(
            if x.flip_h { -1.0 } else { 1.0 },
            if x.flip_v { -1.0 } else { 1.0 },
        );
        let m = parent
            .then(Affine::translate(ox + w / 2.0, oy + h / 2.0))
            .then(Affine::rotate(f64::from(x.rot) / 60_000.0))
            .then(flip)
            .then(Affine::translate(-w / 2.0, -h / 2.0));
        match &s.kind {
            ShapeKind::Group {
                ch_off,
                ch_ext,
                children,
            } => {
                let gx = if ch_ext.0 > 0 {
                    w / ch_ext.0 as f64
                } else {
                    1.0
                };
                let gy = if ch_ext.1 > 0 {
                    h / ch_ext.1 as f64
                } else {
                    1.0
                };
                let cm = m
                    .then(Affine::scale(gx, gy))
                    .then(Affine::translate(-(ch_off.0 as f64), -(ch_off.1 as f64)));
                for c in children {
                    self.shape(c, cm, false, depth + 1);
                }
            }
            ShapeKind::Picture { image, crop } => {
                if let Some(img) = image {
                    self.picture(*img, *crop, m, w, h);
                }
                self.vector(s, m, false);
            }
            ShapeKind::Vector => self.vector(s, m, true),
        }
    }

    fn picture(&mut self, image: aw_model::ImageId, crop: [i32; 4], m: Affine, w: f64, h: f64) {
        let (x0, y0) = m.apply(0.0, 0.0);
        let (x1, y1) = m.apply(w, h);
        let frame = if m.axis_aligned() {
            Rect::new(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs())
        } else {
            // Rotated pictures are drawn unrotated around their centre.
            let (cx, cy) = m.apply(w / 2.0, h / 2.0);
            let fw = ((m.a * m.a + m.b * m.b).sqrt() * w) as f32;
            let fh = ((m.c * m.c + m.d * m.d).sqrt() * h) as f32;
            Rect::new(cx - fw / 2.0, cy - fh / 2.0, fw, fh)
        };
        if !(finite(frame.x) && finite(frame.y) && finite(frame.w) && finite(frame.h))
            || frame.w <= 0.0
            || frame.h <= 0.0
        {
            return;
        }
        if crop == [0; 4] {
            self.out.push(Item::Picture {
                rect: frame,
                clip: frame,
                image,
                story: self.story,
                behind: self.behind,
            });
            return;
        }
        let [l, t, r, b] = crop.map(|v| f64::from(v) / 100_000.0);
        let (vis_w, vis_h) = (1.0 - l - r, 1.0 - t - b);
        if vis_w <= 1e-6 || vis_h <= 1e-6 {
            return;
        }
        let full_w = f64::from(frame.w) / vis_w;
        let full_h = f64::from(frame.h) / vis_h;
        let rect = Rect::new(
            (f64::from(frame.x) - l * full_w) as f32,
            (f64::from(frame.y) - t * full_h) as f32,
            full_w as f32,
            full_h as f32,
        );
        if !(finite(rect.x) && finite(rect.y) && finite(rect.w) && finite(rect.h)) {
            return;
        }
        self.out.push(Item::Picture {
            rect,
            clip: frame,
            image,
            story: self.story,
            behind: self.behind,
        });
    }

    fn resolve_fill(&self, f: &Fill, placeholder: Option<Rgba>) -> Option<ShapePaint> {
        f.resolve(self.scheme, placeholder)
            .filter(|p| p.alpha > 0)
            .map(|p| ShapePaint {
                color: p.rgb,
                alpha: p.alpha,
            })
    }

    /// The fill and outline of a shape's geometry (`fill` false for pictures).
    fn vector(&mut self, s: &Shape, m: Affine, fill: bool) {
        let style_fill = s
            .style
            .as_ref()
            .and_then(|st| st.fill.as_ref())
            .map(|(idx, c)| (*idx, c.resolve(self.scheme, None)));
        let style_line = s
            .style
            .as_ref()
            .and_then(|st| st.line.as_ref())
            .map(|(idx, c)| (*idx, c.resolve(self.scheme, None)));
        let fill_paint = if !fill {
            None
        } else {
            match &s.fill {
                Fill::Unset => style_fill
                    .filter(|(idx, _)| *idx > 0)
                    .map(|(_, p)| ShapePaint {
                        color: p.rgb,
                        alpha: p.alpha,
                    })
                    .filter(|p| p.alpha > 0),
                f => self.resolve_fill(f, style_fill.map(|s| s.1)),
            }
        };
        let ln = &s.line;
        let line_paint = if ln.present {
            match &ln.fill {
                Fill::Unset => style_line
                    .filter(|(idx, _)| *idx > 0)
                    .map(|(_, p)| ShapePaint {
                        color: p.rgb,
                        alpha: p.alpha,
                    })
                    .filter(|p| p.alpha > 0),
                f => self.resolve_fill(f, style_line.map(|s| s.1)),
            }
        } else {
            style_line
                .filter(|(idx, _)| *idx > 0)
                .map(|(_, p)| ShapePaint {
                    color: p.rgb,
                    alpha: p.alpha,
                })
                .filter(|p| p.alpha > 0)
        };
        if fill_paint.is_none() && line_paint.is_none() {
            return;
        }
        let width_emu = ln.width.unwrap_or_else(|| {
            style_line
                .and_then(|(idx, _)| {
                    STYLE_LINE_WIDTHS
                        .get((idx as usize).checked_sub(1)?)
                        .copied()
                })
                .unwrap_or(DEFAULT_LINE_WIDTH)
        });
        let width = emu_pt(width_emu).clamp(0.0, 1584.0);
        let stroke = line_paint.map(|paint| ShapeStroke {
            width,
            paint,
            dash: ln
                .dash
                .pattern()
                .into_iter()
                .map(|k| k * width.max(0.25))
                .collect(),
            cap: match ln.cap {
                LineCap::Flat => StrokeCap::Butt,
                LineCap::Round => StrokeCap::Round,
                LineCap::Square => StrokeCap::Square,
            },
            join: match ln.join {
                LineJoin::Round => StrokeJoin::Round,
                LineJoin::Bevel => StrokeJoin::Bevel,
                LineJoin::Miter => StrokeJoin::Miter,
            },
        });
        let custom = matches!(s.geometry, Geometry::Custom(_));
        let outlines = s.outline();
        let last = outlines.len().saturating_sub(1);
        for (i, o) in outlines.iter().enumerate() {
            let segs = transform(o, m);
            if segs.is_empty() {
                continue;
            }
            let f = fill_paint.filter(|_| o.fill);
            let st = stroke.clone().filter(|_| o.stroke);
            if f.is_none() && st.is_none() {
                continue;
            }
            // Arrowheads on the first and last open outline.
            let open = !o.segs.iter().any(|s| matches!(s, Seg::Close));
            if let Some(stk) = &st
                && open
            {
                if i == 0
                    && let Some(a) = ln.head
                {
                    self.arrow(&segs, true, a, stk);
                }
                if i == last
                    && let Some(a) = ln.tail
                {
                    self.arrow(&segs, false, a, stk);
                }
            }
            // Behind-text strokes stay paths so they are drawn under shading.
            if f.is_none()
                && !self.behind
                && let Some(stk) = &st
                && let Some(item) = simple_line(&segs, stk)
            {
                self.out.push(item);
                continue;
            }
            self.out.push(Item::Path(Box::new(ShapePath {
                segs,
                fill: f,
                even_odd: custom,
                stroke: st,
                story: self.story,
                behind: self.behind,
            })));
        }
    }

    /// An arrowhead at the start (`head`) or end of an open path.
    fn arrow(
        &mut self,
        segs: &[PathSeg],
        head: bool,
        a: aw_model::drawing::Arrow,
        st: &ShapeStroke,
    ) {
        let pts = points(segs);
        let (tip, from) = if head {
            let tip = pts.first().copied();
            let from = pts.iter().copied().skip(1).find(|p| Some(*p) != tip);
            (tip, from)
        } else {
            let tip = pts.last().copied();
            let from = pts.iter().rev().copied().skip(1).find(|p| Some(*p) != tip);
            (tip, from)
        };
        let (Some(tip), Some(from)) = (tip, from) else {
            return;
        };
        let (dx, dy) = (tip.0 - from.0, tip.1 - from.1);
        let len = dx.hypot(dy);
        if !(len.is_finite() && len > 1e-6) {
            return;
        }
        let (ux, uy) = (dx / len, dy / len);
        let (nx, ny) = (-uy, ux);
        let factor = |k: u8| match k {
            0 => 2.0,
            2 => 5.0,
            _ => 3.0,
        };
        let lw = st.width.max(0.75);
        let aw = lw * factor(a.width) / 2.0;
        let al = lw * factor(a.length);
        let base = (tip.0 - ux * al, tip.1 - uy * al);
        let fill = Some(st.paint);
        let path = match a.kind {
            ArrowKind::Triangle => vec![
                PathSeg::MoveTo(tip.0, tip.1),
                PathSeg::LineTo(base.0 + nx * aw, base.1 + ny * aw),
                PathSeg::LineTo(base.0 - nx * aw, base.1 - ny * aw),
                PathSeg::Close,
            ],
            ArrowKind::Stealth => {
                let notch = (tip.0 - ux * al * 0.6, tip.1 - uy * al * 0.6);
                vec![
                    PathSeg::MoveTo(tip.0, tip.1),
                    PathSeg::LineTo(base.0 + nx * aw, base.1 + ny * aw),
                    PathSeg::LineTo(notch.0, notch.1),
                    PathSeg::LineTo(base.0 - nx * aw, base.1 - ny * aw),
                    PathSeg::Close,
                ]
            }
            ArrowKind::Diamond => {
                let mid = (tip.0 - ux * al / 2.0, tip.1 - uy * al / 2.0);
                vec![
                    PathSeg::MoveTo(tip.0 + ux * al / 2.0, tip.1 + uy * al / 2.0),
                    PathSeg::LineTo(mid.0 + nx * aw, mid.1 + ny * aw),
                    PathSeg::LineTo(mid.0 - ux * al / 2.0, mid.1 - uy * al / 2.0),
                    PathSeg::LineTo(mid.0 - nx * aw, mid.1 - ny * aw),
                    PathSeg::Close,
                ]
            }
            ArrowKind::Oval => {
                let r = aw.max(al / 2.0) / 2.0 + lw / 2.0;
                circle(tip.0, tip.1, r)
            }
            ArrowKind::Arrow => {
                // Open arrow: two strokes.
                self.out.push(Item::Path(Box::new(ShapePath {
                    segs: vec![
                        PathSeg::MoveTo(base.0 + nx * aw, base.1 + ny * aw),
                        PathSeg::LineTo(tip.0, tip.1),
                        PathSeg::LineTo(base.0 - nx * aw, base.1 - ny * aw),
                    ],
                    fill: None,
                    even_odd: false,
                    stroke: Some(ShapeStroke {
                        dash: Vec::new(),
                        ..st.clone()
                    }),
                    story: self.story,
                    behind: self.behind,
                })));
                return;
            }
        };
        self.out.push(Item::Path(Box::new(ShapePath {
            segs: path,
            fill,
            even_odd: false,
            stroke: None,
            story: self.story,
            behind: self.behind,
        })));
    }
}

/// End points (and control points) of a path, in order.
fn points(segs: &[PathSeg]) -> Vec<(f32, f32)> {
    let mut out = Vec::with_capacity(segs.len());
    for s in segs {
        match *s {
            PathSeg::MoveTo(x, y) | PathSeg::LineTo(x, y) => out.push((x, y)),
            PathSeg::QuadTo(a, b, x, y) => {
                out.push((a, b));
                out.push((x, y));
            }
            PathSeg::CubicTo(a, b, c, d, x, y) => {
                out.push((a, b));
                out.push((c, d));
                out.push((x, y));
            }
            PathSeg::Close => {}
        }
    }
    out
}

fn circle(cx: f32, cy: f32, r: f32) -> Vec<PathSeg> {
    let k = 0.552_284_8 * r;
    vec![
        PathSeg::MoveTo(cx + r, cy),
        PathSeg::CubicTo(cx + r, cy + k, cx + k, cy + r, cx, cy + r),
        PathSeg::CubicTo(cx - k, cy + r, cx - r, cy + k, cx - r, cy),
        PathSeg::CubicTo(cx - r, cy - k, cx - k, cy - r, cx, cy - r),
        PathSeg::CubicTo(cx + k, cy - r, cx + r, cy - k, cx + r, cy),
        PathSeg::Close,
    ]
}

/// An outline in page coordinates. Empty when any coordinate is unusable.
fn transform(o: &Outline, m: Affine) -> Vec<PathSeg> {
    let mut out = Vec::with_capacity(o.segs.len());
    for s in &o.segs {
        let seg = match *s {
            Seg::Move(x, y) => {
                let (x, y) = m.apply(x, y);
                PathSeg::MoveTo(x, y)
            }
            Seg::Line(x, y) => {
                let (x, y) = m.apply(x, y);
                PathSeg::LineTo(x, y)
            }
            Seg::Quad(a, b, x, y) => {
                let (a, b) = m.apply(a, b);
                let (x, y) = m.apply(x, y);
                PathSeg::QuadTo(a, b, x, y)
            }
            Seg::Cubic(a, b, c, d, x, y) => {
                let (a, b) = m.apply(a, b);
                let (c, d) = m.apply(c, d);
                let (x, y) = m.apply(x, y);
                PathSeg::CubicTo(a, b, c, d, x, y)
            }
            Seg::Close => PathSeg::Close,
        };
        out.push(seg);
    }
    let ok = points(&out).iter().all(|&(x, y)| finite(x) && finite(y));
    if ok { out } else { Vec::new() }
}

/// A plain horizontal or vertical stroke as an `Item::Line` (drawn crisp like borders).
fn simple_line(segs: &[PathSeg], st: &ShapeStroke) -> Option<Item> {
    let [PathSeg::MoveTo(x0, y0), PathSeg::LineTo(x1, y1)] = *segs else {
        return None;
    };
    if !st.dash.is_empty() || st.paint.alpha != 255 {
        return None;
    }
    let horizontal = (y0 - y1).abs() < 0.01;
    let vertical = (x0 - x1).abs() < 0.01;
    if horizontal == vertical {
        return None;
    }
    let ext = if st.cap == StrokeCap::Square {
        st.width / 2.0
    } else {
        0.0
    };
    let (x0, x1, y0, y1) = if horizontal {
        (x0.min(x1) - ext, x0.max(x1) + ext, y0, y1)
    } else {
        (x0, x1, y0.min(y1) - ext, y0.max(y1) + ext)
    };
    Some(Item::Line {
        x0,
        y0,
        x1,
        y1,
        width: st.width.max(0.0),
        color: st.paint.color,
        style: LineStyle::Solid,
    })
}

/// Translate a path in place (fragment placement).
pub(crate) fn translate_path(p: &mut ShapePath, dx: f32, dy: f32) {
    for s in &mut p.segs {
        match s {
            PathSeg::MoveTo(x, y) | PathSeg::LineTo(x, y) => {
                *x += dx;
                *y += dy;
            }
            PathSeg::QuadTo(a, b, x, y) => {
                *a += dx;
                *b += dy;
                *x += dx;
                *y += dy;
            }
            PathSeg::CubicTo(a, b, c, d, x, y) => {
                *a += dx;
                *b += dy;
                *c += dx;
                *d += dy;
                *x += dx;
                *y += dy;
            }
            PathSeg::Close => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn affine_composition_rotates_about_the_centre() {
        // A 100 x 50 box rotated 90 degrees about its centre (50, 25).
        let m = Affine::translate(50.0, 25.0)
            .then(Affine::rotate(90.0))
            .then(Affine::translate(-50.0, -25.0));
        let (x, y) = m.apply(0.0, 0.0);
        assert!(
            (x - 75.0).abs() < 1e-4 && (y - -25.0).abs() < 1e-4,
            "{x},{y}"
        );
        assert!(!m.axis_aligned());
        assert!(Affine::scale(-1.0, 2.0).axis_aligned());
    }

    #[test]
    fn alignment_on_an_axis() {
        assert_eq!(
            place(PosSpec::Align(PosAlign::Center), 10.0, 100.0, 20.0, true),
            50.0
        );
        assert_eq!(
            place(PosSpec::Align(PosAlign::End), 10.0, 100.0, 20.0, true),
            90.0
        );
        assert_eq!(
            place(PosSpec::Align(PosAlign::Inside), 10.0, 100.0, 20.0, false),
            90.0
        );
        assert_eq!(
            place(PosSpec::Percent(50_000), 10.0, 100.0, 20.0, true),
            60.0
        );
        assert_eq!(
            place(PosSpec::Offset(-12_700), 10.0, 100.0, 20.0, true),
            9.0
        );
    }

    #[test]
    fn straight_strokes_become_lines() {
        let st = ShapeStroke {
            width: 1.0,
            paint: ShapePaint {
                color: 0x123456,
                alpha: 255,
            },
            dash: Vec::new(),
            cap: StrokeCap::Square,
            join: StrokeJoin::Round,
        };
        let segs = [PathSeg::MoveTo(10.0, 5.0), PathSeg::LineTo(2.0, 5.0)];
        let Some(Item::Line { x0, x1, .. }) = simple_line(&segs, &st) else {
            panic!("line");
        };
        assert_eq!((x0, x1), (1.5, 10.5));
        let diag = [PathSeg::MoveTo(0.0, 0.0), PathSeg::LineTo(5.0, 5.0)];
        assert!(simple_line(&diag, &st).is_none());
    }
}
