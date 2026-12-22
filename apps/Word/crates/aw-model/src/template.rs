//! New-document template and built-in styles (Word for Microsoft 365, desktop defaults).
//!
//! CONTRACT (implemented by the model-core agent; signatures are fixed). Values come from
//! research/docx-format.md, research/word-features.md §3, research/GAPS.md §2.3 and the
//! fixture research/docx-fixtures/minimal-package/word/styles.xml:
//! * docDefaults: rFonts minorHAnsi (ascii/hAnsi/eastAsia minorHAnsi, cs minorBidi),
//!   kern 2, sz 24/szCs 24, lang en-US/en-US/ar-SA, w14:ligatures standardContextual;
//!   pPr spacing after=160 line=278 lineRule=auto.
//! * Styles present in a new document: Normal (default), DefaultParagraphFont (default
//!   char), TableNormal (default table, cell margins 108 L/R), NoList (default numbering),
//!   Heading1..Heading3 + linked Heading1Char..Heading3Char, Title + TitleChar, ListParagraph,
//!   Hyperlink, TableGrid (uiPriority 39), Header/HeaderChar, Footer/FooterChar.
//! * `builtin_style(name)` returns any other built-in Word style (No Spacing, Heading 4-9,
//!   Subtitle, Quote, Intense Quote, Strong, Emphasis, Subtle/Intense Emphasis/Reference,
//!   Book Title, Caption, FollowedHyperlink, ...) so it can be added on first use.
//! * Numbering: Word's default bullet abstractNum (9 levels: U+F0B7 Symbol, 'o' Courier New,
//!   U+F0A7 Wingdings, repeating; left 720*(lvl+1), hanging 360) and numbered abstractNum
//!   (%1. decimal, %2. lowerLetter, %3. lowerRoman right-aligned hanging 180, repeating).
//!   `bullet_list_definition()` / `numbered_list_definition()` add a fresh abstractNum + num.
//! * Page: Letter + inches when LC_PAPER/LC_MEASUREMENT is US (or unset), otherwise A4.
//!
//! The latent-style table (`latent_styles.xml`, 376 entries) is desktop Word 365's, so
//! Word's style gallery behaves the same for files we create.

use std::sync::Arc;

use crate::color::{ColorRef, ColorVal, Rgb, ThemeColor, ThemeColorRef};
use crate::doc::{
    Block, CoreProps, Document, ImageStore, Package, Paragraph, Settings, Story, Theme,
};
use crate::numbering::{AbstractNum, Level, LevelSuffix, Num, NumFmt, Numbering};
use crate::opaque::OpaqueXml;
use crate::props::*;
use crate::style::{Style, StyleKind, StyleSheet, TableCond, TableCondFormat, TableStyleProps};
use crate::units::Twips;

/// WordprocessingML main namespace.
pub const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

/// Desktop Word 365's `w:latentStyles` element, verbatim (376 `lsdException` entries).
pub const LATENT_STYLES_XML: &str = include_str!("latent_styles.xml");

/// Paper preference for new documents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paper {
    Letter,
    A4,
}

/// Territories whose glibc `LC_PAPER` is Letter (they `copy "en_US"` in
/// /usr/share/i18n/locales).
const LETTER_TERRITORIES: [&str; 14] = [
    "US", "CA", "MX", "PH", "CL", "CO", "VE", "PR", "BO", "CR", "GT", "NI", "PA", "SV",
];

impl Paper {
    /// From LC_PAPER / LC_MEASUREMENT / LANG (US, CA, MX, PH... -> Letter; else A4).
    pub fn from_locale() -> Self {
        paper_from_locale_impl()
    }

    /// Decide from explicit environment values (what `from_locale` reads), so callers and
    /// tests need not touch the process environment. The first non-empty value in POSIX
    /// precedence order wins: `LC_ALL`, `LC_PAPER`, `LC_MEASUREMENT`, `LANG`. Nothing set,
    /// `C` and `POSIX` mean Letter.
    pub fn from_locale_values(
        lc_all: Option<&str>,
        lc_paper: Option<&str>,
        lc_measurement: Option<&str>,
        lang: Option<&str>,
    ) -> Self {
        [lc_all, lc_paper, lc_measurement, lang]
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|v| !v.is_empty())
            .map(Self::from_locale_name)
            .unwrap_or(Paper::Letter)
    }

    /// Paper for one locale name such as `en_US.UTF-8`, `fr_CA@euro` or `de_DE`.
    /// `C`, `POSIX` and an empty name give Letter; a name without a territory (`de`)
    /// gives A4.
    pub fn from_locale_name(name: &str) -> Self {
        let base = name.split(['.', '@']).next().unwrap_or("").trim();
        if base.is_empty() || base.eq_ignore_ascii_case("C") || base.eq_ignore_ascii_case("POSIX") {
            return Paper::Letter;
        }
        match base.split_once(['_', '-']) {
            Some((_, territory))
                if LETTER_TERRITORIES
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case(territory)) =>
            {
                Paper::Letter
            }
            _ => Paper::A4,
        }
    }

    /// Word's section defaults for this paper: Letter with 1" margins and 0.5"
    /// header/footer, or A4 with 2.54 cm margins and 708-twip header/footer/column gap.
    pub fn section(self) -> SectionProps {
        match self {
            Paper::Letter => SectionProps::letter(),
            Paper::A4 => SectionProps::a4(),
        }
    }
}

/// BCP 47-style language tag (`en-GB`) from the current locale (`LC_ALL`, `LC_CTYPE`,
/// `LANG`), or `None` for C/POSIX/unset.
pub fn locale_language_tag() -> Option<String> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let value = var("LC_ALL")
        .or_else(|| var("LC_CTYPE"))
        .or_else(|| var("LANG"))?;
    language_tag_from_locale(&value)
}

/// `en_GB.UTF-8` -> `en-GB`; `de` -> `de`; `C` / `POSIX` -> `None`.
pub fn language_tag_from_locale(name: &str) -> Option<String> {
    let base = name.split(['.', '@']).next().unwrap_or("").trim();
    if base.is_empty() || base.eq_ignore_ascii_case("C") || base.eq_ignore_ascii_case("POSIX") {
        return None;
    }
    let tag = match base.split_once(['_', '-']) {
        Some((lang, territory)) => format!(
            "{}-{}",
            lang.to_ascii_lowercase(),
            territory.to_ascii_uppercase()
        ),
        None => base.to_ascii_lowercase(),
    };
    tag.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-')
        .then_some(tag)
}

/// A new blank document exactly like Word's File > New > Blank document.
pub fn new_blank_document(paper: Paper) -> Document {
    new_blank_document_impl(paper)
}

/// Like [`new_blank_document`] but with the document language (`w:lang w:val` and
/// `w:eastAsia` in docDefaults) set to `lang`, e.g. "en-GB" (Word writes the editing
/// language there). An empty or malformed tag keeps en-US.
pub fn new_blank_document_with_lang(paper: Paper, lang: &str) -> Document {
    let mut doc = new_blank_document_impl(paper);
    let lang = lang.trim();
    if !lang.is_empty() && lang.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        let sheet = Arc::make_mut(&mut doc.styles);
        sheet.default_run.lang = Some(lang.to_owned());
        sheet.default_run.lang_ea = Some(lang.to_owned());
    }
    doc
}

/// A built-in style by its `w:name` (case-insensitive), e.g. "heading 4", "Quote".
///
/// Also accepts Word's English style id ("Heading4") and the name Word's UI shows when
/// it differs from `w:name` ("Comment Text" for "annotation text"). Header and Footer
/// carry the Letter tab stops (4680 / 9360); [`Document::ensure_builtin_style`] adapts
/// them to the document's text width.
pub fn builtin_style(name: &str) -> Option<Style> {
    builtin_style_impl(name)
}

/// Add Word's default bullet list definition; returns the new numId.
pub fn add_bullet_list(numbering: &mut Numbering) -> u32 {
    add_bullet_list_impl(numbering)
}

/// Add Word's default numbered list definition; returns the new numId.
pub fn add_numbered_list(numbering: &mut Numbering) -> u32 {
    add_numbered_list_impl(numbering)
}

/// The 9 levels of Word's Bullets button list.
pub fn default_bullet_levels() -> Vec<Level> {
    (0..9).map(bullet_level).collect()
}

/// The 9 levels of Word's Numbering button list (`1.` / `a.` / `i.` repeating).
pub fn default_numbered_levels() -> Vec<Level> {
    (0..9).map(numbered_level).collect()
}

/// The UI name Word shows for a built-in style `w:name` ("toc 1" -> "TOC 1",
/// "annotation text" -> "Comment Text"); `None` for names that are not built-in.
pub fn builtin_ui_name(name: &str) -> Option<&'static str> {
    let name = name.trim();
    BUILTINS
        .iter()
        .find(|e| e.name.eq_ignore_ascii_case(name))
        .map(|e| e.ui)
}

/// The `w:name` of the built-in style whose English style id is `id`.
pub fn builtin_name_for_id(id: &str) -> Option<&'static str> {
    BUILTINS.iter().find(|e| e.id == id).map(|e| e.name)
}

/// Center and right tab stops of Header/Footer for a given text width (Word puts them at
/// the middle and the right edge of the text column: 4680/9360 on Letter, 4513/9026 on A4).
pub fn header_footer_tabs(text_width: Twips) -> Vec<TabStop> {
    let width = if text_width > 0 { text_width } else { 9360 };
    vec![
        TabStop {
            pos: width / 2,
            kind: TabKind::Center,
            leader: TabLeader::None,
        },
        TabStop {
            pos: width,
            kind: TabKind::Right,
            leader: TabLeader::None,
        },
    ]
}

// --- implementation hooks (filled in by the model-core agent) ---------------------------

fn paper_from_locale_impl() -> Paper {
    let var = |k: &str| std::env::var(k).ok();
    let (all, paper, measurement, lang) = (
        var("LC_ALL"),
        var("LC_PAPER"),
        var("LC_MEASUREMENT"),
        var("LANG"),
    );
    Paper::from_locale_values(
        all.as_deref(),
        paper.as_deref(),
        measurement.as_deref(),
        lang.as_deref(),
    )
}

fn new_blank_document_impl(paper: Paper) -> Document {
    let section = paper.section();
    let text_width = section.text_width();
    let mut styles: Vec<Style> = [
        "Normal",
        "Heading1",
        "Heading2",
        "Heading3",
        "DefaultParagraphFont",
        "TableNormal",
        "NoList",
        "Heading1Char",
        "Heading2Char",
        "Heading3Char",
        "Title",
        "TitleChar",
        "ListParagraph",
        "Hyperlink",
        "TableGrid",
        "Header",
        "HeaderChar",
        "Footer",
        "FooterChar",
    ]
    .into_iter()
    .filter_map(make_builtin)
    .collect();
    for s in styles
        .iter_mut()
        .filter(|s| s.id == "Header" || s.id == "Footer")
    {
        s.para.tabs = Some(header_footer_tabs(text_width));
    }

    let sheet = StyleSheet {
        default_run: RunProps {
            fonts: Some(FontSpec {
                ascii_theme: Some(ThemeFont::MinorHAnsi),
                h_ansi_theme: Some(ThemeFont::MinorHAnsi),
                east_asia_theme: Some(ThemeFont::MinorHAnsi),
                cs_theme: Some(ThemeFont::MinorBidi),
                ..FontSpec::default()
            }),
            kern: Some(2),
            size: Some(24),
            size_cs: Some(24),
            lang: Some("en-US".into()),
            lang_ea: Some("en-US".into()),
            lang_bidi: Some("ar-SA".into()),
            ligatures: Some(Ligatures::StandardContextual),
            ..RunProps::default()
        },
        default_para: ParaProps {
            space_after: Some(160),
            line: Some(278),
            line_rule: Some(LineRule::Auto),
            ..ParaProps::default()
        },
        styles,
        latent: Some(OpaqueXml {
            xml: LATENT_STYLES_XML.to_owned(),
            ns: vec![("w".into(), W_NS.into())],
            after: Some("w:docDefaults".into()),
            rel_ids: Vec::new(),
        }),
        extra: Vec::new(),
    };

    Document {
        body: Story::from_blocks(vec![Block::Paragraph(Paragraph::default())]),
        final_section: section,
        headers_footers: Vec::new(),
        footnotes: Vec::new(),
        endnotes: Vec::new(),
        styles: Arc::new(sheet),
        numbering: Arc::new(Numbering::default()),
        settings: Arc::new(Settings::default()),
        theme: Arc::new(Theme::default()),
        images: Arc::new(ImageStore::default()),
        core: Arc::new(CoreProps::default()),
        package: Arc::new(Package::default()),
    }
}

fn builtin_style_impl(name: &str) -> Option<Style> {
    make_builtin(builtin_entry(name)?.id)
}

fn add_bullet_list_impl(numbering: &mut Numbering) -> u32 {
    add_list(numbering, default_bullet_levels(), 0x5ADC_642A, 0xD068_DA16)
}

fn add_numbered_list_impl(numbering: &mut Numbering) -> u32 {
    add_list(
        numbering,
        default_numbered_levels(),
        0x0242_3D49,
        0x4DDC_8830,
    )
}

// --- numbering ----------------------------------------------------------------------------

fn bullet_level(ilvl: u8) -> Level {
    let (text, font, with_cs) = match ilvl % 3 {
        0 => ("\u{F0B7}", "Symbol", false),
        1 => ("o", "Courier New", true),
        _ => ("\u{F0A7}", "Wingdings", false),
    };
    Level {
        ilvl,
        start: Some(1),
        num_fmt: NumFmt::Bullet,
        restart: None,
        p_style: None,
        is_legal: false,
        suffix: LevelSuffix::Tab,
        text: text.to_owned(),
        pic_bullet_id: None,
        jc: Justify::Left,
        para: ParaProps {
            ind_left: Some(720 * (ilvl as Twips + 1)),
            ind_hanging: Some(360),
            ..ParaProps::default()
        },
        run: RunProps {
            fonts: Some(FontSpec {
                ascii: Some(font.to_owned()),
                h_ansi: Some(font.to_owned()),
                cs: with_cs.then(|| font.to_owned()),
                hint: Some("default".to_owned()),
                ..FontSpec::default()
            }),
            ..RunProps::default()
        },
        extra: Vec::new(),
    }
}

fn numbered_level(ilvl: u8) -> Level {
    let (num_fmt, jc, hanging) = match ilvl % 3 {
        0 => (NumFmt::Decimal, Justify::Left, 360),
        1 => (NumFmt::LowerLetter, Justify::Left, 360),
        _ => (NumFmt::LowerRoman, Justify::Right, 180),
    };
    Level {
        ilvl,
        start: Some(1),
        num_fmt,
        restart: None,
        p_style: None,
        is_legal: false,
        suffix: LevelSuffix::Tab,
        text: format!("%{}.", ilvl + 1),
        pic_bullet_id: None,
        jc,
        para: ParaProps {
            ind_left: Some(720 * (ilvl as Twips + 1)),
            ind_hanging: Some(hanging),
            ..ParaProps::default()
        },
        run: RunProps::default(),
        extra: Vec::new(),
    }
}

/// murmur3's 32-bit finaliser: a bijection, so distinct inputs give distinct ids.
fn fmix32(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 16;
    h
}

/// A deterministic 8-hex-digit id not used by any abstractNum's `field`: `base` (Word's
/// own value) first, then a fixed pseudo-random sequence.
fn unique_hex(
    numbering: &Numbering,
    base: u32,
    field: fn(&AbstractNum) -> Option<&String>,
) -> String {
    let taken = |s: &str| {
        numbering
            .abstracts
            .iter()
            .any(|a| field(a).is_some_and(|v| v.eq_ignore_ascii_case(s)))
    };
    let tries = numbering.abstracts.len() as u32 + 2;
    for k in 0..=tries {
        let candidate = if k == 0 {
            base
        } else {
            fmix32(base.wrapping_add(k.wrapping_mul(0x9E37_79B9)))
        };
        let s = format!("{candidate:08X}");
        if !taken(&s) {
            return s;
        }
    }
    // Unreachable: at most `abstracts.len()` values are taken.
    format!("{:08X}", fmix32(base ^ tries))
}

fn add_list(numbering: &mut Numbering, levels: Vec<Level>, nsid_base: u32, tmpl_base: u32) -> u32 {
    let abstract_id = numbering.next_abstract_id();
    let nsid = unique_hex(numbering, nsid_base, |a| a.nsid.as_ref());
    let tmpl = unique_hex(numbering, tmpl_base, |a| a.tmpl.as_ref());
    numbering.abstracts.push(AbstractNum {
        id: abstract_id,
        nsid: Some(nsid),
        multi_level_type: Some("hybridMultilevel".to_owned()),
        tmpl: Some(tmpl),
        name: None,
        style_link: None,
        num_style_link: None,
        levels,
        extra: Vec::new(),
    });
    let num_id = numbering.next_num_id();
    numbering.nums.push(Num {
        id: num_id,
        abstract_id,
        overrides: Vec::new(),
        extra: Vec::new(),
    });
    num_id
}

// --- built-in styles ----------------------------------------------------------------------

/// One built-in style: English style id, `w:name`, name shown in Word's UI.
struct Builtin {
    id: &'static str,
    name: &'static str,
    ui: &'static str,
}

const fn b(id: &'static str, name: &'static str, ui: &'static str) -> Builtin {
    Builtin { id, name, ui }
}

/// Every built-in style `builtin_style` knows.
const BUILTINS: &[Builtin] = &[
    b("Normal", "Normal", "Normal"),
    b("NoSpacing", "No Spacing", "No Spacing"),
    b("Heading1", "heading 1", "Heading 1"),
    b("Heading2", "heading 2", "Heading 2"),
    b("Heading3", "heading 3", "Heading 3"),
    b("Heading4", "heading 4", "Heading 4"),
    b("Heading5", "heading 5", "Heading 5"),
    b("Heading6", "heading 6", "Heading 6"),
    b("Heading7", "heading 7", "Heading 7"),
    b("Heading8", "heading 8", "Heading 8"),
    b("Heading9", "heading 9", "Heading 9"),
    b("Heading1Char", "Heading 1 Char", "Heading 1 Char"),
    b("Heading2Char", "Heading 2 Char", "Heading 2 Char"),
    b("Heading3Char", "Heading 3 Char", "Heading 3 Char"),
    b("Heading4Char", "Heading 4 Char", "Heading 4 Char"),
    b("Heading5Char", "Heading 5 Char", "Heading 5 Char"),
    b("Heading6Char", "Heading 6 Char", "Heading 6 Char"),
    b("Heading7Char", "Heading 7 Char", "Heading 7 Char"),
    b("Heading8Char", "Heading 8 Char", "Heading 8 Char"),
    b("Heading9Char", "Heading 9 Char", "Heading 9 Char"),
    b("Title", "Title", "Title"),
    b("TitleChar", "Title Char", "Title Char"),
    b("Subtitle", "Subtitle", "Subtitle"),
    b("SubtitleChar", "Subtitle Char", "Subtitle Char"),
    b("SubtleEmphasis", "Subtle Emphasis", "Subtle Emphasis"),
    b("Emphasis", "Emphasis", "Emphasis"),
    b("IntenseEmphasis", "Intense Emphasis", "Intense Emphasis"),
    b("Strong", "Strong", "Strong"),
    b("Quote", "Quote", "Quote"),
    b("QuoteChar", "Quote Char", "Quote Char"),
    b("IntenseQuote", "Intense Quote", "Intense Quote"),
    b(
        "IntenseQuoteChar",
        "Intense Quote Char",
        "Intense Quote Char",
    ),
    b("SubtleReference", "Subtle Reference", "Subtle Reference"),
    b("IntenseReference", "Intense Reference", "Intense Reference"),
    b("BookTitle", "Book Title", "Book Title"),
    b("ListParagraph", "List Paragraph", "List Paragraph"),
    b("Caption", "caption", "Caption"),
    b("TOCHeading", "TOC Heading", "TOC Heading"),
    b("TOC1", "toc 1", "TOC 1"),
    b("TOC2", "toc 2", "TOC 2"),
    b("TOC3", "toc 3", "TOC 3"),
    b("TOC4", "toc 4", "TOC 4"),
    b("TOC5", "toc 5", "TOC 5"),
    b("TOC6", "toc 6", "TOC 6"),
    b("TOC7", "toc 7", "TOC 7"),
    b("TOC8", "toc 8", "TOC 8"),
    b("TOC9", "toc 9", "TOC 9"),
    b("TableofFigures", "table of figures", "Table of Figures"),
    b("Header", "header", "Header"),
    b("HeaderChar", "Header Char", "Header Char"),
    b("Footer", "footer", "Footer"),
    b("FooterChar", "Footer Char", "Footer Char"),
    b("Hyperlink", "Hyperlink", "Hyperlink"),
    b(
        "FollowedHyperlink",
        "FollowedHyperlink",
        "FollowedHyperlink",
    ),
    b("FootnoteText", "footnote text", "Footnote Text"),
    b(
        "FootnoteTextChar",
        "Footnote Text Char",
        "Footnote Text Char",
    ),
    b(
        "FootnoteReference",
        "footnote reference",
        "Footnote Reference",
    ),
    b("EndnoteText", "endnote text", "Endnote Text"),
    b("EndnoteTextChar", "Endnote Text Char", "Endnote Text Char"),
    b("EndnoteReference", "endnote reference", "Endnote Reference"),
    b(
        "CommentReference",
        "annotation reference",
        "Comment Reference",
    ),
    b("CommentText", "annotation text", "Comment Text"),
    b("CommentTextChar", "Comment Text Char", "Comment Text Char"),
    b("CommentSubject", "annotation subject", "Comment Subject"),
    b(
        "CommentSubjectChar",
        "Comment Subject Char",
        "Comment Subject Char",
    ),
    b("BalloonText", "Balloon Text", "Balloon Text"),
    b("BalloonTextChar", "Balloon Text Char", "Balloon Text Char"),
    b("PlaceholderText", "Placeholder Text", "Placeholder Text"),
    b(
        "DefaultParagraphFont",
        "Default Paragraph Font",
        "Default Paragraph Font",
    ),
    b("TableNormal", "Normal Table", "Normal Table"),
    b("TableGrid", "Table Grid", "Table Grid"),
    b("PlainTable1", "Plain Table 1", "Plain Table 1"),
    b(
        "GridTable1Light",
        "Grid Table 1 Light",
        "Grid Table 1 Light",
    ),
    b(
        "GridTable4-Accent1",
        "Grid Table 4 Accent 1",
        "Grid Table 4 - Accent 1",
    ),
    b(
        "GridTable5Dark-Accent1",
        "Grid Table 5 Dark Accent 1",
        "Grid Table 5 Dark - Accent 1",
    ),
    b(
        "ListTable3-Accent2",
        "List Table 3 Accent 2",
        "List Table 3 - Accent 2",
    ),
    b("NoList", "No List", "No List"),
];

/// The built-in table styles this library defines in full (`w:tblPr` borders and every
/// conditional format), in Table Design gallery order: `(style id, UI name)`. Applying
/// one adds its definition to the document, as Word does.
pub const BUILTIN_TABLE_STYLES: [(&str, &str); 6] = [
    ("TableGrid", "Table Grid"),
    ("PlainTable1", "Plain Table 1"),
    ("GridTable1Light", "Grid Table 1 Light"),
    ("GridTable4-Accent1", "Grid Table 4 - Accent 1"),
    ("GridTable5Dark-Accent1", "Grid Table 5 Dark - Accent 1"),
    ("ListTable3-Accent2", "List Table 3 - Accent 2"),
];

fn builtin_entry(key: &str) -> Option<&'static Builtin> {
    let key = key.trim();
    BUILTINS
        .iter()
        .find(|e| e.name.eq_ignore_ascii_case(key))
        .or_else(|| {
            BUILTINS
                .iter()
                .find(|e| e.ui.eq_ignore_ascii_case(key) || e.id.eq_ignore_ascii_case(key))
        })
}

/// Small builder so the style table below reads like Word's XML.
struct S(Style);

impl S {
    fn new(id: &str, name: &str, kind: StyleKind) -> Self {
        S(Style::new(id, name, kind))
    }
    fn para(id: &str, name: &str) -> Self {
        Self::new(id, name, StyleKind::Paragraph)
    }
    fn chr(id: &str, name: &str) -> Self {
        Self::new(id, name, StyleKind::Character)
    }
    fn based_on(mut self, id: &str) -> Self {
        self.0.based_on = Some(id.to_owned());
        self
    }
    fn next(mut self, id: &str) -> Self {
        self.0.next = Some(id.to_owned());
        self
    }
    fn link(mut self, id: &str) -> Self {
        self.0.link = Some(id.to_owned());
        self
    }
    fn ui(mut self, priority: u32) -> Self {
        self.0.ui_priority = Some(priority);
        self
    }
    fn q(mut self) -> Self {
        self.0.q_format = true;
        self
    }
    fn semi_hidden(mut self) -> Self {
        self.0.semi_hidden = true;
        self
    }
    fn unhide(mut self) -> Self {
        self.0.unhide_when_used = true;
        self
    }
    fn custom(mut self) -> Self {
        self.0.custom = true;
        self
    }
    fn default_style(mut self) -> Self {
        self.0.is_default = true;
        self
    }
    fn pp(mut self, f: impl FnOnce(&mut ParaProps)) -> Self {
        f(&mut self.0.para);
        self
    }
    fn rp(mut self, run: RunProps) -> Self {
        self.0.run = run;
        self
    }
    fn table(mut self, t: TableStyleProps) -> Self {
        self.0.table = Some(t);
        self
    }
    /// An unknown child element kept verbatim (e.g. `w:autoRedefine`).
    fn extra(mut self, xml: &str, after: &str) -> Self {
        self.0.extra.push(OpaqueXml {
            xml: xml.to_owned(),
            ns: vec![("w".into(), W_NS.into())],
            after: Some(after.to_owned()),
            rel_ids: Vec::new(),
        });
        self
    }
    fn build(self) -> Style {
        self.0
    }
}

fn theme_color(rgb: Rgb, color: ThemeColor, tint: Option<u8>, shade: Option<u8>) -> ColorRef {
    ColorRef {
        val: ColorVal::Rgb(rgb),
        theme: Some(ThemeColorRef { color, tint, shade }),
    }
}

/// `0F4761`: accent1, shade BF (headings, intense styles).
fn accent1_dark() -> ColorRef {
    theme_color(0x0F4761, ThemeColor::Accent1, None, Some(0xBF))
}

/// `rFonts` with all four slots on the major (heading) theme font.
fn major_fonts() -> FontSpec {
    FontSpec {
        ascii_theme: Some(ThemeFont::MajorHAnsi),
        h_ansi_theme: Some(ThemeFont::MajorHAnsi),
        east_asia_theme: Some(ThemeFont::MajorEastAsia),
        cs_theme: Some(ThemeFont::MajorBidi),
        ..FontSpec::default()
    }
}

/// `rFonts eastAsiaTheme=majorEastAsia cstheme=majorBidi` (Latin stays on the body font).
fn major_ea_cs_fonts() -> FontSpec {
    FontSpec {
        east_asia_theme: Some(ThemeFont::MajorEastAsia),
        cs_theme: Some(ThemeFont::MajorBidi),
        ..FontSpec::default()
    }
}

fn single_line(p: &mut ParaProps) {
    p.line = Some(240);
    p.line_rule = Some(LineRule::Auto);
}

/// Run properties of Heading `n` (shared with its linked "Heading n Char").
fn heading_run(n: u8) -> RunProps {
    let text1 = |tint: u8, rgb: Rgb| theme_color(rgb, ThemeColor::Text1, Some(tint), None);
    let (fonts, size, italic, color) = match n {
        1 => (major_fonts(), Some(40), false, accent1_dark()),
        2 => (major_fonts(), Some(32), false, accent1_dark()),
        3 => (major_ea_cs_fonts(), Some(28), false, accent1_dark()),
        4 => (major_ea_cs_fonts(), None, true, accent1_dark()),
        5 => (major_ea_cs_fonts(), None, false, accent1_dark()),
        6 => (major_ea_cs_fonts(), None, true, text1(0xA6, 0x595959)),
        7 => (major_ea_cs_fonts(), None, false, text1(0xA6, 0x595959)),
        8 => (major_ea_cs_fonts(), None, true, text1(0xD8, 0x272727)),
        _ => (major_ea_cs_fonts(), None, false, text1(0xD8, 0x272727)),
    };
    RunProps {
        fonts: Some(fonts),
        italic: italic.then_some(true),
        italic_cs: italic.then_some(true),
        color: Some(color),
        size,
        size_cs: size,
        ..RunProps::default()
    }
}

fn heading(n: u8) -> Style {
    let (before, after) = match n {
        1 => (360, 80),
        2 | 3 => (160, 80),
        4 | 5 => (80, 40),
        6 | 7 => (40, 0),
        _ => (0, 0),
    };
    let mut s = S::para(&format!("Heading{n}"), &format!("heading {n}"))
        .based_on("Normal")
        .next("Normal")
        .link(&format!("Heading{n}Char"))
        .ui(9);
    if n > 1 {
        s = s.unhide();
    }
    s.q()
        .pp(|p| {
            p.keep_next = Some(true);
            p.keep_lines = Some(true);
            // Heading 8 and 9 write only `w:after="0"`.
            p.space_before = (before > 0).then_some(before);
            p.space_after = Some(after);
            p.outline_lvl = Some(n - 1);
        })
        .rp(heading_run(n))
        .build()
}

fn heading_char(n: u8) -> Style {
    S::chr(&format!("Heading{n}Char"), &format!("Heading {n} Char"))
        .based_on("DefaultParagraphFont")
        .link(&format!("Heading{n}"))
        .ui(9)
        .custom()
        .rp(heading_run(n))
        .build()
}

fn toc(n: u8) -> Style {
    S::para(&format!("TOC{n}"), &format!("toc {n}"))
        .based_on("Normal")
        .next("Normal")
        .extra("<w:autoRedefine/>", "w:next")
        .ui(39)
        .unhide()
        .pp(|p| {
            p.space_after = Some(100);
            if n > 1 {
                // One body-font size (12 pt = 240 twips) per level, as Word computes it.
                p.ind_left = Some(240 * (n as Twips - 1));
            }
        })
        .build()
}

fn title_run() -> RunProps {
    RunProps {
        fonts: Some(major_fonts()),
        char_spacing: Some(-10),
        kern: Some(28),
        size: Some(56),
        size_cs: Some(56),
        ..RunProps::default()
    }
}

fn subtitle_run() -> RunProps {
    RunProps {
        fonts: Some(major_ea_cs_fonts()),
        color: Some(theme_color(0x595959, ThemeColor::Text1, Some(0xA6), None)),
        char_spacing: Some(15),
        size: Some(28),
        size_cs: Some(28),
        ..RunProps::default()
    }
}

fn italic_colored(color: ColorRef) -> RunProps {
    RunProps {
        italic: Some(true),
        italic_cs: Some(true),
        color: Some(color),
        ..RunProps::default()
    }
}

fn sized(hp: u16) -> RunProps {
    RunProps {
        size: Some(hp),
        size_cs: Some(hp),
        ..RunProps::default()
    }
}

fn segoe_ui_9() -> RunProps {
    RunProps {
        fonts: Some(FontSpec {
            ascii: Some("Segoe UI".into()),
            h_ansi: Some("Segoe UI".into()),
            cs: Some("Segoe UI".into()),
            ..FontSpec::default()
        }),
        ..sized(18)
    }
}

fn table_normal_props() -> TableStyleProps {
    TableStyleProps {
        table: TableProps {
            indent: Some(0),
            cell_margins: Some(CellMargins {
                top: Some(0),
                left: Some(108),
                bottom: Some(0),
                right: Some(108),
            }),
            ..TableProps::default()
        },
        ..TableStyleProps::default()
    }
}

fn table_grid_props() -> TableStyleProps {
    let edge = || Some(Border::single(4));
    TableStyleProps {
        table: TableProps {
            borders: Some(TableBorders {
                top: edge(),
                left: edge(),
                bottom: edge(),
                right: edge(),
                inside_h: edge(),
                inside_v: edge(),
            }),
            ..TableProps::default()
        },
        ..TableStyleProps::default()
    }
}

// --- built-in table styles (Word 365, Office 2023+ theme) -------------------------------

/// A table-style border: `w:val`, `w:sz` (eighths of a point) and colour.
fn tbl_border(style: &str, size: u16, color: ColorRef) -> Border {
    Border {
        style: style.to_owned(),
        size,
        space: 0,
        color,
    }
}

/// `w:val="nil"`: no border on this edge, whatever the layers below say.
fn nil_border() -> Border {
    Border {
        style: "nil".to_owned(),
        size: 0,
        space: 0,
        color: ColorRef::AUTO,
    }
}

/// `w:shd w:val="clear" w:color="auto" w:fill=...`.
fn clear_fill(fill: ColorRef) -> Shading {
    Shading {
        pattern: "clear".to_owned(),
        color: ColorRef::AUTO,
        fill,
    }
}

fn all_edges(b: Border) -> TableBorders {
    TableBorders {
        top: Some(b.clone()),
        left: Some(b.clone()),
        bottom: Some(b.clone()),
        right: Some(b.clone()),
        inside_h: Some(b.clone()),
        inside_v: Some(b),
    }
}

fn bold_run() -> RunProps {
    RunProps {
        bold: Some(true),
        bold_cs: Some(true),
        ..RunProps::default()
    }
}

/// Bold text in the background colour (white): the header of a dark table style.
fn bold_light_run() -> RunProps {
    RunProps {
        color: Some(theme_color(0xFFFFFF, ThemeColor::Background1, None, None)),
        ..bold_run()
    }
}

/// `w:tblStyleRowBandSize` / `w:tblStyleColBandSize` of 1, as Word writes them.
fn band_size_extras() -> Vec<OpaqueXml> {
    ["w:tblStyleRowBandSize", "w:tblStyleColBandSize"]
        .into_iter()
        .map(|name| OpaqueXml {
            xml: format!("<{name} w:val=\"1\"/>"),
            ns: vec![("w".into(), W_NS.into())],
            after: None,
            rel_ids: Vec::new(),
        })
        .collect()
}

fn cond(kind: TableCond) -> TableCondFormat {
    TableCondFormat {
        kind,
        ..TableCondFormat::default()
    }
}

fn with_run(mut c: TableCondFormat, run: RunProps) -> TableCondFormat {
    c.run = run;
    c
}

fn with_cell(
    mut c: TableCondFormat,
    borders: Option<TableBorders>,
    shading: Option<Shading>,
) -> TableCondFormat {
    c.cell.borders = borders;
    c.cell.shading = shading;
    c
}

/// Base table properties of a built-in style: band sizes and borders.
fn styled_table(
    borders: TableBorders,
    cell: CellProps,
    cond: Vec<TableCondFormat>,
) -> TableStyleProps {
    TableStyleProps {
        table: TableProps {
            borders: Some(borders),
            extra: band_size_extras(),
            ..TableProps::default()
        },
        cell,
        cond,
        ..TableStyleProps::default()
    }
}

/// A built-in table style based on Normal Table, single-spaced with no space after
/// (Word's table styles all start like this).
fn table_style(id: &str, name: &str, priority: u32, t: TableStyleProps) -> Style {
    S::new(id, name, StyleKind::Table)
        .based_on("TableNormal")
        .ui(priority)
        .pp(|p| {
            p.space_after = Some(0);
            single_line(p);
        })
        .table(t)
        .build()
}

/// Plain Table 1: light grey grid, bold header row/total row/first and last column,
/// grey banding.
fn plain_table_1() -> Style {
    let grey = || theme_color(0xBFBFBF, ThemeColor::Background1, None, Some(0xBF));
    let band = || {
        Some(clear_fill(theme_color(
            0xF2F2F2,
            ThemeColor::Background1,
            None,
            Some(0xF2),
        )))
    };
    let total_top = TableBorders {
        top: Some(tbl_border("double", 4, grey())),
        ..TableBorders::default()
    };
    table_style(
        "PlainTable1",
        "Plain Table 1",
        41,
        styled_table(
            all_edges(tbl_border("single", 4, grey())),
            CellProps::default(),
            vec![
                with_run(cond(TableCond::FirstRow), bold_run()),
                with_cell(
                    with_run(cond(TableCond::LastRow), bold_run()),
                    Some(total_top),
                    None,
                ),
                with_run(cond(TableCond::FirstCol), bold_run()),
                with_run(cond(TableCond::LastCol), bold_run()),
                with_cell(cond(TableCond::Band1Vert), None, band()),
                with_cell(cond(TableCond::Band1Horz), None, band()),
            ],
        ),
    )
}

/// Grid Table 1 Light: light grid, a heavier line under the header row, a double line
/// over the total row.
fn grid_table_1_light() -> Style {
    let light = || theme_color(0x999999, ThemeColor::Text1, Some(0x66), None);
    let dark = || theme_color(0x666666, ThemeColor::Text1, Some(0x99), None);
    table_style(
        "GridTable1Light",
        "Grid Table 1 Light",
        46,
        styled_table(
            all_edges(tbl_border("single", 4, light())),
            CellProps::default(),
            vec![
                with_cell(
                    with_run(cond(TableCond::FirstRow), bold_run()),
                    Some(TableBorders {
                        bottom: Some(tbl_border("single", 12, dark())),
                        ..TableBorders::default()
                    }),
                    None,
                ),
                with_cell(
                    with_run(cond(TableCond::LastRow), bold_run()),
                    Some(TableBorders {
                        top: Some(tbl_border("double", 2, dark())),
                        ..TableBorders::default()
                    }),
                    None,
                ),
                with_run(cond(TableCond::FirstCol), bold_run()),
                with_run(cond(TableCond::LastCol), bold_run()),
            ],
        ),
    )
}

/// Grid Table 4 - Accent 1: light blue grid, a dark blue header row with white bold text,
/// light blue banding.
fn grid_table_4_accent_1() -> Style {
    let accent = || theme_color(0x156082, ThemeColor::Accent1, None, None);
    let grid = || theme_color(0x45B0E1, ThemeColor::Accent1, Some(0x99), None);
    let band = || {
        Some(clear_fill(theme_color(
            0xC1E4F5,
            ThemeColor::Accent1,
            Some(0x33),
            None,
        )))
    };
    let header = TableBorders {
        inside_h: Some(nil_border()),
        inside_v: Some(nil_border()),
        ..all_edges(tbl_border("single", 4, accent()))
    };
    table_style(
        "GridTable4-Accent1",
        "Grid Table 4 Accent 1",
        49,
        styled_table(
            all_edges(tbl_border("single", 4, grid())),
            CellProps::default(),
            vec![
                with_cell(
                    with_run(cond(TableCond::FirstRow), bold_light_run()),
                    Some(header),
                    Some(clear_fill(accent())),
                ),
                with_cell(
                    with_run(cond(TableCond::LastRow), bold_run()),
                    Some(TableBorders {
                        top: Some(tbl_border("double", 4, accent())),
                        ..TableBorders::default()
                    }),
                    None,
                ),
                with_run(cond(TableCond::FirstCol), bold_run()),
                with_run(cond(TableCond::LastCol), bold_run()),
                with_cell(cond(TableCond::Band1Vert), None, band()),
                with_cell(cond(TableCond::Band1Horz), None, band()),
            ],
        ),
    )
}

/// Grid Table 5 Dark - Accent 1: light blue cells with white grid lines, dark blue
/// header row, total row and first/last column with white bold text, medium blue bands.
fn grid_table_5_dark_accent_1() -> Style {
    let white = || theme_color(0xFFFFFF, ThemeColor::Background1, None, None);
    let accent = || {
        Some(clear_fill(theme_color(
            0x156082,
            ThemeColor::Accent1,
            None,
            None,
        )))
    };
    let band = || {
        Some(clear_fill(theme_color(
            0x83CAEB,
            ThemeColor::Accent1,
            Some(0x66),
            None,
        )))
    };
    let edge = || Some(tbl_border("single", 4, white()));
    let row_edges = |top: bool| TableBorders {
        top: if top { edge() } else { None },
        bottom: if top { None } else { edge() },
        left: edge(),
        right: edge(),
        inside_h: Some(nil_border()),
        inside_v: Some(nil_border()),
    };
    let col_edges = |left: bool| TableBorders {
        top: edge(),
        bottom: edge(),
        left: if left { edge() } else { None },
        right: if left { None } else { edge() },
        inside_v: Some(nil_border()),
        ..TableBorders::default()
    };
    let base_cell = CellProps {
        shading: Some(clear_fill(theme_color(
            0xC1E4F5,
            ThemeColor::Accent1,
            Some(0x33),
            None,
        ))),
        ..CellProps::default()
    };
    table_style(
        "GridTable5Dark-Accent1",
        "Grid Table 5 Dark Accent 1",
        50,
        styled_table(
            all_edges(tbl_border("single", 4, white())),
            base_cell,
            vec![
                with_cell(
                    with_run(cond(TableCond::FirstRow), bold_light_run()),
                    Some(row_edges(true)),
                    accent(),
                ),
                with_cell(
                    with_run(cond(TableCond::LastRow), bold_light_run()),
                    Some(row_edges(false)),
                    accent(),
                ),
                with_cell(
                    with_run(cond(TableCond::FirstCol), bold_light_run()),
                    Some(col_edges(true)),
                    accent(),
                ),
                with_cell(
                    with_run(cond(TableCond::LastCol), bold_light_run()),
                    Some(col_edges(false)),
                    accent(),
                ),
                with_cell(cond(TableCond::Band1Vert), None, band()),
                with_cell(cond(TableCond::Band1Horz), None, band()),
            ],
        ),
    )
}

/// List Table 3 - Accent 2: an orange outline, an orange header row with white bold
/// text, thin orange lines between the rows.
fn list_table_3_accent_2() -> Style {
    let accent = || theme_color(0xE97132, ThemeColor::Accent2, None, None);
    let white = || {
        Some(clear_fill(theme_color(
            0xFFFFFF,
            ThemeColor::Background1,
            None,
            None,
        )))
    };
    let line = || Some(tbl_border("single", 4, accent()));
    let double = || Some(tbl_border("double", 4, accent()));
    let only = |top, left, bottom, right| TableBorders {
        top,
        left,
        bottom,
        right,
        ..TableBorders::default()
    };
    table_style(
        "ListTable3-Accent2",
        "List Table 3 Accent 2",
        48,
        styled_table(
            only(line(), line(), line(), line()),
            CellProps::default(),
            vec![
                with_cell(
                    with_run(cond(TableCond::FirstRow), bold_light_run()),
                    None,
                    Some(clear_fill(accent())),
                ),
                with_cell(
                    with_run(cond(TableCond::LastRow), bold_run()),
                    Some(only(double(), None, None, None)),
                    white(),
                ),
                with_cell(
                    with_run(cond(TableCond::FirstCol), bold_run()),
                    Some(only(None, None, None, Some(nil_border()))),
                    white(),
                ),
                with_cell(
                    with_run(cond(TableCond::LastCol), bold_run()),
                    Some(only(None, Some(nil_border()), None, None)),
                    white(),
                ),
                with_cell(
                    cond(TableCond::Band1Vert),
                    Some(only(None, line(), None, line())),
                    None,
                ),
                with_cell(
                    cond(TableCond::Band1Horz),
                    Some(only(line(), None, line(), None)),
                    None,
                ),
                with_cell(
                    cond(TableCond::NeCell),
                    Some(only(None, Some(nil_border()), None, None)),
                    None,
                ),
                with_cell(
                    cond(TableCond::NwCell),
                    Some(only(None, None, None, Some(nil_border()))),
                    None,
                ),
                with_cell(
                    cond(TableCond::SeCell),
                    Some(only(double(), Some(nil_border()), None, None)),
                    None,
                ),
                with_cell(
                    cond(TableCond::SwCell),
                    Some(only(double(), None, None, Some(nil_border()))),
                    None,
                ),
            ],
        ),
    )
}

/// Construct the built-in style with English id `id` (values from Word 365's Aptos-era
/// Normal template; see research/word-features.md §3.1 and research/docx-format.md §3.5).
fn make_builtin(id: &str) -> Option<Style> {
    let single = |p: &mut ParaProps| {
        p.space_after = Some(0);
        single_line(p);
    };
    let text1_bf = || theme_color(0x404040, ThemeColor::Text1, Some(0xBF), None);
    let style = match id {
        "Normal" => S::para("Normal", "Normal").default_style().q().build(),
        "NoSpacing" => S::para("NoSpacing", "No Spacing")
            .ui(1)
            .q()
            .pp(single)
            .build(),
        "Title" => S::para("Title", "Title")
            .based_on("Normal")
            .next("Normal")
            .link("TitleChar")
            .ui(10)
            .q()
            .pp(|p| {
                p.space_after = Some(80);
                single_line(p);
                p.contextual_spacing = Some(true);
            })
            .rp(title_run())
            .build(),
        "TitleChar" => S::chr("TitleChar", "Title Char")
            .based_on("DefaultParagraphFont")
            .link("Title")
            .ui(10)
            .custom()
            .rp(title_run())
            .build(),
        "Subtitle" => S::para("Subtitle", "Subtitle")
            .based_on("Normal")
            .next("Normal")
            .link("SubtitleChar")
            .ui(11)
            .q()
            // Word's harmless quirk: numPr with an ilvl and no numId. Kept verbatim.
            .pp(|p| {
                p.extra.push(OpaqueXml {
                    xml: "<w:numPr><w:ilvl w:val=\"1\"/></w:numPr>".into(),
                    ns: vec![("w".into(), W_NS.into())],
                    after: None,
                    rel_ids: Vec::new(),
                })
            })
            .rp(subtitle_run())
            .build(),
        "SubtitleChar" => S::chr("SubtitleChar", "Subtitle Char")
            .based_on("DefaultParagraphFont")
            .link("Subtitle")
            .ui(11)
            .custom()
            .rp(subtitle_run())
            .build(),
        "SubtleEmphasis" => S::chr("SubtleEmphasis", "Subtle Emphasis")
            .based_on("DefaultParagraphFont")
            .ui(19)
            .q()
            .rp(italic_colored(text1_bf()))
            .build(),
        "Emphasis" => S::chr("Emphasis", "Emphasis")
            .based_on("DefaultParagraphFont")
            .ui(20)
            .q()
            .rp(RunProps {
                italic: Some(true),
                italic_cs: Some(true),
                ..RunProps::default()
            })
            .build(),
        "IntenseEmphasis" => S::chr("IntenseEmphasis", "Intense Emphasis")
            .based_on("DefaultParagraphFont")
            .ui(21)
            .q()
            .rp(italic_colored(accent1_dark()))
            .build(),
        "Strong" => S::chr("Strong", "Strong")
            .based_on("DefaultParagraphFont")
            .ui(22)
            .q()
            .rp(RunProps {
                bold: Some(true),
                bold_cs: Some(true),
                ..RunProps::default()
            })
            .build(),
        "Quote" => S::para("Quote", "Quote")
            .based_on("Normal")
            .next("Normal")
            .link("QuoteChar")
            .ui(29)
            .q()
            .pp(|p| {
                p.space_before = Some(160);
                p.jc = Some(Justify::Center);
            })
            .rp(italic_colored(text1_bf()))
            .build(),
        "QuoteChar" => S::chr("QuoteChar", "Quote Char")
            .based_on("DefaultParagraphFont")
            .link("Quote")
            .ui(29)
            .custom()
            .rp(italic_colored(text1_bf()))
            .build(),
        "IntenseQuote" => S::para("IntenseQuote", "Intense Quote")
            .based_on("Normal")
            .next("Normal")
            .link("IntenseQuoteChar")
            .ui(30)
            .q()
            .pp(|p| {
                let edge = || {
                    Some(Border {
                        style: "single".into(),
                        size: 4,
                        space: 10,
                        color: accent1_dark(),
                    })
                };
                p.borders = Some(ParaBorders {
                    top: edge(),
                    bottom: edge(),
                    ..ParaBorders::default()
                });
                p.space_before = Some(360);
                p.space_after = Some(360);
                p.ind_left = Some(864);
                p.ind_right = Some(864);
                p.jc = Some(Justify::Center);
            })
            .rp(italic_colored(accent1_dark()))
            .build(),
        "IntenseQuoteChar" => S::chr("IntenseQuoteChar", "Intense Quote Char")
            .based_on("DefaultParagraphFont")
            .link("IntenseQuote")
            .ui(30)
            .custom()
            .rp(italic_colored(accent1_dark()))
            .build(),
        "SubtleReference" => S::chr("SubtleReference", "Subtle Reference")
            .based_on("DefaultParagraphFont")
            .ui(31)
            .q()
            .rp(RunProps {
                small_caps: Some(true),
                color: Some(theme_color(0x5A5A5A, ThemeColor::Text1, Some(0xA5), None)),
                ..RunProps::default()
            })
            .build(),
        "IntenseReference" => S::chr("IntenseReference", "Intense Reference")
            .based_on("DefaultParagraphFont")
            .ui(32)
            .q()
            .rp(RunProps {
                bold: Some(true),
                bold_cs: Some(true),
                small_caps: Some(true),
                color: Some(accent1_dark()),
                char_spacing: Some(5),
                ..RunProps::default()
            })
            .build(),
        "BookTitle" => S::chr("BookTitle", "Book Title")
            .based_on("DefaultParagraphFont")
            .ui(33)
            .q()
            .rp(RunProps {
                bold: Some(true),
                bold_cs: Some(true),
                italic: Some(true),
                italic_cs: Some(true),
                char_spacing: Some(5),
                ..RunProps::default()
            })
            .build(),
        "ListParagraph" => S::para("ListParagraph", "List Paragraph")
            .based_on("Normal")
            .ui(34)
            .q()
            .pp(|p| {
                p.ind_left = Some(720);
                p.contextual_spacing = Some(true);
            })
            .build(),
        "Caption" => S::para("Caption", "caption")
            .based_on("Normal")
            .next("Normal")
            .ui(35)
            .unhide()
            .q()
            .pp(|p| {
                p.space_after = Some(200);
                single_line(p);
            })
            .rp(RunProps {
                italic: Some(true),
                italic_cs: Some(true),
                color: Some(theme_color(0x0E2841, ThemeColor::Text2, None, None)),
                ..sized(18)
            })
            .build(),
        "TOCHeading" => S::para("TOCHeading", "TOC Heading")
            .based_on("Heading1")
            .next("Normal")
            .ui(39)
            .unhide()
            .q()
            .pp(|p| {
                p.space_before = Some(240);
                p.space_after = Some(0);
                p.line = Some(259);
                p.line_rule = Some(LineRule::Auto);
                p.outline_lvl = Some(9);
            })
            .rp(RunProps {
                kern: Some(0),
                lang_ea: Some("en-US".into()),
                ligatures: Some(Ligatures::None),
                ..sized(32)
            })
            .build(),
        "TableofFigures" => S::para("TableofFigures", "table of figures")
            .based_on("Normal")
            .next("Normal")
            .ui(99)
            .unhide()
            .pp(|p| p.space_after = Some(0))
            .build(),
        "Header" | "Footer" => {
            let (pid, name, cid) = if id == "Header" {
                ("Header", "header", "HeaderChar")
            } else {
                ("Footer", "footer", "FooterChar")
            };
            S::para(pid, name)
                .based_on("Normal")
                .link(cid)
                .ui(99)
                .unhide()
                .pp(|p| {
                    p.tabs = Some(header_footer_tabs(9360));
                    single(p);
                })
                .build()
        }
        "HeaderChar" | "FooterChar" => {
            let (cid, name, pid) = if id == "HeaderChar" {
                ("HeaderChar", "Header Char", "Header")
            } else {
                ("FooterChar", "Footer Char", "Footer")
            };
            S::chr(cid, name)
                .based_on("DefaultParagraphFont")
                .link(pid)
                .ui(99)
                .custom()
                .build()
        }
        "Hyperlink" => S::chr("Hyperlink", "Hyperlink")
            .based_on("DefaultParagraphFont")
            .ui(99)
            .unhide()
            .rp(RunProps {
                color: Some(theme_color(0x467886, ThemeColor::Hyperlink, None, None)),
                underline: Some(Underline {
                    style: UnderlineStyle::Single,
                    color: None,
                }),
                ..RunProps::default()
            })
            .build(),
        "FollowedHyperlink" => S::chr("FollowedHyperlink", "FollowedHyperlink")
            .based_on("DefaultParagraphFont")
            .ui(99)
            .semi_hidden()
            .unhide()
            .rp(RunProps {
                color: Some(theme_color(
                    0x96607D,
                    ThemeColor::FollowedHyperlink,
                    None,
                    None,
                )),
                underline: Some(Underline {
                    style: UnderlineStyle::Single,
                    color: None,
                }),
                ..RunProps::default()
            })
            .build(),
        "FootnoteText" | "EndnoteText" => {
            let (pid, name, cid) = if id == "FootnoteText" {
                ("FootnoteText", "footnote text", "FootnoteTextChar")
            } else {
                ("EndnoteText", "endnote text", "EndnoteTextChar")
            };
            S::para(pid, name)
                .based_on("Normal")
                .link(cid)
                .ui(99)
                .semi_hidden()
                .unhide()
                .pp(single)
                .rp(sized(20))
                .build()
        }
        "FootnoteTextChar" | "EndnoteTextChar" => {
            let (cid, name, pid) = if id == "FootnoteTextChar" {
                ("FootnoteTextChar", "Footnote Text Char", "FootnoteText")
            } else {
                ("EndnoteTextChar", "Endnote Text Char", "EndnoteText")
            };
            S::chr(cid, name)
                .based_on("DefaultParagraphFont")
                .link(pid)
                .ui(99)
                .semi_hidden()
                .custom()
                .rp(sized(20))
                .build()
        }
        "FootnoteReference" | "EndnoteReference" => {
            let name = if id == "FootnoteReference" {
                "footnote reference"
            } else {
                "endnote reference"
            };
            S::chr(id, name)
                .based_on("DefaultParagraphFont")
                .ui(99)
                .semi_hidden()
                .unhide()
                .rp(RunProps {
                    vert_align: Some(VertAlign::Superscript),
                    ..RunProps::default()
                })
                .build()
        }
        "CommentReference" => S::chr("CommentReference", "annotation reference")
            .based_on("DefaultParagraphFont")
            .ui(99)
            .semi_hidden()
            .unhide()
            .rp(sized(16))
            .build(),
        "CommentText" => S::para("CommentText", "annotation text")
            .based_on("Normal")
            .link("CommentTextChar")
            .ui(99)
            .unhide()
            .pp(single_line)
            .rp(sized(20))
            .build(),
        "CommentTextChar" => S::chr("CommentTextChar", "Comment Text Char")
            .based_on("DefaultParagraphFont")
            .link("CommentText")
            .ui(99)
            .custom()
            .rp(sized(20))
            .build(),
        "CommentSubject" => S::para("CommentSubject", "annotation subject")
            .based_on("CommentText")
            .next("CommentText")
            .link("CommentSubjectChar")
            .ui(99)
            .semi_hidden()
            .unhide()
            .rp(RunProps {
                bold: Some(true),
                bold_cs: Some(true),
                ..RunProps::default()
            })
            .build(),
        "CommentSubjectChar" => S::chr("CommentSubjectChar", "Comment Subject Char")
            .based_on("CommentTextChar")
            .link("CommentSubject")
            .ui(99)
            .semi_hidden()
            .custom()
            .rp(RunProps {
                bold: Some(true),
                bold_cs: Some(true),
                ..sized(20)
            })
            .build(),
        "BalloonText" => S::para("BalloonText", "Balloon Text")
            .based_on("Normal")
            .link("BalloonTextChar")
            .ui(99)
            .semi_hidden()
            .unhide()
            .pp(single)
            .rp(segoe_ui_9())
            .build(),
        "BalloonTextChar" => S::chr("BalloonTextChar", "Balloon Text Char")
            .based_on("DefaultParagraphFont")
            .link("BalloonText")
            .ui(99)
            .semi_hidden()
            .custom()
            .rp(segoe_ui_9())
            .build(),
        "PlaceholderText" => S::chr("PlaceholderText", "Placeholder Text")
            .based_on("DefaultParagraphFont")
            .ui(99)
            .semi_hidden()
            .rp(RunProps {
                color: Some(ColorRef::rgb(0x666666)),
                ..RunProps::default()
            })
            .build(),
        "DefaultParagraphFont" => S::chr("DefaultParagraphFont", "Default Paragraph Font")
            .default_style()
            .ui(1)
            .semi_hidden()
            .unhide()
            .build(),
        "TableNormal" => S::new("TableNormal", "Normal Table", StyleKind::Table)
            .default_style()
            .ui(99)
            .semi_hidden()
            .unhide()
            .table(table_normal_props())
            .build(),
        "TableGrid" => S::new("TableGrid", "Table Grid", StyleKind::Table)
            .based_on("TableNormal")
            .ui(39)
            .pp(single)
            .table(table_grid_props())
            .build(),
        "PlainTable1" => plain_table_1(),
        "GridTable1Light" => grid_table_1_light(),
        "GridTable4-Accent1" => grid_table_4_accent_1(),
        "GridTable5Dark-Accent1" => grid_table_5_dark_accent_1(),
        "ListTable3-Accent2" => list_table_3_accent_2(),
        "NoList" => S::new("NoList", "No List", StyleKind::Numbering)
            .default_style()
            .ui(99)
            .semi_hidden()
            .unhide()
            .build(),
        other => {
            if let Some(n) = other
                .strip_prefix("Heading")
                .and_then(|r| r.strip_suffix("Char"))
                .and_then(|d| d.parse::<u8>().ok())
            {
                return (1..=9).contains(&n).then(|| heading_char(n));
            }
            if let Some(n) = other
                .strip_prefix("Heading")
                .and_then(|d| d.parse::<u8>().ok())
            {
                return (1..=9).contains(&n).then(|| heading(n));
            }
            if let Some(n) = other.strip_prefix("TOC").and_then(|d| d.parse::<u8>().ok()) {
                return (1..=9).contains(&n).then(|| toc(n));
            }
            return None;
        }
    };
    Some(style)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_constructs_with_its_own_id_and_name() {
        for e in BUILTINS {
            let s = make_builtin(e.id).unwrap_or_else(|| panic!("no definition for {}", e.id));
            assert_eq!(s.id, e.id);
            assert_eq!(s.name, e.name);
            // Every reference points at another built-in.
            for r in [&s.based_on, &s.next, &s.link].into_iter().flatten() {
                assert!(
                    builtin_name_for_id(r).is_some(),
                    "{} refers to unknown {}",
                    e.id,
                    r
                );
            }
        }
    }

    #[test]
    fn links_are_symmetric() {
        for e in BUILTINS {
            let s = make_builtin(e.id).unwrap();
            if let Some(link) = &s.link {
                let other = make_builtin(link).unwrap();
                assert_eq!(other.link.as_deref(), Some(e.id), "{} <-> {}", e.id, link);
                assert_ne!(other.kind, s.kind);
            }
        }
    }

    #[test]
    fn unique_hex_avoids_collisions() {
        let mut n = Numbering::default();
        let a = add_bullet_list(&mut n);
        let b = add_bullet_list(&mut n);
        assert_ne!(a, b);
        assert_eq!(n.abstracts[0].nsid.as_deref(), Some("5ADC642A"));
        assert_ne!(n.abstracts[0].nsid, n.abstracts[1].nsid);
        assert_ne!(n.abstracts[0].tmpl, n.abstracts[1].tmpl);
    }

    #[test]
    fn latent_styles_count() {
        assert_eq!(LATENT_STYLES_XML.matches("<w:lsdException ").count(), 376);
        assert!(LATENT_STYLES_XML.contains("w:count=\"376\""));
    }
}
