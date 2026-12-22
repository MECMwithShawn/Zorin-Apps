//! The boundary between the window shell and the document engine.
//!
//! The shell (title bar, ribbon, Backstage, dialogs, status bar) owns no document. It asks a
//! [`DocumentHost`] for what to show ([`RibbonState`], [`DocStatus`]), forwards document
//! commands to [`DocumentHost::apply`], and gives it the central area to paint in
//! [`DocumentHost::ui_canvas`]. [`crate::engine::EditorHost`] implements it on top of
//! aw-model, aw-layout, aw-edit, aw-docx, aw-pdf and aw-spell.

use std::path::{Path, PathBuf};
use std::time::Duration;

use eframe::egui::{self, Color32, Vec2};

use aw_model::{Justify, UnderlineStyle};

use crate::command::{
    AppCommand, ColorChoice, ColumnPreset, MarginPreset, MarkupView, Orientation, PaperSize,
    PdfOptions, PrintSettings, SaveFormat, TemplateKind, ViewMode, ZoomCommand,
};
use crate::settings::MeasurementUnit;

/// Font-size list of the Font Size box (word-features §3.5).
pub const FONT_SIZES: [f32; 17] = [
    8.0, 9.0, 10.0, 10.5, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0, 28.0, 36.0, 48.0,
    72.0,
];

/// Width of the vertical ruler and height of the horizontal one.
pub const RULER_SIZE: f32 = 22.0;

/// Smallest and largest font size Word accepts.
pub const FONT_SIZE_RANGE: (f32, f32) = (1.0, 1638.0);

/// Next size for Increase Font Size (Ctrl+Shift+>): the next list value, by 10 above 72,
/// by 1 below 8 (word-features §3.5).
pub fn grow_font_size(size: f32) -> f32 {
    let next = if size < FONT_SIZES[0] {
        (size.floor() + 1.0).min(FONT_SIZES[0])
    } else if size >= 72.0 {
        ((size / 10.0).floor() + 1.0) * 10.0
    } else {
        FONT_SIZES
            .iter()
            .copied()
            .find(|&s| s > size + 1e-3)
            .unwrap_or(80.0)
    };
    next.min(FONT_SIZE_RANGE.1)
}

/// Previous size for Decrease Font Size (Ctrl+Shift+<).
pub fn shrink_font_size(size: f32) -> f32 {
    let prev = if size > 72.0 {
        let down = ((size / 10.0).ceil() - 1.0) * 10.0;
        if down < 72.0 { 72.0 } else { down }
    } else if size <= FONT_SIZES[0] {
        (size.ceil() - 1.0).max(FONT_SIZE_RANGE.0)
    } else {
        FONT_SIZES
            .iter()
            .rev()
            .copied()
            .find(|&s| s < size - 1e-3)
            .unwrap_or(FONT_SIZES[0])
    };
    prev.max(FONT_SIZE_RANGE.0)
}

/// Round a typed font size to Word's half-point steps; `None` outside 1..=1638.
pub fn parse_font_size(text: &str) -> Option<f32> {
    let v: f32 = text.trim().trim_end_matches("pt").trim().parse().ok()?;
    let v = (v * 2.0).round() / 2.0;
    (v.is_finite() && (FONT_SIZE_RANGE.0..=FONT_SIZE_RANGE.1).contains(&v)).then_some(v)
}

/// Which face family a style preview uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PreviewFace {
    /// The theme body font (Aptos; Intos on Zorin).
    Body,
    /// The theme heading font (Aptos Display).
    Headings,
}

/// How a style looks in the Styles gallery.
#[derive(Clone, Debug, PartialEq)]
pub struct StylePreview {
    pub face: PreviewFace,
    pub size_pt: f32,
    /// 0xRRGGBB.
    pub color: u32,
    pub bold: bool,
    pub italic: bool,
    pub small_caps: bool,
    pub all_caps: bool,
    pub underline: bool,
    /// Extra letter spacing in points (Book Title).
    pub letter_spacing: f32,
}

impl Default for StylePreview {
    fn default() -> Self {
        Self {
            face: PreviewFace::Body,
            size_pt: 12.0,
            color: 0x000000,
            bold: false,
            italic: false,
            small_caps: false,
            all_caps: false,
            underline: false,
            letter_spacing: 0.0,
        }
    }
}

/// One entry of the Styles gallery.
#[derive(Clone, Debug, PartialEq)]
pub struct StyleInfo {
    /// Style id ("Heading1").
    pub id: String,
    /// UI name ("Heading 1").
    pub name: String,
    pub preview: StylePreview,
}

impl StyleInfo {
    fn new(id: &str, name: &str, preview: StylePreview) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            preview,
        }
    }
}

/// The Office 2023+ quick-style gallery in `uiPriority` order (word-features §1.2.1), with
/// the look of each style from the default template (§3.1).
pub fn default_style_gallery() -> Vec<StyleInfo> {
    let accent_dark = 0x0F4761; // accent1 + themeShade BF
    let p = StylePreview::default;
    vec![
        StyleInfo::new("Normal", "Normal", p()),
        StyleInfo::new("NoSpacing", "No Spacing", p()),
        StyleInfo::new(
            "Heading1",
            "Heading 1",
            StylePreview {
                face: PreviewFace::Headings,
                size_pt: 20.0,
                color: accent_dark,
                ..p()
            },
        ),
        StyleInfo::new(
            "Heading2",
            "Heading 2",
            StylePreview {
                face: PreviewFace::Headings,
                size_pt: 16.0,
                color: accent_dark,
                ..p()
            },
        ),
        StyleInfo::new(
            "Title",
            "Title",
            StylePreview {
                face: PreviewFace::Headings,
                size_pt: 28.0,
                ..p()
            },
        ),
        StyleInfo::new(
            "Subtitle",
            "Subtitle",
            StylePreview {
                size_pt: 14.0,
                color: 0x595959,
                ..p()
            },
        ),
        StyleInfo::new(
            "SubtleEmphasis",
            "Subtle Emphasis",
            StylePreview {
                italic: true,
                color: 0x404040,
                ..p()
            },
        ),
        StyleInfo::new(
            "Emphasis",
            "Emphasis",
            StylePreview {
                italic: true,
                ..p()
            },
        ),
        StyleInfo::new(
            "IntenseEmphasis",
            "Intense Emphasis",
            StylePreview {
                italic: true,
                color: accent_dark,
                ..p()
            },
        ),
        StyleInfo::new("Strong", "Strong", StylePreview { bold: true, ..p() }),
        StyleInfo::new(
            "Quote",
            "Quote",
            StylePreview {
                italic: true,
                color: 0x404040,
                ..p()
            },
        ),
        StyleInfo::new(
            "IntenseQuote",
            "Intense Quote",
            StylePreview {
                italic: true,
                color: accent_dark,
                ..p()
            },
        ),
        StyleInfo::new(
            "SubtleReference",
            "Subtle Reference",
            StylePreview {
                small_caps: true,
                color: 0x5A5A5A,
                ..p()
            },
        ),
        StyleInfo::new(
            "IntenseReference",
            "Intense Reference",
            StylePreview {
                small_caps: true,
                bold: true,
                color: accent_dark,
                letter_spacing: 0.25,
                ..p()
            },
        ),
        StyleInfo::new(
            "BookTitle",
            "Book Title",
            StylePreview {
                bold: true,
                italic: true,
                letter_spacing: 0.25,
                ..p()
            },
        ),
        StyleInfo::new("ListParagraph", "List Paragraph", p()),
    ]
}

/// Paragraph values the Layout tab spin boxes and the Paragraph dialog start from.
#[derive(Clone, Debug, PartialEq)]
pub struct ParagraphState {
    pub indent_left: f32,
    pub indent_right: f32,
    /// Positive first-line indent, negative hanging.
    pub first_line: f32,
    pub space_before: f32,
    pub space_after: f32,
    pub line_spacing: crate::command::LineSpacingRule,
    pub contextual_spacing: bool,
    pub widow_control: bool,
    pub keep_with_next: bool,
    pub keep_lines_together: bool,
    pub page_break_before: bool,
    /// 0..=8 for Level 1..9, 9 for Body Text.
    pub outline_level: u8,
}

impl Default for ParagraphState {
    fn default() -> Self {
        Self {
            indent_left: 0.0,
            indent_right: 0.0,
            first_line: 0.0,
            space_before: 0.0,
            space_after: 8.0,
            line_spacing: crate::command::LineSpacingRule::Multiple(278.0 / 240.0),
            contextual_spacing: false,
            widow_control: true,
            keep_with_next: false,
            keep_lines_together: false,
            page_break_before: false,
            outline_level: 9,
        }
    }
}

/// Which contextual tabs the selection calls for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ContextFlags {
    /// Table Design + Layout.
    pub table: bool,
    /// Picture Format.
    pub picture: bool,
    /// Header & Footer (while a header or footer is being edited).
    pub header_footer: bool,
}

/// Table Design / Layout check boxes and sizes.
#[derive(Clone, Debug, PartialEq)]
pub struct TableState {
    pub header_row: bool,
    pub total_row: bool,
    pub banded_rows: bool,
    pub first_column: bool,
    pub last_column: bool,
    pub banded_columns: bool,
    pub repeat_header_rows: bool,
    pub show_gridlines: bool,
    pub row_height: f32,
    pub column_width: f32,
    /// Style id of the table ("TableGrid").
    pub style: String,
}

impl Default for TableState {
    fn default() -> Self {
        Self {
            header_row: true,
            total_row: false,
            banded_rows: true,
            first_column: true,
            last_column: false,
            banded_columns: false,
            repeat_header_rows: false,
            show_gridlines: true,
            row_height: 0.0,
            column_width: 233.75,
            style: "TableGrid".into(),
        }
    }
}

/// Header & Footer tab state.
#[derive(Clone, Debug, PartialEq)]
pub struct HeaderFooterState {
    pub different_first_page: bool,
    pub different_odd_even: bool,
    pub show_document_text: bool,
    pub link_to_previous: bool,
    pub header_distance: f32,
    pub footer_distance: f32,
}

impl Default for HeaderFooterState {
    fn default() -> Self {
        Self {
            different_first_page: false,
            different_odd_even: false,
            show_document_text: true,
            link_to_previous: false,
            header_distance: 36.0,
            footer_distance: 36.0,
        }
    }
}

/// Picture Format state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PictureState {
    pub width: f32,
    pub height: f32,
    pub alt_text: String,
}

/// Page Setup state for gallery check marks.
#[derive(Clone, Debug, PartialEq)]
pub struct PageState {
    pub orientation: Orientation,
    pub paper: Option<PaperSize>,
    pub margins: Option<MarginPreset>,
    pub columns: Option<ColumnPreset>,
    /// Page size in points (portrait or landscape as laid out).
    pub size: (f32, f32),
}

impl Default for PageState {
    fn default() -> Self {
        Self {
            orientation: Orientation::Portrait,
            paper: Some(PaperSize::Letter),
            margins: Some(MarginPreset::Normal),
            columns: Some(ColumnPreset::One),
            size: (612.0, 792.0),
        }
    }
}

/// Format Painter state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FormatPainterState {
    #[default]
    Off,
    Once,
    Sticky,
}

/// Everything the ribbon and title bar show about the selection and history.
#[derive(Clone, Debug, PartialEq)]
pub struct RibbonState {
    /// Text of the Font box ("Aptos (Body)"); `None` for a mixed selection (blank box).
    pub font_name: Option<String>,
    /// `None` for mixed sizes (blank box).
    pub font_size: Option<f32>,
    /// Paragraph style id of the selection ("Normal").
    pub style_id: Option<String>,
    pub bold: bool,
    pub italic: bool,
    /// `None` when not underlined.
    pub underline: Option<UnderlineStyle>,
    pub strikethrough: bool,
    pub subscript: bool,
    pub superscript: bool,
    pub small_caps: bool,
    pub all_caps: bool,
    /// `None` for mixed alignment.
    pub align: Option<Justify>,
    pub bullets: bool,
    pub numbering: bool,
    pub multilevel: bool,
    pub paragraph: ParagraphState,
    /// "Undo Typing" label source; `None` shows "Can't Undo".
    pub undo_label: Option<String>,
    /// Undo history for the drop-down, newest first.
    pub undo_history: Vec<String>,
    pub redo_label: Option<String>,
    /// When nothing can be redone, Redo becomes Repeat with this label.
    pub repeat_label: Option<String>,
    pub has_selection: bool,
    pub format_painter: FormatPainterState,
    pub track_changes: bool,
    pub markup_view: MarkupView,
    pub context: ContextFlags,
    pub table: TableState,
    pub header_footer: HeaderFooterState,
    pub picture: PictureState,
    pub page: PageState,
    /// Styles gallery entries (quick styles in gallery order).
    pub styles: Vec<StyleInfo>,
    /// The document cannot be edited (Viewing mode, read-only file).
    pub read_only: bool,
    /// What Find and Replace's "Find what" starts with: the selected text when it is a
    /// short piece of one paragraph (Word), else `None` (the last search stays).
    pub find_seed: Option<String>,
}

impl Default for RibbonState {
    fn default() -> Self {
        Self {
            font_name: Some("Aptos (Body)".into()),
            font_size: Some(12.0),
            style_id: Some("Normal".into()),
            bold: false,
            italic: false,
            underline: None,
            strikethrough: false,
            subscript: false,
            superscript: false,
            small_caps: false,
            all_caps: false,
            align: Some(Justify::Left),
            bullets: false,
            numbering: false,
            multilevel: false,
            paragraph: ParagraphState::default(),
            undo_label: None,
            undo_history: Vec::new(),
            redo_label: None,
            repeat_label: None,
            has_selection: false,
            format_painter: FormatPainterState::Off,
            track_changes: false,
            markup_view: MarkupView::SimpleMarkup,
            context: ContextFlags::default(),
            table: TableState::default(),
            header_footer: HeaderFooterState::default(),
            picture: PictureState::default(),
            page: PageState::default(),
            styles: default_style_gallery(),
            read_only: false,
            find_seed: None,
        }
    }
}

/// Spelling state for the status bar's book icon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ProofingStatus {
    /// Book with a check: no errors found.
    #[default]
    NoErrors,
    /// Book with a cross.
    Errors,
    /// Pen: checking in progress.
    Checking,
    /// Proofing switched off.
    Off,
}

/// Navigation-pane search counter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SearchStatus {
    /// 1-based index of the current match, when one is selected.
    pub current: Option<usize>,
    pub total: usize,
}

/// One Navigation pane search result: the match and a little text on each side.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchResultEntry {
    pub before: String,
    pub hit: String,
    pub after: String,
    /// The match the selection is on.
    pub current: bool,
}

/// Status bar values.
#[derive(Clone, Debug, PartialEq)]
pub struct DocStatus {
    /// 1-based page of the caret.
    pub page: u32,
    pub pages: u32,
    pub section: u32,
    pub line: u32,
    pub column: u32,
    pub words: u64,
    /// Words in the selection ("56 of 1,234 words").
    pub selection_words: Option<u64>,
    pub characters: u64,
    pub proofing: ProofingStatus,
    /// Proofing language display name.
    pub language: String,
    pub overtype: bool,
    pub search: Option<SearchStatus>,
    /// Shown briefly in the status bar ("Saving...", "AutoRecover saved").
    pub message: Option<String>,
}

impl Default for DocStatus {
    fn default() -> Self {
        Self {
            page: 1,
            pages: 1,
            section: 1,
            line: 1,
            column: 1,
            words: 0,
            selection_words: None,
            characters: 0,
            proofing: ProofingStatus::NoErrors,
            language: "English (United States)".into(),
            overtype: false,
            search: None,
            message: None,
        }
    }
}

/// Review > Word Count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WordCountStats {
    pub pages: u32,
    pub words: u64,
    pub characters_no_spaces: u64,
    pub characters_with_spaces: u64,
    pub paragraphs: u64,
    pub lines: u64,
}

/// File > Info properties.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocProperties {
    pub title: String,
    pub subject: String,
    pub author: String,
    /// "Tags" (core `keywords`).
    pub tags: String,
    /// "Comments" (core `description`).
    pub comments: String,
    pub company: String,
    pub category: String,
    pub last_modified_by: String,
    /// W3CDTF strings as stored.
    pub created: Option<String>,
    pub modified: Option<String>,
    pub size_bytes: Option<u64>,
    pub total_editing_minutes: u64,
}

/// A heading for the Navigation pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineEntry {
    /// 0 = Heading 1.
    pub level: u8,
    pub text: String,
}

/// What a host did with a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandOutcome {
    /// Applied (or deliberately ignored, such as Bold in Viewing mode after a message).
    Done,
    /// The host does not handle this command at all.
    Ignored,
    /// Recognised but not possible now; the message is shown in the status bar.
    Unavailable(String),
    /// Applied, and the user is asked how to go on (the shell shows a Yes/No question).
    Ask(HostQuestion),
}

/// A question a command leaves for the user ([`CommandOutcome::Ask`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostQuestion {
    /// Replace All finished the selection, making `replaced` replacements, and the rest
    /// of the document has more: Word asks "Do you want to search the remainder of the
    /// document?". Yes is the same Replace All again, which then covers the rest.
    SearchRemainder {
        replaced: usize,
        query: crate::command::ReplaceQuery,
    },
}

/// A question to ask before a save (see [`DocumentHost::save_check`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveCheck {
    /// Plain text would lose formatting, pictures, tables or other content: keep the
    /// text only, or save as a Word document instead.
    PlainTextLosesContent,
    /// The document has macros (a VBA project) and the format can't hold them.
    MacrosNotSaved,
    /// A text file's encoding (Windows-1252) can't hold some of its characters (Word's
    /// File Conversion): save it as Unicode (UTF-8), or keep the encoding with those
    /// characters written as "?". The answer goes to the host as
    /// [`crate::command::AppCommand::TextFileEncoding`] before the save.
    TextEncoding,
}

/// Errors from host file operations.
#[derive(Debug)]
pub enum HostError {
    Io(std::io::Error),
    /// The operation needs a part of the engine this build does not have.
    Unsupported(String),
    /// The file is not a document this host can read.
    Invalid(String),
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Unsupported(s) | Self::Invalid(s) => f.write_str(s),
        }
    }
}

impl std::error::Error for HostError {}

impl From<std::io::Error> for HostError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Caret blink timing (GNOME `cursor-blink`, `cursor-blink-time`, `cursor-blink-timeout`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaretBlink {
    pub enabled: bool,
    /// Full on+off cycle.
    pub period: Duration,
    /// Stop blinking (caret stays on) after this long without input.
    pub timeout: Duration,
}

impl Default for CaretBlink {
    fn default() -> Self {
        Self {
            enabled: true,
            period: Duration::from_millis(1200),
            timeout: Duration::from_secs(10),
        }
    }
}

/// Colours the canvas paints with (from the active theme).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasColors {
    /// Grey area around pages.
    pub canvas: Color32,
    pub page: Color32,
    pub page_shadow: Color32,
    pub crop_marks: Color32,
    /// Selection highlight (`#C6DBF4`, both themes).
    pub selection: Color32,
    pub caret: Color32,
    pub accent: Color32,
}

/// View settings the shell owns and the canvas reads every frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewState {
    /// 1.0 = 100%.
    pub zoom: f32,
    pub mode: ViewMode,
    /// Show/Hide ¶.
    pub show_marks: bool,
    pub show_ruler: bool,
    /// View > Gridlines (the drawing grid).
    pub show_gridlines: bool,
    /// Table Layout > View Gridlines.
    pub show_table_gridlines: bool,
    pub show_white_space: bool,
    pub show_crop_marks: bool,
    pub navigation_pane: bool,
    pub focus_mode: bool,
    /// Dark chrome.
    pub dark: bool,
    pub colors: CanvasColors,
    pub caret: CaretBlink,
    pub units: MeasurementUnit,
    /// Double-click interval (GNOME `double-click`, 400 ms here).
    pub double_click: Duration,
    /// A modal dialog is open: the canvas gives up the keyboard and reads no keys.
    pub modal: bool,
    /// The widget that had keyboard focus when this frame began (before any widget ran).
    pub focus_at_start: Option<egui::Id>,
    /// The shell's modal dialog closed last frame: egui still reports its layer as the
    /// top modal one for this frame, but the document already has the keyboard.
    pub modal_just_closed: bool,
    /// Find and Replace is open: the match it selected is drawn in the find colour.
    /// Once it closes (and the Navigation pane is shut) a match is an ordinary
    /// selection, as in Word.
    pub find_dialog: bool,
}

impl Default for ViewState {
    /// 100% Print Layout in the light theme with the default display options.
    fn default() -> Self {
        Self {
            zoom: 1.0,
            mode: ViewMode::PrintLayout,
            show_marks: false,
            show_ruler: true,
            show_gridlines: false,
            show_table_gridlines: true,
            show_white_space: true,
            show_crop_marks: true,
            navigation_pane: false,
            focus_mode: false,
            dark: false,
            colors: crate::theme::Tokens::for_dark(false).canvas_colors(false),
            caret: CaretBlink::default(),
            units: MeasurementUnit::Inches,
            double_click: Duration::from_millis(400),
            modal: false,
            focus_at_start: None,
            modal_just_closed: false,
            find_dialog: false,
        }
    }
}

impl ViewState {
    /// Smallest and largest zoom (10%..500%).
    pub const ZOOM_RANGE: (f32, f32) = (0.10, 5.0);

    /// Pixels (logical points) per typographic point at the current zoom: Word's 100% is
    /// 96 px per inch.
    pub fn px_per_pt(&self) -> f32 {
        self.zoom * 96.0 / 72.0
    }

    /// Zoom in percent, rounded.
    pub fn zoom_percent(&self) -> u16 {
        (self.zoom * 100.0).round() as u16
    }

    /// Apply a zoom command. `page` is the page size in points and `viewport` the canvas
    /// size in logical points (for One Page / Page Width).
    pub fn apply_zoom(&mut self, cmd: ZoomCommand, page: (f32, f32), viewport: Vec2) {
        // u32 so a host that set an out-of-range zoom cannot overflow the step arithmetic.
        let percent = u32::from(self.zoom_percent());
        let fit = |avail: f32, size_pt: f32| (avail / (size_pt * 96.0 / 72.0)).max(0.0);
        let zoom = match cmd {
            // Word steps by 10% from the current value (to the next multiple of 10).
            ZoomCommand::In => (percent / 10 + 1) as f32 * 10.0 / 100.0,
            ZoomCommand::Out => percent.div_ceil(10).saturating_sub(1).max(1) as f32 * 10.0 / 100.0,
            ZoomCommand::Percent(p) => f32::from(p) / 100.0,
            ZoomCommand::OnePage => {
                fit(viewport.x - 40.0, page.0).min(fit(viewport.y - 32.0, page.1))
            }
            ZoomCommand::MultiplePages => {
                fit((viewport.x - 56.0) / 2.0, page.0).min(fit(viewport.y - 32.0, page.1))
            }
            ZoomCommand::PageWidth => fit(viewport.x - 40.0, page.0),
            ZoomCommand::TextWidth => fit(viewport.x - 40.0, page.0 - 144.0),
        };
        self.zoom = zoom.clamp(Self::ZOOM_RANGE.0, Self::ZOOM_RANGE.1);
    }
}

/// The document side of a window. See the module docs.
pub trait DocumentHost {
    /// Document name for the title bar ("Document1", or the file stem).
    fn title(&self) -> String;
    /// The file backing the document, if saved.
    fn path(&self) -> Option<&Path>;
    /// Unsaved changes exist (drives the close prompt and "Saved" label).
    fn is_dirty(&self) -> bool;
    /// A new, untouched, never-saved document: opening a file reuses this window.
    fn is_pristine(&self) -> bool {
        !self.is_dirty() && self.path().is_none()
    }
    /// What the ribbon shows.
    fn ribbon_state(&self) -> &RibbonState;
    /// What the status bar shows.
    fn status(&self) -> DocStatus;
    /// Whether the host implements `cmd`; unsupported controls are hidden from the ribbon,
    /// as Word's P0 rule asks ("hide unimplemented commands rather than disabling them").
    fn supports(&self, _cmd: &AppCommand) -> bool {
        true
    }
    /// Apply a document command.
    fn apply(&mut self, cmd: &AppCommand) -> CommandOutcome;
    /// Paint and interact with the document area (rulers, pages, caret, IME).
    fn ui_canvas(&mut self, ui: &mut egui::Ui, view: &ViewState);
    /// The canvas widget id while it has keyboard focus; keyboard shortcuts with
    /// [`crate::keymap::Scope::Document`] fire when this (or nothing) has focus.
    fn focus_id(&self) -> Option<egui::Id> {
        None
    }
    /// Number this window's untitled documents `n` ("Document2"), as Word numbers new
    /// documents across its windows.
    fn set_untitled_number(&mut self, _n: u32) {}
    /// Replace the document with a file.
    fn open(&mut self, path: &Path) -> Result<(), HostError>;
    /// Write the document.
    fn save(&mut self, path: &Path, format: SaveFormat) -> Result<(), HostError>;
    /// What the last [`Self::save`] could not keep (bytes that are not text dropped,
    /// characters saved as "?", line ends changed), one note each, taken once. The
    /// status bar shows them with "Saved to ..." and keeps them up until the next action.
    /// By default the shell falls back to a status message the save left.
    fn take_save_notes(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// The format of the file the document was opened from or last saved to: Save and
    /// AutoSave write that format again (Word keeps a file's format). By default, the
    /// format the name implies, else a Word document.
    fn file_format(&self) -> SaveFormat {
        self.path()
            .and_then(SaveFormat::from_path)
            .filter(|f| *f != SaveFormat::Pdf)
            .unwrap_or_default()
    }
    /// What Word would ask before writing the document to `path` in `format` (content
    /// the format can't hold), if anything. The shell asks, then calls [`Self::save`].
    fn save_check(&self, _path: &Path, _format: SaveFormat) -> Option<SaveCheck> {
        None
    }
    /// Export a PDF.
    fn export_pdf(&mut self, _path: &Path, _options: &PdfOptions) -> Result<(), HostError> {
        Err(HostError::Unsupported(
            "PDF export is not available in this build.".into(),
        ))
    }
    /// Print.
    fn print(&mut self, _settings: &PrintSettings) -> Result<(), HostError> {
        Err(HostError::Unsupported(
            "Printing is not available in this build.".into(),
        ))
    }
    /// Start over with a new document from a template (pristine windows only).
    fn new_document(&mut self, template: TemplateKind);
    /// Start over with a new, untitled document based on a template file (.dotx/.docx).
    fn new_from_template_file(&mut self, _path: &Path) -> Result<(), HostError> {
        Err(HostError::Unsupported(
            "Templates are not available in this build.".into(),
        ))
    }
    /// File name the Save As box starts with: the first words of the document, else the
    /// title (Word's rule).
    fn suggested_file_name(&self) -> String {
        self.title()
    }
    /// The folder Save As starts in for an unsaved document that came from a file: a
    /// recovered document (Document Recovery, or a file's interrupted save opened as
    /// "name (Recovered)") starts in that file's folder, so saving over the file, as the
    /// info bar advises, never lands in another folder.
    fn save_as_folder(&self) -> Option<&Path> {
        None
    }
    /// File > Info properties.
    fn properties(&self) -> DocProperties {
        DocProperties::default()
    }
    /// Store edited properties.
    fn set_properties(&mut self, _props: DocProperties) {}
    /// Where the selection (or caret) is on screen, when it is in view.
    fn selection_screen_rect(&self) -> Option<egui::Rect> {
        None
    }
    /// How Insert Hyperlink starts (the selected text, or the link at the caret).
    fn link_dialog_init(&self) -> crate::command::LinkDialogInit {
        crate::command::LinkDialogInit::default()
    }

    /// Review > Word Count.
    fn word_count(&self, _include_textboxes: bool) -> WordCountStats {
        let s = self.status();
        WordCountStats {
            pages: s.pages,
            words: s.words,
            ..WordCountStats::default()
        }
    }
    /// Headings for the Navigation pane.
    fn outline(&self) -> Vec<OutlineEntry> {
        Vec::new()
    }
    /// Write an AutoRecover snapshot into `dir`; returns its path when one was written.
    fn autorecover(&mut self, _dir: &Path) -> Result<Option<PathBuf>, HostError> {
        Ok(None)
    }
    /// Search matches with context for the Navigation pane's Results tab (at most `max`).
    fn search_results(&self, _max: usize) -> Vec<SearchResultEntry> {
        Vec::new()
    }
    /// Page sizes in points, for the Navigation pane's Pages tab.
    fn page_sizes(&self) -> Vec<(f32, f32)> {
        Vec::new()
    }
    /// Paint page `index` scaled into `rect` (a Navigation pane thumbnail).
    fn paint_page_thumbnail(&mut self, _painter: &egui::Painter, _index: usize, _rect: egui::Rect) {
    }
    /// File > Options changed: apply the document-side options (AutoCorrect, proofing,
    /// editing, display) to this window at once.
    fn settings_changed(&mut self, _settings: &crate::settings::Settings) {}
}

/// Font colour quick-apply default as a [`ColorChoice`].
pub fn default_font_color() -> ColorChoice {
    ColorChoice::Rgb(0xFF0000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::vec2;

    #[test]
    fn grow_and_shrink_follow_the_size_list() {
        assert_eq!(grow_font_size(12.0), 14.0);
        assert_eq!(grow_font_size(10.0), 10.5);
        assert_eq!(grow_font_size(28.0), 36.0);
        assert_eq!(grow_font_size(72.0), 80.0);
        assert_eq!(grow_font_size(80.0), 90.0);
        assert_eq!(grow_font_size(6.0), 7.0);
        assert_eq!(grow_font_size(13.0), 14.0);
        assert_eq!(shrink_font_size(12.0), 11.0);
        assert_eq!(shrink_font_size(10.5), 10.0);
        assert_eq!(shrink_font_size(80.0), 72.0);
        assert_eq!(shrink_font_size(95.0), 90.0);
        assert_eq!(shrink_font_size(8.0), 7.0);
        assert_eq!(shrink_font_size(1.0), 1.0);
        assert_eq!(grow_font_size(1638.0), 1638.0);
    }

    #[test]
    fn typed_sizes_round_to_half_points() {
        assert_eq!(parse_font_size("12"), Some(12.0));
        assert_eq!(parse_font_size(" 10.3 "), Some(10.5));
        assert_eq!(parse_font_size("11pt"), Some(11.0));
        assert_eq!(parse_font_size("0"), None);
        assert_eq!(parse_font_size("2000"), None);
        assert_eq!(parse_font_size("abc"), None);
        assert_eq!(parse_font_size("NaN"), None);
    }

    fn view() -> ViewState {
        ViewState {
            zoom: 1.0,
            mode: ViewMode::PrintLayout,
            show_marks: false,
            show_ruler: false,
            show_gridlines: false,
            show_table_gridlines: true,
            show_white_space: true,
            show_crop_marks: true,
            navigation_pane: false,
            focus_mode: false,
            dark: false,
            colors: CanvasColors {
                canvas: Color32::GRAY,
                page: Color32::WHITE,
                page_shadow: Color32::BLACK,
                crop_marks: Color32::GRAY,
                selection: Color32::LIGHT_BLUE,
                caret: Color32::BLACK,
                accent: Color32::BLUE,
            },
            caret: CaretBlink::default(),
            units: MeasurementUnit::Inches,
            double_click: Duration::from_millis(400),
            modal: false,
            focus_at_start: None,
            modal_just_closed: false,
            find_dialog: false,
        }
    }

    #[test]
    fn zoom_steps_and_clamps_like_word() {
        let mut v = view();
        v.apply_zoom(ZoomCommand::In, (612.0, 792.0), vec2(1000.0, 800.0));
        assert_eq!(v.zoom_percent(), 110);
        v.zoom = 1.05;
        v.apply_zoom(ZoomCommand::In, (612.0, 792.0), vec2(1000.0, 800.0));
        assert_eq!(v.zoom_percent(), 110);
        v.zoom = 1.05;
        v.apply_zoom(ZoomCommand::Out, (612.0, 792.0), vec2(1000.0, 800.0));
        assert_eq!(v.zoom_percent(), 100);
        v.apply_zoom(
            ZoomCommand::Percent(9999),
            (612.0, 792.0),
            vec2(1000.0, 800.0),
        );
        assert_eq!(v.zoom_percent(), 500);
        v.zoom = 0.1;
        v.apply_zoom(ZoomCommand::Out, (612.0, 792.0), vec2(1000.0, 800.0));
        assert_eq!(v.zoom_percent(), 10);
        // Out-of-range values written by a host are clamped, never overflow or go NaN.
        for wild in [1000.0, f32::INFINITY, f32::NAN, -3.0] {
            v.zoom = wild;
            v.apply_zoom(ZoomCommand::In, (612.0, 792.0), vec2(1000.0, 800.0));
            assert!((10..=500).contains(&v.zoom_percent()), "{wild}");
        }
        v.apply_zoom(ZoomCommand::TextWidth, (144.0, 144.0), vec2(0.0, 0.0));
        assert!((10..=500).contains(&v.zoom_percent()));
        v.apply_zoom(ZoomCommand::PageWidth, (612.0, 792.0), vec2(856.0, 800.0));
        assert_eq!(v.zoom_percent(), 100);
        assert!((v.px_per_pt() - 96.0 / 72.0).abs() < 1e-4);
    }
}
