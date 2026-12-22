//! Page geometry per section, header/footer selection and layout, footnote areas, and the
//! final assembly of a [`Page`].

use std::collections::HashMap;
use std::sync::Arc;

use aw_model::{
    Block, Document, HdrFtrKind, HfId, InlineObject, Note, NoteId, RunProps, SectionProps,
    SectionStart, Story, StoryId, format_page_number,
};
use aw_text::FontSystem;

use crate::frag::Frag;
use crate::para::{Env, FieldNums};
use crate::prepass::story_entries;
use crate::table::{Stack, StackSpec, stack_blocks, stack_frag};
use crate::text::TextCache;
use crate::util::{EPS, MAX_EXTENT, clamp_len, pos_len, tw};
use crate::{Item, LayoutOptions, LineStyle, Page, Rect};

/// Index of a header/footer kind in per-kind arrays.
pub(crate) fn kind_index(k: HdrFtrKind) -> usize {
    match k {
        HdrFtrKind::Default => 0,
        HdrFtrKind::First => 1,
        HdrFtrKind::Even => 2,
    }
}

/// Everything about a section's pages, in points.
#[derive(Clone, Debug)]
pub(crate) struct SectionGeom {
    pub page_w: f32,
    pub page_h: f32,
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
    /// Negative `w:top`/`w:bottom`: exact margins, headers/footers never push the body.
    pub exact_top: bool,
    pub exact_bottom: bool,
    pub header_dist: f32,
    pub footer_dist: f32,
    pub gutter: f32,
    pub text_w: f32,
    /// Columns: (x relative to the body left, width).
    pub columns: Vec<(f32, f32)>,
    pub separator: bool,
    /// `w:vAlign` of the page: 0 = top, 0.5 = centre, 1 = bottom.
    pub v_align: f32,
    pub start: SectionStart,
    pub title_page: bool,
    pub num_start: Option<u32>,
    pub num_fmt: Option<String>,
    /// Effective header/footer ids per kind (Default, First, Even), inherited from earlier
    /// sections when a section does not define a kind.
    pub headers: [Option<HfId>; 3],
    pub footers: [Option<HfId>; 3],
    /// Content heights of those headers/footers (measured with provisional field values).
    pub header_h: [f32; 3],
    pub footer_h: [f32; 3],
}

impl SectionGeom {
    fn new(p: &SectionProps, prev: Option<&SectionGeom>) -> Self {
        let page_w = pos_len(tw(p.page_width)).max(36.0);
        let page_h = pos_len(tw(p.page_height)).max(36.0);
        let top = tw(p.margin_top);
        let bottom = tw(p.margin_bottom);
        let left = pos_len(tw(p.margin_left));
        let right = pos_len(tw(p.margin_right));
        let gutter = pos_len(tw(p.gutter));
        let (top_abs, bottom_abs) = (top.abs(), bottom.abs());
        // Keep at least an inch of text area on absurd margins.
        let text_w = (page_w - left - right - gutter).max(18.0);
        let cols = &p.columns;
        let n = usize::from(cols.count.clamp(1, 45));
        let space = pos_len(tw(cols.space));
        let mut columns = Vec::with_capacity(n);
        if n > 1 && !cols.equal_width && cols.cols.len() >= n {
            let mut x = 0.0;
            for &(w, sp) in cols.cols.iter().take(n) {
                let w = pos_len(tw(w)).max(9.0);
                columns.push((x, w));
                x += w + pos_len(tw(sp));
            }
        } else if n > 1 {
            let w = (text_w - space * (n as f32 - 1.0)) / n as f32;
            if w >= 9.0 {
                for i in 0..n {
                    columns.push((i as f32 * (w + space), w));
                }
            }
        }
        if columns.is_empty() {
            columns.push((0.0, text_w));
        }
        let pick = |refs: &[aw_model::HdrFtrRef], prev: Option<[Option<HfId>; 3]>| {
            let mut out = prev.unwrap_or([None; 3]);
            for r in refs {
                out[kind_index(r.kind)] = Some(r.id);
            }
            out
        };
        SectionGeom {
            page_w,
            page_h,
            top: top_abs.min(page_h / 2.0),
            bottom: bottom_abs.min(page_h / 2.0),
            left: left.min(page_w / 2.0),
            right: right.min(page_w / 2.0),
            exact_top: top < 0.0,
            exact_bottom: bottom < 0.0,
            header_dist: pos_len(tw(p.margin_header)).min(page_h / 2.0),
            footer_dist: pos_len(tw(p.margin_footer)).min(page_h / 2.0),
            gutter,
            text_w,
            columns,
            separator: p.columns.separator,
            v_align: match p.v_align.as_deref() {
                Some("center") => 0.5,
                Some("bottom") => 1.0,
                _ => 0.0,
            },
            start: p.start,
            title_page: p.title_page,
            num_start: p.page_numbering.start,
            num_fmt: p.page_numbering.fmt.clone(),
            headers: pick(&p.headers, prev.map(|g| g.headers)),
            footers: pick(&p.footers, prev.map(|g| g.footers)),
            header_h: [0.0; 3],
            footer_h: [0.0; 3],
        }
    }

    /// Width every paragraph of the section is laid out at.
    pub(crate) fn column_width(&self) -> f32 {
        self.columns[0].1
    }

    /// Header and footer ids for a page kind.
    pub(crate) fn hf(&self, kind: HdrFtrKind) -> (Option<HfId>, Option<HfId>) {
        let i = kind_index(kind);
        (self.headers[i], self.footers[i])
    }

    /// The body rectangle of a page of this section.
    pub(crate) fn body(&self, kind: HdrFtrKind, mirrored: bool) -> Rect {
        let i = kind_index(kind);
        let mut top = self.top;
        if !self.exact_top {
            top = top.max(self.header_dist + self.header_h[i]);
        }
        let mut bottom = self.page_h - self.bottom;
        if !self.exact_bottom {
            bottom = bottom.min(self.page_h - self.footer_dist - self.footer_h[i]);
        }
        if bottom < top + 18.0 {
            bottom = (top + 18.0).min(self.page_h);
        }
        // Mirror margins: `w:left` is the inside margin and `w:right` the outside one, and
        // the gutter belongs to the inside. On a left-hand (even) page the inside is on the
        // right, so the text starts at the outside margin.
        let left = if mirrored {
            self.right
        } else {
            self.left + self.gutter
        };
        Rect::new(left, top, self.text_w, (bottom - top).max(1.0))
    }
}

/// Section geometry for every section of the document, with header/footer heights.
pub(crate) fn section_geoms(
    doc: &Document,
    fonts: &FontSystem,
    opts: &LayoutOptions,
    tc: &mut TextCache,
    hf: &mut HfCache,
) -> Vec<SectionGeom> {
    let mut out: Vec<SectionGeom> = Vec::new();
    for (_, props) in doc.sections() {
        let mut g = SectionGeom::new(props, out.last());
        let nums = FieldNums {
            page: 1,
            pages: 1,
            section_pages: 1,
            fmt: g.num_fmt.clone(),
        };
        for k in 0..3 {
            if let Some(id) = g.headers[k] {
                g.header_h[k] = hf
                    .get(doc, fonts, opts, tc, id, g.text_w, &nums)
                    .map_or(0.0, |r| r.1);
            }
            if let Some(id) = g.footers[k] {
                g.footer_h[k] = hf
                    .get(doc, fonts, opts, tc, id, g.text_w, &nums)
                    .map_or(0.0, |r| r.1);
            }
        }
        out.push(g);
    }
    out
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct HfKey {
    id: u32,
    nums: FieldNums,
    width: u32,
}

struct HfEntry {
    /// The story's blocks when laid out (keeps the pointers unique and validates reuse).
    blocks: Vec<Arc<Block>>,
    frag: Frag,
    height: f32,
    generation: u64,
}

/// Header/footer layouts reused across pages and layout passes. Stories without fields
/// are shared by every page; stories with fields are keyed by their field values.
#[derive(Default)]
pub(crate) struct HfCache {
    map: HashMap<HfKey, HfEntry>,
    generation: u64,
}

fn story_has_fields(story: &Story) -> bool {
    fn block(b: &Block) -> bool {
        match b {
            Block::Paragraph(p) => p
                .objects
                .iter()
                .any(|o| matches!(o, InlineObject::Field { .. })),
            Block::Table(t) => t
                .rows
                .iter()
                .any(|r| r.cells.iter().any(|c| c.blocks.iter().any(block))),
            Block::Opaque(_) => false,
        }
    }
    story.blocks.iter().any(|b| block(b))
}

impl HfCache {
    pub(crate) fn clear(&mut self) {
        self.map.clear();
    }

    /// Start a layout pass.
    pub(crate) fn begin(&mut self, generation: u64) {
        self.generation = generation;
    }

    /// Drop entries not used since [`HfCache::begin`].
    pub(crate) fn sweep(&mut self) {
        let g = self.generation;
        self.map.retain(|_, e| e.generation == g);
    }

    /// The laid-out header/footer `id` at `width` with field values `nums`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn get(
        &mut self,
        doc: &Document,
        fonts: &FontSystem,
        opts: &LayoutOptions,
        tc: &mut TextCache,
        id: HfId,
        width: f32,
        nums: &FieldNums,
    ) -> Option<(&Frag, f32)> {
        let hf = doc.header_footer(id)?;
        let nums = if story_has_fields(&hf.story) {
            nums.clone()
        } else {
            FieldNums::default()
        };
        let key = HfKey {
            id: id.0,
            nums,
            width: width.to_bits(),
        };
        let valid = self.map.get(&key).is_some_and(|e| {
            e.blocks.len() == hf.story.blocks.len()
                && e.blocks
                    .iter()
                    .zip(&hf.story.blocks)
                    .all(|(a, b)| Arc::ptr_eq(a, b))
        });
        if !valid {
            let (frag, height) = layout_story(
                doc,
                fonts,
                opts,
                tc,
                StoryId::HeaderFooter(id),
                &hf.story,
                width,
                &key.nums,
                None,
            );
            let entry = HfEntry {
                blocks: hf.story.blocks.clone(),
                frag,
                height,
                generation: self.generation,
            };
            self.map.insert(key.clone(), entry);
        }
        let e = self.map.get_mut(&key)?;
        e.generation = self.generation;
        Some((&e.frag, e.height))
    }
}

/// Lay out a whole story (header/footer/note) unpaginated: (fragment, height).
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_story(
    doc: &Document,
    fonts: &FontSystem,
    opts: &LayoutOptions,
    tc: &mut TextCache,
    id: StoryId,
    story: &Story,
    width: f32,
    nums: &FieldNums,
    note_number: Option<(u32, bool)>,
) -> (Frag, f32) {
    let stack = layout_story_stack(doc, fonts, opts, tc, id, story, width, nums, note_number);
    (stack_frag(&stack), stack.height)
}

/// Lay out a whole story unpaginated, as stacked pieces (lines and table rows).
#[allow(clippy::too_many_arguments)]
fn layout_story_stack(
    doc: &Document,
    fonts: &FontSystem,
    opts: &LayoutOptions,
    tc: &mut TextCache,
    id: StoryId,
    story: &Story,
    width: f32,
    nums: &FieldNums,
    note_number: Option<(u32, bool)>,
) -> Stack {
    let entries = story_entries(doc, story, Some(nums));
    let env = Env {
        doc,
        fonts,
        opts,
        story: id,
        note_number,
    };
    let mut cursor = 0;
    stack_blocks(
        &env,
        tc,
        &mut story.blocks.iter().map(|b| &**b),
        &StackSpec {
            prefix: &[],
            width,
            table_style: None,
            conds: aw_model::CondSet::default(),
            bg: None,
            in_cell: false,
        },
        &entries,
        &mut cursor,
    )
}

/// A laid-out footnote.
#[derive(Clone, Debug)]
pub(crate) struct NoteBox {
    pub frag: Frag,
    pub height: f32,
}

/// Height of the separator line area above footnotes.
pub(crate) fn separator_height(doc: &Document, fonts: &FontSystem) -> f32 {
    let rr = doc.resolve_run(None, &RunProps::default(), None);
    let face = fonts.resolve(&rr.font_ascii, false, false);
    let lm = fonts.line_metrics(face, rr.size_pt().clamp(1.0, 200.0), &rr.font_ascii);
    lm.single.clamp(4.0, 72.0)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct NoteKey {
    id: NoteId,
    endnote: bool,
    number: u32,
    width: u32,
}

/// A cached note: a footnote's fragment, or an endnote's pieces (endnotes flow across
/// pages after the body).
enum NoteValue {
    Foot(Arc<NoteBox>),
    End(Arc<Stack>),
}

struct NoteEntry {
    /// The note story's blocks when laid out (validates reuse, keeps pointers unique).
    blocks: Vec<Arc<Block>>,
    value: NoteValue,
    generation: u64,
}

/// Footnote and endnote layouts reused across layout passes while the note's story is
/// unchanged, so typing in the body does not lay out every note of the document again.
#[derive(Default)]
pub(crate) struct NoteCache {
    map: HashMap<NoteKey, NoteEntry>,
    generation: u64,
    /// Notes laid out (not reused) since [`NoteCache::begin`].
    pub laid_out: usize,
}

impl NoteCache {
    pub(crate) fn clear(&mut self) {
        self.map.clear();
    }

    /// Start a layout pass.
    pub(crate) fn begin(&mut self, generation: u64) {
        self.generation = generation;
        self.laid_out = 0;
    }

    /// Drop entries not used since [`NoteCache::begin`].
    pub(crate) fn sweep(&mut self) {
        let g = self.generation;
        self.map.retain(|_, e| e.generation == g);
    }

    /// The cached value for `key` when it was laid out from `story`'s current blocks.
    fn reuse(&mut self, key: &NoteKey, story: &Story) -> Option<&NoteValue> {
        let generation = self.generation;
        let e = self.map.get_mut(key)?;
        let same = e.blocks.len() == story.blocks.len()
            && e.blocks
                .iter()
                .zip(&story.blocks)
                .all(|(a, b)| Arc::ptr_eq(a, b));
        if !same {
            return None;
        }
        e.generation = generation;
        Some(&e.value)
    }

    fn store(&mut self, key: NoteKey, story: &Story, value: NoteValue) {
        self.laid_out += 1;
        self.map.insert(
            key,
            NoteEntry {
                blocks: story.blocks.clone(),
                value,
                generation: self.generation,
            },
        );
    }

    /// Footnote `note` laid out at `width` with display number `number`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn footnote(
        &mut self,
        doc: &Document,
        fonts: &FontSystem,
        opts: &LayoutOptions,
        tc: &mut TextCache,
        note: &Note,
        number: u32,
        width: f32,
    ) -> Arc<NoteBox> {
        let key = NoteKey {
            id: note.id,
            endnote: false,
            number,
            width: width.to_bits(),
        };
        if let Some(NoteValue::Foot(b)) = self.reuse(&key, &note.story) {
            return b.clone();
        }
        let (frag, height) = layout_story(
            doc,
            fonts,
            opts,
            tc,
            StoryId::Footnote(note.id),
            &note.story,
            width,
            &FieldNums::default(),
            Some((number, false)),
        );
        let b = Arc::new(NoteBox { frag, height });
        self.store(key, &note.story, NoteValue::Foot(b.clone()));
        b
    }

    /// Endnote `note` laid out at `width` with display number `number`, as pieces.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn endnote(
        &mut self,
        doc: &Document,
        fonts: &FontSystem,
        opts: &LayoutOptions,
        tc: &mut TextCache,
        note: &Note,
        number: u32,
        width: f32,
    ) -> Arc<Stack> {
        let key = NoteKey {
            id: note.id,
            endnote: true,
            number,
            width: width.to_bits(),
        };
        if let Some(NoteValue::End(s)) = self.reuse(&key, &note.story) {
            return s.clone();
        }
        let stack = Arc::new(layout_story_stack(
            doc,
            fonts,
            opts,
            tc,
            StoryId::Endnote(note.id),
            &note.story,
            width,
            &FieldNums::default(),
            Some((number, true)),
        ));
        self.store(key, &note.story, NoteValue::End(stack.clone()));
        stack
    }
}

/// Per-page data collected by the flow and finished by [`finish_page`].
#[derive(Clone, Debug)]
pub(crate) struct PageState {
    pub page: Page,
    pub kind: HdrFtrKind,
    pub body: Frag,
    pub notes: Vec<NoteId>,
    pub notes_h: f32,
    /// Column regions on this page: (section, top, bottom reached) for separators.
    pub regions: Vec<(usize, f32, f32)>,
}

/// Draw headers, footers, footnotes and column separators, and move everything into the
/// page in paint order. Returns the page and the vertical shift applied to its body content
/// (page vertical alignment).
#[allow(clippy::too_many_arguments)]
pub(crate) fn finish_page(
    doc: &Document,
    fonts: &FontSystem,
    opts: &LayoutOptions,
    tc: &mut TextCache,
    hfc: &mut HfCache,
    geoms: &[SectionGeom],
    st: PageState,
    total: u32,
    section_pages: u32,
    notes: &dyn Fn(NoteId) -> Option<Arc<NoteBox>>,
    sep_h: f32,
) -> (Page, f32) {
    let mut page = st.page;
    let g = &geoms[page.section.min(geoms.len() - 1)];
    let nums = FieldNums {
        page: page.number,
        pages: total,
        section_pages,
        fmt: g.num_fmt.clone(),
    };
    let (hid, fid) = g.hf(st.kind);
    let mut hf_frag = Frag::default();
    if let Some(id) = hid
        && let Some((f, h)) = hfc.get(doc, fonts, opts, tc, id, g.text_w, &nums)
    {
        hf_frag.append(f, page.body.x, g.header_dist);
        page.header = Rect::new(0.0, 0.0, page.width, page.body.y.max(g.header_dist + h));
    }
    if let Some(id) = fid
        && let Some((f, h)) = hfc.get(doc, fonts, opts, tc, id, g.text_w, &nums)
    {
        let y = page.height - g.footer_dist - h;
        hf_frag.append(f, page.body.x, y);
        let top = page.body.bottom().min(y);
        page.footer = Rect::new(0.0, top, page.width, page.height - top);
    }

    // Footnotes at the bottom of the body area, under a separator.
    let mut notes_frag = Frag::default();
    if !st.notes.is_empty() {
        let mut y = page.body.bottom() - st.notes_h;
        let line_y = y + sep_h / 2.0;
        notes_frag.items.push(Item::Line {
            x0: page.body.x,
            y0: line_y,
            x1: page.body.x + page.body.w / 3.0,
            y1: line_y,
            width: 0.5,
            color: 0x000000,
            style: LineStyle::Solid,
        });
        y += sep_h;
        for id in &st.notes {
            if let Some(nb) = notes(*id) {
                notes_frag.append(&nb.frag, page.body.x, y);
                y += nb.height;
            }
        }
    }

    // Column separators.
    for &(sec, top, bottom) in &st.regions {
        let gs = &geoms[sec.min(geoms.len() - 1)];
        if gs.separator && gs.columns.len() > 1 && bottom > top + EPS {
            for w in gs.columns.windows(2) {
                let x = page.body.x + (w[0].0 + w[0].1 + w[1].0) / 2.0;
                page.items.push(Item::Line {
                    x0: x,
                    y0: top,
                    x1: x,
                    y1: bottom,
                    width: 0.5,
                    color: 0x000000,
                    style: LineStyle::Solid,
                });
            }
        }
    }

    // Vertical page alignment: move the body content down within the free space.
    let mut st_body = st.body;
    let mut shift = 0.0;
    if g.v_align > 0.0
        && let Some(bottom) = st_body
            .lines
            .iter()
            .map(|l| l.rect.bottom())
            .reduce(f32::max)
    {
        let free = page.body.bottom() - st.notes_h - bottom;
        if free > EPS {
            shift = free * g.v_align;
            let mut moved = Frag::default();
            moved.append(&st_body, 0.0, shift);
            st_body = moved;
        }
    }
    // Drawings (floating objects and inline DrawingML graphics), see `float`.
    let pg = crate::float::PageGeom::new(g, page.width, page.height, page.body, page.number);
    let hf_draw = crate::float::drawings(doc, &pg, &hf_frag);
    let body_draw = crate::float::drawings(doc, &pg, &st_body);
    let notes_draw = crate::float::drawings(doc, &pg, &notes_frag);
    // Paint order: header/footer (its floating objects stay under the body, as in Word),
    // objects behind the body text, body, notes, objects in front of the body text.
    // Lines: body, header/footer, notes.
    let mut items = std::mem::take(&mut page.items);
    page.items = Vec::with_capacity(hf_frag.items.len() + st_body.items.len() + items.len());
    page.items.extend(hf_draw.behind);
    page.items.append(&mut hf_frag.items);
    page.items.extend(hf_draw.inline);
    page.items.extend(hf_draw.front);
    page.items.extend(body_draw.behind);
    page.items.extend(notes_draw.behind);
    page.items.extend(st_body.items);
    page.items.extend(body_draw.inline);
    page.items.append(&mut items);
    page.items.append(&mut notes_frag.items);
    page.items.extend(notes_draw.inline);
    page.items.extend(body_draw.front);
    page.items.extend(notes_draw.front);
    drop_repeated_lines(&mut page.items);
    page.lines = st_body.lines;
    page.lines.append(&mut hf_frag.lines);
    page.lines.append(&mut notes_frag.lines);
    page.objects = st_body.objects;
    page.objects.append(&mut hf_frag.objects);
    page.objects.append(&mut notes_frag.objects);
    page.cells = st_body.cells;
    page.cells.append(&mut hf_frag.cells);
    page.cells.append(&mut notes_frag.cells);
    (page, shift)
}

/// Drop exact repeats of a line: neighbouring table rows both emit the border they share
/// (the bottom edge of one row is the top edge of the next), and Word draws it once. A
/// repeated anti-aliased hairline would come out darker on screen and in PDF viewers.
///
/// The last copy is the one kept: items paint in order (PDF), and the next row's shading
/// comes between the two copies, so keeping the first would let that shading cover the
/// lower half of the border.
fn drop_repeated_lines(items: &mut Vec<Item>) {
    let mut seen: std::collections::HashSet<[u32; 7]> = std::collections::HashSet::new();
    let keep: Vec<bool> = items
        .iter()
        .rev()
        .map(|it| match it {
            Item::Line {
                x0,
                y0,
                x1,
                y1,
                width,
                color,
                style,
            } => seen.insert([
                x0.to_bits(),
                y0.to_bits(),
                x1.to_bits(),
                y1.to_bits(),
                width.to_bits(),
                *color,
                *style as u32,
            ]),
            _ => true,
        })
        .collect();
    let mut keep = keep.into_iter().rev();
    items.retain(|_| keep.next().unwrap_or(true));
}

/// A fresh page of section `sec`.
pub(crate) fn new_page_state(
    geoms: &[SectionGeom],
    sec: usize,
    index: usize,
    number: u32,
    kind: HdrFtrKind,
    mirror: bool,
) -> PageState {
    let g = &geoms[sec.min(geoms.len() - 1)];
    let mirrored = mirror && number.is_multiple_of(2);
    let body = g.body(kind, mirrored);
    PageState {
        page: Page {
            index,
            width: clamp_len(g.page_w).min(MAX_EXTENT),
            height: clamp_len(g.page_h).min(MAX_EXTENT),
            section: sec,
            number,
            number_text: format_page_number(number, g.num_fmt.as_deref()),
            body,
            header: Rect::new(0.0, 0.0, g.page_w, body.y),
            footer: Rect::new(
                0.0,
                body.bottom(),
                g.page_w,
                (g.page_h - body.bottom()).max(0.0),
            ),
            items: Vec::new(),
            lines: Vec::new(),
            objects: Vec::new(),
            cells: Vec::new(),
        },
        kind,
        body: Frag::default(),
        notes: Vec::new(),
        notes_h: 0.0,
        regions: Vec::new(),
    }
}
