//! Document-order pre-pass: resolved paragraph properties, list labels (ListCounters run
//! over the whole story, tables included), footnote/endnote numbers, open comment ranges
//! and paragraph-border grouping. Its output becomes part of each paragraph's cache key,
//! so a change upstream (a new list item, a new footnote) re-lays-out exactly the
//! paragraphs whose context changed.

use std::collections::HashMap;

use aw_model::{
    Block, CondSet, Document, InlineObject, ListCounters, MarkerKind, NoteId, Paragraph,
    ResolvedPara, Story,
};

use crate::para::{FieldNums, ParaCtx};
use crate::table::ParaEntry;

/// Resolved properties of every paragraph in `block`, in document order.
pub(crate) fn resolve_block(doc: &Document, block: &Block) -> Vec<ResolvedPara> {
    fn walk(
        doc: &Document,
        block: &Block,
        table_style: Option<&str>,
        conds: CondSet,
        out: &mut Vec<ResolvedPara>,
    ) {
        match block {
            Block::Paragraph(p) => out.push(doc.resolve_para_in(&p.props, table_style, conds)),
            Block::Table(t) => {
                let style = t.props.style.as_deref();
                for (ri, row) in t.rows.iter().enumerate() {
                    for (ci, cell) in row.cells.iter().enumerate() {
                        let conds = doc.table_cell_conds(t, ri, ci);
                        for b in &cell.blocks {
                            walk(doc, b, style, conds, out);
                        }
                    }
                }
            }
            Block::Opaque(_) => {}
        }
    }
    let mut out = Vec::new();
    walk(doc, block, None, CondSet::default(), &mut out);
    out
}

/// Two adjacent paragraphs draw one bordered box.
pub(crate) fn borders_join(a: &ResolvedPara, b: &ResolvedPara) -> bool {
    let bd = &a.borders;
    let any = bd.top.is_some()
        || bd.bottom.is_some()
        || bd.left.is_some()
        || bd.right.is_some()
        || bd.between.is_some();
    any && a.borders == b.borders && a.ind_left == b.ind_left && a.ind_right == b.ind_right
}

/// Counters carried through one story.
pub(crate) struct Prepass<'a> {
    doc: &'a Document,
    counters: ListCounters,
    /// Comment ranges open at the current paragraph boundary.
    open_comments: Vec<i64>,
    footnotes: HashMap<NoteId, u32>,
    endnotes: HashMap<NoteId, u32>,
    next_footnote: u32,
    next_endnote: u32,
    /// Footnotes in order of first reference.
    pub footnote_order: Vec<NoteId>,
    /// Endnotes in order of first reference.
    pub endnote_order: Vec<NoteId>,
}

impl<'a> Prepass<'a> {
    pub(crate) fn new(doc: &'a Document) -> Self {
        Self {
            doc,
            counters: ListCounters::new(),
            open_comments: Vec::new(),
            footnotes: HashMap::new(),
            endnotes: HashMap::new(),
            next_footnote: 0,
            next_endnote: 0,
            footnote_order: Vec::new(),
            endnote_order: Vec::new(),
        }
    }

    /// Display number of a footnote (1-based, order of first reference).
    pub(crate) fn footnote_number(&self, id: NoteId) -> Option<u32> {
        self.footnotes.get(&id).copied()
    }

    /// Display number of an endnote.
    pub(crate) fn endnote_number(&self, id: NoteId) -> Option<u32> {
        self.endnotes.get(&id).copied()
    }

    fn paragraph(
        &mut self,
        p: &Paragraph,
        rp: ResolvedPara,
        fields: Option<&FieldNums>,
    ) -> ParaEntry {
        let label = rp.numbering.and_then(|n| {
            self.counters
                .next_label(&self.doc.numbering, n.num_id, n.ilvl)
        });
        let mut note_numbers = Vec::new();
        let mut has_fields = false;
        for o in &p.objects {
            match o {
                InlineObject::FootnoteRef(id) => {
                    let n = match self.footnotes.get(id) {
                        Some(&n) => n,
                        None => {
                            self.next_footnote += 1;
                            self.footnotes.insert(*id, self.next_footnote);
                            self.footnote_order.push(*id);
                            self.next_footnote
                        }
                    };
                    note_numbers.push(n);
                }
                InlineObject::EndnoteRef(id) => {
                    let n = match self.endnotes.get(id) {
                        Some(&n) => n,
                        None => {
                            self.next_endnote += 1;
                            self.endnotes.insert(*id, self.next_endnote);
                            self.endnote_order.push(*id);
                            self.next_endnote
                        }
                    };
                    note_numbers.push(n);
                }
                InlineObject::Field { .. } => has_fields = true,
                _ => {}
            }
        }
        let comment_open = !self.open_comments.is_empty();
        for m in &p.markers {
            match m.kind {
                MarkerKind::CommentStart { id } => self.open_comments.push(id),
                MarkerKind::CommentEnd { id } => {
                    if let Some(i) = self.open_comments.iter().position(|&o| o == id) {
                        self.open_comments.remove(i);
                    }
                }
                _ => {}
            }
        }
        if self.open_comments.len() > 4096 {
            // Unbalanced markers in a damaged file: stop tracking.
            self.open_comments.clear();
        }
        ParaEntry {
            ctx: ParaCtx {
                label,
                note_numbers,
                comment_open,
                fields: if has_fields { fields.cloned() } else { None },
                border_prev: false,
                border_next: false,
            },
            rp,
        }
    }

    /// Entries for one block given its resolved paragraphs (document order). Border
    /// grouping inside table cells is applied here; the caller groups top-level blocks.
    pub(crate) fn block(
        &mut self,
        block: &Block,
        resolved: &[ResolvedPara],
        fields: Option<&FieldNums>,
    ) -> Vec<ParaEntry> {
        let mut out = Vec::with_capacity(resolved.len());
        let mut it = resolved.iter();
        self.container(std::iter::once(block), &mut it, &mut out, fields);
        out
    }

    fn container<'b>(
        &mut self,
        blocks: impl Iterator<Item = &'b Block>,
        resolved: &mut std::slice::Iter<'_, ResolvedPara>,
        out: &mut Vec<ParaEntry>,
        fields: Option<&FieldNums>,
    ) {
        let mut prev: Option<usize> = None;
        for b in blocks {
            match b {
                Block::Paragraph(p) => {
                    let rp = resolved
                        .next()
                        .cloned()
                        .unwrap_or_else(|| self.doc.resolve_para(&p.props, None));
                    let e = self.paragraph(p, rp, fields);
                    let idx = out.len();
                    out.push(e);
                    if let Some(pi) = prev
                        && borders_join(&out[pi].rp, &out[idx].rp)
                    {
                        out[pi].ctx.border_next = true;
                        out[idx].ctx.border_prev = true;
                    }
                    prev = Some(idx);
                }
                Block::Table(t) => {
                    for row in &t.rows {
                        for cell in &row.cells {
                            self.container(cell.blocks.iter(), resolved, out, fields);
                        }
                    }
                    prev = None;
                }
                Block::Opaque(_) => prev = None,
            }
        }
    }
}

/// Entries for a whole (unpaginated) story: header, footer or note.
pub(crate) fn story_entries(
    doc: &Document,
    story: &Story,
    fields: Option<&FieldNums>,
) -> Vec<ParaEntry> {
    let mut pp = Prepass::new(doc);
    let mut out: Vec<ParaEntry> = Vec::new();
    let mut prev_top: Option<usize> = None;
    for b in &story.blocks {
        let resolved = resolve_block(doc, b);
        let start = out.len();
        out.extend(pp.block(b, &resolved, fields));
        match &**b {
            Block::Paragraph(_) => {
                if let Some(pi) = prev_top
                    && borders_join(&out[pi].rp, &out[start].rp)
                {
                    out[pi].ctx.border_next = true;
                    out[start].ctx.border_prev = true;
                }
                prev_top = Some(start);
            }
            _ => prev_top = None,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use aw_model::testing::*;
    use aw_model::{Border, ParaBorders};

    #[test]
    fn labels_notes_and_comments_follow_document_order() {
        let doc = doc_with_paragraphs(&["a", "b", "c"]);
        let mut doc = with_list(doc, ListKind::Numbered, &[(0, 0), (2, 0)]);
        let p = body_paragraph_mut(&mut doc, 1);
        p.markers.push(aw_model::Marker {
            offset: 0,
            kind: MarkerKind::CommentStart { id: 1 },
        });
        let mut pp = Prepass::new(&doc);
        let mut all = Vec::new();
        for b in &doc.body.blocks {
            let r = resolve_block(&doc, b);
            all.extend(pp.block(b, &r, None));
        }
        let labels: Vec<Option<String>> = all
            .iter()
            .map(|e| e.ctx.label.as_ref().map(|l| l.text.clone()))
            .collect();
        assert_eq!(labels, vec![Some("1.".into()), None, Some("2.".into())]);
        assert!(!all[1].ctx.comment_open);
        assert!(all[2].ctx.comment_open);
    }

    #[test]
    fn border_groups() {
        let mut doc = doc_with_paragraphs(&["a", "b"]);
        let borders = ParaBorders {
            top: Some(Border::single(4)),
            ..ParaBorders::default()
        };
        body_paragraph_mut(&mut doc, 0).props.borders = Some(borders.clone());
        let a = doc.resolve_para(&body_paragraph(&doc, 0).props, None);
        let b = doc.resolve_para(&body_paragraph(&doc, 1).props, None);
        assert!(!borders_join(&a, &b));
        body_paragraph_mut(&mut doc, 1).props.borders = Some(borders);
        let b = doc.resolve_para(&body_paragraph(&doc, 1).props, None);
        assert!(borders_join(&a, &b));
        assert!(!borders_join(
            &doc.resolve_para(&Default::default(), None),
            &doc.resolve_para(&Default::default(), None)
        ));
    }
}
