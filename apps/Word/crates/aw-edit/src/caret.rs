//! Positions, caret movement and selection (research/editing-behaviours.md §1–§3).

use std::ops::Range;

use aw_layout::{HitScope, LayoutDoc, LineBox, LineIdx};
use aw_model::{
    Affinity, Block, BlockPath, CellRange, DocPos, Paragraph, RevisionKind, Selection, Story,
    StoryId,
};

use crate::tree::{
    cell_at_grid, cell_first_paragraph, cell_last_paragraph, cell_paragraph_paths,
    common_container_len, container_of, grid_cols, path_in, row_grid, table_at,
};
use crate::units::{self, floor_grapheme, next_grapheme, prev_grapheme};
use crate::{Editor, Move, SelectUnit};

/// Paragraphs per PageUp/PageDown when no layout is available.
const HEADLESS_PAGE_PARAGRAPHS: usize = 10;

impl Editor {
    // --- validation ---------------------------------------------------------------------

    /// The story a position refers to (Body when the story does not exist).
    pub(crate) fn story_of(&self, id: StoryId) -> &Story {
        self.doc.story(id).unwrap_or(&self.doc.body)
    }

    /// Clamp a position to the nearest valid caret position: existing story and
    /// paragraph, offset within the text on a grapheme boundary.
    pub(crate) fn clamp_pos(&self, pos: &DocPos) -> DocPos {
        let story_id = if self.doc.story(pos.story).is_some() {
            pos.story
        } else {
            StoryId::Body
        };
        let story = self.story_of(story_id);
        let path = if story.paragraph(&pos.path).is_some() {
            pos.path.clone()
        } else {
            nearest_paragraph(story, &pos.path)
        };
        let offset = story
            .paragraph(&path)
            .map_or(0, |p| floor_grapheme(&p.text, pos.offset as usize) as u32);
        DocPos::new(story_id, path, offset)
    }

    /// The selection made valid (both ends in one story, valid cell range) without
    /// changing the editor.
    pub(crate) fn clamped_sel(&self) -> Selection {
        let focus = self.clamp_pos(&self.sel.focus);
        let anchor = self.clamp_pos(&self.sel.anchor);
        let anchor = if anchor.story == focus.story {
            anchor
        } else {
            focus.clone()
        };
        let story = self.story_of(focus.story);
        let cells = match &self.sel.cells {
            Some(c)
                if c.story == focus.story
                    && table_at(story, &c.table).is_some_and(|t| {
                        c.first_row <= c.last_row
                            && c.last_row < t.rows.len()
                            && c.first_col <= c.last_col
                    }) =>
            {
                // Columns beyond the table's grid (an app-set range) are clamped so
                // every table command sees grid columns that exist.
                let max_col = table_at(story, &c.table).map_or(0, |t| grid_cols(t) - 1);
                let mut c = c.clone();
                c.last_col = c.last_col.min(max_col);
                c.first_col = c.first_col.min(c.last_col);
                Some(c)
            }
            Some(_) => cell_range_between(story, &anchor, &focus),
            None => None,
        };
        Selection {
            anchor,
            focus,
            affinity: self.sel.affinity,
            cells,
        }
    }

    /// Make the selection valid (both ends in one story, valid cell range).
    pub(crate) fn sanitize_selection(&mut self) {
        self.sel = self.clamped_sel();
    }

    /// Recompute `sel.cells` from anchor and focus: a range of whole cells when the two
    /// ends are in different cells of the same table.
    pub(crate) fn update_cells(&mut self) {
        self.sel.cells = cell_range_between(
            self.story_of(self.sel.focus.story),
            &self.sel.anchor,
            &self.sel.focus,
        );
    }

    /// Ordered selection ends.
    pub(crate) fn range(&self) -> (DocPos, DocPos) {
        self.doc.ordered(&self.sel)
    }

    /// The paragraph at a (valid) position.
    pub(crate) fn para_at(&self, pos: &DocPos) -> Option<&Paragraph> {
        self.doc.paragraph(pos.story, &pos.path)
    }

    /// Table style id of the table enclosing `path`, if any.
    pub(crate) fn table_style_at(&self, story: StoryId, path: &BlockPath) -> Option<String> {
        let tp = path.table_path()?;
        table_at(self.story_of(story), &tp)?.props.style.clone()
    }

    /// The table-style regions (header row, bands ...) of the cell enclosing `path`.
    pub(crate) fn cell_conds_at(&self, story: StoryId, path: &BlockPath) -> aw_model::CondSet {
        let (Some(tp), Some((row, cell))) = (path.table_path(), path.cell()) else {
            return aw_model::CondSet::default();
        };
        table_at(self.story_of(story), &tp)
            .map(|t| self.doc.table_cell_conds(t, row, cell))
            .unwrap_or_default()
    }

    /// Ranges of text the caret skips: hidden text (unless shown) and deleted revisions.
    pub(crate) fn hidden_ranges(&self, story: StoryId, path: &BlockPath) -> Vec<Range<u32>> {
        let Some(p) = self.doc.paragraph(story, path) else {
            return Vec::new();
        };
        let table_style = self.table_style_at(story, path);
        // Resolving every span is only needed when some style can hide text.
        let styles_hide = self.doc.styles.default_run.hidden == Some(true)
            || self
                .doc
                .styles
                .styles
                .iter()
                .any(|s| s.run.hidden == Some(true));
        let mut out: Vec<Range<u32>> = Vec::new();
        for (r, span) in p.spans_with_ranges() {
            let deleted = span
                .rev
                .as_ref()
                .is_some_and(|rv| rv.kind == RevisionKind::Delete);
            let hidden = !self.options.show_hidden_text
                && (span.props.hidden == Some(true)
                    || (span.props.hidden.is_none()
                        && styles_hide
                        && self
                            .doc
                            .resolve_run(
                                p.props.style.as_deref(),
                                &span.props,
                                table_style.as_deref(),
                            )
                            .hidden));
            if deleted || hidden {
                match out.last_mut() {
                    Some(last) if last.end == r.start => last.end = r.end,
                    _ => out.push(r),
                }
            }
        }
        out
    }

    /// Start / end positions of a story.
    pub(crate) fn story_start(&self, story: StoryId) -> DocPos {
        let s = self.story_of(story);
        DocPos::new(
            story,
            s.first_paragraph().unwrap_or_else(|| BlockPath::top(0)),
            0,
        )
    }

    pub(crate) fn story_end(&self, story: StoryId) -> DocPos {
        let s = self.story_of(story);
        let path = s.last_paragraph().unwrap_or_else(|| BlockPath::top(0));
        let len = s.paragraph(&path).map_or(0, Paragraph::len);
        DocPos::new(story, path, len)
    }

    /// True when the selection was made by Select All or a paragraph selection and so
    /// includes the story's (or cell's) final paragraph mark.
    pub(crate) fn includes_final_mark(&self) -> bool {
        self.st.final_mark_sel.as_ref() == Some(&self.sel)
    }

    /// A position inside skipped (hidden or deleted) text moves to that text's start; the
    /// layout has caret stops there, the editor does not.
    pub(crate) fn out_of_hidden(&self, pos: &DocPos) -> DocPos {
        let hidden = self.hidden_ranges(pos.story, &pos.path);
        match hidden
            .iter()
            .find(|r| r.start < pos.offset && pos.offset < r.end)
        {
            Some(r) => pos.with_offset(r.start),
            None => pos.clone(),
        }
    }

    /// Selection changed by the user: pending format and typing merge end.
    pub(crate) fn caret_moved(&mut self) {
        self.st.pending = None;
        self.st.history.close();
    }

    // --- logical steps --------------------------------------------------------------------

    /// One visible grapheme to the right (crossing into the next paragraph).
    pub(crate) fn next_stop(&self, pos: &DocPos) -> Option<DocPos> {
        let p = self.para_at(pos)?;
        let hidden = self.hidden_ranges(pos.story, &pos.path);
        let mut o = pos.offset;
        while let Some(r) = hidden.iter().find(|r| r.start <= o && o < r.end) {
            o = r.end;
        }
        if o >= p.len() {
            let next = self.story_of(pos.story).next_paragraph(&pos.path)?;
            return Some(DocPos::new(pos.story, next, 0));
        }
        Some(pos.with_offset(next_grapheme(&p.text, o as usize) as u32))
    }

    /// One visible grapheme to the left (crossing into the previous paragraph).
    pub(crate) fn prev_stop(&self, pos: &DocPos) -> Option<DocPos> {
        let p = self.para_at(pos)?;
        let skip_back = |hidden: &[Range<u32>], mut o: u32| {
            while let Some(r) = hidden.iter().find(|r| r.start < o && o <= r.end) {
                o = r.start;
            }
            o
        };
        let hidden = self.hidden_ranges(pos.story, &pos.path);
        let o = skip_back(&hidden, pos.offset);
        if o == 0 {
            let prev = self.story_of(pos.story).prev_paragraph(&pos.path)?;
            let len = self
                .doc
                .paragraph(pos.story, &prev)
                .map_or(0, Paragraph::len);
            let hidden = self.hidden_ranges(pos.story, &prev);
            return Some(DocPos::new(pos.story, prev, skip_back(&hidden, len)));
        }
        let o = prev_grapheme(&p.text, o as usize) as u32;
        Some(pos.with_offset(skip_back(&hidden, o)))
    }

    /// The visible grapheme range before / after a caret (for Backspace / Delete).
    pub(crate) fn grapheme_before(&self, pos: &DocPos) -> Option<Range<u32>> {
        let p = self.para_at(pos)?;
        let hidden = self.hidden_ranges(pos.story, &pos.path);
        let mut o = pos.offset;
        while let Some(r) = hidden.iter().find(|r| r.start < o && o <= r.end) {
            o = r.start;
        }
        if o == 0 {
            return None;
        }
        Some(prev_grapheme(&p.text, o as usize) as u32..o)
    }

    pub(crate) fn grapheme_after(&self, pos: &DocPos) -> Option<Range<u32>> {
        let p = self.para_at(pos)?;
        let hidden = self.hidden_ranges(pos.story, &pos.path);
        let mut o = pos.offset;
        while let Some(r) = hidden.iter().find(|r| r.start <= o && o < r.end) {
            o = r.end;
        }
        if o >= p.len() {
            return None;
        }
        Some(o..next_grapheme(&p.text, o as usize) as u32)
    }

    /// Ctrl+Right target (§2.2 rule 4).
    pub(crate) fn word_right(&self, pos: &DocPos) -> Option<DocPos> {
        let p = self.para_at(pos)?;
        match units::next_unit_start(&p.text, pos.offset as usize) {
            Some(o) => Some(pos.with_offset(o as u32)),
            None => {
                let next = self.story_of(pos.story).next_paragraph(&pos.path)?;
                Some(DocPos::new(pos.story, next, 0))
            }
        }
    }

    /// Ctrl+Left target (§2.2 rule 5).
    pub(crate) fn word_left(&self, pos: &DocPos) -> Option<DocPos> {
        let p = self.para_at(pos)?;
        match units::prev_unit_start(&p.text, pos.offset as usize) {
            Some(o) => Some(pos.with_offset(o as u32)),
            None => {
                let prev = self.story_of(pos.story).prev_paragraph(&pos.path)?;
                let text = &self.doc.paragraph(pos.story, &prev)?.text;
                Some(DocPos::new(
                    pos.story,
                    prev.clone(),
                    units::last_unit_start(text) as u32,
                ))
            }
        }
    }

    // --- movement -------------------------------------------------------------------------

    pub(crate) fn move_caret_impl(&mut self, m: Move, extend: bool, layout: &LayoutDoc) {
        self.sanitize_selection();
        let vertical = matches!(m, Move::Up | Move::Down | Move::PageUp | Move::PageDown);
        let goal = if vertical { self.st.goal_x } else { None };
        self.caret_moved();
        let (start, end) = self.range();
        let collapsed = self.sel.is_caret();
        let focus = self.sel.focus.clone();
        let story = focus.story;
        let mut affinity = aw_model::Affinity::Downstream;
        let mut goal_out = None;
        let target: Option<DocPos> = match m {
            Move::Left if !extend && !collapsed => Some(start.clone()),
            Move::Right if !extend && !collapsed => Some(end.clone()),
            Move::Left => self.prev_stop(&focus).or(Some(focus.clone())),
            Move::Right => self.next_stop(&focus).or(Some(focus.clone())),
            Move::WordLeft => {
                let from = if extend || collapsed {
                    focus.clone()
                } else {
                    start.clone()
                };
                self.word_left(&from).or(Some(from))
            }
            Move::WordRight => {
                let from = if extend || collapsed {
                    focus.clone()
                } else {
                    end.clone()
                };
                self.word_right(&from).or(Some(from))
            }
            Move::ParagraphUp => {
                let from = if extend || collapsed {
                    focus.clone()
                } else {
                    start.clone()
                };
                if from.offset > 0 {
                    Some(from.with_offset(0))
                } else {
                    self.story_of(story)
                        .prev_paragraph(&from.path)
                        .map(|p| DocPos::new(story, p, 0))
                        .or(Some(from))
                }
            }
            Move::ParagraphDown => {
                let from = if extend || collapsed {
                    focus.clone()
                } else {
                    end.clone()
                };
                match self.story_of(story).next_paragraph(&from.path) {
                    Some(p) => Some(DocPos::new(story, p, 0)),
                    None => {
                        let len = self.para_at(&from).map_or(0, Paragraph::len);
                        Some(from.with_offset(len))
                    }
                }
            }
            Move::DocStart => Some(self.story_start(story)),
            Move::DocEnd => Some(self.story_end(story)),
            Move::LineStart | Move::LineEnd => {
                let from = if extend || collapsed {
                    focus.clone()
                } else if m == Move::LineStart {
                    start.clone()
                } else {
                    end.clone()
                };
                let (pos, aff) = self.line_edge(layout, &from, m == Move::LineEnd);
                affinity = aff;
                Some(pos)
            }
            Move::Up | Move::Down => {
                let down = m == Move::Down;
                let from = if extend || collapsed {
                    focus.clone()
                } else if down {
                    end.clone()
                } else {
                    start.clone()
                };
                let (pos, aff, g) = self.vertical(layout, &from, down, extend, goal);
                affinity = aff;
                goal_out = g;
                Some(pos)
            }
            Move::PageUp | Move::PageDown => {
                let down = m == Move::PageDown;
                let (pos, aff, g) = self.page_move(layout, &focus, down, goal);
                affinity = aff;
                goal_out = g;
                Some(pos)
            }
        };
        let target = target
            .map(|t| self.out_of_hidden(&self.clamp_pos(&t)))
            .unwrap_or(focus);
        if extend {
            self.sel.focus = target;
        } else {
            self.sel = Selection::caret(target);
            self.st.unit_anchor = None;
        }
        self.sel.affinity = affinity;
        self.st.goal_x = if vertical { goal_out } else { None };
        self.update_cells();
    }

    /// The layout line holding `pos`, when the layout knows it.
    fn layout_line<'l>(
        &self,
        layout: &'l LayoutDoc,
        pos: &DocPos,
        aff: Affinity,
    ) -> Option<(LineIdx, &'l LineBox)> {
        if layout.pages.is_empty() {
            return None;
        }
        let idx = layout.line_of(pos, aff)?;
        let line = layout
            .pages
            .get(idx.page as usize)?
            .lines
            .get(idx.line as usize)?;
        (line.story == pos.story && line.path == pos.path).then_some((idx, line))
    }

    /// Home / End (§2.4).
    fn line_edge(&self, layout: &LayoutDoc, from: &DocPos, end: bool) -> (DocPos, Affinity) {
        let len = self.para_at(from).map_or(0, Paragraph::len);
        let Some((_, line)) = self.layout_line(layout, from, self.sel.affinity) else {
            // Headless: the paragraph is one line.
            return (
                from.with_offset(if end { len } else { 0 }),
                Affinity::Downstream,
            );
        };
        if !end {
            return (from.with_offset(line.start.min(len)), Affinity::Downstream);
        }
        let text = self.para_at(from).map_or("", |p| p.text.as_str());
        let e = line.end.min(len);
        let cut = units::floor_char(text, e as usize);
        // aw-layout ends a line with a manual break before the break character; accept a
        // line that includes it too.
        if text[cut..].chars().next().is_some_and(units::is_break_char) {
            return (from.with_offset(e), Affinity::Downstream);
        }
        let before = text[..cut].chars().next_back();
        if before.is_some_and(units::is_break_char) {
            let b = before.map_or(0, char::len_utf8) as u32;
            return (
                from.with_offset(e.saturating_sub(b).max(line.start)),
                Affinity::Downstream,
            );
        }
        if line.ends_paragraph {
            (from.with_offset(e), Affinity::Downstream)
        } else {
            (from.with_offset(e), Affinity::Upstream)
        }
    }

    /// Up / Down (§2.3). Returns the target, its affinity and the goal x to keep.
    fn vertical(
        &self,
        layout: &LayoutDoc,
        from: &DocPos,
        down: bool,
        extend: bool,
        goal: Option<f32>,
    ) -> (DocPos, Affinity, Option<f32>) {
        let story = from.story;
        if let Some((idx, _)) = self.layout_line(layout, from, self.sel.affinity) {
            let goal = goal.or_else(|| layout.caret(from, self.sel.affinity).map(|c| c.x));
            let gx = goal.unwrap_or(0.0);
            let next = if down {
                layout.line_below(idx, gx)
            } else {
                layout.line_above(idx, gx)
            };
            if let Some(t) = next
                && layout
                    .pages
                    .get(t.page as usize)
                    .is_some_and(|p| (t.line as usize) < p.lines.len())
            {
                let (pos, aff) = layout.pos_at_x(t, gx);
                if pos.story == story {
                    return (pos, aff, goal);
                }
            }
            return (
                self.vertical_edge(from, down, extend),
                Affinity::Downstream,
                goal,
            );
        }
        // Headless: paragraphs are lines; keep the offset as the goal.
        let goal_off = goal.unwrap_or(from.offset as f32);
        let st = self.story_of(story);
        let next = if down {
            st.next_paragraph(&from.path)
        } else {
            st.prev_paragraph(&from.path)
        };
        match next {
            Some(p) => {
                let text = st.paragraph(&p).map_or("", |q| q.text.as_str());
                let o = floor_grapheme(text, goal_off.max(0.0) as usize) as u32;
                (
                    DocPos::new(story, p, o),
                    Affinity::Downstream,
                    Some(goal_off),
                )
            }
            None => (
                self.vertical_edge(from, down, extend),
                Affinity::Downstream,
                Some(goal_off),
            ),
        }
    }

    /// Up on the first line / Down on the last: stay, or extend to the story edge.
    fn vertical_edge(&self, from: &DocPos, down: bool, extend: bool) -> DocPos {
        match (extend, down) {
            (true, true) => self.story_end(from.story),
            (true, false) => self.story_start(from.story),
            (false, _) => from.clone(),
        }
    }

    /// PageUp / PageDown: same place one page up/down (layout), else ten paragraphs.
    fn page_move(
        &self,
        layout: &LayoutDoc,
        from: &DocPos,
        down: bool,
        goal: Option<f32>,
    ) -> (DocPos, Affinity, Option<f32>) {
        let story = from.story;
        if !layout.pages.is_empty()
            && let Some(c) = layout.caret(from, self.sel.affinity)
        {
            let gx = goal.unwrap_or(c.x);
            let target_page = if down {
                c.page.checked_add(1)
            } else {
                c.page.checked_sub(1)
            };
            match target_page.filter(|&p| p < layout.pages.len()) {
                Some(tp) => {
                    let src_y = layout.pages.get(c.page).map_or(0.0, |p| p.body.y);
                    let dst_y = layout.pages.get(tp).map_or(0.0, |p| p.body.y);
                    let y = c.top - src_y + dst_y + c.height / 2.0;
                    let scope = if story == StoryId::Body {
                        HitScope::Body
                    } else {
                        HitScope::Story(story)
                    };
                    if let Some(hit) = layout.hit_test(tp, gx, y, scope)
                        && hit.pos.story == story
                    {
                        return (hit.pos, hit.affinity, Some(gx));
                    }
                }
                None => {
                    let edge = if down {
                        self.story_end(story)
                    } else {
                        self.story_start(story)
                    };
                    return (edge, Affinity::Downstream, Some(gx));
                }
            }
        }
        let st = self.story_of(story);
        let mut path = from.path.clone();
        for _ in 0..HEADLESS_PAGE_PARAGRAPHS {
            let next = if down {
                st.next_paragraph(&path)
            } else {
                st.prev_paragraph(&path)
            };
            match next {
                Some(p) => path = p,
                None => {
                    let edge = if down {
                        self.story_end(story)
                    } else {
                        self.story_start(story)
                    };
                    return (edge, Affinity::Downstream, goal);
                }
            }
        }
        let text = st.paragraph(&path).map_or("", |p| p.text.as_str());
        let o = floor_grapheme(text, from.offset as usize) as u32;
        (DocPos::new(story, path, o), Affinity::Downstream, goal)
    }

    pub(crate) fn set_caret_impl(&mut self, pos: DocPos, affinity: Affinity, extend: bool) {
        self.sanitize_selection();
        let pos = self.clamp_pos(&pos);
        self.caret_moved();
        self.st.goal_x = None;
        if extend && pos.story == self.sel.anchor.story {
            self.sel.focus = pos;
        } else {
            self.sel = Selection::caret(pos);
            self.st.unit_anchor = None;
        }
        self.sel.affinity = affinity;
        self.update_cells();
    }

    // --- unit selections ------------------------------------------------------------------

    /// The selection end that includes the paragraph mark of `pos`'s paragraph: the start
    /// of the next sibling paragraph, or the paragraph end when there is none (last
    /// paragraph of a story or cell, or a table follows).
    pub(crate) fn after_mark(&self, pos: &DocPos) -> DocPos {
        let st = self.story_of(pos.story);
        let prefix = container_of(&pos.path);
        let next = path_in(prefix, pos.path.last() + 1);
        if st.paragraph(&next).is_some() {
            return DocPos::new(pos.story, next, 0);
        }
        let len = st.paragraph(&pos.path).map_or(0, Paragraph::len);
        pos.with_offset(len)
    }

    fn word_range(&self, pos: &DocPos) -> (DocPos, DocPos) {
        let Some(p) = self.para_at(pos) else {
            return (pos.clone(), pos.clone());
        };
        match units::unit_at(&p.text, pos.offset as usize) {
            Some(u) => (
                pos.with_offset(u.start as u32),
                pos.with_offset(u.end as u32),
            ),
            None => (pos.with_offset(0), self.after_mark(pos)),
        }
    }

    fn paragraph_range(&self, pos: &DocPos) -> (DocPos, DocPos) {
        (pos.with_offset(0), self.after_mark(pos))
    }

    fn sentence_range(&self, pos: &DocPos) -> (DocPos, DocPos) {
        let Some(p) = self.para_at(pos) else {
            return (pos.clone(), pos.clone());
        };
        let r = units::sentence_at(&p.text, pos.offset as usize);
        (
            pos.with_offset(r.start as u32),
            pos.with_offset(r.end as u32),
        )
    }

    fn select_unit(&mut self, (a, b): (DocPos, DocPos)) {
        self.caret_moved();
        self.st.goal_x = None;
        self.sel = Selection {
            anchor: a.clone(),
            focus: b.clone(),
            affinity: Affinity::Downstream,
            cells: None,
        };
        self.st.unit_anchor = Some((a, b));
        self.update_cells();
    }

    /// Remember that the current selection includes its last paragraph's mark when it
    /// ends at the end of the last paragraph of a story or cell.
    fn mark_final_mark(&mut self) {
        let (_, end) = self.range();
        let st = self.story_of(end.story);
        let next_sibling = path_in(container_of(&end.path), end.path.last() + 1);
        let at_end = st
            .paragraph(&end.path)
            .is_some_and(|p| end.offset >= p.len());
        if at_end && st.paragraph(&next_sibling).is_none() {
            self.st.final_mark_sel = Some(self.sel.clone());
        }
    }

    pub(crate) fn select_word_at_impl(&mut self, pos: &DocPos) {
        let pos = self.clamp_pos(pos);
        let r = self.word_range(&pos);
        self.select_unit(r);
    }

    pub(crate) fn select_paragraph_at_impl(&mut self, pos: &DocPos) {
        let pos = self.clamp_pos(pos);
        let r = self.paragraph_range(&pos);
        self.select_unit(r);
        self.mark_final_mark();
    }

    pub(crate) fn select_sentence_at_impl(&mut self, pos: &DocPos) {
        let pos = self.clamp_pos(pos);
        let r = self.sentence_range(&pos);
        self.select_unit(r);
    }

    pub(crate) fn select_line_impl(&mut self, layout: &LayoutDoc, line: LineIdx, extend: bool) {
        self.sanitize_selection();
        let Some(lb) = layout
            .pages
            .get(line.page as usize)
            .and_then(|p| p.lines.get(line.line as usize))
        else {
            return;
        };
        let start = self.clamp_pos(&DocPos::new(lb.story, lb.path.clone(), lb.start));
        let mut end = self.clamp_pos(&DocPos::new(lb.story, lb.path.clone(), lb.end));
        let ends_paragraph = lb.ends_paragraph && start.path == lb.path;
        if ends_paragraph {
            end = self.after_mark(&start);
        }
        // Shift+click in the selection bar extends from the line/word/paragraph first
        // selected, or from the selection's anchor after a plain click.
        let anchor = self
            .st
            .unit_anchor
            .clone()
            .map(|(a, b)| (self.clamp_pos(&a), self.clamp_pos(&b)))
            .or_else(|| Some((self.sel.anchor.clone(), self.sel.anchor.clone())));
        if extend
            && let Some((a0, a1)) = anchor
            && a0.story == start.story
        {
            self.caret_moved();
            if self.doc.cmp_pos(&start, &a0).is_lt() {
                self.sel.anchor = a1;
                self.sel.focus = start;
            } else {
                self.sel.anchor = a0;
                self.sel.focus = end;
            }
            self.update_cells();
            return;
        }
        self.select_unit((start, end));
        if ends_paragraph {
            self.mark_final_mark();
        }
    }

    pub(crate) fn select_all_impl(&mut self) {
        self.sanitize_selection();
        let story = self.sel.focus.story;
        let r = (self.story_start(story), self.story_end(story));
        self.select_unit(r);
        // A whole-story selection is a text selection even when it starts and ends in
        // table cells.
        self.sel.cells = None;
        self.st.final_mark_sel = Some(self.sel.clone());
    }

    pub(crate) fn extend_by_unit_impl(&mut self, to: &DocPos, unit: SelectUnit) {
        self.sanitize_selection();
        let to = self.clamp_pos(to);
        if to.story != self.sel.anchor.story {
            return;
        }
        self.caret_moved();
        let (a0, a1) = self
            .st
            .unit_anchor
            .clone()
            .map(|(a, b)| (self.clamp_pos(&a), self.clamp_pos(&b)))
            .filter(|(a, _)| a.story == to.story)
            .unwrap_or_else(|| (self.sel.anchor.clone(), self.sel.anchor.clone()));
        let (t0, t1) = match unit {
            SelectUnit::Char | SelectUnit::Line => (to.clone(), to.clone()),
            SelectUnit::Word => self.word_range(&to),
            SelectUnit::Paragraph => self.paragraph_range(&to),
        };
        if self.doc.cmp_pos(&to, &a0).is_lt() {
            self.sel.anchor = a1;
            self.sel.focus = t0;
        } else {
            self.sel.anchor = a0;
            self.sel.focus = t1;
        }
        self.update_cells();
        if unit == SelectUnit::Paragraph {
            self.mark_final_mark();
        }
    }

    // --- ranges ---------------------------------------------------------------------------

    /// `(path, start, end)` of every paragraph a text range touches, in order.
    pub(crate) fn paragraph_ranges(
        &self,
        start: &DocPos,
        end: &DocPos,
    ) -> Vec<(BlockPath, u32, u32)> {
        let st = self.story_of(start.story);
        let mut out = Vec::new();
        let mut path = start.path.clone();
        while let Some(p) = st.paragraph(&path) {
            let s = if path == start.path { start.offset } else { 0 };
            let e = if path == end.path {
                end.offset
            } else {
                p.len()
            };
            out.push((
                path.clone(),
                s.min(p.len()),
                e.min(p.len()).max(s.min(p.len())),
            ));
            if path >= end.path {
                break;
            }
            match st.next_paragraph(&path) {
                Some(n) if n <= end.path => path = n,
                _ => break,
            }
        }
        out
    }

    /// Paragraph ranges covered by the selection (cell selections: whole cells).
    pub(crate) fn selected_ranges(&self) -> Vec<(BlockPath, u32, u32)> {
        if let Some(c) = &self.sel.cells {
            let st = self.story_of(c.story);
            return cells_in_range(st, c)
                .into_iter()
                .flat_map(|(r, ci)| cell_paragraph_paths(st, &c.table, r, ci))
                .map(|p| {
                    let len = st.paragraph(&p).map_or(0, Paragraph::len);
                    (p, 0, len)
                })
                .collect();
        }
        let (s, e) = self.range();
        self.paragraph_ranges(&s, &e)
    }

    /// Paragraphs a paragraph command applies to: every paragraph the selection touches
    /// (a selection ending at offset 0 of a paragraph does not touch it).
    pub(crate) fn selected_paragraphs(&self) -> Vec<BlockPath> {
        let ranges = self.selected_ranges();
        let n = ranges.len();
        ranges
            .into_iter()
            .enumerate()
            .filter(|(i, (_, s, e))| n == 1 || *i + 1 < n || e > s || *s > 0)
            .map(|(_, (p, _, _))| p)
            .collect()
    }

    pub(crate) fn selected_text_impl(&self) -> String {
        if self.sel.is_caret() {
            return String::new();
        }
        let story = self.story_of(self.sel.focus.story);
        if let Some(c) = &self.sel.cells {
            let mut out = String::new();
            for r in c.first_row..=c.last_row {
                let cells: Vec<String> = cells_in_range(story, c)
                    .into_iter()
                    .filter(|(row, _)| *row == r)
                    .map(|(row, ci)| {
                        cell_paragraph_paths(story, &c.table, row, ci)
                            .iter()
                            .filter_map(|p| story.paragraph(p))
                            .map(Paragraph::plain_text)
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .collect();
                out.push_str(&cells.join("\t"));
                out.push('\n');
            }
            return out;
        }
        let ranges = self.selected_ranges();
        let mut out = String::new();
        for (i, (path, s, e)) in ranges.iter().enumerate() {
            if let Some(p) = story.paragraph(path) {
                let piece = crate::ops::copy_piece(p, *s, *e);
                let tmp = Paragraph {
                    text: piece.text,
                    ..Paragraph::default()
                };
                out.push_str(&tmp.plain_text());
            }
            if i + 1 < ranges.len() {
                out.push('\n');
            }
        }
        out
    }
}

/// The closest existing paragraph to a (possibly malformed) path: the same top-level
/// block's first paragraph, else the story's last paragraph.
fn nearest_paragraph(story: &Story, path: &BlockPath) -> BlockPath {
    let top = path.top_index().min(story.blocks.len().saturating_sub(1));
    if let Some(Block::Table(_)) = story.blocks.get(top).map(|b| &**b) {
        let tp = BlockPath::top(top);
        if let Some((r, c)) = path.0.get(1..3).map(|v| (v[0] as usize, v[1] as usize))
            && let Some(p) = cell_first_paragraph(story, &tp, r, c)
        {
            return p;
        }
        if let Some(p) = cell_first_paragraph(story, &tp, 0, 0) {
            return p;
        }
    }
    if story.paragraph(&BlockPath::top(top)).is_some() {
        return BlockPath::top(top);
    }
    story
        .last_paragraph()
        .or_else(|| story.first_paragraph())
        .unwrap_or_else(|| BlockPath::top(0))
}

/// The cell range between two positions in different cells of one table.
pub(crate) fn cell_range_between(story: &Story, a: &DocPos, b: &DocPos) -> Option<CellRange> {
    if a.story != b.story {
        return None;
    }
    let k = common_container_len(&a.path, &b.path);
    let (ap, bp) = (&a.path.0, &b.path.0);
    if ap.len() <= k + 3 || bp.len() <= k + 3 || ap[k] != bp[k] {
        return None;
    }
    let table = BlockPath(ap[..=k].to_vec());
    let t = table_at(story, &table)?;
    let (ra, ca) = (ap[k + 1] as usize, ap[k + 2] as usize);
    let (rb, cb) = (bp[k + 1] as usize, bp[k + 2] as usize);
    if (ra, ca) == (rb, cb) {
        return None;
    }
    let span = |r: usize, c: usize| -> Option<(usize, usize)> {
        let g = row_grid(t.rows.get(r)?);
        g.get(c).map(|&(s, n)| (s, s + n - 1))
    };
    let (a0, a1) = span(ra, ca)?;
    let (b0, b1) = span(rb, cb)?;
    Some(CellRange {
        story: a.story,
        table,
        first_row: ra.min(rb),
        last_row: ra.max(rb),
        first_col: a0.min(b0),
        last_col: a1.max(b1),
    })
}

/// `(row, cell index)` of every cell of a cell range (cells whose grid span intersects
/// the range's columns).
pub(crate) fn cells_in_range(story: &Story, c: &CellRange) -> Vec<(usize, usize)> {
    let Some(t) = table_at(story, &c.table) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (r, row) in t
        .rows
        .iter()
        .enumerate()
        .take(c.last_row.saturating_add(1))
        .skip(c.first_row)
    {
        for (ci, &(s, n)) in row_grid(row).iter().enumerate() {
            if s <= c.last_col && s + n > c.first_col {
                out.push((r, ci));
            }
        }
    }
    out
}

/// Anchor and focus for a cell range: start of its first cell, end of its last cell.
pub(crate) fn cell_range_ends(story: &Story, c: &CellRange) -> Option<(DocPos, DocPos)> {
    let t = table_at(story, &c.table)?;
    let first = cell_at_grid(t.rows.get(c.first_row)?, c.first_col);
    let last = cell_at_grid(t.rows.get(c.last_row)?, c.last_col);
    let a = cell_first_paragraph(story, &c.table, c.first_row, first)?;
    let b = cell_last_paragraph(story, &c.table, c.last_row, last)?;
    let blen = story.paragraph(&b).map_or(0, Paragraph::len);
    Some((DocPos::new(c.story, a, 0), DocPos::new(c.story, b, blen)))
}
