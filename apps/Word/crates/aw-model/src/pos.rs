//! Positions, paths and selections.

use std::sync::Arc;

use crate::doc::{Block, Document, NoteId, Paragraph, Story};
use crate::props::HfId;

/// Which flow a position is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StoryId {
    Body,
    HeaderFooter(HfId),
    Footnote(NoteId),
    Endnote(NoteId),
}

/// Path from a story's block list to a paragraph.
///
/// `[b]` is top-level block `b`. Inside a table the path continues with
/// `row, cell, block` triples: `[b, r, c, b2]`, nested: `[b, r, c, b2, r2, c2, b3]`.
/// So `len() == 1 + 3k`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct BlockPath(pub Vec<u32>);

impl BlockPath {
    pub fn top(b: usize) -> Self {
        Self(vec![b as u32])
    }

    /// Index of the top-level block (0 for an empty path).
    pub fn top_index(&self) -> usize {
        self.0.first().copied().unwrap_or(0) as usize
    }

    /// Depth of table nesting (0 = top-level paragraph).
    pub fn table_depth(&self) -> usize {
        self.0.len() / 3
    }

    /// Path of the enclosing table block, if inside a table.
    pub fn table_path(&self) -> Option<BlockPath> {
        if self.0.len() < 4 {
            None
        } else {
            Some(BlockPath(self.0[..self.0.len() - 3].to_vec()))
        }
    }

    /// (row, cell) of the innermost table cell, if inside a table.
    pub fn cell(&self) -> Option<(usize, usize)> {
        let n = self.0.len();
        if n < 4 {
            None
        } else {
            Some((self.0[n - 3] as usize, self.0[n - 2] as usize))
        }
    }

    /// Index of the paragraph/table within its block list (0 for an empty path).
    pub fn last(&self) -> usize {
        self.0.last().copied().unwrap_or(0) as usize
    }

    /// The same path with its last index replaced (a one-element path for an empty one).
    pub fn with_last(&self, i: usize) -> Self {
        let mut v = self.0.clone();
        match v.last_mut() {
            Some(last) => *last = i as u32,
            None => v.push(i as u32),
        }
        Self(v)
    }

    /// The path of block `i` inside cell (`row`, `cell`) of the table at this path.
    pub fn child(&self, row: usize, cell: usize, i: usize) -> Self {
        let mut v = self.0.clone();
        v.extend([row as u32, cell as u32, i as u32]);
        Self(v)
    }
}

/// Which side of a soft line wrap a caret at a wrap offset sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Affinity {
    /// End of the previous line (after End key).
    Upstream,
    /// Start of the next line (default).
    #[default]
    Downstream,
}

/// A caret position: story + paragraph path + byte offset on a grapheme boundary.
/// `offset == paragraph.len()` is the position before the paragraph mark.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DocPos {
    pub story: StoryId,
    pub path: BlockPath,
    pub offset: u32,
}

impl DocPos {
    pub fn new(story: StoryId, path: BlockPath, offset: u32) -> Self {
        Self {
            story,
            path,
            offset,
        }
    }

    pub fn body(block: usize, offset: u32) -> Self {
        Self {
            story: StoryId::Body,
            path: BlockPath::top(block),
            offset,
        }
    }

    pub fn with_offset(&self, offset: u32) -> Self {
        Self {
            offset,
            ..self.clone()
        }
    }
}

/// A rectangular range of cells in one table (cell selection).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CellRange {
    pub story: StoryId,
    pub table: BlockPath,
    pub first_row: usize,
    pub first_col: usize,
    pub last_row: usize,
    pub last_col: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Selection {
    /// Where the selection started (fixed end).
    pub anchor: DocPos,
    /// Where the caret is (moving end).
    pub focus: DocPos,
    pub affinity: Affinity,
    /// Set when whole cells are selected (spanning more than one cell of a table).
    pub cells: Option<CellRange>,
}

impl Selection {
    pub fn caret(pos: DocPos) -> Self {
        Self {
            anchor: pos.clone(),
            focus: pos,
            affinity: Affinity::Downstream,
            cells: None,
        }
    }

    pub fn is_caret(&self) -> bool {
        self.anchor == self.focus && self.cells.is_none()
    }
}

// ---------------------------------------------------------------------------
// Navigation helpers on Document
// ---------------------------------------------------------------------------

/// Descend from `block` along `rest` (`row, cell, block` triples). Malformed paths
/// (wrong length, out-of-range indices, a non-table in the middle) give `None`.
fn descend<'a>(block: &'a Block, rest: &[u32]) -> Option<&'a Block> {
    if rest.is_empty() {
        return Some(block);
    }
    let (&[row, cell, b], tail) = rest.split_first_chunk::<3>()?;
    let Block::Table(t) = block else { return None };
    let cell = t.rows.get(row as usize)?.cells.get(cell as usize)?;
    descend(cell.blocks.get(b as usize)?, tail)
}

fn descend_mut<'a>(block: &'a mut Block, rest: &[u32]) -> Option<&'a mut Block> {
    if rest.is_empty() {
        return Some(block);
    }
    let (&[row, cell, b], tail) = rest.split_first_chunk::<3>()?;
    let Block::Table(t) = block else { return None };
    let cell = t.rows.get_mut(row as usize)?.cells.get_mut(cell as usize)?;
    descend_mut(cell.blocks.get_mut(b as usize)?, tail)
}

impl Story {
    /// The block at `path` (a paragraph, or a table when the path ends at a table).
    /// Malformed paths give `None`.
    pub fn block(&self, path: &BlockPath) -> Option<&Block> {
        block_at(self, &path.0)
    }

    /// Mutable access; clones the top-level `Arc<Block>` if it is shared (copy on write).
    /// A malformed path gives `None` without cloning anything.
    pub fn block_mut(&mut self, path: &BlockPath) -> Option<&mut Block> {
        // Validate first so a bad path never triggers a copy-on-write clone.
        self.block(path)?;
        let (&first, rest) = path.0.split_first()?;
        descend_mut(Arc::make_mut(self.blocks.get_mut(first as usize)?), rest)
    }

    pub fn paragraph(&self, path: &BlockPath) -> Option<&Paragraph> {
        self.block(path)?.as_paragraph()
    }

    pub fn paragraph_mut(&mut self, path: &BlockPath) -> Option<&mut Paragraph> {
        self.block_mut(path)?.as_paragraph_mut()
    }

    /// All paragraph paths in document order (descending into tables).
    pub fn paragraph_paths(&self) -> Vec<BlockPath> {
        fn walk(
            blocks: &mut dyn Iterator<Item = (usize, &Block)>,
            prefix: &[u32],
            out: &mut Vec<BlockPath>,
        ) {
            for (i, b) in blocks {
                let mut p = prefix.to_vec();
                p.push(i as u32);
                match b {
                    Block::Paragraph(_) => out.push(BlockPath(p)),
                    Block::Table(t) => {
                        for (ri, r) in t.rows.iter().enumerate() {
                            for (ci, c) in r.cells.iter().enumerate() {
                                let mut cp = p.clone();
                                cp.push(ri as u32);
                                cp.push(ci as u32);
                                walk(&mut c.blocks.iter().enumerate(), &cp, out);
                            }
                        }
                    }
                    Block::Opaque(_) => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(
            &mut self.blocks.iter().enumerate().map(|(i, b)| (i, &**b)),
            &[],
            &mut out,
        );
        out
    }

    /// The next paragraph path in document order (descending into and climbing out of
    /// tables). `None` at the end of the story or when `path` is not a paragraph.
    ///
    /// Walks the tree from `path` instead of listing every paragraph, so it is cheap
    /// enough for caret movement in long documents.
    pub fn next_paragraph(&self, path: &BlockPath) -> Option<BlockPath> {
        self.paragraph(path)?;
        self.step_paragraph(&path.0, Direction::Forward)
    }

    /// The previous paragraph path in document order; `None` at the start of the story or
    /// when `path` is not a paragraph.
    pub fn prev_paragraph(&self, path: &BlockPath) -> Option<BlockPath> {
        self.paragraph(path)?;
        self.step_paragraph(&path.0, Direction::Backward)
    }

    /// First paragraph of the story in document order.
    pub fn first_paragraph(&self) -> Option<BlockPath> {
        let mut prefix = Vec::new();
        scan_blocks(&TopLevel(self), 0, &mut prefix, Direction::Forward)
    }

    /// Last paragraph of the story in document order.
    pub fn last_paragraph(&self) -> Option<BlockPath> {
        let mut prefix = Vec::new();
        scan_blocks(
            &TopLevel(self),
            self.blocks.len(),
            &mut prefix,
            Direction::Backward,
        )
    }

    /// The paragraph after (Forward) or before (Backward) the block at `v`.
    fn step_paragraph(&self, v: &[u32], dir: Direction) -> Option<BlockPath> {
        // `k` indexes the block entry of the current nesting level (0, 3, 6, ...).
        let mut k = v.len().checked_sub(1)?;
        loop {
            let mut prefix = v[..k].to_vec();
            let here = v[k] as usize;
            let from = match dir {
                Direction::Forward => here.saturating_add(1),
                Direction::Backward => here,
            };
            let found = if k == 0 {
                scan_blocks(&TopLevel(self), from, &mut prefix, dir)
            } else {
                let cell = cell_at(self, &v[..k])?;
                scan_blocks(&cell.blocks[..], from, &mut prefix, dir)
            };
            if found.is_some() {
                return found;
            }
            if k < 3 {
                return None;
            }
            // Try the remaining cells of the enclosing table, then leave the table.
            let table_path = &v[..k - 2];
            let Block::Table(t) = block_at(self, table_path)? else {
                return None;
            };
            let (row, col) = (v[k - 2] as usize, v[k - 1] as usize);
            let mut prefix = table_path.to_vec();
            if let Some(p) = scan_cells(t, row, col, &mut prefix, dir) {
                return Some(p);
            }
            k -= 3;
        }
    }
}

/// Walk direction for paragraph navigation.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Forward,
    Backward,
}

/// A block list addressed by index: a story's top level or a cell's blocks.
trait BlockList {
    fn len(&self) -> usize;
    fn get(&self, i: usize) -> Option<&Block>;
}

struct TopLevel<'a>(&'a Story);

impl BlockList for TopLevel<'_> {
    fn len(&self) -> usize {
        self.0.blocks.len()
    }
    fn get(&self, i: usize) -> Option<&Block> {
        self.0.blocks.get(i).map(|b| &**b)
    }
}

impl BlockList for [Block] {
    fn len(&self) -> usize {
        <[Block]>::len(self)
    }
    fn get(&self, i: usize) -> Option<&Block> {
        <[Block]>::get(self, i)
    }
}

/// The block at a raw path (no allocation).
fn block_at<'a>(story: &'a Story, path: &[u32]) -> Option<&'a Block> {
    let (&first, rest) = path.split_first()?;
    descend(story.blocks.get(first as usize)?, rest)
}

/// The cell addressed by a raw path ending in `row, cell`.
fn cell_at<'a>(story: &'a Story, path: &[u32]) -> Option<&'a crate::doc::Cell> {
    let n = path.len();
    if n < 3 {
        return None;
    }
    let Block::Table(t) = block_at(story, &path[..n - 2])? else {
        return None;
    };
    t.rows
        .get(path[n - 2] as usize)?
        .cells
        .get(path[n - 1] as usize)
}

/// First (Forward, from index `from` on) or last (Backward, before index `from`)
/// paragraph in a block list whose path prefix is `prefix`.
fn scan_blocks<L: BlockList + ?Sized>(
    list: &L,
    from: usize,
    prefix: &mut Vec<u32>,
    dir: Direction,
) -> Option<BlockPath> {
    let visit = |i: usize, prefix: &mut Vec<u32>| -> Option<BlockPath> {
        let block = list.get(i)?;
        prefix.push(i as u32);
        let found = match block {
            Block::Paragraph(_) => Some(BlockPath(prefix.clone())),
            Block::Table(t) => {
                let (row, col) = match dir {
                    // Start before the first cell / after the last one.
                    Direction::Forward => (0, usize::MAX),
                    Direction::Backward => (t.rows.len(), 0),
                };
                scan_cells(t, row, col, prefix, dir)
            }
            Block::Opaque(_) => None,
        };
        prefix.pop();
        found
    };
    match dir {
        Direction::Forward => (from..list.len()).find_map(|i| visit(i, prefix)),
        Direction::Backward => (0..from.min(list.len()))
            .rev()
            .find_map(|i| visit(i, prefix)),
    }
}

/// The first paragraph in the cells after (row, col) in row-major order (Forward), or
/// the last paragraph in the cells before it (Backward). `prefix` is the table's path.
/// Forward with `col == usize::MAX` on row 0 means "from the very first cell"; Backward
/// with `row == rows.len()` means "from the very last cell".
fn scan_cells(
    t: &crate::doc::Table,
    row: usize,
    col: usize,
    prefix: &mut Vec<u32>,
    dir: Direction,
) -> Option<BlockPath> {
    let in_cell = |r: usize, c: usize, prefix: &mut Vec<u32>| -> Option<BlockPath> {
        let cell = t.rows.get(r)?.cells.get(c)?;
        prefix.extend([r as u32, c as u32]);
        let from = match dir {
            Direction::Forward => 0,
            Direction::Backward => cell.blocks.len(),
        };
        let found = scan_blocks(&cell.blocks[..], from, prefix, dir);
        prefix.truncate(prefix.len() - 2);
        found
    };
    match dir {
        Direction::Forward => {
            let first_col = col.wrapping_add(1);
            (row..t.rows.len()).find_map(|r| {
                let start = if r == row { first_col } else { 0 };
                (start..t.rows[r].cells.len()).find_map(|c| in_cell(r, c, prefix))
            })
        }
        Direction::Backward => (0..=row.min(t.rows.len())).rev().find_map(|r| {
            let cells = t.rows.get(r).map_or(0, |row| row.cells.len());
            let end = if r == row { col.min(cells) } else { cells };
            (0..end).rev().find_map(|c| in_cell(r, c, prefix))
        }),
    }
}

impl Document {
    pub fn story(&self, id: StoryId) -> Option<&Story> {
        match id {
            StoryId::Body => Some(&self.body),
            StoryId::HeaderFooter(h) => self.headers_footers.get(h.0 as usize).map(|hf| &hf.story),
            StoryId::Footnote(n) => self.footnotes.iter().find(|x| x.id == n).map(|x| &x.story),
            StoryId::Endnote(n) => self.endnotes.iter().find(|x| x.id == n).map(|x| &x.story),
        }
    }

    pub fn story_mut(&mut self, id: StoryId) -> Option<&mut Story> {
        match id {
            StoryId::Body => Some(&mut self.body),
            StoryId::HeaderFooter(h) => self
                .headers_footers
                .get_mut(h.0 as usize)
                .map(|hf| &mut hf.story),
            StoryId::Footnote(n) => self
                .footnotes
                .iter_mut()
                .find(|x| x.id == n)
                .map(|x| &mut x.story),
            StoryId::Endnote(n) => self
                .endnotes
                .iter_mut()
                .find(|x| x.id == n)
                .map(|x| &mut x.story),
        }
    }

    pub fn paragraph(&self, story: StoryId, path: &BlockPath) -> Option<&Paragraph> {
        self.story(story)?.paragraph(path)
    }

    pub fn paragraph_mut(&mut self, story: StoryId, path: &BlockPath) -> Option<&mut Paragraph> {
        self.story_mut(story)?.paragraph_mut(path)
    }

    pub fn paragraph_at(&self, pos: &DocPos) -> Option<&Paragraph> {
        self.paragraph(pos.story, &pos.path)
    }

    /// Start of the main story.
    pub fn start_pos(&self) -> DocPos {
        let path = self
            .body
            .first_paragraph()
            .unwrap_or_else(|| BlockPath::top(0));
        DocPos::new(StoryId::Body, path, 0)
    }

    /// End of the main story (before the last paragraph mark).
    pub fn end_pos(&self) -> DocPos {
        let path = self
            .body
            .last_paragraph()
            .unwrap_or_else(|| BlockPath::top(0));
        let len = self.body.paragraph(&path).map(|p| p.len()).unwrap_or(0);
        DocPos::new(StoryId::Body, path, len)
    }

    /// Order two positions in the same story (document order). Positions in different
    /// stories compare by story first.
    ///
    /// Paths compare lexicographically, which is document order (blocks in sequence,
    /// cells row by row, a nested table inside its cell), so this is O(depth) and needs
    /// no walk of the story.
    pub fn cmp_pos(&self, a: &DocPos, b: &DocPos) -> std::cmp::Ordering {
        a.story
            .cmp(&b.story)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.offset.cmp(&b.offset))
    }

    /// (start, end) of a selection in document order.
    pub fn ordered(&self, sel: &Selection) -> (DocPos, DocPos) {
        if self.cmp_pos(&sel.anchor, &sel.focus).is_le() {
            (sel.anchor.clone(), sel.focus.clone())
        } else {
            (sel.focus.clone(), sel.anchor.clone())
        }
    }
}
