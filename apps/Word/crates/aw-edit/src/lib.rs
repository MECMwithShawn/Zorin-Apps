//! The Axentra Word editor: selection, editing commands, formatting, lists, tables,
//! AutoCorrect/AutoFormat, clipboard fragments, find/replace and undo.
//!
//! GUI-independent. The app owns one `Editor` per window, feeds it commands, re-lays-out
//! when `revision()` changes, and passes the current `LayoutDoc` to the commands that
//! need visual information (Up/Down, Home/End, PageUp/Down, line selection).
//!
//! CONTRACT (implemented by the edit agent; the public API below is fixed — extend, don't
//! rename or remove). Behaviour follows research/editing-behaviours.md (exact rules and its
//! unit-test matrix) with the corrections in research/GAPS.md §0/§1:
//! * Word units: UAX#29 word + trailing spaces; punctuation and the paragraph mark are
//!   separate units. Carets only on grapheme boundaries; hidden text/deleted revisions are
//!   skipped by caret movement.
//! * Typing inherits the formatting of the character before the caret (first char at
//!   offset 0, paragraph mark when empty); a pending format (toggle with empty selection
//!   outside a word) applies to the next typed text and is cleared by any caret move.
//!   Toggle with the caret inside a word applies to the whole word.
//! * Enter: style `next` at paragraph end; Shift+Enter line break; Ctrl+Enter page break;
//!   Backspace/Delete merge rules; list rules (Enter on empty item ends the list, Backspace
//!   at item start removes the number then the indent, Tab/Shift+Tab at item start change
//!   level); tables (Tab/Shift+Tab move between cells, Tab in the last cell adds a row).
//! * AutoFormat-as-you-type ("* ", "- ", "1. ", "a) " ... -> lists) and AutoCorrect (smart
//!   quotes, dashes per Barnhill's rules, (c)(r)(tm)..., capitalise sentences, tHE caps-lock
//!   fix, URL auto-link) — each correction is its own undo step (Ctrl+Z undoes only it).
//! * Undo: one record per user action; contiguous typing merges until a caret move,
//!   command, autocorrect, Enter or direction change. Snapshots are `Document` clones
//!   (cheap: Arc-shared blocks). Max 1000 records. Redo cleared by new edits.
//! * All commands keep the model valid (`Paragraph::check()`, every cell has a
//!   paragraph, sections intact) — tests assert this after every operation.
//!
//! Conventions worth knowing (see also docs/CONTRACT-CHANGES.md):
//! * A selection "includes a paragraph mark" when it extends to offset 0 of the next
//!   paragraph; `select_paragraph_at` produces such selections. The final mark of a story
//!   or cell can never be deleted.
//! * Visual moves fall back to paragraph-based behaviour when the `LayoutDoc` passed in
//!   has no line for the caret (empty or stale layout), so the editor works headless.
//! * Commands never panic on malformed documents or positions: positions are clamped to
//!   the nearest valid caret stop before every command, and an app-set
//!   `Selection::cells` range is clamped to the table's rows and grid columns.
//! * Text typed at a caret just before a complex field (`FieldBegin` marker) goes
//!   before the field, never into its result; replacements (AutoCorrect, Replace) keep
//!   bookmarks and fields around the replaced text. Page, column and section breaks are
//!   only inserted in the main story (Word ignores them in headers, footers and notes).

use std::ops::Range;

use aw_layout::LayoutDoc;
use aw_model::{
    Affinity, BlockPath, DocPos, Document, Highlight, Justify, LineRule, NumRef, ParaProps,
    RunProps, SectionProps, Selection, StoryId, UnderlineStyle,
};

mod anchors;
mod autocorrect;
mod caret;
mod clipboard;
mod core;
mod edit;
mod find;
mod format;
mod lists;
mod objects;
mod ops;
mod query;
mod story;
mod tables;
mod tree;
mod undo;
mod units;
mod wildcard;

/// Caret movements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Left,
    Right,
    WordLeft,
    WordRight,
    Up,
    Down,
    LineStart,
    LineEnd,
    /// Ctrl+Up / Ctrl+Down: start of this/previous paragraph, start of next paragraph.
    ParagraphUp,
    ParagraphDown,
    PageUp,
    PageDown,
    DocStart,
    DocEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteKind {
    /// Backspace.
    Backward,
    /// Delete.
    Forward,
    /// Ctrl+Backspace.
    WordBackward,
    /// Ctrl+Delete.
    WordForward,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BreakKind {
    /// Enter.
    Paragraph,
    /// Shift+Enter.
    Line,
    /// Ctrl+Enter.
    Page,
    /// Ctrl+Shift+Enter.
    Column,
    /// Layout > Breaks > Section break (next page / continuous).
    SectionNextPage,
    SectionContinuous,
}

/// Character-format toggles (ribbon buttons / shortcuts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    Bold,
    Italic,
    Underline,
    DoubleUnderline,
    Strikethrough,
    DoubleStrikethrough,
    Subscript,
    Superscript,
    SmallCaps,
    AllCaps,
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseChange {
    Sentence,
    Lower,
    Upper,
    Title,
    Toggle,
    /// Shift+F3 cycle.
    Cycle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    Bullet,
    Numbered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteMode {
    /// Keep Source Formatting (default for internal paste).
    KeepSource,
    /// Merge Formatting: keep bold/italic/underline, take destination font/style.
    Merge,
    /// Keep Text Only (Ctrl+Shift+V).
    TextOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableEdit {
    InsertRowAbove,
    InsertRowBelow,
    InsertColumnLeft,
    InsertColumnRight,
    DeleteRows,
    DeleteColumns,
    DeleteTable,
    MergeCells,
    SelectCell,
    SelectRow,
    SelectColumn,
    SelectTable,
    /// Toggle "Repeat Header Rows" on the selected rows.
    ToggleHeaderRow,
    DistributeColumns,
}

/// AutoCorrect / AutoFormat switches (File > Options > Proofing).
#[derive(Clone, Debug, PartialEq)]
pub struct AutoCorrectOptions {
    pub smart_quotes: bool,
    pub dashes: bool,
    pub symbols: bool,
    pub capitalize_sentences: bool,
    pub capitalize_days: bool,
    pub fix_caps_lock: bool,
    pub auto_bullets: bool,
    pub auto_numbering: bool,
    pub auto_hyperlinks: bool,
    pub ordinals_superscript: bool,
    /// Extra user replacements (from, to).
    pub replacements: Vec<(String, String)>,
    /// "Correct TWo INitial CApitals".
    pub correct_two_initial_capitals: bool,
    /// "Capitalize first letter of table cells".
    pub capitalize_table_cells: bool,
    /// "Replace text as you type" (the misspelling list and user replacements).
    pub replace_text: bool,
    /// "Fractions (1/2) with fraction character (½)".
    pub fractions: bool,
    /// "Set left- and first-indent with tabs and backspaces".
    pub tabs_set_indent: bool,
    /// AutoFormat "Border lines": `---`, `___`, `===`, `***`, `~~~` or `###` alone in a
    /// paragraph, then Enter, becomes a bottom border.
    pub border_lines: bool,
}

impl Default for AutoCorrectOptions {
    fn default() -> Self {
        Self {
            smart_quotes: true,
            dashes: true,
            symbols: true,
            capitalize_sentences: true,
            capitalize_days: true,
            fix_caps_lock: true,
            auto_bullets: true,
            auto_numbering: true,
            auto_hyperlinks: true,
            ordinals_superscript: true,
            replacements: Vec::new(),
            correct_two_initial_capitals: true,
            capitalize_table_cells: true,
            replace_text: true,
            fractions: true,
            tabs_set_indent: true,
            border_lines: true,
        }
    }
}

impl AutoCorrectOptions {
    /// Every AutoCorrect and AutoFormat-as-you-type rule off (for scripted editing).
    pub fn none() -> Self {
        Self {
            smart_quotes: false,
            dashes: false,
            symbols: false,
            capitalize_sentences: false,
            capitalize_days: false,
            fix_caps_lock: false,
            auto_bullets: false,
            auto_numbering: false,
            auto_hyperlinks: false,
            ordinals_superscript: false,
            replacements: Vec::new(),
            correct_two_initial_capitals: false,
            capitalize_table_cells: false,
            replace_text: false,
            fractions: false,
            tabs_set_indent: false,
            border_lines: false,
        }
    }
}

/// Editing options (File > Options > Advanced) and view state the editor needs.
#[derive(Clone, Debug, PartialEq)]
pub struct EditOptions {
    /// "Use smart cut and paste": fix spaces at the seam after cut/delete and around
    /// pasted words.
    pub smart_cut_paste: bool,
    /// Hidden text is displayed (caret movement then steps through it).
    pub show_hidden_text: bool,
}

impl Default for EditOptions {
    fn default() -> Self {
        Self {
            smart_cut_paste: true,
            show_hidden_text: false,
        }
    }
}

/// Formatting of the current selection for the ribbon (None = mixed / not applicable).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SelectionFormat {
    pub font: Option<String>,
    /// Points.
    pub size: Option<f32>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub subscript: Option<bool>,
    pub superscript: Option<bool>,
    pub color: Option<aw_model::Rgb>,
    pub highlight: Option<Highlight>,
    /// Paragraph style id and display name.
    pub style_id: Option<String>,
    pub style_name: Option<String>,
    pub jc: Option<Justify>,
    pub list: Option<ListKind>,
    pub line_spacing: Option<(i32, LineRule)>,
    pub in_table: bool,
    pub in_header_footer: bool,
    pub has_link: bool,
    pub image_selected: bool,
    /// Double underline / double strikethrough / small caps / all caps / hidden
    /// (None = mixed).
    pub double_underline: Option<bool>,
    pub double_strike: Option<bool>,
    pub small_caps: Option<bool>,
    pub all_caps: Option<bool>,
    pub hidden: Option<bool>,
    /// Format Painter is armed.
    pub painter_armed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub pages: usize,
    pub words: usize,
    pub chars_with_spaces: usize,
    pub chars_no_spaces: usize,
    pub paragraphs: usize,
    pub lines: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FindOptions {
    pub match_case: bool,
    pub whole_word: bool,
    /// Also search headers/footers/notes.
    pub all_stories: bool,
    /// Only matches that begin a word ("Match prefix").
    pub match_prefix: bool,
    /// Only matches that end a word ("Match suffix").
    pub match_suffix: bool,
    /// Punctuation in the text and the query is skipped ("Ignore punctuation
    /// characters"): "cats dogs" finds "cats, dogs".
    pub ignore_punctuation: bool,
    /// White space in the text and the query is skipped ("Ignore white-space
    /// characters"): "icecream" finds "ice cream".
    pub ignore_white_space: bool,
    /// The query is a Word wildcard pattern ("Use wildcards"; always case-sensitive, the
    /// other options do not apply). The replacement may use `\1`..`\9`.
    pub use_wildcards: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindHit {
    pub story: StoryId,
    pub path: BlockPath,
    pub range: Range<u32>,
}

/// What Replace All did ([`Editor::replace_all_report`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReplaceAllReport {
    /// Replacements made.
    pub replaced: usize,
    /// The selection limited Replace All (a selection the user made, which is not itself
    /// a match: Word finishes the selection and offers the rest of the document).
    pub in_selection: bool,
    /// Matches outside the selection that were left alone (only with `in_selection`).
    /// Replace All again, with the search and the selection unchanged, replaces them:
    /// Word's "Do you want to search the remainder of the document?".
    pub remaining: usize,
    /// This was that second Replace All: the rest of the document was searched.
    pub remainder: bool,
}

/// Rich clipboard content: a small self-contained document (styles + numbering + images
/// it uses). Serialised to .docx bytes for the system clipboard marker.
#[derive(Clone, Debug, PartialEq)]
pub struct Fragment {
    pub doc: Document,
    /// True when the copied range ended inside a paragraph (paste merges into the
    /// destination paragraph instead of creating a new one).
    pub open_end: bool,
    pub plain_text: String,
}

impl Fragment {
    /// Serialise to .docx bytes (for the system clipboard marker). `open_end` travels as
    /// a document variable.
    pub fn to_docx_bytes(&self) -> Result<Vec<u8>, aw_docx::DocxError> {
        clipboard::fragment_to_docx(self)
    }

    /// Read a fragment written by [`Fragment::to_docx_bytes`] (any .docx works: it becomes
    /// a closed-end fragment of the whole document).
    pub fn from_docx_bytes(bytes: &[u8]) -> Result<Fragment, aw_docx::DocxError> {
        clipboard::fragment_from_docx(bytes)
    }

    /// Simple semantic HTML with inline CSS, for other applications (`text/html`).
    pub fn to_html(&self) -> String {
        clipboard::fragment_to_html(self)
    }

    /// A fragment holding plain text (one paragraph per line; the last line open).
    pub fn from_plain_text(text: &str) -> Fragment {
        clipboard::fragment_from_text(text)
    }
}

/// How [`document_plain_text`] writes the characters a line of plain text has no plain
/// form for. The default is Word's Plain Text: page and line breaks end the line, optional
/// hyphens are left out and a non-breaking hyphen is a hyphen. A file that was plain text
/// to begin with keeps the control characters it had (a form feed stays a form feed).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlainTextOptions {
    /// Page breaks as form feeds (U+000C) instead of line ends.
    pub page_breaks_as_form_feeds: bool,
    /// Manual line breaks as vertical tabs (U+000B) instead of line ends.
    pub line_breaks_as_vertical_tabs: bool,
    /// Optional hyphens kept as U+00AD.
    pub keep_soft_hyphens: bool,
    /// Non-breaking hyphens kept as U+2011.
    pub keep_non_breaking_hyphens: bool,
    /// Hidden text is written too (Word writes it only while hidden text is shown).
    pub show_hidden: bool,
}

/// The main text as Save As Plain Text writes it, by the text clipboard's rules: what
/// the final view shows (no tracked deletions, moved-from or hidden text), list numbers
/// and bullets as text, table cells separated by tabs. Lines end with '\n'.
pub fn document_plain_text(doc: &Document, opts: &PlainTextOptions) -> String {
    clipboard::document_plain_text(doc, opts)
}

/// [`document_plain_text`] with what its U+FFFDs and line ends were in the plain-text
/// file the document was read from, so a save writes each back where its character is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MarkedPlainText {
    pub text: String,
    /// One entry per U+FFFD of `text`, in order: the bytes it stands for, or `None` for
    /// a U+FFFD that was typed, pasted from elsewhere or really is in the file.
    pub raw: Vec<Option<std::sync::Arc<aw_model::RawBytes>>>,
    /// One entry per '\n' of `text`, in order: the line end of the paragraph it ends,
    /// or `None` (a new paragraph, a line break, a table row: the file's usual one).
    pub ends: Vec<Option<aw_model::TextLineEnd>>,
}

/// [`document_plain_text`], with each U+FFFD's bytes and each paragraph's line end
/// ([`MarkedPlainText`]).
pub fn document_plain_text_marked(doc: &Document, opts: &PlainTextOptions) -> MarkedPlainText {
    clipboard::document_plain_text_marked(doc, opts)
}

/// The editor for one document.
pub struct Editor {
    pub doc: Document,
    pub sel: Selection,
    pub autocorrect: AutoCorrectOptions,
    /// Editing options (smart cut and paste, hidden text display).
    pub options: EditOptions,
    st: core::State,
}

impl Editor {
    pub fn new(doc: Document) -> Self {
        core::new_editor(doc)
    }

    /// Changes whenever the document changes (layout/cache key, dirty tracking).
    pub fn revision(&self) -> u64 {
        self.st.revision
    }

    pub fn is_dirty(&self) -> bool {
        self.st.state != self.st.saved_state
    }

    pub fn mark_saved(&mut self) {
        self.mark_saved_impl();
    }

    // --- caret & selection --------------------------------------------------------------

    pub fn move_caret(&mut self, m: Move, extend: bool, layout: &LayoutDoc) {
        self.move_caret_impl(m, extend, layout);
    }

    pub fn set_caret(&mut self, pos: DocPos, affinity: Affinity, extend: bool) {
        self.set_caret_impl(pos, affinity, extend);
    }

    /// Double-click: word (with trailing space). Triple-click: paragraph.
    pub fn select_word_at(&mut self, pos: &DocPos) {
        self.select_word_at_impl(pos);
    }

    pub fn select_paragraph_at(&mut self, pos: &DocPos) {
        self.select_paragraph_at_impl(pos);
    }

    /// Ctrl+click.
    pub fn select_sentence_at(&mut self, pos: &DocPos) {
        self.select_sentence_at_impl(pos);
    }

    /// Selection bar click: one line.
    pub fn select_line(&mut self, layout: &LayoutDoc, line: aw_layout::LineIdx, extend: bool) {
        self.select_line_impl(layout, line, extend);
    }

    pub fn select_all(&mut self) {
        self.select_all_impl();
    }

    /// While dragging after a double/triple click: extend by whole words/paragraphs.
    pub fn extend_by_unit(&mut self, to: &DocPos, unit: SelectUnit) {
        self.extend_by_unit_impl(to, unit);
    }

    /// Enter/leave header-footer or note editing: moves the caret into `story`.
    pub fn enter_story(&mut self, story: StoryId) {
        self.enter_story_impl(story);
    }

    pub fn selected_text(&self) -> String {
        self.selected_text_impl()
    }

    // --- typing ---------------------------------------------------------------------------

    /// Type text (replaces the selection; runs AutoCorrect/AutoFormat on delimiters).
    pub fn type_text(&mut self, text: &str) {
        self.type_text_impl(text);
    }

    /// Insert text verbatim (no AutoCorrect), e.g. from Insert Symbol.
    pub fn insert_text(&mut self, text: &str) {
        self.insert_text_impl(text);
    }

    pub fn insert_break(&mut self, kind: BreakKind) {
        self.insert_break_impl(kind);
    }

    pub fn delete(&mut self, kind: DeleteKind) {
        self.delete_impl(kind);
    }

    /// Tab / Shift+Tab with list, table and indent semantics.
    pub fn tab(&mut self, shift: bool) {
        self.tab_impl(shift);
    }

    // IME preedit is handled by the app; commit goes through `type_text`.

    // --- character formatting -------------------------------------------------------------

    pub fn toggle(&mut self, t: Toggle) {
        self.toggle_impl(t);
    }

    pub fn set_font(&mut self, family: &str) {
        self.set_font_impl(family);
    }

    /// Points (1..=1638, half-point precision).
    pub fn set_size(&mut self, pt: f32) {
        self.set_size_impl(pt);
    }

    /// Ctrl+Shift+> / < (Word's size list) and Ctrl+] / [ (1 pt).
    pub fn grow_font(&mut self, grow: bool, by_one_point: bool) {
        self.grow_font_impl(grow, by_one_point);
    }

    /// None = Automatic.
    pub fn set_color(&mut self, color: Option<aw_model::ColorRef>) {
        self.set_color_impl(color);
    }

    /// None = No Color.
    pub fn set_highlight(&mut self, h: Option<Highlight>) {
        self.set_highlight_impl(h);
    }

    pub fn set_underline(&mut self, style: Option<UnderlineStyle>) {
        self.set_underline_impl(style);
    }

    /// Apply arbitrary run properties (Font dialog). `f` edits a copy of each span's props.
    pub fn apply_run_props(&mut self, f: &dyn Fn(&mut RunProps)) {
        self.apply_run_props_impl(f);
    }

    /// Ctrl+Space / Clear All Formatting (char formatting; with whole paragraphs also
    /// resets the paragraph to Normal like Word's Clear All Formatting button).
    pub fn clear_formatting(&mut self, include_paragraph: bool) {
        self.clear_formatting_impl(include_paragraph);
    }

    pub fn change_case(&mut self, c: CaseChange) {
        self.change_case_impl(c);
    }

    /// Format Painter: copy from the caret/selection; `sticky` = double-click mode.
    pub fn copy_format(&mut self, sticky: bool) {
        self.copy_format_impl(sticky);
    }

    /// Apply copied format to the selection; returns false when painter is no longer armed.
    pub fn paste_format(&mut self) -> bool {
        self.paste_format_impl()
    }

    pub fn format_painter_armed(&self) -> bool {
        self.st.painter.is_some()
    }

    pub fn cancel_format_painter(&mut self) {
        self.st.painter = None;
    }

    // --- paragraph formatting -------------------------------------------------------------

    pub fn set_alignment(&mut self, jc: Justify) {
        self.set_alignment_impl(jc);
    }

    /// Apply arbitrary paragraph properties to every selected paragraph (Paragraph dialog,
    /// spacing/indent spin boxes, line-spacing menu, keep options, shading/borders).
    pub fn apply_para_props(&mut self, f: &dyn Fn(&mut ParaProps)) {
        self.apply_para_props_impl(f);
    }

    /// Increase/Decrease Indent buttons (list level when in a list, else 0.5" steps on
    /// left indent snapping to default tab stops).
    pub fn indent(&mut self, increase: bool) {
        self.indent_impl(increase);
    }

    /// Apply a style by id or built-in name (adds the built-in on first use). Paragraph
    /// styles apply to whole paragraphs; character styles to the selection/word.
    pub fn apply_style(&mut self, style: &str) {
        self.apply_style_impl(style);
    }

    pub fn toggle_list(&mut self, kind: ListKind) {
        self.toggle_list_impl(kind);
    }

    pub fn set_list_level(&mut self, ilvl: u8) {
        self.set_list_level_impl(ilvl);
    }

    /// Restart numbering at 1 / continue previous list.
    pub fn restart_numbering(&mut self, restart: bool) {
        self.restart_numbering_impl(restart);
    }

    /// Current paragraph's numbering, if any.
    pub fn current_numbering(&self) -> Option<NumRef> {
        self.current_numbering_impl()
    }

    // --- sections / page setup ------------------------------------------------------------

    /// Edit the section(s) containing the selection (margins, size, orientation, columns,
    /// page-number format, title page...).
    pub fn apply_section_props(&mut self, f: &dyn Fn(&mut SectionProps)) {
        self.apply_section_props_impl(f);
    }

    /// Section of the caret.
    pub fn current_section(&self) -> SectionProps {
        self.current_section_impl()
    }

    /// Open (creating if missing) the header or footer of the caret's section for editing;
    /// `kind` = default/first/even. Returns the story to edit.
    pub fn edit_header_footer(&mut self, footer: bool, kind: aw_model::HdrFtrKind) -> StoryId {
        self.edit_header_footer_impl(footer, kind)
    }

    /// Insert > Page Number: put a PAGE field (aligned) into the header/footer.
    pub fn insert_page_number(&mut self, footer: bool, jc: Justify) {
        self.insert_page_number_impl(footer, jc);
    }

    // --- objects --------------------------------------------------------------------------

    pub fn insert_table(&mut self, rows: usize, cols: usize) {
        self.insert_table_impl(rows, cols);
    }

    pub fn table_edit(&mut self, op: TableEdit) {
        self.table_edit_impl(op);
    }

    /// Insert a picture; `size_pt` = displayed size (the app fits it to the text width).
    pub fn insert_image(&mut self, bytes: Vec<u8>, ext: &str, size_pt: (f32, f32), name: &str) {
        self.insert_image_impl(bytes, ext, size_pt, name);
    }

    /// Resize the selected/at-caret image.
    pub fn resize_image(&mut self, pos: &DocPos, size_pt: (f32, f32)) {
        self.resize_image_impl(pos, size_pt);
    }

    /// Ctrl+K: link the selection (or insert `display` text) to `url` / bookmark anchor.
    pub fn insert_hyperlink(&mut self, url: &str, display: Option<&str>) {
        self.insert_hyperlink_impl(url, display);
    }

    pub fn remove_hyperlink(&mut self) {
        self.remove_hyperlink_impl();
    }

    /// Hyperlink under a position (for Ctrl+click / tooltips).
    pub fn hyperlink_at(&self, pos: &DocPos) -> Option<aw_model::Hyperlink> {
        self.hyperlink_at_impl(pos)
    }

    pub fn insert_field(&mut self, kind: aw_model::FieldKind) {
        self.insert_field_impl(kind);
    }

    // --- clipboard ------------------------------------------------------------------------

    pub fn copy(&self) -> Option<Fragment> {
        self.copy_impl()
    }

    pub fn cut(&mut self) -> Option<Fragment> {
        self.cut_impl()
    }

    pub fn paste(&mut self, frag: &Fragment, mode: PasteMode) {
        self.paste_impl(frag, mode);
    }

    /// Paste plain text (external clipboard / Ctrl+Shift+V): lines become paragraphs.
    pub fn paste_text(&mut self, text: &str) {
        self.paste_text_impl(text);
    }

    // --- undo -----------------------------------------------------------------------------

    pub fn undo(&mut self) -> bool {
        self.undo_impl()
    }

    pub fn redo(&mut self) -> bool {
        self.redo_impl()
    }

    /// Ctrl+Y / F4 when nothing to redo: repeat the last repeatable command. Returns
    /// whether there was a command to repeat ("Can't Repeat" otherwise).
    pub fn repeat(&mut self) -> bool {
        self.repeat_impl()
    }

    pub fn can_undo(&self) -> bool {
        self.st.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.st.history.can_redo()
    }

    /// Label for the Undo tooltip ("Undo Typing", "Undo Bold"...).
    pub fn undo_label(&self) -> Option<String> {
        self.st.history.undo_label().map(|l| format!("Undo {l}"))
    }

    /// Label for the Redo tooltip ("Redo Typing"...).
    pub fn redo_label(&self) -> Option<String> {
        self.st.history.redo_label().map(|l| format!("Redo {l}"))
    }

    /// Action names for the Undo drop-down, newest first ("Typing", "Bold", ...).
    pub fn undo_labels(&self) -> Vec<String> {
        self.st.history.undo_labels()
    }

    /// Undo the `n` most recent actions (Undo drop-down); returns how many were undone.
    pub fn undo_many(&mut self, n: usize) -> usize {
        (0..n).take_while(|_| self.undo()).count()
    }

    /// Label for the Repeat button ("Repeat Bold"), `None` = "Can't Repeat".
    pub fn repeat_label(&self) -> Option<String> {
        self.repeat_label_impl()
    }

    /// Discard a pending format (Esc).
    pub fn clear_pending_format(&mut self) {
        self.st.pending = None;
    }

    /// Apply an app-defined change that has no dedicated command (table style options,
    /// cell shading and borders, numbering formats, odd/even headers, document
    /// properties...) as **one undo record** named `label` (Word's action name, e.g.
    /// "Table Style Options"). `f` receives the document and the selection. It must leave
    /// the model valid; it is meant for property edits, not text edits. The selection is
    /// clamped before and after; nothing is recorded when the document did not change.
    pub fn edit_document(&mut self, label: &str, f: &mut dyn FnMut(&mut Document, &mut Selection)) {
        self.sanitize_selection();
        self.command(label, |ed| f(&mut ed.doc, &mut ed.sel));
        self.sanitize_selection();
    }

    // --- find / replace -------------------------------------------------------------------

    pub fn find_all(&self, query: &str, opts: &FindOptions) -> Vec<FindHit> {
        self.find_all_impl(query, opts)
    }

    /// Select the next (or previous) match after the selection; wraps. Returns the hit.
    pub fn find_next(
        &mut self,
        query: &str,
        opts: &FindOptions,
        backwards: bool,
    ) -> Option<FindHit> {
        self.find_next_impl(query, opts, backwards)
    }

    /// Replace the selection if it matches `query`, then select the next match.
    pub fn replace_next(&mut self, query: &str, with: &str, opts: &FindOptions) -> Option<FindHit> {
        self.replace_next_impl(query, with, opts)
    }

    /// One undo step; returns the number of replacements. See
    /// [`Editor::replace_all_report`] for how a selection limits it.
    pub fn replace_all(&mut self, query: &str, with: &str, opts: &FindOptions) -> usize {
        self.replace_all_impl(query, with, opts).replaced
    }

    /// Replace All as Word does it: the whole document (main text, then headers,
    /// footers and notes), unless the user selected text that is not itself a match (a
    /// word copied into Find what, or a selection Find Next made, still covers the whole
    /// document). Then only the selection is searched and the report says how many
    /// matches the rest of the document holds; Replace All again with the same search and
    /// the selection unchanged replaces those (Word's "search the remainder").
    pub fn replace_all_report(
        &mut self,
        query: &str,
        with: &str,
        opts: &FindOptions,
    ) -> ReplaceAllReport {
        self.replace_all_impl(query, with, opts)
    }

    /// The user answered No (or Esc) to "Do you want to search the remainder of the
    /// document?" after a Replace All limited to the selection: the next Replace All
    /// searches the selection again (and asks again), as in Word, instead of replacing
    /// the rest of the document.
    pub fn decline_replace_remainder(&mut self) {
        self.st.replace_rest = None;
    }

    /// The document changed outside the editor's commands (File > Info properties):
    /// a new revision, so caches and AutoRecover see the change. Not an undo step.
    pub fn note_external_change(&mut self) {
        self.st.revision += 1;
    }

    // --- queries --------------------------------------------------------------------------

    pub fn selection_format(&self) -> SelectionFormat {
        self.selection_format_impl()
    }

    /// Word count for the whole document (or the selection when not a caret).
    pub fn counts(&self, layout: Option<&LayoutDoc>, selection_only: bool) -> Counts {
        self.counts_impl(layout, selection_only)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectUnit {
    Char,
    Word,
    Paragraph,
    Line,
}
