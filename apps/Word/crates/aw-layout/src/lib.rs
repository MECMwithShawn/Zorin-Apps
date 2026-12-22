//! Paginated layout for Axentra Word.
//!
//! Input: `aw_model::Document` + `aw_text::FontSystem`. Output: `LayoutDoc`, a list of
//! pages with positioned glyph runs and decorations (for the screen renderer and PDF) plus
//! line geometry for hit-testing, carets and selection. Zoom-independent: all values are
//! points, page origin top-left, y down.
//!
//! CONTRACT (implemented by the layout agent; the public types and signatures are fixed —
//! add fields/functions, do not rename or remove):
//! * Paragraph layout: resolve props (aw-model), itemise by font/fallback, shape (aw-text),
//!   break lines with UAX#14 (unicode-linebreak) honouring CH_LINE_BREAK, tabs (resolved tab
//!   stops + default tab stop from settings, leaders), first-line/hanging indents, list
//!   labels (ListCounters), justification (both/distribute; not the last line or before a
//!   manual line break unless allowed), line spacing (auto multiple / exact / atLeast using
//!   FontSystem::line_metrics of the largest run on the line), super/subscript, small caps,
//!   char spacing, hidden text (zero width unless show_hidden), deleted revisions hidden.
//! * Vertical rules: research/editing-behaviours.md §14 + GAPS.md §0 (spacing collapse
//!   gap = a + max(0, b - A.after) with contextualSpacing; space-before suppressed at the top
//!   of every page except page 1 / section start in compat 15), widow/orphan (2 lines),
//!   keepNext chains, keepLines, pageBreakBefore, CH_PAGE_BREAK, section breaks (nextPage /
//!   continuous / even / odd), headers/footers per section (first/even/default, titlePg),
//!   PAGE / NUMPAGES / SECTIONPAGES fields with pgNumType format/start.
//! * Tables: grid columns (gridCol, tblW, tcW, gridSpan), vMerge, cell margins, borders
//!   (table/cell/table-style base), shading, row heights, repeat header rows, rows split
//!   across pages unless cantSplit, nested tables.
//! * Inline images sized from cx/cy (EMU), sitting on the baseline.
//! * Footnotes (P0 minimum): reference marks superscript; note text at page bottom above
//!   the footer with a 1/3-width separator line; whole note moves with its line.
//! * Incremental: `Layouter` caches per top-level block keyed by `Arc` pointer + width +
//!   a hash of styles/numbering/settings so typing re-lays-out one paragraph.
//! * Every `LineBox` lists caret stops at grapheme boundaries in offset order covering
//!   `start..=end`; the last line of a paragraph includes the paragraph-mark stop at
//!   `paragraph.len()`.
//!
//! Conventions implemented here (also recorded in docs/CONTRACT-CHANGES.md):
//! * A soft-wrapped line's `end` equals the next line's `start` (the shared offset is
//!   disambiguated by `Affinity`). A line that ends in a manual line/page/column break ends
//!   *before* the break character (`end` = its offset) and the next line starts after it.
//!   A page or column break that is the last character of a paragraph keeps the paragraph
//!   mark on the same line (Word 2013+), so that line `ends_paragraph`.
//! * Tab stop positions (custom and default) are measured from the container's left edge
//!   (the column or cell content box), as Word does; a hanging indent is an implicit stop.
//! * Lines of a repeated table header row appear on every page they are drawn on; caret
//!   and line lookups use the first occurrence. Repeats add no `LayoutDoc::headings`
//!   entries and no footnotes (both belong to the first occurrence). A row that does not
//!   fit below the repeated header rows of a fresh page is placed there anyway (it
//!   overflows the page bottom) instead of moving on again.
//! * Tables nested more than 64 levels deep are not laid out (their paragraphs have no
//!   lines); files cannot nest that deep, so this only guards the stack.
//! * Header/footer lines appear on every page; lookups for a header/footer position use the
//!   first page showing that story.

use std::sync::Arc;

mod cache;
mod float;
mod flow;
mod frag;
mod geom;
mod page;
mod para;
mod prepass;
mod table;
mod text;
mod util;

pub use cache::LayoutStats;

use aw_model::{
    Affinity, BlockPath, DocPos, Document, Hyperlink, ImageId, Rgb, Selection, StoryId,
};
use aw_text::{FaceId, FontSystem};

// ---------------------------------------------------------------------------
// Geometry primitives
// ---------------------------------------------------------------------------

/// An axis-aligned rectangle in points (page origin top-left, y down).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
}

impl Rect {
    /// A rectangle from its top-left corner and size.
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Right edge.
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    /// Bottom edge.
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// The point lies inside (left/top edges inclusive, right/bottom exclusive).
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

/// Stroke style of an `Item::Line`. Layout emits double underlines and borders as two
/// `Solid` lines, so `Double` is not produced (it stays for compatibility).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineStyle {
    /// Continuous stroke.
    Solid,
    /// Two parallel strokes (not emitted by layout; see above).
    Double,
    /// Dots of the stroke width.
    Dotted,
    /// Dashes.
    Dashed,
    /// Alternating dash and dot.
    DashDot,
    /// A wave (spelling-style squiggle) of the stroke width.
    Wavy,
}

// ---------------------------------------------------------------------------
// Paint items
// ---------------------------------------------------------------------------

/// One positioned glyph of a [`GlyphRun`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedGlyph {
    /// Glyph id in `GlyphRun::face`.
    pub gid: u16,
    /// Pen position relative to `GlyphRun::origin.0` (points).
    pub x: f32,
    /// Vertical offset from the baseline, points, positive = down.
    pub y: f32,
    /// Advance (points), for text extraction / PDF.
    pub advance: f32,
    /// Byte range of the source characters in `GlyphRun::text` for this glyph's cluster
    /// (start).
    pub text_start: u32,
    /// End of that byte range.
    pub text_end: u32,
}

/// Glyphs in one face/size/colour on one line.
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphRun {
    /// Face to draw with (apply `synthetic_bold`/`synthetic_italic` as aw-text describes).
    pub face: FaceId,
    /// Points.
    pub size: f32,
    /// Concrete colour (layout resolves `auto` against the background).
    pub color: Rgb,
    /// Baseline start in page coordinates.
    pub origin: (f32, f32),
    /// Glyphs in visual order (right-to-left text arrives already reversed).
    pub glyphs: Vec<PlacedGlyph>,
    /// The characters these glyphs came from (after caps transform / symbol mapping).
    pub text: String,
    /// Embolden when drawing (`aw_text::SYNTHETIC_BOLD_STROKE_EM`).
    pub synthetic_bold: bool,
    /// Slant when drawing (`aw_text::SYNTHETIC_ITALIC_SKEW`).
    pub synthetic_italic: bool,
    /// Hyperlink the text belongs to (PDF link annotations, Ctrl+click).
    pub link: Option<Arc<Hyperlink>>,
    /// Which story the run belongs to (headers/footers are dimmed while editing the body).
    pub story: StoryId,
}

/// Kinds of formatting marks and placeholders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    /// ¶ at the end of a paragraph.
    Pilcrow,
    /// · for a space.
    Space,
    /// → for a tab (drawn centred in the tab's extent).
    Tab,
    /// ↵ for a manual line break.
    LineBreak,
    /// "Page Break" dotted line label (also used for column breaks).
    PageBreak,
    /// "Section Break (Next Page)" etc.
    SectionBreak,
    /// Dotted outline for an inline object we cannot render (e.g. an OLE object).
    ObjectPlaceholder,
    /// Where a floating (anchored) object we cannot position is anchored; screen only,
    /// shown with formatting marks like Word's object anchors.
    ObjectAnchor,
    /// Cell end marker ¤.
    CellEnd,
}

/// A paint item, in page coordinates, in paint order.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// Text.
    Glyphs(GlyphRun),
    /// Solid fill: highlight, run/paragraph/cell shading, comment ranges.
    Fill {
        /// Area to fill.
        rect: Rect,
        /// Fill colour.
        color: Rgb,
    },
    /// Underline, strike, borders, footnote separator, change bars. The stroke is centred
    /// on the segment (x0, y0)-(x1, y1).
    Line {
        /// Start x.
        x0: f32,
        /// Start y.
        y0: f32,
        /// End x.
        x1: f32,
        /// End y.
        y1: f32,
        /// Stroke width in points.
        width: f32,
        /// Stroke colour.
        color: Rgb,
        /// Stroke style.
        style: LineStyle,
    },
    /// An inline picture scaled into `rect`.
    Image {
        /// Displayed extent.
        rect: Rect,
        /// Picture in `Document::images`.
        image: ImageId,
    },
    /// A vector shape of a drawing (floating or inline DrawingML shapes, lines, groups).
    Path(Box<ShapePath>),
    /// A picture of a drawing (floating or in a group) shown through `clip`: the whole
    /// picture is scaled into `rect` and only the part inside `clip` is visible (`clip` =
    /// `rect` for an uncropped picture).
    Picture {
        /// Where the whole (uncropped) picture would be drawn.
        rect: Rect,
        /// The visible part.
        clip: Rect,
        /// Picture in `Document::images`.
        image: ImageId,
        /// Story the drawing belongs to.
        story: StoryId,
        /// Drawn behind the text layer (under shading too): `behindDoc` floating objects.
        behind: bool,
    },
    /// Formatting marks / placeholders, drawn by the renderer only when relevant.
    /// `rect` is the extent the mark covers (e.g. a tab's width).
    Mark {
        /// What to draw.
        kind: MarkKind,
        /// Extent of the mark.
        rect: Rect,
        /// Baseline of the line it is on.
        baseline: f32,
        /// Font size of the text it belongs to (points).
        size: f32,
        /// Story it belongs to.
        story: StoryId,
    },
}

// ---------------------------------------------------------------------------
// Vector shapes
// ---------------------------------------------------------------------------

/// One command of a [`ShapePath`], in page coordinates (points).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathSeg {
    /// Start a new subpath.
    MoveTo(f32, f32),
    /// Straight line to the point.
    LineTo(f32, f32),
    /// Quadratic Bézier: control point, end point.
    QuadTo(f32, f32, f32, f32),
    /// Cubic Bézier: two control points, end point.
    CubicTo(f32, f32, f32, f32, f32, f32),
    /// Close the current subpath.
    Close,
}

/// A colour with opacity (0 transparent .. 255 opaque).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShapePaint {
    /// Colour.
    pub color: Rgb,
    /// Opacity.
    pub alpha: u8,
}

/// Line ends of a [`ShapeStroke`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrokeCap {
    /// Ends exactly at the end points.
    Butt,
    /// Half a width round past the end points.
    Round,
    /// Half a width square past the end points.
    Square,
}

/// Corners of a [`ShapeStroke`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrokeJoin {
    /// Pointed corners.
    Miter,
    /// Rounded corners.
    Round,
    /// Cut-off corners.
    Bevel,
}

/// The outline of a [`ShapePath`].
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeStroke {
    /// Width in points (0 = the thinnest line the device can show).
    pub width: f32,
    /// Colour and opacity.
    pub paint: ShapePaint,
    /// Dash and gap lengths in points, alternating, starting with a dash (empty = solid).
    pub dash: Vec<f32>,
    /// Line ends.
    pub cap: StrokeCap,
    /// Corners.
    pub join: StrokeJoin,
}

/// A filled and/or stroked vector path of a drawing.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapePath {
    /// Subpaths in page coordinates.
    pub segs: Vec<PathSeg>,
    /// Interior paint (`None` = not filled).
    pub fill: Option<ShapePaint>,
    /// Fill rule: even-odd (`true`) or non-zero.
    pub even_odd: bool,
    /// Outline (`None` = not stroked).
    pub stroke: Option<ShapeStroke>,
    /// Story the drawing belongs to (headers/footers are dimmed while editing the body).
    pub story: StoryId,
    /// Drawn behind the text layer (under shading too): `behindDoc` floating objects.
    pub behind: bool,
}

impl ShapePath {
    /// Bounding box of the path's points (control points included), widened by half the
    /// stroke width. `None` for an empty path or one with non-finite coordinates.
    pub fn bounds(&self) -> Option<Rect> {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        let mut add = |x: f32, y: f32| {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        };
        for s in &self.segs {
            match *s {
                PathSeg::MoveTo(x, y) | PathSeg::LineTo(x, y) => add(x, y),
                PathSeg::QuadTo(a, b, x, y) => {
                    add(a, b);
                    add(x, y);
                }
                PathSeg::CubicTo(a, b, c, d, x, y) => {
                    add(a, b);
                    add(c, d);
                    add(x, y);
                }
                PathSeg::Close => {}
            }
        }
        if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) || x0 > x1 {
            return None;
        }
        let pad = self.stroke.as_ref().map_or(0.0, |s| s.width.max(0.0) / 2.0);
        Some(Rect::new(
            x0 - pad,
            y0 - pad,
            x1 - x0 + 2.0 * pad,
            y1 - y0 + 2.0 * pad,
        ))
    }
}

// ---------------------------------------------------------------------------
// Geometry for interaction
// ---------------------------------------------------------------------------

/// Address of a line: `LayoutDoc::pages[page].lines[line]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LineIdx {
    /// Page index.
    pub page: u32,
    /// Index into that page's `lines`.
    pub line: u32,
}

/// Geometry of one laid-out line, for hit-testing, carets and selection.
#[derive(Clone, Debug, PartialEq)]
pub struct LineBox {
    /// Story of the paragraph.
    pub story: StoryId,
    /// Paragraph path in that story.
    pub path: BlockPath,
    /// Byte range of the paragraph text on this line (`end` includes trailing spaces;
    /// see the crate docs for manual breaks).
    pub start: u32,
    /// End of that byte range.
    pub end: u32,
    /// Last line of the paragraph (owns the paragraph-mark caret stop).
    pub ends_paragraph: bool,
    /// Line box: x/w = the paragraph's text column for this line (between indents),
    /// y/h = line top and height including line spacing.
    pub rect: Rect,
    /// Absolute baseline y.
    pub baseline: f32,
    /// Top of the text itself (baseline minus the tallest ascent), for the caret.
    pub text_top: f32,
    /// Height of the text itself (ascent+descent of the tallest run), for caret height.
    pub text_height: f32,
    /// Caret stops `(offset, x)` in offset order, covering `start..=end` (absolute x).
    pub carets: Vec<(u32, f32)>,
    /// Enclosing table cell rectangle when the paragraph is in a table.
    pub cell: Option<Rect>,
}

/// An inline object's box (for click-to-select images).
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectBox {
    /// Story of the paragraph.
    pub story: StoryId,
    /// Paragraph path.
    pub path: BlockPath,
    /// Offset of the CH_OBJECT character.
    pub offset: u32,
    /// Displayed extent (page coordinates).
    pub rect: Rect,
    /// The picture, when the object is one.
    pub image: Option<ImageId>,
}

/// A laid-out table cell (for cell selection, borders hit-testing, column resize).
#[derive(Clone, Debug, PartialEq)]
pub struct CellBox {
    /// Story of the table.
    pub story: StoryId,
    /// Path of the table block.
    pub table: BlockPath,
    /// Row index in the model.
    pub row: usize,
    /// Cell index in the model row.
    pub cell: usize,
    /// Cell rectangle on this page (one per page fragment of a split row).
    pub rect: Rect,
}

/// Heading entry for the Navigation pane and PDF bookmarks.
#[derive(Clone, Debug, PartialEq)]
pub struct HeadingEntry {
    /// 0-based outline level (Heading 1 = 0).
    pub level: u8,
    /// Visible heading text (whitespace collapsed).
    pub text: String,
    /// Page index of the first line.
    pub page: usize,
    /// Top of the first line on that page.
    pub y: f32,
    /// Paragraph path in the body.
    pub path: BlockPath,
}

/// One laid-out page.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    /// Index in `LayoutDoc::pages`.
    pub index: usize,
    /// Page width in points.
    pub width: f32,
    /// Page height in points.
    pub height: f32,
    /// Index into `Document::sections()`.
    pub section: usize,
    /// Number shown by PAGE (after pgNumType start).
    pub number: u32,
    /// `number` formatted with the section's `pgNumType fmt`.
    pub number_text: String,
    /// The text area (between margins).
    pub body: Rect,
    /// Header area (for click-to-edit and dimming): the top margin strip.
    pub header: Rect,
    /// Footer area: the bottom margin strip.
    pub footer: Rect,
    /// Paint order.
    pub items: Vec<Item>,
    /// Lines in document order (body, then header/footer/notes stories).
    pub lines: Vec<LineBox>,
    /// Inline objects (pictures, placeholders) on this page.
    pub objects: Vec<ObjectBox>,
    /// Table cell fragments on this page.
    pub cells: Vec<CellBox>,
}

/// Which lines a hit test may return.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitScope {
    /// Body text (clicks in header/footer areas map to the nearest body line).
    Body,
    /// Only the given header/footer story (header/footer editing mode).
    Story(StoryId),
    /// Whatever is under the point.
    Any,
}

/// Result of a hit test.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// Caret position under the point.
    pub pos: DocPos,
    /// `Upstream` when the point is past the end of a soft-wrapped line.
    pub affinity: Affinity,
    /// The line that was hit.
    pub line: LineIdx,
    /// The point is in the left selection bar (left of the text column).
    pub in_selection_bar: bool,
    /// The point is over an inline object (image) at this offset.
    pub object: Option<u32>,
}

/// Where to draw the caret.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaretGeom {
    /// Page index.
    pub page: usize,
    /// Caret x (page coordinates).
    pub x: f32,
    /// Caret top.
    pub top: f32,
    /// Caret height (text height of the line).
    pub height: f32,
    /// The line the caret is on.
    pub line: LineIdx,
}

/// Options that change what layout produces.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutOptions {
    /// Show ¶ and other formatting marks (emits `Item::Mark`s; never changes line breaks).
    pub show_marks: bool,
    /// Lay out and draw hidden text (with a dotted underline) instead of collapsing it.
    pub show_hidden_text: bool,
}

/// A laid-out document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutDoc {
    /// Pages in order.
    pub pages: Vec<Page>,
    /// Headings (outline levels) in document order.
    pub headings: Vec<HeadingEntry>,
}

impl LayoutDoc {
    /// The line at `idx`.
    ///
    /// # Panics
    /// When `idx` does not address a line of this layout.
    pub fn line(&self, idx: LineIdx) -> &LineBox {
        &self.pages[idx.page as usize].lines[idx.line as usize]
    }

    /// Map a point on `page` to a document position.
    ///
    /// Points between lines map to the nearest line, points past a line's end to its end,
    /// points inside a table cell to that cell's lines, and points left of the text area
    /// set `in_selection_bar`. `None` when the page has no line in scope.
    pub fn hit_test(&self, page: usize, x: f32, y: f32, scope: HitScope) -> Option<Hit> {
        self.hit_test_impl(page, x, y, scope)
    }

    /// Caret rectangle for a position.
    /// `None` when the paragraph is not laid out (unknown path or story).
    pub fn caret(&self, pos: &DocPos, affinity: Affinity) -> Option<CaretGeom> {
        self.caret_impl(pos, affinity)
    }

    /// The line containing a position (affinity picks the line at a soft wrap).
    pub fn line_of(&self, pos: &DocPos, affinity: Affinity) -> Option<LineIdx> {
        self.line_of_impl(pos, affinity)
    }

    /// The visually next/previous line in the same story for Up/Down at `goal_x`
    /// (inside tables: the next line in the cell, then the cell below).
    /// Moves across pages; headers/footers stay on their page. `None` at the end of the
    /// story.
    pub fn line_below(&self, line: LineIdx, goal_x: f32) -> Option<LineIdx> {
        self.line_step(line, goal_x, true)
    }

    /// The visually previous line (see [`LayoutDoc::line_below`]; moving up into a table
    /// lands on the last line of the cell under `goal_x`).
    pub fn line_above(&self, line: LineIdx, goal_x: f32) -> Option<LineIdx> {
        self.line_step(line, goal_x, false)
    }

    /// Closest caret position on a line to `x` (a point left of a glyph's centre maps before
    /// it). Past the end of a soft-wrapped line the result is the line end, `Upstream`.
    pub fn pos_at_x(&self, line: LineIdx, x: f32) -> (DocPos, Affinity) {
        self.pos_at_x_impl(line, x)
    }

    /// Highlight rectangles `(page, rect)` for a selection (handles cell selections).
    ///
    /// One rectangle per line fragment. A selected paragraph mark extends its line's
    /// rectangle to the right edge of the paragraph's text column; a selected manual break
    /// adds a small block. Cell selections return the selected cells' rectangles.
    pub fn selection_rects(&self, doc: &Document, sel: &Selection) -> Vec<(usize, Rect)> {
        self.selection_rects_impl(doc, sel)
    }

    /// Underline geometry `(page, x0, x1, baseline)` for a text range of one paragraph
    /// (spelling squiggles, find highlights).
    pub fn range_geometry(
        &self,
        story: StoryId,
        path: &BlockPath,
        start: u32,
        end: u32,
    ) -> Vec<(usize, f32, f32, f32)> {
        self.range_geometry_impl(story, path, start, end)
    }

    /// Page showing a position.
    pub fn page_of(&self, pos: &DocPos) -> Option<usize> {
        self.caret(pos, Affinity::Downstream).map(|c| c.page)
    }
}

/// Incremental layout engine. Keep one per open document.
///
/// Caches the layout of every top-level block keyed by its `Arc` pointer, width and
/// context (list label, note numbers, ...), so after an edit only the changed blocks are
/// laid out again; pagination always runs over the whole document (it is cheap).
pub struct Layouter {
    engine: cache::Engine,
}

impl std::fmt::Debug for Layouter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Layouter")
            .field("stats", &self.engine.stats)
            .finish_non_exhaustive()
    }
}

impl Layouter {
    /// An empty layouter (no cache).
    pub fn new() -> Self {
        Self {
            engine: cache::Engine::default(),
        }
    }

    /// Lay out the whole document (re-using cached paragraph layouts).
    pub fn layout(
        &mut self,
        doc: &Document,
        fonts: &FontSystem,
        opts: &LayoutOptions,
    ) -> Arc<LayoutDoc> {
        Arc::new(self.engine.layout(doc, fonts, opts))
    }

    /// Drop every cached layout, e.g. after fonts were added to the `FontSystem`
    /// (`FontSystem::add_font_*` changes font resolution without the layouter noticing).
    pub fn invalidate(&mut self) {
        self.engine.clear();
    }

    /// How much of the last [`Layouter::layout`] call came from the cache.
    pub fn stats(&self) -> LayoutStats {
        self.engine.stats
    }
}

impl Default for Layouter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send_sync<T: Send + Sync>() {}
    fn send<T: Send>() {}

    #[test]
    fn thread_safety() {
        send_sync::<LayoutDoc>();
        send::<Layouter>();
    }

    #[test]
    fn rect_helpers() {
        let r = Rect::new(1.0, 2.0, 3.0, 4.0);
        assert_eq!((r.right(), r.bottom()), (4.0, 6.0));
        assert!(r.contains(1.0, 2.0));
        assert!(!r.contains(4.0, 6.0));
    }

    #[test]
    fn empty_layout_queries_do_not_panic() {
        let l = LayoutDoc::default();
        assert!(l.hit_test(0, 1.0, 1.0, HitScope::Any).is_none());
        assert!(l.caret(&DocPos::body(0, 0), Affinity::Downstream).is_none());
        assert!(l.page_of(&DocPos::body(0, 0)).is_none());
        assert!(
            l.range_geometry(StoryId::Body, &BlockPath::top(0), 0, 1)
                .is_empty()
        );
    }
}
