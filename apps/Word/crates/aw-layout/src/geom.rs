//! Hit-testing, carets, Up/Down navigation and selection geometry over a [`LayoutDoc`].
//!
//! Conventions (see `LineBox`): a soft-wrapped line's `end` equals the next line's `start`
//! (affinity decides which line owns the caret there); a line ending in a manual break
//! ends *before* the break character and the next line starts after it, so those
//! positions are never ambiguous.

use aw_model::{Affinity, Block, BlockPath, DocPos, Document, Selection, StoryId};

use crate::util::EPS;
use crate::{CaretGeom, Hit, HitScope, LayoutDoc, LineBox, LineIdx, Rect};

/// Width shown for a selected manual line/page break character.
const BREAK_SELECT_W: f32 = 4.0;
/// Width of the cell selection zone inside a cell's left edge.
const CELL_ZONE: f32 = 3.0;

fn idx(page: usize, line: usize) -> LineIdx {
    LineIdx {
        page: page as u32,
        line: line as u32,
    }
}

/// Distance from `v` to the interval `[a, b]`.
fn dist(v: f32, a: f32, b: f32) -> f32 {
    if v < a {
        a - v
    } else if v > b {
        v - b
    } else {
        0.0
    }
}

/// x of the caret stop for `off` on a line (the last stop at or before it).
fn x_at(l: &LineBox, off: u32) -> f32 {
    let mut x = l.carets.first().map_or(l.rect.x, |c| c.1);
    for &(o, cx) in &l.carets {
        if o <= off {
            x = cx;
        } else {
            break;
        }
    }
    x
}

fn is_hf(story: StoryId) -> bool {
    matches!(story, StoryId::HeaderFooter(_))
}

/// Path of the innermost cell containing a paragraph (`[.., row, cell]`).
fn cell_key(path: &BlockPath) -> Option<&[u32]> {
    let n = path.0.len();
    (n >= 4).then(|| &path.0[..n - 1])
}

impl LayoutDoc {
    fn line_opt(&self, i: LineIdx) -> Option<&LineBox> {
        self.pages.get(i.page as usize)?.lines.get(i.line as usize)
    }

    /// Lines of `story` in reading order. Header/footer stories repeat on every page, so
    /// only `page`'s instance is listed for them.
    fn story_order(&self, story: StoryId, page: usize) -> Vec<LineIdx> {
        let mut out = Vec::new();
        for (pi, p) in self.pages.iter().enumerate() {
            if is_hf(story) && pi != page {
                continue;
            }
            for (li, l) in p.lines.iter().enumerate() {
                if l.story == story {
                    out.push(idx(pi, li));
                }
            }
        }
        out
    }

    /// The next line of the same paragraph after `i`, if any.
    fn next_in_paragraph(&self, i: LineIdx) -> Option<&LineBox> {
        let cur = self.line_opt(i)?;
        for (pi, p) in self.pages.iter().enumerate().skip(i.page as usize) {
            let from = if pi == i.page as usize {
                i.line as usize + 1
            } else {
                0
            };
            for l in p.lines.iter().skip(from) {
                if l.story == cur.story && l.path == cur.path {
                    return Some(l);
                }
            }
        }
        None
    }

    /// The line ends at a soft wrap (its end offset is shared with the next line).
    fn soft_end(&self, i: LineIdx) -> bool {
        let Some(l) = self.line_opt(i) else {
            return false;
        };
        !l.ends_paragraph
            && l.start < l.end
            && self.next_in_paragraph(i).is_some_and(|n| n.start == l.end)
    }

    pub(crate) fn pos_at_x_impl(&self, line: LineIdx, x: f32) -> (DocPos, Affinity) {
        let Some(l) = self.line_opt(line) else {
            return (DocPos::body(0, 0), Affinity::Downstream);
        };
        let c = &l.carets;
        let mut i = 0;
        while i + 1 < c.len() && x >= (c[i].1 + c[i + 1].1) / 2.0 {
            i += 1;
        }
        let off = c.get(i).map_or(l.start, |c| c.0);
        let aff = if off == l.end && self.soft_end(line) {
            Affinity::Upstream
        } else {
            Affinity::Downstream
        };
        (DocPos::new(l.story, l.path.clone(), off), aff)
    }

    pub(crate) fn hit_test_impl(
        &self,
        page: usize,
        x: f32,
        y: f32,
        scope: HitScope,
    ) -> Option<Hit> {
        let p = self.pages.get(page)?;
        let in_scope = |l: &LineBox| match scope {
            HitScope::Body => l.story == StoryId::Body,
            HitScope::Story(s) => l.story == s,
            HitScope::Any => true,
        };
        let mut cands: Vec<usize> = (0..p.lines.len())
            .filter(|&i| in_scope(&p.lines[i]))
            .collect();
        if scope == HitScope::Any {
            // Prefer the region under the point: header area, footer area or body.
            let region: Vec<usize> = if y < p.body.y {
                cands
                    .iter()
                    .copied()
                    .filter(|&i| is_hf(p.lines[i].story) && p.lines[i].rect.y < p.body.y)
                    .collect()
            } else if y >= p.body.bottom() {
                cands
                    .iter()
                    .copied()
                    .filter(|&i| is_hf(p.lines[i].story) && p.lines[i].rect.y >= p.body.y)
                    .collect()
            } else {
                cands
                    .iter()
                    .copied()
                    .filter(|&i| !is_hf(p.lines[i].story))
                    .collect()
            };
            if !region.is_empty() {
                cands = region;
            }
        }
        if cands.is_empty() {
            return None;
        }
        // Inside a table cell: only that cell's lines (the innermost cell wins).
        let cell = p
            .cells
            .iter()
            .filter(|c| c.rect.contains(x, y) && cands.iter().any(|&i| p.lines[i].story == c.story))
            .min_by(|a, b| (a.rect.w * a.rect.h).total_cmp(&(b.rect.w * b.rect.h)));
        if let Some(cb) = cell {
            let inside: Vec<usize> = cands
                .iter()
                .copied()
                .filter(|&i| p.lines[i].cell == Some(cb.rect))
                .collect();
            if !inside.is_empty() {
                cands = inside;
            }
        }
        let best = cands.iter().copied().min_by(|&a, &b| {
            let la = &p.lines[a];
            let lb = &p.lines[b];
            let dya = dist(y, la.rect.y, la.rect.bottom());
            let dyb = dist(y, lb.rect.y, lb.rect.bottom());
            if (dya - dyb).abs() > EPS {
                return dya.total_cmp(&dyb);
            }
            let dxa = dist(x, la.rect.x, la.rect.right());
            let dxb = dist(x, lb.rect.x, lb.rect.right());
            dxa.total_cmp(&dxb)
        })?;
        let li = idx(page, best);
        let l = &p.lines[best];
        let (pos, affinity) = self.pos_at_x_impl(li, x);
        let in_selection_bar =
            x < p.body.x || l.cell.is_some_and(|c| x >= c.x && x < c.x + CELL_ZONE);
        let object = p
            .objects
            .iter()
            .find(|o| o.story == l.story && o.path == l.path && o.rect.contains(x, y))
            .map(|o| o.offset);
        Some(Hit {
            pos,
            affinity,
            line: li,
            in_selection_bar,
            object,
        })
    }

    pub(crate) fn line_of_impl(&self, pos: &DocPos, affinity: Affinity) -> Option<LineIdx> {
        // Lines of the paragraph in order (a header/footer only on the first page it is on).
        let mut lines: Vec<LineIdx> = Vec::new();
        for (pi, p) in self.pages.iter().enumerate() {
            if is_hf(pos.story) && !lines.is_empty() {
                break;
            }
            for (li, l) in p.lines.iter().enumerate() {
                if l.story == pos.story && l.path == pos.path {
                    lines.push(idx(pi, li));
                }
            }
        }
        let first = *lines.first()?;
        let off = pos.offset;
        for (k, &i) in lines.iter().enumerate() {
            let l = self.line_opt(i)?;
            if off < l.start || off > l.end {
                continue;
            }
            if off == l.end
                && affinity == Affinity::Downstream
                && self.soft_end(i)
                && let Some(&next) = lines.get(k + 1)
            {
                return Some(next);
            }
            return Some(i);
        }
        // Outside every line (stale offsets): clamp to the first or last line.
        let first_line = self.line_opt(first)?;
        if off < first_line.start {
            Some(first)
        } else {
            lines.last().copied()
        }
    }

    pub(crate) fn caret_impl(&self, pos: &DocPos, affinity: Affinity) -> Option<CaretGeom> {
        let li = self.line_of_impl(pos, affinity)?;
        let l = self.line_opt(li)?;
        let off = pos.offset.clamp(l.start, l.end);
        Some(CaretGeom {
            page: li.page as usize,
            x: x_at(l, off),
            top: l.text_top,
            height: l.text_height,
            line: li,
        })
    }

    /// Lines in `order` belonging to table `tp` (path prefix), with their row/cell.
    fn table_lines(&self, order: &[LineIdx], tp: &[u32]) -> Vec<(usize, u32, u32)> {
        order
            .iter()
            .enumerate()
            .filter_map(|(k, &i)| {
                let p = &self.line_opt(i)?.path.0;
                (p.len() >= tp.len() + 3 && p[..tp.len()] == *tp)
                    .then(|| (k, p[tp.len()], p[tp.len() + 1]))
            })
            .collect()
    }

    /// In row `row` of table `tp`, the cell under `goal_x`: its first (or last) line.
    fn cell_line_in_row(
        &self,
        order: &[LineIdx],
        tp: &[u32],
        row: u32,
        goal_x: f32,
        want_last: bool,
    ) -> Option<LineIdx> {
        let lines: Vec<(usize, u32, u32)> = self
            .table_lines(order, tp)
            .into_iter()
            .filter(|t| t.1 == row)
            .collect();
        let first = lines.first()?;
        let story = self.line_opt(order[first.0])?.story;
        let table = BlockPath(tp.to_vec());
        let mut cells: Vec<u32> = lines.iter().map(|t| t.2).collect();
        cells.dedup();
        let rect_of = |c: u32| -> Option<Rect> {
            self.pages.iter().find_map(|p| {
                p.cells
                    .iter()
                    .find(|cb| {
                        cb.story == story
                            && cb.table == table
                            && cb.row == row as usize
                            && cb.cell == c as usize
                    })
                    .map(|cb| cb.rect)
            })
        };
        let pick = cells.iter().copied().min_by(|&a, &b| {
            let da = rect_of(a).map_or(f32::MAX, |r| dist(goal_x, r.x, r.right()));
            let db = rect_of(b).map_or(f32::MAX, |r| dist(goal_x, r.x, r.right()));
            da.total_cmp(&db)
        })?;
        let mut sel = lines.iter().filter(|t| t.2 == pick).map(|t| order[t.0]);
        if want_last {
            sel.next_back()
        } else {
            sel.next()
        }
    }

    /// Adjust a line reached by moving out of `from_len`-deep container into deeper content
    /// (entering a table): pick the cell under `goal_x`.
    fn enter(
        &self,
        order: &[LineIdx],
        target: LineIdx,
        from_len: usize,
        goal_x: f32,
        up: bool,
    ) -> LineIdx {
        let Some(t) = self.line_opt(target) else {
            return target;
        };
        if t.path.0.len() <= from_len || from_len == 0 {
            return target;
        }
        let tp = &t.path.0[..from_len];
        let row = t.path.0[from_len];
        self.cell_line_in_row(order, tp, row, goal_x, up)
            .unwrap_or(target)
    }

    pub(crate) fn line_step(&self, line: LineIdx, goal_x: f32, down: bool) -> Option<LineIdx> {
        let cur = self.line_opt(line)?;
        let order = self.story_order(cur.story, line.page as usize);
        let pos = order.iter().position(|&i| i == line)?;
        // 1. The next/previous line in the same innermost cell.
        if let Some(key) = cell_key(&cur.path) {
            let same_cell =
                |i: &LineIdx| self.line_opt(*i).is_some_and(|l| l.path.0.starts_with(key));
            let found = if down {
                order[pos + 1..].iter().find(|i| same_cell(i)).copied()
            } else {
                order[..pos].iter().rev().find(|i| same_cell(i)).copied()
            };
            if let Some(f) = found {
                return Some(f);
            }
            // 2. The cell below/above under goal_x.
            let n = cur.path.0.len();
            let tp = &cur.path.0[..n - 3];
            let row = cur.path.0[n - 3];
            let rows: Vec<u32> = self.table_lines(&order, tp).iter().map(|t| t.1).collect();
            let target_row = if down {
                rows.iter().copied().filter(|&r| r > row).min()
            } else {
                rows.iter().copied().filter(|&r| r < row).max()
            };
            if let Some(r) = target_row {
                return self.cell_line_in_row(&order, tp, r, goal_x, !down);
            }
            // 3. Leave the table.
            let in_table: Vec<usize> = self.table_lines(&order, tp).iter().map(|t| t.0).collect();
            let next = if down {
                let last = *in_table.iter().max()?;
                order.get(last + 1).copied()
            } else {
                let first = *in_table.iter().min()?;
                first.checked_sub(1).and_then(|k| order.get(k)).copied()
            };
            return next.map(|t| self.enter(&order, t, tp.len(), goal_x, !down));
        }
        let next = if down {
            order.get(pos + 1).copied()
        } else {
            pos.checked_sub(1).and_then(|k| order.get(k)).copied()
        }?;
        Some(self.enter(&order, next, cur.path.0.len(), goal_x, !down))
    }

    pub(crate) fn selection_rects_impl(
        &self,
        doc: &Document,
        sel: &Selection,
    ) -> Vec<(usize, Rect)> {
        let mut out = Vec::new();
        if let Some(cr) = &sel.cells {
            let (r0, r1) = (cr.first_row.min(cr.last_row), cr.first_row.max(cr.last_row));
            let (c0, c1) = (cr.first_col.min(cr.last_col), cr.first_col.max(cr.last_col));
            // `first_col..=last_col` are grid columns (gridBefore and gridSpan count), as
            // the editor's cell selection uses them; a cell is selected when its grid span
            // meets that range.
            let table = doc
                .story(cr.story)
                .and_then(|s| s.block(&cr.table))
                .and_then(|b| match b {
                    Block::Table(t) => Some(t),
                    _ => None,
                });
            let span = |c: &aw_model::Cell| usize::from(c.props.grid_span.unwrap_or(1).max(1));
            let grid_of = |row: usize, cell: usize| -> (usize, usize) {
                match table.and_then(|t| t.rows.get(row)) {
                    Some(r) if cell < r.cells.len() => {
                        let before = usize::from(r.props.grid_before.unwrap_or(0));
                        let first = r.cells[..cell]
                            .iter()
                            .fold(before, |g, c| g.saturating_add(span(c)));
                        (first, span(&r.cells[cell]))
                    }
                    // Unknown to the model (stale layout): the cell index.
                    _ => (cell, 1),
                }
            };
            for (pi, p) in self.pages.iter().enumerate() {
                for cb in &p.cells {
                    if cb.story != cr.story || cb.table != cr.table || !(r0..=r1).contains(&cb.row)
                    {
                        continue;
                    }
                    let (g, n) = grid_of(cb.row, cb.cell);
                    if g <= c1 && g.saturating_add(n) > c0 {
                        out.push((pi, cb.rect));
                    }
                }
            }
            return out;
        }
        let (start, end) = doc.ordered(sel);
        if start == end {
            return out;
        }
        for (pi, p) in self.pages.iter().enumerate() {
            for (li, l) in p.lines.iter().enumerate() {
                if l.story != start.story || l.path < start.path || l.path > end.path {
                    continue;
                }
                let s_off = if l.path == start.path {
                    start.offset
                } else {
                    0
                };
                let e_off = if l.path == end.path {
                    end.offset
                } else {
                    u32::MAX
                };
                let a = s_off.max(l.start);
                let b = e_off.min(l.end);
                let mark = l.ends_paragraph && e_off > l.end && s_off <= l.end;
                let hard = !l.ends_paragraph
                    && e_off > l.end
                    && s_off <= l.end
                    && !self.soft_end(idx(pi, li));
                if a > b || (a == b && !mark && !hard) {
                    continue;
                }
                let x0 = x_at(l, a);
                let mut x1 = x_at(l, b);
                if mark {
                    x1 = x1.max(l.rect.right()).max(x0 + BREAK_SELECT_W);
                } else if hard {
                    x1 += BREAK_SELECT_W;
                }
                if x1 > x0 + EPS {
                    out.push((pi, Rect::new(x0, l.rect.y, x1 - x0, l.rect.h)));
                }
            }
        }
        out
    }

    pub(crate) fn range_geometry_impl(
        &self,
        story: StoryId,
        path: &BlockPath,
        start: u32,
        end: u32,
    ) -> Vec<(usize, f32, f32, f32)> {
        let mut out = Vec::new();
        for (pi, p) in self.pages.iter().enumerate() {
            for l in &p.lines {
                if l.story != story || l.path != *path {
                    continue;
                }
                let a = start.max(l.start);
                let b = end.min(l.end);
                if b > a {
                    let (x0, x1) = (x_at(l, a), x_at(l, b));
                    if x1 > x0 {
                        out.push((pi, x0, x1, l.baseline));
                    }
                }
            }
        }
        out
    }
}
