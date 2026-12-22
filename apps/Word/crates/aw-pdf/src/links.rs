//! Link annotations from `GlyphRun::link`.
//!
//! Runs of one hyperlink that follow each other on a line are merged into one rectangle
//! (a link that wraps gets one rectangle per line). External URLs become URI actions;
//! internal links (`w:anchor`) jump to the bookmark's line.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::ops::Range;
use std::sync::Arc;

use aw_layout::{GlyphRun, Item, LayoutDoc, Page};
use aw_model::{BlockPath, Document, Hyperlink, MarkerKind, StoryId};
use aw_text::{FaceId, FontSystem};
use krilla::action::{Action, LinkAction};
use krilla::annotation::{Annotation, LinkAnnotation, Target};
use krilla::destination::{Destination, XyzDestination};
use krilla::geom::{self, Point};

/// URIs longer than this (bytes) are not written (PDF strings are limited to 32767 bytes).
const MAX_URI_LEN: usize = 8192;
/// Link rectangles and destinations beyond this (points) are garbage and dropped/clamped
/// (the same bound the painter uses for drawing).
const COORD_LIMIT: f32 = 1.0e6;
/// Alt text (`/Contents`) is cut to this many chars.
const MAX_ALT_CHARS: usize = 512;

/// Where a link goes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LinkTarget {
    /// URI action.
    Uri(String),
    /// A position on an exported page (0-based index in the output).
    Page { page: usize, x: f32, y: f32 },
}

/// One link annotation: rectangle in page coordinates (y down) and its target.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LinkSpec {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub target: LinkTarget,
    pub alt: String,
}

impl LinkSpec {
    pub(crate) fn annotation(&self) -> Option<Annotation> {
        let rect = geom::Rect::from_ltrb(self.x0, self.y0, self.x1, self.y1)?;
        let target = match &self.target {
            LinkTarget::Uri(uri) => Target::Action(Action::Link(LinkAction::new(uri.clone()))),
            LinkTarget::Page { page, x, y } => Target::Destination(Destination::Xyz(
                XyzDestination::new(*page, Point::from_xy(*x, *y)),
            )),
        };
        let alt = (!self.alt.is_empty()).then(|| self.alt.clone());
        Some(Annotation::new_link(LinkAnnotation::new(rect, target), alt))
    }
}

/// The extent of one linked glyph run.
#[derive(Clone, Debug)]
pub(crate) struct Segment {
    pub link: Arc<Hyperlink>,
    pub story: StoryId,
    pub baseline: f32,
    pub size: f32,
    pub x0: f32,
    pub x1: f32,
    pub top: f32,
    pub bottom: f32,
}

impl Segment {
    /// Same hyperlink, same line, touching or nearly touching horizontally.
    fn continues(&self, next: &Segment) -> bool {
        let same_link = Arc::ptr_eq(&self.link, &next.link)
            || (self.link.url == next.link.url && self.link.anchor == next.link.anchor);
        let size = self.size.max(next.size);
        let gap = (next.x0 - self.x1).max(self.x0 - next.x1);
        same_link
            && self.story == next.story
            && (self.baseline - next.baseline).abs() <= 0.5 * size
            && gap <= 0.5 * size
    }

    fn extend(&mut self, next: &Segment) {
        self.x0 = self.x0.min(next.x0);
        self.x1 = self.x1.max(next.x1);
        self.top = self.top.min(next.top);
        self.bottom = self.bottom.max(next.bottom);
        self.size = self.size.max(next.size);
    }
}

/// Merge linked segments in paint order. `None` stands for a glyph run without a link,
/// which ends the current rectangle.
pub(crate) fn merge(segments: impl IntoIterator<Item = Option<Segment>>) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    let mut current: Option<Segment> = None;
    for seg in segments {
        match (seg, current.as_mut()) {
            (None, _) => out.extend(current.take()),
            (Some(seg), Some(cur)) if cur.continues(&seg) => cur.extend(&seg),
            (Some(seg), _) => out.extend(current.replace(seg)),
        }
    }
    out.extend(current);
    out
}

/// Builds the link annotations of exported pages.
pub(crate) struct Links<'a> {
    fonts: &'a FontSystem,
    anchors: Anchors<'a>,
    /// Absolute layout page indices being exported (output page = index - start).
    exported: Range<usize>,
    metrics: HashMap<(FaceId, u32), (f32, f32)>,
}

impl<'a> Links<'a> {
    pub(crate) fn new(
        layout: &'a LayoutDoc,
        doc: &'a Document,
        fonts: &'a FontSystem,
        exported: Range<usize>,
    ) -> Self {
        Self {
            fonts,
            anchors: Anchors::new(doc, layout),
            exported,
            metrics: HashMap::new(),
        }
    }

    /// Link annotations of one page.
    pub(crate) fn page_links(&mut self, page: &Page) -> Vec<LinkSpec> {
        let runs = page.items.iter().filter_map(|item| match item {
            Item::Glyphs(run) => Some(run),
            _ => None,
        });
        let segments: Vec<Option<Segment>> = runs
            .filter_map(|run| match &run.link {
                None => Some(None),
                // A linked run without a usable extent neither adds nor breaks a rectangle.
                Some(link) => self.segment(run, link).map(Some),
            })
            .collect();
        merge(segments)
            .into_iter()
            .filter_map(|seg| {
                let target = self.target(&seg.link)?;
                let alt = alt_text(&seg.link);
                Some(LinkSpec {
                    x0: seg.x0,
                    y0: seg.top,
                    x1: seg.x1,
                    y1: seg.bottom,
                    target,
                    alt,
                })
            })
            .collect()
    }

    fn segment(&mut self, run: &GlyphRun, link: &Arc<Hyperlink>) -> Option<Segment> {
        let size = run.size;
        if !(size.is_finite() && size > 0.0) {
            return None;
        }
        let (ox, oy) = run.origin;
        let (mut x0, mut x1) = (f32::INFINITY, f32::NEG_INFINITY);
        for g in &run.glyphs {
            let advance = if g.advance.is_finite() {
                g.advance
            } else {
                0.0
            };
            if g.x.is_finite() {
                x0 = x0.min(g.x.min(g.x + advance));
                x1 = x1.max(g.x.max(g.x + advance));
            }
        }
        let (x0, x1) = (ox + x0, ox + x1);
        let (ascent, descent) = self.ascent_descent(run.face, size);
        let (top, bottom) = (oy - ascent, oy + descent);
        let sane = |v: f32| v.is_finite() && v.abs() <= COORD_LIMIT;
        if !([x0, x1, top, bottom].into_iter().all(sane) && x1 > x0 && bottom > top) {
            return None;
        }
        Some(Segment {
            link: link.clone(),
            story: run.story,
            baseline: oy,
            size,
            x0,
            x1,
            top,
            bottom,
        })
    }

    fn ascent_descent(&mut self, face: FaceId, size: f32) -> (f32, f32) {
        let fonts = self.fonts;
        *self
            .metrics
            .entry((face, size.to_bits()))
            .or_insert_with(|| {
                let requested = fonts.face_info(face).requested;
                let m = fonts.line_metrics(face, size, &requested);
                let sane = |v: f32, default: f32| {
                    if v.is_finite() && v >= 0.0 {
                        v
                    } else {
                        default
                    }
                };
                (sane(m.ascent, 0.8 * size), sane(m.descent, 0.2 * size))
            })
    }

    fn target(&mut self, link: &Hyperlink) -> Option<LinkTarget> {
        let mut anchor = link
            .anchor
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty());
        let url = link.url.as_deref().map(str::trim).filter(|u| !u.is_empty());
        match url.map(|u| u.strip_prefix('#')) {
            // "#name" is a jump inside this document (a relationship target some writers
            // use instead of w:anchor), not a relative URI.
            Some(Some(fragment)) if anchor.is_none() => {
                anchor = Some(fragment.trim()).filter(|a| !a.is_empty());
            }
            Some(_) => return uri(url?, anchor).map(LinkTarget::Uri),
            None => {}
        }
        let (page, x, y) = self.anchors.find(anchor?)?;
        let page = page
            .checked_sub(self.exported.start)
            .filter(|_| self.exported.contains(&page))?;
        Some(LinkTarget::Page { page, x, y })
    }
}

/// A URI for a link action: `url` (plus `#anchor` when it has no fragment yet) with
/// spaces, controls and non-ASCII bytes percent-encoded (PDF URIs are 7-bit ASCII).
pub(crate) fn uri(url: &str, anchor: Option<&str>) -> Option<String> {
    let url = url.trim();
    if url.is_empty() || url.len() > MAX_URI_LEN {
        return None;
    }
    let mut out = String::with_capacity(url.len() + 8);
    percent_encode(url, &mut out);
    if let Some(anchor) = anchor.filter(|a| !a.is_empty())
        && !url.contains('#')
    {
        out.push('#');
        percent_encode(anchor, &mut out);
    }
    Some(out)
}

fn percent_encode(s: &str, out: &mut String) {
    for b in s.bytes() {
        if (0x21..0x7F).contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
}

fn alt_text(link: &Hyperlink) -> String {
    let source = link
        .tooltip
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .or(link.url.as_deref())
        .or(link.anchor.as_deref())
        .unwrap_or_default();
    crate::meta::clean_text(source, MAX_ALT_CHARS)
}

/// Bookmark positions in the layout, built on first use.
pub(crate) struct Anchors<'a> {
    doc: &'a Document,
    layout: &'a LayoutDoc,
    /// Lower-cased bookmark name -> paragraph and offset of its start.
    bookmarks: Option<HashMap<String, (BlockPath, u32)>>,
    /// Body paragraph -> its lines.
    lines: Option<HashMap<BlockPath, Vec<LineAt>>>,
}

impl<'a> Anchors<'a> {
    pub(crate) fn new(doc: &'a Document, layout: &'a LayoutDoc) -> Self {
        Self {
            doc,
            layout,
            bookmarks: None,
            lines: None,
        }
    }

    /// `(absolute page, x, y)` of the line holding bookmark `name` (case-insensitive, as
    /// Word treats bookmark names). `_top` is the top of the first page.
    pub(crate) fn find(&mut self, name: &str) -> Option<(usize, f32, f32)> {
        if name.eq_ignore_ascii_case("_top") {
            return (!self.layout.pages.is_empty()).then_some((0, 0.0, 0.0));
        }
        let doc = self.doc;
        let bookmarks = self.bookmarks.get_or_insert_with(|| collect_bookmarks(doc));
        let (path, offset) = bookmarks.get(&name.to_lowercase())?;
        let layout = self.layout;
        let lines = self.lines.get_or_insert_with(|| collect_lines(layout));
        let candidates = lines.get(path)?;
        // The line the bookmark starts on: the one with the greatest start at or before its
        // offset (an offset at a soft wrap belongs to the next line). The first of equal
        // lines wins, so a repeated table header row resolves to its first occurrence.
        let mut line = candidates.first()?;
        for l in candidates {
            if l.start <= *offset && (line.start > *offset || l.start > line.start) {
                line = l;
            }
        }
        let sane = |v: f32| {
            if v.is_finite() {
                v.clamp(-COORD_LIMIT, COORD_LIMIT)
            } else {
                0.0
            }
        };
        Some((line.page, sane(line.x), sane(line.y)))
    }
}

fn collect_bookmarks(doc: &Document) -> HashMap<String, (BlockPath, u32)> {
    let mut out = HashMap::new();
    for path in doc.body.paragraph_paths() {
        let Some(p) = doc.body.paragraph(&path) else {
            continue;
        };
        for m in &p.markers {
            if let MarkerKind::BookmarkStart { name, .. } = &m.kind {
                out.entry(name.to_lowercase())
                    .or_insert_with(|| (path.clone(), m.offset));
            }
        }
    }
    out
}

/// Where one body line of a paragraph is: page, first byte, top-left of its box.
#[derive(Clone, Copy, Debug)]
struct LineAt {
    page: usize,
    start: u32,
    x: f32,
    y: f32,
}

fn collect_lines(layout: &LayoutDoc) -> HashMap<BlockPath, Vec<LineAt>> {
    let mut out: HashMap<BlockPath, Vec<LineAt>> = HashMap::new();
    for (index, page) in layout.pages.iter().enumerate() {
        for line in page.lines.iter().filter(|l| l.story == StoryId::Body) {
            out.entry(line.path.clone()).or_default().push(LineAt {
                page: index,
                start: line.start,
                x: line.rect.x,
                y: line.rect.y,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(url: &str) -> Arc<Hyperlink> {
        Arc::new(Hyperlink {
            url: Some(url.into()),
            anchor: None,
            tooltip: None,
            history: true,
            extra_attrs: Vec::new(),
        })
    }

    fn seg(link: &Arc<Hyperlink>, baseline: f32, x0: f32, x1: f32) -> Segment {
        Segment {
            link: link.clone(),
            story: StoryId::Body,
            baseline,
            size: 11.0,
            x0,
            x1,
            top: baseline - 10.0,
            bottom: baseline + 3.0,
        }
    }

    #[test]
    fn adjacent_runs_on_a_line_merge() {
        let a = link("https://example.com/");
        let merged = merge([
            Some(seg(&a, 100.0, 72.0, 100.0)),
            Some(seg(&a, 100.0, 100.0, 140.0)),
            // A raised (superscript) run of the same link still belongs to the line.
            Some(seg(&a, 97.0, 140.0, 150.0)),
        ]);
        assert_eq!(merged.len(), 1);
        assert_eq!((merged[0].x0, merged[0].x1), (72.0, 150.0));
        assert_eq!(merged[0].top, 87.0);
    }

    #[test]
    fn line_breaks_other_links_and_plain_runs_split() {
        let a = link("https://a.example/");
        let b = link("https://b.example/");
        let same_as_a = link("https://a.example/");
        let merged = merge([
            Some(seg(&a, 100.0, 72.0, 200.0)),
            // Wrapped onto the next line.
            Some(seg(&a, 114.0, 72.0, 90.0)),
            // Different URL right after.
            Some(seg(&b, 114.0, 90.0, 120.0)),
            // Plain text, then the same URL again (separate hyperlink object, equal target).
            None,
            Some(seg(&same_as_a, 114.0, 125.0, 140.0)),
            Some(seg(&a, 114.0, 140.0, 150.0)),
            // Far away on the same line: a separate rectangle.
            Some(seg(&a, 114.0, 300.0, 320.0)),
        ]);
        let spans: Vec<_> = merged.iter().map(|s| (s.baseline, s.x0, s.x1)).collect();
        assert_eq!(
            spans,
            vec![
                (100.0, 72.0, 200.0),
                (114.0, 72.0, 90.0),
                (114.0, 90.0, 120.0),
                (114.0, 125.0, 150.0),
                (114.0, 300.0, 320.0),
            ]
        );
    }

    #[test]
    fn uris_are_ascii() {
        assert_eq!(
            uri(" https://example.com/a b ", None).as_deref(),
            Some("https://example.com/a%20b")
        );
        assert_eq!(
            uri("https://例え.jp/", None).as_deref(),
            Some("https://%E4%BE%8B%E3%81%88.jp/")
        );
        assert_eq!(
            uri("doc.docx", Some("Section 2")).as_deref(),
            Some("doc.docx#Section%202")
        );
        assert_eq!(
            uri("https://x.org/#top", Some("other")).as_deref(),
            Some("https://x.org/#top")
        );
        assert_eq!(
            uri("https://x.org/%41", None).as_deref(),
            Some("https://x.org/%41")
        );
        assert_eq!(uri("a\u{7}b", None).as_deref(), Some("a%07b"));
        assert_eq!(uri("   ", None), None);
        assert_eq!(uri(&"x".repeat(MAX_URI_LEN + 1), None), None);
    }

    fn body_line(page: usize, start: u32, end: u32, y: f32) -> (usize, aw_layout::LineBox) {
        let line = aw_layout::LineBox {
            story: StoryId::Body,
            path: BlockPath::top(0),
            start,
            end,
            ends_paragraph: false,
            rect: aw_layout::Rect::new(72.0, y, 468.0, 14.0),
            baseline: y + 11.0,
            text_top: y,
            text_height: 13.4,
            carets: Vec::new(),
            cell: None,
        };
        (page, line)
    }

    fn layout_with(lines: Vec<(usize, aw_layout::LineBox)>) -> LayoutDoc {
        let mut layout = LayoutDoc::default();
        for (page, line) in lines {
            while layout.pages.len() <= page {
                layout.pages.push(aw_layout::Page {
                    index: layout.pages.len(),
                    width: 612.0,
                    height: 792.0,
                    section: 0,
                    number: 1,
                    number_text: "1".into(),
                    body: Default::default(),
                    header: Default::default(),
                    footer: Default::default(),
                    items: Vec::new(),
                    lines: Vec::new(),
                    objects: Vec::new(),
                    cells: Vec::new(),
                });
            }
            layout.pages[page].lines.push(line);
        }
        layout
    }

    fn doc_with_bookmarks(marks: &[(&str, u32)]) -> Document {
        let mut doc = aw_model::testing::doc_with_paragraphs(&["first line second line third"]);
        let p = aw_model::testing::body_paragraph_mut(&mut doc, 0);
        for (i, (name, offset)) in marks.iter().enumerate() {
            p.markers.push(aw_model::Marker {
                offset: *offset,
                kind: MarkerKind::BookmarkStart {
                    id: i as i64,
                    name: (*name).into(),
                },
            });
        }
        doc
    }

    #[test]
    fn bookmarks_resolve_to_the_line_they_start_on() {
        // Line 1 holds 0..11 ("first line "), line 2 11..23 on the next page, line 3 23..28.
        let doc = doc_with_bookmarks(&[("Start", 0), ("Wrap", 11), ("Mid", 15), ("End", 28)]);
        let layout = layout_with(vec![
            body_line(0, 0, 11, 700.0),
            body_line(1, 11, 23, 72.0),
            body_line(1, 23, 28, 86.0),
        ]);
        let mut anchors = Anchors::new(&doc, &layout);
        assert_eq!(anchors.find("start"), Some((0, 72.0, 700.0)));
        // At a soft wrap the bookmark is on the next line (next page here).
        assert_eq!(anchors.find("WRAP"), Some((1, 72.0, 72.0)));
        assert_eq!(anchors.find("Mid"), Some((1, 72.0, 72.0)));
        assert_eq!(anchors.find("End"), Some((1, 72.0, 86.0)));
        assert_eq!(anchors.find("_top"), Some((0, 0.0, 0.0)));
        assert_eq!(anchors.find("missing"), None);
    }

    #[test]
    fn repeated_lines_resolve_to_the_first_occurrence() {
        // A repeated table header row lays out the same paragraph on every page.
        let doc = doc_with_bookmarks(&[("Head", 3)]);
        let layout = layout_with(vec![
            body_line(0, 0, 28, 72.0),
            body_line(1, 0, 28, 72.0),
            body_line(2, 0, 28, 72.0),
        ]);
        assert_eq!(
            Anchors::new(&doc, &layout).find("head"),
            Some((0, 72.0, 72.0))
        );
    }

    #[test]
    fn hash_urls_are_internal_jumps_and_garbage_positions_are_clamped() {
        let doc = doc_with_bookmarks(&[("Target", 0)]);
        let mut far = body_line(0, 0, 28, f32::NAN);
        far.1.rect.x = 1.0e30;
        let layout = layout_with(vec![far]);
        let fonts = FontSystem::with_font_dirs(&[]);
        let mut links = Links::new(&layout, &doc, &fonts, 0..1);
        let hash = Hyperlink {
            url: Some(" #Target ".into()),
            anchor: None,
            tooltip: None,
            history: false,
            extra_attrs: Vec::new(),
        };
        assert_eq!(
            links.target(&hash),
            Some(LinkTarget::Page {
                page: 0,
                x: COORD_LIMIT,
                y: 0.0
            })
        );
        let empty_fragment = Hyperlink {
            url: Some("#".into()),
            ..hash.clone()
        };
        assert_eq!(links.target(&empty_fragment), None);
        let external = Hyperlink {
            url: Some("https://example.com/#Target".into()),
            ..hash
        };
        assert_eq!(
            links.target(&external),
            Some(LinkTarget::Uri("https://example.com/#Target".into()))
        );
    }

    #[test]
    fn link_segments_with_garbage_extents_are_dropped() {
        let fonts = FontSystem::with_font_dirs(&[]);
        let layout = LayoutDoc::default();
        let doc = aw_model::testing::doc_with_paragraphs(&["x"]);
        let mut links = Links::new(&layout, &doc, &fonts, 0..0);
        let l = link("https://example.com/");
        let mut run = GlyphRun {
            face: FaceId(0),
            size: 10.0,
            color: 0,
            origin: (72.0, 100.0),
            glyphs: vec![aw_layout::PlacedGlyph {
                gid: 1,
                x: 0.0,
                y: 0.0,
                advance: 5.0,
                text_start: 0,
                text_end: 1,
            }],
            text: "x".into(),
            synthetic_bold: false,
            synthetic_italic: false,
            link: Some(l.clone()),
            story: StoryId::Body,
        };
        let seg = links.segment(&run, &l).expect("ordinary run");
        assert_eq!((seg.x0, seg.x1), (72.0, 77.0));
        assert!(seg.top < 100.0 && seg.bottom > 100.0);
        run.origin = (1.0e30, 100.0);
        assert!(links.segment(&run, &l).is_none());
        run.origin = (72.0, -1.0e30);
        assert!(links.segment(&run, &l).is_none());
    }

    #[test]
    fn alt_text_prefers_tooltip() {
        let mut l = Hyperlink {
            url: Some("https://example.com".into()),
            anchor: None,
            tooltip: Some("  Visit\tus ".into()),
            history: false,
            extra_attrs: Vec::new(),
        };
        assert_eq!(alt_text(&l), "Visit us");
        l.tooltip = None;
        assert_eq!(alt_text(&l), "https://example.com");
        l.url = None;
        l.anchor = Some("_Toc1".into());
        assert_eq!(alt_text(&l), "_Toc1");
    }
}
