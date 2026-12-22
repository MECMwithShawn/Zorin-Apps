//! Run, paragraph, section and table properties.
//!
//! Every property is an `Option`: `None` means "not set at this layer" so the same
//! structs describe document defaults, styles and direct formatting. Resolution of the
//! layers lives in `resolve.rs`. Unknown child elements are kept in `extra`.

use crate::color::{ColorRef, Highlight};
use crate::opaque::OpaqueXml;
use crate::units::{HalfPoints, Twips};

// ---------------------------------------------------------------------------
// Run properties (w:rPr)
// ---------------------------------------------------------------------------

/// Theme font slots (`w:asciiTheme` etc., ST_Theme).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThemeFont {
    MajorAscii,
    MajorHAnsi,
    MajorEastAsia,
    MajorBidi,
    MinorAscii,
    MinorHAnsi,
    MinorEastAsia,
    MinorBidi,
}

impl ThemeFont {
    pub fn from_ooxml(s: &str) -> Option<Self> {
        Some(match s {
            "majorAscii" => Self::MajorAscii,
            "majorHAnsi" => Self::MajorHAnsi,
            "majorEastAsia" => Self::MajorEastAsia,
            "majorBidi" => Self::MajorBidi,
            "minorAscii" => Self::MinorAscii,
            "minorHAnsi" => Self::MinorHAnsi,
            "minorEastAsia" => Self::MinorEastAsia,
            "minorBidi" => Self::MinorBidi,
            _ => return None,
        })
    }

    pub fn as_ooxml(self) -> &'static str {
        match self {
            Self::MajorAscii => "majorAscii",
            Self::MajorHAnsi => "majorHAnsi",
            Self::MajorEastAsia => "majorEastAsia",
            Self::MajorBidi => "majorBidi",
            Self::MinorAscii => "minorAscii",
            Self::MinorHAnsi => "minorHAnsi",
            Self::MinorEastAsia => "minorEastAsia",
            Self::MinorBidi => "minorBidi",
        }
    }

    pub fn is_major(self) -> bool {
        matches!(
            self,
            Self::MajorAscii | Self::MajorHAnsi | Self::MajorEastAsia | Self::MajorBidi
        )
    }
}

/// `w:rFonts`. Theme attributes take precedence over the explicit names.
/// Each slot is merged independently during resolution.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct FontSpec {
    pub ascii: Option<String>,
    pub h_ansi: Option<String>,
    pub east_asia: Option<String>,
    pub cs: Option<String>,
    pub ascii_theme: Option<ThemeFont>,
    pub h_ansi_theme: Option<ThemeFont>,
    pub east_asia_theme: Option<ThemeFont>,
    pub cs_theme: Option<ThemeFont>,
    /// `w:hint` (default / eastAsia / cs), kept for round trip.
    pub hint: Option<String>,
}

impl FontSpec {
    /// A spec that sets ascii, hAnsi, eastAsia and cs to one explicit family and clears
    /// theme references — what the font picker applies.
    pub fn family(name: &str) -> Self {
        Self {
            ascii: Some(name.to_owned()),
            h_ansi: Some(name.to_owned()),
            east_asia: Some(name.to_owned()),
            cs: Some(name.to_owned()),
            ..Self::default()
        }
    }
}

/// ST_Underline. `Other` keeps unrecognised values verbatim.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum UnderlineStyle {
    None,
    Single,
    Words,
    Double,
    Thick,
    Dotted,
    DottedHeavy,
    Dash,
    DashedHeavy,
    DashLong,
    DashLongHeavy,
    DotDash,
    DashDotHeavy,
    DotDotDash,
    DashDotDotHeavy,
    Wave,
    WavyHeavy,
    WavyDouble,
    Other(String),
}

impl UnderlineStyle {
    pub fn from_ooxml(s: &str) -> Self {
        match s {
            "none" => Self::None,
            "single" => Self::Single,
            "words" => Self::Words,
            "double" => Self::Double,
            "thick" => Self::Thick,
            "dotted" => Self::Dotted,
            "dottedHeavy" => Self::DottedHeavy,
            "dash" => Self::Dash,
            "dashedHeavy" => Self::DashedHeavy,
            "dashLong" => Self::DashLong,
            "dashLongHeavy" => Self::DashLongHeavy,
            "dotDash" => Self::DotDash,
            "dashDotHeavy" => Self::DashDotHeavy,
            "dotDotDash" => Self::DotDotDash,
            "dashDotDotHeavy" => Self::DashDotDotHeavy,
            "wave" => Self::Wave,
            "wavyHeavy" => Self::WavyHeavy,
            "wavyDouble" => Self::WavyDouble,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn as_ooxml(&self) -> &str {
        match self {
            Self::None => "none",
            Self::Single => "single",
            Self::Words => "words",
            Self::Double => "double",
            Self::Thick => "thick",
            Self::Dotted => "dotted",
            Self::DottedHeavy => "dottedHeavy",
            Self::Dash => "dash",
            Self::DashedHeavy => "dashedHeavy",
            Self::DashLong => "dashLong",
            Self::DashLongHeavy => "dashLongHeavy",
            Self::DotDash => "dotDash",
            Self::DashDotHeavy => "dashDotHeavy",
            Self::DotDotDash => "dotDotDash",
            Self::DashDotDotHeavy => "dashDotDotHeavy",
            Self::Wave => "wave",
            Self::WavyHeavy => "wavyHeavy",
            Self::WavyDouble => "wavyDouble",
            Self::Other(s) => s,
        }
    }
}

/// `w:u`: style plus optional colour.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Underline {
    pub style: UnderlineStyle,
    pub color: Option<ColorRef>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VertAlign {
    Baseline,
    Superscript,
    Subscript,
}

/// `w14:ligatures` (ST_Ligatures). Mapped to OpenType features per research/GAPS.md §2.2.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ligatures {
    None,
    Standard,
    Contextual,
    Historical,
    Discretional,
    StandardContextual,
    StandardHistorical,
    ContextualHistorical,
    StandardDiscretional,
    ContextualDiscretional,
    HistoricalDiscretional,
    StandardContextualHistorical,
    StandardContextualDiscretional,
    StandardHistoricalDiscretional,
    ContextualHistoricalDiscretional,
    All,
}

impl Ligatures {
    pub fn from_ooxml(s: &str) -> Option<Self> {
        Some(match s {
            "none" => Self::None,
            "standard" => Self::Standard,
            "contextual" => Self::Contextual,
            "historical" => Self::Historical,
            "discretional" => Self::Discretional,
            "standardContextual" => Self::StandardContextual,
            "standardHistorical" => Self::StandardHistorical,
            "contextualHistorical" => Self::ContextualHistorical,
            "standardDiscretional" => Self::StandardDiscretional,
            "contextualDiscretional" => Self::ContextualDiscretional,
            "historicalDiscretional" => Self::HistoricalDiscretional,
            "standardContextualHistorical" => Self::StandardContextualHistorical,
            "standardContextualDiscretional" => Self::StandardContextualDiscretional,
            "standardHistoricalDiscretional" => Self::StandardHistoricalDiscretional,
            "contextualHistoricalDiscretional" => Self::ContextualHistoricalDiscretional,
            "all" => Self::All,
            _ => return None,
        })
    }

    pub fn as_ooxml(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Standard => "standard",
            Self::Contextual => "contextual",
            Self::Historical => "historical",
            Self::Discretional => "discretional",
            Self::StandardContextual => "standardContextual",
            Self::StandardHistorical => "standardHistorical",
            Self::ContextualHistorical => "contextualHistorical",
            Self::StandardDiscretional => "standardDiscretional",
            Self::ContextualDiscretional => "contextualDiscretional",
            Self::HistoricalDiscretional => "historicalDiscretional",
            Self::StandardContextualHistorical => "standardContextualHistorical",
            Self::StandardContextualDiscretional => "standardContextualDiscretional",
            Self::StandardHistoricalDiscretional => "standardHistoricalDiscretional",
            Self::ContextualHistoricalDiscretional => "contextualHistoricalDiscretional",
            Self::All => "all",
        }
    }

    /// (liga, clig, hlig, dlig)
    pub fn features(self) -> (bool, bool, bool, bool) {
        let s = self.as_ooxml();
        let all = matches!(self, Self::All);
        (
            all || s.contains("standard"),
            all || s.contains("ontextual"),
            all || s.contains("istorical"),
            all || s.contains("iscretional"),
        )
    }
}

/// `w:shd` (used on runs, paragraphs and cells).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Shading {
    /// ST_Shd pattern, e.g. "clear", "solid", "pct10". Kept as text.
    pub pattern: String,
    /// Pattern colour (`w:color`).
    pub color: ColorRef,
    /// Background fill (`w:fill`), the colour users pick in "Shading".
    pub fill: ColorRef,
}

impl Shading {
    pub fn fill(rgb: crate::color::Rgb) -> Self {
        Self {
            pattern: "clear".into(),
            color: ColorRef::AUTO,
            fill: ColorRef::rgb(rgb),
        }
    }
}

/// `w:rPr`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct RunProps {
    /// `w:rStyle` (character style id).
    pub style: Option<String>,
    pub fonts: Option<FontSpec>,
    pub bold: Option<bool>,
    pub bold_cs: Option<bool>,
    pub italic: Option<bool>,
    pub italic_cs: Option<bool>,
    pub caps: Option<bool>,
    pub small_caps: Option<bool>,
    pub strike: Option<bool>,
    pub dstrike: Option<bool>,
    pub outline: Option<bool>,
    pub shadow: Option<bool>,
    pub emboss: Option<bool>,
    pub imprint: Option<bool>,
    /// `w:vanish` (hidden text).
    pub hidden: Option<bool>,
    pub color: Option<ColorRef>,
    /// `w:spacing`: character spacing in twips (expanded > 0, condensed < 0).
    pub char_spacing: Option<Twips>,
    /// `w:w`: horizontal scale in percent.
    pub scale: Option<u16>,
    /// `w:kern`: kerning applies at and above this size (half-points). 0 = off.
    pub kern: Option<HalfPoints>,
    /// `w:position`: raise (+) / lower (-) in half-points.
    pub position: Option<i16>,
    /// `w:sz` in half-points.
    pub size: Option<HalfPoints>,
    /// `w:szCs`.
    pub size_cs: Option<HalfPoints>,
    pub highlight: Option<Highlight>,
    pub underline: Option<Underline>,
    pub shading: Option<Shading>,
    pub vert_align: Option<VertAlign>,
    /// `w:rtl`.
    pub rtl: Option<bool>,
    /// `w:noProof`: skip spelling.
    pub no_proof: Option<bool>,
    /// `w:lang w:val` (e.g. "en-US"); east-Asian / bidi languages kept in `lang_ea` / `lang_bidi`.
    pub lang: Option<String>,
    pub lang_ea: Option<String>,
    pub lang_bidi: Option<String>,
    /// `w14:ligatures`.
    pub ligatures: Option<Ligatures>,
    /// `w14:cntxtAlts` (contextual alternates -> calt).
    pub contextual_alternates: Option<bool>,
    /// Unknown `w:rPr` children (and w14 effects we do not render), verbatim.
    pub extra: Vec<OpaqueXml>,
}

impl RunProps {
    pub fn is_empty(&self) -> bool {
        *self == RunProps::default()
    }
}

// ---------------------------------------------------------------------------
// Paragraph properties (w:pPr)
// ---------------------------------------------------------------------------

/// `w:jc` values Word uses for paragraphs. `Start`/`End` are stored as Left/Right with
/// `logical` preserved by the writer via `ParaProps::jc_raw` when needed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Justify {
    Left,
    Center,
    Right,
    /// `both`: justified.
    Both,
    Distribute,
    /// Other legacy values (mediumKashida, thaiDistribute, ...) render as `Both`.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineRule {
    /// `line` is in 240ths of a single line ("Multiple"; 240 = single).
    Auto,
    /// `line` is a height in twips, exactly.
    Exact,
    /// `line` is a minimum height in twips.
    AtLeast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TabKind {
    Left,
    Center,
    Right,
    Decimal,
    Bar,
    /// `clear`: removes an inherited stop at this position.
    Clear,
    /// `num`: legacy list tab; behaves like Left.
    Num,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TabLeader {
    None,
    Dot,
    Hyphen,
    Underscore,
    Heavy,
    MiddleDot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabStop {
    pub pos: Twips,
    pub kind: TabKind,
    pub leader: TabLeader,
}

/// One border edge (`w:top`, `w:left`, ... on pBdr/tblBorders/tcBorders).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Border {
    /// ST_Border, e.g. "single", "double", "dotted", "nil", "none".
    pub style: String,
    /// Width in eighths of a point (`w:sz`).
    pub size: u16,
    /// Distance from text in points (`w:space`).
    pub space: u16,
    pub color: ColorRef,
}

impl Border {
    pub fn single(size_eighths: u16) -> Self {
        Self {
            style: "single".into(),
            size: size_eighths,
            space: 0,
            color: ColorRef::AUTO,
        }
    }

    /// `nil` / `none` borders draw nothing.
    pub fn is_visible(&self) -> bool {
        !matches!(self.style.as_str(), "nil" | "none") && self.size > 0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ParaBorders {
    pub top: Option<Border>,
    pub left: Option<Border>,
    pub bottom: Option<Border>,
    pub right: Option<Border>,
    pub between: Option<Border>,
    pub bar: Option<Border>,
}

/// `w:numPr`. `num_id == 0` explicitly removes numbering inherited from a style.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NumRef {
    pub num_id: u32,
    pub ilvl: u8,
}

/// `w:pPr`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ParaProps {
    /// `w:pStyle` (paragraph style id).
    pub style: Option<String>,
    pub keep_next: Option<bool>,
    pub keep_lines: Option<bool>,
    pub page_break_before: Option<bool>,
    pub widow_control: Option<bool>,
    pub numbering: Option<NumRef>,
    pub suppress_line_numbers: Option<bool>,
    pub borders: Option<ParaBorders>,
    pub shading: Option<Shading>,
    /// Tab stops at this layer, including `Clear` entries; merged during resolution.
    pub tabs: Option<Vec<TabStop>>,
    pub suppress_auto_hyphens: Option<bool>,
    /// `w:spacing w:before` (twips).
    pub space_before: Option<Twips>,
    pub space_before_auto: Option<bool>,
    /// `w:spacing w:after` (twips).
    pub space_after: Option<Twips>,
    pub space_after_auto: Option<bool>,
    /// `w:spacing w:line`; meaning depends on `line_rule`.
    pub line: Option<i32>,
    pub line_rule: Option<LineRule>,
    /// `w:ind w:left` / `w:start` (twips).
    pub ind_left: Option<Twips>,
    /// `w:ind w:right` / `w:end`.
    pub ind_right: Option<Twips>,
    /// `w:ind w:firstLine` (positive). Mutually exclusive with `ind_hanging` at one layer;
    /// a later layer's value of either replaces both.
    pub ind_first_line: Option<Twips>,
    /// `w:ind w:hanging` (positive amount the first line is pulled out).
    pub ind_hanging: Option<Twips>,
    /// `w:contextualSpacing`: ignore spacing between paragraphs of the same style.
    pub contextual_spacing: Option<bool>,
    pub mirror_indents: Option<bool>,
    pub jc: Option<Justify>,
    /// Original jc text when it is not one we map exactly ("start", "end", "mediumKashida").
    pub jc_raw: Option<String>,
    pub outline_lvl: Option<u8>,
    /// `w:bidi`.
    pub bidi: Option<bool>,
    /// Section break: when set, this paragraph is the last one of a section and these
    /// are that section's properties (`w:pPr/w:sectPr`).
    pub section: Option<Box<SectionProps>>,
    /// Properties of the paragraph mark (`w:pPr/w:rPr`) live on `Paragraph::mark`.
    /// Unknown `w:pPr` children, verbatim.
    pub extra: Vec<OpaqueXml>,
}

// ---------------------------------------------------------------------------
// Section properties (w:sectPr)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SectionStart {
    NextPage,
    Continuous,
    EvenPage,
    OddPage,
    NextColumn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HdrFtrKind {
    Default,
    First,
    Even,
}

/// Index into `Document::headers_footers`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HfId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HdrFtrRef {
    pub kind: HdrFtrKind,
    pub id: HfId,
}

/// `w:pgNumType`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct PageNumbering {
    /// ST_NumberFormat, e.g. "decimal", "lowerRoman", "upperLetter".
    pub fmt: Option<String>,
    pub start: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Columns {
    pub count: u16,
    /// Gap between columns (twips).
    pub space: Twips,
    pub equal_width: bool,
    pub separator: bool,
    /// Explicit widths/spaces when `equal_width` is false: (width, space_after).
    pub cols: Vec<(Twips, Twips)>,
}

impl Default for Columns {
    fn default() -> Self {
        Self {
            count: 1,
            space: 720,
            equal_width: true,
            separator: false,
            cols: Vec::new(),
        }
    }
}

/// `w:sectPr`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SectionProps {
    pub page_width: Twips,
    pub page_height: Twips,
    pub landscape: bool,
    pub margin_top: Twips,
    pub margin_right: Twips,
    pub margin_bottom: Twips,
    pub margin_left: Twips,
    pub margin_header: Twips,
    pub margin_footer: Twips,
    pub gutter: Twips,
    pub columns: Columns,
    pub start: SectionStart,
    pub headers: Vec<HdrFtrRef>,
    pub footers: Vec<HdrFtrRef>,
    /// `w:titlePg`: use the First header/footer on the first page.
    pub title_page: bool,
    pub page_numbering: PageNumbering,
    /// `w:vAlign` on the page (top/center/both/bottom); kept as text.
    pub v_align: Option<String>,
    /// `w:docGrid w:linePitch` etc., kept verbatim-ish.
    pub doc_grid_line_pitch: Option<Twips>,
    pub doc_grid_type: Option<String>,
    pub extra: Vec<OpaqueXml>,
}

impl SectionProps {
    /// US Letter, 1" margins, header/footer 0.5" — Word's en-US default.
    pub fn letter() -> Self {
        Self {
            page_width: 12240,
            page_height: 15840,
            landscape: false,
            margin_top: 1440,
            margin_right: 1440,
            margin_bottom: 1440,
            margin_left: 1440,
            margin_header: 720,
            margin_footer: 720,
            gutter: 0,
            columns: Columns::default(),
            start: SectionStart::NextPage,
            headers: Vec::new(),
            footers: Vec::new(),
            title_page: false,
            page_numbering: PageNumbering::default(),
            v_align: None,
            doc_grid_line_pitch: Some(360),
            doc_grid_type: None,
            extra: Vec::new(),
        }
    }

    /// A4, 2.54 cm (1440) margins, header/footer 708, column gap 708 — Word's metric default.
    pub fn a4() -> Self {
        Self {
            page_width: 11906,
            page_height: 16838,
            margin_header: 708,
            margin_footer: 708,
            columns: Columns {
                space: 708,
                ..Columns::default()
            },
            ..Self::letter()
        }
    }

    /// Width available to text: page width minus left/right margins and gutter.
    /// Saturates instead of overflowing on absurd values from malformed files; the
    /// result can be zero or negative, so callers must not assume a positive width.
    pub fn text_width(&self) -> Twips {
        self.page_width
            .saturating_sub(self.margin_left)
            .saturating_sub(self.margin_right)
            .saturating_sub(self.gutter)
    }

    pub fn header_ref(&self, kind: HdrFtrKind) -> Option<HfId> {
        self.headers.iter().find(|r| r.kind == kind).map(|r| r.id)
    }

    pub fn footer_ref(&self, kind: HdrFtrKind) -> Option<HfId> {
        self.footers.iter().find(|r| r.kind == kind).map(|r| r.id)
    }
}

// ---------------------------------------------------------------------------
// Table properties
// ---------------------------------------------------------------------------

/// ST_TblWidth: `type` + `w`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TableWidth {
    Auto,
    Nil,
    /// Twips.
    Dxa(Twips),
    /// Fiftieths of a percent (5000 = 100%).
    Pct(i32),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TableBorders {
    pub top: Option<Border>,
    pub left: Option<Border>,
    pub bottom: Option<Border>,
    pub right: Option<Border>,
    pub inside_h: Option<Border>,
    pub inside_v: Option<Border>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CellMargins {
    pub top: Option<Twips>,
    pub left: Option<Twips>,
    pub bottom: Option<Twips>,
    pub right: Option<Twips>,
}

/// `w:tblPr`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TableProps {
    /// `w:tblStyle` (table style id).
    pub style: Option<String>,
    pub width: Option<TableWidth>,
    /// `w:jc` of the table (left/center/right), kept as text ("left", "center", "end"...).
    pub jc: Option<String>,
    /// `w:tblInd` (twips).
    pub indent: Option<Twips>,
    pub borders: Option<TableBorders>,
    pub shading: Option<Shading>,
    /// `w:tblLayout w:type="fixed"`.
    pub fixed_layout: Option<bool>,
    pub cell_margins: Option<CellMargins>,
    /// `w:tblCellSpacing` (twips).
    pub cell_spacing: Option<Twips>,
    /// `w:tblLook` raw hex/flags kept as attribute text pairs for round trip.
    pub look: Option<Vec<(String, String)>>,
    pub caption: Option<String>,
    pub description: Option<String>,
    pub extra: Vec<OpaqueXml>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeightRule {
    Auto,
    AtLeast,
    Exact,
}

/// `w:trPr`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct RowProps {
    pub height: Option<(Twips, HeightRule)>,
    /// `w:tblHeader`: repeat as header row at the top of each page.
    pub header: Option<bool>,
    /// `w:cantSplit`.
    pub cant_split: Option<bool>,
    pub jc: Option<String>,
    /// Cells skipped before/after (`w:gridBefore` / `w:gridAfter`).
    pub grid_before: Option<u16>,
    pub grid_after: Option<u16>,
    pub extra: Vec<OpaqueXml>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VMerge {
    Restart,
    Continue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CellVAlign {
    Top,
    Center,
    Bottom,
}

/// `w:tcPr`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CellProps {
    pub width: Option<TableWidth>,
    /// `w:gridSpan` (number of grid columns spanned, default 1).
    pub grid_span: Option<u16>,
    pub v_merge: Option<VMerge>,
    pub borders: Option<TableBorders>,
    pub shading: Option<Shading>,
    pub margins: Option<CellMargins>,
    pub v_align: Option<CellVAlign>,
    pub no_wrap: Option<bool>,
    /// `w:textDirection`, kept as text.
    pub text_direction: Option<String>,
    pub extra: Vec<OpaqueXml>,
}
