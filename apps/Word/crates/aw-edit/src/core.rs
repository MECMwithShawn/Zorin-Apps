//! Editor state, the command/undo framework, undo/redo/repeat and load-time repair.

use aw_model::{
    Block, BlockPath, ColorRef, DocPos, Document, FieldKind, Highlight, Justify, ParaProps,
    Paragraph, RunProps, Selection, Story, StoryId, UnderlineStyle,
};

use crate::format::{Painter, Pending};
use crate::undo::{History, RecKind, Record, snapshot_cost};
use crate::{
    AutoCorrectOptions, BreakKind, CaseChange, DeleteKind, EditOptions, Editor, Fragment, ListKind,
    PasteMode, TableEdit, Toggle, ops,
};

/// A command Repeat (F4 / Ctrl+Y) can run again at the current selection (§8.3).
#[derive(Clone, Debug)]
pub(crate) enum RepeatCmd {
    /// Re-type the text of the last Typing record.
    Typing,
    Break(BreakKind),
    Delete(DeleteKind),
    /// Toggle with the absolute state it produced ("Repeat Bold" sets bold on).
    Toggle(Toggle, bool),
    Font(String),
    Size(f32),
    Grow(bool, bool),
    Color(Option<ColorRef>),
    Highlight(Option<Highlight>),
    Underline(Option<UnderlineStyle>),
    /// Font dialog: (props before, props after) of the first affected span.
    RunPatch(Box<(RunProps, RunProps)>),
    ClearFormatting(bool),
    Case(CaseChange),
    Align(Justify),
    /// Paragraph dialog: (props before, props after) of the first affected paragraph.
    ParaPatch(Box<(ParaProps, ParaProps)>),
    Indent(bool),
    Style(String),
    List(ListKind),
    ListLevel(u8),
    InsertTable(usize, usize),
    Table(TableEdit),
    Paste(Box<Fragment>, PasteMode),
    PasteText(String),
    Field(FieldKind),
}

impl RepeatCmd {
    fn label(&self) -> &'static str {
        match self {
            RepeatCmd::Typing => "Typing",
            RepeatCmd::Break(BreakKind::Paragraph) | RepeatCmd::Break(BreakKind::Line) => "Typing",
            RepeatCmd::Break(_) => "Insert Break",
            RepeatCmd::Delete(_) => "Clear",
            RepeatCmd::Toggle(t, _) => crate::format::toggle_label(*t),
            RepeatCmd::Font(_) => "Font",
            RepeatCmd::Size(_) => "Font Size",
            RepeatCmd::Grow(true, _) => "Grow Font",
            RepeatCmd::Grow(false, _) => "Shrink Font",
            RepeatCmd::Color(_) => "Font Color",
            RepeatCmd::Highlight(_) => "Highlight",
            RepeatCmd::Underline(_) => "Underline",
            RepeatCmd::RunPatch(_) => "Font",
            RepeatCmd::ClearFormatting(_) => "Clear Formatting",
            RepeatCmd::Case(_) => "Change Case",
            RepeatCmd::Align(_) | RepeatCmd::ParaPatch(_) => "Paragraph Formatting",
            RepeatCmd::Indent(_) => "Indent",
            RepeatCmd::Style(_) => "Style",
            RepeatCmd::List(ListKind::Bullet) => "Bullets",
            RepeatCmd::List(ListKind::Numbered) => "Numbering",
            RepeatCmd::ListLevel(_) => "List Level",
            RepeatCmd::InsertTable(..) => "Insert Table",
            RepeatCmd::Table(_) => "Table",
            RepeatCmd::Paste(..) | RepeatCmd::PasteText(_) => "Paste",
            RepeatCmd::Field(_) => "Insert Field",
        }
    }
}

/// See [`State::replace_rest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReplaceRest {
    pub sel: Selection,
    pub query: String,
    pub with: String,
    pub opts: crate::FindOptions,
    pub revision: u64,
}

/// Private editor state.
#[derive(Debug, Default)]
pub(crate) struct State {
    pub revision: u64,
    /// Content state id (equal ids = equal documents along the undo history).
    pub state: u64,
    pub next_state: u64,
    pub saved_state: u64,
    pub history: History,
    pub pending: Option<Pending>,
    pub painter: Option<Painter>,
    /// Remembered x for Up/Down/PageUp/PageDown (layout points).
    pub goal_x: Option<f32>,
    /// The unit first selected by a double/triple click or line click (drag extends it).
    pub unit_anchor: Option<(DocPos, DocPos)>,
    /// Body selection to restore when leaving header/footer or note editing.
    pub body_sel: Option<Selection>,
    /// The selection made by Select All / paragraph selection, which includes the
    /// story's final paragraph mark (valid while the selection is unchanged).
    pub final_mark_sel: Option<Selection>,
    /// The selection Find made (Replace All then covers the whole document).
    pub find_sel: Option<Selection>,
    /// A Replace All limited to the selection, as it left things: the same Replace All
    /// again (same search, selection and document) searches the rest of the document.
    pub replace_rest: Option<ReplaceRest>,
    pub last_cmd: Option<RepeatCmd>,
    /// Text of the current/last Typing run (for Repeat).
    pub last_typed: String,
    /// Paragraphs mutated by the running command (checked in debug builds).
    pub touched: Vec<(StoryId, BlockPath)>,
    /// Header (`false`) and footer (`true`) references a section took over from the
    /// deleted section breaks it was linked to ("Link to Previous"): pasting breaks
    /// back in front of it links it again.
    pub linked_hf: Vec<(bool, aw_model::HdrFtrRef)>,
}

/// Fix structural problems a malformed file can carry (empty stories, tables without
/// rows, rows without cells, cells not ending with a paragraph, paragraphs whose spans
/// disagree with their text) so every later command starts from a valid model.
pub(crate) fn repair_blocks(blocks: &mut Vec<Block>) {
    for b in blocks.iter_mut() {
        repair_block(b);
    }
    blocks.retain(|b| !matches!(b, Block::Table(t) if t.rows.is_empty()));
}

fn repair_block(b: &mut Block) {
    match b {
        Block::Paragraph(p) => ops::repair(p),
        Block::Table(t) => {
            t.rows.retain(|r| !r.cells.is_empty());
            for r in &mut t.rows {
                for c in &mut r.cells {
                    repair_blocks(&mut c.blocks);
                    if !matches!(c.blocks.last(), Some(Block::Paragraph(_))) {
                        c.blocks.push(Block::Paragraph(Paragraph::default()));
                    }
                }
            }
        }
        Block::Opaque(_) => {}
    }
}

fn block_needs_repair(b: &Block) -> bool {
    match b {
        Block::Paragraph(p) => p.check().is_err(),
        Block::Table(t) => {
            t.rows.is_empty()
                || t.rows.iter().any(|r| {
                    r.cells.is_empty()
                        || r.cells.iter().any(|c| {
                            !matches!(c.blocks.last(), Some(Block::Paragraph(_)))
                                || c.blocks.iter().any(block_needs_repair)
                        })
                })
        }
        Block::Opaque(_) => false,
    }
}

pub(crate) fn repair_story(story: &mut Story) {
    let mut i = 0;
    while i < story.blocks.len() {
        if block_needs_repair(&story.blocks[i]) {
            let b = std::sync::Arc::make_mut(&mut story.blocks[i]);
            repair_block(b);
            if matches!(b, Block::Table(t) if t.rows.is_empty()) {
                story.blocks.remove(i);
                continue;
            }
        }
        i += 1;
    }
    ops::fix_story(story);
}

pub(crate) fn new_editor(mut doc: Document) -> Editor {
    repair_story(&mut doc.body);
    for hf in &mut doc.headers_footers {
        repair_story(&mut hf.story);
    }
    for n in doc.footnotes.iter_mut().chain(doc.endnotes.iter_mut()) {
        repair_story(&mut n.story);
    }
    let sel = Selection::caret(doc.start_pos());
    let mut ed = Editor {
        doc,
        sel,
        autocorrect: AutoCorrectOptions::default(),
        options: EditOptions::default(),
        st: State::default(),
    };
    ed.sanitize_selection();
    ed
}

impl Editor {
    pub(crate) fn mark_saved_impl(&mut self) {
        self.st.saved_state = self.st.state;
        self.st.history.close();
    }

    fn new_state(&mut self) -> u64 {
        self.st.next_state += 1;
        self.st.next_state
    }

    /// Mutable paragraph access that records the paragraph as touched and repairs it if
    /// it was malformed.
    pub(crate) fn para_mut(&mut self, story: StoryId, path: &BlockPath) -> Option<&mut Paragraph> {
        self.st.touched.push((story, path.clone()));
        let p = self.doc.paragraph_mut(story, path)?;
        ops::repair(p);
        Some(p)
    }

    /// Validate the selection and close the open typing record (start of a command).
    pub(crate) fn prepare(&mut self) {
        self.sanitize_selection();
        self.st.history.close();
    }

    /// After every mutation: stories end with a paragraph, the selection is valid, and in
    /// debug builds the touched paragraphs pass `check()`.
    pub(crate) fn finish_edit(&mut self) {
        ops::fix_story(&mut self.doc.body);
        let story = self.sel.focus.story;
        if story != StoryId::Body
            && let Some(s) = self.doc.story_mut(story)
            && s.blocks.is_empty()
        {
            ops::fix_story(s);
        }
        self.sanitize_selection();
        let touched = std::mem::take(&mut self.st.touched);
        if cfg!(debug_assertions) {
            for (story, path) in touched {
                if let Some(p) = self.doc.paragraph(story, &path) {
                    debug_assert!(p.check().is_ok(), "{story:?} {path:?}: {:?}", p.check());
                }
            }
        }
    }

    /// Push a record for the change from `before` to the current document. Returns
    /// false (and pushes nothing) when the document did not change.
    pub(crate) fn commit(
        &mut self,
        label: &str,
        kind: RecKind,
        before: Document,
        sel_before: Selection,
        open: bool,
        typing_start: Option<DocPos>,
    ) -> bool {
        self.finish_edit();
        if self.doc == before {
            return false;
        }
        let cost = snapshot_cost(&before, &self.doc);
        self.st.unit_anchor = None;
        let state_before = self.st.state;
        let state_after = self.new_state();
        self.st.state = state_after;
        self.st.revision += 1;
        self.st.history.push(
            Record {
                label: label.to_owned(),
                kind,
                before,
                after: None,
                sel_before,
                sel_after: self.sel.clone(),
                state_before,
                state_after,
                typing_start,
                typed: String::new(),
                cost,
            },
            open,
        );
        true
    }

    /// Run `f` as one closed undo record. Nothing is recorded when the document did not
    /// change; a changed selection discards the pending format.
    pub(crate) fn command<R>(&mut self, label: &str, f: impl FnOnce(&mut Self) -> R) -> R {
        self.prepare();
        let before = self.doc.clone();
        let sel_before = self.sel.clone();
        let r = f(self);
        let moved = self.sel != sel_before;
        self.commit(label, RecKind::Command, before, sel_before, false, None);
        if moved {
            self.st.pending = None;
        }
        r
    }

    /// Like [`Editor::command`] and remembers `cmd` for Repeat when the document changed.
    pub(crate) fn repeatable<R>(
        &mut self,
        label: &str,
        cmd: RepeatCmd,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let rev = self.st.revision;
        let r = self.command(label, f);
        if self.st.revision != rev {
            self.st.last_cmd = Some(cmd);
        }
        r
    }

    /// True when the newest record is open, of `kind`, and the selection has not moved
    /// since it was last updated (typing can merge into it).
    pub(crate) fn can_merge(&mut self, kind: RecKind) -> bool {
        let sel = self.sel.clone();
        self.st
            .history
            .open_top()
            .is_some_and(|top| top.kind == kind && top.sel_after == sel)
    }

    /// Record a change merged into the open record (`before` is the document before
    /// this step, used only to detect "no change").
    pub(crate) fn merge_commit(&mut self, before: &Document, typed: &str) {
        self.finish_edit();
        if self.doc == *before {
            return;
        }
        let state = self.new_state();
        self.st.state = state;
        self.st.revision += 1;
        self.st.unit_anchor = None;
        let sel = self.sel.clone();
        if let Some(top) = self.st.history.open_top() {
            top.sel_after = sel;
            top.state_after = state;
            top.typed.push_str(typed);
        }
    }

    /// The open record (to adjust typing bookkeeping).
    pub(crate) fn open_record(&mut self) -> Option<&mut Record> {
        self.st.history.open_top()
    }

    fn after_jump(&mut self) {
        self.st.pending = None;
        self.st.goal_x = None;
        self.st.unit_anchor = None;
        self.sanitize_selection();
    }

    pub(crate) fn undo_impl(&mut self) -> bool {
        let Some(mut rec) = self.st.history.pop_undo() else {
            return false;
        };
        let after = std::mem::replace(&mut self.doc, rec.before.clone());
        rec.after = Some(after);
        self.sel = rec.sel_before.clone();
        self.st.state = rec.state_before;
        self.st.revision += 1;
        self.st.history.push_redo(rec);
        self.after_jump();
        true
    }

    pub(crate) fn redo_impl(&mut self) -> bool {
        let Some(mut rec) = self.st.history.pop_redo() else {
            return false;
        };
        let after = rec.after.take().unwrap_or_else(|| self.doc.clone());
        self.doc = after;
        self.sel = rec.sel_after.clone();
        self.st.state = rec.state_after;
        self.st.revision += 1;
        self.st.history.push_undo_keep_redo(rec);
        self.after_jump();
        true
    }

    pub(crate) fn repeat_label_impl(&self) -> Option<String> {
        self.st
            .last_cmd
            .as_ref()
            .map(|c| format!("Repeat {}", c.label()))
    }

    pub(crate) fn repeat_impl(&mut self) -> bool {
        let Some(cmd) = self.st.last_cmd.clone() else {
            return false;
        };
        match cmd {
            RepeatCmd::Typing => {
                let text = self.st.last_typed.clone();
                if text.is_empty() {
                    return false;
                }
                self.st.history.close();
                self.insert_text_impl(&text);
                self.st.last_typed = text;
                self.st.last_cmd = Some(RepeatCmd::Typing);
            }
            RepeatCmd::Break(k) => self.insert_break_impl(k),
            RepeatCmd::Delete(k) => {
                self.st.history.close();
                self.delete_impl(k);
            }
            RepeatCmd::Toggle(t, on) => self.set_toggle_state(t, on),
            RepeatCmd::Font(f) => self.set_font_impl(&f),
            RepeatCmd::Size(s) => self.set_size_impl(s),
            RepeatCmd::Grow(g, one) => self.grow_font_impl(g, one),
            RepeatCmd::Color(c) => self.set_color_impl(c),
            RepeatCmd::Highlight(h) => self.set_highlight_impl(h),
            RepeatCmd::Underline(u) => self.set_underline_impl(u),
            RepeatCmd::RunPatch(p) => {
                let (old, new) = (p.0.clone(), p.1.clone());
                self.apply_run_props_impl(&move |r: &mut RunProps| {
                    crate::format::patch_run(r, &old, &new)
                });
            }
            RepeatCmd::ClearFormatting(p) => self.clear_formatting_impl(p),
            RepeatCmd::Case(c) => self.change_case_impl(c),
            RepeatCmd::Align(j) => self.set_alignment_impl(j),
            RepeatCmd::ParaPatch(p) => {
                let (old, new) = (p.0.clone(), p.1.clone());
                self.apply_para_props_impl(&move |r: &mut ParaProps| {
                    crate::format::patch_para(r, &old, &new)
                });
            }
            RepeatCmd::Indent(i) => self.indent_impl(i),
            RepeatCmd::Style(s) => self.apply_style_impl(&s),
            RepeatCmd::List(k) => self.toggle_list_impl(k),
            RepeatCmd::ListLevel(l) => self.set_list_level_impl(l),
            RepeatCmd::InsertTable(r, c) => self.insert_table_impl(r, c),
            RepeatCmd::Table(op) => self.table_edit_impl(op),
            RepeatCmd::Paste(f, m) => self.paste_impl(&f, m),
            RepeatCmd::PasteText(t) => self.paste_text_impl(&t),
            RepeatCmd::Field(k) => self.insert_field_impl(k),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aw_model::testing::*;

    #[test]
    fn load_repairs_malformed_structure() {
        let mut doc = doc_with_blocks(vec![text_table(&[&["a"]])]);
        // Break everything we can: a cell without paragraphs, spans longer than text,
        // an empty body story in a header.
        if let Block::Table(t) = std::sync::Arc::make_mut(&mut doc.body.blocks[0]) {
            t.rows[0].cells[0].blocks.clear();
            t.rows.push(aw_model::Row {
                props: Default::default(),
                cells: vec![],
                extra: vec![],
                attrs: vec![],
            });
        }
        doc.body.blocks.push(std::sync::Arc::new(Block::Paragraph({
            let mut p = para("xy");
            p.spans[0].len = 7;
            p
        })));
        let ed = Editor::new(doc);
        ed.doc.check().unwrap();
        let mut empty = doc_with_paragraphs(&["x"]);
        empty.body.blocks.clear();
        let ed = Editor::new(empty);
        ed.doc.check().unwrap();
    }
}
