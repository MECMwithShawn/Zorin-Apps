//! Navigating and mutating block containers: a story's top-level block list or a table
//! cell's block list, addressed by the container prefix of a [`BlockPath`]
//! (`[]` for the top level, `[b, r, c]` for a cell, and so on).

use std::sync::Arc;

use aw_model::{Block, BlockPath, Cell, Paragraph, Story, Table};

/// Container prefix of a paragraph/block path (everything but the last index).
pub(crate) fn container_of(path: &BlockPath) -> &[u32] {
    match path.0.split_last() {
        Some((_, prefix)) => prefix,
        None => &[],
    }
}

/// Path of block `i` in the container `prefix`.
pub(crate) fn path_in(prefix: &[u32], i: usize) -> BlockPath {
    let mut v = prefix.to_vec();
    v.push(i as u32);
    BlockPath(v)
}

/// Mutable access to one block list.
pub(crate) enum BlocksMut<'a> {
    Top(&'a mut Vec<Arc<Block>>),
    Cell(&'a mut Vec<Block>),
}

impl BlocksMut<'_> {
    pub(crate) fn len(&self) -> usize {
        match self {
            BlocksMut::Top(v) => v.len(),
            BlocksMut::Cell(v) => v.len(),
        }
    }

    pub(crate) fn get(&self, i: usize) -> Option<&Block> {
        match self {
            BlocksMut::Top(v) => v.get(i).map(|b| &**b),
            BlocksMut::Cell(v) => v.get(i),
        }
    }

    /// Copy-on-write access to block `i`.
    pub(crate) fn get_mut(&mut self, i: usize) -> Option<&mut Block> {
        match self {
            BlocksMut::Top(v) => v.get_mut(i).map(Arc::make_mut),
            BlocksMut::Cell(v) => v.get_mut(i),
        }
    }

    pub(crate) fn insert(&mut self, i: usize, b: Block) {
        match self {
            BlocksMut::Top(v) => {
                let i = i.min(v.len());
                v.insert(i, Arc::new(b));
            }
            BlocksMut::Cell(v) => {
                let i = i.min(v.len());
                v.insert(i, b);
            }
        }
    }

    pub(crate) fn remove(&mut self, i: usize) -> Option<Block> {
        match self {
            BlocksMut::Top(v) => (i < v.len())
                .then(|| v.remove(i))
                .map(|a| Arc::try_unwrap(a).unwrap_or_else(|a| (*a).clone())),
            BlocksMut::Cell(v) => (i < v.len()).then(|| v.remove(i)),
        }
    }

    /// Remove blocks `range` (clamped).
    pub(crate) fn drain(&mut self, start: usize, end: usize) {
        let len = self.len();
        let (s, e) = (start.min(len), end.min(len));
        if s >= e {
            return;
        }
        match self {
            BlocksMut::Top(v) => {
                v.drain(s..e);
            }
            BlocksMut::Cell(v) => {
                v.drain(s..e);
            }
        }
    }

    /// Word requires every story and cell to end with a paragraph.
    pub(crate) fn ensure_ends_with_paragraph(&mut self) {
        if !matches!(
            self.get(self.len().wrapping_sub(1)),
            Some(Block::Paragraph(_))
        ) {
            let n = self.len();
            self.insert(n, Block::Paragraph(Paragraph::default()));
        }
    }

    pub(crate) fn paragraph_mut(&mut self, i: usize) -> Option<&mut Paragraph> {
        self.get_mut(i)?.as_paragraph_mut()
    }
}

/// The block list at `prefix` of `story`.
pub(crate) fn blocks_mut<'a>(story: &'a mut Story, prefix: &[u32]) -> Option<BlocksMut<'a>> {
    if prefix.is_empty() {
        return Some(BlocksMut::Top(&mut story.blocks));
    }
    let cell = cell_mut_at(story, prefix)?;
    Some(BlocksMut::Cell(&mut cell.blocks))
}

/// Number of blocks in the container `prefix`.
pub(crate) fn container_len(story: &Story, prefix: &[u32]) -> Option<usize> {
    if prefix.is_empty() {
        return Some(story.blocks.len());
    }
    Some(cell_at(story, prefix)?.blocks.len())
}

/// The block at index `i` of container `prefix`.
pub(crate) fn container_block<'a>(story: &'a Story, prefix: &[u32], i: usize) -> Option<&'a Block> {
    story.block(&path_in(prefix, i))
}

/// The cell addressed by a container prefix `[.., table, row, cell]`.
pub(crate) fn cell_at<'a>(story: &'a Story, prefix: &[u32]) -> Option<&'a Cell> {
    let n = prefix.len();
    if n < 3 {
        return None;
    }
    let t = story
        .block(&BlockPath(prefix[..n - 2].to_vec()))?
        .as_table()?;
    t.rows
        .get(prefix[n - 2] as usize)?
        .cells
        .get(prefix[n - 1] as usize)
}

/// Mutable cell addressed by a container prefix.
pub(crate) fn cell_mut_at<'a>(story: &'a mut Story, prefix: &[u32]) -> Option<&'a mut Cell> {
    let n = prefix.len();
    if n < 3 {
        return None;
    }
    cell_at(story, prefix)?;
    let t = table_mut(story, &BlockPath(prefix[..n - 2].to_vec()))?;
    t.rows
        .get_mut(prefix[n - 2] as usize)?
        .cells
        .get_mut(prefix[n - 1] as usize)
}

/// The table at `path`.
pub(crate) fn table_at<'a>(story: &'a Story, path: &BlockPath) -> Option<&'a Table> {
    story.block(path)?.as_table()
}

/// Mutable table at `path` (copy-on-write of its top-level block).
pub(crate) fn table_mut<'a>(story: &'a mut Story, path: &BlockPath) -> Option<&'a mut Table> {
    match story.block_mut(path)? {
        Block::Table(t) => Some(t),
        _ => None,
    }
}

/// Paths of the paragraphs of a cell's own block list and nested tables, in order.
pub(crate) fn cell_paragraph_paths(
    story: &Story,
    table: &BlockPath,
    row: usize,
    col: usize,
) -> Vec<BlockPath> {
    let mut out = Vec::new();
    let Some(t) = table_at(story, table) else {
        return out;
    };
    let Some(cell) = t.rows.get(row).and_then(|r| r.cells.get(col)) else {
        return out;
    };
    for (i, b) in cell.blocks.iter().enumerate() {
        let p = table.child(row, col, i);
        match b {
            Block::Paragraph(_) => out.push(p),
            Block::Table(nt) => {
                for (ri, r) in nt.rows.iter().enumerate() {
                    for ci in 0..r.cells.len() {
                        out.extend(cell_paragraph_paths(story, &p, ri, ci));
                    }
                }
            }
            Block::Opaque(_) => {}
        }
    }
    out
}

/// First paragraph path of a cell (descending into nested tables).
pub(crate) fn cell_first_paragraph(
    story: &Story,
    table: &BlockPath,
    row: usize,
    col: usize,
) -> Option<BlockPath> {
    cell_paragraph_paths(story, table, row, col)
        .into_iter()
        .next()
}

/// Last paragraph path of a cell.
pub(crate) fn cell_last_paragraph(
    story: &Story,
    table: &BlockPath,
    row: usize,
    col: usize,
) -> Option<BlockPath> {
    cell_paragraph_paths(story, table, row, col)
        .into_iter()
        .next_back()
}

/// Length of the longest common container prefix of two paragraph paths: the largest
/// `3k` with equal prefixes such that both paths go deeper than it.
pub(crate) fn common_container_len(a: &BlockPath, b: &BlockPath) -> usize {
    let mut k = 0usize;
    loop {
        let next = k + 3;
        if a.0.len() > next && b.0.len() > next && a.0[..next] == b.0[..next] {
            k = next;
        } else {
            return k;
        }
    }
}

/// Grid placement of the cells of one row: `(grid start column, span)` per cell,
/// honouring `gridBefore` and `gridSpan`.
pub(crate) fn row_grid(row: &aw_model::Row) -> Vec<(usize, usize)> {
    let mut col = row.props.grid_before.unwrap_or(0) as usize;
    row.cells
        .iter()
        .map(|c| {
            let span = c.props.grid_span.unwrap_or(1).max(1) as usize;
            let here = (col, span);
            col += span;
            here
        })
        .collect()
}

/// Index of the cell of `row` covering grid column `col` (the last cell when `col` is
/// beyond the row; the first when before it).
pub(crate) fn cell_at_grid(row: &aw_model::Row, col: usize) -> usize {
    let grid = row_grid(row);
    if grid.is_empty() {
        return 0;
    }
    grid.iter()
        .position(|&(s, n)| col >= s && col < s + n)
        .unwrap_or_else(|| if col < grid[0].0 { 0 } else { grid.len() - 1 })
}

/// Number of grid columns a table uses (grid length, or the widest row).
pub(crate) fn grid_cols(t: &Table) -> usize {
    let rows = t
        .rows
        .iter()
        .map(|r| {
            row_grid(r).last().map_or(0, |&(s, n)| s + n) + r.props.grid_after.unwrap_or(0) as usize
        })
        .max()
        .unwrap_or(0);
    rows.max(t.grid.len()).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aw_model::testing::*;

    #[test]
    fn container_helpers() {
        let doc = doc_with_blocks(vec![
            Block::Paragraph(para("a")),
            text_table(&[&["x", "y"], &["z", "w"]]),
            Block::Paragraph(para("b")),
        ]);
        assert_eq!(container_len(&doc.body, &[]), Some(3));
        assert_eq!(container_len(&doc.body, &[1, 0, 1]), Some(1));
        assert_eq!(container_len(&doc.body, &[1, 5, 1]), None);
        let p = BlockPath(vec![1, 1, 0, 0]);
        assert_eq!(container_of(&p), &[1, 1, 0]);
        assert_eq!(path_in(&[1, 1, 0], 0), p);
        assert_eq!(common_container_len(&p, &BlockPath(vec![1, 1, 0, 2])), 3);
        assert_eq!(common_container_len(&p, &BlockPath(vec![1, 0, 0, 0])), 0);
        assert_eq!(
            common_container_len(&BlockPath::top(0), &BlockPath::top(2)),
            0
        );
        let t = BlockPath::top(1);
        assert_eq!(
            cell_first_paragraph(&doc.body, &t, 1, 1),
            Some(BlockPath(vec![1, 1, 1, 0]))
        );
        assert_eq!(cell_last_paragraph(&doc.body, &t, 9, 9), None);
    }

    #[test]
    fn container_mutation_keeps_cells_valid() {
        let mut doc = doc_with_blocks(vec![text_table(&[&["x"]])]);
        let mut cell = blocks_mut(&mut doc.body, &[0, 0, 0]).unwrap();
        cell.remove(0);
        assert_eq!(cell.len(), 0);
        cell.ensure_ends_with_paragraph();
        assert_eq!(cell.len(), 1);
        let mut top = blocks_mut(&mut doc.body, &[]).unwrap();
        top.ensure_ends_with_paragraph();
        assert_eq!(top.len(), 2);
        assert!(doc.check().is_ok());
    }

    #[test]
    fn grid_placement() {
        let mut t = match text_table(&[&["a", "b", "c"]]) {
            Block::Table(t) => t,
            _ => unreachable!(),
        };
        t.rows[0].cells[0].props.grid_span = Some(2);
        assert_eq!(row_grid(&t.rows[0]), vec![(0, 2), (2, 1), (3, 1)]);
        assert_eq!(cell_at_grid(&t.rows[0], 1), 0);
        assert_eq!(cell_at_grid(&t.rows[0], 3), 2);
        assert_eq!(cell_at_grid(&t.rows[0], 9), 2);
        assert_eq!(grid_cols(&t), 4);
    }
}
