//! Every [`AppCommand`] mapped onto `aw_edit::Editor`.
//!
//! [`classify`] sorts each variant (without a wildcard arm, so a new variant does not
//! compile until it is placed): shell commands are handled by the window and never reach
//! the host; host commands are applied here; the few that are not implemented yet return
//! `Unavailable` with a clear message, and `supports()` hides them from the ribbon (Word's
//! P0 rule: hide unimplemented commands rather than disabling them).

use std::sync::Arc;

use aw_edit::{BreakKind, FindHit, FindOptions, ListKind, Move, Toggle};
use aw_model::{
    Block, BlockPath, Border, CellVAlign, ColorRef, ColorVal, Columns, DocPos, Document, FieldKind,
    FontSpec, HdrFtrKind, HeightRule, Hyperlink, InlineObject, Justify, LineRule, MarkerKind,
    NoteId, NoteKind, NumFmt, ParaBorders, ParaProps, RunProps, SectionProps, SectionStart,
    Selection, Shading, StoryId, Table, TableBorders, TableWidth, ThemeColorRef, ThemeFont,
    UnderlineStyle, pt_to_twips,
};

use super::clipboard::{self, PasteSource};
use super::files;
use super::host::{EditorHost, in_header_footer};
use super::state;
use crate::command::{
    AppCommand, ApplyTo, AutoFitKind, BorderChoice, BulletChoice, CaseChange, CellVertical,
    ColorChoice, ColumnPreset, EditingMode, FieldInsert, FindQuery, GoToKind, GoToTarget,
    HeaderFooterPreset, MarginPreset, MultilevelChoice, NumberStyle, NumberingChoice, Orientation,
    PageNumberPosition, PageSetupSettings, PasteMode, TableDeleteKind, TableSelectKind,
    TableStyleOption, TocStyle, VerticalAlignment,
};
use crate::host::{CommandOutcome, HostQuestion};

/// Who handles a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The window handles it (files, dialogs, view); `apply` returns `Ignored`.
    Shell,
    /// Applied by the host.
    Host,
    /// Recognised but not implemented yet: hidden, and `Unavailable` with this text.
    NotYet(&'static str),
}

/// Sort a command. Exhaustive on purpose: a new variant must be placed here.
pub fn classify(cmd: &AppCommand) -> Kind {
    use AppCommand as C;
    use Kind::{Host, NotYet, Shell};
    match cmd {
        C::NewDocument
        | C::NewFromTemplate(_)
        | C::NewFromTemplateFile(_)
        | C::ShowBackstage(_)
        | C::CloseBackstage
        | C::OpenFileDialog
        | C::OpenPath(_)
        | C::Save
        | C::SaveAs
        | C::SaveAsFormat(_)
        | C::SaveTo { .. }
        | C::ExportPdf
        | C::ExportPdfTo { .. }
        | C::Print
        | C::PrintDocument(_)
        | C::CloseDocument
        | C::Options
        | C::ToggleAutoSave
        | C::RenameDocument
        | C::Help
        | C::KeyboardShortcuts
        | C::About
        | C::SetTheme(_)
        | C::FontDialog
        | C::FocusFontName
        | C::FocusFontSize
        | C::MoreColors
        | C::LineSpacingOptions
        | C::ParagraphDialog
        | C::Find
        | C::AdvancedFind
        | C::Replace
        | C::GoTo
        | C::InsertTableDialog
        | C::InsertPicture
        | C::InsertLink
        | C::SymbolDialog
        | C::CustomMargins
        | C::MorePaperSizes
        | C::PageSetupDialog
        | C::WordCount
        | C::LanguageDialog
        | C::Focus
        | C::ToggleRuler
        | C::ToggleTableGridlines
        | C::ToggleNavigationPane
        | C::Zoom(_)
        | C::ZoomDialog
        | C::ToggleRibbon
        | C::SetRibbonMode(_)
        | C::FocusSearch => Shell,
        // A second window on the same document needs a shared document between views;
        // each window has its own process and document, so the button is hidden.
        C::NewWindow => NotYet("New Window isn't available yet: each document has one window."),
        // There is no feedback channel to send it to yet.
        C::Feedback => NotYet("Feedback isn't available yet."),
        // Word's View > Gridlines is the drawing grid for shapes, which has nothing to
        // align here yet; table gridlines are Table Layout > View Gridlines.
        C::ToggleGridlines => NotYet("Gridlines (the drawing grid) isn't available yet."),

        // Forwarded by the shell after it updates its own view state.
        C::SetView(crate::command::ViewMode::PrintLayout)
        | C::ShowMarks
        | C::Escape
        | C::ContextMenu
        | C::SetEditingMode(EditingMode::Editing | EditingMode::Viewing) => Host,
        // F6 would move the keyboard between the page, the status bar and the ribbon;
        // nothing does that yet, so the shortcut says so instead of doing nothing.
        C::CycleFocus { reverse: false } => NotYet("Next Pane isn't available yet."),
        C::CycleFocus { reverse: true } => NotYet("Previous Pane isn't available yet."),
        // Only Print Layout is drawn; the other views would look selected and change
        // nothing, so they are hidden.
        C::SetView(mode) => NotYet(match mode {
            crate::command::ViewMode::ReadMode => "Read Mode isn't available yet.",
            crate::command::ViewMode::WebLayout => "Web Layout isn't available yet.",
            crate::command::ViewMode::Outline => "Outline view isn't available yet.",
            _ => "Draft view isn't available yet.",
        }),
        C::SetEditingMode(EditingMode::Reviewing) => {
            NotYet("Reviewing isn't available yet: tracked changes can't be recorded.")
        }

        C::Undo | C::UndoMany(_) | C::Redo | C::Repeat => Host,
        // The File Conversion answer, taken by EditorHost::apply for the next save.
        C::TextFileEncoding { .. } => Host,
        C::Cut | C::Copy | C::FormatPainter { .. } | C::CopyFormat | C::PasteFormat => Host,
        C::Paste {
            mode: PasteMode::Picture,
            ..
        } => NotYet("Paste as Picture isn't available yet. Use Paste or Keep Text Only."),
        C::Paste { .. } => Host,
        C::PasteSpecial => NotYet("Paste Special isn't available yet."),
        C::ClipboardPane => NotYet("The Clipboard pane isn't available yet."),

        C::SetFont(_)
        | C::SetFontSize(_)
        | C::GrowFont
        | C::ShrinkFont
        | C::GrowFontOnePoint
        | C::ShrinkFontOnePoint
        | C::ChangeCase(_)
        | C::CycleCase
        | C::ClearFormatting
        | C::ClearCharacterFormatting
        | C::Bold
        | C::Italic
        | C::Underline
        | C::SetUnderline(_)
        | C::UnderlineColor(_)
        | C::WordUnderline
        | C::DoubleUnderline
        | C::Strikethrough
        | C::DoubleStrikethrough
        | C::Subscript
        | C::Superscript
        | C::SmallCaps
        | C::AllCaps
        | C::Hidden
        | C::Highlight(_)
        | C::FontColor(_)
        | C::ApplyFont(_) => Host,
        C::TextEffect(_) => NotYet("Text effects are shown and kept, but can't be applied yet."),

        C::Bullets(_)
        | C::Numbering(_)
        | C::Multilevel(_)
        | C::ChangeListLevel(_)
        | C::RestartNumbering
        | C::ContinueNumbering
        | C::DecreaseIndent
        | C::IncreaseIndent
        | C::HangingIndent
        | C::RemoveHangingIndent
        | C::Align(_)
        | C::LineSpacing(_)
        | C::ToggleSpaceBefore
        | C::ToggleSpaceAfter
        | C::Shading(_)
        | C::ApplyParagraph(_)
        | C::ResetParagraph
        | C::SetIndentLeft(_)
        | C::SetIndentRight(_)
        | C::SetSpaceBefore(_)
        | C::SetSpaceAfter(_)
        | C::Promote
        | C::Demote
        | C::MoveParagraphUp
        | C::MoveParagraphDown => Host,
        C::Borders(BorderChoice::DiagonalDown | BorderChoice::DiagonalUp) => {
            NotYet("Diagonal borders aren't available yet.")
        }
        C::Borders(BorderChoice::HorizontalLine) => NotYet("Horizontal Line isn't available yet."),
        C::Borders(_) => Host,
        C::DefineList => NotYet("Define New List isn't available yet."),
        C::SetNumberingValue => NotYet("Set Numbering Value isn't available yet."),
        C::Sort | C::SortTable => NotYet("Sort isn't available yet."),
        C::BordersAndShading => NotYet("The Borders and Shading dialog isn't available yet."),

        C::ApplyStyle(_) | C::UpdateStyleToMatch(_) => Host,
        C::StylesPane | C::ApplyStylesPane => NotYet("The Styles pane isn't available yet."),
        C::CreateStyle => NotYet("Create a Style isn't available yet."),
        C::ModifyStyle(_) => NotYet("Modify Style isn't available yet."),

        C::FindNext
        | C::FindPrevious
        | C::FindWith(_)
        | C::SearchDocument(_)
        | C::ClearSearch
        | C::ReplaceOne(_)
        | C::ReplaceAll(_)
        | C::ReplaceRemainder(_)
        | C::GoToTarget(_)
        | C::GoToHeading(_)
        | C::GoToSearchResult(_)
        | C::GoBack
        | C::SelectAll => Host,
        C::SelectObjects => NotYet("Select Objects isn't available yet."),
        C::SelectSimilarFormatting => {
            NotYet("Select Text with Similar Formatting isn't available yet.")
        }

        C::InsertBlankPage
        | C::InsertPageBreak
        | C::InsertColumnBreak
        | C::InsertLineBreak
        | C::InsertTextWrappingBreak
        | C::InsertSectionBreak(_)
        | C::InsertTable { .. }
        | C::InsertPictureFile(_)
        | C::ApplyHyperlink(_)
        | C::RemoveLink
        | C::OpenLink
        | C::InsertHeader(_)
        | C::InsertFooter(_)
        | C::EditHeader
        | C::EditFooter
        | C::RemoveHeader
        | C::RemoveFooter
        | C::InsertPageNumber(_)
        | C::RemovePageNumbers
        | C::InsertDateTime
        | C::UpdateFields
        | C::InsertSymbol(_)
        | C::ToggleUnicode => Host,
        C::InsertField(FieldInsert::Empty) => NotYet("Field codes can't be edited yet."),
        C::InsertField(_) => Host,
        C::ConvertTextToTable => NotYet("Convert Text to Table isn't available yet."),
        C::InsertBookmark => NotYet("Bookmarks are kept, but can't be inserted yet."),
        C::NewComment => NotYet("Comments are kept, but can't be added yet."),
        C::InsertTextBox => NotYet("Text boxes are kept, but can't be inserted yet."),
        C::FormatPageNumbers => NotYet("Format Page Numbers isn't available yet."),
        C::ToggleFieldCodes | C::ToggleAllFieldCodes => NotYet("Field codes can't be shown yet."),

        C::Margins(_)
        | C::Orientation(_)
        | C::PageSize(_)
        | C::Columns(_)
        | C::ApplyPageSetup(_) => Host,
        C::MoreColumns => NotYet("More Columns isn't available yet. Use the Columns presets."),

        C::InsertTableOfContents(_) | C::UpdateTableOfContents | C::RemoveTableOfContents => Host,
        C::InsertFootnote
        | C::InsertEndnote
        | C::NextFootnote
        | C::PreviousFootnote
        | C::NextEndnote
        | C::PreviousEndnote => Host,
        C::ShowNotes => NotYet("Show Notes isn't available yet."),

        C::Spelling | C::SetProofingLanguage(_) => Host,
        // Tracked changes are always shown as final; the markup views are not drawn.
        C::DisplayForReview(_) => {
            NotYet("Tracked changes are shown as final; other markup views aren't available yet.")
        }
        C::Thesaurus => NotYet("The Thesaurus isn't available yet."),
        C::DeleteComment
        | C::DeleteAllComments
        | C::PreviousComment
        | C::NextComment
        | C::ShowComments => NotYet("Comments are kept, but can't be shown or edited yet."),
        C::TrackChanges
        | C::AcceptChange(_)
        | C::RejectChange(_)
        | C::PreviousChange
        | C::NextChange => NotYet(
            "Tracked changes are shown as final; they can't be recorded, accepted or rejected yet.",
        ),

        C::TableBorders(BorderChoice::DiagonalDown | BorderChoice::DiagonalUp) => {
            NotYet("Diagonal borders aren't available yet.")
        }
        C::TableBorders(BorderChoice::HorizontalLine) => {
            NotYet("Horizontal Line isn't available yet.")
        }
        C::TableSelect(_)
        | C::InsertRowAbove
        | C::InsertRowBelow
        | C::InsertColumnLeft
        | C::InsertColumnRight
        | C::MergeCells
        | C::SplitTable
        | C::AutoFit(_)
        | C::DistributeRows
        | C::DistributeColumns
        | C::CellAlignment { .. }
        | C::RepeatHeaderRows
        | C::ToggleTableStyleOption(_)
        | C::ApplyTableStyle(_)
        | C::TableShading(_)
        | C::TableBorders(_)
        | C::SetRowHeight(_)
        | C::SetColumnWidth(_) => Host,
        C::TableDelete(TableDeleteKind::Cells) => {
            NotYet("Delete Cells isn't available yet. Delete rows or columns instead.")
        }
        C::TableDelete(_) => Host,
        C::TableProperties => NotYet("Table Properties isn't available yet."),

        C::CloseHeaderFooter
        | C::GoToHeader
        | C::GoToFooter
        | C::PreviousHeaderFooter
        | C::NextHeaderFooter
        | C::LinkToPrevious
        | C::DifferentFirstPage
        | C::DifferentOddEvenPages
        | C::ShowDocumentText
        | C::SetHeaderDistance(_)
        | C::SetFooterDistance(_) => Host,
        C::InsertAlignmentTab => NotYet("Alignment tabs aren't available yet."),

        C::ResetPicture | C::SetPictureHeight(_) | C::SetPictureWidth(_) => Host,
        C::PictureAltText => NotYet("Alt Text can't be edited yet."),
        C::CropPicture => NotYet("Crop isn't available yet."),
    }
}

/// "Page X of Y, Bold Numbers": `Page {PAGE} of {NUMPAGES}` with the two numbers bold.
fn insert_page_x_of_y(ed: &mut aw_edit::Editor) {
    ed.insert_text("Page ");
    let p1 = ed.sel.focus.clone();
    ed.insert_field(FieldKind::Page);
    let p2 = ed.sel.focus.clone();
    ed.insert_text(" of ");
    let p3 = ed.sel.focus.clone();
    ed.insert_field(FieldKind::NumPages);
    let p4 = ed.sel.focus.clone();
    for (a, b) in [(p1, p2), (p3, p4.clone())] {
        ed.sel = Selection {
            anchor: a,
            focus: b,
            affinity: aw_model::Affinity::Downstream,
            cells: None,
        };
        ed.apply_run_props(&|rp| rp.bold = Some(true));
    }
    ed.sel = Selection {
        anchor: p4.clone(),
        focus: p4,
        affinity: aw_model::Affinity::Downstream,
        cells: None,
    };
}

/// `DocumentHost::supports`: everything except the not-yet-implemented commands.
pub fn supported(cmd: &AppCommand) -> bool {
    !matches!(classify(cmd), Kind::NotYet(_))
}

/// The byte range and target of the hyperlink at `offset` (inside it, or right after it,
/// as for a caret at the end of the link).
pub(crate) fn link_range(
    p: &aw_model::Paragraph,
    offset: u32,
) -> Option<(std::ops::Range<u32>, Arc<aw_model::Hyperlink>)> {
    let spans: Vec<_> = p
        .spans_with_ranges()
        .map(|(r, s)| (r, s.link.clone()))
        .collect();
    let idx = spans
        .iter()
        .position(|(r, l)| l.is_some() && r.start <= offset && offset < r.end)
        .or_else(|| {
            spans
                .iter()
                .position(|(r, l)| l.is_some() && r.start < offset && offset <= r.end)
        })?;
    let link = spans[idx].1.clone()?;
    let (mut lo, mut hi) = (idx, idx);
    while lo > 0 && spans[lo - 1].1.as_deref() == Some(&*link) {
        lo -= 1;
    }
    while hi + 1 < spans.len() && spans[hi + 1].1.as_deref() == Some(&*link) {
        hi += 1;
    }
    Some((spans[lo].0.start..spans[hi].0.end, link))
}

/// Find options from a Find query.
pub fn find_options(q: &FindQuery) -> FindOptions {
    FindOptions {
        match_case: q.match_case,
        whole_word: q.whole_words,
        all_stories: false,
        match_prefix: q.match_prefix,
        match_suffix: q.match_suffix,
        ignore_punctuation: q.ignore_punctuation,
        ignore_white_space: q.ignore_white_space,
        use_wildcards: q.use_wildcards,
    }
}

/// Index of the hit the selection is on.
pub fn current_hit(hits: &[FindHit], sel: &Selection) -> Option<usize> {
    if sel.is_caret() {
        return None;
    }
    let (a, b) = if (sel.anchor.path.clone(), sel.anchor.offset)
        <= (sel.focus.path.clone(), sel.focus.offset)
    {
        (&sel.anchor, &sel.focus)
    } else {
        (&sel.focus, &sel.anchor)
    };
    hits.iter().position(|h| {
        h.story == a.story
            && h.path == a.path
            && a.path == b.path
            && h.range.start == a.offset
            && h.range.end == b.offset
    })
}

/// A colour picker choice as a model colour (`None` = Automatic / No Color).
pub fn color_ref(choice: ColorChoice) -> Option<ColorRef> {
    match choice {
        ColorChoice::Automatic | ColorChoice::NoColor => None,
        ColorChoice::Rgb(rgb) => Some(ColorRef::rgb(rgb & 0xFF_FFFF)),
        ColorChoice::Theme {
            color,
            tint,
            shade,
            rgb,
        } => Some(ColorRef {
            val: ColorVal::Rgb(rgb & 0xFF_FFFF),
            theme: Some(ThemeColorRef { color, tint, shade }),
        }),
    }
}

/// Run-font spec for the theme body/heading font (what `+Body`/`+Headings` apply).
pub fn theme_font_spec(major: bool) -> FontSpec {
    let (a, ea, cs) = if major {
        (
            ThemeFont::MajorHAnsi,
            ThemeFont::MajorEastAsia,
            ThemeFont::MajorBidi,
        )
    } else {
        (
            ThemeFont::MinorHAnsi,
            ThemeFont::MinorEastAsia,
            ThemeFont::MinorBidi,
        )
    };
    FontSpec {
        ascii_theme: Some(a),
        h_ansi_theme: Some(a),
        east_asia_theme: Some(ea),
        cs_theme: Some(cs),
        ..FontSpec::default()
    }
}

/// `w:lvlText`, format and alignment of a Numbering Library entry.
pub fn number_style_level(style: NumberStyle) -> (NumFmt, &'static str, Justify) {
    match style {
        NumberStyle::DecimalPeriod => (NumFmt::Decimal, "%1.", Justify::Left),
        NumberStyle::DecimalParen => (NumFmt::Decimal, "%1)", Justify::Left),
        NumberStyle::UpperRoman => (NumFmt::UpperRoman, "%1.", Justify::Right),
        NumberStyle::UpperLetter => (NumFmt::UpperLetter, "%1.", Justify::Left),
        NumberStyle::LowerLetterParen => (NumFmt::LowerLetter, "%1)", Justify::Left),
        NumberStyle::LowerLetter => (NumFmt::LowerLetter, "%1.", Justify::Left),
        NumberStyle::LowerRoman => (NumFmt::LowerRoman, "%1.", Justify::Right),
    }
}

/// The local date and time `(year, month, day, hour, minute)`.
pub fn local_now() -> (i32, u32, u32, u32, u32) {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as libc::time_t)
        .unwrap_or(0);
    // SAFETY: localtime_r writes into `tm`, which outlives the call; `t` is valid.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
    if !ok {
        return (1970, 1, 1, 0, 0);
    }
    (
        tm.tm_year + 1900,
        (tm.tm_mon + 1) as u32,
        tm.tm_mday as u32,
        tm.tm_hour as u32,
        tm.tm_min as u32,
    )
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// "10/21/2026" (Alt+Shift+D) or "October 21, 2026" (Date & Time).
pub fn format_date(long: bool, (y, m, d): (i32, u32, u32)) -> String {
    if long {
        format!(
            "{} {d}, {y}",
            MONTHS
                .get(m.saturating_sub(1) as usize)
                .unwrap_or(&"January")
        )
    } else {
        format!("{m}/{d}/{y}")
    }
}

/// "3:07 PM" (Alt+Shift+T).
pub fn format_time(h: u32, min: u32) -> String {
    let (h12, ampm) = match h {
        0 => (12, "AM"),
        1..=11 => (h, "AM"),
        12 => (12, "PM"),
        _ => (h - 12, "PM"),
    };
    format!("{h12}:{min:02} {ampm}")
}

/// Alt+X on `text` before the caret: the byte length to replace and its replacement
/// (hex code → character, or the character before the caret → its hex code).
pub fn toggle_unicode(before: &str) -> Option<(usize, String)> {
    let hex: String = before
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_hexdigit())
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if !hex.is_empty() {
        let mut len = hex.len();
        let prefixed = before[..before.len() - len].ends_with("U+")
            || before[..before.len() - len].ends_with("u+");
        if let Ok(v) = u32::from_str_radix(&hex, 16)
            && let Some(c) = char::from_u32(v)
            && (v >= 0x20 || v == 0x9)
            && !(0xD800..=0xDFFF).contains(&v)
        {
            if prefixed {
                len += 2;
            }
            return Some((len, c.to_string()));
        }
    }
    let c = before.chars().last()?;
    Some((c.len_utf8(), format!("{:04X}", c as u32)))
}

/// Selected table cells: `(story, table path, [(row, cell)])`, from a cell range or the
/// caret's cell.
/// `(story, table path, [(row, cell)])` of a cell selection.
pub type CellSelection = (StoryId, BlockPath, Vec<(usize, usize)>);

/// A table edit applied to the selected cells.
type TableEditFn<'a> = &'a mut dyn FnMut(&mut Document, StoryId, &BlockPath, &[(usize, usize)]);

pub fn selected_cells(doc: &Document, sel: &Selection) -> Option<CellSelection> {
    if let Some(cr) = &sel.cells {
        let t = doc.story(cr.story)?.block(&cr.table)?.as_table()?;
        let (r0, r1) = (cr.first_row.min(cr.last_row), cr.first_row.max(cr.last_row));
        let (c0, c1) = (cr.first_col.min(cr.last_col), cr.first_col.max(cr.last_col));
        let mut cells = Vec::new();
        for (ri, row) in t.rows.iter().enumerate().skip(r0).take(r1 + 1 - r0) {
            let mut col = row.props.grid_before.unwrap_or(0) as usize;
            for (ci, cell) in row.cells.iter().enumerate() {
                let span = cell.props.grid_span.unwrap_or(1).max(1) as usize;
                if col <= c1 && col + span > c0 {
                    cells.push((ri, ci));
                }
                col += span;
            }
        }
        return Some((cr.story, cr.table.clone(), cells));
    }
    let pos = &sel.focus;
    let table = pos.path.table_path()?;
    let (r, c) = pos.path.cell()?;
    Some((pos.story, table, vec![(r, c)]))
}

/// The grid columns covered by `cells`.
pub fn grid_columns(t: &Table, cells: &[(usize, usize)]) -> Vec<usize> {
    let mut cols = Vec::new();
    for &(r, c) in cells {
        let Some(row) = t.rows.get(r) else { continue };
        let mut col = row.props.grid_before.unwrap_or(0) as usize;
        for (ci, cell) in row.cells.iter().enumerate() {
            let span = cell.props.grid_span.unwrap_or(1).max(1) as usize;
            if ci == c {
                cols.extend(col..col + span);
            }
            col += span;
        }
    }
    cols.sort_unstable();
    cols.dedup();
    cols
}

fn table_mut<'a>(doc: &'a mut Document, story: StoryId, path: &BlockPath) -> Option<&'a mut Table> {
    match doc.story_mut(story)?.block_mut(path)? {
        Block::Table(t) => Some(t),
        _ => None,
    }
}

/// Mutable section properties of section `i` (`Document::sections()` order).
pub fn section_props_mut(doc: &mut Document, i: usize) -> Option<&mut SectionProps> {
    let ends: Vec<usize> = doc.sections().iter().map(|(e, _)| *e).collect();
    if i + 1 >= ends.len() {
        return Some(&mut doc.final_section);
    }
    let block = ends[i];
    match Arc::make_mut(doc.body.blocks.get_mut(block)?) {
        Block::Paragraph(p) => p.props.section.as_deref_mut(),
        _ => None,
    }
}

/// Index of the section containing top-level body block `top`.
pub fn section_index(doc: &Document, top: usize) -> usize {
    doc.sections()
        .iter()
        .position(|(end, _)| top <= *end)
        .unwrap_or(0)
}

const SINGLE_BORDER: u16 = 4;

fn border() -> Border {
    Border::single(SINGLE_BORDER)
}

fn nil_border() -> Border {
    Border {
        style: "nil".into(),
        size: 0,
        space: 0,
        color: ColorRef::AUTO,
    }
}

impl EditorHost {
    fn not_yet(msg: &str) -> CommandOutcome {
        CommandOutcome::Unavailable(msg.to_owned())
    }

    /// Apply one command (see the module docs). `DocumentHost::apply` refreshes after.
    pub(crate) fn apply_command(&mut self, cmd: &AppCommand) -> CommandOutcome {
        use AppCommand as C;
        match classify(cmd) {
            Kind::Shell => return CommandOutcome::Ignored,
            Kind::NotYet(msg) => return Self::not_yet(msg),
            Kind::Host => {}
        }
        if self.extras.read_only && cmd.modifies_document() {
            return CommandOutcome::Unavailable(
                "This document is open for viewing. Switch to Editing to make changes.".into(),
            );
        }
        let sel_before = self.editor.sel.clone();
        let rev_before = self.editor.revision();
        let out = self.apply_inner(cmd);
        if self.editor.sel != sel_before || self.editor.revision() != rev_before {
            self.canvas.reveal_caret = true;
            self.canvas.caret_moved();
        }
        if matches!(cmd, C::Bold | C::Italic | C::Underline) {
            // A pending format changes no revision: refresh the ribbon anyway.
            self.invalidate_ribbon();
        }
        out
    }

    fn apply_inner(&mut self, cmd: &AppCommand) -> CommandOutcome {
        use AppCommand as C;
        let ed = &mut self.editor;
        match cmd {
            // ----- View and shell notifications --------------------------------------
            C::SetView(_) => {}
            C::ShowMarks => self.show_marks = !self.show_marks,
            C::SetEditingMode(mode) => {
                self.extras.read_only = *mode == EditingMode::Viewing;
                if self.extras.read_only {
                    // Nothing may change the document now: an armed Format Painter or a
                    // picture resize in progress is dropped.
                    if ed.format_painter_armed() {
                        ed.cancel_format_painter();
                    }
                    self.extras.painter_sticky = false;
                    self.painter_keyboard = false;
                    self.canvas.image_drag = None;
                }
                self.invalidate_ribbon();
            }
            C::Escape => {
                if ed.format_painter_armed() {
                    ed.cancel_format_painter();
                    self.extras.painter_sticky = false;
                    self.painter_keyboard = false;
                } else if in_header_footer(ed) || !matches!(ed.sel.focus.story, StoryId::Body) {
                    // Leave header/footer or note editing.
                    ed.enter_story(StoryId::Body);
                } else {
                    ed.clear_pending_format();
                }
                self.canvas.image_drag = None;
                self.invalidate_ribbon();
            }
            C::ContextMenu => self.canvas.open_context_at_caret = true,

            // ----- Undo ----------------------------------------------------------------
            C::Undo => {
                if !keeping_properties(ed, |ed| ed.undo()) {
                    return CommandOutcome::Unavailable("Can't Undo".into());
                }
            }
            C::UndoMany(n) => {
                keeping_properties(ed, |ed| ed.undo_many(*n));
            }
            C::Redo => {
                if ed.can_redo() {
                    keeping_properties(ed, |ed| ed.redo());
                } else if !ed.repeat() {
                    return CommandOutcome::Unavailable("Can't Repeat".into());
                }
            }
            C::Repeat => {
                if !ed.repeat() {
                    return CommandOutcome::Unavailable("Can't Repeat".into());
                }
            }

            // ----- Clipboard -----------------------------------------------------------
            C::Copy => self.copy(false),
            C::Cut => self.copy(true),
            C::Paste { mode, text } => return self.paste(*mode, text.clone()),
            C::FormatPainter { sticky } => {
                if ed.format_painter_armed() {
                    ed.cancel_format_painter();
                    self.extras.painter_sticky = false;
                } else {
                    ed.copy_format(*sticky);
                    self.extras.painter_sticky = *sticky;
                }
                self.painter_keyboard = false;
                self.invalidate_ribbon();
            }
            C::CopyFormat => {
                ed.copy_format(true);
                self.painter_keyboard = true;
                self.extras.painter_sticky = true;
                self.invalidate_ribbon();
            }
            C::PasteFormat => {
                if !ed.format_painter_armed() {
                    return CommandOutcome::Unavailable(
                        "Copy formatting first with Ctrl+Alt+C.".into(),
                    );
                }
                ed.paste_format();
            }

            // ----- Font -------------------------------------------------------------------
            C::SetFont(name) => match name.as_str() {
                "+Body" => ed.apply_run_props(&|rp| rp.fonts = Some(theme_font_spec(false))),
                "+Headings" => ed.apply_run_props(&|rp| rp.fonts = Some(theme_font_spec(true))),
                n if n.trim().is_empty() => {}
                n => ed.set_font(n.trim()),
            },
            C::SetFontSize(pt) => {
                if pt.is_finite() {
                    ed.set_size(pt.clamp(1.0, 1638.0));
                }
            }
            C::GrowFont => ed.grow_font(true, false),
            C::ShrinkFont => ed.grow_font(false, false),
            C::GrowFontOnePoint => ed.grow_font(true, true),
            C::ShrinkFontOnePoint => ed.grow_font(false, true),
            C::ChangeCase(c) => ed.change_case(match c {
                CaseChange::Sentence => aw_edit::CaseChange::Sentence,
                CaseChange::Lower => aw_edit::CaseChange::Lower,
                CaseChange::Upper => aw_edit::CaseChange::Upper,
                CaseChange::CapitalizeEachWord => aw_edit::CaseChange::Title,
                CaseChange::Toggle => aw_edit::CaseChange::Toggle,
            }),
            C::CycleCase => ed.change_case(aw_edit::CaseChange::Cycle),
            C::ClearFormatting => ed.clear_formatting(true),
            C::ClearCharacterFormatting => ed.clear_formatting(false),
            C::Bold => ed.toggle(Toggle::Bold),
            C::Italic => ed.toggle(Toggle::Italic),
            C::Underline => ed.toggle(Toggle::Underline),
            C::DoubleUnderline => ed.toggle(Toggle::DoubleUnderline),
            C::Strikethrough => ed.toggle(Toggle::Strikethrough),
            C::DoubleStrikethrough => ed.toggle(Toggle::DoubleStrikethrough),
            C::Subscript => ed.toggle(Toggle::Subscript),
            C::Superscript => ed.toggle(Toggle::Superscript),
            C::SmallCaps => ed.toggle(Toggle::SmallCaps),
            C::AllCaps => ed.toggle(Toggle::AllCaps),
            C::Hidden => ed.toggle(Toggle::Hidden),
            C::SetUnderline(style) => ed.set_underline(match style {
                UnderlineStyle::None => None,
                s => Some(s.clone()),
            }),
            C::WordUnderline => {
                let on = self.ribbon.underline == Some(UnderlineStyle::Words);
                ed.set_underline((!on).then_some(UnderlineStyle::Words));
            }
            C::UnderlineColor(choice) => {
                let color = color_ref(*choice);
                ed.apply_run_props(&|rp| {
                    let style = rp
                        .underline
                        .as_ref()
                        .map(|u| u.style.clone())
                        .filter(|s| *s != UnderlineStyle::None)
                        .unwrap_or(UnderlineStyle::Single);
                    rp.underline = Some(aw_model::Underline { style, color });
                });
            }
            C::Highlight(h) => ed.set_highlight(match h {
                aw_model::Highlight::None => None,
                other => Some(*other),
            }),
            C::FontColor(choice) => ed.set_color(color_ref(*choice)),
            C::ApplyFont(f) => {
                let f = f.clone();
                if let Some(family) = &f.family {
                    match family.as_str() {
                        "+Body" | "+Headings" => {
                            let spec = theme_font_spec(family == "+Headings");
                            ed.apply_run_props(&|rp| rp.fonts = Some(spec.clone()));
                        }
                        name if !name.trim().is_empty() => ed.set_font(name.trim()),
                        _ => {}
                    }
                }
                ed.apply_run_props(&|rp| apply_font_settings(rp, &f));
            }

            // ----- Paragraph -------------------------------------------------------------
            C::Bullets(choice) => self.bullets(*choice),
            C::Numbering(choice) => self.numbering(*choice),
            C::Multilevel(choice) => self.multilevel(*choice),
            C::ChangeListLevel(l) => {
                if ed.current_numbering().is_none() {
                    return CommandOutcome::Unavailable("The selection isn't in a list.".into());
                }
                ed.set_list_level((*l).min(8));
            }
            C::RestartNumbering => ed.restart_numbering(true),
            C::ContinueNumbering => ed.restart_numbering(false),
            C::DecreaseIndent => ed.indent(false),
            C::IncreaseIndent => ed.indent(true),
            C::HangingIndent | C::RemoveHangingIndent => {
                let add = matches!(cmd, C::HangingIndent);
                let tab = ed.doc.default_tab_stop();
                let st = state::paragraph_state(&ed.doc, ed);
                let left = pt_to_twips(st.indent_left);
                let hanging = pt_to_twips((-st.first_line).max(0.0));
                ed.apply_para_props(&|p| {
                    if add {
                        p.ind_left = Some((left + tab).min(31680));
                        p.ind_hanging =
                            Some(if hanging > 0 { hanging + tab } else { tab }.min(31680));
                    } else {
                        p.ind_left = Some((left - tab).max(0));
                        p.ind_hanging = Some((hanging - tab).max(0));
                    }
                    p.ind_first_line = None;
                });
            }
            C::Align(j) => ed.set_alignment(*j),
            C::LineSpacing(m) => {
                if m.is_finite() && *m > 0.0 {
                    let line = (m * 240.0).round().clamp(1.0, 31680.0) as i32;
                    ed.apply_para_props(&|p| {
                        p.line = Some(line);
                        p.line_rule = Some(LineRule::Auto);
                    });
                }
            }
            C::ToggleSpaceBefore => {
                let has = self.ribbon.paragraph.space_before > 0.0;
                ed.apply_para_props(&|p| {
                    p.space_before = Some(if has { 0 } else { 240 });
                    p.space_before_auto = None;
                });
            }
            C::ToggleSpaceAfter => {
                let has = self.ribbon.paragraph.space_after > 0.0;
                ed.apply_para_props(&|p| {
                    p.space_after = Some(if has { 0 } else { 160 });
                    p.space_after_auto = None;
                });
            }
            C::Shading(choice) => {
                let shd = color_ref(*choice).map(|c| Shading {
                    pattern: "clear".into(),
                    color: ColorRef::AUTO,
                    fill: c,
                });
                ed.apply_para_props(&|p| p.shading = shd.clone());
            }
            C::Borders(choice) => {
                if ed.sel.cells.is_some() {
                    self.table_borders(*choice);
                } else {
                    self.paragraph_borders(*choice);
                }
            }
            C::ApplyParagraph(s) => {
                let s = s.clone();
                ed.apply_para_props(&|p| apply_paragraph_settings(p, &s));
            }
            C::ResetParagraph => ed.apply_para_props(&|p| {
                let keep = ParaProps {
                    style: p.style.clone(),
                    numbering: p.numbering,
                    section: p.section.clone(),
                    extra: p.extra.clone(),
                    ..ParaProps::default()
                };
                *p = keep;
            }),
            C::SetIndentLeft(v)
            | C::SetIndentRight(v)
            | C::SetSpaceBefore(v)
            | C::SetSpaceAfter(v) => {
                if !v.is_finite() {
                    return CommandOutcome::Done;
                }
                let tw = pt_to_twips(*v);
                match cmd {
                    C::SetIndentLeft(_) => {
                        ed.apply_para_props(&|p| p.ind_left = Some(tw.clamp(-31680, 31680)))
                    }
                    C::SetIndentRight(_) => {
                        ed.apply_para_props(&|p| p.ind_right = Some(tw.clamp(-31680, 31680)))
                    }
                    C::SetSpaceBefore(_) => ed.apply_para_props(&|p| {
                        p.space_before = Some(tw.clamp(0, 31680));
                        p.space_before_auto = None;
                    }),
                    _ => ed.apply_para_props(&|p| {
                        p.space_after = Some(tw.clamp(0, 31680));
                        p.space_after_auto = None;
                    }),
                }
            }
            C::Promote | C::Demote => return self.promote(matches!(cmd, C::Promote)),
            C::MoveParagraphUp | C::MoveParagraphDown => {
                return self.move_paragraphs(matches!(cmd, C::MoveParagraphUp));
            }

            // ----- Styles -----------------------------------------------------------------
            C::ApplyStyle(id) => {
                if !id.trim().is_empty() {
                    ed.apply_style(id.trim());
                }
            }
            C::UpdateStyleToMatch(id) => self.update_style_to_match(id),

            // ----- Find, Replace, Go To ------------------------------------------------
            C::SearchDocument(q) => {
                self.find.query = Some(q.clone());
                self.find.hits_rev = None;
                self.find.highlight = true;
            }
            C::ClearSearch => {
                self.find = super::host::FindState::default();
            }
            C::FindNext | C::FindPrevious => {
                let Some(q) = self.find.query.clone() else {
                    return CommandOutcome::Unavailable(
                        "Type what you want to find in the Navigation pane (Ctrl+F).".into(),
                    );
                };
                return self.find_step(&q, matches!(cmd, C::FindPrevious));
            }
            C::FindWith(q) => {
                if self.find.query.as_ref() != Some(q) {
                    self.find.query = Some(q.clone());
                    self.find.hits_rev = None;
                }
                return self.find_step(q, q.backwards);
            }
            C::ReplaceOne(rq) => {
                let opts = find_options(&rq.find);
                if rq.find.text.is_empty() {
                    return CommandOutcome::Done;
                }
                if ed
                    .replace_next(&rq.find.text, &rq.replace_with, &opts)
                    .is_none()
                {
                    self.say(not_found_message(&rq.find));
                } else {
                    self.clear_not_found_note();
                }
            }
            C::ReplaceAll(rq) | C::ReplaceRemainder(rq) => {
                let opts = find_options(&rq.find);
                if rq.find.text.is_empty() {
                    return CommandOutcome::Done;
                }
                let remainder = matches!(cmd, C::ReplaceRemainder(_));
                if !remainder {
                    // Replace All searches the selection again, also right after a No to
                    // "search the remainder?" (Word asks again; only Yes goes on).
                    ed.decline_replace_remainder();
                }
                let report = ed.replace_all_report(&rq.find.text, &rq.replace_with, &opts);
                if report.in_selection && report.remaining > 0 && !remainder {
                    // Word: "... has finished searching the selection. N replacements were
                    // made. Do you want to search the remainder of the document?"
                    return CommandOutcome::Ask(HostQuestion::SearchRemainder {
                        replaced: report.replaced,
                        query: rq.clone(),
                    });
                }
                self.say(replace_all_message(&report, &rq.find));
            }
            C::GoToTarget(t) => return self.go_to(t),
            C::GoToHeading(i) => {
                let layout = self.layout.current().clone();
                let Some(h) = layout.headings.get(*i) else {
                    return CommandOutcome::Done;
                };
                if in_header_footer(ed) {
                    ed.enter_story(StoryId::Body);
                }
                ed.set_caret(
                    DocPos::new(StoryId::Body, h.path.clone(), 0),
                    aw_model::Affinity::Downstream,
                    false,
                );
                self.canvas.reveal_point = Some((h.page, h.y));
            }
            C::GoToSearchResult(i) => {
                self.update_find_hits();
                let Some(hit) = self.find.hits.get(*i).cloned() else {
                    return CommandOutcome::Done;
                };
                let ed = &mut self.editor;
                if ed.sel.focus.story != hit.story {
                    ed.enter_story(hit.story);
                }
                ed.sel = Selection {
                    anchor: DocPos::new(hit.story, hit.path.clone(), hit.range.start),
                    focus: DocPos::new(hit.story, hit.path, hit.range.end),
                    affinity: aw_model::Affinity::Downstream,
                    cells: None,
                };
                self.find.current = Some(*i);
                self.canvas.reveal_caret = true;
            }
            C::GoBack => {
                // The remembered locations form a ring (oldest first): skip the ones in the
                // caret's paragraph, go to the newest other one and move it to the front,
                // so pressing Shift+F5 again goes one location further back.
                let cur = ed.sel.focus.clone();
                let n = self.edit_positions.len();
                let mut target = None;
                for _ in 0..n {
                    let Some(p) = self.edit_positions.pop_back() else {
                        break;
                    };
                    let same = p.story == cur.story && p.path == cur.path;
                    self.edit_positions.push_front(p.clone());
                    if !same {
                        target = Some(p);
                        break;
                    }
                }
                let ed = &mut self.editor;
                match target {
                    Some(p) => {
                        if p.story != ed.sel.focus.story {
                            ed.enter_story(p.story);
                        }
                        ed.set_caret(p, aw_model::Affinity::Downstream, false);
                    }
                    None => return CommandOutcome::Done,
                }
            }
            C::SelectAll => ed.select_all(),

            // ----- Insert -----------------------------------------------------------------
            C::InsertBlankPage => {
                ed.insert_break(BreakKind::Page);
                ed.insert_break(BreakKind::Page);
                ed.move_caret(Move::Left, false, &aw_layout::LayoutDoc::default());
            }
            C::InsertPageBreak
            | C::InsertColumnBreak
            | C::InsertLineBreak
            | C::InsertTextWrappingBreak => {
                // Typed input: in front of the selection when typing must not replace it.
                super::input::keep_selection_for_typing(self);
                self.editor.insert_break(match cmd {
                    C::InsertPageBreak => BreakKind::Page,
                    C::InsertColumnBreak => BreakKind::Column,
                    _ => BreakKind::Line,
                });
            }
            C::InsertSectionBreak(start) => {
                if ed.sel.focus.story != StoryId::Body {
                    return CommandOutcome::Unavailable(
                        "Section breaks can only be inserted in the main text.".into(),
                    );
                }
                match start {
                    SectionStart::Continuous => ed.insert_break(BreakKind::SectionContinuous),
                    SectionStart::NextPage => ed.insert_break(BreakKind::SectionNextPage),
                    other => {
                        let other = *other;
                        let kind = if other == SectionStart::NextColumn {
                            BreakKind::SectionContinuous
                        } else {
                            BreakKind::SectionNextPage
                        };
                        ed.insert_break(kind);
                        ed.apply_section_props(&|s| s.start = other);
                    }
                }
            }
            C::InsertTable { rows, cols } => {
                let (r, c) = (
                    (*rows).clamp(1, 32767) as usize,
                    (*cols).clamp(1, 63) as usize,
                );
                ed.insert_table(r, c);
            }
            C::InsertPictureFile(path) => return self.insert_picture_file(path),
            C::ApplyHyperlink(spec) => {
                let addr = spec.address.trim();
                if addr.is_empty() {
                    ed.remove_hyperlink();
                } else {
                    let addr = normalize_link(addr);
                    // The space a double-click selected after the word stays outside the
                    // link (Word), so new display text does not swallow it either.
                    trim_trailing_spaces(ed);
                    let selected = ed.selected_text();
                    // As typed (Edit Hyperlink compares it with the link's own text, spaces
                    // included); unchanged selected text keeps the selection.
                    let display = spec.text_to_display.as_str();
                    let display = (!display.trim().is_empty()
                        && (ed.sel.is_caret() || display.trim() != selected.trim()))
                    .then_some(display);
                    ed.insert_hyperlink(&addr, display);
                    if !spec.screen_tip.trim().is_empty() {
                        self.set_link_tooltip(spec.screen_tip.trim());
                    }
                }
            }
            C::RemoveLink => ed.remove_hyperlink(),
            C::OpenLink => {
                let link = ed.hyperlink_at(&ed.sel.focus.clone());
                match link {
                    Some(l) => return self.follow_link(&l),
                    None => return CommandOutcome::Unavailable("There is no link here.".into()),
                }
            }
            C::InsertHeader(preset) | C::InsertFooter(preset) => {
                let footer = matches!(cmd, C::InsertFooter(_));
                self.enter_header_footer(footer);
                if *preset == HeaderFooterPreset::BlankThreeColumns {
                    let ed = &mut self.editor;
                    let empty = ed
                        .doc
                        .paragraph(ed.sel.focus.story, &ed.sel.focus.path)
                        .is_some_and(|p| p.text.is_empty())
                        && ed
                            .doc
                            .story(ed.sel.focus.story)
                            .is_some_and(|s| s.blocks.len() == 1);
                    if empty {
                        let start = ed.sel.focus.clone();
                        ed.insert_text("[Type here]\t[Type here]\t[Type here]");
                        ed.sel = Selection {
                            anchor: start.with_offset(0),
                            focus: start.with_offset(11),
                            affinity: aw_model::Affinity::Downstream,
                            cells: None,
                        };
                    }
                }
            }
            C::EditHeader | C::GoToHeader => self.enter_header_footer(false),
            C::EditFooter | C::GoToFooter => self.enter_header_footer(true),
            C::RemoveHeader | C::RemoveFooter => {
                let footer = matches!(cmd, C::RemoveFooter);
                if in_header_footer(ed) {
                    ed.enter_story(StoryId::Body);
                }
                ed.apply_section_props(&|s| {
                    if footer {
                        s.footers.clear();
                    } else {
                        s.headers.clear();
                    }
                });
            }
            C::InsertPageNumber(place) => {
                let jc = match place.align {
                    crate::command::PageNumberAlign::Left => Justify::Left,
                    crate::command::PageNumberAlign::Center => Justify::Center,
                    crate::command::PageNumberAlign::Right => Justify::Right,
                };
                match place.position {
                    PageNumberPosition::CurrentPosition => {
                        if place.page_x_of_y {
                            insert_page_x_of_y(ed);
                        } else {
                            ed.insert_field(FieldKind::Page);
                        }
                    }
                    pos => {
                        let footer = pos == PageNumberPosition::BottomOfPage;
                        if place.page_x_of_y {
                            self.enter_header_footer(footer);
                            let ed = &mut self.editor;
                            let end = ed.sel.focus.story;
                            ed.move_caret(Move::DocEnd, false, &aw_layout::LayoutDoc::default());
                            let has_text = ed
                                .doc
                                .paragraph(end, &ed.sel.focus.path)
                                .is_some_and(|p| !p.text.is_empty());
                            if has_text {
                                ed.insert_break(BreakKind::Paragraph);
                            }
                            ed.set_alignment(jc);
                            insert_page_x_of_y(ed);
                        } else {
                            ed.insert_page_number(footer, jc);
                        }
                    }
                }
            }
            C::RemovePageNumbers => self.remove_page_numbers(),
            C::InsertDateTime => {
                let (y, m, d, _, _) = local_now();
                ed.insert_text(&format_date(true, (y, m, d)));
            }
            C::InsertField(f) => match f {
                FieldInsert::Date => {
                    let (y, m, d, _, _) = local_now();
                    ed.insert_text(&format_date(false, (y, m, d)));
                }
                FieldInsert::Time => {
                    let (_, _, _, h, min) = local_now();
                    ed.insert_text(&format_time(h, min));
                }
                FieldInsert::Page => ed.insert_field(FieldKind::Page),
                FieldInsert::Empty => {}
            },
            C::UpdateFields => {
                // PAGE / NUMPAGES / SECTIONPAGES are evaluated by every layout pass.
                self.say("Fields are up to date.");
            }
            C::InsertSymbol(c) => {
                if !c.is_control() || *c == '\t' {
                    ed.insert_text(&c.to_string());
                }
            }
            C::ToggleUnicode => self.toggle_unicode(),

            // ----- Layout ----------------------------------------------------------------
            C::Margins(preset) => self.margins(*preset),
            C::Orientation(o) => {
                let landscape = *o == Orientation::Landscape;
                ed.apply_section_props(&|s| {
                    if s.landscape != landscape || (s.page_width > s.page_height) != landscape {
                        let (w, h) = (
                            s.page_width.min(s.page_height),
                            s.page_width.max(s.page_height),
                        );
                        if landscape {
                            s.page_width = h;
                            s.page_height = w;
                        } else {
                            s.page_width = w;
                            s.page_height = h;
                        }
                        s.landscape = landscape;
                        // Word turns the margins with the page.
                        let (t, r, b, l) =
                            (s.margin_top, s.margin_right, s.margin_bottom, s.margin_left);
                        if landscape {
                            s.margin_top = l;
                            s.margin_right = t;
                            s.margin_bottom = r;
                            s.margin_left = b;
                        } else {
                            s.margin_top = r;
                            s.margin_right = b;
                            s.margin_bottom = l;
                            s.margin_left = t;
                        }
                    }
                });
            }
            C::PageSize(p) => {
                let (w, h) = p.twips();
                ed.apply_section_props(&|s| {
                    if s.landscape || s.page_width > s.page_height {
                        s.page_width = h;
                        s.page_height = w;
                    } else {
                        s.page_width = w;
                        s.page_height = h;
                    }
                });
            }
            C::Columns(preset) => {
                let preset = *preset;
                ed.apply_section_props(&|s| s.columns = column_preset(s, preset));
            }
            C::ApplyPageSetup(s) => self.page_setup(s),

            // ----- References --------------------------------------------------------------
            C::InsertTableOfContents(style) => return self.insert_toc(*style),
            C::UpdateTableOfContents => return self.update_toc(),
            C::RemoveTableOfContents => return self.remove_toc(),
            C::InsertFootnote | C::InsertEndnote => {
                return self.insert_note(matches!(cmd, C::InsertFootnote));
            }
            C::NextFootnote | C::PreviousFootnote | C::NextEndnote | C::PreviousEndnote => {
                let foot = matches!(cmd, C::NextFootnote | C::PreviousFootnote);
                let back = matches!(cmd, C::PreviousFootnote | C::PreviousEndnote);
                return self.next_note(foot, back);
            }

            // ----- Review -----------------------------------------------------------------
            C::Spelling => {
                let from = ed.doc.ordered(&ed.sel).1;
                match self.proof.next_flag(&ed.doc, &from) {
                    Some((a, b)) => {
                        if in_header_footer(ed) {
                            ed.enter_story(StoryId::Body);
                        }
                        let word = ed
                            .doc
                            .paragraph(a.story, &a.path)
                            .and_then(|p| p.text.get(a.offset as usize..b.offset as usize))
                            .unwrap_or("")
                            .to_owned();
                        ed.sel = Selection {
                            anchor: a,
                            focus: b,
                            affinity: aw_model::Affinity::Downstream,
                            cells: None,
                        };
                        self.say(format!(
                            "Spelling: \"{word}\". Right-click it for suggestions."
                        ));
                    }
                    None => self.say(match self.proof.state() {
                        super::proofing::State::Off => {
                            "Spelling isn't checked: no dictionary is installed for this language."
                        }
                        _ => "The spelling check is complete. No errors found.",
                    }),
                }
            }
            C::SetProofingLanguage(lang) => {
                let lang = lang.trim().to_owned();
                if lang.is_empty() {
                    return CommandOutcome::Done;
                }
                self.cfg.language = lang.clone();
                self.proof.set_language(&lang);
                self.proof_key = None;
                if !ed.sel.is_caret() {
                    let tag = lang.replace('_', "-");
                    ed.apply_run_props(&|rp| rp.lang = Some(tag.clone()));
                }
            }
            C::DisplayForReview(v) => {
                self.extras.markup_view = *v;
                self.invalidate_ribbon();
            }

            // ----- Tables -----------------------------------------------------------------
            C::TableSelect(kind) => {
                if !ed.selection_format().in_table {
                    return CommandOutcome::Unavailable("The selection isn't in a table.".into());
                }
                ed.table_edit(match kind {
                    TableSelectKind::Cell => aw_edit::TableEdit::SelectCell,
                    TableSelectKind::Column => aw_edit::TableEdit::SelectColumn,
                    TableSelectKind::Row => aw_edit::TableEdit::SelectRow,
                    TableSelectKind::Table => aw_edit::TableEdit::SelectTable,
                });
            }
            C::InsertRowAbove => ed.table_edit(aw_edit::TableEdit::InsertRowAbove),
            C::InsertRowBelow => ed.table_edit(aw_edit::TableEdit::InsertRowBelow),
            C::InsertColumnLeft => ed.table_edit(aw_edit::TableEdit::InsertColumnLeft),
            C::InsertColumnRight => ed.table_edit(aw_edit::TableEdit::InsertColumnRight),
            C::TableDelete(kind) => ed.table_edit(match kind {
                TableDeleteKind::Columns => aw_edit::TableEdit::DeleteColumns,
                TableDeleteKind::Rows | TableDeleteKind::Cells => aw_edit::TableEdit::DeleteRows,
                TableDeleteKind::Table => aw_edit::TableEdit::DeleteTable,
            }),
            C::MergeCells => ed.table_edit(aw_edit::TableEdit::MergeCells),
            C::SplitTable => {
                if !ed.selection_format().in_table {
                    return CommandOutcome::Unavailable("The selection isn't in a table.".into());
                }
                ed.insert_break(BreakKind::Column);
            }
            C::DistributeColumns => ed.table_edit(aw_edit::TableEdit::DistributeColumns),
            C::RepeatHeaderRows => ed.table_edit(aw_edit::TableEdit::ToggleHeaderRow),
            C::AutoFit(kind) => self.autofit(*kind),
            C::DistributeRows => self.distribute_rows(),
            C::CellAlignment {
                vertical,
                horizontal,
            } => self.cell_alignment(*vertical, *horizontal),
            C::ToggleTableStyleOption(opt) => self.toggle_style_option(*opt),
            C::ApplyTableStyle(id) => {
                let id = id.clone();
                self.edit_tables("Table Styles", &mut |doc, story, path, _cells| {
                    let sid = doc.ensure_builtin_style(&id);
                    if let Some(t) = table_mut(doc, story, path) {
                        t.props.style = Some(sid);
                    }
                });
            }
            C::TableShading(choice) => {
                let shd = color_ref(*choice).map(|c| Shading {
                    pattern: "clear".into(),
                    color: ColorRef::AUTO,
                    fill: c,
                });
                self.edit_tables("Shading", &mut |doc, story, path, cells| {
                    if let Some(t) = table_mut(doc, story, path) {
                        for &(r, c) in cells {
                            if let Some(cell) =
                                t.rows.get_mut(r).and_then(|row| row.cells.get_mut(c))
                            {
                                cell.props.shading = shd.clone();
                            }
                        }
                    }
                });
            }
            C::TableBorders(choice) => self.table_borders(*choice),
            C::SetRowHeight(v) => {
                if !v.is_finite() {
                    return CommandOutcome::Done;
                }
                let h = pt_to_twips(v.clamp(0.0, 1584.0));
                self.edit_tables("Table Row Height", &mut |doc, story, path, cells| {
                    if let Some(t) = table_mut(doc, story, path) {
                        let mut rows: Vec<usize> = cells.iter().map(|c| c.0).collect();
                        rows.dedup();
                        for r in rows {
                            if let Some(row) = t.rows.get_mut(r) {
                                row.props.height = (h > 0).then_some((h, HeightRule::AtLeast));
                            }
                        }
                    }
                });
            }
            C::SetColumnWidth(v) => {
                if !v.is_finite() {
                    return CommandOutcome::Done;
                }
                let w = pt_to_twips(v.clamp(1.0, 1584.0));
                self.edit_tables("Table Column Width", &mut |doc, story, path, cells| {
                    if let Some(t) = table_mut(doc, story, path) {
                        let cols = grid_columns(t, cells);
                        for &c in &cols {
                            if let Some(g) = t.grid.get_mut(c) {
                                *g = w;
                            }
                        }
                        for row in &mut t.rows {
                            let mut col = row.props.grid_before.unwrap_or(0) as usize;
                            for cell in &mut row.cells {
                                let span = cell.props.grid_span.unwrap_or(1).max(1) as usize;
                                if cols.contains(&col) && span == 1 {
                                    cell.props.width = Some(TableWidth::Dxa(w));
                                }
                                col += span;
                            }
                        }
                    }
                });
            }

            // ----- Header & Footer -------------------------------------------------------
            C::CloseHeaderFooter => {
                if !matches!(ed.sel.focus.story, StoryId::Body) {
                    ed.enter_story(StoryId::Body);
                }
            }
            C::PreviousHeaderFooter | C::NextHeaderFooter => {
                return self.step_header_footer(matches!(cmd, C::NextHeaderFooter));
            }
            C::LinkToPrevious => return self.link_to_previous(),
            C::DifferentFirstPage => {
                let on = !ed.current_section().title_page;
                ed.apply_section_props(&|s| s.title_page = on);
            }
            C::DifferentOddEvenPages => {
                let on = !ed.doc.settings.even_and_odd_headers;
                ed.edit_document("Different Odd & Even Pages", &mut |doc, _| {
                    Arc::make_mut(&mut doc.settings).even_and_odd_headers = on;
                });
            }
            C::ShowDocumentText => {
                self.extras.show_document_text = !self.extras.show_document_text;
                self.invalidate_ribbon();
            }
            C::SetHeaderDistance(v) | C::SetFooterDistance(v) => {
                if !v.is_finite() {
                    return CommandOutcome::Done;
                }
                let tw = pt_to_twips(v.clamp(0.0, 1584.0));
                let header = matches!(cmd, C::SetHeaderDistance(_));
                ed.apply_section_props(&|s| {
                    if header {
                        s.margin_header = tw;
                    } else {
                        s.margin_footer = tw;
                    }
                });
            }

            // ----- Pictures ---------------------------------------------------------------
            C::SetPictureHeight(v) | C::SetPictureWidth(v) => {
                let Some((pos, pic)) = state::selected_picture(&ed.doc, ed) else {
                    return CommandOutcome::Unavailable("Select a picture first.".into());
                };
                if !v.is_finite() || *v <= 0.0 || pic.width <= 0.0 || pic.height <= 0.0 {
                    return CommandOutcome::Done;
                }
                let ratio = pic.width / pic.height;
                let size = if matches!(cmd, C::SetPictureHeight(_)) {
                    (v * ratio, *v)
                } else {
                    (*v, v / ratio)
                };
                ed.resize_image(&pos, size);
            }
            C::ResetPicture => return self.reset_picture(),

            // Everything else is classified Shell / NotYet above.
            _ => return CommandOutcome::Ignored,
        }
        CommandOutcome::Done
    }

    // -----------------------------------------------------------------------------------
    // Clipboard
    // -----------------------------------------------------------------------------------

    fn copy(&mut self, cut: bool) {
        let frag = if cut {
            if self.extras.read_only {
                return;
            }
            self.editor.cut()
        } else {
            self.editor.copy()
        };
        let Some(frag) = frag else { return };
        let html = clipboard::fragment_html(&frag);
        if !self.clip.set_html(html, frag.plain_text.clone())
            && let Some(ctx) = &self.ctx
        {
            // No arboard: egui's own clipboard carries the text.
            ctx.copy_text(frag.plain_text.clone());
        }
        self.internal_clip = Some(frag);
    }

    fn paste(&mut self, mode: PasteMode, text: Option<String>) -> CommandOutcome {
        let sys = self.clip.available();
        let clip_text = text.or_else(|| {
            sys.then(|| self.clip.get_text(clipboard::READ_TIMEOUT))
                .flatten()
        });
        let html = (sys && mode != PasteMode::TextOnly)
            .then(|| self.clip.get_html(clipboard::READ_TIMEOUT))
            .flatten();
        let mut source = clipboard::choose_paste(
            clip_text.as_deref(),
            html.as_deref(),
            self.internal_clip.as_ref(),
        );
        if source == PasteSource::Nothing && !sys && clip_text.is_none() {
            // Without a system clipboard, Paste uses our own last copy.
            if let Some(f) = &self.internal_clip {
                source = PasteSource::Fragment(Box::new(f.clone()));
            }
        }
        let ed = &mut self.editor;
        match source {
            PasteSource::Fragment(f) => ed.paste(
                &f,
                match mode {
                    PasteMode::TextOnly => aw_edit::PasteMode::TextOnly,
                    PasteMode::MergeFormatting => aw_edit::PasteMode::Merge,
                    _ => aw_edit::PasteMode::KeepSource,
                },
            ),
            PasteSource::Text(t) => ed.paste_text(&t),
            PasteSource::Nothing => {
                if mode != PasteMode::TextOnly
                    && let Some(img) = sys
                        .then(|| self.clip.get_image(clipboard::READ_TIMEOUT))
                        .flatten()
                    && let Some(png) = img.to_png()
                {
                    let (w, h) = self.picture_box();
                    let size = files::fit_picture((img.width, img.height), w, h);
                    self.editor.insert_image(png, "png", size, "");
                    return CommandOutcome::Done;
                }
                return CommandOutcome::Unavailable("The Clipboard is empty.".into());
            }
        }
        CommandOutcome::Done
    }

    /// The largest picture box at the caret: the text column of the caret's section.
    pub(crate) fn picture_box(&self) -> (f32, f32) {
        let s = self.editor.current_section();
        let w = aw_model::twips_to_pt(s.text_width());
        let h = aw_model::twips_to_pt(
            s.page_height
                .saturating_sub(s.margin_top)
                .saturating_sub(s.margin_bottom),
        );
        // Inside a table cell the cell is the limit.
        let layout = self.layout.current();
        let cell_w = layout
            .caret(&self.editor.sel.focus, self.editor.sel.affinity)
            .and_then(|c| {
                layout
                    .pages
                    .get(c.page)?
                    .lines
                    .get(c.line.line as usize)?
                    .cell
            })
            .map(|r| r.w - 10.8);
        (cell_w.unwrap_or(w).max(10.0), h.max(10.0))
    }

    fn insert_picture_file(&mut self, path: &std::path::Path) -> CommandOutcome {
        match files::read_picture(path) {
            Ok(pic) => {
                let (w, h) = self.picture_box();
                let size = files::fit_picture(pic.px, w, h);
                self.editor
                    .insert_image(pic.bytes, &pic.ext, size, &pic.name);
                CommandOutcome::Done
            }
            Err(e) => CommandOutcome::Unavailable(e.to_string()),
        }
    }

    // -----------------------------------------------------------------------------------
    // Links
    // -----------------------------------------------------------------------------------

    /// Ctrl+click / Open Link: external links open with the desktop's handler, `#name`
    /// and anchors jump to the bookmark.
    pub(crate) fn follow_link(&mut self, link: &Hyperlink) -> CommandOutcome {
        if let Some(anchor) = link.anchor.as_deref().filter(|a| !a.is_empty()) {
            return self.go_to_bookmark(anchor);
        }
        let Some(url) = link.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) else {
            return CommandOutcome::Unavailable("This link has no address.".into());
        };
        if let Some(name) = url.strip_prefix('#') {
            return self.go_to_bookmark(name);
        }
        let lower = url.to_ascii_lowercase();
        let allowed = ["http://", "https://", "mailto:", "ftp://", "tel:"]
            .iter()
            .any(|p| lower.starts_with(p));
        if !allowed {
            return CommandOutcome::Unavailable(format!(
                "For your safety, Axentra Word only opens web and e-mail links. This link points to {url}."
            ));
        }
        match crate::desktop::open_uri(url) {
            Ok(()) => CommandOutcome::Done,
            Err(e) => CommandOutcome::Unavailable(format!("The link could not be opened: {e}")),
        }
    }

    fn go_to_bookmark(&mut self, name: &str) -> CommandOutcome {
        if name == "_top" {
            let start = self.editor.doc.start_pos();
            self.editor.enter_story(StoryId::Body);
            self.editor
                .set_caret(start, aw_model::Affinity::Downstream, false);
            return CommandOutcome::Done;
        }
        let doc = &self.editor.doc;
        for path in doc.body.paragraph_paths() {
            let Some(p) = doc.body.paragraph(&path) else {
                continue;
            };
            if let Some(m) = p.markers.iter().find(|m| {
                matches!(&m.kind, MarkerKind::BookmarkStart { name: n, .. } if n.eq_ignore_ascii_case(name))
            }) {
                let pos = DocPos::new(StoryId::Body, path.clone(), m.offset);
                self.editor.enter_story(StoryId::Body);
                self.editor.set_caret(pos, aw_model::Affinity::Downstream, false);
                return CommandOutcome::Done;
            }
        }
        CommandOutcome::Unavailable(format!("The bookmark \"{name}\" doesn't exist."))
    }

    /// How Insert Hyperlink starts: the link under the caret (Edit Hyperlink), else the
    /// selected text as Text to display (Word never replaces a selection it was given).
    pub(crate) fn link_dialog_init(&self) -> crate::command::LinkDialogInit {
        use crate::command::{HyperlinkSpec, LinkDialogInit};
        let ed = &self.editor;
        let doc = &ed.doc;
        let target = |l: &aw_model::Hyperlink| {
            l.url
                .clone()
                .or_else(|| l.anchor.as_ref().map(|a| format!("#{a}")))
                .unwrap_or_default()
        };
        if ed.sel.is_caret() {
            let pos = &ed.sel.focus;
            let Some(p) = doc.paragraph(pos.story, &pos.path) else {
                return LinkDialogInit::default();
            };
            let Some((range, link)) = link_range(p, pos.offset) else {
                return LinkDialogInit::default();
            };
            let text = p
                .text
                .get(range.start as usize..range.end as usize)
                .unwrap_or("");
            return LinkDialogInit {
                spec: HyperlinkSpec {
                    text_to_display: text.chars().filter(|c| !c.is_control()).collect(),
                    address: target(&link),
                    screen_tip: link.tooltip.clone().unwrap_or_default(),
                },
                display_locked: text.contains(aw_model::CH_OBJECT),
                editing: true,
            };
        }
        let (a, b) = doc.ordered(&ed.sel);
        let Some(p) = doc.paragraph(a.story, &a.path) else {
            return LinkDialogInit::default();
        };
        // One paragraph, or one paragraph and its mark (a triple-click).
        let end = if b.story == a.story && b.path == a.path {
            Some(b.offset)
        } else if b.offset == 0
            && b.story == a.story
            && doc
                .story(a.story)
                .and_then(|st| st.next_paragraph(&a.path))
                .as_ref()
                == Some(&b.path)
        {
            Some(p.len())
        } else {
            None
        };
        let piece = end.filter(|_| ed.sel.cells.is_none()).and_then(|e| {
            p.text
                .get(a.offset as usize..(e as usize).max(a.offset as usize))
        });
        let plain = piece.filter(|t| {
            !t.chars().any(|c| {
                c == aw_model::CH_OBJECT
                    || c == aw_model::CH_PAGE_BREAK
                    || c == aw_model::CH_COLUMN_BREAK
                    || c == aw_model::CH_LINE_BREAK
            })
        });
        let mut init = LinkDialogInit {
            display_locked: plain.is_none(),
            ..LinkDialogInit::default()
        };
        if let Some(t) = plain {
            // Without the space a double-click selects after a word: that stays outside
            // the link.
            let t = match t.trim_end_matches([' ', '\u{a0}']) {
                "" => t,
                trimmed => trimmed,
            };
            init.spec.text_to_display = t
                .chars()
                .filter(|c| !c.is_control() || *c == '\t')
                .filter(|c| *c != aw_model::CH_SOFT_HYPHEN)
                .collect();
        }
        // A selection inside one link starts from that link's address.
        if let Some((range, link)) = link_range(p, a.offset.saturating_add(1).min(p.len()))
            && range.start <= a.offset
            && end.is_some_and(|e| e <= range.end)
        {
            init.spec.address = target(&link);
            init.spec.screen_tip = link.tooltip.clone().unwrap_or_default();
        }
        init
    }

    fn set_link_tooltip(&mut self, tip: &str) {
        let tip = tip.to_owned();
        let story = self.editor.sel.focus.story;
        let path = self.editor.sel.focus.path.clone();
        self.editor.edit_document("Link", &mut |doc, sel| {
            let (a, b) = doc.ordered(sel);
            let Some(p) = doc.paragraph_mut(story, &path) else {
                return;
            };
            let (lo, hi) = if a.path == path && b.path == path {
                (a.offset, b.offset.max(a.offset + 1))
            } else {
                (0, p.len())
            };
            let mut start = 0u32;
            for span in &mut p.spans {
                let end = start + span.len;
                if end > lo.saturating_sub(1)
                    && start <= hi
                    && let Some(link) = &span.link
                {
                    let mut l = (**link).clone();
                    l.tooltip = Some(tip.clone());
                    span.link = Some(Arc::new(l));
                }
                start = end;
            }
            p.normalize();
        });
    }

    // -----------------------------------------------------------------------------------
    // Lists
    // -----------------------------------------------------------------------------------

    fn current_list(&self) -> Option<ListKind> {
        self.editor.selection_format().list
    }

    fn bullets(&mut self, choice: BulletChoice) {
        match choice {
            BulletChoice::Toggle => self.editor.toggle_list(ListKind::Bullet),
            BulletChoice::None => self.remove_list(),
            BulletChoice::Glyph(ch) => {
                if self.current_list() != Some(ListKind::Bullet) {
                    self.editor.toggle_list(ListKind::Bullet);
                }
                let text = ch.to_string();
                self.edit_current_level("Bullets", &mut |lvl| {
                    lvl.num_fmt = NumFmt::Bullet;
                    lvl.text = text.clone();
                    // A Unicode glyph in the paragraph's font (not Symbol's private area).
                    lvl.run.fonts = None;
                });
            }
        }
    }

    fn numbering(&mut self, choice: NumberingChoice) {
        match choice {
            NumberingChoice::Toggle => self.editor.toggle_list(ListKind::Numbered),
            NumberingChoice::None => self.remove_list(),
            NumberingChoice::Style(style) => {
                if self.current_list() != Some(ListKind::Numbered) {
                    self.editor.toggle_list(ListKind::Numbered);
                }
                let (fmt, text, jc) = number_style_level(style);
                let ilvl = self.editor.current_numbering().map_or(0, |n| n.ilvl);
                let text = text.replace("%1", &format!("%{}", ilvl + 1));
                self.edit_current_level("Numbering", &mut |lvl| {
                    lvl.num_fmt = fmt.clone();
                    lvl.text = text.clone();
                    lvl.jc = jc;
                });
            }
        }
    }

    fn multilevel(&mut self, choice: MultilevelChoice) {
        let formats: &[(NumFmt, &str)] = match choice {
            MultilevelChoice::None => {
                self.remove_list();
                return;
            }
            MultilevelChoice::Bullets => {
                if self.current_list() != Some(ListKind::Bullet) {
                    self.editor.toggle_list(ListKind::Bullet);
                }
                return;
            }
            MultilevelChoice::Toggle | MultilevelChoice::NumberLetterRoman => &[
                (NumFmt::Decimal, "%1."),
                (NumFmt::LowerLetter, "%2."),
                (NumFmt::LowerRoman, "%3."),
            ],
            MultilevelChoice::ParenNumberLetterRoman => &[
                (NumFmt::Decimal, "%1)"),
                (NumFmt::LowerLetter, "%2)"),
                (NumFmt::LowerRoman, "%3)"),
            ],
            MultilevelChoice::Legal | MultilevelChoice::Headings => &[
                (NumFmt::Decimal, "%1."),
                (NumFmt::Decimal, "%1.%2."),
                (NumFmt::Decimal, "%1.%2.%3."),
            ],
            MultilevelChoice::Articles => &[
                (NumFmt::UpperRoman, "Article %1."),
                (NumFmt::DecimalZero, "Section %1.%2"),
                (NumFmt::LowerLetter, "(%3)"),
            ],
        };
        if self.current_list() != Some(ListKind::Numbered) {
            self.editor.toggle_list(ListKind::Numbered);
        }
        let formats = formats.to_vec();
        let Some(num) = self.editor.current_numbering() else {
            return;
        };
        self.editor.edit_document("Multilevel List", &mut |doc, _| {
            let Some(abs_id) = doc.numbering.num(num.num_id).map(|n| n.abstract_id) else {
                return;
            };
            let numbering = Arc::make_mut(&mut doc.numbering);
            let Some(abs) = numbering.abstracts.iter_mut().find(|a| a.id == abs_id) else {
                return;
            };
            abs.multi_level_type = Some("multilevel".into());
            for lvl in &mut abs.levels {
                let i = lvl.ilvl as usize;
                let (fmt, text) = formats.get(i).cloned().unwrap_or_else(|| {
                    let (f, _) = formats[i % formats.len()].clone();
                    (f, "")
                });
                lvl.num_fmt = fmt;
                lvl.text = if text.is_empty() {
                    format!("%{}.", i + 1)
                } else {
                    text.to_owned()
                };
                lvl.is_legal =
                    matches!(choice, MultilevelChoice::Legal | MultilevelChoice::Headings);
                lvl.run.fonts = None;
            }
        });
    }

    fn remove_list(&mut self) {
        match self.current_list() {
            Some(kind) => self.editor.toggle_list(kind),
            None => self.editor.apply_para_props(&|p| {
                if p.numbering.is_some() {
                    p.numbering = None;
                }
            }),
        }
    }

    /// Edit the list level of the caret paragraph (its abstract definition).
    fn edit_current_level(&mut self, label: &str, f: &mut dyn FnMut(&mut aw_model::Level)) {
        let Some(num) = self.editor.current_numbering() else {
            return;
        };
        self.editor.edit_document(label, &mut |doc, _| {
            let Some(abs_id) = doc.numbering.num(num.num_id).map(|n| n.abstract_id) else {
                return;
            };
            let numbering = Arc::make_mut(&mut doc.numbering);
            // A level override on the num wins over the abstract level.
            if let Some(ov) = numbering
                .nums
                .iter_mut()
                .find(|n| n.id == num.num_id)
                .and_then(|n| n.overrides.iter_mut().find(|o| o.ilvl == num.ilvl))
                .and_then(|o| o.level.as_mut())
            {
                f(ov);
                return;
            }
            if let Some(lvl) = numbering
                .abstracts
                .iter_mut()
                .find(|a| a.id == abs_id)
                .and_then(|a| a.levels.iter_mut().find(|l| l.ilvl == num.ilvl))
            {
                f(lvl);
            }
        });
    }

    fn promote(&mut self, up: bool) -> CommandOutcome {
        let ed = &mut self.editor;
        if let Some(n) = ed.current_numbering() {
            let lvl = if up {
                n.ilvl.saturating_sub(1)
            } else {
                (n.ilvl + 1).min(8)
            };
            ed.set_list_level(lvl);
            return CommandOutcome::Done;
        }
        let pos = ed.sel.focus.clone();
        let level = ed
            .doc
            .paragraph_at(&pos)
            .and_then(|p| ed.doc.heading_level(p));
        let target = match (level, up) {
            (Some(l), true) if l > 1 => Some(l - 1),
            (Some(_), true) => None,
            (Some(l), false) if l < 9 => Some(l + 1),
            (Some(_), false) => None,
            (None, true) => Some(1),
            (None, false) => None,
        };
        if let Some(l) = target {
            ed.apply_style(&format!("Heading {l}"));
        }
        CommandOutcome::Done
    }

    fn move_paragraphs(&mut self, up: bool) -> CommandOutcome {
        let (a, b) = self.editor.doc.ordered(&self.editor.sel);
        if a.path.0.len() != 1 || b.path.0.len() != 1 || a.story != b.story {
            return CommandOutcome::Unavailable(
                "Only paragraphs outside tables can be moved this way.".into(),
            );
        }
        let (first, mut last) = (a.path.top_index(), b.path.top_index());
        if last > first && b.offset == 0 {
            last -= 1;
        }
        let story = a.story;
        let n = self.editor.doc.story(story).map_or(0, |s| s.blocks.len());
        let ok = if up {
            first > 0
        } else {
            last + 1 < n.saturating_sub(1) || (last + 1 < n && story != StoryId::Body)
        };
        if !ok {
            return CommandOutcome::Done;
        }
        self.editor
            .edit_document(if up { "Move Up" } else { "Move Down" }, &mut |doc, sel| {
                let Some(st) = doc.story_mut(story) else {
                    return;
                };
                if up {
                    let moved = st.blocks.remove(first - 1);
                    st.blocks.insert(last, moved);
                } else {
                    let moved = st.blocks.remove(last + 1);
                    st.blocks.insert(first, moved);
                }
                let shift = |p: &mut DocPos| {
                    if let Some(t) = p.path.0.first_mut() {
                        *t = if up { t.saturating_sub(1) } else { *t + 1 };
                    }
                };
                shift(&mut sel.anchor);
                shift(&mut sel.focus);
            });
        CommandOutcome::Done
    }

    fn update_style_to_match(&mut self, id: &str) {
        let ed = &self.editor;
        let pos = ed.sel.focus.clone();
        let Some(p) = ed.doc.paragraph_at(&pos) else {
            return;
        };
        let direct_para = ParaProps {
            style: None,
            numbering: None,
            section: None,
            extra: Vec::new(),
            ..p.props.clone()
        };
        let run = if p.spans.is_empty() {
            (*p.mark).clone()
        } else {
            (*p.spans[p.span_index_at(pos.offset.saturating_sub(1)).unwrap_or(0)].props).clone()
        };
        let run = RunProps {
            style: None,
            extra: Vec::new(),
            ..run
        };
        let id = id.to_owned();
        self.editor.edit_document("Update Style", &mut |doc, sel| {
            let sid = doc.ensure_builtin_style(&id);
            let sheet = Arc::make_mut(&mut doc.styles);
            if let Some(s) = sheet.get_mut(&sid) {
                s.para = merge_para(&s.para, &direct_para);
                s.run = aw_model::overlay_run(&s.run, &run);
            }
            // The selected paragraphs take the style without the direct formatting.
            let story = sel.focus.story;
            let path = sel.focus.path.clone();
            if let Some(p) = doc.paragraph_mut(story, &path) {
                let keep = ParaProps {
                    style: Some(sid.clone()),
                    numbering: p.props.numbering,
                    section: p.props.section.clone(),
                    extra: p.props.extra.clone(),
                    ..ParaProps::default()
                };
                p.props = keep;
            }
        });
    }

    // -----------------------------------------------------------------------------------
    // Find and Go To
    // -----------------------------------------------------------------------------------

    fn find_step(&mut self, q: &FindQuery, backwards: bool) -> CommandOutcome {
        if q.text.is_empty() {
            return CommandOutcome::Done;
        }
        let opts = find_options(q);
        match self.editor.find_next(&q.text, &opts, backwards) {
            Some(_) => {
                self.find.hits_rev = None;
                self.clear_not_found_note();
                CommandOutcome::Done
            }
            None => {
                self.say(not_found_message(q));
                CommandOutcome::Done
            }
        }
    }

    /// A search that finds something takes down an earlier "not found" note at once
    /// (Word), instead of leaving it in the status bar until it times out.
    fn clear_not_found_note(&mut self) {
        let stale = self.message.as_ref().is_some_and(|(m, _)| {
            m.starts_with("We couldn't find") || m.starts_with("The Find What text contains")
        });
        if stale {
            self.message = None;
        }
    }

    fn go_to(&mut self, t: &GoToTarget) -> CommandOutcome {
        let layout = self.layout.current().clone();
        let value = t.value.trim();
        let rel = |cur: usize, total: usize, value: &str| -> Option<usize> {
            if value.is_empty() {
                return Some((cur + 1).min(total.saturating_sub(1)));
            }
            if let Some(n) = value.strip_prefix('+') {
                return Some((cur + n.trim().parse::<usize>().ok()?).min(total.saturating_sub(1)));
            }
            if let Some(n) = value.strip_prefix('-') {
                return Some(cur.saturating_sub(n.trim().parse::<usize>().ok()?));
            }
            // A number past the end goes to the last one (Word: page 9 of a one-page
            // document is page 1).
            let n: usize = value.parse().ok()?;
            (n >= 1 && total > 0).then(|| (n - 1).min(total - 1))
        };
        let ed = &mut self.editor;
        if ed.sel.focus.story != StoryId::Body {
            ed.enter_story(StoryId::Body);
        }
        let body_line_on = |page: usize| {
            layout
                .pages
                .get(page)?
                .lines
                .iter()
                .find(|l| l.story == StoryId::Body)
                .map(|l| DocPos::new(StoryId::Body, l.path.clone(), l.start))
        };
        let caret_page = layout
            .caret(&ed.sel.focus, ed.sel.affinity)
            .map_or(0, |c| c.page);
        match t.kind {
            GoToKind::Page => {
                let Some(page) = rel(caret_page, layout.pages.len(), value) else {
                    return CommandOutcome::Unavailable("Enter a page number.".into());
                };
                let pos = (page..layout.pages.len())
                    .chain((0..page).rev())
                    .find_map(body_line_on);
                if let Some(p) = pos {
                    ed.set_caret(p, aw_model::Affinity::Downstream, false);
                }
                self.canvas.reveal_point = Some((page, 0.0));
            }
            GoToKind::Section => {
                let sections = ed.doc.sections().len();
                let cur = layout.pages.get(caret_page).map_or(0, |p| p.section);
                let Some(s) = rel(cur, sections, value) else {
                    return CommandOutcome::Unavailable("Enter a section number.".into());
                };
                let page = layout.pages.iter().position(|p| p.section == s);
                if let Some(page) = page {
                    if let Some(p) = body_line_on(page) {
                        ed.set_caret(p, aw_model::Affinity::Downstream, false);
                    }
                    self.canvas.reveal_point = Some((page, 0.0));
                }
            }
            GoToKind::Line => {
                let lines: Vec<(usize, &aw_layout::LineBox)> = layout
                    .pages
                    .iter()
                    .enumerate()
                    .flat_map(|(i, p)| {
                        p.lines
                            .iter()
                            .filter(|l| l.story == StoryId::Body)
                            .map(move |l| (i, l))
                    })
                    .collect();
                let cur = lines
                    .iter()
                    .position(|(_, l)| {
                        l.path == ed.sel.focus.path
                            && l.start <= ed.sel.focus.offset
                            && ed.sel.focus.offset <= l.end
                    })
                    .unwrap_or(0);
                let Some(i) = rel(cur, lines.len(), value) else {
                    return CommandOutcome::Unavailable("Enter a line number.".into());
                };
                if let Some((_, l)) = lines.get(i) {
                    ed.set_caret(
                        DocPos::new(StoryId::Body, l.path.clone(), l.start),
                        aw_model::Affinity::Downstream,
                        false,
                    );
                }
            }
            GoToKind::Bookmark => {
                if value.is_empty() {
                    return CommandOutcome::Unavailable("Enter a bookmark name.".into());
                }
                return self.go_to_bookmark(value);
            }
            GoToKind::Heading => {
                let cur = layout
                    .headings
                    .iter()
                    .rposition(|h| h.path <= ed.sel.focus.path)
                    .unwrap_or(0);
                let target = if value.is_empty() {
                    layout
                        .headings
                        .iter()
                        .position(|h| h.path > ed.sel.focus.path)
                } else {
                    rel(cur, layout.headings.len(), value)
                };
                let Some(h) = target.and_then(|i| layout.headings.get(i)) else {
                    return CommandOutcome::Unavailable("There are no more headings.".into());
                };
                ed.set_caret(
                    DocPos::new(StoryId::Body, h.path.clone(), 0),
                    aw_model::Affinity::Downstream,
                    false,
                );
                self.canvas.reveal_point = Some((h.page, h.y));
            }
            GoToKind::Table => {
                let tables: Vec<usize> = ed
                    .doc
                    .body
                    .blocks
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| matches!(***b, Block::Table(_)))
                    .map(|(i, _)| i)
                    .collect();
                let cur_top = ed.sel.focus.path.top_index();
                let target = if value.is_empty() {
                    tables.iter().copied().find(|&i| i > cur_top)
                } else {
                    let cur = tables.iter().rposition(|&i| i <= cur_top).unwrap_or(0);
                    rel(cur, tables.len(), value).and_then(|i| tables.get(i).copied())
                };
                let Some(top) = target else {
                    return CommandOutcome::Unavailable("There are no more tables.".into());
                };
                let path = BlockPath::top(top).child(0, 0, 0);
                ed.set_caret(
                    DocPos::new(StoryId::Body, path, 0),
                    aw_model::Affinity::Downstream,
                    false,
                );
            }
            GoToKind::Footnote | GoToKind::Endnote => {
                return self.go_to_note(t.kind == GoToKind::Footnote, value);
            }
            GoToKind::Comment => {
                return CommandOutcome::Unavailable("Comments can't be browsed yet.".into());
            }
        }
        CommandOutcome::Done
    }

    // -----------------------------------------------------------------------------------
    // Headers and footers
    // -----------------------------------------------------------------------------------

    /// Enter the header (or footer) of the caret's page, creating it when missing.
    pub(crate) fn enter_header_footer(&mut self, footer: bool) {
        let layout = self.layout.current().clone();
        let ed = &mut self.editor;
        if !matches!(ed.sel.focus.story, StoryId::Body) {
            ed.enter_story(StoryId::Body);
        }
        let page = layout.caret(&ed.sel.focus, ed.sel.affinity).map(|c| c.page);
        // The story already shown on this page, if any.
        let shown = page.and_then(|pi| {
            let p = layout.pages.get(pi)?;
            let area = if footer { p.footer } else { p.header };
            p.lines
                .iter()
                .find(|l| {
                    matches!(l.story, StoryId::HeaderFooter(_))
                        && l.rect.y >= area.y - 1.0
                        && l.rect.y < area.bottom()
                })
                .map(|l| l.story)
        });
        if let Some(story) = shown
            && ed.doc.story(story).is_some()
        {
            ed.enter_story(story);
            return;
        }
        let kind = page
            .and_then(|pi| {
                let p = layout.pages.get(pi)?;
                let first = pi == 0
                    || layout
                        .pages
                        .get(pi - 1)
                        .is_some_and(|q| q.section != p.section);
                let s = ed.current_section();
                Some(state::hf_kind_for_page(
                    s.title_page,
                    ed.doc.settings.even_and_odd_headers,
                    first,
                    p.number,
                ))
            })
            .unwrap_or(HdrFtrKind::Default);
        ed.edit_header_footer(footer, kind);
    }

    fn step_header_footer(&mut self, next: bool) -> CommandOutcome {
        let StoryId::HeaderFooter(cur) = self.editor.sel.focus.story else {
            return CommandOutcome::Unavailable("Open a header or footer first.".into());
        };
        let footer = self
            .editor
            .doc
            .header_footer(cur)
            .is_some_and(|h| h.kind == aw_model::HfType::Footer);
        let layout = self.layout.current().clone();
        let mut order: Vec<StoryId> = Vec::new();
        for p in &layout.pages {
            for l in &p.lines {
                if let StoryId::HeaderFooter(id) = l.story
                    && self
                        .editor
                        .doc
                        .header_footer(id)
                        .is_some_and(|h| (h.kind == aw_model::HfType::Footer) == footer)
                    && !order.contains(&l.story)
                {
                    order.push(l.story);
                }
            }
        }
        let i = order.iter().position(|s| *s == self.editor.sel.focus.story);
        let target = match (i, next) {
            (Some(i), true) => order.get(i + 1),
            (Some(i), false) if i > 0 => order.get(i - 1),
            _ => None,
        };
        match target {
            Some(s) => {
                self.editor.enter_story(StoryId::Body);
                self.editor.enter_story(*s);
                CommandOutcome::Done
            }
            None => CommandOutcome::Done,
        }
    }

    fn link_to_previous(&mut self) -> CommandOutcome {
        let StoryId::HeaderFooter(cur) = self.editor.sel.focus.story else {
            return CommandOutcome::Unavailable("Open a header or footer first.".into());
        };
        let footer = self
            .editor
            .doc
            .header_footer(cur)
            .is_some_and(|h| h.kind == aw_model::HfType::Footer);
        // The section of the body selection this header belongs to.
        self.editor.enter_story(StoryId::Body);
        let top = self.editor.sel.focus.path.top_index();
        let si = section_index(&self.editor.doc, top);
        if si == 0 {
            self.editor.enter_story(StoryId::HeaderFooter(cur));
            return CommandOutcome::Unavailable(
                "The first section has no previous section to link to.".into(),
            );
        }
        let own = {
            let secs = self.editor.doc.sections();
            let s = secs[si].1;
            if footer {
                !s.footers.is_empty()
            } else {
                !s.headers.is_empty()
            }
        };
        self.editor
            .edit_document("Link to Previous", &mut |doc, _| {
                if own {
                    if let Some(s) = section_props_mut(doc, si) {
                        if footer {
                            s.footers.clear();
                        } else {
                            s.headers.clear();
                        }
                    }
                } else {
                    // Unlink: give this section its own copies of the inherited parts.
                    let inherited: Vec<aw_model::HdrFtrRef> = {
                        let secs = doc.sections();
                        secs[..si]
                            .iter()
                            .rev()
                            .map(|(_, s)| {
                                if footer {
                                    s.footers.clone()
                                } else {
                                    s.headers.clone()
                                }
                            })
                            .find(|r| !r.is_empty())
                            .unwrap_or_default()
                    };
                    let mut refs = Vec::new();
                    for r in inherited {
                        let Some(hf) = doc.header_footer(r.id).cloned() else {
                            continue;
                        };
                        let id = aw_model::HfId(doc.headers_footers.len() as u32);
                        doc.headers_footers.push(aw_model::HeaderFooter {
                            part_name: None,
                            ..hf
                        });
                        refs.push(aw_model::HdrFtrRef { kind: r.kind, id });
                    }
                    if let Some(s) = section_props_mut(doc, si) {
                        if footer {
                            s.footers = refs;
                        } else {
                            s.headers = refs;
                        }
                    }
                }
            });
        self.enter_header_footer(footer);
        CommandOutcome::Done
    }

    fn remove_page_numbers(&mut self) {
        let saved = self.editor.sel.clone();
        let mut targets: Vec<DocPos> = Vec::new();
        for (i, hf) in self.editor.doc.headers_footers.iter().enumerate() {
            let story = StoryId::HeaderFooter(aw_model::HfId(i as u32));
            for path in hf.story.paragraph_paths() {
                let Some(p) = hf.story.paragraph(&path) else {
                    continue;
                };
                let mut k = 0;
                for (off, ch) in p.text.char_indices() {
                    if ch == aw_model::CH_OBJECT {
                        if matches!(
                            p.objects.get(k),
                            Some(InlineObject::Field {
                                kind: FieldKind::Page
                                    | FieldKind::NumPages
                                    | FieldKind::SectionPages,
                                ..
                            })
                        ) {
                            targets.push(DocPos::new(story, path.clone(), off as u32));
                        }
                        k += 1;
                    }
                }
            }
        }
        if targets.is_empty() {
            return;
        }
        self.editor
            .edit_document("Remove Page Numbers", &mut |doc, _| {
                for pos in targets.iter().rev() {
                    let Some(p) = doc.paragraph_mut(pos.story, &pos.path) else {
                        continue;
                    };
                    remove_object_at(p, pos.offset);
                }
            });
        if !matches!(saved.focus.story, StoryId::HeaderFooter(_)) {
            self.editor.sel = saved;
        }
    }

    // -----------------------------------------------------------------------------------
    // Page setup
    // -----------------------------------------------------------------------------------

    fn margins(&mut self, preset: MarginPreset) {
        let metric = self.cfg.paper == aw_model::template::Paper::A4;
        let (t, b, l, r) = preset.points(metric);
        let tw = |v: f32| pt_to_twips(v);
        self.editor.apply_section_props(&|s| {
            s.margin_top = tw(t);
            s.margin_bottom = tw(b);
            s.margin_left = tw(l);
            s.margin_right = tw(r);
            s.gutter = 0;
        });
        let mirrored = preset.mirrored();
        if self.editor.doc.settings.mirror_margins != mirrored {
            self.editor.edit_document("Margins", &mut |doc, _| {
                Arc::make_mut(&mut doc.settings).mirror_margins = mirrored;
            });
        }
    }

    fn page_setup(&mut self, s: &PageSetupSettings) {
        let undo_before = self.editor.undo_labels().len();
        self.page_setup_steps(s);
        // "This point forward" adds a section break and then sets the new section up:
        // the dialog's one OK is one undo step (Word), so the steps become one record.
        let added = self.editor.undo_labels().len().saturating_sub(undo_before);
        if added > 1 {
            let after = self.editor.doc.clone();
            let after_sel = self.editor.sel.clone();
            if self.editor.undo_many(added) == added {
                self.editor.edit_document("Page Setup", &mut |doc, sel| {
                    *doc = after.clone();
                    *sel = after_sel.clone();
                });
            }
        }
    }

    fn page_setup_steps(&mut self, s: &PageSetupSettings) {
        let mut saved = self.editor.sel.clone();
        if s.apply_to != ApplyTo::ThisSection
            && !matches!(self.editor.sel.focus.story, StoryId::Body)
        {
            self.editor.enter_story(StoryId::Body);
            saved = self.editor.sel.clone();
        }
        match s.apply_to {
            ApplyTo::WholeDocument => self.editor.select_all(),
            ApplyTo::ThisSection => {}
            ApplyTo::ThisPointForward => {
                // Word starts a new section (Next Page) at the insertion point, unless one
                // starts there already, and sets it up through the end of the document.
                let ed = &mut self.editor;
                let (start, _) = ed.doc.ordered(&ed.sel);
                let top = start.path.top_index();
                let at_section_start = start.offset == 0
                    && start.path.table_path().is_none()
                    && (top == 0
                        || ed
                            .doc
                            .body
                            .blocks
                            .get(top - 1)
                            .and_then(|b| b.as_paragraph())
                            .is_some_and(|p| p.props.section.is_some()));
                ed.sel = Selection::caret(start);
                if !at_section_start {
                    ed.insert_break(BreakKind::SectionNextPage);
                }
                let from = ed.sel.focus.clone();
                saved = Selection::caret(from.clone());
                ed.sel = Selection {
                    anchor: from,
                    focus: ed.doc.end_pos(),
                    affinity: aw_model::Affinity::Downstream,
                    cells: None,
                };
            }
        }
        let s2 = s.clone();
        self.editor.apply_section_props(&|sp| {
            let tw = |v: f32| {
                pt_to_twips(if v.is_finite() {
                    v.clamp(0.0, 1584.0)
                } else {
                    72.0
                })
            };
            sp.margin_top = tw(s2.top);
            sp.margin_bottom = tw(s2.bottom);
            sp.margin_left = tw(s2.left);
            sp.margin_right = tw(s2.right);
            sp.gutter = tw(s2.gutter);
            let (w, h) = (tw(s2.paper_width).max(144), tw(s2.paper_height).max(144));
            sp.landscape = s2.orientation == Orientation::Landscape;
            if sp.landscape == (w > h) || w == h {
                sp.page_width = w;
                sp.page_height = h;
            } else {
                sp.page_width = h;
                sp.page_height = w;
            }
            sp.start = s2.section_start;
            sp.title_page = s2.different_first_page;
            sp.margin_header = tw(s2.header_distance);
            sp.margin_footer = tw(s2.footer_distance);
            sp.v_align = match s2.vertical_alignment {
                VerticalAlignment::Top => None,
                VerticalAlignment::Center => Some("center".into()),
                VerticalAlignment::Justified => Some("both".into()),
                VerticalAlignment::Bottom => Some("bottom".into()),
            };
        });
        let (mirror, odd_even) = (s.mirror_margins, s.different_odd_even);
        if self.editor.doc.settings.mirror_margins != mirror
            || self.editor.doc.settings.even_and_odd_headers != odd_even
        {
            self.editor.edit_document("Page Setup", &mut |doc, _| {
                let st = Arc::make_mut(&mut doc.settings);
                st.mirror_margins = mirror;
                st.even_and_odd_headers = odd_even;
            });
        }
        self.editor.sel = saved;
    }

    // -----------------------------------------------------------------------------------
    // Tables
    // -----------------------------------------------------------------------------------

    /// Run `f` on the table of the selection with its selected cells, as one undo record.
    fn edit_tables(&mut self, label: &str, f: TableEditFn<'_>) {
        let Some((story, path, cells)) = selected_cells(&self.editor.doc, &self.editor.sel) else {
            self.say("The selection isn't in a table.");
            return;
        };
        self.editor
            .edit_document(label, &mut |doc, _| f(doc, story, &path, &cells));
    }

    fn autofit(&mut self, kind: AutoFitKind) {
        self.edit_tables("AutoFit", &mut |doc, story, path, _| {
            let Some(t) = table_mut(doc, story, path) else {
                return;
            };
            match kind {
                AutoFitKind::Contents => {
                    t.props.width = Some(TableWidth::Auto);
                    t.props.fixed_layout = None;
                    for row in &mut t.rows {
                        for cell in &mut row.cells {
                            cell.props.width = Some(TableWidth::Auto);
                        }
                    }
                }
                AutoFitKind::Window => {
                    t.props.width = Some(TableWidth::Pct(5000));
                    t.props.fixed_layout = None;
                }
                AutoFitKind::FixedColumnWidth => {
                    let total: i32 = t
                        .grid
                        .iter()
                        .map(|&g| g.max(0))
                        .fold(0i32, i32::saturating_add);
                    t.props.width = Some(TableWidth::Dxa(total));
                    t.props.fixed_layout = Some(true);
                }
            }
        });
    }

    fn distribute_rows(&mut self) {
        let layout = self.layout.current().clone();
        let Some((story, path, cells)) = selected_cells(&self.editor.doc, &self.editor.sel) else {
            self.say("The selection isn't in a table.");
            return;
        };
        let mut rows: Vec<usize> = cells.iter().map(|c| c.0).collect();
        rows.sort_unstable();
        rows.dedup();
        if rows.len() < 2 {
            // Word distributes over the whole table when one row is selected.
            if let Some(t) = self
                .editor
                .doc
                .story(story)
                .and_then(|s| s.block(&path))
                .and_then(|b| b.as_table())
            {
                rows = (0..t.rows.len()).collect();
            }
        }
        let mut heights: Vec<f32> = Vec::new();
        for &r in &rows {
            let h = layout
                .pages
                .iter()
                .flat_map(|p| p.cells.iter())
                .filter(|c| c.story == story && c.table == path && c.row == r)
                .map(|c| c.rect.h)
                .fold(0.0f32, f32::max);
            heights.push(h);
        }
        let total: f32 = heights.iter().sum();
        if rows.is_empty() || total <= 0.0 {
            return;
        }
        let each = pt_to_twips(total / rows.len() as f32);
        self.editor.edit_document("Distribute Rows", &mut |doc, _| {
            if let Some(t) = table_mut(doc, story, &path) {
                for &r in &rows {
                    if let Some(row) = t.rows.get_mut(r) {
                        row.props.height = Some((each, HeightRule::AtLeast));
                    }
                }
            }
        });
    }

    fn cell_alignment(&mut self, v: CellVertical, h: Justify) {
        let va = match v {
            CellVertical::Top => CellVAlign::Top,
            CellVertical::Center => CellVAlign::Center,
            CellVertical::Bottom => CellVAlign::Bottom,
        };
        self.edit_tables("Cell Alignment", &mut |doc, story, path, cells| {
            let Some(t) = table_mut(doc, story, path) else {
                return;
            };
            for &(r, c) in cells {
                let Some(cell) = t.rows.get_mut(r).and_then(|row| row.cells.get_mut(c)) else {
                    continue;
                };
                cell.props.v_align = (va != CellVAlign::Top).then_some(va);
                for b in &mut cell.blocks {
                    if let Block::Paragraph(p) = b {
                        p.props.jc = Some(h);
                    }
                }
            }
        });
    }

    fn toggle_style_option(&mut self, opt: TableStyleOption) {
        let (name, inverted) = match opt {
            TableStyleOption::HeaderRow => ("w:firstRow", false),
            TableStyleOption::TotalRow => ("w:lastRow", false),
            TableStyleOption::BandedRows => ("w:noHBand", true),
            TableStyleOption::FirstColumn => ("w:firstColumn", false),
            TableStyleOption::LastColumn => ("w:lastColumn", false),
            TableStyleOption::BandedColumns => ("w:noVBand", true),
        };
        let shown = {
            let st = &self.ribbon.table;
            match opt {
                TableStyleOption::HeaderRow => st.header_row,
                TableStyleOption::TotalRow => st.total_row,
                TableStyleOption::BandedRows => st.banded_rows,
                TableStyleOption::FirstColumn => st.first_column,
                TableStyleOption::LastColumn => st.last_column,
                TableStyleOption::BandedColumns => st.banded_columns,
            }
        };
        // The new attribute value: the option turned the other way.
        let attr_on = if inverted { shown } else { !shown };
        self.edit_tables("Table Style Options", &mut |doc, story, path, _| {
            let Some(t) = table_mut(doc, story, path) else {
                return;
            };
            let look = t.props.look.get_or_insert_with(Vec::new);
            let val = if attr_on { "1" } else { "0" };
            match look.iter_mut().find(|(k, _)| k == name) {
                Some((_, v)) => *v = val.to_owned(),
                None => look.push((name.to_owned(), val.to_owned())),
            }
            if let Some(mask) = state::look_mask(name)
                && let Some((_, v)) = look.iter_mut().find(|(k, _)| k == "w:val")
            {
                let bits = u32::from_str_radix(v, 16).unwrap_or(0);
                let bits = if attr_on { bits | mask } else { bits & !mask };
                *v = format!("{bits:04X}");
            }
        });
    }

    fn table_borders(&mut self, choice: BorderChoice) {
        if matches!(
            choice,
            BorderChoice::DiagonalDown | BorderChoice::DiagonalUp | BorderChoice::HorizontalLine
        ) {
            self.say("That border isn't available for tables yet.");
            return;
        }
        self.edit_tables("Borders", &mut |doc, story, path, cells| {
            let Some(t) = table_mut(doc, story, path) else {
                return;
            };
            let r0 = cells.iter().map(|c| c.0).min().unwrap_or(0);
            let r1 = cells.iter().map(|c| c.0).max().unwrap_or(0);
            let cols = grid_columns(t, cells);
            let (g0, g1) = (
                cols.first().copied().unwrap_or(0),
                cols.last().copied().unwrap_or(0),
            );
            let whole =
                r0 == 0 && r1 + 1 >= t.rows.len() && g0 == 0 && g1 + 1 >= t.grid.len().max(1);
            if whole {
                let b = |on: bool| Some(if on { border() } else { nil_border() });
                let tb = t.props.borders.get_or_insert_with(TableBorders::default);
                match choice {
                    BorderChoice::All => {
                        *tb = TableBorders {
                            top: b(true),
                            left: b(true),
                            bottom: b(true),
                            right: b(true),
                            inside_h: b(true),
                            inside_v: b(true),
                        }
                    }
                    BorderChoice::None => {
                        *tb = TableBorders {
                            top: b(false),
                            left: b(false),
                            bottom: b(false),
                            right: b(false),
                            inside_h: b(false),
                            inside_v: b(false),
                        }
                    }
                    BorderChoice::Outside => {
                        tb.top = b(true);
                        tb.left = b(true);
                        tb.bottom = b(true);
                        tb.right = b(true);
                    }
                    BorderChoice::Inside => {
                        tb.inside_h = b(true);
                        tb.inside_v = b(true);
                    }
                    BorderChoice::InsideHorizontal => tb.inside_h = b(true),
                    BorderChoice::InsideVertical => tb.inside_v = b(true),
                    BorderChoice::Top => tb.top = b(true),
                    BorderChoice::Bottom => tb.bottom = b(true),
                    BorderChoice::Left => tb.left = b(true),
                    BorderChoice::Right => tb.right = b(true),
                    _ => {}
                }
                // Cell-level borders would override the table's.
                for row in &mut t.rows {
                    for cell in &mut row.cells {
                        cell.props.borders = None;
                    }
                }
                return;
            }
            for &(r, c) in cells {
                let first_col = t.rows.get(r).map_or(0, |row| {
                    row.props.grid_before.unwrap_or(0) as usize
                        + row
                            .cells
                            .iter()
                            .take(c)
                            .map(|x| x.props.grid_span.unwrap_or(1).max(1) as usize)
                            .sum::<usize>()
                });
                let Some(cell) = t.rows.get_mut(r).and_then(|row| row.cells.get_mut(c)) else {
                    continue;
                };
                let span = cell.props.grid_span.unwrap_or(1).max(1) as usize;
                let last_col = first_col + span - 1;
                let (top, bottom, left, right) =
                    (r == r0, r == r1, first_col == g0, last_col == g1);
                let cb = cell.props.borders.get_or_insert_with(TableBorders::default);
                let set = |slot: &mut Option<Border>, on: bool| {
                    *slot = Some(if on { border() } else { nil_border() })
                };
                match choice {
                    BorderChoice::All => {
                        set(&mut cb.top, true);
                        set(&mut cb.bottom, true);
                        set(&mut cb.left, true);
                        set(&mut cb.right, true);
                    }
                    BorderChoice::None => {
                        set(&mut cb.top, false);
                        set(&mut cb.bottom, false);
                        set(&mut cb.left, false);
                        set(&mut cb.right, false);
                    }
                    BorderChoice::Outside => {
                        if top {
                            set(&mut cb.top, true)
                        }
                        if bottom {
                            set(&mut cb.bottom, true)
                        }
                        if left {
                            set(&mut cb.left, true)
                        }
                        if right {
                            set(&mut cb.right, true)
                        }
                    }
                    BorderChoice::Inside
                    | BorderChoice::InsideHorizontal
                    | BorderChoice::InsideVertical => {
                        let h = !matches!(choice, BorderChoice::InsideVertical);
                        let v = !matches!(choice, BorderChoice::InsideHorizontal);
                        if h && !top {
                            set(&mut cb.top, true)
                        }
                        if h && !bottom {
                            set(&mut cb.bottom, true)
                        }
                        if v && !left {
                            set(&mut cb.left, true)
                        }
                        if v && !right {
                            set(&mut cb.right, true)
                        }
                    }
                    BorderChoice::Top if top => set(&mut cb.top, true),
                    BorderChoice::Bottom if bottom => set(&mut cb.bottom, true),
                    BorderChoice::Left if left => set(&mut cb.left, true),
                    BorderChoice::Right if right => set(&mut cb.right, true),
                    _ => {}
                }
            }
        });
    }

    fn paragraph_borders(&mut self, choice: BorderChoice) {
        let pos = self.editor.sel.focus.clone();
        let current = self
            .editor
            .doc
            .paragraph_at(&pos)
            .and_then(|p| p.props.borders.clone())
            .unwrap_or_default();
        let has = |b: &Option<Border>| b.as_ref().is_some_and(Border::is_visible);
        let mut para = Border::single(SINGLE_BORDER);
        para.space = 1;
        let on = |b: &Border| Some(b.clone());
        let new = match choice {
            BorderChoice::None => None,
            BorderChoice::All => Some(ParaBorders {
                top: on(&para),
                left: Some(Border {
                    space: 4,
                    ..para.clone()
                }),
                bottom: on(&para),
                right: Some(Border {
                    space: 4,
                    ..para.clone()
                }),
                between: on(&para),
                bar: None,
            }),
            BorderChoice::Outside => Some(ParaBorders {
                top: on(&para),
                left: Some(Border {
                    space: 4,
                    ..para.clone()
                }),
                bottom: on(&para),
                right: Some(Border {
                    space: 4,
                    ..para.clone()
                }),
                between: current.between.clone(),
                bar: None,
            }),
            BorderChoice::Inside | BorderChoice::InsideHorizontal => Some(ParaBorders {
                between: if has(&current.between) {
                    None
                } else {
                    on(&para)
                },
                ..current.clone()
            }),
            BorderChoice::InsideVertical => Some(current.clone()),
            BorderChoice::Top => Some(ParaBorders {
                top: if has(&current.top) { None } else { on(&para) },
                ..current.clone()
            }),
            BorderChoice::Bottom => Some(ParaBorders {
                bottom: if has(&current.bottom) {
                    None
                } else {
                    on(&para)
                },
                ..current.clone()
            }),
            BorderChoice::Left => Some(ParaBorders {
                left: if has(&current.left) {
                    None
                } else {
                    Some(Border {
                        space: 4,
                        ..para.clone()
                    })
                },
                ..current.clone()
            }),
            BorderChoice::Right => Some(ParaBorders {
                right: if has(&current.right) {
                    None
                } else {
                    Some(Border {
                        space: 4,
                        ..para.clone()
                    })
                },
                ..current.clone()
            }),
            _ => return,
        };
        let new = new.filter(|b| *b != ParaBorders::default());
        self.editor.apply_para_props(&|p| p.borders = new.clone());
    }

    // -----------------------------------------------------------------------------------
    // Pictures, Unicode, notes, TOC
    // -----------------------------------------------------------------------------------

    fn reset_picture(&mut self) -> CommandOutcome {
        let ed = &self.editor;
        let Some((pos, _)) = state::selected_picture(&ed.doc, ed) else {
            return CommandOutcome::Unavailable("Select a picture first.".into());
        };
        let image = ed.doc.paragraph_at(&pos).and_then(|p| {
            match p.objects.get(p.object_index_at(pos.offset)?)? {
                InlineObject::Image(img) => Some(img.image),
                InlineObject::Opaque {
                    fallback_image: Some((id, _, _)),
                    ..
                } => Some(*id),
                _ => None,
            }
        });
        let px = image
            .and_then(|id| ed.doc.images.get(id))
            .and_then(|e| files::picture_from_bytes(e.bytes.to_vec()))
            .map(|p| p.px);
        let Some(px) = px else {
            return CommandOutcome::Unavailable("This picture's original size isn't known.".into());
        };
        let (w, h) = self.picture_box();
        let size = files::fit_picture(px, w, h);
        self.editor.resize_image(&pos, size);
        CommandOutcome::Done
    }

    fn toggle_unicode(&mut self) {
        let ed = &mut self.editor;
        if !ed.sel.is_caret() {
            let text = ed.selected_text();
            if let Some((len, rep)) = toggle_unicode(&text)
                && len == text.len()
            {
                ed.insert_text(&rep);
            }
            return;
        }
        let pos = ed.sel.focus.clone();
        let Some(p) = ed.doc.paragraph_at(&pos) else {
            return;
        };
        let off = (pos.offset as usize).min(p.text.len());
        let Some(before) = p.text.get(..off) else {
            return;
        };
        let Some((len, rep)) = toggle_unicode(before) else {
            return;
        };
        let start = (off - len) as u32;
        ed.sel = Selection {
            anchor: pos.with_offset(start),
            focus: pos.clone(),
            affinity: aw_model::Affinity::Downstream,
            cells: None,
        };
        ed.insert_text(&rep);
    }

    fn insert_note(&mut self, footnote: bool) -> CommandOutcome {
        let ed = &mut self.editor;
        if ed.sel.focus.story != StoryId::Body {
            return CommandOutcome::Unavailable(
                "Notes can only be inserted in the main text.".into(),
            );
        }
        if !ed.sel.is_caret() {
            let end = ed.doc.ordered(&ed.sel).1;
            ed.set_caret(end, aw_model::Affinity::Downstream, false);
        }
        let pos = ed.sel.focus.clone();
        // Shift+F5 from the note text comes back here, after the reference mark.
        self.note_edit_position(
            pos.with_offset(pos.offset + aw_model::CH_OBJECT.len_utf8() as u32),
        );
        let ed = &mut self.editor;
        let mut new_id = None;
        ed.edit_document(
            if footnote {
                "Insert Footnote"
            } else {
                "Insert Endnote"
            },
            &mut |doc, _| {
                let (ref_name, text_name) = if footnote {
                    ("footnote reference", "footnote text")
                } else {
                    ("endnote reference", "endnote text")
                };
                let ref_style = doc.ensure_builtin_style(ref_name);
                let text_style = doc.ensure_builtin_style(text_name);
                let notes = if footnote {
                    &doc.footnotes
                } else {
                    &doc.endnotes
                };
                let id = notes
                    .iter()
                    .map(|n| n.id.0)
                    .max()
                    .unwrap_or(0)
                    .max(0)
                    .saturating_add(1);
                let id = NoteId(id);
                let ref_props = RunProps {
                    style: Some(ref_style.clone()),
                    ..RunProps::default()
                };
                let Some(p) = doc.paragraph_mut(StoryId::Body, &pos.path) else {
                    return;
                };
                let obj = if footnote {
                    InlineObject::FootnoteRef(id)
                } else {
                    InlineObject::EndnoteRef(id)
                };
                insert_object_at(p, pos.offset, obj, ref_props.clone());
                let mut note_para = aw_model::Paragraph::new(ParaProps {
                    style: Some(text_style),
                    ..ParaProps::default()
                });
                insert_object_at(&mut note_para, 0, InlineObject::NoteNumber, ref_props);
                let end = note_para.len();
                insert_text_at(&mut note_para, end, " ", RunProps::default());
                let note = aw_model::Note {
                    id,
                    kind: if footnote {
                        NoteKind::Footnote
                    } else {
                        NoteKind::Endnote
                    },
                    special: None,
                    story: aw_model::Story::from_blocks(vec![Block::Paragraph(note_para)]),
                };
                if footnote {
                    doc.footnotes.push(note);
                } else {
                    doc.endnotes.push(note);
                }
                new_id = Some(id);
            },
        );
        if let Some(id) = new_id {
            let story = if footnote {
                StoryId::Footnote(id)
            } else {
                StoryId::Endnote(id)
            };
            self.editor.enter_story(story);
            self.editor
                .move_caret(Move::DocEnd, false, &aw_layout::LayoutDoc::default());
        }
        CommandOutcome::Done
    }

    /// Go To Footnote/Endnote: "n" goes to note n, "+n"/"-n" n notes on from the caret
    /// and nothing (or a bare sign) to the next or previous one, as for pages.
    fn go_to_note(&mut self, footnote: bool, value: &str) -> CommandOutcome {
        let (sign, digits) = match value.strip_prefix('+') {
            Some(rest) => (Some(false), rest.trim()),
            None => match value.strip_prefix('-') {
                Some(rest) => (Some(true), rest.trim()),
                None => (None, value),
            },
        };
        if digits.is_empty() {
            return self.next_note(footnote, sign == Some(true));
        }
        let what = if footnote { "footnote" } else { "endnote" };
        let Ok(n) = digits.parse::<usize>() else {
            return CommandOutcome::Unavailable(format!("Enter a {what} number."));
        };
        if self.editor.sel.focus.story != StoryId::Body {
            self.editor.enter_story(StoryId::Body);
        }
        let refs = self.note_refs(footnote);
        let cur = self.editor.sel.focus.clone();
        let key = |p: &DocPos| (p.path.clone(), p.offset);
        // A number past the end goes to the last one, and one before the start to the
        // first, as Go To does for pages, lines and sections (Word).
        let target = match sign {
            None => (n >= 1)
                .then(|| refs.get((n - 1).min(refs.len().saturating_sub(1))))
                .flatten(),
            Some(false) => refs
                .iter()
                .filter(|p| key(p) > key(&cur))
                .nth(n.max(1) - 1)
                .or_else(|| refs.last()),
            Some(true) => refs
                .iter()
                .rev()
                .filter(|p| key(p) < key(&cur))
                .nth(n.max(1) - 1)
                .or_else(|| refs.first()),
        };
        match target.cloned() {
            Some(p) => {
                self.editor
                    .set_caret(p, aw_model::Affinity::Downstream, false);
                CommandOutcome::Done
            }
            None if refs.is_empty() => {
                CommandOutcome::Unavailable(format!("This document has no {what}s."))
            }
            None => CommandOutcome::Unavailable(format!(
                "Enter a {what} number from 1 to {}.",
                refs.len()
            )),
        }
    }

    /// Where the footnote (or endnote) references are in the main text, in order.
    fn note_refs(&self, footnote: bool) -> Vec<DocPos> {
        let ed = &self.editor;
        let mut refs: Vec<DocPos> = Vec::new();
        for path in ed.doc.body.paragraph_paths() {
            let Some(p) = ed.doc.body.paragraph(&path) else {
                continue;
            };
            let mut k = 0;
            for (off, ch) in p.text.char_indices() {
                if ch == aw_model::CH_OBJECT {
                    let hit = matches!(
                        (p.objects.get(k), footnote),
                        (Some(InlineObject::FootnoteRef(_)), true)
                            | (Some(InlineObject::EndnoteRef(_)), false)
                    );
                    if hit {
                        refs.push(DocPos::new(StoryId::Body, path.clone(), off as u32));
                    }
                    k += 1;
                }
            }
        }
        refs
    }

    fn next_note(&mut self, footnote: bool, back: bool) -> CommandOutcome {
        if self.editor.sel.focus.story != StoryId::Body {
            self.editor.enter_story(StoryId::Body);
        }
        let refs = self.note_refs(footnote);
        let ed = &mut self.editor;
        let cur = ed.sel.focus.clone();
        let key = |p: &DocPos| (p.path.clone(), p.offset);
        let target = if back {
            refs.iter().rev().find(|p| key(p) < key(&cur)).cloned()
        } else {
            refs.iter().find(|p| key(p) > key(&cur)).cloned()
        };
        match target {
            Some(p) => {
                ed.set_caret(p, aw_model::Affinity::Downstream, false);
                CommandOutcome::Done
            }
            None => CommandOutcome::Unavailable(format!(
                "There are no more {}.",
                if footnote { "footnotes" } else { "endnotes" }
            )),
        }
    }

    fn insert_toc(&mut self, style: TocStyle) -> CommandOutcome {
        if self.editor.sel.focus.story != StoryId::Body || self.editor.sel.focus.path.0.len() != 1 {
            return CommandOutcome::Unavailable(
                "A table of contents can only be inserted in the main text, outside tables.".into(),
            );
        }
        if self.toc_range().is_some() {
            return self.update_toc();
        }
        let layout = self.current_layout_now();
        let top = self.editor.sel.focus.path.top_index();
        let entries = toc_entries(&layout, style == TocStyle::Manual);
        let title = match style {
            TocStyle::Automatic1 => Some("Contents"),
            TocStyle::Automatic2 => Some("Table of Contents"),
            TocStyle::Manual => Some("Table of Contents"),
        };
        // Before the caret paragraph when the caret is at its start, else after it.
        let at = if self.editor.sel.focus.offset == 0 {
            top
        } else {
            top + 1
        };
        self.editor
            .edit_document("Table of Contents", &mut |doc, sel| {
                let blocks = build_toc(doc, title, &entries);
                let n = blocks.len();
                for (k, b) in blocks.into_iter().enumerate() {
                    doc.body.blocks.insert(at + k, Arc::new(b));
                }
                *sel = Selection::caret(DocPos::body(at + n, 0));
            });
        CommandOutcome::Done
    }

    /// The top-level block range of the TOC field (begin .. end inclusive).
    fn toc_range(&self) -> Option<(usize, usize)> {
        let blocks = &self.editor.doc.body.blocks;
        let mut start = None;
        let mut depth = 0i32;
        for (i, b) in blocks.iter().enumerate() {
            let Block::Paragraph(p) = &**b else { continue };
            for m in &p.markers {
                match &m.kind {
                    MarkerKind::FieldBegin { instr, .. } => {
                        if start.is_none()
                            && instr.trim_start().to_ascii_uppercase().starts_with("TOC")
                        {
                            start = Some(i);
                            depth = 0;
                        }
                        if start.is_some() {
                            depth += 1;
                        }
                    }
                    MarkerKind::FieldEnd if start.is_some() => {
                        depth -= 1;
                        if depth == 0 {
                            let s = start?;
                            // Include a "Contents" title paragraph styled TOC Heading.
                            let s = if s > 0
                                && blocks
                                    .get(s - 1)
                                    .and_then(|b| b.as_paragraph())
                                    .is_some_and(|p| {
                                        p.props
                                            .style
                                            .as_deref()
                                            .is_some_and(|st| st.eq_ignore_ascii_case("TOCHeading"))
                                    }) {
                                s - 1
                            } else {
                                s
                            };
                            return Some((s, i));
                        }
                    }
                    _ => {}
                }
            }
        }
        None
    }

    fn update_toc(&mut self) -> CommandOutcome {
        let Some((s, e)) = self.toc_range() else {
            return CommandOutcome::Unavailable("This document has no table of contents.".into());
        };
        let title = self
            .editor
            .doc
            .body
            .paragraph(&BlockPath::top(s))
            .filter(|p| p.props.style.as_deref() == Some("TOCHeading"))
            .map(|p| p.plain_text());
        // Lay out without the old TOC paragraphs' influence on numbering: same document.
        let layout = self.current_layout_now();
        let mut entries = toc_entries(&layout, false);
        entries.retain(|en| !(s..=e).contains(&en.top));
        let saved = self.editor.sel.clone();
        self.editor.edit_document("Update Table", &mut |doc, sel| {
            let blocks = build_toc(doc, title.as_deref(), &entries);
            doc.body.blocks.drain(s..=e);
            let n = blocks.len();
            for (k, b) in blocks.into_iter().enumerate() {
                doc.body.blocks.insert(s + k, Arc::new(b));
            }
            let _ = n;
            *sel = saved.clone();
        });
        CommandOutcome::Done
    }

    fn remove_toc(&mut self) -> CommandOutcome {
        let Some((s, e)) = self.toc_range() else {
            return CommandOutcome::Unavailable("This document has no table of contents.".into());
        };
        self.editor
            .edit_document("Remove Table of Contents", &mut |doc, sel| {
                doc.body.blocks.drain(s..=e);
                if doc.body.blocks.is_empty() {
                    doc.body
                        .blocks
                        .push(Arc::new(Block::Paragraph(aw_model::Paragraph::default())));
                }
                *sel = Selection::caret(DocPos::body(s.min(doc.body.blocks.len() - 1), 0));
            });
        CommandOutcome::Done
    }
}

/// One TOC line.
#[derive(Clone, Debug)]
pub struct TocEntry {
    pub level: u8,
    pub text: String,
    pub page: String,
    pub top: usize,
}

fn toc_entries(layout: &aw_layout::LayoutDoc, manual: bool) -> Vec<TocEntry> {
    layout
        .headings
        .iter()
        .filter(|h| h.level < 3)
        .map(|h| TocEntry {
            level: h.level,
            text: if manual {
                "Type chapter title (level 1)".into()
            } else {
                h.text.clone()
            },
            page: layout
                .pages
                .get(h.page)
                .map_or_else(|| (h.page + 1).to_string(), |p| p.number_text.clone()),
            top: h.path.top_index(),
        })
        .collect()
}

/// The TOC paragraphs: an optional "Contents" heading, then one paragraph per heading
/// with a right-aligned dotted tab to the page number, wrapped in a TOC field.
fn build_toc(doc: &mut Document, title: Option<&str>, entries: &[TocEntry]) -> Vec<Block> {
    let width = doc.final_section.text_width().max(1440);
    let mut out = Vec::new();
    if let Some(t) = title {
        let id = doc.ensure_builtin_style("TOC Heading");
        out.push(Block::Paragraph(aw_model::Paragraph::with_text(
            ParaProps {
                style: Some(id),
                ..ParaProps::default()
            },
            t,
            RunProps::default(),
        )));
    }
    let instr = " TOC \\o \"1-3\" \\h \\z \\u ".to_owned();
    let mut paras: Vec<aw_model::Paragraph> = Vec::new();
    if entries.is_empty() {
        paras.push(aw_model::Paragraph::with_text(
            ParaProps::default(),
            "No table of contents entries found.",
            RunProps {
                bold: Some(true),
                ..RunProps::default()
            },
        ));
    }
    for en in entries {
        let id = doc.ensure_builtin_style(&format!("toc {}", en.level + 1));
        let text = format!("{}\t{}", en.text, en.page);
        paras.push(aw_model::Paragraph::with_text(
            ParaProps {
                style: Some(id),
                tabs: Some(vec![aw_model::TabStop {
                    pos: width - 10,
                    kind: aw_model::TabKind::Right,
                    leader: aw_model::TabLeader::Dot,
                }]),
                ..ParaProps::default()
            },
            &text,
            RunProps::default(),
        ));
    }
    if let Some(first) = paras.first_mut() {
        first.markers.insert(
            0,
            aw_model::Marker {
                offset: 0,
                kind: MarkerKind::FieldBegin { instr, extra: None },
            },
        );
        first.markers.insert(
            1,
            aw_model::Marker {
                offset: 0,
                kind: MarkerKind::FieldSeparate,
            },
        );
    }
    // The field ends in an empty paragraph after the entries, as Word writes it.
    let mut end = aw_model::Paragraph::default();
    end.markers.push(aw_model::Marker {
        offset: 0,
        kind: MarkerKind::FieldEnd,
    });
    paras.push(end);
    out.extend(paras.into_iter().map(Block::Paragraph));
    out
}

/// Insert one inline object at `offset` with its own run properties.
pub fn insert_object_at(
    p: &mut aw_model::Paragraph,
    offset: u32,
    obj: InlineObject,
    props: RunProps,
) {
    let off = (offset as usize).min(p.text.len());
    let off = (0..=off)
        .rev()
        .find(|&o| p.text.is_char_boundary(o))
        .unwrap_or(0);
    let k = p.text[..off].matches(aw_model::CH_OBJECT).count();
    p.objects.insert(k.min(p.objects.len()), obj);
    insert_text_at(p, off as u32, &aw_model::CH_OBJECT.to_string(), props);
}

/// Insert `text` (no special characters) at `offset` as a run with `props`.
pub fn insert_text_at(p: &mut aw_model::Paragraph, offset: u32, text: &str, props: RunProps) {
    let off = (offset as usize).min(p.text.len());
    let off = (0..=off)
        .rev()
        .find(|&o| p.text.is_char_boundary(o))
        .unwrap_or(0);
    let n = text.len() as u32;
    p.text.insert_str(off, text);
    // Split the span containing `off` and put the new run between.
    let mut spans = Vec::with_capacity(p.spans.len() + 2);
    let mut start = 0u32;
    let mut placed = false;
    for s in p.spans.drain(..) {
        let end = start + s.len;
        if !placed && (off as u32) >= start && (off as u32) < end {
            let left = off as u32 - start;
            if left > 0 {
                spans.push(aw_model::Span {
                    len: left,
                    ..s.clone()
                });
            }
            spans.push(aw_model::Span::new(n, props.clone()));
            spans.push(aw_model::Span {
                len: s.len - left,
                ..s
            });
            placed = true;
        } else {
            spans.push(s);
        }
        start = end;
    }
    if !placed {
        spans.push(aw_model::Span::new(n, props));
    }
    p.spans = spans;
    for m in &mut p.markers {
        if m.offset > off as u32 {
            m.offset += n;
        }
    }
    p.normalize();
}

/// Remove the object character at `offset` (and its object).
pub fn remove_object_at(p: &mut aw_model::Paragraph, offset: u32) {
    let off = offset as usize;
    if !p
        .text
        .get(off..)
        .is_some_and(|t| t.starts_with(aw_model::CH_OBJECT))
    {
        return;
    }
    let k = p.text[..off].matches(aw_model::CH_OBJECT).count();
    if k < p.objects.len() {
        p.objects.remove(k);
    }
    let n = aw_model::CH_OBJECT.len_utf8() as u32;
    p.text.replace_range(off..off + n as usize, "");
    let mut start = 0u32;
    for s in &mut p.spans {
        let end = start + s.len;
        if (offset) >= start && offset < end {
            s.len -= n;
        }
        start = end;
    }
    for m in &mut p.markers {
        if m.offset > offset {
            m.offset = m.offset.saturating_sub(n).max(offset);
        }
    }
    p.normalize();
}

/// Paragraph direct properties merged over a style's (set values win).
fn merge_para(base: &ParaProps, top: &ParaProps) -> ParaProps {
    macro_rules! pick {
        ($($f:ident),*) => {
            ParaProps { $($f: top.$f.clone().or_else(|| base.$f.clone()),)* ..base.clone() }
        };
    }
    pick!(
        keep_next,
        keep_lines,
        page_break_before,
        widow_control,
        borders,
        shading,
        tabs,
        space_before,
        space_before_auto,
        space_after,
        space_after_auto,
        line,
        line_rule,
        ind_left,
        ind_right,
        ind_first_line,
        ind_hanging,
        contextual_spacing,
        jc,
        outline_lvl
    )
}

/// The columns of a Columns preset for a section.
pub fn column_preset(s: &SectionProps, preset: ColumnPreset) -> Columns {
    let space = if s.columns.space > 0 {
        s.columns.space
    } else {
        720
    };
    let tw = s.text_width().max(1440);
    match preset {
        ColumnPreset::One => Columns {
            count: 1,
            space,
            ..Columns::default()
        },
        ColumnPreset::Two | ColumnPreset::Three => Columns {
            count: if preset == ColumnPreset::Two { 2 } else { 3 },
            space,
            equal_width: true,
            separator: s.columns.separator,
            cols: Vec::new(),
        },
        ColumnPreset::Left | ColumnPreset::Right => {
            let avail = (tw - space).max(720);
            let narrow = avail * 3 / 10;
            let wide = avail - narrow;
            let cols = if preset == ColumnPreset::Left {
                vec![(narrow, space), (wide, 0)]
            } else {
                vec![(wide, space), (narrow, 0)]
            };
            Columns {
                count: 2,
                space,
                equal_width: false,
                separator: s.columns.separator,
                cols,
            }
        }
    }
}

/// Run an undo or redo step, keeping the document properties as they are: an undo step
/// puts back the whole document as it was, but Word never takes back File > Info
/// changes (Title, Tags, Author ...), which are not on its undo stack.
fn keeping_properties<T>(
    ed: &mut aw_edit::Editor,
    step: impl FnOnce(&mut aw_edit::Editor) -> T,
) -> T {
    let core = ed.doc.core.clone();
    let out = step(ed);
    ed.doc.core = core;
    out
}

/// What Replace All says when it asks nothing more. (After a Replace All limited to the
/// selection, with matches left in the rest of the document, the host asks instead,
/// [`HostQuestion::SearchRemainder`].)
fn replace_all_message(r: &aw_edit::ReplaceAllReport, q: &FindQuery) -> String {
    let made = |n: usize| match n {
        1 => "1 replacement".to_owned(),
        n => format!("{n} replacements"),
    };
    match r.replaced {
        0 => not_found_message(q).to_owned(),
        n => format!("All done. We made {}.", made(n)),
    }
}

/// What Find says when nothing matched: a malformed wildcard pattern is reported as such
/// (Word), not as text that isn't there.
fn not_found_message(q: &FindQuery) -> &'static str {
    if q.use_wildcards && wildcard_pattern_malformed(&q.text) {
        "The Find What text contains a Pattern Match expression which is not valid."
    } else {
        "We couldn't find what you were looking for."
    }
}

/// A wildcard pattern whose brackets don't pair up (`[a-`, `(ab`, `x{2`), whose `{}`
/// holds anything but `n`, `n,` or `n,m`, or that ends in a lone `\`. Conservative: it
/// is only asked once a search found nothing.
fn wildcard_pattern_malformed(q: &str) -> bool {
    let chars: Vec<char> = q.chars().collect();
    let mut depth = 0i32;
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                if i + 1 >= chars.len() {
                    return true;
                }
                i += 1;
            }
            '[' => match chars[i + 1..].iter().position(|&c| c == ']') {
                Some(n) if n > 0 => i += n + 1,
                _ => return true,
            },
            ']' => return true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return true;
                }
            }
            '{' => {
                let Some(n) = chars[i + 1..].iter().position(|&c| c == '}') else {
                    return true;
                };
                let inner: String = chars[i + 1..i + 1 + n].iter().collect();
                if count_spec(&inner).is_none() || i == 0 {
                    return true;
                }
                i += n + 1;
            }
            '}' => return true,
            _ => {}
        }
        i += 1;
    }
    depth != 0
}

/// A wildcard count `{n}`, `{n,}`, `{n,m}` as aw-edit reads it: Word's list separator
/// `;` works like `,` (`{1;2}`), counts go up to 255 and `m` is at least `n`.
fn count_spec(spec: &str) -> Option<(usize, Option<usize>)> {
    let spec = spec.replace(';', ",");
    let num = |s: &str| s.trim().parse::<usize>().ok().filter(|n| *n <= 255);
    match spec.split_once(',') {
        None => num(&spec).map(|n| (n, Some(n))),
        Some((a, b)) => {
            let min = if a.trim().is_empty() { 0 } else { num(a)? };
            if b.trim().is_empty() {
                Some((min, None))
            } else {
                let max = num(b)?;
                (max >= min).then_some((min, Some(max)))
            }
        }
    }
}

/// Shrink a selection within one paragraph so it ends before the spaces it ends with
/// (unless it is only spaces).
fn trim_trailing_spaces(ed: &mut aw_edit::Editor) {
    if ed.sel.is_caret() || ed.sel.cells.is_some() {
        return;
    }
    let (a, b) = ed.doc.ordered(&ed.sel);
    if a.story != b.story || a.path != b.path {
        return;
    }
    let Some(p) = ed.doc.paragraph(a.story, &a.path) else {
        return;
    };
    let Some(piece) = p.text.get(a.offset as usize..b.offset as usize) else {
        return;
    };
    let kept = piece.trim_end_matches([' ', '\u{a0}']).len();
    if kept > 0 && kept < piece.len() {
        let end = a.with_offset(a.offset + kept as u32);
        ed.sel = Selection {
            anchor: a,
            focus: end,
            affinity: aw_model::Affinity::Downstream,
            cells: None,
        };
    }
}

/// A typed address as a link target: `www.` gets `http://`, a bare address `mailto:`,
/// and a bare domain (`example.org`, `example.org/page`) becomes `http://example.org/`
/// as in Word.
pub fn normalize_link(addr: &str) -> String {
    let a = addr.trim();
    let lower = a.to_ascii_lowercase();
    if lower.starts_with("www.") {
        format!("http://{a}")
    } else if let Some(host) = bare_domain(a) {
        if host.len() == a.len() {
            format!("http://{a}/")
        } else {
            format!("http://{a}")
        }
    } else if !a.contains("://")
        && !lower.starts_with("mailto:")
        && !a.starts_with('#')
        && a.contains('@')
        && !a.contains(' ')
    {
        format!("mailto:{a}")
    } else {
        a.to_owned()
    }
}

/// The host part of an address typed without a scheme that is a domain name
/// (`example.org`, `docs.example.org/a?b`): labels of letters, digits and hyphens, at
/// least two of them, the last one alphabetic. Not a file name or a bookmark.
fn bare_domain(a: &str) -> Option<&str> {
    if a.contains(':') || a.contains('@') || a.contains(' ') || a.contains('\\') {
        return None;
    }
    let host = a.split(['/', '?', '#']).next().unwrap_or("");
    let labels: Vec<&str> = host.split('.').collect();
    let label_ok = |l: &&str| {
        !l.is_empty()
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    let tld = labels.last()?;
    // A file name such as "report.docx" has a known document extension: not a domain.
    let file_like = matches!(
        tld.to_ascii_lowercase().as_str(),
        "docx"
            | "doc"
            | "dotx"
            | "docm"
            | "dotm"
            | "pdf"
            | "txt"
            | "xlsx"
            | "pptx"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "htm"
            | "html"
            | "md"
            | "csv"
            | "odt"
            | "rtf"
    );
    (labels.len() >= 2
        && labels.iter().all(label_ok)
        && tld.len() >= 2
        && tld.chars().all(|c| c.is_ascii_alphabetic())
        && !file_like)
        .then_some(host)
}

/// Font dialog values onto run properties (`None` fields unchanged).
pub fn apply_font_settings(rp: &mut RunProps, f: &crate::command::FontSettings) {
    if let Some(sz) = f.size
        && sz.is_finite()
    {
        rp.size = Some(aw_model::pt_to_hp(sz.clamp(1.0, 1638.0)));
    }
    if let Some(b) = f.bold {
        rp.bold = Some(b);
    }
    if let Some(i) = f.italic {
        rp.italic = Some(i);
    }
    if let Some(u) = &f.underline {
        let color = f
            .underline_color
            .and_then(color_ref)
            .or_else(|| rp.underline.as_ref().and_then(|x| x.color));
        rp.underline = Some(aw_model::Underline {
            style: u.clone(),
            color,
        });
    } else if let Some(c) = f.underline_color
        && let Some(u) = rp.underline.as_mut()
    {
        u.color = color_ref(c);
    }
    if let Some(c) = f.color {
        rp.color = color_ref(c);
    }
    if let Some(s) = f.strikethrough {
        rp.strike = Some(s);
        if s {
            rp.dstrike = Some(false);
        }
    }
    if let Some(s) = f.double_strikethrough {
        rp.dstrike = Some(s);
        if s {
            rp.strike = Some(false);
        }
    }
    match (f.superscript, f.subscript) {
        (Some(true), _) => rp.vert_align = Some(aw_model::VertAlign::Superscript),
        (_, Some(true)) => rp.vert_align = Some(aw_model::VertAlign::Subscript),
        (Some(false), Some(false)) | (Some(false), None) | (None, Some(false)) => {
            rp.vert_align = Some(aw_model::VertAlign::Baseline)
        }
        _ => {}
    }
    if let Some(s) = f.small_caps {
        rp.small_caps = Some(s);
    }
    if let Some(s) = f.all_caps {
        rp.caps = Some(s);
    }
    if let Some(h) = f.hidden {
        rp.hidden = Some(h);
    }
    if let Some(sc) = f.scale_percent {
        rp.scale = Some(sc.clamp(1, 600));
    }
    if let Some(sp) = f.spacing
        && sp.is_finite()
    {
        rp.char_spacing = Some(pt_to_twips(sp.clamp(-1584.0, 1584.0)));
    }
    if let Some(pos) = f.position
        && pos.is_finite()
    {
        rp.position = Some((pos * 2.0).round().clamp(-3168.0, 3168.0) as i16);
    }
    if let Some(k) = f.kerning_min {
        rp.kern = Some(match k {
            Some(pt) if pt.is_finite() && pt > 0.0 => aw_model::pt_to_hp(pt.clamp(1.0, 1638.0)),
            _ => 0,
        });
    }
}

/// Paragraph dialog values onto paragraph properties (`None` fields unchanged).
pub fn apply_paragraph_settings(p: &mut ParaProps, s: &crate::command::ParagraphSettings) {
    let tw = |v: f32| {
        pt_to_twips(if v.is_finite() {
            v.clamp(-1584.0, 1584.0)
        } else {
            0.0
        })
    };
    if let Some(j) = s.alignment {
        p.jc = Some(j);
        p.jc_raw = None;
    }
    if let Some(l) = s.outline_level {
        p.outline_lvl = (l < 9).then_some(l);
    }
    if let Some(v) = s.indent_left {
        p.ind_left = Some(tw(v));
    }
    if let Some(v) = s.indent_right {
        p.ind_right = Some(tw(v));
    }
    if let Some(sp) = s.special {
        match sp {
            crate::command::SpecialIndent::None => {
                p.ind_first_line = Some(0);
                p.ind_hanging = None;
            }
            crate::command::SpecialIndent::FirstLine(v) => {
                p.ind_first_line = Some(tw(v).max(0));
                p.ind_hanging = None;
            }
            crate::command::SpecialIndent::Hanging(v) => {
                p.ind_hanging = Some(tw(v).max(0));
                p.ind_first_line = None;
            }
        }
    }
    if let Some(m) = s.mirror_indents {
        p.mirror_indents = Some(m);
    }
    if let Some(v) = s.space_before {
        p.space_before = Some(tw(v).max(0));
        p.space_before_auto = None;
    }
    if let Some(v) = s.space_after {
        p.space_after = Some(tw(v).max(0));
        p.space_after_auto = None;
    }
    if let Some(c) = s.contextual_spacing {
        p.contextual_spacing = Some(c);
    }
    if let Some(ls) = s.line_spacing {
        let (line, rule) = ls.to_ooxml();
        p.line = Some(line.clamp(1, 31680));
        p.line_rule = Some(rule);
    }
    for (dst, src) in [
        (&mut p.widow_control, s.widow_control),
        (&mut p.keep_next, s.keep_with_next),
        (&mut p.keep_lines, s.keep_lines_together),
        (&mut p.page_break_before, s.page_break_before),
        (&mut p.suppress_line_numbers, s.suppress_line_numbers),
        (&mut p.suppress_auto_hyphens, s.dont_hyphenate),
    ] {
        if let Some(v) = src {
            *dst = Some(v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::*;
    use crate::engine::host::{EditorHost, HostConfig};
    use crate::host::DocumentHost;
    use aw_model::{Highlight, ThemeColor};
    use std::path::PathBuf;

    fn fonts() -> Arc<aw_text::FontSystem> {
        static FONTS: std::sync::OnceLock<Arc<aw_text::FontSystem>> = std::sync::OnceLock::new();
        FONTS
            .get_or_init(|| Arc::new(aw_text::FontSystem::new()))
            .clone()
    }

    fn host() -> EditorHost {
        let dir = crate::test_support::temp_dir("cmd-host");
        let mut cfg = HostConfig::headless(dir);
        cfg.autocorrect = aw_edit::AutoCorrectOptions::none();
        EditorHost::with_fonts(cfg, fonts())
    }

    /// One value of every `AppCommand` variant.
    pub(crate) fn every_command() -> Vec<AppCommand> {
        use AppCommand as C;
        let p = PathBuf::from("/nonexistent/axentra-test/x.docx");
        let q = FindQuery {
            text: "quick".into(),
            ..FindQuery::default()
        };
        let rq = ReplaceQuery {
            find: q.clone(),
            replace_with: "slow".into(),
        };
        vec![
            C::NewDocument,
            C::NewFromTemplate(TemplateKind::Blank),
            C::ShowBackstage(BackstagePage::Info),
            C::CloseBackstage,
            C::OpenFileDialog,
            C::OpenPath(p.clone()),
            C::Save,
            C::SaveAs,
            C::SaveAsFormat(SaveFormat::Txt),
            C::SaveTo {
                path: p.clone(),
                format: SaveFormat::Docx,
            },
            C::ExportPdf,
            C::ExportPdfTo {
                path: p.clone(),
                options: PdfOptions::default(),
            },
            C::Print,
            C::PrintDocument(PrintSettings::default()),
            C::CloseDocument,
            C::Options,
            C::ToggleAutoSave,
            C::RenameDocument,
            C::Help,
            C::KeyboardShortcuts,
            C::Feedback,
            C::About,
            C::SetTheme(crate::settings::ThemeMode::Dark),
            C::Undo,
            C::UndoMany(2),
            C::Redo,
            C::Repeat,
            C::Cut,
            C::Copy,
            C::Paste {
                mode: PasteMode::KeepSource,
                text: Some("pasted".into()),
            },
            C::Paste {
                mode: PasteMode::Picture,
                text: None,
            },
            C::PasteSpecial,
            C::ClipboardPane,
            C::FormatPainter { sticky: false },
            C::CopyFormat,
            C::PasteFormat,
            C::SetFont("Carlito".into()),
            C::SetFontSize(14.0),
            C::GrowFont,
            C::ShrinkFont,
            C::GrowFontOnePoint,
            C::ShrinkFontOnePoint,
            C::ChangeCase(CaseChange::Upper),
            C::CycleCase,
            C::ClearFormatting,
            C::ClearCharacterFormatting,
            C::Bold,
            C::Italic,
            C::Underline,
            C::SetUnderline(UnderlineStyle::Double),
            C::UnderlineColor(ColorChoice::Rgb(0xFF0000)),
            C::WordUnderline,
            C::DoubleUnderline,
            C::Strikethrough,
            C::DoubleStrikethrough,
            C::Subscript,
            C::Superscript,
            C::SmallCaps,
            C::AllCaps,
            C::Hidden,
            C::TextEffect(TextEffect::Glow),
            C::Highlight(Highlight::Yellow),
            C::FontColor(ColorChoice::Theme {
                color: ThemeColor::Accent1,
                tint: None,
                shade: Some(0xBF),
                rgb: 0x0F4761,
            }),
            C::FontDialog,
            C::FocusFontName,
            C::FocusFontSize,
            C::ApplyFont(FontSettings {
                bold: Some(true),
                size: Some(16.0),
                ..FontSettings::default()
            }),
            C::MoreColors,
            C::Bullets(BulletChoice::Glyph('➢')),
            C::Numbering(NumberingChoice::Style(NumberStyle::UpperRoman)),
            C::Multilevel(MultilevelChoice::Legal),
            C::ChangeListLevel(1),
            C::DefineList,
            C::SetNumberingValue,
            C::RestartNumbering,
            C::ContinueNumbering,
            C::DecreaseIndent,
            C::IncreaseIndent,
            C::HangingIndent,
            C::RemoveHangingIndent,
            C::Sort,
            C::ShowMarks,
            C::Align(Justify::Center),
            C::LineSpacing(2.0),
            C::LineSpacingOptions,
            C::ToggleSpaceBefore,
            C::ToggleSpaceAfter,
            C::Shading(ColorChoice::Rgb(0xDDEEFF)),
            C::Borders(BorderChoice::All),
            C::BordersAndShading,
            C::ParagraphDialog,
            C::ApplyParagraph(crate::command::ParagraphSettings {
                indent_left: Some(36.0),
                ..Default::default()
            }),
            C::ResetParagraph,
            C::SetIndentLeft(18.0),
            C::SetIndentRight(18.0),
            C::SetSpaceBefore(6.0),
            C::SetSpaceAfter(6.0),
            C::Promote,
            C::Demote,
            C::MoveParagraphUp,
            C::MoveParagraphDown,
            C::ApplyStyle("Heading1".into()),
            C::StylesPane,
            C::ApplyStylesPane,
            C::CreateStyle,
            C::ModifyStyle("Normal".into()),
            C::UpdateStyleToMatch("Heading1".into()),
            C::Find,
            C::AdvancedFind,
            C::Replace,
            C::GoTo,
            C::FindNext,
            C::FindPrevious,
            C::FindWith(q.clone()),
            C::SearchDocument(q.clone()),
            C::ClearSearch,
            C::ReplaceOne(rq.clone()),
            C::ReplaceAll(rq.clone()),
            C::ReplaceRemainder(rq),
            C::GoToTarget(GoToTarget {
                kind: GoToKind::Page,
                value: "1".into(),
            }),
            C::GoToHeading(0),
            C::GoBack,
            C::SelectAll,
            C::SelectObjects,
            C::SelectSimilarFormatting,
            C::InsertBlankPage,
            C::InsertPageBreak,
            C::InsertColumnBreak,
            C::InsertLineBreak,
            C::InsertTextWrappingBreak,
            C::InsertSectionBreak(SectionStart::OddPage),
            C::InsertTable { rows: 2, cols: 2 },
            C::InsertTableDialog,
            C::ConvertTextToTable,
            C::InsertPicture,
            C::InsertPictureFile(p.clone()),
            C::InsertLink,
            C::ApplyHyperlink(HyperlinkSpec {
                text_to_display: "site".into(),
                address: "www.example.com".into(),
                screen_tip: "Tip".into(),
            }),
            C::RemoveLink,
            C::OpenLink,
            C::InsertBookmark,
            C::NewComment,
            C::InsertHeader(HeaderFooterPreset::BlankThreeColumns),
            C::InsertFooter(HeaderFooterPreset::Blank),
            C::EditHeader,
            C::EditFooter,
            C::RemoveHeader,
            C::RemoveFooter,
            C::InsertPageNumber(PageNumberPlacement {
                position: PageNumberPosition::BottomOfPage,
                align: PageNumberAlign::Right,
                page_x_of_y: true,
            }),
            C::FormatPageNumbers,
            C::RemovePageNumbers,
            C::InsertTextBox,
            C::InsertDateTime,
            C::InsertField(FieldInsert::Date),
            C::InsertField(FieldInsert::Empty),
            C::UpdateFields,
            C::ToggleFieldCodes,
            C::ToggleAllFieldCodes,
            C::InsertSymbol('©'),
            C::SymbolDialog,
            C::ToggleUnicode,
            C::Margins(MarginPreset::Narrow),
            C::CustomMargins,
            C::Orientation(Orientation::Landscape),
            C::PageSize(PaperSize::A4),
            C::MorePaperSizes,
            C::Columns(ColumnPreset::Left),
            C::MoreColumns,
            C::PageSetupDialog,
            C::ApplyPageSetup(PageSetupSettings::default()),
            C::InsertTableOfContents(TocStyle::Automatic1),
            C::UpdateTableOfContents,
            C::RemoveTableOfContents,
            C::InsertFootnote,
            C::InsertEndnote,
            C::NextFootnote,
            C::PreviousFootnote,
            C::NextEndnote,
            C::PreviousEndnote,
            C::ShowNotes,
            C::Spelling,
            C::Thesaurus,
            C::WordCount,
            C::LanguageDialog,
            C::SetProofingLanguage("en_GB".into()),
            C::DeleteComment,
            C::DeleteAllComments,
            C::PreviousComment,
            C::NextComment,
            C::ShowComments,
            C::TrackChanges,
            C::DisplayForReview(MarkupView::AllMarkup),
            C::AcceptChange(ChangeScope::All),
            C::RejectChange(ChangeScope::This),
            C::PreviousChange,
            C::NextChange,
            C::SetView(ViewMode::Draft),
            C::Focus,
            C::ToggleRuler,
            C::ToggleGridlines,
            C::ToggleTableGridlines,
            C::ToggleNavigationPane,
            C::Zoom(ZoomCommand::In),
            C::ZoomDialog,
            C::NewWindow,
            C::ToggleRibbon,
            C::SetRibbonMode(RibbonMode::TabsOnly),
            C::FocusSearch,
            C::Escape,
            C::ContextMenu,
            C::CycleFocus { reverse: false },
            C::SetEditingMode(EditingMode::Editing),
            C::TableSelect(TableSelectKind::Row),
            C::TableProperties,
            C::InsertRowAbove,
            C::InsertRowBelow,
            C::InsertColumnLeft,
            C::InsertColumnRight,
            C::TableDelete(TableDeleteKind::Columns),
            C::TableDelete(TableDeleteKind::Cells),
            C::MergeCells,
            C::SplitTable,
            C::AutoFit(AutoFitKind::Window),
            C::DistributeRows,
            C::DistributeColumns,
            C::CellAlignment {
                vertical: CellVertical::Center,
                horizontal: Justify::Center,
            },
            C::RepeatHeaderRows,
            C::SortTable,
            C::ToggleTableStyleOption(TableStyleOption::BandedRows),
            C::ApplyTableStyle("Grid Table 4 Accent 1".into()),
            C::TableShading(ColorChoice::Rgb(0xEEEEEE)),
            C::TableBorders(BorderChoice::Outside),
            C::SetRowHeight(30.0),
            C::SetColumnWidth(100.0),
            C::CloseHeaderFooter,
            C::GoToHeader,
            C::GoToFooter,
            C::PreviousHeaderFooter,
            C::NextHeaderFooter,
            C::LinkToPrevious,
            C::DifferentFirstPage,
            C::DifferentOddEvenPages,
            C::ShowDocumentText,
            C::SetHeaderDistance(30.0),
            C::SetFooterDistance(30.0),
            C::InsertAlignmentTab,
            C::PictureAltText,
            C::ResetPicture,
            C::CropPicture,
            C::SetPictureHeight(100.0),
            C::SetPictureWidth(100.0),
        ]
    }

    /// A document with text, a heading, a list, a table and a picture.
    fn rich_host() -> EditorHost {
        let mut h = host();
        let ed = h.editor_mut();
        ed.type_text("Title line");
        ed.apply_style("Heading1");
        ed.insert_break(BreakKind::Paragraph);
        ed.type_text("The quick brown fox jumps. Another sentence here.");
        ed.insert_break(BreakKind::Paragraph);
        ed.type_text("Second paragraph with quick words.");
        ed.insert_break(BreakKind::Paragraph);
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(40, 20)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        ed.insert_image(png.into_inner(), "png", (30.0, 15.0), "Picture 1");
        // The new picture is selected (Word); continue after it.
        assert!(super::super::state::selected_picture(&ed.doc, ed).is_some());
        ed.move_caret(Move::Right, false, &aw_layout::LayoutDoc::default());
        ed.insert_break(BreakKind::Paragraph);
        ed.insert_table(2, 2);
        h.refresh();
        h
    }

    #[test]
    fn footnotes_are_counted_only_with_the_word_count_option() {
        let mut h = host();
        h.editor_mut().type_text("One two three four");
        assert_eq!(h.apply(&AppCommand::InsertFootnote), CommandOutcome::Done);
        // The caret is in the new footnote (Word): type its text.
        h.editor_mut().type_text("five six");
        h.refresh();
        assert_eq!(h.status().words, 4, "the status bar leaves notes out");
        assert_eq!(h.word_count(false).words, 4);
        assert_eq!(h.word_count(true).words, 6);
        // "Include textboxes, footnotes and endnotes" checked: the status bar follows.
        let mut s = crate::settings::Settings::default();
        s.proofing.word_count_include_notes = true;
        h.settings_changed(&s);
        h.refresh();
        assert_eq!(h.status().words, 6);
    }

    #[test]
    fn controls_that_would_do_nothing_are_hidden() {
        use crate::command::MarkupView;
        use AppCommand as C;
        // Shown as active but drawing nothing different: hidden until built.
        for cmd in [
            C::SetView(ViewMode::ReadMode),
            C::SetView(ViewMode::WebLayout),
            C::SetView(ViewMode::Outline),
            C::SetView(ViewMode::Draft),
            C::DisplayForReview(MarkupView::Original),
            C::SetEditingMode(EditingMode::Reviewing),
            C::Borders(BorderChoice::DiagonalDown),
            C::TableBorders(BorderChoice::DiagonalUp),
            C::TableBorders(BorderChoice::HorizontalLine),
            C::BordersAndShading,
        ] {
            assert!(!supported(&cmd), "{cmd:?} is hidden");
            let mut h = host();
            assert!(
                matches!(h.apply(&cmd), CommandOutcome::Unavailable(_)),
                "{cmd:?} says why"
            );
        }
        for cmd in [
            C::SetView(ViewMode::PrintLayout),
            C::SetEditingMode(EditingMode::Editing),
            C::SetEditingMode(EditingMode::Viewing),
            C::TableBorders(BorderChoice::All),
            C::Borders(BorderChoice::Bottom),
        ] {
            assert!(supported(&cmd), "{cmd:?} is shown");
        }
    }

    #[test]
    fn every_command_is_handled_or_deliberately_unavailable() {
        let all = every_command();
        assert!(all.len() >= 226, "{} commands", all.len());
        let mut base = rich_host();
        let positions: Vec<Selection> = {
            let ed = base.editor();
            let paths = ed.doc.body.paragraph_paths();
            let mut v = vec![Selection::caret(ed.doc.start_pos())];
            // Inside the paragraph with text, a selection of a word, the picture, a cell.
            v.push(Selection {
                anchor: DocPos::body(1, 4),
                focus: DocPos::body(1, 9),
                affinity: aw_model::Affinity::Downstream,
                cells: None,
            });
            v.push(Selection {
                anchor: DocPos::body(3, 0),
                focus: DocPos::body(3, 3),
                affinity: aw_model::Affinity::Downstream,
                cells: None,
            });
            if let Some(cell) = paths.iter().find(|p| p.0.len() > 1) {
                v.push(Selection::caret(DocPos::new(
                    StoryId::Body,
                    cell.clone(),
                    0,
                )));
            }
            v
        };
        for cmd in &all {
            let kind = classify(cmd);
            assert_eq!(supported(cmd), !matches!(kind, Kind::NotYet(_)), "{cmd:?}");
            for sel in &positions {
                let mut h = rich_host();
                h.editor_mut().sel = sel.clone();
                let out = h.apply(cmd);
                match kind {
                    Kind::Shell => assert_eq!(out, CommandOutcome::Ignored, "{cmd:?}"),
                    Kind::NotYet(msg) => {
                        assert_eq!(out, CommandOutcome::Unavailable(msg.to_owned()), "{cmd:?}")
                    }
                    Kind::Host => assert_ne!(out, CommandOutcome::Ignored, "{cmd:?}"),
                }
                h.editor()
                    .doc
                    .check()
                    .unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
                // The ribbon and status bar can always be built afterwards.
                let _ = h.ribbon_state();
                let _ = h.status();
            }
        }
        // Applying everything in sequence to one document never panics either.
        for cmd in &all {
            let _ = base.apply(cmd);
        }
        base.editor().doc.check().unwrap();
    }

    #[test]
    fn formatting_commands_reach_the_editor() {
        let mut h = rich_host();
        h.editor_mut().sel = Selection {
            anchor: DocPos::body(1, 4),
            focus: DocPos::body(1, 9),
            affinity: aw_model::Affinity::Downstream,
            cells: None,
        };
        h.refresh();
        assert_eq!(h.apply(&AppCommand::Bold), CommandOutcome::Done);
        assert!(h.ribbon_state().bold);
        assert_eq!(h.ribbon_state().undo_label.as_deref(), Some("Bold"));
        h.apply(&AppCommand::SetFontSize(20.0));
        assert_eq!(h.ribbon_state().font_size, Some(20.0));
        h.apply(&AppCommand::SetFont("+Headings".into()));
        assert!(
            h.ribbon_state()
                .font_name
                .as_deref()
                .is_some_and(|f| f.ends_with("(Headings)"))
        );
        h.apply(&AppCommand::Align(Justify::Right));
        assert_eq!(h.ribbon_state().align, Some(Justify::Right));
        h.apply(&AppCommand::Undo);
        assert_eq!(h.ribbon_state().align, Some(Justify::Left));
        h.apply(&AppCommand::Redo);
        assert_eq!(h.ribbon_state().align, Some(Justify::Right));
        // A linked style on a partial selection formats only the text (Word); with a
        // caret it styles the paragraph.
        h.editor_mut().sel = Selection::caret(DocPos::body(1, 4));
        h.apply(&AppCommand::ApplyStyle("Heading2".into()));
        assert_eq!(h.ribbon_state().style_id.as_deref(), Some("Heading2"));
        h.apply(&AppCommand::Bullets(BulletChoice::Toggle));
        assert!(h.ribbon_state().bullets);
        h.apply(&AppCommand::Bullets(BulletChoice::None));
        assert!(!h.ribbon_state().bullets);
        h.apply(&AppCommand::Numbering(NumberingChoice::Style(
            NumberStyle::LowerLetterParen,
        )));
        assert!(h.ribbon_state().numbering);
        let num = h.editor().current_numbering().unwrap();
        let lvl = h
            .editor()
            .doc
            .numbering
            .level(num.num_id, num.ilvl)
            .unwrap();
        assert_eq!(lvl.num_fmt, NumFmt::LowerLetter);
        assert_eq!(lvl.text, "%1)");
    }

    #[test]
    fn malformed_wildcard_patterns_are_reported() {
        for bad in [
            "[a-", "(ab", "ab)", "x{2", "x{a}", "{2}", "a\\", "a]", "[]", "x{3,1}", "x{300}",
        ] {
            assert!(wildcard_pattern_malformed(bad), "{bad}");
        }
        for good in [
            "<s*r>",
            "s?ur",
            "[A-Z]{2,}",
            "(cat)",
            "x{1,3}",
            "\\[",
            "[!a-c]",
            // Word's list-separator form, which aw-edit reads as {1,2}.
            "lo{1;2}",
            "lo{2;}",
        ] {
            assert!(!wildcard_pattern_malformed(good), "{good}");
        }
        // A valid pattern that finds nothing says so, not "not valid".
        let mut n = host();
        n.editor_mut().type_text("Hello");
        n.apply(&AppCommand::FindWith(FindQuery {
            text: "lo{3;4}".into(),
            use_wildcards: true,
            ..FindQuery::default()
        }));
        assert!(
            n.message
                .as_ref()
                .is_some_and(|(m, _)| !m.contains("not valid")),
            "{:?}",
            n.message
        );
        let mut h = host();
        h.editor_mut().type_text("Cat concat");
        let q = FindQuery {
            text: "(cat".into(),
            use_wildcards: true,
            ..FindQuery::default()
        };
        h.apply(&AppCommand::FindWith(q));
        assert!(
            h.message
                .as_ref()
                .is_some_and(|(m, _)| m.contains("not valid")),
            "an invalid pattern is reported as invalid"
        );
    }

    #[test]
    fn go_to_footnote_goes_to_the_number_typed() {
        let mut h = host();
        let path = aw_model::BlockPath::top(0);
        h.editor_mut().type_text("a b c d e");
        // A footnote after each letter, from the end so the offsets stay put.
        for off in [9, 7, 5, 3, 1] {
            h.editor_mut().sel = Selection::caret(DocPos::new(StoryId::Body, path.clone(), off));
            assert_eq!(h.apply(&AppCommand::InsertFootnote), CommandOutcome::Done);
            h.editor_mut().enter_story(StoryId::Body);
        }
        let refs = h.note_refs(true);
        assert_eq!(refs.len(), 5);
        let caret = |h: &EditorHost| h.editor().sel.focus.clone();
        let go = |h: &mut EditorHost, v: &str| {
            h.apply(&AppCommand::GoToTarget(GoToTarget {
                kind: GoToKind::Footnote,
                value: v.into(),
            }))
        };
        h.editor_mut().sel = Selection::caret(DocPos::new(StoryId::Body, path.clone(), 0));
        assert_eq!(go(&mut h, "4"), CommandOutcome::Done);
        assert_eq!(caret(&h), refs[3], "footnote 4, not the next one");
        assert_eq!(go(&mut h, "-2"), CommandOutcome::Done);
        assert_eq!(caret(&h), refs[1]);
        assert_eq!(go(&mut h, "+3"), CommandOutcome::Done);
        assert_eq!(caret(&h), refs[4]);
        assert_eq!(go(&mut h, "1"), CommandOutcome::Done);
        assert_eq!(caret(&h), refs[0]);
        // Empty: the next one.
        assert_eq!(go(&mut h, ""), CommandOutcome::Done);
        assert_eq!(caret(&h), refs[1]);
        // Past the end: the last one (Word), and before the start the first.
        assert_eq!(go(&mut h, "9"), CommandOutcome::Done);
        assert_eq!(caret(&h), refs[4], "footnote 9 of 5 is the last");
        assert_eq!(go(&mut h, "+3"), CommandOutcome::Done);
        assert_eq!(caret(&h), refs[4]);
        assert_eq!(go(&mut h, "-20"), CommandOutcome::Done);
        assert_eq!(caret(&h), refs[0]);
        assert!(matches!(go(&mut h, "0"), CommandOutcome::Unavailable(_)));
        assert!(matches!(go(&mut h, "x"), CommandOutcome::Unavailable(_)));
        // Endnotes too.
        h.editor_mut().sel = Selection::caret(DocPos::new(StoryId::Body, path.clone(), 0));
        assert_eq!(h.apply(&AppCommand::InsertEndnote), CommandOutcome::Done);
        h.editor_mut().enter_story(StoryId::Body);
        let endnotes = h.note_refs(false);
        assert_eq!(endnotes.len(), 1);
        let end = h.apply(&AppCommand::GoToTarget(GoToTarget {
            kind: GoToKind::Endnote,
            value: "7".into(),
        }));
        assert_eq!(end, CommandOutcome::Done);
        assert_eq!(caret(&h), endnotes[0]);
    }

    #[test]
    fn page_setup_this_point_forward_is_one_undo_step() {
        let mut h = host();
        h.editor_mut().type_text("Before the break.");
        h.editor_mut().insert_break(aw_edit::BreakKind::Paragraph);
        h.editor_mut().type_text("After the lists.");
        let path = aw_model::BlockPath::top(1);
        h.editor_mut().sel = Selection::caret(DocPos::new(StoryId::Body, path, 0));
        let before = h.editor().doc.plain_text();
        let undo_before = h.editor().undo_labels().len();
        h.apply(&AppCommand::ApplyPageSetup(PageSetupSettings {
            orientation: Orientation::Landscape,
            apply_to: ApplyTo::ThisPointForward,
            ..PageSetupSettings::default()
        }));
        assert_eq!(h.editor().doc.sections().len(), 2);
        assert!(h.editor().doc.sections()[1].1.landscape);
        assert_eq!(h.editor().undo_labels().len(), undo_before + 1);
        assert_eq!(h.editor().undo_label().as_deref(), Some("Undo Page Setup"));
        // One Ctrl+Z: one portrait section and no stray break.
        h.apply(&AppCommand::Undo);
        assert_eq!(h.editor().doc.sections().len(), 1);
        assert!(!h.editor().doc.sections()[0].1.landscape);
        assert_eq!(h.editor().doc.plain_text(), before);
        // Redo brings the whole setup back.
        h.apply(&AppCommand::Redo);
        assert_eq!(h.editor().doc.sections().len(), 2);
    }

    #[test]
    fn page_setup_commands_update_page_state() {
        let mut h = host();
        h.apply(&AppCommand::Margins(MarginPreset::Narrow));
        assert_eq!(h.ribbon_state().page.margins, Some(MarginPreset::Narrow));
        h.apply(&AppCommand::Orientation(Orientation::Landscape));
        assert_eq!(h.ribbon_state().page.orientation, Orientation::Landscape);
        assert_eq!(h.ribbon_state().page.size, (792.0, 612.0));
        assert_eq!(h.layout().pages[0].width, 792.0);
        h.apply(&AppCommand::PageSize(PaperSize::A4));
        assert_eq!(h.ribbon_state().page.paper, Some(PaperSize::A4));
        assert_eq!(h.ribbon_state().page.orientation, Orientation::Landscape);
        h.apply(&AppCommand::Columns(ColumnPreset::Two));
        assert_eq!(h.ribbon_state().page.columns, Some(ColumnPreset::Two));
        h.apply(&AppCommand::Columns(ColumnPreset::Right));
        assert_eq!(h.ribbon_state().page.columns, Some(ColumnPreset::Right));
        h.apply(&AppCommand::ApplyPageSetup(PageSetupSettings {
            top: 36.0,
            different_first_page: true,
            ..PageSetupSettings::default()
        }));
        let s = h.editor().current_section();
        assert_eq!(s.margin_top, 720);
        assert!(s.title_page);
        assert!(!s.landscape);
    }

    #[test]
    fn header_footer_mode_round_trip() {
        let mut h = rich_host();
        h.apply(&AppCommand::EditHeader);
        assert!(h.ribbon_state().context.header_footer);
        crate::engine::input::type_text(&mut h, "Header text");
        h.refresh();
        assert!(matches!(
            h.editor().sel.focus.story,
            StoryId::HeaderFooter(_)
        ));
        h.apply(&AppCommand::Escape);
        assert!(!h.ribbon_state().context.header_footer);
        assert_eq!(h.editor().sel.focus.story, StoryId::Body);
        // The header shows on the page.
        let layout = h.layout();
        assert!(
            layout.pages[0]
                .lines
                .iter()
                .any(|l| matches!(l.story, StoryId::HeaderFooter(_)))
        );
        h.apply(&AppCommand::InsertPageNumber(PageNumberPlacement {
            position: PageNumberPosition::BottomOfPage,
            align: PageNumberAlign::Center,
            page_x_of_y: false,
        }));
        let has_page_field = h.editor().doc.headers_footers.iter().any(|hf| {
            hf.story.blocks.iter().any(|b| {
                b.as_paragraph().is_some_and(|p| {
                    p.objects.iter().any(|o| {
                        matches!(
                            o,
                            InlineObject::Field {
                                kind: FieldKind::Page,
                                ..
                            }
                        )
                    })
                })
            })
        });
        assert!(has_page_field);
        h.apply(&AppCommand::RemovePageNumbers);
        let left = h.editor().doc.headers_footers.iter().any(|hf| {
            hf.story
                .blocks
                .iter()
                .any(|b| b.as_paragraph().is_some_and(|p| !p.objects.is_empty()))
        });
        assert!(!left);
        h.editor().doc.check().unwrap();
        h.apply(&AppCommand::DifferentOddEvenPages);
        assert!(h.editor().doc.settings.even_and_odd_headers);
    }

    #[test]
    fn a_search_that_finds_something_clears_the_not_found_note() {
        let mut h = rich_host();
        let q = |t: &str| FindQuery {
            text: t.into(),
            ..FindQuery::default()
        };
        h.apply(&AppCommand::FindWith(q("zzzq")));
        assert_eq!(
            h.status().message.as_deref(),
            Some("We couldn't find what you were looking for.")
        );
        h.apply(&AppCommand::FindWith(q("quick")));
        assert_eq!(h.status().message, None, "found: no stale note");
        // Replace finding its next match does the same; other notes stay.
        h.apply(&AppCommand::FindWith(q("zzzq")));
        h.apply(&AppCommand::ReplaceOne(ReplaceQuery {
            find: q("quick"),
            replace_with: "quick".into(),
        }));
        assert_eq!(h.status().message, None);
        h.say("Saved to /tmp/x.docx");
        h.apply(&AppCommand::FindWith(q("quick")));
        assert_eq!(h.status().message.as_deref(), Some("Saved to /tmp/x.docx"));
    }

    #[test]
    fn find_and_replace() {
        let mut h = rich_host();
        h.apply(&AppCommand::SearchDocument(FindQuery {
            text: "quick".into(),
            ..FindQuery::default()
        }));
        assert_eq!(h.status().search.unwrap().total, 2);
        h.apply(&AppCommand::FindNext);
        assert_eq!(h.status().search.unwrap().current, Some(1));
        h.apply(&AppCommand::FindNext);
        assert_eq!(h.status().search.unwrap().current, Some(2));
        h.apply(&AppCommand::ReplaceAll(ReplaceQuery {
            find: FindQuery {
                text: "quick".into(),
                ..FindQuery::default()
            },
            replace_with: "slow".into(),
        }));
        assert_eq!(
            h.status().message.as_deref(),
            Some("All done. We made 2 replacements.")
        );
        assert_eq!(h.status().search.unwrap().total, 0);
        h.apply(&AppCommand::ClearSearch);
        assert!(h.status().search.is_none());
    }

    #[test]
    fn replace_all_in_a_selection_asks_to_search_the_remainder() {
        let mut h = rich_host();
        let q = ReplaceQuery {
            find: FindQuery {
                text: "quick".into(),
                ..FindQuery::default()
            },
            replace_with: "slow".into(),
        };
        let select = |h: &mut EditorHost, from: u32, to: u32| {
            h.editor_mut().sel = Selection {
                anchor: DocPos::body(1, from),
                focus: DocPos::body(1, to),
                affinity: aw_model::Affinity::Downstream,
                cells: None,
            };
        };
        // "brown fox" selected: no "quick" in it, two in the rest of the document. Word
        // asks whether to search the remainder; Yes replaces the rest.
        select(&mut h, 10, 19);
        let ask = CommandOutcome::Ask(HostQuestion::SearchRemainder {
            replaced: 0,
            query: q.clone(),
        });
        assert_eq!(h.apply(&AppCommand::ReplaceAll(q.clone())), ask);
        assert_eq!(h.editor().doc.plain_text().matches("quick").count(), 2);
        // No (or Esc) and Replace All again: the selection is searched again and Word
        // asks again; the rest of the document is left alone.
        for _ in 0..2 {
            assert_eq!(h.apply(&AppCommand::ReplaceAll(q.clone())), ask);
            assert_eq!(h.editor().doc.plain_text().matches("quick").count(), 2);
        }
        assert_eq!(
            h.apply(&AppCommand::ReplaceRemainder(q.clone())),
            CommandOutcome::Done
        );
        assert_eq!(
            h.status().message.as_deref(),
            Some("All done. We made 2 replacements.")
        );
        let body = h.editor().doc.plain_text();
        assert!(!body.contains("quick") && body.matches("slow").count() == 2);
        // "quick brown" selected: one replaced in it, the question counts it.
        let mut h = rich_host();
        select(&mut h, 4, 15);
        assert_eq!(
            h.apply(&AppCommand::ReplaceAll(q.clone())),
            CommandOutcome::Ask(HostQuestion::SearchRemainder {
                replaced: 1,
                query: q.clone()
            })
        );
        assert_eq!(h.editor().doc.plain_text().matches("quick").count(), 1);
        // A selection holding every match asks nothing.
        let mut h = rich_host();
        h.editor_mut().sel = Selection {
            anchor: DocPos::body(1, 0),
            focus: DocPos::body(2, 34),
            affinity: aw_model::Affinity::Downstream,
            cells: None,
        };
        assert_eq!(
            h.apply(&AppCommand::ReplaceAll(q.clone())),
            CommandOutcome::Done
        );
        assert_eq!(
            h.status().message.as_deref(),
            Some("All done. We made 2 replacements.")
        );
        // A selected word that Find what was filled with is replaced everywhere.
        let mut h = rich_host();
        h.editor_mut().sel = Selection {
            anchor: DocPos::body(1, 4),
            focus: DocPos::body(1, 9),
            affinity: aw_model::Affinity::Downstream,
            cells: None,
        };
        h.refresh();
        assert_eq!(h.ribbon_state().find_seed.as_deref(), Some("quick"));
        h.apply(&AppCommand::ReplaceAll(q));
        assert_eq!(
            h.status().message.as_deref(),
            Some("All done. We made 2 replacements.")
        );
    }

    #[test]
    fn go_to_a_page_past_the_end_goes_to_the_last_page() {
        let mut h = host();
        h.editor_mut().type_text("One");
        h.apply(&AppCommand::InsertPageBreak);
        h.editor_mut().type_text("Two");
        h.refresh();
        assert_eq!(h.status().pages, 2);
        let go = |h: &mut EditorHost, kind: GoToKind, v: &str| {
            h.apply(&AppCommand::GoToTarget(GoToTarget {
                kind,
                value: v.into(),
            }))
        };
        h.editor_mut().sel = Selection::caret(DocPos::body(0, 0));
        h.refresh();
        assert_eq!(go(&mut h, GoToKind::Page, "9"), CommandOutcome::Done);
        h.refresh();
        assert_eq!(h.status().page, 2, "Word goes to the last page");
        assert_eq!(go(&mut h, GoToKind::Page, "1"), CommandOutcome::Done);
        h.refresh();
        assert_eq!(h.status().page, 1);
        // A line past the end is the last line.
        assert_eq!(go(&mut h, GoToKind::Line, "99"), CommandOutcome::Done);
        let last = h.editor().doc.body.blocks.len() - 1;
        assert_eq!(h.editor().sel.focus.path, aw_model::BlockPath::top(last));
        // Not a number at all still asks for one.
        assert_eq!(
            go(&mut h, GoToKind::Page, "x"),
            CommandOutcome::Unavailable("Enter a page number.".into())
        );
    }

    #[test]
    fn undo_leaves_document_properties_alone() {
        let mut h = host();
        h.editor_mut().type_text("abc");
        let mut props = h.properties();
        props.title = "My Title".into();
        props.tags = "draft".into();
        h.set_properties(props);
        assert_eq!(h.apply(&AppCommand::Undo), CommandOutcome::Done);
        assert_eq!(
            h.editor().doc.plain_text().trim(),
            "",
            "the typing is undone"
        );
        assert_eq!(
            h.properties().title,
            "My Title",
            "Word never undoes properties"
        );
        assert_eq!(h.properties().tags, "draft");
        h.apply(&AppCommand::Redo);
        assert_eq!(h.editor().doc.plain_text().trim(), "abc");
        assert_eq!(h.properties().title, "My Title");
        h.editor_mut().type_text("d");
        h.apply(&AppCommand::UndoMany(2));
        assert_eq!(h.properties().title, "My Title");
    }

    #[test]
    fn notes_toc_and_unicode() {
        let mut h = rich_host();
        h.editor_mut().sel = Selection::caret(DocPos::body(1, 9));
        h.apply(&AppCommand::InsertFootnote);
        assert!(matches!(h.editor().sel.focus.story, StoryId::Footnote(_)));
        crate::engine::input::type_text(&mut h, "A note.");
        h.apply(&AppCommand::Escape);
        assert_eq!(
            h.editor()
                .doc
                .footnotes
                .iter()
                .filter(|n| n.special.is_none())
                .count(),
            1
        );
        h.editor().doc.check().unwrap();
        let layout = h.layout();
        assert!(
            layout.pages[0]
                .lines
                .iter()
                .any(|l| matches!(l.story, StoryId::Footnote(_)))
        );
        h.editor_mut().sel = Selection::caret(DocPos::body(0, 0));
        h.apply(&AppCommand::InsertTableOfContents(TocStyle::Automatic1));
        let text = h.editor().doc.plain_text();
        assert!(text.starts_with("Contents\nTitle line\t1\n"), "{text:?}");
        h.apply(&AppCommand::UpdateTableOfContents);
        assert!(
            h.editor()
                .doc
                .plain_text()
                .starts_with("Contents\nTitle line\t1\n")
        );
        h.apply(&AppCommand::RemoveTableOfContents);
        assert!(h.editor().doc.plain_text().starts_with("Title line"));
        h.editor().doc.check().unwrap();
        // Alt+X both ways.
        assert_eq!(toggle_unicode("x00e9"), Some((4, "é".into())));
        assert_eq!(toggle_unicode("U+2014"), Some((6, "—".into())));
        assert_eq!(toggle_unicode("é"), Some((2, "00E9".into())));
        assert_eq!(toggle_unicode(""), None);
        assert_eq!(format_time(0, 5), "12:05 AM");
        assert_eq!(format_time(15, 7), "3:07 PM");
        assert_eq!(format_date(true, (2026, 10, 21)), "October 21, 2026");
        assert_eq!(format_date(false, (2026, 10, 21)), "10/21/2026");
        assert_eq!(normalize_link("www.x.org"), "http://www.x.org");
        assert_eq!(normalize_link("a@b.org"), "mailto:a@b.org");
        assert_eq!(normalize_link("#top"), "#top");
        // A domain typed without http:// becomes a web address (Word), not a relative
        // target the app then refuses to open.
        assert_eq!(normalize_link("example.org"), "http://example.org/");
        assert_eq!(
            normalize_link("docs.example.org/a/b?c=1"),
            "http://docs.example.org/a/b?c=1"
        );
        assert_eq!(normalize_link("report.docx"), "report.docx");
        assert_eq!(normalize_link("https://x.org"), "https://x.org");
        assert_eq!(normalize_link("../notes/a.txt"), "../notes/a.txt");
    }

    #[test]
    fn picture_size_commands_keep_the_aspect_ratio() {
        let mut h = rich_host();
        h.editor_mut().sel = Selection {
            anchor: DocPos::body(3, 0),
            focus: DocPos::body(3, 3),
            affinity: aw_model::Affinity::Downstream,
            cells: None,
        };
        h.refresh();
        assert!(h.ribbon_state().context.picture);
        assert_eq!(h.ribbon_state().picture.width, 30.0);
        h.apply(&AppCommand::SetPictureWidth(60.0));
        let p = &h.ribbon_state().picture;
        assert!(
            (p.width - 60.0).abs() < 0.1 && (p.height - 30.0).abs() < 0.1,
            "{p:?}"
        );
        h.apply(&AppCommand::SetPictureHeight(10.0));
        let p = &h.ribbon_state().picture;
        assert!(
            (p.width - 20.0).abs() < 0.1 && (p.height - 10.0).abs() < 0.1,
            "{p:?}"
        );
        // Reset: 40 x 20 px at 96 dpi.
        h.apply(&AppCommand::ResetPicture);
        let p = &h.ribbon_state().picture;
        assert!(
            (p.width - 30.0).abs() < 0.1 && (p.height - 15.0).abs() < 0.1,
            "{p:?}"
        );
    }

    #[test]
    fn table_commands_edit_the_table() {
        let mut h = rich_host();
        let cell = h
            .editor()
            .doc
            .body
            .paragraph_paths()
            .into_iter()
            .find(|p| p.0.len() > 1)
            .unwrap();
        h.editor_mut().sel = Selection::caret(DocPos::new(StoryId::Body, cell.clone(), 0));
        h.refresh();
        assert!(h.ribbon_state().context.table);
        h.apply(&AppCommand::ToggleTableStyleOption(
            TableStyleOption::HeaderRow,
        ));
        assert!(!h.ribbon_state().table.header_row);
        h.apply(&AppCommand::ToggleTableStyleOption(
            TableStyleOption::BandedRows,
        ));
        assert!(!h.ribbon_state().table.banded_rows);
        h.apply(&AppCommand::SetColumnWidth(100.0));
        assert!((h.ribbon_state().table.column_width - 100.0).abs() < 0.1);
        h.apply(&AppCommand::SetRowHeight(40.0));
        assert!((h.ribbon_state().table.row_height - 40.0).abs() < 0.1);
        h.apply(&AppCommand::CellAlignment {
            vertical: CellVertical::Bottom,
            horizontal: Justify::Right,
        });
        assert_eq!(h.ribbon_state().align, Some(Justify::Right));
        h.apply(&AppCommand::TableShading(ColorChoice::Rgb(0x123456)));
        h.apply(&AppCommand::InsertRowBelow);
        h.apply(&AppCommand::TableBorders(BorderChoice::None));
        h.editor().doc.check().unwrap();
        let t = h
            .editor()
            .doc
            .body
            .blocks
            .iter()
            .find_map(|b| b.as_table())
            .unwrap();
        assert_eq!(t.rows.len(), 3);
        assert!(t.rows[0].cells[0].props.shading.is_some());
    }

    fn body_text(h: &EditorHost, i: usize) -> String {
        h.editor()
            .doc
            .body
            .paragraph(&aw_model::BlockPath::top(i))
            .map(|p| p.text.clone())
            .unwrap_or_default()
    }

    fn range_sel(path: &aw_model::BlockPath, a: u32, b: u32) -> Selection {
        Selection {
            anchor: DocPos::new(StoryId::Body, path.clone(), a),
            focus: DocPos::new(StoryId::Body, path.clone(), b),
            affinity: aw_model::Affinity::Downstream,
            cells: None,
        }
    }

    #[test]
    fn find_what_takes_a_short_selection_in_one_paragraph() {
        let mut h = host();
        h.editor_mut().type_text("Some bold\ttext");
        h.editor_mut().insert_break(BreakKind::Paragraph);
        h.editor_mut().type_text("Second line");
        let first = aw_model::BlockPath::top(0);
        let seed = |h: &mut EditorHost| {
            h.refresh();
            h.ribbon_state().find_seed.clone()
        };
        // Nothing selected: the last search stays.
        assert_eq!(seed(&mut h), None);
        // A double-clicked word, with its space, as Word copies it.
        h.editor_mut()
            .select_word_at(&DocPos::new(StoryId::Body, first.clone(), 1));
        assert_eq!(seed(&mut h).as_deref(), Some("Some "));
        // A tab, a paragraph mark or a very long selection is not copied.
        h.editor_mut().sel = range_sel(&first, 5, 14);
        assert_eq!(seed(&mut h), None);
        h.editor_mut().sel = Selection {
            anchor: DocPos::new(StoryId::Body, first.clone(), 5),
            focus: DocPos::new(StoryId::Body, aw_model::BlockPath::top(1), 3),
            affinity: aw_model::Affinity::Downstream,
            cells: None,
        };
        assert_eq!(seed(&mut h), None);
        h.editor_mut().sel = Selection::caret(DocPos::new(StoryId::Body, first.clone(), 14));
        h.editor_mut().type_text(&" long".repeat(60));
        h.editor_mut().sel = range_sel(&first, 0, 300);
        assert_eq!(seed(&mut h), None);
        // A selection made right to left reads the same.
        h.editor_mut().sel = range_sel(&first, 9, 5);
        assert_eq!(seed(&mut h).as_deref(), Some("bold"));
    }

    #[test]
    fn a_found_match_stops_being_current_once_the_caret_moves() {
        let mut h = host();
        h.editor_mut().type_text("alpha beta gamma beta");
        let path = h.editor().sel.focus.path.clone();
        h.editor_mut().sel = Selection::caret(DocPos::new(StoryId::Body, path.clone(), 0));
        let q = FindQuery {
            text: "beta".into(),
            ..FindQuery::default()
        };
        h.apply(&AppCommand::FindWith(q));
        h.refresh();
        assert_eq!(h.find.current, Some(0));
        // A click elsewhere: no current match (its highlight goes), the search stays.
        h.editor_mut().sel = Selection::caret(DocPos::new(StoryId::Body, path.clone(), 2));
        h.refresh();
        assert_eq!(h.find.current, None);
        assert_eq!(h.find.hits.len(), 2);
        h.apply(&AppCommand::FindNext);
        h.refresh();
        assert_eq!(h.find.current, Some(0));
    }

    #[test]
    fn new_link_text_keeps_the_space_after_a_double_clicked_word() {
        let mut h = host();
        h.editor_mut().type_text("Visit our site today");
        let path = h.editor().sel.focus.path.clone();
        // A double-click on "site" selects "site " (with its space).
        h.editor_mut().sel = range_sel(&path, 10, 15);
        let spec = HyperlinkSpec {
            address: "https://example.com".into(),
            text_to_display: "home".into(),
            ..h.link_dialog_init().spec
        };
        h.apply(&AppCommand::ApplyHyperlink(spec));
        assert_eq!(body_text(&h, 0), "Visit our home today");
        let p = h.editor().doc.body.paragraph(&path).unwrap().clone();
        let (range, _) = link_range(&p, 11).expect("a link");
        assert_eq!(range, 10..14, "the space is not part of the link");
    }

    /// Type `text` one character at a time, as the canvas receives it.
    fn type_keys(h: &mut EditorHost, text: &str) {
        for c in text.chars() {
            crate::engine::input::type_text(h, &c.to_string());
        }
    }

    #[test]
    fn typing_over_a_double_clicked_word_keeps_the_space_after_it() {
        let mut h = host();
        h.editor_mut().type_text("Visit our site today");
        let path = h.editor().sel.focus.path.clone();
        // A double-click on "site" selects "site " (with its space), as in Word.
        h.editor_mut()
            .select_word_at(&DocPos::new(StoryId::Body, path.clone(), 11));
        assert_eq!(h.editor().selected_text(), "site ");
        type_keys(&mut h, "home");
        assert_eq!(body_text(&h, 0), "Visit our home today");
        // Undo brings the word back, space and all.
        for _ in 0..4 {
            if body_text(&h, 0) == "Visit our site today" {
                break;
            }
            h.apply(&AppCommand::Undo);
        }
        assert_eq!(body_text(&h, 0), "Visit our site today");
        // Delete still takes the word and its space (smart cut).
        h.editor_mut()
            .select_word_at(&DocPos::new(StoryId::Body, path.clone(), 11));
        crate::engine::input::key(
            &mut h,
            eframe::egui::Key::Delete,
            eframe::egui::Modifiers::NONE,
        );
        assert_eq!(body_text(&h, 0), "Visit our today");
        // Closing punctuation typed over it keeps the space after it and closes up to the
        // word in front, so nothing runs together.
        h.editor_mut().type_text("site ");
        assert_eq!(body_text(&h, 0), "Visit our site today");
        h.editor_mut()
            .select_word_at(&DocPos::new(StoryId::Body, path.clone(), 11));
        type_keys(&mut h, ",");
        assert_eq!(body_text(&h, 0), "Visit our, today");
        // A space typed over a selection replaces all of it.
        h.editor_mut().sel = range_sel(&path, 9, 11);
        type_keys(&mut h, " site ");
        assert_eq!(body_text(&h, 0), "Visit our site today");
        // The finding's case: ", many" over a double-clicked "several".
        let mut h2 = host();
        h2.editor_mut()
            .type_text("which identified several opportunities to grow");
        let p2 = h2.editor().sel.focus.path.clone();
        h2.editor_mut()
            .select_word_at(&DocPos::new(StoryId::Body, p2, 18));
        assert_eq!(h2.editor().selected_text(), "several ");
        type_keys(&mut h2, ", many");
        assert_eq!(
            body_text(&h2, 0),
            "which identified, many opportunities to grow"
        );
        // With "Use smart cut and paste" off the whole selection goes.
        h.cfg.smart_cut_paste = false;
        h.editor_mut().options.smart_cut_paste = false;
        h.editor_mut()
            .select_word_at(&DocPos::new(StoryId::Body, path.clone(), 11));
        type_keys(&mut h, "home");
        assert_eq!(body_text(&h, 0), "Visit our hometoday");
    }

    #[test]
    fn typing_over_a_double_clicked_word_in_a_link_keeps_the_space() {
        let mut h = host();
        h.editor_mut().type_text("Go one and Phase two");
        let path = h.editor().sel.focus.path.clone();
        h.editor_mut().sel = range_sel(&path, 11, 20);
        let spec = HyperlinkSpec {
            address: "https://example.com".into(),
            ..h.link_dialog_init().spec
        };
        h.apply(&AppCommand::ApplyHyperlink(spec));
        assert_eq!(body_text(&h, 0), "Go one and Phase two");
        // Double-click "Phase" (inside the link) and type over it.
        h.editor_mut()
            .select_word_at(&DocPos::new(StoryId::Body, path.clone(), 12));
        assert_eq!(h.editor().selected_text(), "Phase ");
        type_keys(&mut h, "Q");
        assert_eq!(body_text(&h, 0), "Go one and Q two");
        let p = h.editor().doc.body.paragraph(&path).unwrap().clone();
        let (range, _) = link_range(&p, 12).expect("still a link");
        assert_eq!(range, 11..16, "the new word and the space stay in the link");
        // A word outside the link: "one " -> "two ".
        h.editor_mut()
            .select_word_at(&DocPos::new(StoryId::Body, path.clone(), 4));
        type_keys(&mut h, "two");
        assert_eq!(body_text(&h, 0), "Go two and Q two");
    }

    #[test]
    fn insert_hyperlink_keeps_the_selected_text_as_the_link() {
        let mut h = host();
        h.editor_mut().type_text("Visit our site today");
        let path = h.editor().sel.focus.path.clone();
        // Ctrl+Shift+Left selected "site " (with its space).
        h.editor_mut().sel = range_sel(&path, 10, 15);
        let init = h.link_dialog_init();
        assert!(!init.editing && !init.display_locked);
        assert_eq!(init.spec.text_to_display, "site");
        let spec = HyperlinkSpec {
            address: "https://example.com".into(),
            ..init.spec
        };
        h.apply(&AppCommand::ApplyHyperlink(spec));
        assert_eq!(body_text(&h, 0), "Visit our site today");
        let p = h.editor().doc.body.paragraph(&path).unwrap().clone();
        // The space after the word stays outside the link (Word).
        let (range, link) = link_range(&p, 11).expect("a link");
        assert_eq!(range, 10..14);
        assert!(link.url.as_deref().unwrap().contains("example.com"));
        // Ctrl+K in the link: Edit Hyperlink with its address and text.
        h.editor_mut().sel = Selection::caret(DocPos::new(StoryId::Body, path.clone(), 12));
        let init = h.link_dialog_init();
        assert!(init.editing);
        assert!(init.spec.address.contains("example.com"));
        assert_eq!(init.spec.text_to_display, "site");
        // A new address keeps the text.
        let spec = HyperlinkSpec {
            address: "https://example.org".into(),
            ..init.spec
        };
        h.apply(&AppCommand::ApplyHyperlink(spec));
        assert_eq!(body_text(&h, 0), "Visit our site today");
        let p = h.editor().doc.body.paragraph(&path).unwrap().clone();
        let (range, link) = link_range(&p, 11).expect("a link");
        assert_eq!(range, 10..14);
        assert!(link.url.as_deref().unwrap().contains("example.org"));
        // A paragraph selected with its mark (triple-click) offers its text.
        h.editor_mut().sel = Selection::caret(DocPos::new(StoryId::Body, path.clone(), 20));
        h.editor_mut().insert_break(aw_edit::BreakKind::Paragraph);
        h.editor_mut().type_text("Second");
        let first = aw_model::BlockPath::top(0);
        h.editor_mut().sel = Selection {
            anchor: DocPos::new(StoryId::Body, first, 0),
            focus: DocPos::new(StoryId::Body, aw_model::BlockPath::top(1), 0),
            affinity: aw_model::Affinity::Downstream,
            cells: None,
        };
        let init = h.link_dialog_init();
        assert!(!init.display_locked);
        assert_eq!(init.spec.text_to_display, "Visit our site today");
        // Two paragraphs can't be shown as text.
        h.editor_mut().select_all();
        assert!(h.link_dialog_init().display_locked);
    }

    #[test]
    fn paragraph_values_come_from_where_the_selection_starts() {
        let mut h = host();
        h.editor_mut().type_text("Alpha");
        h.editor_mut().insert_break(aw_edit::BreakKind::Paragraph);
        h.editor_mut().type_text("Beta");
        h.apply(&AppCommand::SetIndentLeft(72.0));
        h.refresh();
        assert_eq!(h.ribbon_state().paragraph.indent_left, 72.0);
        // Alpha selected with its paragraph mark (Shift+Down from its start): the focus is
        // at the start of Beta, but the values are Alpha's.
        h.editor_mut().sel = Selection {
            anchor: DocPos::new(StoryId::Body, aw_model::BlockPath::top(0), 0),
            focus: DocPos::new(StoryId::Body, aw_model::BlockPath::top(1), 0),
            affinity: aw_model::Affinity::Downstream,
            cells: None,
        };
        h.refresh();
        assert_eq!(h.ribbon_state().paragraph.indent_left, 0.0);
        // Ctrl+T hangs Alpha from its own indent: left 0.5", hanging 0.5".
        h.apply(&AppCommand::HangingIndent);
        let alpha = h
            .editor()
            .doc
            .body
            .paragraph(&aw_model::BlockPath::top(0))
            .unwrap()
            .props
            .clone();
        assert_eq!(alpha.ind_left, Some(720));
        assert_eq!(alpha.ind_hanging, Some(720));
    }

    #[test]
    fn viewing_mode_drops_an_armed_format_painter() {
        let mut h = host();
        h.editor_mut().type_text("Bold word");
        h.editor_mut().copy_format(false);
        assert!(h.editor().format_painter_armed());
        h.apply(&AppCommand::SetEditingMode(EditingMode::Viewing));
        assert!(!h.editor().format_painter_armed());
        assert!(h.ribbon_state().read_only);
        h.apply(&AppCommand::SetEditingMode(EditingMode::Editing));
        assert!(!h.ribbon_state().read_only);
    }

    #[test]
    fn enter_tab_and_breaks_go_in_front_of_the_selection_too() {
        let mut h = host();
        crate::engine::input::type_text(&mut h, "Hello big world");
        let path = h.editor().sel.focus.path.clone();
        h.cfg.typing_replaces_selection = false;
        // A tab, a line break and a paragraph mark: the selected word stays.
        h.editor_mut().sel = range_sel(&path, 10, 15);
        crate::engine::input::key(
            &mut h,
            eframe::egui::Key::Tab,
            eframe::egui::Modifiers::NONE,
        );
        assert_eq!(body_text(&h, 0), "Hello big \tworld");
        h.editor_mut().sel = range_sel(&path, 11, 16);
        h.apply(&AppCommand::InsertLineBreak);
        assert_eq!(body_text(&h, 0), "Hello big \t\u{b}world");
        h.editor_mut().sel = range_sel(&path, 12, 17);
        crate::engine::input::key(
            &mut h,
            eframe::egui::Key::Enter,
            eframe::egui::Modifiers::NONE,
        );
        assert_eq!(body_text(&h, 0), "Hello big \t\u{b}");
        assert_eq!(body_text(&h, 1), "world");
        let path = h.editor().sel.focus.path.clone();
        h.editor_mut().sel = range_sel(&path, 0, 5);
        crate::engine::input::type_text(&mut h, "big ");
        assert_eq!(body_text(&h, 1), "big world");
    }

    #[test]
    fn typing_goes_in_front_of_the_selection_when_it_must_not_replace_it() {
        let mut h = host();
        crate::engine::input::type_text(&mut h, "Hello world");
        let path = h.editor().sel.focus.path.clone();
        h.editor_mut().sel = range_sel(&path, 6, 11);
        h.cfg.typing_replaces_selection = false;
        crate::engine::input::type_text(&mut h, "big ");
        assert_eq!(body_text(&h, 0), "Hello big world");
        // The default (Word's) replaces it.
        h.cfg.typing_replaces_selection = true;
        h.editor_mut().sel = range_sel(&path, 10, 15);
        crate::engine::input::type_text(&mut h, "there");
        assert_eq!(body_text(&h, 0), "Hello big there");
    }

    #[test]
    fn page_setup_from_this_point_forward_starts_a_section() {
        let mut h = host();
        h.editor_mut().type_text("Before the caret");
        h.editor_mut().insert_break(aw_edit::BreakKind::Paragraph);
        h.editor_mut().type_text("After the caret");
        let second = aw_model::BlockPath::top(1);
        h.editor_mut().sel = Selection::caret(DocPos::new(StoryId::Body, second, 0));
        h.apply(&AppCommand::ApplyPageSetup(PageSetupSettings {
            orientation: Orientation::Landscape,
            apply_to: ApplyTo::ThisPointForward,
            ..PageSetupSettings::default()
        }));
        let sections = h.editor().doc.sections();
        assert_eq!(sections.len(), 2, "a section break went in at the caret");
        assert!(
            !sections[0].1.landscape,
            "text before the caret keeps its page"
        );
        assert!(sections[1].1.landscape);
        drop(sections);
        let layout = h.layout();
        assert!(layout.pages.len() >= 2);
        assert!(layout.pages[0].width < layout.pages[0].height);
        assert!(layout.pages.last().unwrap().width > layout.pages.last().unwrap().height);
        // At the start of that section no second break is added.
        h.apply(&AppCommand::ApplyPageSetup(PageSetupSettings {
            orientation: Orientation::Portrait,
            apply_to: ApplyTo::ThisPointForward,
            ..PageSetupSettings::default()
        }));
        assert_eq!(h.editor().doc.sections().len(), 2);
        assert!(!h.editor().doc.sections()[1].1.landscape);
    }

    #[test]
    fn always_shown_marks_are_laid_out() {
        let mut h = host();
        assert!(!h.layout_options().show_marks);
        h.cfg.marks.paragraphs = true;
        assert!(h.layout_options().show_marks);
        assert!(
            !h.layout_options().show_hidden_text,
            "only Show/Hide shows hidden text"
        );
        use aw_layout::MarkKind as K;
        let m = h.cfg.marks;
        assert!(m.shows(K::Pilcrow) && m.shows(K::CellEnd) && m.shows(K::LineBreak));
        assert!(!m.shows(K::Space) && !m.shows(K::Tab) && !m.shows(K::PageBreak));
    }

    #[test]
    fn unbuilt_window_and_go_to_kinds_are_hidden() {
        assert!(!supported(&AppCommand::NewWindow));
        assert!(!GoToKind::Comment.browsable());
        assert!(
            GoToKind::ALL
                .iter()
                .filter(|k| **k != GoToKind::Comment)
                .all(|k| k.browsable())
        );
    }
}
