//! The incremental layout engine behind [`crate::Layouter`].
//!
//! Top-level blocks are cached by `Arc` pointer (the `Arc` is kept alive in the entry, so a
//! pointer can never be reused by another block while cached), container width and the
//! hash of their pre-pass context (list labels, note numbers, comment state, field values,
//! border grouping). Styles, numbering, settings, theme, options and the font system form
//! an *epoch*: when any of them changes every cache is dropped. Typing in one paragraph
//! replaces one `Arc<Block>`, so only that block is laid out again; pagination and page
//! assembly then run over cached blocks.

use std::collections::HashMap;
use std::hash::Hasher;
use std::sync::Arc;

use aw_model::{
    Block, BlockPath, Document, Note, NoteId, Numbering, ResolvedPara, Settings, StoryId,
    StyleSheet, Theme,
};
use aw_text::FontSystem;

use crate::flow::{BlockLayout, Flow, FlowSettings};
use crate::page::{
    HfCache, NoteBox, NoteCache, PageState, SectionGeom, finish_page, section_geoms,
    separator_height,
};
use crate::para::{Env, FieldNums, ParaCtx, ParaSpec, layout_paragraph};
use crate::prepass::{Prepass, borders_join, resolve_block};
use crate::table::{ParaEntry, layout_table};
use crate::text::TextCache;
use crate::{HeadingEntry, LayoutDoc, LayoutOptions};

/// Everything that invalidates all cached layouts when it changes.
struct Epoch {
    styles: Arc<StyleSheet>,
    numbering: Arc<Numbering>,
    settings: Arc<Settings>,
    theme: Arc<Theme>,
    opts: LayoutOptions,
    fonts: usize,
}

impl Epoch {
    fn of(doc: &Document, fonts: &FontSystem, opts: &LayoutOptions) -> Self {
        Self {
            styles: doc.styles.clone(),
            numbering: doc.numbering.clone(),
            settings: doc.settings.clone(),
            theme: doc.theme.clone(),
            opts: opts.clone(),
            fonts: fonts as *const FontSystem as usize,
        }
    }

    fn same(&self, other: &Epoch) -> bool {
        fn eq<T: PartialEq>(a: &Arc<T>, b: &Arc<T>) -> bool {
            Arc::ptr_eq(a, b) || **a == **b
        }
        self.fonts == other.fonts
            && self.opts == other.opts
            && eq(&self.styles, &other.styles)
            && eq(&self.numbering, &other.numbering)
            && eq(&self.settings, &other.settings)
            && eq(&self.theme, &other.theme)
    }
}

struct Resolved {
    _block: Arc<Block>,
    paras: Arc<Vec<ResolvedPara>>,
    generation: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    ptr: usize,
    width: u32,
    ctx: u64,
}

struct Cached {
    _block: Arc<Block>,
    ctxs: Vec<ParaCtx>,
    layout: Arc<BlockLayout>,
    generation: u64,
}

/// Statistics of the last layout pass (for tests and diagnostics).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayoutStats {
    /// Top-level blocks laid out from scratch.
    pub blocks_laid_out: usize,
    /// Top-level blocks reused from the cache.
    pub blocks_reused: usize,
    /// Pagination passes (2 when a field changed width).
    pub passes: usize,
    /// Footnotes and endnotes laid out from scratch (the others came from the cache).
    pub notes_laid_out: usize,
}

#[derive(Default)]
pub(crate) struct Engine {
    epoch: Option<Epoch>,
    generation: u64,
    resolved: HashMap<usize, Resolved>,
    blocks: HashMap<Key, Cached>,
    tc: TextCache,
    hf: HfCache,
    notes: NoteCache,
    /// Page counts of the previous pass, used as provisional field values.
    last_total: u32,
    last_block_page: HashMap<usize, (u32, u32)>,
    pub(crate) stats: LayoutStats,
}

impl Engine {
    pub(crate) fn clear(&mut self) {
        self.epoch = None;
        self.resolved.clear();
        self.blocks.clear();
        self.tc.clear();
        self.hf.clear();
        self.notes.clear();
    }

    fn check_epoch(&mut self, doc: &Document, fonts: &FontSystem, opts: &LayoutOptions) {
        let now = Epoch::of(doc, fonts, opts);
        let keep = self.epoch.as_ref().is_some_and(|e| e.same(&now));
        if !keep {
            if self.epoch.as_ref().is_none_or(|e| e.fonts != now.fonts) {
                self.tc.clear();
            }
            self.resolved.clear();
            self.blocks.clear();
            self.hf.clear();
            self.notes.clear();
        }
        self.epoch = Some(now);
    }

    fn resolved_for(&mut self, doc: &Document, block: &Arc<Block>) -> Arc<Vec<ResolvedPara>> {
        let ptr = Arc::as_ptr(block) as usize;
        let generation = self.generation;
        if let Some(r) = self.resolved.get_mut(&ptr) {
            r.generation = generation;
            return r.paras.clone();
        }
        let paras = Arc::new(resolve_block(doc, block));
        self.resolved.insert(
            ptr,
            Resolved {
                _block: block.clone(),
                paras: paras.clone(),
                generation,
            },
        );
        paras
    }

    pub(crate) fn layout(
        &mut self,
        doc: &Document,
        fonts: &FontSystem,
        opts: &LayoutOptions,
    ) -> LayoutDoc {
        self.check_epoch(doc, fonts, opts);
        self.generation = self.generation.wrapping_add(1);
        self.stats = LayoutStats::default();
        self.hf.begin(self.generation);
        self.notes.begin(self.generation);
        let geoms = section_geoms(doc, fonts, opts, &mut self.tc, &mut self.hf);

        // Section of every top-level block.
        let sections = doc.sections();
        let nblocks = doc.body.blocks.len();
        let mut block_sec = vec![0usize; nblocks];
        {
            let mut s = 0;
            for (i, slot) in block_sec.iter_mut().enumerate() {
                while s + 1 < sections.len() && i > sections[s].0 {
                    s += 1;
                }
                *slot = s.min(geoms.len().saturating_sub(1));
            }
        }

        // --- pre-pass ----------------------------------------------------------------------
        let blocks: Vec<Arc<Block>> = doc.body.blocks.clone();
        let mut entries: Vec<Vec<ParaEntry>> = Vec::with_capacity(nblocks);
        let mut pp = Prepass::new(doc);
        let mut note_sections: HashMap<NoteId, usize> = HashMap::new();
        for (i, b) in blocks.iter().enumerate() {
            let resolved = self.resolved_for(doc, b);
            let sec = block_sec[i];
            let fields = self.provisional_fields(i, &geoms[sec].num_fmt);
            let before = pp.footnote_order.len();
            entries.push(pp.block(b, &resolved, Some(&fields)));
            for id in &pp.footnote_order[before..] {
                note_sections.insert(*id, sec);
            }
        }
        // Border boxes across top-level paragraphs.
        for i in 1..nblocks {
            if matches!(&*blocks[i - 1], Block::Paragraph(_))
                && matches!(&*blocks[i], Block::Paragraph(_))
                && let (Some(a), Some(b)) = (entries[i - 1].first(), entries[i].first())
                && borders_join(&a.rp, &b.rp)
            {
                entries[i - 1][0].ctx.border_next = true;
                entries[i][0].ctx.border_prev = true;
            }
        }

        // --- footnotes ---------------------------------------------------------------------
        let footnotes: HashMap<NoteId, &Note> = doc.footnotes.iter().map(|n| (n.id, n)).collect();
        let mut notes: HashMap<NoteId, Arc<NoteBox>> = HashMap::new();
        for id in &pp.footnote_order {
            let Some(note) = footnotes.get(id) else {
                continue;
            };
            let sec = note_sections.get(id).copied().unwrap_or(0);
            let number = pp.footnote_number(*id).unwrap_or(1);
            let nb = self.notes.footnote(
                doc,
                fonts,
                opts,
                &mut self.tc,
                note,
                number,
                geoms[sec].text_w,
            );
            notes.insert(*id, nb);
        }
        let sep_h = separator_height(doc, fonts);

        // --- block layouts + pagination (twice when fields changed) -------------------------
        let env = Env {
            doc,
            fonts,
            opts,
            story: StoryId::Body,
            note_number: None,
        };
        let mut layouts: Vec<Arc<BlockLayout>> = Vec::with_capacity(nblocks);
        for (i, b) in blocks.iter().enumerate() {
            let width = geoms[block_sec[i]].column_width();
            layouts.push(self.block_layout(&env, b, i, width, &entries[i]));
        }
        let pass = Pass {
            doc,
            fonts,
            opts,
            geoms: &geoms,
            sep_h,
        };
        let mut result = self.paginate(&pass, &blocks, &layouts, &block_sec, &notes, &pp);
        self.stats.passes = 1;
        for _ in 0..2 {
            let (total, block_page) = page_numbers(&result.0, &result.2);
            let mut changed = false;
            for i in 0..nblocks {
                if !entries[i].iter().any(|e| e.ctx.fields.is_some()) {
                    continue;
                }
                let (page, sec_count) = block_page.get(&i).copied().unwrap_or((1, 1));
                let actual = FieldNums {
                    page,
                    pages: total,
                    section_pages: sec_count,
                    fmt: geoms[block_sec[i]].num_fmt.clone(),
                };
                let mut block_changed = false;
                for e in &mut entries[i] {
                    if e.ctx.fields.as_ref().is_some_and(|f| *f != actual) {
                        e.ctx.fields = Some(actual.clone());
                        block_changed = true;
                    }
                }
                if block_changed {
                    let width = geoms[block_sec[i]].column_width();
                    layouts[i] = self.block_layout(&env, &blocks[i], i, width, &entries[i]);
                    changed = true;
                }
            }
            self.last_total = total;
            self.last_block_page = block_page;
            if !changed {
                break;
            }
            result = self.paginate(&pass, &blocks, &layouts, &block_sec, &notes, &pp);
            self.stats.passes += 1;
        }

        // --- page assembly -----------------------------------------------------------------
        let (states, mut headings, _) = result;
        let total = states.len() as u32;
        let mut sec_count: HashMap<usize, u32> = HashMap::new();
        for st in &states {
            *sec_count.entry(st.page.section).or_insert(0) += 1;
        }
        let notes_ref = &notes;
        let lookup = |id: NoteId| notes_ref.get(&id).cloned();
        let mut pages = Vec::with_capacity(states.len());
        for st in states {
            let sp = sec_count.get(&st.page.section).copied().unwrap_or(1);
            let (page, shift) = finish_page(
                doc,
                fonts,
                opts,
                &mut self.tc,
                &mut self.hf,
                &geoms,
                st,
                total,
                sp,
                &lookup,
                sep_h,
            );
            if shift != 0.0 {
                for h in headings.iter_mut().filter(|h| h.page == page.index) {
                    h.y += shift;
                }
            }
            pages.push(page);
        }

        // --- sweep ------------------------------------------------------------------------
        let generation = self.generation;
        self.blocks.retain(|_, c| c.generation == generation);
        self.resolved.retain(|_, r| r.generation == generation);
        self.hf.sweep();
        self.notes.sweep();
        self.stats.notes_laid_out = self.notes.laid_out;
        LayoutDoc { pages, headings }
    }

    fn provisional_fields(&self, block: usize, fmt: &Option<String>) -> FieldNums {
        let (page, sec) = self.last_block_page.get(&block).copied().unwrap_or((1, 1));
        FieldNums {
            page,
            pages: self.last_total.max(1),
            section_pages: sec,
            fmt: fmt.clone(),
        }
    }

    fn block_layout(
        &mut self,
        env: &Env,
        block: &Arc<Block>,
        index: usize,
        width: f32,
        entries: &[ParaEntry],
    ) -> Arc<BlockLayout> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for e in entries {
            e.ctx.hash_into(&mut h);
        }
        let key = Key {
            ptr: Arc::as_ptr(block) as usize,
            width: width.to_bits(),
            ctx: h.finish(),
        };
        let generation = self.generation;
        if let Some(c) = self.blocks.get_mut(&key)
            && c.ctxs.len() == entries.len()
            && c.ctxs.iter().zip(entries).all(|(a, b)| *a == b.ctx)
        {
            c.generation = generation;
            self.stats.blocks_reused += 1;
            return c.layout.clone();
        }
        self.stats.blocks_laid_out += 1;
        let layout = Arc::new(match &**block {
            Block::Paragraph(p) => match entries.first() {
                Some(e) => BlockLayout::Para(layout_paragraph(
                    env,
                    &mut self.tc,
                    &ParaSpec {
                        para: p,
                        rp: &e.rp,
                        path: BlockPath::top(index),
                        width,
                        table_style: None,
                        conds: aw_model::CondSet::default(),
                        bg: None,
                        cell_end: false,
                        ctx: &e.ctx,
                    },
                )),
                None => BlockLayout::Empty,
            },
            Block::Table(t) => {
                let mut cursor = 0;
                BlockLayout::Table(layout_table(
                    env,
                    &mut self.tc,
                    t,
                    &BlockPath::top(index),
                    width,
                    entries,
                    &mut cursor,
                ))
            }
            Block::Opaque(_) => BlockLayout::Empty,
        });
        self.blocks.insert(
            key,
            Cached {
                _block: block.clone(),
                ctxs: entries.iter().map(|e| e.ctx.clone()).collect(),
                layout: layout.clone(),
                generation,
            },
        );
        layout
    }

    fn paginate(
        &mut self,
        pass: &Pass,
        blocks: &[Arc<Block>],
        layouts: &[Arc<BlockLayout>],
        block_sec: &[usize],
        notes: &HashMap<NoteId, Arc<NoteBox>>,
        pp: &Prepass,
    ) -> Paginated {
        let Pass {
            doc,
            fonts,
            opts,
            geoms,
            sep_h,
        } = *pass;
        let settings = FlowSettings {
            add_spacing: doc.settings.do_not_use_html_paragraph_auto_spacing,
            even_and_odd: doc.settings.even_and_odd_headers,
            mirror: doc.settings.mirror_margins,
            legacy_breaks: doc.settings.compat_mode > 0 && doc.settings.compat_mode < 15,
        };
        let mut flow = Flow::new(geoms, settings, notes, sep_h);
        let n = blocks.len().min(layouts.len()).min(block_sec.len());
        let place = |flow: &mut Flow, range: std::ops::Range<usize>| {
            for i in range {
                flow.begin_section(block_sec[i]);
                match &*layouts[i] {
                    BlockLayout::Para(pl) => {
                        // A paragraph that starts a new page anyway needs no keep check.
                        if pl.keep_next && !pl.page_break_before && !flow.at_top() {
                            let need = flow.chain_need(layouts, block_sec, i);
                            flow.keep_chain(need);
                        }
                        flow.place_para(pl, i as u32);
                    }
                    BlockLayout::Table(tl) => flow.place_table(tl, i as u32, StoryId::Body),
                    BlockLayout::Empty => {}
                }
            }
        };
        let mut i = 0;
        while i < n {
            let sec = block_sec[i];
            let mut j = i;
            while j < n && block_sec[j] == sec {
                j += 1;
            }
            flow.begin_section(sec);
            if balanced_section(geoms, block_sec, sec, j, n) {
                place_balanced(&mut flow, i..j, &place);
            } else {
                place(&mut flow, i..j);
            }
            i = j;
        }
        // Endnotes after the body (Word's default position: end of document).
        if !pp.endnote_order.is_empty() {
            let sec = block_sec.last().copied().unwrap_or(0);
            let width = geoms[sec].column_width();
            let endnotes: HashMap<NoteId, &Note> = doc.endnotes.iter().map(|n| (n.id, n)).collect();
            let mut first = true;
            for id in &pp.endnote_order {
                let Some(note) = endnotes.get(id) else {
                    continue;
                };
                if first {
                    flow.place_separator();
                    first = false;
                }
                let number = pp.endnote_number(*id).unwrap_or(1);
                let stack = self
                    .notes
                    .endnote(doc, fonts, opts, &mut self.tc, note, number, width);
                flow.place_pieces(&stack.pieces);
            }
        }
        flow.finish()
    }
}

/// Inputs shared by the pagination passes of one layout.
struct Pass<'a> {
    doc: &'a Document,
    fonts: &'a FontSystem,
    opts: &'a LayoutOptions,
    geoms: &'a [SectionGeom],
    sep_h: f32,
}

/// Pages, headings and the first page of every placed top-level block.
type Paginated = (Vec<PageState>, Vec<HeadingEntry>, HashMap<usize, usize>);

/// (total pages, block -> (displayed page number, pages in its section)).
fn page_numbers(
    states: &[PageState],
    block_page: &HashMap<usize, usize>,
) -> (u32, HashMap<usize, (u32, u32)>) {
    let mut sec_pages: HashMap<usize, u32> = HashMap::new();
    for st in states {
        *sec_pages.entry(st.page.section).or_insert(0) += 1;
    }
    let mut out = HashMap::new();
    for (&b, &p) in block_page {
        if let Some(st) = states.get(p) {
            let sp = sec_pages.get(&st.page.section).copied().unwrap_or(1);
            out.insert(b, (st.page.number, sp));
        }
    }
    (states.len() as u32, out)
}

/// Whether the columns of section `sec` (its blocks end before `next`) are balanced: it
/// has several columns and a continuous section break on the same paper ends it.
fn balanced_section(
    geoms: &[SectionGeom],
    block_sec: &[usize],
    sec: usize,
    next: usize,
    n: usize,
) -> bool {
    let Some(g) = geoms.get(sec) else {
        return false;
    };
    if g.columns.len() < 2 || next >= n {
        return false;
    }
    let Some(ng) = geoms.get(block_sec[next]) else {
        return false;
    };
    ng.start == aw_model::SectionStart::Continuous
        && (ng.page_w - g.page_w).abs() < 0.5
        && (ng.page_h - g.page_h).abs() < 0.5
}

/// Place `range` with its columns balanced when it all fits on the current page: the
/// shortest column height that still holds everything in the section's columns, found by
/// bisection over trial placements. A section that runs onto later pages is placed as is.
fn place_balanced(
    flow: &mut Flow,
    range: std::ops::Range<usize>,
    place: &dyn Fn(&mut Flow, std::ops::Range<usize>),
) {
    let snap = flow.snapshot();
    place(flow, range.clone());
    if flow.page_count() != snap.pages_len() || flow.column_count() < 2 {
        return;
    }
    flow.restore(&snap, range.clone());
    let (top, bottom) = flow.region_bounds();
    let full = bottom - top;
    if full <= 1.0 {
        place(flow, range);
        return;
    }
    let fits = |flow: &mut Flow, h: f32| -> bool {
        flow.restore(&snap, range.clone());
        flow.set_balance_bottom(Some(top + h));
        place(flow, range.clone());
        flow.set_balance_bottom(None);
        flow.page_count() == snap.pages_len() && flow.region_reached() <= top + h + 0.5
    };
    let (mut lo, mut hi) = (0.0f32, full);
    for _ in 0..16 {
        if hi - lo < 0.5 {
            break;
        }
        let mid = (lo + hi) / 2.0;
        if fits(flow, mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    if !fits(flow, hi) {
        flow.restore(&snap, range.clone());
        place(flow, range);
    }
}
