//! Tables and block stacking.
//!
//! A table is laid out once, unpaginated: grid columns, cells with their content as
//! *pieces* (paragraph lines and nested-table rows), row heights, vertical merges and
//! resolved borders. Pagination ([`crate::flow`]) then places rows, splitting a row line by
//! line across pages through [`render_row`] with per-cell cursors.
//!
//! [`stack_blocks`] stacks the blocks of a container that is never paginated on its own
//! (a cell, a header/footer, a note) applying the paragraph spacing rules.

use aw_model::{
    Block, BlockPath, CellMargins, CellVAlign, Document, HeightRule, NoteId, Rgb, StoryId, Table,
    TableBorders, TableProps, TableWidth, VMerge,
};

use crate::frag::Frag;
use crate::para::{Env, ParaCtx, ParaDeco, ParaLayout, ParaSpec, layout_paragraph};
use crate::text::TextCache;
use crate::util::{EPS, Edge, clamp_len, pos_len, push_edge, tw};
use crate::{CellBox, Item, Rect};

/// Resolved paragraph properties and context of one paragraph, in document order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ParaEntry {
    pub rp: aw_model::ResolvedPara,
    pub ctx: ParaCtx,
}

/// A vertical unit of cell/story content: a paragraph line or a nested-table row.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Piece {
    /// Top relative to the container's content top.
    pub top: f32,
    pub height: f32,
    /// Space above the piece that stays with it when a split row continues with it at
    /// the top of a page: the space before of a paragraph's first line that the previous
    /// paragraph's space after did not absorb (Word keeps that much Space Before at the
    /// top of a page inside table cells; see [`space_before_at_top`]). Never more than the
    /// gap above it.
    pub lead: f32,
    /// For a paragraph line: its place in the paragraph and the paragraph's keep rules,
    /// which decide where a row may break across pages.
    pub line_of: Option<LineOf>,
    /// Content relative to (container content left, piece top).
    pub frag: Frag,
    pub notes: Vec<NoteId>,
    pub revised: bool,
    pub heading: Option<(u8, String)>,
}

impl Piece {
    pub(crate) fn bottom(&self) -> f32 {
        self.top + self.height
    }
}

/// A paragraph line's place in its paragraph (for widow/orphan control and keep-lines
/// when a table row breaks across pages).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LineOf {
    /// Line index in the paragraph.
    pub line: u32,
    /// Lines in the paragraph.
    pub lines: u32,
    pub widow_control: bool,
    pub keep_lines: bool,
}

/// Where a cell's content may break, given that the pieces `from..to` fit on this page
/// (`to < pieces.len()`): Word applies widow/orphan control and "keep lines together" to
/// the paragraphs of a row that breaks across pages, as it does in the body. Moving lines
/// is only possible while something is left on this page (`> from`).
pub(crate) fn keep_break(pieces: &[Piece], from: usize, to: usize) -> usize {
    if to <= from || to >= pieces.len() {
        return to;
    }
    let Some(next) = pieces[to].line_of else {
        return to;
    };
    if next.line == 0 {
        // The break falls between blocks.
        return to;
    }
    let line = next.line as usize;
    // First line of the paragraph the break falls in (in this cell's pieces; a merged
    // cell's paragraph can begin in an earlier row) and lines of it on this page.
    let Some(start) = to.checked_sub(line) else {
        return to;
    };
    if pieces[start..to].iter().enumerate().any(|(k, p)| {
        p.line_of
            .is_none_or(|l| l.line as usize != k || l.lines != next.lines)
    }) {
        return to;
    }
    let here = to - start.max(from);
    let after = (next.lines - next.line) as usize;
    let starts_here = start >= from;
    let whole = |t: usize| {
        if starts_here && start > from {
            start
        } else {
            t
        }
    };
    if next.keep_lines && starts_here && start > from {
        return start;
    }
    if !next.widow_control {
        return to;
    }
    if starts_here && here == 1 {
        // Orphan: a first line never stays alone at the page bottom.
        return whole(to);
    }
    if after == 1 {
        // Widow: pull one more line over if two (or, for a paragraph continued from an
        // earlier page, one) still stay here.
        if here >= 3 || (!starts_here && here >= 2) {
            return to - 1;
        }
        return whole(to);
    }
    to
}

/// Spacing state of the previous paragraph in a container (collapse rule).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PrevSpacing {
    pub style: String,
    pub contextual: bool,
    pub after: f32,
}

impl PrevSpacing {
    pub(crate) fn of(pl: &ParaLayout) -> Self {
        Self {
            style: pl.style.clone(),
            contextual: pl.contextual,
            after: pl.after,
        }
    }
}

/// Vertical gap between the previous paragraph and `cur` (research/editing-behaviours.md
/// §14.3, GAPS.md A1): `a + max(0, b - A.after)` with contextual spacing applied, or `a + b`
/// when `doNotUseHTMLParagraphAutoSpacing` is set.
pub(crate) fn para_gap(prev: Option<&PrevSpacing>, cur: &ParaLayout, add: bool) -> f32 {
    match prev {
        None => cur.before,
        Some(a) => {
            let same = a.style == cur.style;
            let a_eff = if a.contextual && same { 0.0 } else { a.after };
            let b = if cur.contextual && same {
                0.0
            } else {
                cur.before
            };
            if add {
                a_eff + b
            } else {
                a_eff + (b - a.after).max(0.0)
            }
        }
    }
}

/// The space before `cur` that it keeps at the top of a page when a table row breaks in
/// front of it: the part of the gap above it that is its own Space Before. With HTML
/// paragraph auto spacing (Word's default) the previous paragraph's Space After absorbs
/// that much of `cur`'s Space Before, so only `before - prev.after` (if positive) moves to
/// the new page; with `add` (`doNotUseHTMLParagraphAutoSpacing`) the whole Space Before
/// does. Contextual spacing removes it next to a paragraph of the same style. Measured
/// against Word: 2 pt before after 2 pt after starts the page with nothing, 2 pt before
/// after 0 pt after keeps 2 pt.
pub(crate) fn space_before_at_top(prev: Option<&PrevSpacing>, cur: &ParaLayout, add: bool) -> f32 {
    let before = cur.before.max(0.0);
    match prev {
        None => before,
        Some(a) if cur.contextual && a.style == cur.style => 0.0,
        Some(_) if add => before,
        Some(a) => (before - a.after.max(0.0)).max(0.0),
    }
}

/// Paragraph border/shading items for one line of the paragraph.
///
/// `extend_up` stretches the fill and side borders over the gap above (paragraphs with the
/// same borders form one box).
pub(crate) fn deco_items(
    deco: &ParaDeco,
    top: f32,
    h: f32,
    first: bool,
    last: bool,
    extend_up: f32,
) -> Vec<Item> {
    let mut out = Vec::new();
    let y0 = top - extend_up.max(0.0);
    let y1 = top + h;
    let pad = |e: &Option<Edge>| e.map_or(0.0, |e| e.space + e.width / 2.0);
    let x0 = deco.left - pad(&deco.left_edge);
    let x1 = deco.right + pad(&deco.right_edge);
    if let Some(fill) = deco.fill {
        out.push(Item::Fill {
            rect: Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)),
            color: fill,
        });
    }
    if let Some(e) = &deco.left_edge {
        push_edge(&mut out, e, x0, y0, x0, y1);
    }
    if let Some(e) = &deco.right_edge {
        push_edge(&mut out, e, x1, y0, x1, y1);
    }
    if first && let Some(e) = &deco.top {
        let y = top + e.width / 2.0;
        push_edge(&mut out, e, x0, y, x1, y);
    }
    if last && let Some(e) = &deco.bottom {
        let y = y1 - e.width / 2.0;
        push_edge(&mut out, e, x0, y, x1, y);
    }
    out
}

/// Pieces of a stacked container and its total height.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Stack {
    pub pieces: Vec<Piece>,
    pub height: f32,
}

/// Inputs shared by a stack of blocks.
pub(crate) struct StackSpec<'a> {
    /// Path of the container (`[]` for a story, `[.., row, cell]` for a cell).
    pub prefix: &'a [u32],
    pub width: f32,
    pub table_style: Option<&'a str>,
    /// The table-style regions of the cell (empty outside tables).
    pub conds: aw_model::CondSet,
    pub bg: Option<Rgb>,
    pub in_cell: bool,
}

/// Stack `blocks` of one container (cell, header/footer, note), consuming their entries.
pub(crate) fn stack_blocks(
    env: &Env,
    tc: &mut TextCache,
    blocks: &mut dyn Iterator<Item = &Block>,
    spec: &StackSpec,
    entries: &[ParaEntry],
    cursor: &mut usize,
) -> Stack {
    let blocks: Vec<&Block> = blocks.collect();
    let n = blocks.len();
    let add = env.doc.settings.do_not_use_html_paragraph_auto_spacing;
    let mut pieces = Vec::new();
    let mut y = 0.0f32;
    let mut prev: Option<PrevSpacing> = None;
    let mut tail = 0.0f32;
    for (i, block) in blocks.into_iter().enumerate() {
        let mut path = spec.prefix.to_vec();
        path.push(i as u32);
        let path = BlockPath(path);
        match block {
            Block::Paragraph(p) => {
                let Some(entry) = entries.get(*cursor) else {
                    break;
                };
                *cursor += 1;
                let ps = ParaSpec {
                    para: p,
                    rp: &entry.rp,
                    path,
                    width: spec.width,
                    table_style: spec.table_style,
                    conds: spec.conds,
                    bg: spec.bg,
                    cell_end: spec.in_cell && i + 1 == n,
                    ctx: &entry.ctx,
                };
                let pl = layout_paragraph(env, tc, &ps);
                let gap = para_gap(prev.as_ref(), &pl, add);
                let lead = space_before_at_top(prev.as_ref(), &pl, add).min(gap);
                y += gap;
                let joined = pl.deco.as_ref().is_some_and(|d| d.join_prev);
                let nl = pl.lines.len();
                for (li, line) in pl.lines.iter().enumerate() {
                    let mut frag = Frag::default();
                    if let Some(d) = &pl.deco {
                        let up = if li == 0 && joined { gap } else { 0.0 };
                        frag.items.extend(deco_items(
                            d,
                            0.0,
                            line.height,
                            li == 0,
                            li + 1 == nl,
                            up,
                        ));
                    }
                    frag.append(&line.frag, 0.0, 0.0);
                    pieces.push(Piece {
                        top: y,
                        height: line.height,
                        lead: if li == 0 { lead } else { 0.0 },
                        line_of: Some(LineOf {
                            line: li as u32,
                            lines: nl as u32,
                            widow_control: pl.widow_control,
                            keep_lines: pl.keep_lines,
                        }),
                        frag,
                        notes: line.notes.clone(),
                        revised: line.revised,
                        heading: line.heading.clone(),
                    });
                    y += line.height;
                }
                tail = pl.after;
                prev = Some(PrevSpacing::of(&pl));
            }
            Block::Table(t) => {
                y += prev.as_ref().map_or(0.0, |p| p.after);
                let tl = layout_table(env, tc, t, &path, spec.width, entries, cursor);
                for r in 0..tl.rows.len() {
                    let rf = render_row_full(&tl, r, env.story);
                    pieces.push(Piece {
                        top: y,
                        height: rf.height,
                        lead: 0.0,
                        line_of: None,
                        frag: rf.frag,
                        notes: rf.notes,
                        revised: rf.revised,
                        heading: None,
                    });
                    y += rf.height;
                }
                prev = None;
                tail = 0.0;
            }
            Block::Opaque(_) => {}
        }
    }
    Stack {
        pieces,
        height: y + tail,
    }
}

/// Stack pieces into one fragment.
pub(crate) fn stack_frag(stack: &Stack) -> Frag {
    let mut f = Frag::default();
    for p in &stack.pieces {
        f.append(&p.frag, 0.0, p.top);
    }
    f
}

// ---------------------------------------------------------------------------
// Table layout
// ---------------------------------------------------------------------------

/// How a cell takes part in a vertical merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Merge {
    None,
    /// First cell of a merge spanning `rows` rows.
    Start {
        rows: usize,
    },
    /// Covered by the cell above.
    Continue,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CellLayout {
    /// Cell index in the model row.
    pub cell: usize,
    /// Rectangle x/width relative to the table's left edge.
    pub x: f32,
    pub w: f32,
    /// top, right, bottom, left.
    pub margins: [f32; 4],
    pub pieces: Vec<Piece>,
    pub content_h: f32,
    pub fill: Option<Rgb>,
    /// Resolved top, right, bottom, left edges.
    pub edges: [Option<Edge>; 4],
    /// Top edge where the cell continues at the top of a page or column after a break
    /// inside the table, and bottom edge where it stops at a break: the cell's own border,
    /// else the table's top/bottom border. Word never draws inside borders (`insideH`) at
    /// a page break.
    pub page_edges: [Option<Edge>; 2],
    /// Space after the cell's last paragraph, below its last piece (unmerged cells).
    pub tail: f32,
    /// Vertical-alignment offset applied when the row is not split.
    pub v_offset: f32,
    pub merge: Merge,
    /// First grid column and span.
    pub grid: (usize, usize),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RowLayout {
    pub height: f32,
    pub cant_split: bool,
    pub header: bool,
    pub cells: Vec<CellLayout>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TableLayout {
    /// Left edge relative to the container's content left.
    pub x: f32,
    pub width: f32,
    pub rows: Vec<RowLayout>,
    /// Rows repeated at the top of each page.
    pub header_rows: usize,
    /// Path of the table block (first element is a placeholder for top-level tables).
    pub path: BlockPath,
}

/// Table properties after the style chain and direct formatting.
#[derive(Default)]
struct TblProps {
    width: Option<TableWidth>,
    jc: Option<String>,
    indent: Option<i32>,
    borders: TableBorders,
    shading: Option<aw_model::Shading>,
    margins: CellMargins,
    fixed: bool,
}

fn merge_table_props(acc: &mut TblProps, p: &TableProps) {
    if p.width.is_some() {
        acc.width = p.width;
    }
    if p.jc.is_some() {
        acc.jc = p.jc.clone();
    }
    if p.indent.is_some() {
        acc.indent = p.indent;
    }
    if let Some(b) = &p.borders {
        let set = |slot: &mut Option<aw_model::Border>, v: &Option<aw_model::Border>| {
            if v.is_some() {
                *slot = v.clone();
            }
        };
        set(&mut acc.borders.top, &b.top);
        set(&mut acc.borders.left, &b.left);
        set(&mut acc.borders.bottom, &b.bottom);
        set(&mut acc.borders.right, &b.right);
        set(&mut acc.borders.inside_h, &b.inside_h);
        set(&mut acc.borders.inside_v, &b.inside_v);
    }
    if p.shading.is_some() {
        acc.shading = p.shading.clone();
    }
    if let Some(f) = p.fixed_layout {
        acc.fixed = f;
    }
    if let Some(m) = &p.cell_margins {
        let set = |slot: &mut Option<i32>, v: Option<i32>| {
            if v.is_some() {
                *slot = v;
            }
        };
        set(&mut acc.margins.top, m.top);
        set(&mut acc.margins.left, m.left);
        set(&mut acc.margins.bottom, m.bottom);
        set(&mut acc.margins.right, m.right);
    }
}

/// The table style in effect: the named table style, else the default table style.
pub(crate) fn table_style_id<'a>(doc: &'a Document, table: &'a Table) -> Option<&'a str> {
    doc.table_style_of(table)
}

fn resolve_table_props(doc: &Document, table: &Table) -> TblProps {
    let mut acc = TblProps::default();
    let sheet = &doc.styles;
    if let Some(id) = table_style_id(doc, table) {
        let mut chain = sheet.chain(id);
        chain.reverse();
        for s in chain {
            if let Some(ts) = &s.table {
                merge_table_props(&mut acc, &ts.table);
            }
        }
    }
    merge_table_props(&mut acc, &table.props);
    acc
}

/// Grid column widths in points, extended so every row fits.
fn grid_widths(table: &Table, props: &TblProps, avail: f32, nested: bool) -> Vec<f32> {
    let mut grid: Vec<f32> = table.grid.iter().map(|&w| pos_len(tw(w))).collect();
    let needed = table
        .rows
        .iter()
        .map(|r| {
            usize::from(r.props.grid_before.unwrap_or(0))
                + r.cells
                    .iter()
                    .map(|c| usize::from(c.props.grid_span.unwrap_or(1).max(1)))
                    .sum::<usize>()
                + usize::from(r.props.grid_after.unwrap_or(0))
        })
        .max()
        .unwrap_or(0)
        .min(512);
    let known = grid.len();
    if grid.len() < needed {
        grid.resize(needed, 0.0);
    }
    // Columns the grid lacks or leaves at zero width (files from other generators): take
    // them from the widths (`w:tcW`) of the cells that span only that column.
    if grid.iter().any(|w| *w <= EPS) {
        for row in &table.rows {
            let mut gc = usize::from(row.props.grid_before.unwrap_or(0));
            for c in &row.cells {
                let span = usize::from(c.props.grid_span.unwrap_or(1).max(1));
                let w = match c.props.width {
                    Some(TableWidth::Dxa(w)) => pos_len(tw(w)),
                    Some(TableWidth::Pct(p)) => avail * (p as f32 / 5000.0).clamp(0.0, 1.0),
                    _ => 0.0,
                };
                if span == 1
                    && let Some(g) = grid.get_mut(gc)
                    && *g <= EPS
                    && w > EPS
                {
                    *g = w;
                }
                gc = gc.saturating_add(span);
            }
        }
    }
    // Missing columns still unknown: share what is left of the available width.
    let total: f32 = grid.iter().sum();
    let missing = grid[known.min(grid.len())..]
        .iter()
        .filter(|w| **w <= EPS)
        .count();
    if missing > 0 {
        let rest = (avail - total).max(0.0);
        let each = if rest > 1.0 {
            rest / missing as f32
        } else {
            (avail / needed.max(1) as f32).max(18.0)
        };
        for w in grid[known..].iter_mut().filter(|w| **w <= EPS) {
            *w = each;
        }
    }
    if grid.iter().sum::<f32>() <= EPS && !grid.is_empty() {
        let each = avail / grid.len() as f32;
        grid.iter_mut().for_each(|w| *w = each);
    }
    if let Some(TableWidth::Pct(p)) = props.width {
        let target = avail * (p as f32 / 5000.0).clamp(0.0, 10.0);
        let sum: f32 = grid.iter().sum();
        if sum > EPS && target > EPS {
            let k = target / sum;
            grid.iter_mut().for_each(|w| *w *= k);
        }
    }
    // An autofit table nested in a cell never overflows its cell.
    let sum: f32 = grid.iter().sum();
    if nested && !props.fixed && sum > avail + 0.5 && sum > EPS {
        let k = avail / sum;
        grid.iter_mut().for_each(|w| *w *= k);
    }
    grid
}

/// Tables nested deeper than this are not laid out (their content is skipped). Files cannot
/// get near it (aw-docx bounds XML depth), but a model built in memory can, and every level
/// costs stack.
pub(crate) const MAX_TABLE_DEPTH: usize = 64;

/// Lay out a table at container width `avail`.
pub(crate) fn layout_table(
    env: &Env,
    tc: &mut TextCache,
    table: &Table,
    path: &BlockPath,
    avail: f32,
    entries: &[ParaEntry],
    cursor: &mut usize,
) -> TableLayout {
    // Nested table paths grow by [row, cell, block] per level.
    if path.0.len().saturating_sub(1) / 3 >= MAX_TABLE_DEPTH {
        skip_table_entries(table, cursor);
        return TableLayout {
            x: 0.0,
            width: 0.0,
            rows: Vec::new(),
            header_rows: 0,
            path: path.clone(),
        };
    }
    let doc = env.doc;
    let props = resolve_table_props(doc, table);
    let style = table.props.style.as_deref();
    let grid = grid_widths(table, &props, avail, path.0.len() > 1);
    let mut edges_x = Vec::with_capacity(grid.len() + 1);
    let mut acc = 0.0;
    edges_x.push(0.0);
    for w in &grid {
        acc += w;
        edges_x.push(acc);
    }
    let gx = |i: usize| edges_x[i.min(edges_x.len() - 1)];
    let table_w = gx(grid.len());

    let tm = &props.margins;
    let table_fill = props.shading.as_ref().and_then(|s| doc.shading_rgb(s));
    // Shading set on the table itself beats its style's cell shading.
    let direct_table_fill = table
        .props
        .shading
        .as_ref()
        .and_then(|s| doc.shading_rgb(s));
    let tb = &props.borders;
    let edge = |b: &Option<aw_model::Border>| b.as_ref().and_then(|b| Edge::from_border(doc, b));

    // --- rows and cells -------------------------------------------------------------
    let mut rows: Vec<RowLayout> = Vec::with_capacity(table.rows.len());
    // Cell-level edges (Some(None) = explicitly none) for conflict resolution.
    let mut cell_edges: Vec<Vec<[Option<Option<Edge>>; 4]>> = Vec::new();
    for (ri, row) in table.rows.iter().enumerate() {
        let mut gc = usize::from(row.props.grid_before.unwrap_or(0));
        let mut cells = Vec::with_capacity(row.cells.len());
        let mut ce = Vec::with_capacity(row.cells.len());
        for (ci, cell) in row.cells.iter().enumerate() {
            let span = usize::from(cell.props.grid_span.unwrap_or(1).max(1));
            let (x0, x1) = (gx(gc), gx(gc + span));
            let cm = cell.props.margins.as_ref();
            let m = |c: Option<i32>, t: Option<i32>, d: f32| c.or(t).map_or(d, |v| pos_len(tw(v)));
            let margins = [
                m(cm.and_then(|c| c.top), tm.top, 0.0),
                m(cm.and_then(|c| c.right), tm.right, 5.4),
                m(cm.and_then(|c| c.bottom), tm.bottom, 0.0),
                m(cm.and_then(|c| c.left), tm.left, 5.4),
            ];
            let w = (x1 - x0).max(0.0);
            let content_w = (w - margins[1] - margins[3]).max(1.0);
            // The table style's cell formatting for this cell's regions (header row,
            // bands ...): below the cell's own shading and borders, above the table's.
            let cs = doc.table_cell_style(table, ri, ci);
            let fill = cell
                .props
                .shading
                .as_ref()
                .and_then(|s| doc.shading_rgb(s))
                .or(direct_table_fill)
                .or_else(|| cs.shading.as_ref().and_then(|s| doc.shading_rgb(s)))
                .or(table_fill);
            let merge = if cell.props.v_merge == Some(VMerge::Continue) && ri > 0 {
                Merge::Continue
            } else {
                Merge::None
            };
            let mut cell_path = path.0.clone();
            cell_path.extend([ri as u32, ci as u32]);
            let stack = if merge == Merge::Continue {
                // Covered cells show the merged cell's content; skip their own paragraphs.
                skip_entries(&mut cell.blocks.iter(), cursor);
                Stack::default()
            } else {
                stack_blocks(
                    env,
                    tc,
                    &mut cell.blocks.iter(),
                    &StackSpec {
                        prefix: &cell_path,
                        width: content_w,
                        table_style: style,
                        conds: cs.conds,
                        bg: fill,
                        in_cell: true,
                    },
                    entries,
                    cursor,
                )
            };
            let cb = cell.props.borders.as_ref();
            let cedge = |b: Option<&Option<aw_model::Border>>| {
                b.and_then(|b| b.as_ref())
                    .map(|b| Edge::from_border(doc, b))
            };
            // The cell's own borders win over its style's region borders.
            let sedge = |k: usize| cs.edges[k].as_ref().map(|b| Edge::from_border(doc, b));
            ce.push([
                cedge(cb.map(|b| &b.top)).or_else(|| sedge(0)),
                cedge(cb.map(|b| &b.right)).or_else(|| sedge(1)),
                cedge(cb.map(|b| &b.bottom)).or_else(|| sedge(2)),
                cedge(cb.map(|b| &b.left)).or_else(|| sedge(3)),
            ]);
            let v_align = cell.props.v_align.unwrap_or(CellVAlign::Top);
            cells.push(CellLayout {
                cell: ci,
                x: x0,
                w,
                margins,
                content_h: stack.height,
                tail: if merge == Merge::None {
                    (stack.height - stack.pieces.last().map_or(0.0, Piece::bottom)).max(0.0)
                } else {
                    0.0
                },
                pieces: stack.pieces,
                fill,
                edges: [None; 4],
                page_edges: [None; 2],
                v_offset: match v_align {
                    CellVAlign::Top => 0.0,
                    CellVAlign::Center => 0.5,
                    CellVAlign::Bottom => 1.0,
                },
                merge,
                grid: (gc, span),
            });
            gc += span;
        }
        let (min_h, exact) = match row.props.height {
            Some((h, HeightRule::Exact)) if h != 0 => (pos_len(tw(h.saturating_abs())), true),
            Some((h, HeightRule::AtLeast)) => (pos_len(tw(h)), false),
            _ => (0.0, false),
        };
        let content = cells
            .iter()
            .filter(|c| c.merge == Merge::None)
            .map(|c| c.margins[0] + c.content_h + c.margins[2])
            .fold(0.0f32, f32::max);
        let height = if exact { min_h } else { content.max(min_h) };
        rows.push(RowLayout {
            height,
            cant_split: row.props.cant_split.unwrap_or(false) || exact,
            header: row.props.header.unwrap_or(false),
            cells,
        });
        cell_edges.push(ce);
    }

    // --- vertical merges ----------------------------------------------------------------
    for r in 0..rows.len() {
        for c in 0..rows[r].cells.len() {
            if rows[r].cells[c].merge == Merge::Continue {
                continue;
            }
            let g = rows[r].cells[c].grid.0;
            let mut span = 1;
            while let Some(below) = rows.get(r + span)
                && below
                    .cells
                    .iter()
                    .any(|bc| bc.grid.0 == g && bc.merge == Merge::Continue)
            {
                span += 1;
            }
            if span > 1 {
                rows[r].cells[c].merge = Merge::Start { rows: span };
            }
        }
        // Rows whose height did not count merged starts.
        let start_cells: Vec<usize> = (0..rows[r].cells.len())
            .filter(|&c| matches!(rows[r].cells[c].merge, Merge::Start { .. }))
            .collect();
        for c in start_cells {
            let Merge::Start { rows: span } = rows[r].cells[c].merge else {
                continue;
            };
            let cell = &rows[r].cells[c];
            let need = cell.margins[0] + cell.content_h + cell.margins[2];
            let have: f32 = rows[r..r + span].iter().map(|rw| rw.height).sum();
            if need > have + EPS {
                rows[r + span - 1].height += need - have;
            }
        }
    }
    // Vertical alignment offsets (merged cells use the whole span).
    for r in 0..rows.len() {
        for c in 0..rows[r].cells.len() {
            let span = match rows[r].cells[c].merge {
                Merge::Start { rows: n } => n,
                Merge::Continue => continue,
                Merge::None => 1,
            };
            let avail_h: f32 = rows[r..(r + span).min(rows.len())]
                .iter()
                .map(|rw| rw.height)
                .sum();
            let cell = &mut rows[r].cells[c];
            let free = (avail_h - cell.margins[0] - cell.margins[2] - cell.content_h).max(0.0);
            cell.v_offset *= free;
        }
    }
    // Distribute merged content over the rows it spans (each piece goes to the row its top
    // falls in), so a merge split across pages keeps its lines in order.
    for r in 0..rows.len() {
        for c in 0..rows[r].cells.len() {
            let Merge::Start { rows: span } = rows[r].cells[c].merge else {
                continue;
            };
            let g = rows[r].cells[c].grid.0;
            let mut bands = Vec::with_capacity(span);
            let mut acc = 0.0;
            for k in 0..span {
                bands.push(acc);
                acc += rows[r + k].height;
            }
            let start = &mut rows[r].cells[c];
            let off = start.v_offset;
            start.v_offset = 0.0;
            start.tail = 0.0;
            let margin_top = start.margins[0];
            let (fill, edges_src) = (start.fill, start.margins);
            let pieces = std::mem::take(&mut start.pieces);
            let mut per_row: Vec<Vec<Piece>> = vec![Vec::new(); span];
            for mut p in pieces {
                p.top += off;
                let abs = p.top + margin_top;
                let k = bands.iter().rposition(|&b| b <= abs + EPS).unwrap_or(0);
                p.top -= bands[k];
                per_row[k].push(p);
            }
            let mut per_row = per_row.into_iter();
            if let Some(first) = per_row.next() {
                rows[r].cells[c].pieces = first;
            }
            for (k, ps) in per_row.enumerate() {
                let row = &mut rows[r + k + 1];
                if let Some(cc) = row
                    .cells
                    .iter_mut()
                    .find(|bc| bc.grid.0 == g && bc.merge == Merge::Continue)
                {
                    cc.pieces = ps;
                    cc.fill = fill;
                    cc.margins = edges_src;
                    cc.v_offset = 0.0;
                }
            }
        }
    }

    // --- borders ------------------------------------------------------------------------
    let n_rows = rows.len();
    for r in 0..n_rows {
        let n_cells = rows[r].cells.len();
        for c in 0..n_cells {
            let ce = cell_edges[r][c];
            let cell = &rows[r].cells[c];
            let (g0, span) = cell.grid;
            let first_col = c == 0;
            let last_col = c + 1 == n_cells;
            let table_top = if r == 0 {
                edge(&tb.top)
            } else {
                edge(&tb.inside_h)
            };
            let table_bottom = if r + 1 == n_rows {
                edge(&tb.bottom)
            } else {
                edge(&tb.inside_h)
            };
            let table_left = if first_col {
                edge(&tb.left)
            } else {
                edge(&tb.inside_v)
            };
            let table_right = if last_col {
                edge(&tb.right)
            } else {
                edge(&tb.inside_v)
            };
            let mut top = ce[0].unwrap_or(table_top);
            let mut bottom = ce[2].unwrap_or(table_bottom);
            let mut left = ce[3].unwrap_or(table_left);
            let right = ce[1].unwrap_or(table_right);
            // Neighbours' cell-level edges compete (heavier wins).
            if r > 0
                && let Some(above) = rows[r - 1]
                    .cells
                    .iter()
                    .position(|a| a.grid.0 <= g0 && g0 < a.grid.0 + a.grid.1)
                && let Some(b) = cell_edges[r - 1][above][2]
            {
                top = Edge::heavier(top, b);
            }
            if r + 1 < n_rows
                && let Some(below) = rows[r + 1]
                    .cells
                    .iter()
                    .position(|a| a.grid.0 <= g0 && g0 < a.grid.0 + a.grid.1)
                && let Some(t) = cell_edges[r + 1][below][0]
            {
                bottom = Edge::heavier(bottom, t);
            }
            if c > 0
                && let Some(l) = cell_edges[r][c - 1][1]
            {
                left = Edge::heavier(left, l);
            }
            let _ = span;
            rows[r].cells[c].edges = [top, right, bottom, left];
            rows[r].cells[c].page_edges = [
                ce[0].unwrap_or(edge(&tb.top)),
                ce[2].unwrap_or(edge(&tb.bottom)),
            ];
        }
    }

    // --- horizontal position --------------------------------------------------------------
    let first_left_margin = rows
        .first()
        .and_then(|r| r.cells.first())
        .map_or(5.4, |c| c.margins[3]);
    let indent = props.indent.map_or(0.0, tw);
    let mut x = if doc.settings.compat_mode >= 15 {
        indent
    } else {
        indent - first_left_margin
    };
    match props.jc.as_deref() {
        Some("center") => x = (avail - table_w) / 2.0,
        Some("right" | "end") => x = avail - table_w,
        _ => {}
    }
    let header_rows = rows.iter().take_while(|r| r.header).count();
    TableLayout {
        x: clamp_len(x),
        width: table_w,
        rows,
        header_rows,
        path: path.clone(),
    }
}

/// Advance `cursor` past the paragraphs of blocks that are not laid out.
pub(crate) fn skip_entries(blocks: &mut dyn Iterator<Item = &Block>, cursor: &mut usize) {
    for b in blocks {
        match b {
            Block::Paragraph(_) => *cursor += 1,
            Block::Table(t) => skip_table_entries(t, cursor),
            Block::Opaque(_) => {}
        }
    }
}

/// Advance `cursor` past the paragraphs of a table that is not laid out.
fn skip_table_entries(table: &Table, cursor: &mut usize) {
    for row in &table.rows {
        for cell in &row.cells {
            skip_entries(&mut cell.blocks.iter(), cursor);
        }
    }
}

// ---------------------------------------------------------------------------
// Row rendering
// ---------------------------------------------------------------------------

/// Where a cell's content continues when its row is split across pages.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct CellCursor {
    /// Next piece to place.
    pub next: usize,
    /// Content offset of that piece (subtracted so it starts at the content top).
    pub offset: f32,
}

/// A rendered row (fragment), relative to (table left, fragment top).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RowFrag {
    pub frag: Frag,
    pub height: f32,
    pub notes: Vec<NoteId>,
    pub revised: bool,
    /// (outline level, text, piece y) of headings placed in this fragment.
    pub headings: Vec<(u8, String, f32, BlockPath)>,
    /// Every cell's content has been placed.
    pub done: bool,
    /// At least one piece was placed.
    pub placed_any: bool,
    /// When the row ends in this fragment: how many items at the end of `frag.items` are
    /// its bottom borders, and the borders that replace them when a page or column break
    /// follows the row ([`CellLayout::page_edges`]).
    pub bottom_items: usize,
    pub page_end_bottom: Vec<Item>,
}

/// Render a whole row (unpaginated).
pub(crate) fn render_row_full(tl: &TableLayout, r: usize, story: StoryId) -> RowFrag {
    let mut cursors = vec![CellCursor::default(); tl.rows[r].cells.len()];
    render_row(tl, r, &mut cursors, None, false, story)
}

/// Remaining content height of a row given cursors (margins included).
pub(crate) fn row_remaining(tl: &TableLayout, r: usize, cursors: &[CellCursor]) -> f32 {
    let row = &tl.rows[r];
    if cursors.iter().all(|c| c.next == 0) {
        return row.height;
    }
    row.cells
        .iter()
        .zip(cursors)
        .map(|(c, cur)| {
            let rest = c
                .pieces
                .last()
                .filter(|_| cur.next < c.pieces.len())
                .map_or(0.0, |p| p.bottom() + c.tail - cur.offset);
            c.margins[0] + rest + c.margins[2]
        })
        .fold(0.0f32, f32::max)
}

/// Render row `r` from `cursors`. With `avail = Some(h)`, only pieces that fit in `h`
/// (fragment height including cell margins) are placed and the cursors advance; with
/// `None` everything is placed.
///
/// Horizontal borders follow Word at page breaks inside a table: a fragment that starts a
/// page or column after such a break (`page_top`) gets the cells' page-start edges, and a
/// fragment that stops because the row continues on the next page gets their page-end
/// edges ([`CellLayout::page_edges`]); inside borders are never drawn at a break. A
/// fragment that ends the row draws its normal bottom borders, with the page-end ones
/// ready in [`RowFrag::page_end_bottom`] for when the next row starts a new page.
///
/// A continued cell starts with the space before of its next paragraph ([`Piece::lead`])
/// and, when it ends, keeps the space after of its last paragraph ([`CellLayout::tail`]).
pub(crate) fn render_row(
    tl: &TableLayout,
    r: usize,
    cursors: &mut [CellCursor],
    avail: Option<f32>,
    page_top: bool,
    story: StoryId,
) -> RowFrag {
    let row = &tl.rows[r];
    let fresh = cursors.iter().all(|c| c.next == 0);
    let mut out = RowFrag::default();
    // Which pieces go into this fragment, per cell.
    let mut taken: Vec<(usize, usize, f32)> = Vec::with_capacity(row.cells.len()); // (from, to, offset)
    let mut content_h = 0.0f32;
    let mut done = true;
    for (cell, cur) in row.cells.iter().zip(cursors.iter()) {
        let from = cur.next.min(cell.pieces.len());
        let mut to = cell.pieces.len();
        if let Some(h) = avail {
            let room = h - cell.margins[0] - cell.margins[2];
            to = from;
            while to < cell.pieces.len() {
                let p = &cell.pieces[to];
                let off = if fresh { -cell.v_offset } else { cur.offset };
                if p.bottom() - off > room + EPS {
                    break;
                }
                to += 1;
            }
            to = keep_break(&cell.pieces, from, to);
        }
        if to < cell.pieces.len() {
            done = false;
        }
        let off = if fresh { -cell.v_offset } else { cur.offset };
        if to > from {
            content_h = content_h.max(cell.pieces[to - 1].bottom() - off);
            out.placed_any = true;
        }
        taken.push((from, to, off));
    }
    let height = if done && fresh {
        row.height
    } else {
        row.cells
            .iter()
            .zip(&taken)
            .map(|(c, t)| {
                let h = if t.1 > t.0 {
                    // A cell that ends here keeps its last paragraph's space after.
                    let tail = if t.1 == c.pieces.len() { c.tail } else { 0.0 };
                    c.pieces[t.1 - 1].bottom() + tail - t.2
                } else {
                    0.0
                };
                c.margins[0] + h + c.margins[2]
            })
            .fold(0.0f32, f32::max)
    };
    out.height = height;
    out.done = done;
    let mut bottoms: Vec<Item> = Vec::new();
    for ((cell, cur), &(from, to, off)) in row.cells.iter().zip(cursors.iter_mut()).zip(&taken) {
        let rect = Rect::new(cell.x, 0.0, cell.w, height);
        if let Some(fill) = cell.fill {
            out.frag.items.push(Item::Fill { rect, color: fill });
        }
        let content_x = cell.x + cell.margins[3];
        let content_y = cell.margins[0];
        for p in &cell.pieces[from..to] {
            let dy = content_y + p.top - off;
            let n0 = out.frag.lines.len();
            out.frag.append(&p.frag, content_x, dy);
            // Lines directly in this cell get its rectangle (nested cells keep theirs).
            for l in &mut out.frag.lines[n0..] {
                if l.cell.is_none() {
                    l.cell = Some(rect);
                }
            }
            out.notes.extend(p.notes.iter().copied());
            out.revised |= p.revised;
            if let Some((lvl, text)) = &p.heading
                && let Some(l) = p.frag.lines.first()
            {
                out.headings.push((*lvl, text.clone(), dy, l.path.clone()));
            }
        }
        if to < cell.pieces.len() {
            cur.next = to;
            let p = &cell.pieces[to];
            cur.offset = p.top - p.lead.clamp(0.0, p.top.max(0.0));
        } else {
            cur.next = cell.pieces.len();
        }
        out.frag.cells.push(CellBox {
            story,
            table: tl.path.clone(),
            row: r,
            cell: cell.cell,
            rect,
        });
        // Borders: top (not for covered cells, except at the top of a page), left, right
        // on the last cell, bottom at the end of the row (or of the merge) or at a split.
        let [top, right, bottom, left] = cell.edges;
        let [page_start, page_end] = cell.page_edges;
        let top = if page_top {
            page_start
        } else if cell.merge == Merge::Continue {
            None
        } else {
            top
        };
        if let Some(e) = top {
            push_edge(&mut out.frag.items, &e, cell.x, 0.0, cell.x + cell.w, 0.0);
        }
        if let Some(e) = left {
            push_edge(&mut out.frag.items, &e, cell.x, 0.0, cell.x, height);
        }
        if cell.cell + 1 == row.cells.len()
            && let Some(e) = right
        {
            push_edge(
                &mut out.frag.items,
                &e,
                cell.x + cell.w,
                0.0,
                cell.x + cell.w,
                height,
            );
        }
        let merged_below = matches!(cell.merge, Merge::Start { .. })
            || (cell.merge == Merge::Continue
                && tl.rows.get(r + 1).is_some_and(|nr| {
                    nr.cells
                        .iter()
                        .any(|c| c.grid.0 == cell.grid.0 && c.merge == Merge::Continue)
                }));
        if !done {
            // The row continues on the next page.
            if let Some(e) = page_end {
                push_edge(&mut bottoms, &e, cell.x, height, cell.x + cell.w, height);
            }
            continue;
        }
        if (!merged_below || r + 1 == tl.rows.len())
            && let Some(e) = bottom
        {
            push_edge(&mut bottoms, &e, cell.x, height, cell.x + cell.w, height);
        }
        if let Some(e) = page_end {
            push_edge(
                &mut out.page_end_bottom,
                &e,
                cell.x,
                height,
                cell.x + cell.w,
                height,
            );
        }
    }
    if done {
        out.bottom_items = bottoms.len();
    } else {
        out.page_end_bottom.clear();
    }
    out.frag.items.append(&mut bottoms);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pl(style: &str, before: f32, after: f32, contextual: bool) -> ParaLayout {
        ParaLayout {
            lines: Vec::new(),
            before,
            after,
            contextual,
            style: style.to_owned(),
            keep_next: false,
            keep_lines: false,
            widow_control: true,
            page_break_before: false,
            deco: None,
            has_fields: false,
        }
    }

    #[test]
    fn gap_rule_matches_word_probes() {
        // research/editing-behaviours.md §14.3 / GAPS.md A1, in twips/20.
        let a = PrevSpacing::of(&pl("Normal", 0.0, 20.0, false));
        assert_eq!(
            para_gap(Some(&a), &pl("Normal", 20.0, 0.0, false), false),
            20.0
        );
        let a = PrevSpacing::of(&pl("Normal", 0.0, 10.0, true));
        assert_eq!(
            para_gap(Some(&a), &pl("Normal", 20.0, 0.0, false), false),
            10.0
        );
        let a = PrevSpacing::of(&pl("Normal", 0.0, 20.0, false));
        assert_eq!(
            para_gap(Some(&a), &pl("Normal", 10.0, 0.0, true), false),
            20.0
        );
        let a = PrevSpacing::of(&pl("Normal", 0.0, 20.0, true));
        assert_eq!(
            para_gap(Some(&a), &pl("Normal", 20.0, 0.0, true), false),
            0.0
        );
        let a = PrevSpacing::of(&pl("A", 0.0, 20.0, true));
        assert_eq!(para_gap(Some(&a), &pl("B", 20.0, 0.0, true), false), 20.0);
        // P1d: contextual first paragraph, 400 after, 200 before -> 0.
        let a = PrevSpacing::of(&pl("Normal", 0.0, 20.0, true));
        assert_eq!(
            para_gap(Some(&a), &pl("Normal", 10.0, 0.0, false), false),
            0.0
        );
        // doNotUseHTMLParagraphAutoSpacing adds.
        let a = PrevSpacing::of(&pl("Normal", 0.0, 20.0, false));
        assert_eq!(
            para_gap(Some(&a), &pl("Normal", 10.0, 0.0, false), true),
            30.0
        );
        assert_eq!(para_gap(None, &pl("Normal", 12.0, 0.0, false), false), 12.0);
    }
}
