//! Typing, breaks, Backspace/Delete and Tab (research/editing-behaviours.md §4–§6).

use std::sync::Arc;

use aw_model::{
    Block, BlockPath, CH_COLUMN_BREAK, CH_LINE_BREAK, CH_OBJECT, CH_PAGE_BREAK, DocPos, HdrFtrKind,
    HdrFtrRef, InlineObject, ParaProps, Paragraph, RunProps, SectionProps, Selection, StoryId,
    VertAlign,
};

use crate::caret::cell_range_between;
use crate::core::RepeatCmd;
use crate::format::{next_indent_stop, prev_indent_stop};
use crate::ops::{self, Piece, SpanAttrs};
use crate::tree::{blocks_mut, common_container_len, container_of, path_in};
use crate::undo::RecKind;
use crate::units;
use crate::{BreakKind, DeleteKind, Editor};

/// Characters that trigger AutoCorrect when typed after a word (§7.1).
pub(crate) fn is_delimiter(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '"' | '\'' | '\u{201D}'
    )
}

/// Typed text: CR/LF become paragraph breaks ('\n'), other controls are dropped and the
/// object placeholder cannot be typed.
fn sanitize_typed(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    text.chars()
        .filter_map(|c| match c {
            '\n' | '\t' => Some(c),
            CH_OBJECT => Some('\u{FFFD}'),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// Inserted text (paste, Insert Symbol): tabs, line breaks (VT) and page breaks (FF)
/// keep their meaning, other controls are dropped, the object placeholder is replaced.
pub(crate) fn sanitize_inserted(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    text.chars()
        .filter_map(|c| match c {
            '\n' | '\t' | CH_LINE_BREAK | CH_PAGE_BREAK => Some(c),
            CH_OBJECT => Some('\u{FFFD}'),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// [`sanitize_inserted`] for the text of a document's own copy (Keep Text Only): the C1
/// control characters a document holds stay (a Windows-1252 text file's undefined
/// bytes 0x81, 0x8D, 0x8F, 0x90 and 0x9D are such characters), so moving a line loses
/// none of them.
pub(crate) fn sanitize_document_text(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    text.chars()
        .filter_map(|c| match c {
            '\n' | '\t' | CH_LINE_BREAK | CH_PAGE_BREAK | '\u{80}'..='\u{9F}' => Some(c),
            CH_OBJECT => Some('\u{FFFD}'),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// New text is not part of an earlier reviewer's tracked formatting change: drop a
/// `w:rPrChange` the inherited run properties carry (edits are untracked).
pub(crate) fn drop_format_revision(props: &mut RunProps) {
    if props
        .extra
        .iter()
        .any(|x| x.xml.trim_start().starts_with("<w:rPrChange"))
    {
        props
            .extra
            .retain(|x| !x.xml.trim_start().starts_with("<w:rPrChange"));
    }
}

impl Editor {
    /// Run properties and link that text inserted at `pos` inherits (§4.1 rules 2–6).
    pub(crate) fn inherited_attrs(&self, pos: &DocPos) -> SpanAttrs {
        let Some(p) = self.para_at(pos) else {
            return SpanAttrs::plain(Arc::new(RunProps::default()));
        };
        if p.spans.is_empty() {
            return SpanAttrs::plain(p.mark.clone());
        }
        let o = pos.offset.min(p.len());
        let idx = if o == 0 {
            0
        } else {
            p.span_index_at(o - 1).unwrap_or(0)
        };
        let Some(span) = p.spans.get(idx) else {
            return SpanAttrs::plain(p.mark.clone());
        };
        let mut props = (*span.props).clone();
        let mut link = None;
        if let Some(l) = &span.link {
            // Inside a link (same link on both sides) typing extends it; at its edges the
            // new text is plain and loses the Hyperlink character style.
            let after = if o > 0 && o < p.len() {
                p.span_index_at(o).and_then(|i| p.spans.get(i))
            } else {
                None
            };
            if after.is_some_and(|a| a.link.as_ref() == Some(l)) {
                link = Some(l.clone());
            } else if props
                .style
                .as_deref()
                .is_some_and(|s| self.is_style_named(s, &["hyperlink", "followedhyperlink"]))
            {
                props.style = None;
            }
        }
        // Right after a complex field's result (a HYPERLINK field, say): the new text is
        // outside the field and loses the Hyperlink character style (§4.1 rule 4).
        if o > 0
            && props
                .style
                .as_deref()
                .is_some_and(|s| self.is_style_named(s, &["hyperlink", "followedhyperlink"]))
            && p.markers
                .iter()
                .any(|m| m.offset == o && matches!(m.kind, aw_model::MarkerKind::FieldEnd))
        {
            props.style = None;
        }
        // After a footnote/endnote reference mark: drop its style and superscript.
        if o > 0 && p.text[..units::floor_char(&p.text, o as usize)].ends_with(CH_OBJECT) {
            let k = p.text[..units::floor_char(&p.text, o as usize)]
                .matches(CH_OBJECT)
                .count();
            if matches!(
                p.objects.get(k.wrapping_sub(1)),
                Some(InlineObject::FootnoteRef(_) | InlineObject::EndnoteRef(_))
            ) {
                if props.style.as_deref().is_some_and(|s| {
                    self.is_style_named(s, &["footnote reference", "endnote reference"])
                }) {
                    props.style = None;
                }
                if props.vert_align == Some(VertAlign::Superscript) {
                    props.vert_align = None;
                }
            }
        }
        drop_format_revision(&mut props);
        SpanAttrs {
            props: if props == *span.props {
                span.props.clone()
            } else {
                Arc::new(props)
            },
            link,
            rev: None,
        }
    }

    /// True when style `id` has one of the given (lower-case) names.
    pub(crate) fn is_style_named(&self, id: &str, names: &[&str]) -> bool {
        self.doc
            .styles
            .get(id)
            .is_some_and(|s| names.iter().any(|n| s.name.eq_ignore_ascii_case(n)))
    }

    /// Attributes for text typed at `pos`, including the pending format.
    pub(crate) fn typing_attrs(&self, pos: &DocPos) -> SpanAttrs {
        let mut a = self.inherited_attrs(pos);
        if let Some(p) = &self.st.pending {
            a.props = Arc::new(p.props.clone());
        }
        a
    }

    /// Attributes of the first character of the selection (typing over a selection).
    fn first_char_attrs(&self, start: &DocPos) -> SpanAttrs {
        let Some(p) = self.para_at(start) else {
            return SpanAttrs::plain(Arc::new(RunProps::default()));
        };
        if start.offset >= p.len() {
            return SpanAttrs::plain(p.mark.clone());
        }
        let span = p.span_index_at(start.offset).and_then(|i| p.spans.get(i));
        match span {
            Some(s) => {
                let mut props = (*s.props).clone();
                drop_format_revision(&mut props);
                if s.link.is_some()
                    && props.style.as_deref().is_some_and(|st| {
                        self.is_style_named(st, &["hyperlink", "followedhyperlink"])
                    })
                {
                    props.style = None;
                }
                SpanAttrs::plain(Arc::new(props))
            }
            None => SpanAttrs::plain(p.mark.clone()),
        }
    }

    /// Attributes for text replacing `start..end` when that range lies inside one link
    /// and is not the whole link: the replacement stays in the link with the link's
    /// formatting, as Word edits a hyperlink's result (typing at a caret inside a link
    /// extends it the same way). `None` otherwise.
    fn inner_link_attrs(&self, start: &DocPos, end: &DocPos) -> Option<SpanAttrs> {
        if start.story != end.story || start.path != end.path || end.offset <= start.offset {
            return None;
        }
        let (ls, le, link) = self.link_range_at(start)?;
        let inside = ls <= start.offset && end.offset <= le;
        if !inside || (ls == start.offset && le == end.offset) {
            return None;
        }
        let p = self.para_at(start)?;
        let span = p.span_index_at(start.offset).and_then(|i| p.spans.get(i))?;
        if span.link.as_deref() != Some(&*link) {
            return None;
        }
        let mut props = (*span.props).clone();
        drop_format_revision(&mut props);
        Some(SpanAttrs {
            props: Arc::new(props),
            link: Some(link),
            rev: None,
        })
    }

    // --- deletion primitives --------------------------------------------------------------

    /// Delete `start..end` (any two positions of one story, in either order). Returns the
    /// caret position afterwards. Ranges reaching into tables delete whole rows; ranges
    /// between two cells of one table clear those cells.
    pub(crate) fn delete_text_range(&mut self, a: &DocPos, b: &DocPos) -> DocPos {
        let (start, end) = if self.doc.cmp_pos(a, b).is_le() {
            (self.clamp_pos(a), self.clamp_pos(b))
        } else {
            (self.clamp_pos(b), self.clamp_pos(a))
        };
        let story = start.story;
        if start == end || end.story != story {
            return start;
        }
        // Comments wholly inside the range go with it; anchors of comments and
        // bookmarks reaching outside it stay (Word's rules, see `anchors`).
        let mut anchors = crate::anchors::range_anchors(self.story_of(story), &start, &end);
        self.thread_whole_comments(&mut anchors.contained_comments);
        if start.path == end.path {
            if let Some(p) = self.para_mut(story, &start.path) {
                ops::delete_text(p, start.offset, end.offset);
            }
            self.drop_comments(story, &anchors.contained_comments);
            self.drop_bookmarks(story, &anchors.contained_bookmarks);
            return start;
        }
        let k = common_container_len(&start.path, &end.path);
        let prefix: Vec<u32> = start.path.0[..k].to_vec();
        let si = start.path.0[k] as usize;
        let ei = end.path.0[k] as usize;
        let s_para = start.path.0.len() == k + 1;
        let e_para = end.path.0.len() == k + 1;
        if si == ei {
            if let Some(c) = cell_range_between(self.story_of(story), &start, &end) {
                self.clear_cells(&c);
                return self.cell_start(&c);
            }
            return start;
        }
        if si > ei {
            return start;
        }
        self.st.touched.push((story, start.path.clone()));
        let trimmed: Vec<&BlockPath> = [s_para.then_some(&start.path), e_para.then_some(&end.path)]
            .into_iter()
            .flatten()
            .collect();
        let orphans = crate::anchors::orphaned_markers(
            self.story_of(story),
            &start,
            &end,
            &anchors,
            &trimmed,
        );
        // Section breaks the deletion removes (top-level body paragraphs only): the
        // breaks of the paragraphs in between, and the start paragraph's when its mark
        // goes too.
        let merges = s_para && e_para;
        let removed_sections: Vec<SectionProps> = if story == StoryId::Body && k == 0 {
            let lo = if merges { si } else { si + 1 };
            (lo..ei)
                .filter_map(|i| self.doc.body.blocks.get(i))
                .filter_map(|b| b.as_paragraph())
                .filter_map(|p| p.props.section.as_deref().cloned())
                .collect()
        } else {
            Vec::new()
        };
        let explicit: Option<(usize, u32)>;
        let from_index: usize;
        {
            let Some(st) = self.doc.story_mut(story) else {
                return start;
            };
            let Some(mut blocks) = blocks_mut(st, &prefix) else {
                return start;
            };
            let mut end_removed = false;
            if e_para {
                if let Some(p) = blocks.paragraph_mut(ei) {
                    ops::repair(p);
                    ops::drop_inline_wrappers_within(p, 0, end.offset);
                    ops::delete_text(p, 0, end.offset);
                }
            } else if let Some(Block::Table(t)) = blocks.get_mut(ei) {
                let r = end.path.0[k + 1] as usize;
                ops::delete_rows(t, 0, r + 1);
                if t.rows.is_empty() {
                    blocks.remove(ei);
                    end_removed = true;
                }
            }
            blocks.drain(si + 1, ei);
            let mut start_removed = false;
            if s_para {
                if let Some(p) = blocks.paragraph_mut(si) {
                    ops::repair(p);
                    let len = p.len();
                    ops::drop_inline_wrappers_within(p, start.offset, len);
                    ops::delete_text(p, start.offset, len);
                }
            } else if let Some(Block::Table(t)) = blocks.get_mut(si) {
                let r = start.path.0[k + 1] as usize;
                let n = t.rows.len();
                ops::delete_rows(t, r, n);
                if t.rows.is_empty() {
                    blocks.remove(si);
                    start_removed = true;
                }
            }
            let mut pos: Option<(usize, u32)> = None;
            if s_para && e_para && !end_removed {
                // The start paragraph's mark is deleted with the range: a section break
                // it carried goes too (the merged text takes the following section's
                // properties, as in Word), and the end paragraph's mark survives.
                pos = Some(match ops::merge_deleting_mark(&mut blocks, si) {
                    Some((seam, _)) => (si, seam),
                    None => (si, start.offset),
                });
            } else if s_para {
                pos = Some((si, start.offset));
            }
            blocks.ensure_ends_with_paragraph();
            explicit = pos;
            from_index = if start_removed { si } else { si + 1 };
        }
        let target = match explicit {
            Some((i, o)) => DocPos::new(story, path_in(&prefix, i), o),
            None => {
                let path = ops::paragraph_from(self.story_of(story), &prefix, from_index)
                    .unwrap_or_else(|| start.path.clone());
                DocPos::new(story, path, 0)
            }
        };
        let target = self.clamp_pos(&target);
        if !removed_sections.is_empty() {
            self.keep_linked_headers(&removed_sections, target.path.top_index());
        }
        if !orphans.is_empty()
            && let Some(p) = self.para_mut(story, &target.path)
        {
            let piece = Piece {
                markers: orphans
                    .into_iter()
                    .map(|kind| aw_model::Marker { offset: 0, kind })
                    .collect(),
                ..Piece::default()
            };
            ops::insert_piece(p, target.offset, piece);
        }
        self.drop_comments(story, &anchors.contained_comments);
        self.drop_bookmarks(story, &anchors.contained_bookmarks);
        target
    }

    /// After section breaks were deleted, the section that now holds top-level block
    /// `top` keeps the headers and footers it showed: a header or footer type it linked
    /// to the previous section (no reference of its own) takes the reference of the
    /// nearest deleted section that had one. Word keeps linked headers the same way when
    /// a section break is deleted.
    fn keep_linked_headers(&mut self, removed: &[SectionProps], top: usize) {
        fn inherit<'a>(
            own: &mut Vec<HdrFtrRef>,
            removed: impl DoubleEndedIterator<Item = &'a Vec<HdrFtrRef>> + Clone,
            taken: &mut Vec<HdrFtrRef>,
        ) {
            for kind in [HdrFtrKind::Default, HdrFtrKind::First, HdrFtrKind::Even] {
                if own.iter().any(|r| r.kind == kind) {
                    continue;
                }
                if let Some(r) = removed
                    .clone()
                    .rev()
                    .find_map(|refs| refs.iter().find(|r| r.kind == kind))
                {
                    own.push(*r);
                    taken.push(*r);
                }
            }
        }
        let loc = self.section_loc(top);
        let Some(survivor) = self.section_props_mut(loc) else {
            return;
        };
        let (mut headers, mut footers) = (Vec::new(), Vec::new());
        inherit(
            &mut survivor.headers,
            removed.iter().map(|s| &s.headers),
            &mut headers,
        );
        inherit(
            &mut survivor.footers,
            removed.iter().map(|s| &s.footers),
            &mut footers,
        );
        self.st
            .linked_hf
            .extend(headers.into_iter().map(|r| (false, r)));
        self.st
            .linked_hf
            .extend(footers.into_iter().map(|r| (true, r)));
    }

    /// A comment thread is deleted as a whole: a reply goes with its parent, and a reply
    /// whose anchor lay in the deleted text stays while its parent stays (Word keeps a
    /// reply with its thread, wherever its own mark was).
    fn thread_whole_comments(&self, contained: &mut std::collections::BTreeSet<i64>) {
        self.thread_comments(contained, true);
    }

    /// Drop replies whose thread's first comment is not in `contained` (they stay with
    /// their parent); with `add_replies`, add every reply of the threads that remain.
    /// A copy or cut carries what a deletion of the same text removes, so a cut never
    /// leaves a reply behind *and* pastes a copy of it.
    pub(crate) fn thread_comments(
        &self,
        contained: &mut std::collections::BTreeSet<i64>,
        add_replies: bool,
    ) {
        if contained.is_empty() {
            return;
        }
        let parents = aw_docx::package::comment_parents(&self.doc);
        if parents.is_empty() {
            return;
        }
        let root = |mut id: i64| {
            for _ in 0..16 {
                match parents.get(&id) {
                    Some(&p) => id = p,
                    None => break,
                }
            }
            id
        };
        let roots: std::collections::BTreeSet<i64> = contained
            .iter()
            .copied()
            .filter(|id| !parents.contains_key(id))
            .collect();
        contained.retain(|&id| roots.contains(&root(id)));
        if add_replies {
            contained.extend(
                parents
                    .keys()
                    .copied()
                    .filter(|&id| roots.contains(&root(id))),
            );
        }
    }

    /// AutoFormat "Border lines": the caret ends a paragraph that holds only three or
    /// more of one of `-`, `_`, `=`, `*`, `~`, `#`. Returns where, and the border Word
    /// draws for it.
    fn border_line_trigger(&self) -> Option<(StoryId, BlockPath, aw_model::Border)> {
        if !self.autocorrect.border_lines || !self.sel.is_caret() {
            return None;
        }
        let pos = &self.sel.focus;
        let p = self.para_at(pos)?;
        if pos.offset != p.len() || p.text.chars().count() < 3 || !p.objects.is_empty() {
            return None;
        }
        let first = p.text.chars().next()?;
        if !p.text.chars().all(|c| c == first) {
            return None;
        }
        let (style, size) = match first {
            '-' => ("single", 6),
            '_' => ("single", 12),
            '=' => ("double", 6),
            '*' => ("dotted", 18),
            '~' => ("wave", 6),
            '#' => ("thinThickThinSmallGap", 18),
            _ => return None,
        };
        Some((
            pos.story,
            pos.path.clone(),
            aw_model::Border {
                style: style.into(),
                size,
                space: 1,
                color: aw_model::ColorRef::AUTO,
            },
        ))
    }

    /// Replace the typed characters at `path` by a bottom border (one "AutoFormat" undo
    /// step after the paragraph break, as in Word: Undo brings the characters back).
    fn apply_border_line(&mut self, story: StoryId, path: &BlockPath, border: aw_model::Border) {
        let Some(text) = self.para_mut(story, path).map(|p| p.text.clone()) else {
            return;
        };
        let first = text.chars().next();
        if text.chars().count() < 3 || !text.chars().all(|c| Some(c) == first) {
            return;
        }
        let caret = self.sel.clone();
        self.command("AutoFormat", |ed| {
            if let Some(p) = ed.para_mut(story, path) {
                let len = p.len();
                ops::delete_text(p, 0, len);
                let borders = p.props.borders.get_or_insert_with(Default::default);
                borders.bottom = Some(border);
            }
            ed.sel = caret;
        });
    }

    /// Remove bookmarks whose whole range was deleted (Word deletes such a bookmark; a
    /// cut carries it to the clipboard).
    fn drop_bookmarks(&mut self, story: StoryId, ids: &std::collections::BTreeSet<i64>) {
        if ids.is_empty() {
            return;
        }
        if let Some(st) = self.doc.story_mut(story) {
            crate::anchors::remove_bookmarks(st, ids);
        }
    }

    /// Remove the anchors of comments whose text was deleted (Word deletes the comment
    /// with it; the comment body is left unreferenced, and a paste of the cut text
    /// anchors it again).
    fn drop_comments(&mut self, story: StoryId, ids: &std::collections::BTreeSet<i64>) {
        if ids.is_empty() {
            return;
        }
        if let Some(st) = self.doc.story_mut(story) {
            crate::anchors::remove_comments(st, ids);
        }
        let mut deleted = aw_docx::package::deleted_comments(&self.doc);
        deleted.extend(ids.iter().copied());
        aw_docx::package::set_deleted_comments(&mut self.doc, &deleted);
    }

    /// Smart cut: after a deletion, collapse a double space at the caret and remove a
    /// space left before punctuation.
    fn smart_seam(&mut self, pos: &DocPos) -> DocPos {
        if !self.options.smart_cut_paste {
            return pos.clone();
        }
        let Some(p) = self.para_at(pos) else {
            return pos.clone();
        };
        let o = pos.offset as usize;
        let before = p.text[..units::floor_char(&p.text, o)].chars().next_back();
        let after = p.text[units::floor_char(&p.text, o)..].chars().next();
        match (before, after) {
            (Some(' '), Some(' ')) => {
                if let Some(p) = self.para_mut(pos.story, &pos.path) {
                    ops::delete_text(p, pos.offset, pos.offset + 1);
                }
                pos.clone()
            }
            (Some(' '), Some('.' | ',' | ';' | ':' | '!' | '?')) => {
                if let Some(p) = self.para_mut(pos.story, &pos.path) {
                    ops::delete_text(p, pos.offset - 1, pos.offset);
                }
                pos.with_offset(pos.offset - 1)
            }
            _ => pos.clone(),
        }
    }

    /// Delete the selection (no undo record). Returns the attributes of its first
    /// character; the selection becomes a caret at the deletion point.
    pub(crate) fn delete_selection_raw(&mut self, smart: bool) -> Option<SpanAttrs> {
        if let Some(c) = self.sel.cells.clone() {
            let attrs = self.first_char_attrs(&self.cell_start(&c));
            self.clear_cells(&c);
            let pos = self.cell_start(&c);
            self.sel = Selection::caret(pos);
            return Some(attrs);
        }
        if self.sel.is_caret() {
            return None;
        }
        let (start, end) = self.range();
        let attrs = self
            .inner_link_attrs(&start, &end)
            .unwrap_or_else(|| self.first_char_attrs(&start));
        let pos = self.delete_text_range(&start, &end);
        let pos = if smart { self.smart_seam(&pos) } else { pos };
        self.sel = Selection::caret(pos);
        Some(attrs)
    }

    /// Insert text that may contain '\n' (paragraph breaks: the following lines become
    /// paragraphs with the current paragraph's style and `pPr`). Returns the end.
    pub(crate) fn insert_plain(&mut self, pos: &DocPos, text: &str, attrs: &SpanAttrs) -> DocPos {
        let mut cur = self.clamp_pos(pos);
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                let story = cur.story;
                let next = self
                    .doc
                    .story_mut(story)
                    .and_then(|st| ops::split_paragraph(st, &cur.path, cur.offset));
                match next {
                    Some(np) => {
                        self.st.touched.push((story, np.clone()));
                        cur = DocPos::new(story, np, 0);
                    }
                    None => break,
                }
            }
            if !line.is_empty()
                && let Some(p) = self.para_mut(cur.story, &cur.path)
            {
                let end = ops::insert_text(p, cur.offset, line, attrs);
                cur = cur.with_offset(end);
            }
        }
        cur
    }

    // --- typing -----------------------------------------------------------------------------

    pub(crate) fn type_text_impl(&mut self, text: &str) {
        let text = sanitize_typed(text);
        let mut seg = String::new();
        for c in text.chars() {
            if c == '\n' {
                if !seg.is_empty() {
                    self.type_segment(&seg);
                    seg.clear();
                }
                self.insert_break_impl(BreakKind::Paragraph);
                continue;
            }
            seg.push(c);
            if is_delimiter(c) {
                self.type_segment(&seg);
                seg.clear();
                self.after_delimiter(c);
            }
        }
        if !seg.is_empty() {
            self.type_segment(&seg);
        }
    }

    /// Insert typed text at the caret (replacing the selection) as part of the open
    /// Typing record, or a new one.
    pub(crate) fn type_segment(&mut self, s: &str) {
        self.sanitize_selection();
        let merge = self.sel.is_caret() && self.can_merge(RecKind::Typing);
        let before = self.doc.clone();
        let sel_before = self.sel.clone();
        if !merge {
            self.st.history.close();
            self.st.last_typed.clear();
        }
        let replaced = self.delete_selection_raw(false);
        let at_caret = replaced.is_none();
        let pos = self.sel.focus.clone();
        let attrs = match replaced {
            Some(a) => a,
            None => self.typing_attrs(&pos),
        };
        self.st.pending = None;
        let end = match self.para_mut(pos.story, &pos.path) {
            Some(p) if at_caret => ops::insert_text_before_fields(p, pos.offset, s, &attrs),
            Some(p) => ops::insert_text(p, pos.offset, s, &attrs),
            None => return,
        };
        self.sel = Selection::caret(pos.with_offset(end));
        self.st.goal_x = None;
        if merge {
            self.merge_commit(&before, s);
        } else {
            self.commit(
                "Typing",
                RecKind::Typing,
                before,
                sel_before,
                true,
                Some(pos),
            );
        }
        self.st.last_typed.push_str(s);
        self.st.last_cmd = Some(RepeatCmd::Typing);
    }

    pub(crate) fn insert_text_impl(&mut self, text: &str) {
        let text = sanitize_inserted(text);
        if text.is_empty() {
            return;
        }
        self.command("Typing", |ed| {
            let replaced = ed.delete_selection_raw(false);
            let pos = ed.sel.focus.clone();
            let attrs = replaced.unwrap_or_else(|| ed.typing_attrs(&pos));
            ed.st.pending = None;
            let end = ed.insert_plain(&pos, &text, &attrs);
            ed.sel = Selection::caret(end);
        });
        self.st.last_typed = text;
        self.st.last_cmd = Some(RepeatCmd::Typing);
    }

    // --- breaks -----------------------------------------------------------------------------

    pub(crate) fn insert_break_impl(&mut self, kind: BreakKind) {
        self.sanitize_selection();
        // Page, column and section breaks exist only in the main text: Word ignores
        // them in headers, footers and notes.
        let body_only = !matches!(kind, BreakKind::Paragraph | BreakKind::Line);
        if body_only && self.sel.focus.story != StoryId::Body {
            return;
        }
        match kind {
            BreakKind::Paragraph => {
                let border = self.border_line_trigger();
                if self.sel.is_caret() {
                    self.after_delimiter('\n');
                }
                self.repeatable("Typing", RepeatCmd::Break(kind), |ed| ed.enter());
                if let Some((story, path, border)) = border {
                    self.apply_border_line(story, &path, border);
                }
            }
            BreakKind::Line => {
                self.repeatable("Typing", RepeatCmd::Break(kind), |ed| {
                    ed.insert_char_here(CH_LINE_BREAK);
                });
            }
            BreakKind::Page => {
                self.repeatable("Page Break", RepeatCmd::Break(kind), |ed| {
                    let pos = ed.insert_char_here(CH_PAGE_BREAK);
                    if let Some(np) = ed
                        .doc
                        .story_mut(pos.story)
                        .and_then(|st| ops::split_paragraph(st, &pos.path, pos.offset))
                    {
                        ed.sel = Selection::caret(DocPos::new(pos.story, np, 0));
                    }
                });
            }
            BreakKind::Column => {
                self.repeatable("Column Break", RepeatCmd::Break(kind), |ed| {
                    if ed.sel.focus.path.table_path().is_some() && ed.sel.is_caret() {
                        ed.split_table_here();
                    } else {
                        ed.insert_char_here(CH_COLUMN_BREAK);
                    }
                });
            }
            BreakKind::SectionNextPage | BreakKind::SectionContinuous => {
                let start = if kind == BreakKind::SectionNextPage {
                    aw_model::SectionStart::NextPage
                } else {
                    aw_model::SectionStart::Continuous
                };
                self.repeatable("Section Break", RepeatCmd::Break(kind), |ed| {
                    ed.insert_section_break(start)
                });
            }
        }
    }

    /// Replace the selection with one special character; returns the caret after it.
    fn insert_char_here(&mut self, c: char) -> DocPos {
        let replaced = self.delete_selection_raw(false);
        let at_caret = replaced.is_none();
        let pos = self.sel.focus.clone();
        let attrs = replaced.unwrap_or_else(|| self.typing_attrs(&pos));
        self.st.pending = None;
        let text = c.to_string();
        let end = match self.para_mut(pos.story, &pos.path) {
            Some(p) if at_caret => ops::insert_text_before_fields(p, pos.offset, &text, &attrs),
            Some(p) => ops::insert_text(p, pos.offset, &text, &attrs),
            None => pos.offset,
        };
        let end = pos.with_offset(end);
        self.sel = Selection::caret(end.clone());
        end
    }

    /// Enter (§5.1).
    fn enter(&mut self) {
        self.delete_selection_raw(false);
        self.st.pending = None;
        let pos = self.sel.focus.clone();
        let story = pos.story;
        let Some(p) = self.para_at(&pos).cloned() else {
            return;
        };
        if p.is_empty() && self.list_numbering(story, &pos.path).is_some() {
            self.end_list_at(story, &pos.path);
            return;
        }
        if pos.offset == 0 && self.table_at_story_start(&pos) {
            let table_idx = pos.path.top_index();
            if let Some(mut blocks) = self.doc.story_mut(story).and_then(|st| blocks_mut(st, &[])) {
                blocks.insert(table_idx, Block::Paragraph(Paragraph::default()));
            }
            self.sel = Selection::caret(DocPos::new(story, BlockPath::top(table_idx), 0));
            return;
        }
        let prefix = container_of(&pos.path).to_vec();
        let i = pos.path.last();
        let len = p.len();
        if pos.offset == 0 && len > 0 {
            // Empty paragraph before, same style and pPr; the caret stays on the text.
            let mut props = p.props.clone();
            props.section = None;
            let mut np = Paragraph::new(props);
            np.mark = p.props_for_insert(0);
            // A text file's new line ends as the one it was made from.
            np.line_end = p.line_end;
            if let Some(mut blocks) = self
                .doc
                .story_mut(story)
                .and_then(|st| blocks_mut(st, &prefix))
            {
                blocks.insert(i, Block::Paragraph(np));
            }
            self.sel = Selection::caret(DocPos::new(story, path_in(&prefix, i + 1), 0));
            return;
        }
        if pos.offset >= len {
            let caret_props = self.typing_attrs(&pos).props;
            let style_id = p
                .props
                .style
                .clone()
                .or_else(|| self.doc.styles.normal_id().map(str::to_owned));
            let next = style_id
                .as_deref()
                .and_then(|id| self.doc.styles.get(id))
                .and_then(|s| s.next.clone())
                .filter(|n| self.doc.styles.get(n).is_some());
            let mut np = match next {
                Some(next) if Some(&next) != style_id.as_ref() => {
                    let normal = self.doc.styles.normal_id().map(str::to_owned);
                    Paragraph::new(ParaProps {
                        style: (Some(&next) != normal.as_ref()).then_some(next),
                        ..ParaProps::default()
                    })
                }
                _ => {
                    let mut props = p.props.clone();
                    props.section = None;
                    let mut np = Paragraph::new(props);
                    np.mark = caret_props;
                    np
                }
            };
            // A text file's new line ends as the one it was made from.
            np.line_end = p.line_end;
            if let Some(mut blocks) = self
                .doc
                .story_mut(story)
                .and_then(|st| blocks_mut(st, &prefix))
            {
                if let Some(cur) = blocks.paragraph_mut(i) {
                    np.props.section = cur.props.section.take();
                }
                blocks.insert(i + 1, Block::Paragraph(np));
            }
            self.st.touched.push((story, path_in(&prefix, i + 1)));
            self.sel = Selection::caret(DocPos::new(story, path_in(&prefix, i + 1), 0));
            return;
        }
        if let Some(np) = self
            .doc
            .story_mut(story)
            .and_then(|st| ops::split_paragraph(st, &pos.path, pos.offset))
        {
            self.st.touched.push((story, np.clone()));
            self.sel = Selection::caret(DocPos::new(story, np, 0));
        }
    }

    /// The caret is in the first cell of a table that starts the story or follows a
    /// section-break paragraph (Enter there inserts a paragraph before the table).
    fn table_at_story_start(&self, pos: &DocPos) -> bool {
        let v = &pos.path.0;
        if v.len() < 4 || v[1] != 0 || v[2] != 0 {
            return false;
        }
        let first = crate::tree::cell_first_paragraph(
            self.story_of(pos.story),
            &BlockPath::top(v[0] as usize),
            0,
            0,
        );
        if first.as_ref() != Some(&pos.path) {
            return false;
        }
        let t = v[0] as usize;
        t == 0
            || self
                .story_of(pos.story)
                .paragraph(&BlockPath::top(t - 1))
                .is_some_and(|p| p.props.section.is_some())
    }

    // --- delete -----------------------------------------------------------------------------

    pub(crate) fn delete_impl(&mut self, kind: DeleteKind) {
        self.sanitize_selection();
        if self.sel.cells.is_some() {
            let backward = matches!(kind, DeleteKind::Backward | DeleteKind::WordBackward);
            self.delete_cells(backward);
            self.st.last_cmd = Some(RepeatCmd::Delete(kind));
            return;
        }
        if !self.sel.is_caret() {
            self.repeatable("Clear", RepeatCmd::Delete(kind), |ed| {
                ed.delete_selection_raw(true);
            });
            return;
        }
        let pos = self.sel.focus.clone();
        let len = self.para_at(&pos).map_or(0, Paragraph::len);
        let range = match kind {
            DeleteKind::Backward => match self.grapheme_before(&pos) {
                Some(r) => r,
                None => return self.backspace_at_start(),
            },
            DeleteKind::WordBackward => match units::prev_unit_start(
                &self.para_at(&pos).map_or(String::new(), |p| p.text.clone()),
                pos.offset as usize,
            ) {
                Some(s) if pos.offset > 0 => s as u32..pos.offset,
                _ => return self.backspace_at_start(),
            },
            DeleteKind::Forward => match self.grapheme_after(&pos) {
                Some(r) => r,
                None => return self.delete_at_end(),
            },
            DeleteKind::WordForward => {
                if pos.offset >= len {
                    return self.delete_at_end();
                }
                let text = self.para_at(&pos).map_or(String::new(), |p| p.text.clone());
                match units::next_unit_start(&text, pos.offset as usize) {
                    Some(e) => pos.offset..e as u32,
                    None => return self.delete_at_end(),
                }
            }
        };
        let backward = matches!(kind, DeleteKind::Backward | DeleteKind::WordBackward);
        // Backspace over characters typed in the open Typing record is absorbed by it.
        let absorb = backward && self.can_merge(RecKind::Typing) && {
            let start = self.open_record().and_then(|r| r.typing_start.clone());
            start.is_some_and(|s| {
                s.story == pos.story && s.path == pos.path && range.start >= s.offset
            })
        };
        let rec_kind = if absorb {
            RecKind::Typing
        } else if backward {
            RecKind::DeleteBack
        } else {
            RecKind::DeleteFwd
        };
        let merge = absorb || self.can_merge(rec_kind);
        let before = self.doc.clone();
        let sel_before = self.sel.clone();
        if !merge {
            self.st.history.close();
        }
        if let Some(p) = self.para_mut(pos.story, &pos.path) {
            ops::delete_text(p, range.start, range.end);
        }
        self.sel = Selection::caret(pos.with_offset(range.start));
        self.st.pending = None;
        self.st.goal_x = None;
        if merge {
            self.merge_commit(&before, "");
            if absorb {
                let removed = range.end - range.start;
                let mut n = 0u32;
                while n < removed {
                    match self.st.last_typed.pop() {
                        Some(c) => n += c.len_utf8() as u32,
                        None => break,
                    }
                }
            }
        } else {
            self.commit("Typing", rec_kind, before, sel_before, true, None);
            self.st.last_cmd = Some(RepeatCmd::Delete(kind));
        }
    }

    /// Backspace at the start of a paragraph (§5.2, §6.5).
    fn backspace_at_start(&mut self) {
        self.command("Typing", |ed| {
            let pos = ed.sel.focus.clone();
            let story = pos.story;
            if ed.list_numbering(story, &pos.path).is_some() {
                ed.remove_number_at(story, &pos.path);
                return;
            }
            if ed.autocorrect.tabs_set_indent && ed.backspace_indent(story, &pos.path) {
                return;
            }
            let prefix = container_of(&pos.path).to_vec();
            let i = pos.path.last();
            if i == 0 {
                return;
            }
            let st = ed.story_of(story);
            let prev_is_para = st.paragraph(&path_in(&prefix, i - 1)).is_some();
            if prev_is_para {
                let mut seam = None;
                if let Some(mut blocks) = ed
                    .doc
                    .story_mut(story)
                    .and_then(|st| blocks_mut(st, &prefix))
                {
                    seam = ops::merge_with_next(&mut blocks, i - 1);
                }
                if let Some((seam, _)) = seam {
                    ed.st.touched.push((story, path_in(&prefix, i - 1)));
                    ed.sel = Selection::caret(DocPos::new(story, path_in(&prefix, i - 1), seam));
                }
                return;
            }
            // After a table: an empty paragraph that is not the container's last goes.
            // (A paragraph carrying a section break is kept: the break mark survives.)
            let cur_empty = ed
                .para_at(&pos)
                .is_some_and(|p| p.is_empty() && p.props.section.is_none());
            let count = crate::tree::container_len(ed.story_of(story), &prefix).unwrap_or(0);
            let is_table_before = matches!(
                crate::tree::container_block(ed.story_of(story), &prefix, i - 1),
                Some(Block::Table(_))
            );
            if is_table_before && cur_empty && i + 1 < count {
                // The caret moves back to the end of the table's last cell.
                let prev = ed.story_of(story).prev_paragraph(&pos.path);
                if let Some(mut blocks) = ed
                    .doc
                    .story_mut(story)
                    .and_then(|st| blocks_mut(st, &prefix))
                {
                    blocks.remove(i);
                }
                if let Some(t) = prev {
                    let len = ed.story_of(story).paragraph(&t).map_or(0, Paragraph::len);
                    ed.sel = Selection::caret(DocPos::new(story, t, len));
                }
            }
        });
    }

    /// Backspace at the start of an indented paragraph removes the first-line indent,
    /// then steps a direct left indent back by 0.5" per press, down to the margin
    /// (option "Set left- and first-indent with tabs and backspaces", §5.2). Returns
    /// true when it did something.
    fn backspace_indent(&mut self, story: StoryId, path: &BlockPath) -> bool {
        let Some(p) = self.doc.paragraph(story, path) else {
            return false;
        };
        let ts = self.table_style_at(story, path);
        let resolved = self.doc.resolve_para(&p.props, ts.as_deref());
        if resolved.ind_first > 0 {
            if let Some(p) = self.para_mut(story, path) {
                p.props.ind_first_line = Some(0);
                p.props.ind_hanging = None;
            }
            return true;
        }
        if let Some(left) = p.props.ind_left.filter(|&l| l > 0) {
            // One 0.5" step back (Tab-indented text), down to the margin.
            let mut probe = p.props.clone();
            probe.ind_left = None;
            let style_left = self.doc.resolve_para(&probe, ts.as_deref()).ind_left;
            let new = prev_indent_stop(left, 720);
            if let Some(p) = self.para_mut(story, path) {
                p.props.ind_left = if new > 0 {
                    Some(new)
                } else {
                    (style_left != 0).then_some(0)
                };
            }
            return true;
        }
        false
    }

    /// Delete at the end of a paragraph (§5.2).
    fn delete_at_end(&mut self) {
        self.command("Typing", |ed| {
            let pos = ed.sel.focus.clone();
            let story = pos.story;
            let prefix = container_of(&pos.path).to_vec();
            let i = pos.path.last();
            let st = ed.story_of(story);
            let next = path_in(&prefix, i + 1);
            if st.paragraph(&next).is_some() {
                let mut seam = None;
                if let Some(mut blocks) = ed
                    .doc
                    .story_mut(story)
                    .and_then(|st| blocks_mut(st, &prefix))
                {
                    seam = ops::merge_with_next(&mut blocks, i);
                }
                if let Some((seam, _)) = seam {
                    ed.st.touched.push((story, pos.path.clone()));
                    ed.sel = Selection::caret(pos.with_offset(seam));
                }
                return;
            }
            let next_is_table = matches!(st.block(&next), Some(Block::Table(_)));
            let removable = ed
                .para_at(&pos)
                .is_some_and(|p| p.is_empty() && p.props.section.is_none());
            if next_is_table && removable {
                if let Some(mut blocks) = ed
                    .doc
                    .story_mut(story)
                    .and_then(|st| blocks_mut(st, &prefix))
                {
                    blocks.remove(i);
                }
                if let Some(t) = ops::paragraph_from(ed.story_of(story), &prefix, i) {
                    ed.sel = Selection::caret(DocPos::new(story, t, 0));
                }
            }
        });
    }

    // --- tab --------------------------------------------------------------------------------

    pub(crate) fn tab_impl(&mut self, shift: bool) {
        self.sanitize_selection();
        // Lists: Tab/Shift+Tab at the start of an item (or with whole items selected)
        // change the level.
        let paras = self.selected_paragraphs();
        let multi = paras.len() > 1;
        let pos = self.sel.focus.clone();
        let (start, end) = self.range();
        let whole_item = !self.sel.is_caret()
            && start.path == end.path
            && start.offset == 0
            && self.para_at(&end).is_some_and(|p| end.offset >= p.len());
        let at_item_start = self.sel.is_caret() && pos.offset == 0;
        let lists: Vec<BlockPath> = paras
            .iter()
            .filter(|p| self.list_numbering(pos.story, p).is_some())
            .cloned()
            .collect();
        if !lists.is_empty() && self.sel.cells.is_none() && (multi || whole_item || at_item_start) {
            let delta: i32 = if shift { -1 } else { 1 };
            self.command("Change List Level", |ed| {
                ed.shift_levels(pos.story, &lists, delta)
            });
            return;
        }
        if self.table_tab(shift) {
            return;
        }
        if self.sel.is_caret() && pos.offset == 0 && self.autocorrect.tabs_set_indent {
            let non_empty = self.para_at(&pos).is_some_and(|p| !p.is_empty());
            if non_empty && self.tab_indent(pos.story, &pos.path, shift) {
                return;
            }
        }
        if shift {
            return;
        }
        self.type_text_impl("\t");
    }

    /// Tab / Shift+Tab at the start of a non-list paragraph: first-line indent, then
    /// left indent in 0.5" steps. Returns true when something changed.
    fn tab_indent(&mut self, story: StoryId, path: &BlockPath, shift: bool) -> bool {
        let Some(p) = self.doc.paragraph(story, path) else {
            return false;
        };
        let ts = self.table_style_at(story, path);
        let r = self.doc.resolve_para(&p.props, ts.as_deref());
        let step = 720;
        let rev = self.st.revision;
        if !shift {
            self.command("Increase Indent", |ed| {
                if let Some(p) = ed.para_mut(story, path) {
                    if r.ind_first < step && r.ind_first >= 0 {
                        p.props.ind_first_line = Some(step);
                        p.props.ind_hanging = None;
                    } else {
                        p.props.ind_left = Some(next_indent_stop(r.ind_left, step));
                    }
                }
            });
        } else {
            if r.ind_left <= 0 && r.ind_first <= 0 {
                return false;
            }
            self.command("Decrease Indent", |ed| {
                if let Some(p) = ed.para_mut(story, path) {
                    if r.ind_left > 0 {
                        p.props.ind_left = Some(prev_indent_stop(r.ind_left, step));
                    } else {
                        p.props.ind_first_line = Some(0);
                        p.props.ind_hanging = None;
                    }
                }
            });
        }
        self.st.revision != rev
    }

    /// Insert one inline object at the caret (replacing the selection); the caret ends
    /// after it. Returns the object's position.
    pub(crate) fn insert_object_here(&mut self, obj: InlineObject) -> DocPos {
        let replaced = self.delete_selection_raw(false);
        let pos = self.sel.focus.clone();
        let attrs = replaced.unwrap_or_else(|| self.typing_attrs(&pos));
        self.st.pending = None;
        if let Some(p) = self.para_mut(pos.story, &pos.path) {
            ops::insert_piece(p, pos.offset, Piece::object(obj, &attrs));
            self.sel = Selection::caret(pos.with_offset(pos.offset + CH_OBJECT.len_utf8() as u32));
        }
        pos
    }
}
