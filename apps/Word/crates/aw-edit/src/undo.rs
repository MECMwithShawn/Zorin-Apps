//! Undo/redo history (research/editing-behaviours.md §8).
//!
//! Records are snapshots: the `Document` before the action (cheap clones, blocks are
//! `Arc`-shared) plus the selections before and after. Contiguous typing and
//! Backspace/Delete runs merge into one open record until something closes it. The
//! history keeps at most [`MAX_RECORDS`] records or about [`MAX_BYTES`] of unshared
//! snapshot content, dropping the oldest first.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use aw_model::{Block, DocPos, Document, Selection, Story};

/// Most records kept (GAPS.md A12: 1000 records or 64 MB).
pub(crate) const MAX_RECORDS: usize = 1000;
/// Approximate snapshot memory budget.
pub(crate) const MAX_BYTES: usize = 64 * 1024 * 1024;

/// What kind of action a record holds (decides merging).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecKind {
    Typing,
    DeleteBack,
    DeleteFwd,
    Command,
}

/// One undoable action.
#[derive(Clone, Debug)]
pub(crate) struct Record {
    pub label: String,
    pub kind: RecKind,
    pub before: Document,
    /// The document after the action; set while the record is on the redo stack.
    pub after: Option<Document>,
    pub sel_before: Selection,
    pub sel_after: Selection,
    pub state_before: u64,
    pub state_after: u64,
    /// Where the typed text of an open Typing record starts (Backspace absorption).
    pub typing_start: Option<DocPos>,
    /// Text typed into this record (for Repeat).
    pub typed: String,
    pub cost: usize,
}

/// The undo and redo stacks.
#[derive(Clone, Debug, Default)]
pub(crate) struct History {
    undo: VecDeque<Record>,
    redo: Vec<Record>,
    /// The newest undo record can still absorb typing/deletes.
    open: bool,
    bytes: usize,
}

impl History {
    /// Push a new record (clears redo; enforces the limits).
    pub(crate) fn push(&mut self, rec: Record, open: bool) {
        self.redo.clear();
        self.bytes += rec.cost;
        self.undo.push_back(rec);
        self.open = open;
        while self.undo.len() > MAX_RECORDS || (self.bytes > MAX_BYTES && self.undo.len() > 1) {
            if let Some(old) = self.undo.pop_front() {
                self.bytes = self.bytes.saturating_sub(old.cost);
            }
        }
    }

    /// Stop merging into the newest record.
    pub(crate) fn close(&mut self) {
        self.open = false;
    }

    /// The newest record when it is still open.
    pub(crate) fn open_top(&mut self) -> Option<&mut Record> {
        if self.open {
            self.undo.back_mut()
        } else {
            None
        }
    }

    pub(crate) fn pop_undo(&mut self) -> Option<Record> {
        self.open = false;
        let r = self.undo.pop_back()?;
        self.bytes = self.bytes.saturating_sub(r.cost);
        Some(r)
    }

    pub(crate) fn push_redo(&mut self, r: Record) {
        self.redo.push(r);
    }

    pub(crate) fn pop_redo(&mut self) -> Option<Record> {
        self.redo.pop()
    }

    /// Put a redone record back on the undo stack without clearing redo.
    pub(crate) fn push_undo_keep_redo(&mut self, r: Record) {
        self.open = false;
        self.bytes += r.cost;
        self.undo.push_back(r);
    }

    pub(crate) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub(crate) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub(crate) fn undo_label(&self) -> Option<&str> {
        self.undo.back().map(|r| r.label.as_str())
    }

    pub(crate) fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|r| r.label.as_str())
    }

    /// Labels newest first.
    pub(crate) fn undo_labels(&self) -> Vec<String> {
        self.undo.iter().rev().map(|r| r.label.clone()).collect()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.undo.len()
    }
}

fn block_cost(b: &Block) -> usize {
    match b {
        Block::Paragraph(p) => {
            96 + p.text.len() + p.spans.len() * 48 + p.markers.len() * 48 + p.objects.len() * 128
        }
        Block::Table(t) => {
            64 + t
                .rows
                .iter()
                .flat_map(|r| r.cells.iter())
                .flat_map(|c| c.blocks.iter())
                .map(block_cost)
                .sum::<usize>()
        }
        Block::Opaque(x) => 64 + x.xml.len(),
    }
}

fn story_cost(old: &Story, new: &Story) -> usize {
    let shared: HashSet<*const Block> = new.blocks.iter().map(Arc::as_ptr).collect();
    old.blocks
        .iter()
        .filter(|b| !shared.contains(&Arc::as_ptr(b)))
        .map(|b| block_cost(b))
        .sum()
}

/// Approximate memory a snapshot `old` keeps alive that `new` does not share.
pub(crate) fn snapshot_cost(old: &Document, new: &Document) -> usize {
    let mut cost = 256 + story_cost(&old.body, &new.body);
    for (i, hf) in old.headers_footers.iter().enumerate() {
        match new.headers_footers.get(i) {
            Some(n) => cost += story_cost(&hf.story, &n.story),
            None => cost += story_cost(&hf.story, &Story::default()),
        }
    }
    for n in old.footnotes.iter().chain(old.endnotes.iter()) {
        cost += 64 + n.story.blocks.len() * 16;
    }
    if !Arc::ptr_eq(&old.styles, &new.styles) {
        cost += 512 * old.styles.styles.len();
    }
    if !Arc::ptr_eq(&old.numbering, &new.numbering) {
        cost += 1024 * old.numbering.abstracts.len().max(1);
    }
    if !Arc::ptr_eq(&old.images, &new.images) {
        cost += old.images.images.len() * 64;
    }
    cost
}

#[cfg(test)]
mod tests {
    use super::*;
    use aw_model::testing::doc_with_paragraphs;

    fn rec(label: &str, doc: &Document) -> Record {
        Record {
            label: label.into(),
            kind: RecKind::Command,
            before: doc.clone(),
            after: None,
            sel_before: Selection::caret(doc.start_pos()),
            sel_after: Selection::caret(doc.start_pos()),
            state_before: 0,
            state_after: 1,
            typing_start: None,
            typed: String::new(),
            cost: 10,
        }
    }

    #[test]
    fn limits_drop_oldest() {
        let doc = doc_with_paragraphs(&["x"]);
        let mut h = History::default();
        for i in 0..(MAX_RECORDS + 5) {
            h.push(rec(&i.to_string(), &doc), false);
        }
        assert_eq!(h.len(), MAX_RECORDS);
        assert_eq!(h.undo_label(), Some((MAX_RECORDS + 4).to_string().as_str()));
        let mut big = rec("big", &doc);
        big.cost = MAX_BYTES + 1;
        h.push(big, false);
        assert_eq!(h.len(), 1, "an oversized record evicts everything older");
    }

    #[test]
    fn redo_cleared_by_push_and_open_flag() {
        let doc = doc_with_paragraphs(&["x"]);
        let mut h = History::default();
        h.push(rec("a", &doc), true);
        assert!(h.open_top().is_some());
        h.close();
        assert!(h.open_top().is_none());
        let r = h.pop_undo().unwrap();
        h.push_redo(r);
        assert!(h.can_redo());
        h.push(rec("b", &doc), false);
        assert!(!h.can_redo());
        assert_eq!(h.undo_labels(), vec!["b".to_owned()]);
    }

    #[test]
    fn cost_counts_unshared_blocks_only() {
        let a = doc_with_paragraphs(&["one", "two"]);
        let b = a.clone();
        assert_eq!(snapshot_cost(&a, &b), 256);
        let mut c = a.clone();
        aw_model::testing::body_paragraph_mut(&mut c, 0)
            .text
            .push('!');
        assert!(snapshot_cost(&a, &c) > 256);
    }
}
