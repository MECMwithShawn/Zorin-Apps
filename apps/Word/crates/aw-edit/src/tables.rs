//! Tables: insertion, keyboard navigation, structure commands and cell selections
//! (research/editing-behaviours.md §9, GAPS.md A10).

use aw_model::testing::even_grid;
use aw_model::{
    Block, BlockPath, Cell, CellProps, CellRange, DocPos, Paragraph, Row, Selection, StoryId,
    Table, TableProps, TableWidth, Twips, VMerge,
};

use crate::caret::{cell_range_ends, cells_in_range};
use crate::core::RepeatCmd;
use crate::ops;
use crate::tree::{
    blocks_mut, cell_at_grid, cell_first_paragraph, cell_last_paragraph, container_of, grid_cols,
    path_in, row_grid, table_at, table_mut,
};
use crate::{Editor, TableEdit};

/// Word's limits for Insert Table.
const MAX_COLS: usize = 63;
const MAX_ROWS: usize = 32767;
/// Left + right default cell margins (TableNormal: 108 each).
const CELL_MARGINS: Twips = 216;
/// Longest grid the editor pads a malformed table to (the .docx writer's own limit).
const MAX_GRID: usize = 1024;

/// Sum of grid widths without overflow (malformed grids can hold huge values).
fn grid_sum<'a>(widths: impl IntoIterator<Item = &'a Twips>) -> Twips {
    let total: i64 = widths.into_iter().map(|&w| i64::from(w)).sum();
    total.clamp(i64::from(Twips::MIN), i64::from(Twips::MAX)) as Twips
}

/// Cell properties for a new cell made like `like`: content-control wrapper marks
/// (`aw_docx::conv::WRAP_PREFIX` entries) are not copied, or the control would be
/// duplicated.
fn copied_cell_props(like: &CellProps) -> CellProps {
    let mut props = like.clone();
    props.extra.retain(|x| {
        !x.after
            .as_deref()
            .is_some_and(|a| a.starts_with(aw_docx::conv::WRAP_PREFIX))
    });
    props
}

/// A cell with one empty paragraph that copies `like`'s first paragraph properties and
/// mark (new rows/columns copy the reference cell's formatting).
fn blank_cell_like(like: &Cell) -> Cell {
    let mut props = copied_cell_props(&like.props);
    props.v_merge = None;
    props.grid_span = None;
    let mut p = Paragraph::default();
    if let Some(Block::Paragraph(first)) = like.blocks.first() {
        p.props = first.props.clone();
        p.props.section = None;
        p.mark = first.mark.clone();
    }
    Cell {
        props,
        blocks: vec![Block::Paragraph(p)],
    }
}

/// Recompute each cell's `tcW` from the grid.
fn sync_cell_widths(t: &mut Table) {
    for row in &mut t.rows {
        let grid = row_grid(row);
        for (cell, (s, n)) in row.cells.iter_mut().zip(grid) {
            let w = grid_sum(t.grid.iter().skip(s).take(n));
            if w > 0 {
                cell.props.width = Some(TableWidth::Dxa(w));
            }
        }
    }
}

/// Make the grid as long as the rows need (malformed files can have short grids), up
/// to [`MAX_GRID`] columns.
fn pad_grid(t: &mut Table) {
    let cols = grid_cols(t).min(MAX_GRID);
    while t.grid.len() < cols {
        let w = t.grid.last().copied().unwrap_or(1440).max(1);
        t.grid.push(w);
    }
}

/// Clear the content of a cell: one empty paragraph keeping the first paragraph's
/// properties and mark.
fn clear_cell(cell: &mut Cell) {
    let mut p = Paragraph::default();
    if let Some(Block::Paragraph(first)) = cell.blocks.first() {
        p.props = first.props.clone();
        p.props.section = None;
        p.mark = first.mark.clone();
    }
    cell.blocks = vec![Block::Paragraph(p)];
}

impl Editor {
    /// The cell range the table commands act on: the cell selection, or the caret's cell.
    pub(crate) fn current_cells(&self) -> Option<CellRange> {
        if let Some(c) = &self.sel.cells {
            return Some(c.clone());
        }
        let pos = &self.sel.focus;
        let table = pos.path.table_path()?;
        let (r, c) = pos.path.cell()?;
        let t = table_at(self.story_of(pos.story), &table)?;
        let (s, n) = *row_grid(t.rows.get(r)?).get(c)?;
        Some(CellRange {
            story: pos.story,
            table,
            first_row: r,
            last_row: r,
            first_col: s,
            last_col: s + n - 1,
        })
    }

    /// Start of the first cell of a range.
    pub(crate) fn cell_start(&self, c: &CellRange) -> DocPos {
        cell_range_ends(self.story_of(c.story), c)
            .map(|(a, _)| a)
            .unwrap_or_else(|| self.clamp_pos(&DocPos::new(c.story, c.table.clone(), 0)))
    }

    /// Clear the content of every cell in the range (Delete with cells selected).
    pub(crate) fn clear_cells(&mut self, c: &CellRange) {
        let cells = cells_in_range(self.story_of(c.story), c);
        if let Some(st) = self.doc.story_mut(c.story)
            && let Some(t) = table_mut(st, &c.table)
        {
            for (r, ci) in cells {
                if let Some(cell) = t.rows.get_mut(r).and_then(|row| row.cells.get_mut(ci)) {
                    clear_cell(cell);
                }
            }
        }
    }

    /// Delete / Backspace with a cell selection (§9.3).
    pub(crate) fn delete_cells(&mut self, backward: bool) {
        let Some(c) = self.sel.cells.clone() else {
            return;
        };
        let Some(t) = table_at(self.story_of(c.story), &c.table) else {
            return;
        };
        let cols = grid_cols(t);
        let all_rows = c.first_row == 0 && c.last_row + 1 >= t.rows.len();
        let all_cols = c.first_col == 0 && c.last_col + 1 >= cols;
        if backward && all_rows && all_cols {
            self.table_edit_impl(TableEdit::DeleteTable);
        } else if backward && all_cols {
            self.table_edit_impl(TableEdit::DeleteRows);
        } else if backward && all_rows {
            self.table_edit_impl(TableEdit::DeleteColumns);
        } else {
            self.command("Clear", |ed| {
                ed.clear_cells(&c);
                let start = ed.cell_start(&c);
                ed.sel = Selection::caret(start);
            });
        }
    }

    /// Select the content of a cell (Tab navigation); a caret when it is empty.
    fn select_cell_content(&mut self, story: StoryId, table: &BlockPath, r: usize, c: usize) {
        let st = self.story_of(story);
        let (Some(a), Some(b)) = (
            cell_first_paragraph(st, table, r, c),
            cell_last_paragraph(st, table, r, c),
        ) else {
            return;
        };
        let blen = st.paragraph(&b).map_or(0, Paragraph::len);
        self.caret_moved();
        self.sel = Selection {
            anchor: DocPos::new(story, a, 0),
            focus: DocPos::new(story, b, blen),
            affinity: Default::default(),
            cells: None,
        };
    }

    /// Tab / Shift+Tab in a table (§9.2). Returns false when the caret is not in one.
    pub(crate) fn table_tab(&mut self, shift: bool) -> bool {
        let focus = self.sel.focus.clone();
        let (table, r, c) = match &self.sel.cells {
            Some(cr) => {
                let t = table_at(self.story_of(cr.story), &cr.table);
                let ci = t
                    .and_then(|t| t.rows.get(cr.last_row))
                    .map_or(0, |row| cell_at_grid(row, cr.last_col));
                (cr.table.clone(), cr.last_row, ci)
            }
            None => match (focus.path.table_path(), focus.path.cell()) {
                (Some(t), Some((r, c))) => (t, r, c),
                _ => return false,
            },
        };
        let story = focus.story;
        let Some(t) = table_at(self.story_of(story), &table) else {
            return false;
        };
        let rows = t.rows.len();
        let cells_in = |row: usize| t.rows.get(row).map_or(0, |x| x.cells.len());
        if shift {
            let prev = if c > 0 {
                Some((r, c - 1))
            } else {
                (0..r)
                    .rev()
                    .find(|&pr| cells_in(pr) > 0)
                    .map(|pr| (pr, cells_in(pr) - 1))
            };
            if let Some((pr, pc)) = prev {
                self.st.history.close();
                self.select_cell_content(story, &table, pr, pc);
            }
            return true;
        }
        let next = if c + 1 < cells_in(r) {
            Some((r, c + 1))
        } else {
            (r + 1..rows).find(|&nr| cells_in(nr) > 0).map(|nr| (nr, 0))
        };
        match next {
            Some((nr, nc)) => {
                self.st.history.close();
                self.select_cell_content(story, &table, nr, nc);
            }
            None => {
                // Last cell: append a row like the last one.
                self.repeatable(
                    "Insert Rows",
                    RepeatCmd::Table(TableEdit::InsertRowBelow),
                    |ed| {
                        let new_row = ed.append_row_like_last(story, &table);
                        if let Some(nr) = new_row
                            && let Some(p) = cell_first_paragraph(ed.story_of(story), &table, nr, 0)
                        {
                            ed.sel = Selection::caret(DocPos::new(story, p, 0));
                        }
                    },
                );
            }
        }
        true
    }

    fn append_row_like_last(&mut self, story: StoryId, table: &BlockPath) -> Option<usize> {
        let t = table_mut(self.doc.story_mut(story)?, table)?;
        let last = t.rows.last()?.clone();
        let mut row = Row {
            props: last.props.clone(),
            cells: last.cells.iter().map(blank_cell_like).collect(),
            extra: Vec::new(),
            attrs: Vec::new(),
        };
        for (cell, old) in row.cells.iter_mut().zip(&last.cells) {
            cell.props.grid_span = old.props.grid_span;
        }
        t.rows.push(row);
        Some(t.rows.len() - 1)
    }

    pub(crate) fn insert_table_impl(&mut self, rows: usize, cols: usize) {
        let rows = rows.clamp(1, MAX_ROWS);
        let cols = cols.clamp(1, MAX_COLS);
        self.sanitize_selection();
        self.repeatable("Insert Table", RepeatCmd::InsertTable(rows, cols), |ed| {
            if !ed.sel.is_caret() {
                let (start, _) = ed.range();
                ed.sel = Selection::caret(start);
            }
            let pos = ed.sel.focus.clone();
            let story = pos.story;
            let width = ed.available_width(&pos);
            let grid = even_grid(width - 10, cols);
            let style = ed.doc.ensure_builtin_style("Table Grid");
            let look = [
                ("w:val", "04A0"),
                ("w:firstRow", "1"),
                ("w:lastRow", "0"),
                ("w:firstColumn", "1"),
                ("w:lastColumn", "0"),
                ("w:noHBand", "0"),
                ("w:noVBand", "1"),
            ]
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
            let table = Table {
                props: TableProps {
                    style: Some(style),
                    width: Some(TableWidth::Auto),
                    look: Some(look),
                    ..TableProps::default()
                },
                rows: (0..rows)
                    .map(|_| Row {
                        props: Default::default(),
                        cells: grid
                            .iter()
                            .map(|&w| Cell {
                                props: CellProps {
                                    width: Some(TableWidth::Dxa(w)),
                                    ..CellProps::default()
                                },
                                blocks: vec![Block::Paragraph(Paragraph::default())],
                            })
                            .collect(),
                        extra: Vec::new(),
                        attrs: Vec::new(),
                    })
                    .collect(),
                grid,
            };
            let prefix = container_of(&pos.path).to_vec();
            let mut i = pos.path.last();
            let len = ed.para_at(&pos).map_or(0, Paragraph::len);
            if pos.offset > 0 {
                let next_is_para = ed
                    .story_of(story)
                    .paragraph(&path_in(&prefix, i + 1))
                    .is_some();
                if (pos.offset < len || !next_is_para)
                    && let Some(st) = ed.doc.story_mut(story)
                {
                    ops::split_paragraph(st, &pos.path, pos.offset);
                }
                i += 1;
            }
            if let Some(mut blocks) = ed
                .doc
                .story_mut(story)
                .and_then(|st| blocks_mut(st, &prefix))
            {
                blocks.insert(i, Block::Table(table));
            }
            let tp = path_in(&prefix, i);
            if let Some(p) = cell_first_paragraph(ed.story_of(story), &tp, 0, 0) {
                ed.sel = Selection::caret(DocPos::new(story, p, 0));
            }
        });
    }

    /// Width available for a new table at `pos`: the section's text width, or the
    /// enclosing cell's width less its margins.
    fn available_width(&self, pos: &DocPos) -> Twips {
        if let (Some(tp), Some((r, c))) = (pos.path.table_path(), pos.path.cell())
            && let Some(t) = table_at(self.story_of(pos.story), &tp)
            && let Some(&(s, n)) = t
                .rows
                .get(r)
                .and_then(|row| row_grid(row).get(c).copied())
                .as_ref()
        {
            let w = grid_sum(t.grid.iter().skip(s).take(n));
            return w.saturating_sub(CELL_MARGINS).max(720);
        }
        let w = self.section_props_at(pos).text_width();
        if w > 0 { w } else { 9360 }
    }

    /// Ctrl+Shift+Enter in a table: split it above the current row (at row 0 insert a
    /// paragraph above the table).
    pub(crate) fn split_table_here(&mut self) {
        let pos = self.sel.focus.clone();
        let story = pos.story;
        let (Some(table), Some((r, _))) = (pos.path.table_path(), pos.path.cell()) else {
            return;
        };
        let prefix = container_of(&table).to_vec();
        let ti = table.last();
        let Some(st) = self.doc.story_mut(story) else {
            return;
        };
        let Some(mut blocks) = blocks_mut(st, &prefix) else {
            return;
        };
        if r == 0 {
            blocks.insert(ti, Block::Paragraph(Paragraph::default()));
            self.sel = Selection::caret(DocPos::new(story, path_in(&prefix, ti), 0));
            return;
        }
        let Some(Block::Table(t)) = blocks.get_mut(ti) else {
            return;
        };
        let tail_rows = t.rows.split_off(r);
        ops::fix_vmerge(t);
        // A block content control around the table: its start stays on the first
        // table, its end moves to the second (`aw_docx::conv` wrapper marks).
        let mut tail_props = t.props.clone();
        let is_mark = |x: &aw_model::OpaqueXml, mark: &str| x.after.as_deref() == Some(mark);
        t.props
            .extra
            .retain(|x| !is_mark(x, aw_docx::conv::WRAP_BLOCK_END));
        tail_props
            .extra
            .retain(|x| !is_mark(x, aw_docx::conv::WRAP_BLOCK));
        let mut tail = Table {
            props: tail_props,
            grid: t.grid.clone(),
            rows: tail_rows,
        };
        ops::fix_vmerge(&mut tail);
        blocks.insert(ti + 1, Block::Paragraph(Paragraph::default()));
        blocks.insert(ti + 2, Block::Table(tail));
        self.sel = Selection::caret(DocPos::new(story, path_in(&prefix, ti + 1), 0));
    }

    pub(crate) fn table_edit_impl(&mut self, op: TableEdit) {
        self.sanitize_selection();
        let Some(c) = self.current_cells() else {
            return;
        };
        let story = c.story;
        match op {
            TableEdit::SelectCell
            | TableEdit::SelectRow
            | TableEdit::SelectColumn
            | TableEdit::SelectTable => {
                let Some(t) = table_at(self.story_of(story), &c.table) else {
                    return;
                };
                let cols = grid_cols(t);
                let rows = t.rows.len();
                if rows == 0 {
                    return;
                }
                let range = match op {
                    TableEdit::SelectCell => c.clone(),
                    TableEdit::SelectRow => CellRange {
                        first_col: 0,
                        last_col: cols - 1,
                        ..c.clone()
                    },
                    TableEdit::SelectColumn => CellRange {
                        first_row: 0,
                        last_row: rows - 1,
                        ..c.clone()
                    },
                    _ => CellRange {
                        first_row: 0,
                        last_row: rows - 1,
                        first_col: 0,
                        last_col: cols - 1,
                        ..c.clone()
                    },
                };
                if let Some((a, b)) = cell_range_ends(self.story_of(story), &range) {
                    self.caret_moved();
                    self.sel = Selection {
                        anchor: a,
                        focus: b,
                        affinity: Default::default(),
                        cells: Some(range),
                    };
                }
            }
            TableEdit::InsertRowAbove | TableEdit::InsertRowBelow => {
                let below = op == TableEdit::InsertRowBelow;
                self.repeatable("Insert Rows", RepeatCmd::Table(op), |ed| {
                    ed.insert_rows(&c, below)
                });
            }
            TableEdit::InsertColumnLeft | TableEdit::InsertColumnRight => {
                let right = op == TableEdit::InsertColumnRight;
                self.repeatable("Insert Columns", RepeatCmd::Table(op), |ed| {
                    ed.insert_columns(&c, right)
                });
            }
            TableEdit::DeleteRows => {
                self.repeatable("Delete Rows", RepeatCmd::Table(op), |ed| {
                    let after =
                        ed.mutate_table(&c, |t| ops::delete_rows(t, c.first_row, c.last_row + 1));
                    ed.after_table_change(&c, after, c.first_row, c.first_col);
                });
            }
            TableEdit::DeleteColumns => {
                self.repeatable("Delete Columns", RepeatCmd::Table(op), |ed| {
                    let after = ed.mutate_table(&c, |t| delete_columns(t, c.first_col, c.last_col));
                    ed.after_table_change(&c, after, c.first_row, c.first_col);
                });
            }
            TableEdit::DeleteTable => {
                self.repeatable("Delete Table", RepeatCmd::Table(op), |ed| {
                    ed.mutate_table(&c, |t| t.rows.clear());
                    ed.after_table_change(&c, false, 0, 0);
                });
            }
            TableEdit::MergeCells => {
                self.command("Merge Cells", |ed| ed.merge_cells(&c));
            }
            TableEdit::ToggleHeaderRow => {
                self.repeatable("Repeat Header Rows", RepeatCmd::Table(op), |ed| {
                    ed.mutate_table(&c, |t| {
                        let rows = c.first_row..=c.last_row.min(t.rows.len().saturating_sub(1));
                        let all = t.rows[rows.clone()]
                            .iter()
                            .all(|r| r.props.header == Some(true));
                        for r in &mut t.rows[rows] {
                            r.props.header = (!all).then_some(true);
                        }
                    });
                });
            }
            TableEdit::DistributeColumns => {
                self.repeatable("Distribute Columns", RepeatCmd::Table(op), |ed| {
                    let whole = c.first_col == c.last_col;
                    ed.mutate_table(&c, |t| {
                        pad_grid(t);
                        let last = t.grid.len().saturating_sub(1);
                        let (s, e) = if whole {
                            (0, last)
                        } else {
                            (c.first_col.min(last), c.last_col.min(last))
                        };
                        if t.grid.is_empty() || s > e {
                            return;
                        }
                        let total = grid_sum(&t.grid[s..=e]);
                        let even = even_grid(total, e - s + 1);
                        t.grid.splice(s..=e, even);
                        sync_cell_widths(t);
                    });
                });
            }
        }
    }

    /// Run `f` on the table of `c`; returns whether the table still has rows (an empty
    /// table is removed).
    fn mutate_table(&mut self, c: &CellRange, f: impl FnOnce(&mut Table)) -> bool {
        let prefix = container_of(&c.table).to_vec();
        let ti = c.table.last();
        let Some(st) = self.doc.story_mut(c.story) else {
            return false;
        };
        let Some(mut blocks) = blocks_mut(st, &prefix) else {
            return false;
        };
        let Some(Block::Table(t)) = blocks.get_mut(ti) else {
            return false;
        };
        f(t);
        if t.rows.is_empty() || t.rows.iter().all(|r| r.cells.is_empty()) {
            blocks.remove(ti);
            blocks.ensure_ends_with_paragraph();
            return false;
        }
        t.rows.retain(|r| !r.cells.is_empty());
        true
    }

    /// Put the caret back after a structural change: in the table near `(row, col)`, or
    /// after the removed table.
    fn after_table_change(&mut self, c: &CellRange, table_kept: bool, row: usize, col: usize) {
        let story = c.story;
        self.sel.cells = None;
        if table_kept && let Some(t) = table_at(self.story_of(story), &c.table) {
            let r = row.min(t.rows.len().saturating_sub(1));
            let ci = t.rows.get(r).map_or(0, |x| cell_at_grid(x, col));
            if let Some(p) = cell_first_paragraph(self.story_of(story), &c.table, r, ci) {
                self.sel = Selection::caret(DocPos::new(story, p, 0));
                return;
            }
        }
        let prefix = container_of(&c.table).to_vec();
        let target = ops::paragraph_from(self.story_of(story), &prefix, c.table.last());
        if let Some(p) = target {
            self.sel = Selection::caret(DocPos::new(story, p, 0));
        }
    }

    fn insert_rows(&mut self, c: &CellRange, below: bool) {
        let count = c.last_row - c.first_row + 1;
        let reference = if below { c.last_row } else { c.first_row };
        let at = if below { c.last_row + 1 } else { c.first_row };
        let kept = self.mutate_table(c, |t| {
            let Some(r) = t.rows.get(reference).cloned() else {
                return;
            };
            let new_row = Row {
                props: copied_row_props(&r),
                cells: r
                    .cells
                    .iter()
                    .map(|cell| {
                        let mut n = blank_cell_like(cell);
                        n.props.grid_span = cell.props.grid_span;
                        // Inserting inside a vertical merge extends it.
                        n.props.v_merge = match cell.props.v_merge {
                            Some(VMerge::Restart) if below => Some(VMerge::Continue),
                            Some(VMerge::Continue) => Some(VMerge::Continue),
                            _ => None,
                        };
                        n
                    })
                    .collect(),
                extra: Vec::new(),
                attrs: Vec::new(),
            };
            let at = at.min(t.rows.len());
            for _ in 0..count {
                t.rows.insert(at, new_row.clone());
            }
            ops::fix_vmerge(t);
        });
        self.after_table_change(c, kept, at, c.first_col);
    }

    fn insert_columns(&mut self, c: &CellRange, right: bool) {
        let count = c.last_col - c.first_col + 1;
        let text_width = self.available_table_width(c);
        let kept = self.mutate_table(c, |t| {
            pad_grid(t);
            let at = if right { c.last_col + 1 } else { c.first_col };
            let at = at.min(t.grid.len());
            let reference = if right { c.last_col } else { c.first_col }.min(t.grid.len() - 1);
            let w = t.grid[reference].max(1);
            for _ in 0..count {
                t.grid.insert(at, w);
            }
            for row in t.rows.iter_mut().filter(|r| !r.cells.is_empty()) {
                let grid = row_grid(row);
                // The new cells go before the first cell starting at or after `at`.
                let idx = grid
                    .iter()
                    .position(|&(s, _)| s >= at)
                    .unwrap_or(row.cells.len());
                let like_idx = if idx > 0 && right {
                    idx - 1
                } else {
                    idx.min(row.cells.len() - 1)
                };
                let like = row.cells[like_idx.min(row.cells.len() - 1)].clone();
                let straddles = grid.iter().any(|&(s, n)| s < at && s + n > at);
                if straddles {
                    // A merged cell spanning the insertion point grows instead.
                    if let Some(ci) = grid.iter().position(|&(s, n)| s < at && s + n > at) {
                        let span = row.cells[ci].props.grid_span.unwrap_or(1) as usize + count;
                        row.cells[ci].props.grid_span = Some(span.min(u16::MAX as usize) as u16);
                    }
                    continue;
                }
                for _ in 0..count {
                    row.cells.insert(idx, blank_cell_like(&like));
                }
            }
            // Keep a text-width table text-width: shrink every column proportionally.
            let total = grid_sum(&t.grid);
            if text_width > 0 && total > text_width {
                let scale = text_width as f64 / total as f64;
                for g in &mut t.grid {
                    *g = ((*g as f64 * scale).round() as Twips).max(1);
                }
            }
            sync_cell_widths(t);
        });
        let col = if right { c.last_col + 1 } else { c.first_col };
        self.after_table_change(c, kept, c.first_row, col);
    }

    /// Maximum table width at a table's position (text width or cell width).
    fn available_table_width(&self, c: &CellRange) -> Twips {
        let pos = DocPos::new(c.story, c.table.clone(), 0);
        if c.table.table_path().is_some() {
            let inner = self.clamp_pos(&pos);
            return self.available_width(&inner);
        }
        let s = self.section_props_at(&pos).text_width();
        if s > 0 { s } else { 9360 }
    }

    /// Merge the cells of a rectangular range (§9.4): `gridSpan` across, `vMerge` down,
    /// contents concatenated in reading order.
    fn merge_cells(&mut self, c: &CellRange) {
        let Some(t) = table_at(self.story_of(c.story), &c.table) else {
            return;
        };
        // Grow the range until no cell straddles its edges.
        let (mut c0, mut c1) = (c.first_col, c.last_col);
        loop {
            let mut changed = false;
            for row in t.rows.iter().take(c.last_row + 1).skip(c.first_row) {
                for &(s, n) in &row_grid(row) {
                    let e = s + n - 1;
                    if s <= c1 && e >= c0 && (s < c0 || e > c1) {
                        c0 = c0.min(s);
                        c1 = c1.max(e);
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        let range = CellRange {
            first_col: c0,
            last_col: c1,
            ..c.clone()
        };
        let cells = cells_in_range(self.story_of(c.story), &range);
        if cells.len() < 2 {
            return;
        }
        let multi_row = c.first_row != c.last_row;
        self.mutate_table(&range, |t| {
            let mut content: Vec<Block> = Vec::new();
            if t.rows.is_empty() {
                return;
            }
            for r in range.first_row..=range.last_row.min(t.rows.len() - 1) {
                let grid = row_grid(&t.rows[r]);
                let idxs: Vec<usize> = grid
                    .iter()
                    .enumerate()
                    .filter(|(_, (s, n))| *s <= c1 && s + n > c0)
                    .map(|(i, _)| i)
                    .collect();
                let Some(&first) = idxs.first() else { continue };
                for &i in &idxs {
                    let cell = &t.rows[r].cells[i];
                    let empty = cell
                        .blocks
                        .iter()
                        .all(|b| matches!(b, Block::Paragraph(p) if p.is_empty()));
                    if !empty {
                        content.extend(cell.blocks.iter().cloned());
                    }
                }
                // Collapse the row's cells into the first one.
                let span: usize = idxs.iter().map(|&i| grid[i].1).sum();
                for &i in idxs.iter().skip(1).rev() {
                    t.rows[r].cells.remove(i);
                }
                let cell = &mut t.rows[r].cells[first];
                cell.props.grid_span = (span > 1).then_some(span.min(u16::MAX as usize) as u16);
                clear_cell(cell);
                cell.props.v_merge = if !multi_row {
                    None
                } else if r == range.first_row {
                    Some(VMerge::Restart)
                } else {
                    Some(VMerge::Continue)
                };
            }
            // The top cell gets everything.
            if !content.is_empty() {
                let r = range.first_row;
                let first = cell_at_grid(&t.rows[r], c0);
                let cell = &mut t.rows[r].cells[first];
                if !matches!(content.last(), Some(Block::Paragraph(_))) {
                    content.push(Block::Paragraph(Paragraph::default()));
                }
                cell.blocks = content;
            }
            pad_grid(t);
            sync_cell_widths(t);
        });
        let story = c.story;
        if let Some(t) = table_at(self.story_of(story), &range.table) {
            let ci = t
                .rows
                .get(range.first_row)
                .map_or(0, |row| cell_at_grid(row, c0));
            if let Some(p) =
                cell_first_paragraph(self.story_of(story), &range.table, range.first_row, ci)
            {
                self.sel = Selection::caret(DocPos::new(story, p, 0));
            }
        }
    }
}

/// Row properties for a copied row (header flag not copied, like Word).
fn copied_row_props(r: &Row) -> aw_model::RowProps {
    let mut p = r.props.clone();
    p.header = None;
    p
}

/// Delete grid columns `c0..=c1`: cells inside are removed, spanning cells shrink.
fn delete_columns(t: &mut Table, c0: usize, c1: usize) {
    pad_grid(t);
    let n = c1.saturating_sub(c0) + 1;
    for row in &mut t.rows {
        let grid = row_grid(row);
        let mut keep = Vec::new();
        for (cell, (s, span)) in row.cells.drain(..).zip(grid) {
            let e = s + span - 1;
            if s >= c0 && e <= c1 {
                continue;
            }
            let overlap = (e.min(c1) + 1).saturating_sub(s.max(c0));
            let mut cell = cell;
            if overlap > 0 {
                let new_span = span - overlap;
                cell.props.grid_span = (new_span > 1).then_some(new_span as u16);
            }
            keep.push(cell);
        }
        row.cells = keep;
    }
    let end = (c0 + n).min(t.grid.len());
    if c0 < end {
        t.grid.drain(c0..end);
    }
    t.rows.retain(|r| !r.cells.is_empty());
    if !t.rows.is_empty() {
        ops::fix_vmerge(t);
        sync_cell_widths(t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aw_model::testing::*;

    fn table_of(b: Block) -> Table {
        match b {
            Block::Table(t) => t,
            _ => unreachable!(),
        }
    }

    #[test]
    fn delete_columns_shrinks_spans() {
        let mut t = table_of(text_table(&[&["a", "b", "c"], &["d", "e", "f"]]));
        t.rows[0].cells.remove(1);
        t.rows[0].cells[0].props.grid_span = Some(2);
        delete_columns(&mut t, 1, 1);
        assert_eq!(t.grid.len(), 2);
        assert_eq!(t.rows[0].cells.len(), 2);
        assert_eq!(t.rows[0].cells[0].props.grid_span, None);
        assert_eq!(t.rows[1].cells.len(), 2);
        delete_columns(&mut t, 0, 1);
        assert!(t.rows.is_empty());
    }

    #[test]
    fn blank_cells_copy_formatting() {
        let mut cell = cell(vec![Block::Paragraph(para("x"))]);
        cell.props.v_merge = Some(VMerge::Restart);
        if let Block::Paragraph(p) = &mut cell.blocks[0] {
            p.props.jc = Some(aw_model::Justify::Center);
        }
        let b = blank_cell_like(&cell);
        assert_eq!(b.props.v_merge, None);
        match &b.blocks[0] {
            Block::Paragraph(p) => {
                assert!(p.is_empty());
                assert_eq!(p.props.jc, Some(aw_model::Justify::Center));
            }
            _ => unreachable!(),
        }
    }
}
