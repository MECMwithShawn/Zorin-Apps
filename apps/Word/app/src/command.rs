//! Every action the ribbon, Backstage, menus, dialogs and keyboard shortcuts can request.
//!
//! The shell handles window-, view- and dialog-level commands itself (see
//! `app::WordApp::dispatch`) and forwards everything that touches the document to
//! [`crate::host::DocumentHost::apply`]. Dialogs produce "apply" commands carrying their
//! settings (for example [`AppCommand::ApplyFont`]), so a host never needs to know about
//! dialog widgets.
//!
//! Lengths in payloads are in points unless a name says otherwise.

use std::path::PathBuf;

use aw_model::{Highlight, Justify, SectionStart, ThemeColor, UnderlineStyle};

/// Non-breaking space (Ctrl+Shift+Space).
pub const NBSP: char = '\u{00A0}';
/// Non-breaking hyphen (Shift+Alt+Minus); the model stores U+2011.
pub const NB_HYPHEN: char = aw_model::CH_NB_HYPHEN;
/// Optional (soft) hyphen (Ctrl+Alt+Minus).
pub const SOFT_HYPHEN: char = aw_model::CH_SOFT_HYPHEN;
/// En dash (Ctrl+NumMinus).
pub const EN_DASH: char = '\u{2013}';
/// Em dash (Ctrl+Alt+NumMinus).
pub const EM_DASH: char = '\u{2014}';
/// Horizontal ellipsis (Ctrl+Alt+Period).
pub const ELLIPSIS: char = '\u{2026}';
/// Registered sign (Ctrl+Alt+R).
pub const REGISTERED: char = '\u{00AE}';

/// A colour chosen in a Font Color, Shading or Underline Color picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorChoice {
    /// "Automatic" (`w:val="auto"`).
    Automatic,
    /// "No Color" (shading and page colour).
    NoColor,
    /// A standard or custom colour (0xRRGGBB).
    Rgb(u32),
    /// A theme swatch: the slot, its tint/shade attribute and Word's cached value.
    Theme {
        color: ThemeColor,
        tint: Option<u8>,
        shade: Option<u8>,
        rgb: u32,
    },
}

impl ColorChoice {
    /// The colour to paint a preview with; `None` for Automatic / No Color.
    pub fn rgb(self) -> Option<u32> {
        match self {
            Self::Automatic | Self::NoColor => None,
            Self::Rgb(rgb) | Self::Theme { rgb, .. } => Some(rgb),
        }
    }
}

/// How Paste treats formatting (Home > Paste ▾ Paste Options).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PasteMode {
    /// Ctrl+V and the Paste button.
    #[default]
    KeepSource,
    MergeFormatting,
    Picture,
    /// Ctrl+Shift+V.
    TextOnly,
}

/// Home > Change Case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CaseChange {
    Sentence,
    Lower,
    Upper,
    CapitalizeEachWord,
    Toggle,
}

/// Bullets button / Bullet Library.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BulletChoice {
    /// The button face: toggle the default (or last used) bullet.
    Toggle,
    /// "None" in the library.
    None,
    /// A library glyph (Unicode; the host maps it to Symbol/Wingdings where Word does).
    Glyph(char),
}

/// Numbering Library formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NumberStyle {
    /// `1.`
    DecimalPeriod,
    /// `1)`
    DecimalParen,
    /// `I.`
    UpperRoman,
    /// `A.`
    UpperLetter,
    /// `a)`
    LowerLetterParen,
    /// `a.`
    LowerLetter,
    /// `i.`
    LowerRoman,
}

impl NumberStyle {
    /// Every library entry in Word's order.
    pub const LIBRARY: [NumberStyle; 7] = [
        Self::DecimalPeriod,
        Self::DecimalParen,
        Self::UpperRoman,
        Self::UpperLetter,
        Self::LowerLetterParen,
        Self::LowerLetter,
        Self::LowerRoman,
    ];

    /// The first three labels as shown in the library tile ("1.", "2.", "3.").
    pub fn sample(self) -> [&'static str; 3] {
        match self {
            Self::DecimalPeriod => ["1.", "2.", "3."],
            Self::DecimalParen => ["1)", "2)", "3)"],
            Self::UpperRoman => ["I.", "II.", "III."],
            Self::UpperLetter => ["A.", "B.", "C."],
            Self::LowerLetterParen => ["a)", "b)", "c)"],
            Self::LowerLetter => ["a.", "b.", "c."],
            Self::LowerRoman => ["i.", "ii.", "iii."],
        }
    }
}

/// Numbering button / Numbering Library.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NumberingChoice {
    Toggle,
    None,
    Style(NumberStyle),
}

/// Multilevel List library entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MultilevelChoice {
    Toggle,
    None,
    /// `1.` / `a.` / `i.`
    NumberLetterRoman,
    /// `1)` / `a)` / `i)`
    ParenNumberLetterRoman,
    /// `1` / `1.1` / `1.1.1` (legal style)
    Legal,
    /// `•` / `o` / `▪`
    Bullets,
    /// Heading-linked: `Article I.` / `Section 1.01` / `(a)`.
    Articles,
    /// Heading-linked: `1 Heading 1` / `1.1 Heading 2` / `1.1.1 Heading 3`.
    Headings,
}

/// Home > Borders ▾ (paragraph borders; table borders when cells are selected).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BorderChoice {
    Bottom,
    Top,
    Left,
    Right,
    None,
    All,
    Outside,
    Inside,
    InsideHorizontal,
    InsideVertical,
    DiagonalDown,
    DiagonalUp,
    HorizontalLine,
}

impl BorderChoice {
    /// Menu order and labels of the Borders drop-down.
    pub const MENU: [(BorderChoice, &'static str); 13] = [
        (Self::Bottom, "Bottom Border"),
        (Self::Top, "Top Border"),
        (Self::Left, "Left Border"),
        (Self::Right, "Right Border"),
        (Self::None, "No Border"),
        (Self::All, "All Borders"),
        (Self::Outside, "Outside Borders"),
        (Self::Inside, "Inside Borders"),
        (Self::InsideHorizontal, "Inside Horizontal Border"),
        (Self::InsideVertical, "Inside Vertical Border"),
        (Self::DiagonalDown, "Diagonal Down Border"),
        (Self::DiagonalUp, "Diagonal Up Border"),
        (Self::HorizontalLine, "Horizontal Line"),
    ];
}

/// Text Effects and Typography ▾ (rendered and round-tripped; P1 for full editing).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextEffect {
    Outline,
    Shadow,
    Reflection,
    Glow,
}

/// Fields inserted by shortcut (Alt+Shift+D/T/P, Ctrl+F9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FieldInsert {
    Date,
    Time,
    Page,
    /// Ctrl+F9: an empty field `{ }`.
    Empty,
}

/// Find and Replace options shared by Find, Replace and the Navigation pane.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct FindQuery {
    pub text: String,
    pub match_case: bool,
    pub whole_words: bool,
    pub use_wildcards: bool,
    pub match_prefix: bool,
    pub match_suffix: bool,
    pub ignore_punctuation: bool,
    pub ignore_white_space: bool,
    /// Search towards the start of the document.
    pub backwards: bool,
}

/// Replace / Replace All.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ReplaceQuery {
    pub find: FindQuery,
    /// Replacement text; `^p`, `^t` and friends are expanded by the host.
    pub replace_with: String,
}

/// Find and Replace > Go To "Go to what".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GoToKind {
    #[default]
    Page,
    Section,
    Line,
    Bookmark,
    Comment,
    Footnote,
    Endnote,
    Table,
    Heading,
}

impl GoToKind {
    /// Every kind in Word's list order.
    pub const ALL: [GoToKind; 9] = [
        Self::Page,
        Self::Section,
        Self::Line,
        Self::Bookmark,
        Self::Comment,
        Self::Footnote,
        Self::Endnote,
        Self::Table,
        Self::Heading,
    ];

    /// Whether Go To can browse this kind (the list offers only those): comments are
    /// kept in files but cannot be browsed yet.
    pub fn browsable(self) -> bool {
        self != Self::Comment
    }

    /// List label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Page => "Page",
            Self::Section => "Section",
            Self::Line => "Line",
            Self::Bookmark => "Bookmark",
            Self::Comment => "Comment",
            Self::Footnote => "Footnote",
            Self::Endnote => "Endnote",
            Self::Table => "Table",
            Self::Heading => "Heading",
        }
    }
}

/// A Go To request: `value` is Word's syntax ("5", "+2", "-1", or empty for "next").
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct GoToTarget {
    pub kind: GoToKind,
    pub value: String,
}

/// Insert Hyperlink dialog result.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct HyperlinkSpec {
    pub text_to_display: String,
    pub address: String,
    pub screen_tip: String,
}

/// How Insert Hyperlink (Ctrl+K) starts: Text to display from the selection, or the link
/// at the caret for Edit Hyperlink.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkDialogInit {
    pub spec: HyperlinkSpec,
    /// The selection can't be shown as text (pictures, several paragraphs): Text to
    /// display reads "<<Selection in Document>>" and the selection is linked as it is.
    pub display_locked: bool,
    /// The caret is in a link: the dialog is Edit Hyperlink, with Remove Link.
    pub editing: bool,
}

/// Font dialog result. `None` fields are left unchanged (mixed selections).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FontSettings {
    pub family: Option<String>,
    pub size: Option<f32>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<UnderlineStyle>,
    pub underline_color: Option<ColorChoice>,
    pub color: Option<ColorChoice>,
    pub strikethrough: Option<bool>,
    pub double_strikethrough: Option<bool>,
    pub superscript: Option<bool>,
    pub subscript: Option<bool>,
    pub small_caps: Option<bool>,
    pub all_caps: Option<bool>,
    pub hidden: Option<bool>,
    /// Advanced > Scale, percent.
    pub scale_percent: Option<u16>,
    /// Advanced > Spacing (positive expands, negative condenses), points.
    pub spacing: Option<f32>,
    /// Advanced > Position (positive raises), points.
    pub position: Option<f32>,
    /// Advanced > "Kerning for fonts: N points and above"; `Some(None)` turns it off.
    pub kerning_min: Option<Option<f32>>,
}

/// Paragraph dialog "Special" indent.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SpecialIndent {
    #[default]
    None,
    FirstLine(f32),
    Hanging(f32),
}

/// Paragraph dialog "Line spacing".
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineSpacingRule {
    Single,
    OnePointFive,
    Double,
    AtLeast(f32),
    Exactly(f32),
    /// Multiple of single spacing (1.15, 1.16 for 278/240, 3.0 ...).
    Multiple(f32),
}

impl Default for LineSpacingRule {
    fn default() -> Self {
        Self::Multiple(278.0 / 240.0)
    }
}

impl LineSpacingRule {
    /// The `(w:line, lineRule)` pair this rule writes: `line` in 240ths for auto rules and
    /// twips otherwise.
    pub fn to_ooxml(self) -> (i32, aw_model::LineRule) {
        use aw_model::LineRule;
        match self {
            Self::Single => (240, LineRule::Auto),
            Self::OnePointFive => (360, LineRule::Auto),
            Self::Double => (480, LineRule::Auto),
            Self::Multiple(m) => ((m * 240.0).round() as i32, LineRule::Auto),
            Self::AtLeast(pt) => ((pt * 20.0).round() as i32, LineRule::AtLeast),
            Self::Exactly(pt) => ((pt * 20.0).round() as i32, LineRule::Exact),
        }
    }
}

/// Paragraph dialog result. `None` fields are left unchanged.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParagraphSettings {
    pub alignment: Option<Justify>,
    /// 0..=8 for Level 1..9, 9 for Body Text.
    pub outline_level: Option<u8>,
    pub indent_left: Option<f32>,
    pub indent_right: Option<f32>,
    pub special: Option<SpecialIndent>,
    pub mirror_indents: Option<bool>,
    pub space_before: Option<f32>,
    pub space_after: Option<f32>,
    /// "Don't add space between paragraphs of the same style".
    pub contextual_spacing: Option<bool>,
    pub line_spacing: Option<LineSpacingRule>,
    pub widow_control: Option<bool>,
    pub keep_with_next: Option<bool>,
    pub keep_lines_together: Option<bool>,
    pub page_break_before: Option<bool>,
    pub suppress_line_numbers: Option<bool>,
    pub dont_hyphenate: Option<bool>,
}

/// Layout > Margins gallery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MarginPreset {
    Normal,
    Narrow,
    Moderate,
    Wide,
    Mirrored,
    Office2003,
}

impl MarginPreset {
    /// Gallery order.
    pub const ALL: [MarginPreset; 6] = [
        Self::Normal,
        Self::Narrow,
        Self::Moderate,
        Self::Wide,
        Self::Mirrored,
        Self::Office2003,
    ];

    /// Gallery label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Narrow => "Narrow",
            Self::Moderate => "Moderate",
            Self::Wide => "Wide",
            Self::Mirrored => "Mirrored",
            Self::Office2003 => "Office 2003 Default",
        }
    }

    /// `(top, bottom, left/inside, right/outside)` in inches (word-features §1.2.5).
    pub fn inches(self) -> (f32, f32, f32, f32) {
        match self {
            Self::Normal => (1.0, 1.0, 1.0, 1.0),
            Self::Narrow => (0.5, 0.5, 0.5, 0.5),
            Self::Moderate => (1.0, 1.0, 0.75, 0.75),
            Self::Wide => (1.0, 1.0, 2.0, 2.0),
            Self::Mirrored => (1.0, 1.0, 1.25, 1.0),
            Self::Office2003 => (1.0, 1.0, 1.25, 1.25),
        }
    }

    /// `(top, bottom, left/inside, right/outside)` in centimetres for metric locales.
    pub fn centimeters(self) -> (f32, f32, f32, f32) {
        match self {
            Self::Normal => (2.54, 2.54, 2.54, 2.54),
            Self::Narrow => (1.27, 1.27, 1.27, 1.27),
            Self::Moderate => (2.54, 2.54, 1.91, 1.91),
            Self::Wide => (2.54, 2.54, 5.08, 5.08),
            Self::Mirrored => (2.54, 2.54, 3.18, 2.54),
            Self::Office2003 => (2.54, 2.54, 3.18, 3.18),
        }
    }

    /// Margins in points, `(top, bottom, left, right)`.
    pub fn points(self, metric: bool) -> (f32, f32, f32, f32) {
        if metric {
            let (t, b, l, r) = self.centimeters();
            let k = 72.0 / 2.54;
            (t * k, b * k, l * k, r * k)
        } else {
            let (t, b, l, r) = self.inches();
            (t * 72.0, b * 72.0, l * 72.0, r * 72.0)
        }
    }

    /// Whether the left/right pair are inside/outside margins.
    pub fn mirrored(self) -> bool {
        self == Self::Mirrored
    }
}

/// Page orientation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Orientation {
    #[default]
    Portrait,
    Landscape,
}

/// Layout > Size list (the generic driver list from word-features §1.2.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaperSize {
    Letter,
    Legal,
    Executive,
    A4,
    A5,
    B5Jis,
    Envelope10,
    EnvelopeDl,
    EnvelopeC5,
    EnvelopeB5,
    EnvelopeMonarch,
}

impl PaperSize {
    /// List order.
    pub const ALL: [PaperSize; 11] = [
        Self::Letter,
        Self::Legal,
        Self::Executive,
        Self::A4,
        Self::A5,
        Self::B5Jis,
        Self::Envelope10,
        Self::EnvelopeDl,
        Self::EnvelopeC5,
        Self::EnvelopeB5,
        Self::EnvelopeMonarch,
    ];

    /// Name as listed.
    pub fn label(self) -> &'static str {
        match self {
            Self::Letter => "Letter",
            Self::Legal => "Legal",
            Self::Executive => "Executive",
            Self::A4 => "A4",
            Self::A5 => "A5",
            Self::B5Jis => "B5 (JIS)",
            Self::Envelope10 => "Envelope #10",
            Self::EnvelopeDl => "Envelope DL",
            Self::EnvelopeC5 => "Envelope C5",
            Self::EnvelopeB5 => "Envelope B5",
            Self::EnvelopeMonarch => "Envelope Monarch",
        }
    }

    /// Portrait width and height in inches.
    pub fn inches(self) -> (f32, f32) {
        match self {
            Self::Letter => (8.5, 11.0),
            Self::Legal => (8.5, 14.0),
            Self::Executive => (7.25, 10.5),
            Self::A4 => (8.27, 11.69),
            Self::A5 => (5.83, 8.27),
            Self::B5Jis => (7.17, 10.12),
            Self::Envelope10 => (4.12, 9.5),
            Self::EnvelopeDl => (4.33, 8.66),
            Self::EnvelopeC5 => (6.38, 9.02),
            Self::EnvelopeB5 => (6.93, 9.84),
            Self::EnvelopeMonarch => (3.87, 7.5),
        }
    }

    /// Exact portrait size in twips where Word uses a specific value.
    pub fn twips(self) -> (i32, i32) {
        match self {
            Self::Letter => (12240, 15840),
            Self::A4 => (11906, 16838),
            other => {
                let (w, h) = other.inches();
                ((w * 1440.0).round() as i32, (h * 1440.0).round() as i32)
            }
        }
    }

    /// `Letter 8.5" x 11"` as in the gallery's second line.
    pub fn dimensions_label(self) -> String {
        let (w, h) = self.inches();
        format!("{}\" x {}\"", trim_float(w), trim_float(h))
    }
}

fn trim_float(v: f32) -> String {
    let mut s = format!("{v:.2}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    s
}

/// Layout > Columns presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColumnPreset {
    One,
    Two,
    Three,
    /// Narrow left column.
    Left,
    /// Narrow right column.
    Right,
}

/// Page Setup "Apply to".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ApplyTo {
    #[default]
    WholeDocument,
    ThisSection,
    ThisPointForward,
}

/// Page Setup "Vertical alignment".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VerticalAlignment {
    #[default]
    Top,
    Center,
    Justified,
    Bottom,
}

/// Page Setup dialog result (all lengths in points).
#[derive(Clone, Debug, PartialEq)]
pub struct PageSetupSettings {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
    pub gutter: f32,
    pub mirror_margins: bool,
    pub orientation: Orientation,
    pub paper_width: f32,
    pub paper_height: f32,
    pub section_start: SectionStart,
    pub different_odd_even: bool,
    pub different_first_page: bool,
    pub header_distance: f32,
    pub footer_distance: f32,
    pub vertical_alignment: VerticalAlignment,
    pub apply_to: ApplyTo,
}

impl Default for PageSetupSettings {
    fn default() -> Self {
        Self {
            top: 72.0,
            bottom: 72.0,
            left: 72.0,
            right: 72.0,
            gutter: 0.0,
            mirror_margins: false,
            orientation: Orientation::Portrait,
            paper_width: 612.0,
            paper_height: 792.0,
            section_start: SectionStart::NextPage,
            different_odd_even: false,
            different_first_page: false,
            header_distance: 36.0,
            footer_distance: 36.0,
            vertical_alignment: VerticalAlignment::Top,
            apply_to: ApplyTo::WholeDocument,
        }
    }
}

/// Backstage Print "Print All Pages" choices.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum PrintRange {
    #[default]
    All,
    Selection,
    CurrentPage,
    /// The Pages box ("1-3, 5, p1s2").
    Custom(String),
}

/// Backstage Print sides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PrintSides {
    #[default]
    OneSided,
    /// Flip on long edge.
    BothSidesLongEdge,
    /// Flip on short edge.
    BothSidesShortEdge,
}

/// Backstage Print settings sent with [`AppCommand::PrintDocument`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PrintSettings {
    /// CUPS destination; `None` for the default printer.
    pub printer: Option<String>,
    pub copies: u32,
    pub range: PrintRange,
    pub sides: PrintSides,
    pub collated: bool,
    pub orientation: Orientation,
    /// 1, 2, 4, 6, 8 or 16.
    pub pages_per_sheet: u8,
}

impl Default for PrintSettings {
    fn default() -> Self {
        Self {
            printer: None,
            copies: 1,
            range: PrintRange::All,
            sides: PrintSides::OneSided,
            collated: true,
            orientation: Orientation::Portrait,
            pages_per_sheet: 1,
        }
    }
}

/// Export > Create PDF options.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PdfOptions {
    pub range: PrintRange,
    pub bookmarks_from_headings: bool,
    pub document_properties: bool,
    pub structure_tags: bool,
    /// "Optimize for: Minimum size".
    pub minimum_size: bool,
    pub open_after_publishing: bool,
}

impl Default for PdfOptions {
    fn default() -> Self {
        Self {
            range: PrintRange::All,
            bookmarks_from_headings: true,
            document_properties: true,
            structure_tags: true,
            minimum_size: false,
            open_after_publishing: false,
        }
    }
}

/// File formats offered by Save As.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SaveFormat {
    #[default]
    Docx,
    Dotx,
    Txt,
    Pdf,
}

impl SaveFormat {
    /// Save As type list order.
    pub const ALL: [SaveFormat; 4] = [Self::Docx, Self::Dotx, Self::Pdf, Self::Txt];

    /// File extension without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Docx => "docx",
            Self::Dotx => "dotx",
            Self::Txt => "txt",
            Self::Pdf => "pdf",
        }
    }

    /// Type list label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Docx => "Word Document (*.docx)",
            Self::Dotx => "Word Template (*.dotx)",
            Self::Txt => "Plain Text (*.txt)",
            Self::Pdf => "PDF (*.pdf)",
        }
    }

    /// Filter name for the file chooser.
    pub fn filter_name(self) -> &'static str {
        match self {
            Self::Docx => "Word Document",
            Self::Dotx => "Word Template",
            Self::Txt => "Plain Text",
            Self::Pdf => "PDF",
        }
    }

    /// The format implied by a path's extension. A macro-enabled name (.docm, .dotm) is
    /// a Word document or template; the name keeps its package macro-enabled on save.
    pub fn from_path(path: &std::path::Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "docm" => Some(Self::Docx),
            "dotm" => Some(Self::Dotx),
            _ => Self::ALL.into_iter().find(|f| f.extension() == ext),
        }
    }

    /// The extension Save As proposes in this format for a document whose file is
    /// `current`: a macro-enabled document keeps a macro-enabled type (.docm, .dotm),
    /// as Word's default Save As type for it is.
    pub fn save_as_extension(self, current: Option<&std::path::Path>) -> &'static str {
        let macro_enabled = current
            .and_then(|p| p.extension())
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("docm") || e.eq_ignore_ascii_case("dotm"));
        match (self, macro_enabled) {
            (Self::Docx, true) => "docm",
            (Self::Dotx, true) => "dotm",
            _ => self.extension(),
        }
    }
}

/// File > New tiles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TemplateKind {
    #[default]
    Blank,
    /// "Single spaced (blank)": Normal with after=0, line=240.
    SingleSpaced,
}

impl TemplateKind {
    /// The `--template` name.
    pub fn cli_name(self) -> &'static str {
        match self {
            Self::Blank => "blank",
            Self::SingleSpaced => "single-spaced",
        }
    }

    /// Parse a `--template` name.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "blank" | "normal" => Some(Self::Blank),
            "single-spaced" | "singlespaced" | "single" => Some(Self::SingleSpaced),
            _ => None,
        }
    }

    /// Tile caption.
    pub fn label(self) -> &'static str {
        match self {
            Self::Blank => "Blank document",
            Self::SingleSpaced => "Single spaced (blank)",
        }
    }
}

/// Backstage pages (File tab).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackstagePage {
    #[default]
    Home,
    New,
    Open,
    Info,
    SaveAs,
    Print,
    Export,
    Account,
}

impl BackstagePage {
    /// Rail label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::New => "New",
            Self::Open => "Open",
            Self::Info => "Info",
            Self::SaveAs => "Save As",
            Self::Print => "Print",
            Self::Export => "Export",
            Self::Account => "Account",
        }
    }

    /// Parse a CLI name (`home`, `saveas`, `save-as` ...).
    pub fn parse(s: &str) -> Option<Self> {
        Some(
            match s.to_ascii_lowercase().replace(['-', '_', ' '], "").as_str() {
                "home" => Self::Home,
                "new" => Self::New,
                "open" => Self::Open,
                "info" => Self::Info,
                "saveas" => Self::SaveAs,
                "print" => Self::Print,
                "export" => Self::Export,
                "account" => Self::Account,
                _ => return None,
            },
        )
    }
}

/// View > Views.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ViewMode {
    #[default]
    PrintLayout,
    ReadMode,
    WebLayout,
    Outline,
    Draft,
}

impl ViewMode {
    /// Button label.
    pub fn label(self) -> &'static str {
        match self {
            Self::PrintLayout => "Print Layout",
            Self::ReadMode => "Read Mode",
            Self::WebLayout => "Web Layout",
            Self::Outline => "Outline",
            Self::Draft => "Draft",
        }
    }
}

/// Zoom requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ZoomCommand {
    /// +10% (Ctrl+Plus, status bar +).
    In,
    /// −10% (Ctrl+Minus, status bar −).
    Out,
    /// An exact percentage, clamped to 10..=500.
    Percent(u16),
    OnePage,
    MultiplePages,
    PageWidth,
    TextWidth,
}

/// Review > Display for Review.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MarkupView {
    #[default]
    SimpleMarkup,
    AllMarkup,
    NoMarkup,
    Original,
}

impl MarkupView {
    /// Every view in menu order.
    pub const ALL: [MarkupView; 4] = [
        Self::SimpleMarkup,
        Self::AllMarkup,
        Self::NoMarkup,
        Self::Original,
    ];

    /// Label.
    pub fn label(self) -> &'static str {
        match self {
            Self::SimpleMarkup => "Simple Markup",
            Self::AllMarkup => "All Markup",
            Self::NoMarkup => "No Markup",
            Self::Original => "Original",
        }
    }
}

/// Review > Accept / Reject scopes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChangeScope {
    /// "Accept and Move to Next" / "Reject and Move to Next".
    AndMoveToNext,
    This,
    AllShown,
    All,
    /// "Accept All Changes and Stop Tracking".
    AllAndStopTracking,
}

/// Tab-row Editing mode drop-down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EditingMode {
    #[default]
    Editing,
    /// Edits are tracked.
    Reviewing,
    /// Read-only.
    Viewing,
}

impl EditingMode {
    /// Every mode in menu order.
    pub const ALL: [EditingMode; 3] = [Self::Editing, Self::Reviewing, Self::Viewing];

    /// Label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Editing => "Editing",
            Self::Reviewing => "Reviewing",
            Self::Viewing => "Viewing",
        }
    }

    /// One-line description in the menu.
    pub fn description(self) -> &'static str {
        match self {
            Self::Editing => "Edit document directly",
            Self::Reviewing => "Edits become suggestions",
            Self::Viewing => "Read or print final document",
        }
    }
}

/// Ribbon Display Options.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RibbonMode {
    #[default]
    AlwaysShow,
    TabsOnly,
}

/// References > Table of Contents gallery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TocStyle {
    /// "Automatic Table 1" (titled "Contents").
    Automatic1,
    /// "Automatic Table 2" (titled "Table of Contents").
    Automatic2,
    Manual,
}

/// Page number alignment inside the header or footer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageNumberAlign {
    Left,
    Center,
    Right,
}

/// Where Insert > Page Number puts the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageNumberPosition {
    TopOfPage,
    BottomOfPage,
    CurrentPosition,
}

/// Page Number gallery entries: "Plain Number 1/2/3" and "Page X of Y" variants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PageNumberPlacement {
    pub position: PageNumberPosition,
    pub align: PageNumberAlign,
    /// "Page X of Y, Bold Numbers" instead of a plain number.
    pub page_x_of_y: bool,
}

/// Built-in header/footer gallery entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeaderFooterPreset {
    Blank,
    BlankThreeColumns,
}

/// Header or footer, for header/footer navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeaderFooterPart {
    Header,
    Footer,
}

/// Table Layout > Select.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TableSelectKind {
    Cell,
    Column,
    Row,
    Table,
}

/// Table Layout > Delete.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TableDeleteKind {
    Cells,
    Columns,
    Rows,
    Table,
}

/// Table Layout > AutoFit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AutoFitKind {
    Contents,
    Window,
    FixedColumnWidth,
}

/// Vertical part of the 3×3 cell alignment grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CellVertical {
    Top,
    Center,
    Bottom,
}

/// Table Design > Table Style Options check boxes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TableStyleOption {
    HeaderRow,
    TotalRow,
    BandedRows,
    FirstColumn,
    LastColumn,
    BandedColumns,
}

/// Every command.
#[derive(Clone, Debug, PartialEq)]
pub enum AppCommand {
    // ----- File and application --------------------------------------------------------
    /// Ctrl+N: a new window with a blank document (a new process).
    NewDocument,
    /// File > New tile.
    NewFromTemplate(TemplateKind),
    /// File > New > a personal template (.dotx/.docx): a new document based on it.
    NewFromTemplateFile(PathBuf),
    /// Open a Backstage page (File tab, Ctrl+O, Ctrl+P ...).
    ShowBackstage(BackstagePage),
    /// Leave Backstage (back arrow, Esc).
    CloseBackstage,
    /// Browse for a file to open (Ctrl+F12).
    OpenFileDialog,
    /// Open a file (Recent list, command line, Browse result).
    OpenPath(PathBuf),
    /// Save (Save As when the document has no file yet).
    Save,
    /// The Save As file chooser (F12).
    SaveAs,
    /// Save As with a chosen type.
    SaveAsFormat(SaveFormat),
    /// Write the document to `path` (the result of the Save As flow; host-level).
    SaveTo {
        path: PathBuf,
        format: SaveFormat,
    },
    /// Export > Create PDF (asks for a file name).
    ExportPdf,
    /// Write a PDF to `path` (host-level).
    ExportPdfTo {
        path: PathBuf,
        options: PdfOptions,
    },
    /// Backstage Print page (Ctrl+P).
    Print,
    /// Print with the given settings (host-level).
    PrintDocument(PrintSettings),
    /// Close the document (Ctrl+W); closes this window after the save prompt.
    CloseDocument,
    /// Word Options dialog.
    Options,
    /// Title bar AutoSave switch.
    ToggleAutoSave,
    /// Title flyout: rename the document's file.
    RenameDocument,
    /// Help (F1).
    Help,
    /// Help > Keyboard Shortcuts.
    KeyboardShortcuts,
    /// Help > Feedback.
    Feedback,
    /// About Axentra Word.
    About,
    /// Office Theme.
    SetTheme(crate::settings::ThemeMode),

    // ----- Undo ------------------------------------------------------------------------
    Undo,
    /// Undo the `n` most recent actions (Undo history drop-down).
    UndoMany(usize),
    /// Redo, or Repeat when there is nothing to redo (Ctrl+Y).
    Redo,
    /// Repeat the last action (F4).
    Repeat,

    // ----- Clipboard -------------------------------------------------------------------
    Cut,
    Copy,
    /// Paste. `text` is the clipboard text when the request came with an `Event::Paste`;
    /// `None` means the host reads the clipboard itself (button, Shift+Insert, image paste).
    Paste {
        mode: PasteMode,
        text: Option<String>,
    },
    /// Paste Special… dialog.
    PasteSpecial,
    /// Clipboard pane (Clipboard group launcher).
    ClipboardPane,
    /// Format Painter: single click applies once, double click is sticky.
    FormatPainter {
        sticky: bool,
    },
    /// Ctrl+Alt+C.
    CopyFormat,
    /// Ctrl+Alt+V.
    PasteFormat,

    // ----- Font ------------------------------------------------------------------------
    SetFont(String),
    SetFontSize(f32),
    /// Next size in the font size list (Ctrl+Shift+>).
    GrowFont,
    /// Previous size in the font size list (Ctrl+Shift+<).
    ShrinkFont,
    /// +1 pt (Ctrl+]).
    GrowFontOnePoint,
    /// −1 pt (Ctrl+[).
    ShrinkFontOnePoint,
    ChangeCase(CaseChange),
    /// Shift+F3.
    CycleCase,
    /// Clear All Formatting (Home > Font).
    ClearFormatting,
    /// Remove direct character formatting (Ctrl+Space).
    ClearCharacterFormatting,
    Bold,
    Italic,
    /// Toggle single underline (Ctrl+U, button face).
    Underline,
    /// Underline drop-down styles.
    SetUnderline(UnderlineStyle),
    UnderlineColor(ColorChoice),
    /// Ctrl+Shift+W.
    WordUnderline,
    /// Ctrl+Shift+D.
    DoubleUnderline,
    Strikethrough,
    DoubleStrikethrough,
    Subscript,
    Superscript,
    SmallCaps,
    AllCaps,
    Hidden,
    TextEffect(TextEffect),
    /// Text Highlight Color; `Highlight::None` is "No Color".
    Highlight(Highlight),
    FontColor(ColorChoice),
    /// Font dialog (Ctrl+D, Font group launcher).
    FontDialog,
    /// Move focus to the Font box (Ctrl+Shift+F in Word for the web).
    FocusFontName,
    /// Move focus to the Font Size box (Ctrl+Shift+P).
    FocusFontSize,
    /// Font dialog result.
    ApplyFont(FontSettings),
    /// "More Colors…" for font colour, shading or underline.
    MoreColors,

    // ----- Paragraph -------------------------------------------------------------------
    Bullets(BulletChoice),
    Numbering(NumberingChoice),
    Multilevel(MultilevelChoice),
    /// Change List Level ▸ (0 = level 1).
    ChangeListLevel(u8),
    /// Define New Bullet… / Number Format… / Multilevel List….
    DefineList,
    SetNumberingValue,
    RestartNumbering,
    ContinueNumbering,
    DecreaseIndent,
    IncreaseIndent,
    /// Ctrl+T.
    HangingIndent,
    /// Ctrl+Shift+T.
    RemoveHangingIndent,
    /// Home > Sort (Sort Text dialog).
    Sort,
    /// Show/Hide ¶ (Ctrl+Shift+8).
    ShowMarks,
    Align(Justify),
    /// Line spacing as a multiple of single (1.0, 1.15, 1.5, 2.0, 2.5, 3.0).
    LineSpacing(f32),
    /// "Line Spacing Options…" (opens the Paragraph dialog).
    LineSpacingOptions,
    /// Toggle 12 pt before ("Add/Remove Space Before Paragraph").
    ToggleSpaceBefore,
    /// Toggle the space after ("Add/Remove Space After Paragraph").
    ToggleSpaceAfter,
    /// Paragraph shading; `ColorChoice::NoColor` removes it.
    Shading(ColorChoice),
    Borders(BorderChoice),
    /// Borders and Shading… dialog.
    BordersAndShading,
    /// Paragraph dialog (launcher).
    ParagraphDialog,
    /// Paragraph dialog result.
    ApplyParagraph(ParagraphSettings),
    /// Remove direct paragraph formatting (Ctrl+Q).
    ResetParagraph,
    /// Layout > Indent Left (points).
    SetIndentLeft(f32),
    /// Layout > Indent Right (points).
    SetIndentRight(f32),
    /// Layout > Spacing Before (points).
    SetSpaceBefore(f32),
    /// Layout > Spacing After (points).
    SetSpaceAfter(f32),
    /// Alt+Shift+Left.
    Promote,
    /// Alt+Shift+Right.
    Demote,
    /// Alt+Shift+Up.
    MoveParagraphUp,
    /// Alt+Shift+Down.
    MoveParagraphDown,

    // ----- Styles ----------------------------------------------------------------------
    /// Apply a style by its id ("Normal", "Heading1" ...).
    ApplyStyle(String),
    /// Styles pane (Ctrl+Alt+Shift+S, Styles launcher).
    StylesPane,
    /// Apply Styles pane (Ctrl+Shift+S).
    ApplyStylesPane,
    /// Create a Style.
    CreateStyle,
    /// Modify… on a gallery style.
    ModifyStyle(String),
    /// "Update <style> to Match Selection".
    UpdateStyleToMatch(String),

    // ----- Editing ---------------------------------------------------------------------
    /// Navigation pane search (Ctrl+F).
    Find,
    /// Advanced Find… (Find and Replace, Find tab).
    AdvancedFind,
    /// Find and Replace, Replace tab (Ctrl+H).
    Replace,
    /// Find and Replace, Go To tab (Ctrl+G, F5).
    GoTo,
    /// Repeat the last find (Shift+F4) / ▼ in the Navigation pane.
    FindNext,
    /// ▲ in the Navigation pane.
    FindPrevious,
    /// Find Next with explicit options (dialog).
    FindWith(FindQuery),
    /// Navigation pane incremental search (highlight all matches).
    SearchDocument(FindQuery),
    /// Clear search highlights.
    ClearSearch,
    ReplaceOne(ReplaceQuery),
    /// Replace All from Find and Replace: the whole document, or only the selection the
    /// user made (then Word asks whether to search the remainder of the document).
    ReplaceAll(ReplaceQuery),
    /// Yes to "Do you want to search the remainder of the document?": the same Replace
    /// All over the rest of the document. Replace All itself always starts over with the
    /// selection, so after No the next Replace All asks again (Word).
    ReplaceRemainder(ReplaceQuery),
    GoToTarget(GoToTarget),
    /// Navigation pane heading click (index into `DocumentHost::outline`).
    GoToHeading(usize),
    /// Navigation pane Results click (index into `DocumentHost::search_results`).
    GoToSearchResult(usize),
    /// Shift+F5: previous edit location.
    GoBack,
    SelectAll,
    SelectObjects,
    SelectSimilarFormatting,

    // ----- Insert ----------------------------------------------------------------------
    InsertBlankPage,
    /// Ctrl+Enter, Insert > Page Break, Layout > Breaks > Page.
    InsertPageBreak,
    /// Ctrl+Shift+Enter, Layout > Breaks > Column.
    InsertColumnBreak,
    /// Shift+Enter.
    InsertLineBreak,
    /// Layout > Breaks > Text Wrapping.
    InsertTextWrappingBreak,
    /// Layout > Breaks > Section Breaks.
    InsertSectionBreak(SectionStart),
    /// Grid picker or Insert Table dialog result.
    InsertTable {
        rows: u16,
        cols: u16,
    },
    /// Insert Table… dialog.
    InsertTableDialog,
    /// Convert Text to Table….
    ConvertTextToTable,
    /// Insert > Pictures > This Device… (asks for a file).
    InsertPicture,
    /// Insert the picture at `path` (host-level).
    InsertPictureFile(PathBuf),
    /// Insert > Link (Ctrl+K): the Insert Hyperlink dialog.
    InsertLink,
    /// Insert Hyperlink dialog result.
    ApplyHyperlink(HyperlinkSpec),
    RemoveLink,
    OpenLink,
    InsertBookmark,
    /// Insert > Comment, Review > New Comment (Ctrl+Alt+M).
    NewComment,
    InsertHeader(HeaderFooterPreset),
    InsertFooter(HeaderFooterPreset),
    /// Edit Header (double-click the header area).
    EditHeader,
    EditFooter,
    RemoveHeader,
    RemoveFooter,
    InsertPageNumber(PageNumberPlacement),
    FormatPageNumbers,
    RemovePageNumbers,
    InsertTextBox,
    /// Date & Time… dialog.
    InsertDateTime,
    InsertField(FieldInsert),
    /// F9.
    UpdateFields,
    /// Shift+F9.
    ToggleFieldCodes,
    /// Alt+F9.
    ToggleAllFieldCodes,
    /// Insert one character (Symbol gallery, special-character shortcuts).
    InsertSymbol(char),
    /// More Symbols… dialog.
    SymbolDialog,
    /// Alt+X: toggle hex code and character.
    ToggleUnicode,

    // ----- Layout ----------------------------------------------------------------------
    Margins(MarginPreset),
    /// Custom Margins… (Page Setup dialog, Margins tab).
    CustomMargins,
    Orientation(Orientation),
    PageSize(PaperSize),
    /// More Paper Sizes… (Page Setup dialog, Paper tab).
    MorePaperSizes,
    Columns(ColumnPreset),
    /// More Columns… dialog.
    MoreColumns,
    /// Page Setup dialog (launcher).
    PageSetupDialog,
    /// Page Setup dialog result.
    ApplyPageSetup(PageSetupSettings),

    // ----- References ------------------------------------------------------------------
    InsertTableOfContents(TocStyle),
    UpdateTableOfContents,
    RemoveTableOfContents,
    /// Ctrl+Alt+F.
    InsertFootnote,
    /// Ctrl+Alt+D.
    InsertEndnote,
    NextFootnote,
    PreviousFootnote,
    NextEndnote,
    PreviousEndnote,
    ShowNotes,

    // ----- Review ----------------------------------------------------------------------
    /// Spelling & Grammar / Editor pane (F7).
    Spelling,
    /// Shift+F7.
    Thesaurus,
    /// Word Count dialog.
    WordCount,
    /// Language dialog (Set Proofing Language…).
    LanguageDialog,
    /// Set the proofing language of the selection (dictionary name, e.g. `en_US`).
    SetProofingLanguage(String),
    DeleteComment,
    DeleteAllComments,
    PreviousComment,
    NextComment,
    ShowComments,
    /// Ctrl+Shift+E.
    TrackChanges,
    DisplayForReview(MarkupView),
    AcceptChange(ChangeScope),
    RejectChange(ChangeScope),
    PreviousChange,
    NextChange,

    // ----- View ------------------------------------------------------------------------
    SetView(ViewMode),
    /// Focus mode.
    Focus,
    ToggleRuler,
    /// View > Gridlines: Word's drawing grid (not drawn yet, so hidden).
    ToggleGridlines,
    /// Table Layout > View Gridlines (and Borders > View Gridlines): dashed lines on
    /// the table cell edges that have no border; screen only.
    ToggleTableGridlines,
    ToggleNavigationPane,
    Zoom(ZoomCommand),
    /// Zoom dialog (status bar percentage, View > Zoom).
    ZoomDialog,
    /// View > New Window (another window on the same file; a new process).
    NewWindow,

    // ----- Shell -----------------------------------------------------------------------
    /// Collapse or expand the ribbon (Ctrl+F1, ribbon chevron).
    ToggleRibbon,
    SetRibbonMode(RibbonMode),
    /// Focus the title-bar Search box (Alt+Q).
    FocusSearch,
    /// Esc: leave Backstage, close menus, cancel Format Painter or header editing.
    Escape,
    /// Shift+F10 / Menu key.
    ContextMenu,
    /// F6 / Shift+F6: cycle focus between document, panes, status bar and ribbon.
    CycleFocus {
        reverse: bool,
    },
    SetEditingMode(EditingMode),

    // ----- Table Design / Table Layout (contextual) ------------------------------------
    TableSelect(TableSelectKind),
    TableProperties,
    InsertRowAbove,
    InsertRowBelow,
    InsertColumnLeft,
    InsertColumnRight,
    TableDelete(TableDeleteKind),
    MergeCells,
    SplitTable,
    AutoFit(AutoFitKind),
    DistributeRows,
    DistributeColumns,
    /// Cell alignment grid (vertical × horizontal).
    CellAlignment {
        vertical: CellVertical,
        horizontal: Justify,
    },
    RepeatHeaderRows,
    SortTable,
    ToggleTableStyleOption(TableStyleOption),
    ApplyTableStyle(String),
    TableShading(ColorChoice),
    TableBorders(BorderChoice),
    /// Table Layout > Height (points).
    SetRowHeight(f32),
    /// Table Layout > Width (points).
    SetColumnWidth(f32),

    // ----- Header & Footer (contextual) ------------------------------------------------
    CloseHeaderFooter,
    GoToHeader,
    GoToFooter,
    PreviousHeaderFooter,
    NextHeaderFooter,
    LinkToPrevious,
    DifferentFirstPage,
    DifferentOddEvenPages,
    ShowDocumentText,
    /// Header from Top (points).
    SetHeaderDistance(f32),
    /// Footer from Bottom (points).
    SetFooterDistance(f32),
    InsertAlignmentTab,

    // ----- Picture Format (contextual) -------------------------------------------------
    PictureAltText,
    ResetPicture,
    CropPicture,
    /// Picture height (points), keeping the aspect ratio when locked.
    SetPictureHeight(f32),
    /// Picture width (points).
    SetPictureWidth(f32),

    // ----- Host-level answers -----------------------------------------------------------
    /// The answer to the File Conversion question ([`crate::host::SaveCheck::TextEncoding`])
    /// for the save that follows: `keep` the text file's encoding (characters it can't
    /// hold are saved as "?"), or save it as Unicode (UTF-8).
    TextFileEncoding {
        keep: bool,
    },
}

impl AppCommand {
    /// A short name for the command (Search results, undo labels, logs).
    pub fn title(&self) -> String {
        use AppCommand as C;
        let s: &str = match self {
            C::NewDocument => "New Document",
            C::NewFromTemplate(t) => t.label(),
            C::NewFromTemplateFile(_) => "New from Template",
            C::ShowBackstage(p) => return format!("File > {}", p.label()),
            C::CloseBackstage => "Back",
            C::OpenFileDialog => "Open",
            C::OpenPath(p) => return format!("Open {}", p.display()),
            C::Save => "Save",
            C::SaveAs | C::SaveAsFormat(_) | C::SaveTo { .. } => "Save As",
            C::ExportPdf | C::ExportPdfTo { .. } => "Create PDF",
            C::Print | C::PrintDocument(_) => "Print",
            C::CloseDocument => "Close",
            C::Options => "Options",
            C::ToggleAutoSave => "AutoSave",
            C::RenameDocument => "Rename",
            C::Help => "Help",
            C::KeyboardShortcuts => "Keyboard Shortcuts",
            C::Feedback => "Feedback",
            C::About => "About Axentra Word",
            C::SetTheme(_) => "Office Theme",
            C::Undo | C::UndoMany(_) => "Undo",
            C::Redo => "Redo",
            C::Repeat => "Repeat",
            C::Cut => "Cut",
            C::Copy => "Copy",
            C::Paste {
                mode: PasteMode::TextOnly,
                ..
            } => "Keep Text Only",
            C::Paste {
                mode: PasteMode::MergeFormatting,
                ..
            } => "Merge Formatting",
            C::Paste {
                mode: PasteMode::Picture,
                ..
            } => "Paste as Picture",
            C::Paste { .. } => "Paste",
            C::PasteSpecial => "Paste Special",
            C::ClipboardPane => "Clipboard",
            C::FormatPainter { .. } => "Format Painter",
            C::CopyFormat => "Copy Formatting",
            C::PasteFormat => "Paste Formatting",
            C::SetFont(_) => "Font",
            C::SetFontSize(_) => "Font Size",
            C::GrowFont | C::GrowFontOnePoint => "Increase Font Size",
            C::ShrinkFont | C::ShrinkFontOnePoint => "Decrease Font Size",
            C::ChangeCase(_) | C::CycleCase => "Change Case",
            C::ClearFormatting => "Clear All Formatting",
            C::ClearCharacterFormatting => "Reset Character Formatting",
            C::Bold => "Bold",
            C::Italic => "Italic",
            C::Underline | C::SetUnderline(_) | C::WordUnderline | C::DoubleUnderline => {
                "Underline"
            }
            C::UnderlineColor(_) => "Underline Color",
            C::Strikethrough => "Strikethrough",
            C::DoubleStrikethrough => "Double Strikethrough",
            C::Subscript => "Subscript",
            C::Superscript => "Superscript",
            C::SmallCaps => "Small Caps",
            C::AllCaps => "All Caps",
            C::Hidden => "Hidden",
            C::TextEffect(_) => "Text Effects",
            C::Highlight(_) => "Text Highlight Color",
            C::FontColor(_) => "Font Color",
            C::FontDialog | C::ApplyFont(_) | C::FocusFontName => "Font",
            C::FocusFontSize => "Font Size",
            C::MoreColors => "More Colors",
            C::Bullets(_) => "Bullets",
            C::Numbering(_) => "Numbering",
            C::Multilevel(_) => "Multilevel List",
            C::ChangeListLevel(_) => "Change List Level",
            C::DefineList => "Define New List",
            C::SetNumberingValue => "Set Numbering Value",
            C::RestartNumbering => "Restart at 1",
            C::ContinueNumbering => "Continue Numbering",
            C::DecreaseIndent => "Decrease Indent",
            C::IncreaseIndent => "Increase Indent",
            C::HangingIndent => "Hanging Indent",
            C::RemoveHangingIndent => "Remove Hanging Indent",
            C::Sort => "Sort",
            C::ShowMarks => "Show/Hide ¶",
            C::Align(Justify::Center) => "Center",
            C::Align(Justify::Right) => "Align Right",
            C::Align(Justify::Both | Justify::Distribute) => "Justify",
            C::Align(_) => "Align Left",
            C::LineSpacing(_) | C::LineSpacingOptions => "Line and Paragraph Spacing",
            C::ToggleSpaceBefore => "Space Before Paragraph",
            C::ToggleSpaceAfter => "Space After Paragraph",
            C::Shading(_) => "Shading",
            C::Borders(_) => "Borders",
            C::BordersAndShading => "Borders and Shading",
            C::ParagraphDialog | C::ApplyParagraph(_) => "Paragraph",
            C::ResetParagraph => "Reset Paragraph Formatting",
            C::SetIndentLeft(_) => "Indent Left",
            C::SetIndentRight(_) => "Indent Right",
            C::SetSpaceBefore(_) => "Spacing Before",
            C::SetSpaceAfter(_) => "Spacing After",
            C::Promote => "Promote",
            C::Demote => "Demote",
            C::MoveParagraphUp => "Move Up",
            C::MoveParagraphDown => "Move Down",
            C::ApplyStyle(id) => return format!("Style {id}"),
            C::StylesPane => "Styles",
            C::ApplyStylesPane => "Apply Styles",
            C::CreateStyle => "Create a Style",
            C::ModifyStyle(_) => "Modify Style",
            C::UpdateStyleToMatch(_) => "Update Style to Match Selection",
            C::Find | C::SearchDocument(_) => "Find",
            C::AdvancedFind | C::FindWith(_) => "Advanced Find",
            C::Replace | C::ReplaceOne(_) | C::ReplaceAll(_) | C::ReplaceRemainder(_) => "Replace",
            C::GoTo | C::GoToTarget(_) => "Go To",
            C::FindNext => "Find Next",
            C::FindPrevious => "Find Previous",
            C::ClearSearch => "Clear Search",
            C::GoToHeading(_) => "Go to Heading",
            C::GoToSearchResult(_) => "Go to Result",
            C::GoBack => "Go Back",
            C::SelectAll => "Select All",
            C::SelectObjects => "Select Objects",
            C::SelectSimilarFormatting => "Select All Text With Similar Formatting",
            C::InsertBlankPage => "Blank Page",
            C::InsertPageBreak => "Page Break",
            C::InsertColumnBreak => "Column Break",
            C::InsertLineBreak => "Line Break",
            C::InsertTextWrappingBreak => "Text Wrapping Break",
            C::InsertSectionBreak(_) => "Section Break",
            C::InsertTable { .. } | C::InsertTableDialog => "Insert Table",
            C::ConvertTextToTable => "Convert Text to Table",
            C::InsertPicture | C::InsertPictureFile(_) => "Pictures",
            C::InsertLink | C::ApplyHyperlink(_) => "Link",
            C::RemoveLink => "Remove Link",
            C::OpenLink => "Open Link",
            C::InsertBookmark => "Bookmark",
            C::NewComment => "New Comment",
            C::InsertHeader(_) | C::EditHeader => "Header",
            C::InsertFooter(_) | C::EditFooter => "Footer",
            C::RemoveHeader => "Remove Header",
            C::RemoveFooter => "Remove Footer",
            C::InsertPageNumber(_) => "Page Number",
            C::FormatPageNumbers => "Format Page Numbers",
            C::RemovePageNumbers => "Remove Page Numbers",
            C::InsertTextBox => "Text Box",
            C::InsertDateTime => "Date & Time",
            C::InsertField(_) => "Insert Field",
            C::UpdateFields => "Update Field",
            C::ToggleFieldCodes | C::ToggleAllFieldCodes => "Toggle Field Codes",
            C::InsertSymbol(_) | C::SymbolDialog => "Symbol",
            C::ToggleUnicode => "Toggle Unicode",
            C::Margins(_) | C::CustomMargins => "Margins",
            C::Orientation(_) => "Orientation",
            C::PageSize(_) | C::MorePaperSizes => "Size",
            C::Columns(_) | C::MoreColumns => "Columns",
            C::PageSetupDialog | C::ApplyPageSetup(_) => "Page Setup",
            C::InsertTableOfContents(_) => "Table of Contents",
            C::UpdateTableOfContents => "Update Table",
            C::RemoveTableOfContents => "Remove Table of Contents",
            C::InsertFootnote => "Insert Footnote",
            C::InsertEndnote => "Insert Endnote",
            C::NextFootnote => "Next Footnote",
            C::PreviousFootnote => "Previous Footnote",
            C::NextEndnote => "Next Endnote",
            C::PreviousEndnote => "Previous Endnote",
            C::ShowNotes => "Show Notes",
            C::Spelling => "Spelling & Grammar",
            C::Thesaurus => "Thesaurus",
            C::WordCount => "Word Count",
            C::LanguageDialog | C::SetProofingLanguage(_) => "Language",
            C::DeleteComment => "Delete Comment",
            C::DeleteAllComments => "Delete All Comments",
            C::PreviousComment => "Previous Comment",
            C::NextComment => "Next Comment",
            C::ShowComments => "Show Comments",
            C::TrackChanges => "Track Changes",
            C::DisplayForReview(_) => "Display for Review",
            C::AcceptChange(_) => "Accept",
            C::RejectChange(_) => "Reject",
            C::PreviousChange => "Previous Change",
            C::NextChange => "Next Change",
            C::SetView(v) => v.label(),
            C::Focus => "Focus",
            C::ToggleRuler => "Ruler",
            C::ToggleGridlines => "Gridlines",
            C::ToggleTableGridlines => "View Gridlines",
            C::ToggleNavigationPane => "Navigation Pane",
            C::Zoom(ZoomCommand::In) => "Zoom In",
            C::Zoom(ZoomCommand::Out) => "Zoom Out",
            C::Zoom(ZoomCommand::Percent(100)) => "100%",
            C::Zoom(ZoomCommand::OnePage) => "One Page",
            C::Zoom(ZoomCommand::MultiplePages) => "Multiple Pages",
            C::Zoom(ZoomCommand::PageWidth) => "Page Width",
            C::Zoom(_) | C::ZoomDialog => "Zoom",
            C::NewWindow => "New Window",
            C::ToggleRibbon | C::SetRibbonMode(_) => "Ribbon Display Options",
            C::FocusSearch => "Search",
            C::Escape => "Escape",
            C::ContextMenu => "Context Menu",
            C::CycleFocus { reverse: false } => "Next Pane",
            C::CycleFocus { reverse: true } => "Previous Pane",
            C::SetEditingMode(m) => m.label(),
            C::TableSelect(_) => "Select",
            C::TableProperties => "Table Properties",
            C::InsertRowAbove => "Insert Above",
            C::InsertRowBelow => "Insert Below",
            C::InsertColumnLeft => "Insert Left",
            C::InsertColumnRight => "Insert Right",
            C::TableDelete(_) => "Delete",
            C::MergeCells => "Merge Cells",
            C::SplitTable => "Split Table",
            C::AutoFit(_) => "AutoFit",
            C::DistributeRows => "Distribute Rows",
            C::DistributeColumns => "Distribute Columns",
            C::CellAlignment { .. } => "Cell Alignment",
            C::RepeatHeaderRows => "Repeat Header Rows",
            C::SortTable => "Sort",
            C::ToggleTableStyleOption(_) => "Table Style Options",
            C::ApplyTableStyle(_) => "Table Styles",
            C::TableShading(_) => "Shading",
            C::TableBorders(_) => "Borders",
            C::SetRowHeight(_) => "Table Row Height",
            C::SetColumnWidth(_) => "Table Column Width",
            C::CloseHeaderFooter => "Close Header and Footer",
            C::GoToHeader => "Go to Header",
            C::GoToFooter => "Go to Footer",
            C::PreviousHeaderFooter => "Previous",
            C::NextHeaderFooter => "Next",
            C::LinkToPrevious => "Link to Previous",
            C::DifferentFirstPage => "Different First Page",
            C::DifferentOddEvenPages => "Different Odd & Even Pages",
            C::ShowDocumentText => "Show Document Text",
            C::SetHeaderDistance(_) => "Header from Top",
            C::SetFooterDistance(_) => "Footer from Bottom",
            C::InsertAlignmentTab => "Insert Alignment Tab",
            C::PictureAltText => "Alt Text",
            C::ResetPicture => "Reset Picture",
            C::CropPicture => "Crop",
            C::SetPictureHeight(_) => "Shape Height",
            C::SetPictureWidth(_) => "Shape Width",
            C::TextFileEncoding { .. } => "File Conversion",
        };
        s.to_owned()
    }

    /// Whether the command changes the document (used by Viewing mode and read-only files
    /// to refuse edits).
    /// Opens a dialog (or a ribbon box) whose only purpose is to change the document:
    /// unavailable while only viewing, like the commands it leads to (Ctrl+K, Ctrl+H,
    /// Insert Table..., Symbol, Custom Margins ... are refused up front, not after OK).
    pub fn opens_editing_dialog(&self) -> bool {
        use AppCommand as C;
        matches!(
            self,
            C::FontDialog
                | C::ParagraphDialog
                | C::PageSetupDialog
                | C::FocusFontName
                | C::FocusFontSize
                | C::ApplyStylesPane
                | C::InsertLink
                | C::Replace
                | C::InsertTableDialog
                | C::InsertPicture
                | C::SymbolDialog
                | C::CustomMargins
                | C::MorePaperSizes
                | C::LineSpacingOptions
        )
    }

    pub fn modifies_document(&self) -> bool {
        use AppCommand as C;
        !matches!(
            self,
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
                | C::Feedback
                | C::About
                | C::SetTheme(_)
                | C::Copy
                | C::CopyFormat
                | C::ClipboardPane
                | C::FontDialog
                | C::FocusFontName
                | C::FocusFontSize
                | C::ParagraphDialog
                | C::PageSetupDialog
                | C::ShowMarks
                | C::StylesPane
                | C::ApplyStylesPane
                | C::Find
                | C::AdvancedFind
                | C::Replace
                | C::GoTo
                | C::FindNext
                | C::FindPrevious
                | C::FindWith(_)
                | C::SearchDocument(_)
                | C::ClearSearch
                | C::GoToTarget(_)
                | C::GoToHeading(_)
                | C::GoToSearchResult(_)
                | C::GoBack
                | C::SelectAll
                | C::SelectObjects
                | C::SelectSimilarFormatting
                | C::OpenLink
                | C::Spelling
                | C::Thesaurus
                | C::WordCount
                | C::LanguageDialog
                | C::PreviousComment
                | C::NextComment
                | C::ShowComments
                | C::DisplayForReview(_)
                | C::PreviousChange
                | C::NextChange
                | C::SetView(_)
                | C::Focus
                | C::ToggleRuler
                | C::ToggleGridlines
                | C::ToggleTableGridlines
                | C::ToggleNavigationPane
                | C::Zoom(_)
                | C::ZoomDialog
                | C::NewWindow
                | C::ToggleRibbon
                | C::SetRibbonMode(_)
                | C::FocusSearch
                | C::Escape
                | C::ContextMenu
                | C::CycleFocus { .. }
                | C::SetEditingMode(_)
                | C::TableSelect(_)
                | C::ShowNotes
                | C::NextFootnote
                | C::PreviousFootnote
                | C::NextEndnote
                | C::PreviousEndnote
                | C::GoToHeader
                | C::GoToFooter
                | C::PreviousHeaderFooter
                | C::NextHeaderFooter
                | C::ShowDocumentText
                | C::CloseHeaderFooter
        )
    }
}
