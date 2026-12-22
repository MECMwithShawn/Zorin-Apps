//! Pagination of the body: sections and columns, paragraph spacing at page tops,
//! widow/orphan control, keep-with-next chains, keep-lines, page-break-before, manual page
//! and column breaks, footnote space, and table rows split across pages with repeated
//! header rows (research/editing-behaviours.md §14, GAPS.md §0).

use std::collections::HashMap;
use std::sync::Arc;

use aw_model::{BlockPath, HdrFtrKind, NoteId, SectionStart, StoryId};

use crate::frag::{Frag, set_top, translate_item};
use crate::page::{NoteBox, PageState, SectionGeom, new_page_state};
use crate::para::{FlowBreak, PLine, ParaLayout};
use crate::table::{
    CellCursor, Piece, PrevSpacing, RowFrag, TableLayout, deco_items, para_gap, render_row,
    render_row_full, row_remaining,
};
use crate::util::{CHANGE_BAR, EPS};
use crate::{HeadingEntry, Item, LineStyle};

/// Longest keep-with-next chain (in blocks) that is still honoured.
const MAX_CHAIN: usize = 512;

/// A laid-out top-level block.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum BlockLayout {
    Para(ParaLayout),
    Table(TableLayout),
    /// Block-level content we do not render (`w:altChunk`, unknown elements).
    Empty,
}

/// Document-level switches the flow needs.
pub(crate) struct FlowSettings {
    /// `doNotUseHTMLParagraphAutoSpacing`: before and after add up.
    pub add_spacing: bool,
    pub even_and_odd: bool,
    pub mirror: bool,
    /// compatibilityMode < 15: space before is kept after manual page breaks.
    pub legacy_breaks: bool,
}

pub(crate) struct Flow<'a> {
    geoms: &'a [SectionGeom],
    settings: FlowSettings,
    notes: &'a HashMap<NoteId, Arc<NoteBox>>,
    sep_h: f32,
    pub pages: Vec<PageState>,
    pub headings: Vec<HeadingEntry>,
    /// First page index of each top-level block that was placed.
    pub block_page: HashMap<usize, usize>,
    sec: usize,
    col: usize,
    y: f32,
    region_top: f32,
    region_max: f32,
    at_top: bool,
    keep_before: bool,
    prev: Option<PrevSpacing>,
    /// Section of the previous page (for page numbering) and whether the current page is
    /// the first of its section.
    number: u32,
    /// Column bottom while balancing the columns of a section that a continuous section
    /// break ends (Word balances them, so the next section starts below the shortest
    /// even split).
    bal_bottom: Option<f32>,
}

/// What [`Flow::snapshot`] keeps to undo a trial placement on the current page.
pub(crate) struct FlowSnapshot {
    pages_len: usize,
    last_page: PageState,
    headings_len: usize,
    sec: usize,
    col: usize,
    y: f32,
    region_top: f32,
    region_max: f32,
    at_top: bool,
    keep_before: bool,
    prev: Option<PrevSpacing>,
    number: u32,
}

impl<'a> Flow<'a> {
    pub(crate) fn new(
        geoms: &'a [SectionGeom],
        settings: FlowSettings,
        notes: &'a HashMap<NoteId, Arc<NoteBox>>,
        sep_h: f32,
    ) -> Self {
        let mut f = Flow {
            geoms,
            settings,
            notes,
            sep_h,
            pages: Vec::new(),
            headings: Vec::new(),
            block_page: HashMap::new(),
            sec: 0,
            col: 0,
            y: 0.0,
            region_top: 0.0,
            region_max: 0.0,
            at_top: true,
            keep_before: true,
            prev: None,
            number: 0,
            bal_bottom: None,
        };
        f.open_page(0, true);
        f
    }

    fn geom(&self) -> &SectionGeom {
        &self.geoms[self.sec.min(self.geoms.len() - 1)]
    }

    fn page(&self) -> &PageState {
        self.pages.last().expect("flow always has a page")
    }

    fn page_mut(&mut self) -> &mut PageState {
        self.pages.last_mut().expect("flow always has a page")
    }

    fn page_index(&self) -> usize {
        self.pages.len() - 1
    }

    /// Start a new page of section `sec`.
    fn open_page(&mut self, sec: usize, first_of_section: bool) {
        self.close_region();
        self.sec = sec;
        let g = &self.geoms[sec.min(self.geoms.len() - 1)];
        let number = match (first_of_section, g.num_start) {
            (true, Some(n)) => n,
            _ => self.number.saturating_add(1),
        };
        self.number = number;
        let kind = if first_of_section && g.title_page {
            HdrFtrKind::First
        } else if self.settings.even_and_odd && number.is_multiple_of(2) {
            HdrFtrKind::Even
        } else {
            HdrFtrKind::Default
        };
        let index = self.pages.len();
        let st = new_page_state(self.geoms, sec, index, number, kind, self.settings.mirror);
        self.y = st.page.body.y;
        self.region_top = self.y;
        self.region_max = self.y;
        self.pages.push(st);
        self.col = 0;
        self.at_top = true;
        self.keep_before = first_of_section;
    }

    /// Record the current column region (for separators).
    fn close_region(&mut self) {
        if let Some(p) = self.pages.last_mut() {
            let max = self.region_max.max(self.y);
            if max > self.region_top + EPS {
                p.regions.push((self.sec, self.region_top, max));
            }
        }
    }

    fn col_x(&self) -> f32 {
        let g = self.geom();
        let c = self.col.min(g.columns.len() - 1);
        self.page().page.body.x + g.columns[c].0
    }

    /// Bottom of the usable body area (above footnotes).
    fn bottom(&self) -> f32 {
        let p = self.page();
        let b = p.page.body.bottom() - p.notes_h;
        match self.bal_bottom {
            Some(limit) => b.min(limit),
            None => b,
        }
    }

    fn column_height(&self) -> f32 {
        let p = self.page();
        p.page.body.bottom() - self.region_top.max(p.page.body.y)
    }

    /// Next column, or a new page of the same section.
    fn next_column(&mut self) {
        let ncols = self.geom().columns.len();
        if self.col + 1 < ncols {
            self.region_max = self.region_max.max(self.y);
            self.col += 1;
            self.y = self.region_top;
            self.at_top = true;
            self.keep_before = false;
        } else {
            self.new_page();
        }
    }

    /// A page break inside the current section.
    fn new_page(&mut self) {
        let sec = self.sec;
        self.open_page(sec, false);
    }

    /// State to undo a trial placement with [`Flow::restore`] (only the current page can
    /// change, so only it is copied).
    pub(crate) fn snapshot(&self) -> FlowSnapshot {
        FlowSnapshot {
            pages_len: self.pages.len(),
            last_page: self.page().clone(),
            headings_len: self.headings.len(),
            sec: self.sec,
            col: self.col,
            y: self.y,
            region_top: self.region_top,
            region_max: self.region_max,
            at_top: self.at_top,
            keep_before: self.keep_before,
            prev: self.prev.clone(),
            number: self.number,
        }
    }

    /// Undo everything placed since `snap` was taken; `blocks` were placed in between.
    pub(crate) fn restore(&mut self, snap: &FlowSnapshot, blocks: std::ops::Range<usize>) {
        self.pages.truncate(snap.pages_len);
        if let Some(last) = self.pages.last_mut() {
            *last = snap.last_page.clone();
        }
        self.headings.truncate(snap.headings_len);
        for b in blocks {
            self.block_page.remove(&b);
        }
        self.sec = snap.sec;
        self.col = snap.col;
        self.y = snap.y;
        self.region_top = snap.region_top;
        self.region_max = snap.region_max;
        self.at_top = snap.at_top;
        self.keep_before = snap.keep_before;
        self.prev = snap.prev.clone();
        self.number = snap.number;
    }

    /// Pages placed so far.
    pub(crate) fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Columns of the current section.
    pub(crate) fn column_count(&self) -> usize {
        self.geom().columns.len()
    }

    /// Top of the current column region and the real bottom of the body there.
    pub(crate) fn region_bounds(&self) -> (f32, f32) {
        let p = self.page();
        (self.region_top, p.page.body.bottom() - p.notes_h)
    }

    /// Lowest point reached in the current column region.
    pub(crate) fn region_reached(&self) -> f32 {
        self.region_max.max(self.y)
    }

    /// Limit the column bottom (column balancing); `None` lifts the limit.
    pub(crate) fn set_balance_bottom(&mut self, limit: Option<f32>) {
        self.bal_bottom = limit;
    }

    /// Handle the start of section `sec` (the previous section has been placed).
    pub(crate) fn begin_section(&mut self, sec: usize) {
        if sec == self.sec {
            return;
        }
        let g = &self.geoms[sec.min(self.geoms.len() - 1)];
        let old = self.geom();
        let same_page = (g.page_w - old.page_w).abs() < 0.5 && (g.page_h - old.page_h).abs() < 0.5;
        match g.start {
            SectionStart::Continuous if same_page => {
                // New column set below everything placed so far on this page.
                self.region_max = self.region_max.max(self.y);
                self.close_region();
                self.sec = sec;
                self.col = 0;
                self.y = self.region_max;
                self.region_top = self.y;
                self.region_max = self.y;
            }
            SectionStart::NextColumn if same_page && self.col + 1 < g.columns.len() => {
                self.sec = sec;
                self.next_column();
            }
            SectionStart::EvenPage | SectionStart::OddPage => {
                let want_even = g.start == SectionStart::EvenPage;
                let next = g.num_start.unwrap_or(self.number.saturating_add(1));
                if next.is_multiple_of(2) != want_even {
                    // Blank page so the section starts on the right parity.
                    let cur = self.sec;
                    self.open_page(cur, false);
                }
                self.open_page(sec, true);
            }
            _ => self.open_page(sec, true),
        }
        self.prev = None;
    }

    /// Gap above the first line of `pl` at the current position.
    fn top_gap(&self, pl: &ParaLayout) -> f32 {
        if self.at_top {
            if self.keep_before { pl.before } else { 0.0 }
        } else {
            para_gap(self.prev.as_ref(), pl, self.settings.add_spacing)
        }
    }

    /// Extra height footnotes referenced by `notes` would need on this page.
    fn notes_extra(&self, notes: &[NoteId]) -> f32 {
        let page = self.page();
        let mut extra = 0.0;
        let mut any_new = false;
        for id in notes {
            if !page.notes.contains(id)
                && let Some(nb) = self.notes.get(id)
            {
                extra += nb.height;
                any_new = true;
            }
        }
        if any_new && page.notes.is_empty() {
            extra += self.sep_h;
        }
        extra
    }

    fn add_notes(&mut self, notes: &[NoteId]) {
        let extra = self.notes_extra(notes);
        let known = self.notes;
        let page = self.page_mut();
        for id in notes {
            if !page.notes.contains(id) && known.contains_key(id) {
                page.notes.push(*id);
            }
        }
        page.notes_h += extra;
    }

    /// How many lines of `pl` from `i` fit (gap above the first one included), and whether
    /// the last counted line ends with a manual page/column break.
    fn count_fit(&self, pl: &ParaLayout, i: usize, gap: f32) -> (usize, bool) {
        let bottom = self.bottom();
        let mut y = self.y + gap;
        let mut extra_notes: Vec<NoteId> = Vec::new();
        let mut k = 0;
        for line in &pl.lines[i..] {
            extra_notes.extend(line.notes.iter().copied());
            let need = self.notes_extra(&extra_notes);
            if y + line.height > bottom - need + EPS {
                break;
            }
            y += line.height;
            k += 1;
            if line.brk.is_some() {
                return (k, true);
            }
        }
        (k, false)
    }

    /// Place one paragraph line at the current y (after `gap`).
    fn place_line(&mut self, pl: &ParaLayout, li: usize, top: u32, gap: f32) {
        let line: &PLine = &pl.lines[li];
        self.y += gap;
        let x = self.col_x();
        let y = self.y;
        let page_index = self.page_index();
        let body_x = self.page().page.body.x;
        if let Some(d) = &pl.deco {
            let up = if li == 0 && d.join_prev && !self.at_top {
                gap
            } else {
                0.0
            };
            let f = Frag {
                items: deco_items(d, 0.0, line.height, li == 0, li + 1 == pl.lines.len(), up),
                ..Frag::default()
            };
            f.place(&mut self.page_mut().body, x, y, None);
        }
        line.frag.place(&mut self.page_mut().body, x, y, Some(top));
        if line.revised && line.height > 0.0 {
            self.page_mut()
                .body
                .items
                .push(change_bar(body_x, y, line.height));
        }
        if let Some((lvl, text)) = &line.heading {
            let path = line
                .frag
                .lines
                .first()
                .map(|l| {
                    let mut p = l.path.clone();
                    set_top(&mut p, top);
                    p
                })
                .unwrap_or_else(|| BlockPath::top(top as usize));
            self.headings.push(HeadingEntry {
                level: *lvl,
                text: text.clone(),
                page: page_index,
                y,
                path,
            });
        }
        if !line.notes.is_empty() {
            let notes = line.notes.clone();
            self.add_notes(&notes);
        }
        self.y += line.height;
        self.region_max = self.region_max.max(self.y);
        self.at_top = false;
    }

    /// Height the keep-with-next chain starting at block `i` needs on one page, or `None`
    /// when it cannot fit on any page (Word then gives up on the keep).
    ///
    /// The chain is block `i` (a keep-with-next paragraph), every following keep-with-next
    /// paragraph of the same section and the block after them; of that last block only
    /// what must stay with the chain counts (two lines with widow control, else one; a
    /// table's first row). The walk stops as soon as the chain is taller than a column, so
    /// documents where every paragraph keeps with the next stay linear.
    pub(crate) fn chain_need(
        &self,
        layouts: &[Arc<BlockLayout>],
        block_sec: &[usize],
        i: usize,
    ) -> Option<f32> {
        let cap = self.column_height() + EPS;
        let n = layouts.len().min(block_sec.len());
        let mut need = 0.0f32;
        let mut prev: Option<PrevSpacing> = None;
        let mut j = i;
        while j < n && (j == i || block_sec[j] == block_sec[i]) {
            // Chains of hundreds of zero-height (hidden) paragraphs: give up, as on a page.
            if j - i > MAX_CHAIN {
                return None;
            }
            let link = j == i || matches!(&*layouts[j], BlockLayout::Para(p) if p.keep_next);
            let last = !link || j + 1 >= n || block_sec[j + 1] != block_sec[i];
            match &*layouts[j] {
                BlockLayout::Para(p) => {
                    let gap = if j == i {
                        self.top_gap(p)
                    } else {
                        para_gap(prev.as_ref(), p, self.settings.add_spacing)
                    };
                    let lines = if last {
                        let k = if p.widow_control { 2 } else { 1 };
                        p.lines.iter().take(k).map(|l| l.height).sum::<f32>()
                    } else {
                        p.lines_height()
                    };
                    need += gap + lines;
                    prev = Some(PrevSpacing::of(p));
                }
                BlockLayout::Table(t) => {
                    need += prev.as_ref().map_or(0.0, |p| p.after);
                    need += t.rows.first().map_or(0.0, |r| r.height);
                    prev = None;
                }
                BlockLayout::Empty => {}
            }
            if need > cap {
                return None;
            }
            if last {
                break;
            }
            j += 1;
        }
        Some(need)
    }

    /// Break before a keep-with-next chain that does not fit here but fits on a page.
    pub(crate) fn keep_chain(&mut self, need: Option<f32>) {
        if self.at_top {
            return;
        }
        let Some(need) = need else { return };
        let remaining = self.bottom() - self.y;
        if need > remaining + EPS && need <= self.column_height() + EPS {
            self.next_column();
        }
    }

    /// The flow is at the top of a column (nothing placed in it yet).
    pub(crate) fn at_top(&self) -> bool {
        self.at_top
    }

    /// Place a paragraph.
    pub(crate) fn place_para(&mut self, pl: &ParaLayout, top: u32) {
        // "Page break before" starts a new *page*: at the top of a later column it still
        // moves on (only the first block of a page adds no blank page).
        if pl.page_break_before && (!self.at_top || self.col > 0) {
            self.new_page();
            if self.settings.legacy_breaks {
                self.keep_before = true;
            }
        }
        let pi = self.page_index();
        self.block_page.entry(top as usize).or_insert(pi);
        let n = pl.lines.len();
        let mut i = 0;
        let mut guard = 0usize;
        while i < n {
            guard += 1;
            if guard > n * 4 + 16 {
                // Defensive: never loop forever on pathological input.
                break;
            }
            let gap = if i == 0 { self.top_gap(pl) } else { 0.0 };
            let (fit, hit_break) = self.count_fit(pl, i, gap);
            let remaining = n - i;
            let mut take = fit;
            if take < remaining && !hit_break {
                if pl.keep_lines
                    && i == 0
                    && !self.at_top
                    && pl.lines_height() <= self.column_height() + EPS
                {
                    take = 0;
                } else if pl.widow_control {
                    if i == 0 && take == 1 && !self.at_top {
                        // Orphan: a single first line never stays at the page bottom.
                        take = 0;
                    }
                    if take > 0 && remaining - take == 1 {
                        // Widow: pull one more line over, if two still stay here.
                        if take >= 3 || (i > 0 && take >= 2) {
                            take -= 1;
                        } else if !self.at_top {
                            take = 0;
                        }
                    }
                }
                if take == 0 && self.at_top {
                    take = fit.max(1).min(remaining);
                }
            }
            if take == 0 && self.at_top {
                take = 1;
            }
            for k in i..i + take {
                let g = if k == 0 { gap } else { 0.0 };
                self.place_line(pl, k, top, g);
            }
            i += take;
            let brk = if take > 0 { pl.lines[i - 1].brk } else { None };
            match brk {
                Some(FlowBreak::Page) => self.new_page(),
                Some(FlowBreak::Column) => self.next_column(),
                None if i < n => self.next_column(),
                None => {}
            }
            if brk.is_some() && self.settings.legacy_breaks {
                self.keep_before = true;
            }
        }
        self.prev = Some(PrevSpacing::of(pl));
    }

    /// Place a row fragment; returns where its bottom borders went when it ends the row.
    fn place_rowfrag(&mut self, rf: &RowFrag, x: f32, top: u32) -> Option<RowEnd> {
        let y = self.y;
        let page_index = self.page_index();
        let body_x = self.page().page.body.x;
        let first = self.page().body.items.len();
        rf.frag.place(&mut self.page_mut().body, x, y, Some(top));
        let end = rf.done.then(|| {
            let mut items = rf.page_end_bottom.clone();
            for it in &mut items {
                translate_item(it, x, y);
            }
            RowEnd {
                page: page_index,
                start: first + rf.frag.items.len() - rf.bottom_items.min(rf.frag.items.len()),
                count: rf.bottom_items,
                items,
            }
        });
        if rf.revised && rf.height > 0.0 {
            self.page_mut()
                .body
                .items
                .push(change_bar(body_x, y, rf.height));
        }
        for (lvl, text, dy, path) in &rf.headings {
            let mut path = path.clone();
            set_top(&mut path, top);
            self.headings.push(HeadingEntry {
                level: *lvl,
                text: text.clone(),
                page: page_index,
                y: y + dy,
                path,
            });
        }
        if !rf.notes.is_empty() {
            let notes = rf.notes.clone();
            self.add_notes(&notes);
        }
        self.y += rf.height;
        self.region_max = self.region_max.max(self.y);
        self.at_top = false;
        end
    }

    /// A page or column break follows the row whose bottom borders are `end`: draw the
    /// borders Word uses at a break instead (inside borders never show at a break).
    fn end_row_at_break(&mut self, end: RowEnd) {
        if end.page != self.page_index() {
            return;
        }
        let items = &mut self.page_mut().body.items;
        if end.start <= items.len() && end.start + end.count <= items.len() {
            items.splice(end.start..end.start + end.count, end.items);
        }
    }

    /// Place a table, splitting rows across pages.
    pub(crate) fn place_table(&mut self, tl: &TableLayout, top: u32, story: StoryId) {
        let pi = self.page_index();
        self.block_page.entry(top as usize).or_insert(pi);
        if !self.at_top {
            self.y += self.prev.as_ref().map_or(0.0, |p| p.after);
        }
        self.prev = None;
        let rows = tl.rows.len();
        let header_rows = tl.header_rows.min(rows);
        let header_h: f32 = tl.rows[..header_rows].iter().map(|r| r.height).sum();
        let mut r = 0;
        let mut cursors: Vec<CellCursor> = Vec::new();
        let mut fresh_row = true;
        // The column holds nothing but (repeated) header rows: as good as an empty page, so
        // content that does not fit below them is placed anyway (else every page would
        // get only the header rows, forever).
        let mut only_headers = false;
        // Bottom borders of the last row that ended in this column.
        let mut row_end: Option<RowEnd> = None;
        let mut guard = 0usize;
        while r < rows {
            guard += 1;
            if guard > rows * 64 + 1024 {
                break;
            }
            if fresh_row {
                cursors = vec![CellCursor::default(); tl.rows[r].cells.len()];
                fresh_row = false;
            }
            let x = self.col_x() + tl.x;
            let need = row_remaining(tl, r, &cursors);
            // Footnotes referenced in the rest of the row need room on this page too
            // (reserved for all of them, also when the row is split).
            let note_ids = row_notes(tl, r, &cursors);
            let avail = self.bottom() - self.y - self.notes_extra(&note_ids);
            let row = &tl.rows[r];
            // The fragment starts a page or column after a break inside the table.
            let page_top = self.at_top && !only_headers;
            if need <= avail + EPS {
                let rf = render_row(tl, r, &mut cursors, None, page_top, story);
                // Header rows placed at the top of a page count as "nothing placed yet".
                let was_top = self.at_top || only_headers;
                row_end = self.place_rowfrag(&rf, x, top);
                only_headers = was_top && r < header_rows;
                r += 1;
                fresh_row = true;
                continue;
            }
            let top_like = self.at_top || only_headers;
            let column_h = self.column_height();
            let starts_fresh = cursors.iter().all(|c| c.next == 0);
            let move_whole =
                !top_like && row.cant_split && starts_fresh && need <= column_h - header_h;
            if !move_whole {
                let mut next = cursors.clone();
                let mut rf = render_row(tl, r, &mut next, Some(avail), page_top, story);
                if !rf.placed_any && top_like {
                    // Nothing fits even on an empty page: place the row and let it overflow.
                    next = cursors.clone();
                    rf = render_row(tl, r, &mut next, None, page_top, story);
                }
                if rf.placed_any || top_like {
                    cursors = next;
                    row_end = self.place_rowfrag(&rf, x, top);
                    only_headers = false;
                    if rf.done {
                        r += 1;
                        fresh_row = true;
                        continue;
                    }
                }
            }
            // Continue on the next page/column, repeating header rows. The row that ended
            // here (if the break falls between rows) gets Word's page-end borders.
            if let Some(end) = row_end.take() {
                self.end_row_at_break(end);
            }
            self.next_column();
            if header_rows > 0 && r >= header_rows && header_h < self.column_height() * 0.8 {
                for h in 0..header_rows {
                    let x = self.col_x() + tl.x;
                    let mut rf = render_row_full(tl, h, story);
                    // A repeat is not new content: its headings are already in the
                    // Navigation pane and its footnotes on the first page.
                    rf.headings.clear();
                    rf.notes.clear();
                    self.place_rowfrag(&rf, x, top);
                }
                only_headers = true;
                row_end = None;
            }
        }
    }

    /// Place stacked pieces (endnotes) one by one.
    pub(crate) fn place_pieces(&mut self, pieces: &[Piece]) {
        for p in pieces {
            if self.y + p.height > self.bottom() + EPS && !self.at_top {
                self.next_column();
            }
            let x = self.col_x();
            let y = self.y;
            p.frag.place(&mut self.page_mut().body, x, y, None);
            self.y += p.height;
            self.region_max = self.region_max.max(self.y);
            self.at_top = false;
        }
    }

    /// Endnote separator line at the current position.
    pub(crate) fn place_separator(&mut self) {
        if self.y + self.sep_h > self.bottom() + EPS && !self.at_top {
            self.next_column();
        }
        let x = self.col_x();
        let w = self.geom().column_width() / 3.0;
        let y = self.y + self.sep_h / 2.0;
        self.page_mut().body.items.push(Item::Line {
            x0: x,
            y0: y,
            x1: x + w,
            y1: y,
            width: 0.5,
            color: 0x000000,
            style: LineStyle::Solid,
        });
        self.y += self.sep_h;
        self.at_top = false;
    }

    pub(crate) fn finish(mut self) -> (Vec<PageState>, Vec<HeadingEntry>, HashMap<usize, usize>) {
        self.close_region();
        (self.pages, self.headings, self.block_page)
    }
}

/// Where the bottom borders of a placed row went on its page, and Word's borders for a
/// break that follows it (already translated).
pub(crate) struct RowEnd {
    page: usize,
    start: usize,
    count: usize,
    items: Vec<Item>,
}

/// Footnotes referenced by the pieces of row `r` not placed yet.
fn row_notes(tl: &TableLayout, r: usize, cursors: &[CellCursor]) -> Vec<NoteId> {
    let mut out = Vec::new();
    for (i, cell) in tl.rows[r].cells.iter().enumerate() {
        let from = cursors.get(i).map_or(0, |c| c.next).min(cell.pieces.len());
        for p in &cell.pieces[from..] {
            out.extend(p.notes.iter().copied());
        }
    }
    out
}

fn change_bar(body_x: f32, y: f32, h: f32) -> Item {
    let x = (body_x - 9.0).max(1.0);
    Item::Line {
        x0: x,
        y0: y,
        x1: x,
        y1: y + h,
        width: 0.75,
        color: CHANGE_BAR,
        style: LineStyle::Solid,
    }
}

impl FlowSnapshot {
    /// Pages that existed when the snapshot was taken.
    pub(crate) fn pages_len(&self) -> usize {
        self.pages_len
    }
}
