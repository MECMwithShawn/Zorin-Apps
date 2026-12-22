//! Property resolution: docDefaults -> styles -> numbering -> direct formatting.
//!
//! CONTRACT (implemented by the model-core agent; signatures are fixed):
//! * `Document::resolve_para` — docDefaults pPr -> table style pPr (when in a table) ->
//!   paragraph style chain (basedOn, root first) -> numbering level pPr (list-level indents
//!   beat paragraph-style indents, as Word does) -> direct `ParaProps`. Merge attribute by
//!   attribute; tabs merge by position with `Clear` removing; `ind_first_line`/`ind_hanging`
//!   at a later layer replace both. `widow_control` defaults to true when never set.
//!   A paragraph with no pStyle uses the default paragraph style (Normal).
//! * `Document::resolve_run` — docDefaults rPr -> table style rPr -> paragraph style chain
//!   rPr -> character style chain rPr -> direct rPr. Toggle properties (bold, italic, caps,
//!   smallCaps, strike, dstrike, outline, shadow, emboss, imprint, vanish) follow
//!   MS-OI29500: paragraph-style layers set them absolutely, character-style layers XOR
//!   (toggle) against the value so far, direct formatting is absolute. Theme fonts resolve
//!   through `Theme` (major/minor); theme colours through `Theme::colors` with tint/shade.
//! * `ResolvedRun::font_for(ch)` picks ascii/hAnsi/eastAsia/cs family for a character.
//! * Results must be deterministic and cheap; callers may cache by `Arc` pointer.
//!
//! Implementation notes:
//! * A `pStyle` that names a missing (or non-paragraph) style falls back to the default
//!   paragraph style, as Word does. An `rStyle` naming a paragraph style uses its linked
//!   character style; any other unusable `rStyle` is ignored.
//! * Within a character-style chain every layer that sets a toggle to `true` flips it
//!   (ECMA-376 §17.7.3); `false` in a style leaves the value unchanged.
//! * Unset font slots fall back to Times New Roman and an unset size to 10 pt, Word's
//!   application defaults for a package without docDefaults.
//! * Theme colours map text1/background1/text2/background2 through Word's default
//!   `w:clrSchemeMapping` (text1 = dark1, background1 = light1, text2 = dark2,
//!   background2 = light2).

use std::collections::BTreeMap;

use crate::color::{ColorRef, ColorVal, Highlight, Rgb, ThemeColor};
use crate::doc::{Document, Paragraph, Theme};
use crate::numbering::{AbstractNum, Level, ListCounters, ListLabel, Num, NumFmt, Numbering};
use crate::numfmt::format_number;
use crate::props::*;
use crate::style::{CondSet, Style, StyleKind, StyleSheet, TableCondFormat};
use crate::units::{HalfPoints, Twips};

/// Font used for a slot no layer sets (Word's application default).
pub const FALLBACK_FONT: &str = "Times New Roman";
/// Size used when no layer sets `w:sz` (10 pt, Word's application default).
pub const FALLBACK_SIZE: HalfPoints = 20;

/// Fully resolved character formatting (no `Option`s for things layout needs).
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedRun {
    /// Family names after theme resolution (not yet substituted for installed fonts).
    pub font_ascii: String,
    /// Family for non-ASCII Latin and other "high ANSI" characters.
    pub font_h_ansi: String,
    /// Family for East Asian characters.
    pub font_east_asia: String,
    /// Family for complex-script (and right-to-left) characters.
    pub font_cs: String,
    /// `w:b`.
    pub bold: bool,
    /// `w:i`.
    pub italic: bool,
    /// `w:caps` (display as capitals).
    pub caps: bool,
    /// `w:smallCaps`.
    pub small_caps: bool,
    /// `w:strike`.
    pub strike: bool,
    /// `w:dstrike`.
    pub dstrike: bool,
    /// `w:vanish`.
    pub hidden: bool,
    /// None = auto colour.
    pub color: Option<Rgb>,
    /// Half-points.
    pub size: HalfPoints,
    /// Character spacing in twips (expanded > 0, condensed < 0).
    pub char_spacing: Twips,
    /// Horizontal scale, percent (100 = normal).
    pub scale: u16,
    /// Kerning threshold in half-points; None = no kerning.
    pub kern: Option<HalfPoints>,
    /// Raise/lower in half-points.
    pub position: i16,
    /// Highlight (never `Some(Highlight::None)`).
    pub highlight: Option<Highlight>,
    /// Underline style (`UnderlineStyle::None` when not underlined).
    pub underline: UnderlineStyle,
    /// None = same as text colour.
    pub underline_color: Option<Rgb>,
    /// Resolved shading fill (None = none/auto).
    pub shading_fill: Option<Rgb>,
    /// Superscript / subscript.
    pub vert_align: VertAlign,
    /// `w:rtl`.
    pub rtl: bool,
    /// `w:noProof`.
    pub no_proof: bool,
    /// `w:lang w:val`.
    pub lang: Option<String>,
    /// (liga, clig, hlig, dlig)
    pub ligatures: (bool, bool, bool, bool),
    /// `w14:cntxtAlts` (OpenType `calt`).
    pub contextual_alternates: bool,
    /// Character style id in effect, if any (e.g. "Hyperlink").
    pub char_style: Option<String>,
}

impl ResolvedRun {
    /// Family to use for `ch` (east-Asian, complex-script or Latin slot).
    pub fn font_for(&self, ch: char) -> &str {
        let c = ch as u32;
        let east_asian = matches!(c,
            0x1100..=0x11FF | 0x2E80..=0x2FDF | 0x2FF0..=0x303F | 0x3040..=0x31FF |
            0x3200..=0x4DBF | 0x4E00..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7FF |
            0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF | 0x20000..=0x2FFFF);
        let complex = matches!(c, 0x0590..=0x08FF | 0x0900..=0x0DFF | 0x0E00..=0x0EFF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF);
        if east_asian {
            &self.font_east_asia
        } else if complex || self.rtl {
            &self.font_cs
        } else if c < 0x80 {
            &self.font_ascii
        } else {
            &self.font_h_ansi
        }
    }

    /// Size in points.
    pub fn size_pt(&self) -> f32 {
        self.size as f32 / 2.0
    }
}

/// Fully resolved paragraph formatting.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedPara {
    /// Paragraph style id in effect (the default style when none is set).
    pub style: String,
    /// `w:keepNext`.
    pub keep_next: bool,
    /// `w:keepLines`.
    pub keep_lines: bool,
    /// `w:pageBreakBefore`.
    pub page_break_before: bool,
    /// `w:widowControl` (true when never set).
    pub widow_control: bool,
    /// Effective numbering (None when num_id is 0/absent).
    pub numbering: Option<NumRef>,
    /// Space before, twips.
    pub space_before: Twips,
    /// `w:beforeAutospacing`.
    pub space_before_auto: bool,
    /// Space after, twips.
    pub space_after: Twips,
    /// `w:afterAutospacing`.
    pub space_after_auto: bool,
    /// `w:line`; meaning depends on `line_rule` (240 = single for `Auto`).
    pub line: i32,
    /// How `line` is interpreted.
    pub line_rule: LineRule,
    /// Left (start) indent, twips.
    pub ind_left: Twips,
    /// Right (end) indent, twips.
    pub ind_right: Twips,
    /// Positive = first-line indent, negative = hanging indent.
    pub ind_first: Twips,
    /// Alignment.
    pub jc: Justify,
    /// `w:contextualSpacing`.
    pub contextual_spacing: bool,
    /// Outline level 0..=8 (None = body text).
    pub outline_lvl: Option<u8>,
    /// Merged, sorted by position, `Clear` entries removed.
    pub tabs: Vec<TabStop>,
    /// Resolved paragraph shading (None = none/auto).
    pub shading_fill: Option<Rgb>,
    /// Paragraph borders, merged edge by edge.
    pub borders: ParaBorders,
    /// `w:bidi` (right-to-left paragraph).
    pub bidi: bool,
    /// `w:suppressAutoHyphens`.
    pub suppress_auto_hyphens: bool,
}

impl Document {
    /// Resolve paragraph properties. `table_style` is the enclosing table's style id.
    pub fn resolve_para(&self, para: &ParaProps, table_style: Option<&str>) -> ResolvedPara {
        resolve_para_impl(self, para, table_style, CondSet::default())
    }

    /// [`Document::resolve_para`] for a paragraph in a table cell that is in the
    /// conditional regions `conds` of the table style (header row, banded rows ...,
    /// from [`Document::table_cell_conds`]): their paragraph properties are layered over
    /// the table style's own, below the paragraph style.
    pub fn resolve_para_in(
        &self,
        para: &ParaProps,
        table_style: Option<&str>,
        conds: CondSet,
    ) -> ResolvedPara {
        resolve_para_impl(self, para, table_style, conds)
    }

    /// Resolve run properties for a run in a paragraph whose paragraph style is
    /// `para_style` (None = default style).
    pub fn resolve_run(
        &self,
        para_style: Option<&str>,
        run: &RunProps,
        table_style: Option<&str>,
    ) -> ResolvedRun {
        resolve_run_impl(self, para_style, run, table_style, CondSet::default())
    }

    /// [`Document::resolve_run`] in a table cell in the regions `conds` of the table
    /// style (the header row's bold white text ...).
    pub fn resolve_run_in(
        &self,
        para_style: Option<&str>,
        run: &RunProps,
        table_style: Option<&str>,
        conds: CondSet,
    ) -> ResolvedRun {
        resolve_run_impl(self, para_style, run, table_style, conds)
    }

    /// Resolve the paragraph mark's formatting (used for empty paragraphs and labels).
    pub fn resolve_mark(&self, para: &Paragraph, table_style: Option<&str>) -> ResolvedRun {
        self.resolve_run(para.props.style.as_deref(), &para.mark, table_style)
    }

    /// [`Document::resolve_mark`] in a table cell in the regions `conds`.
    pub fn resolve_mark_in(
        &self,
        para: &Paragraph,
        table_style: Option<&str>,
        conds: CondSet,
    ) -> ResolvedRun {
        self.resolve_run_in(para.props.style.as_deref(), &para.mark, table_style, conds)
    }

    /// Resolve the formatting of a list label: the paragraph mark's formatting with the
    /// level's `w:rPr` (`label.run`) applied on top, as Word draws list numbers.
    pub fn resolve_list_label(
        &self,
        para: &Paragraph,
        label: &ListLabel,
        table_style: Option<&str>,
    ) -> ResolvedRun {
        self.resolve_list_label_in(para, label, table_style, CondSet::default())
    }

    /// [`Document::resolve_list_label`] in a table cell in the regions `conds`.
    pub fn resolve_list_label_in(
        &self,
        para: &Paragraph,
        label: &ListLabel,
        table_style: Option<&str>,
        conds: CondSet,
    ) -> ResolvedRun {
        let merged = overlay_run(&para.mark, &label.run);
        self.resolve_run_in(para.props.style.as_deref(), &merged, table_style, conds)
    }

    /// Family name for a theme font slot.
    pub fn theme_font(&self, tf: ThemeFont) -> &str {
        let t = &self.theme;
        match tf {
            ThemeFont::MajorAscii | ThemeFont::MajorHAnsi => &t.major_latin,
            ThemeFont::MajorEastAsia => {
                if t.major_east_asia.is_empty() {
                    &t.major_latin
                } else {
                    &t.major_east_asia
                }
            }
            ThemeFont::MajorBidi => {
                if t.major_cs.is_empty() {
                    &t.major_latin
                } else {
                    &t.major_cs
                }
            }
            ThemeFont::MinorAscii | ThemeFont::MinorHAnsi => &t.minor_latin,
            ThemeFont::MinorEastAsia => {
                if t.minor_east_asia.is_empty() {
                    &t.minor_latin
                } else {
                    &t.minor_east_asia
                }
            }
            ThemeFont::MinorBidi => {
                if t.minor_cs.is_empty() {
                    &t.minor_latin
                } else {
                    &t.minor_cs
                }
            }
        }
    }

    /// RGB of a colour reference (theme first, then cached value); None = auto.
    pub fn color_rgb(&self, c: &ColorRef) -> Option<Rgb> {
        color_rgb_impl(self, c)
    }

    /// RGB painted for a `w:shd` (pattern colour blended over the fill for `pctN`
    /// patterns, the pattern colour for `solid`); None = no shading.
    pub fn shading_rgb(&self, shd: &Shading) -> Option<Rgb> {
        shading_rgb_impl(self, shd)
    }
}

/// Layer `top` over `base` the way direct formatting layers over a paragraph mark:
/// every property `top` sets wins; font slots merge one by one.
pub fn overlay_run(base: &RunProps, top: &RunProps) -> RunProps {
    fn pick<T: Clone>(base: &Option<T>, top: &Option<T>) -> Option<T> {
        top.clone().or_else(|| base.clone())
    }
    let fonts = match (&base.fonts, &top.fonts) {
        (None, None) => None,
        (Some(b), None) => Some(b.clone()),
        (None, Some(t)) => Some(t.clone()),
        (Some(b), Some(t)) => {
            let mut f = b.clone();
            let slot = |name: &mut Option<String>,
                        theme: &mut Option<ThemeFont>,
                        t_name: &Option<String>,
                        t_theme: &Option<ThemeFont>| {
                if t_theme.is_some() || t_name.is_some() {
                    *name = t_name.clone();
                    *theme = *t_theme;
                }
            };
            slot(&mut f.ascii, &mut f.ascii_theme, &t.ascii, &t.ascii_theme);
            slot(
                &mut f.h_ansi,
                &mut f.h_ansi_theme,
                &t.h_ansi,
                &t.h_ansi_theme,
            );
            slot(
                &mut f.east_asia,
                &mut f.east_asia_theme,
                &t.east_asia,
                &t.east_asia_theme,
            );
            slot(&mut f.cs, &mut f.cs_theme, &t.cs, &t.cs_theme);
            if t.hint.is_some() {
                f.hint = t.hint.clone();
            }
            Some(f)
        }
    };
    let mut extra = base.extra.clone();
    extra.extend(top.extra.iter().cloned());
    RunProps {
        style: pick(&base.style, &top.style),
        fonts,
        bold: pick(&base.bold, &top.bold),
        bold_cs: pick(&base.bold_cs, &top.bold_cs),
        italic: pick(&base.italic, &top.italic),
        italic_cs: pick(&base.italic_cs, &top.italic_cs),
        caps: pick(&base.caps, &top.caps),
        small_caps: pick(&base.small_caps, &top.small_caps),
        strike: pick(&base.strike, &top.strike),
        dstrike: pick(&base.dstrike, &top.dstrike),
        outline: pick(&base.outline, &top.outline),
        shadow: pick(&base.shadow, &top.shadow),
        emboss: pick(&base.emboss, &top.emboss),
        imprint: pick(&base.imprint, &top.imprint),
        hidden: pick(&base.hidden, &top.hidden),
        color: pick(&base.color, &top.color),
        char_spacing: pick(&base.char_spacing, &top.char_spacing),
        scale: pick(&base.scale, &top.scale),
        kern: pick(&base.kern, &top.kern),
        position: pick(&base.position, &top.position),
        size: pick(&base.size, &top.size),
        size_cs: pick(&base.size_cs, &top.size_cs),
        highlight: pick(&base.highlight, &top.highlight),
        underline: pick(&base.underline, &top.underline),
        shading: pick(&base.shading, &top.shading),
        vert_align: pick(&base.vert_align, &top.vert_align),
        rtl: pick(&base.rtl, &top.rtl),
        no_proof: pick(&base.no_proof, &top.no_proof),
        lang: pick(&base.lang, &top.lang),
        lang_ea: pick(&base.lang_ea, &top.lang_ea),
        lang_bidi: pick(&base.lang_bidi, &top.lang_bidi),
        ligatures: pick(&base.ligatures, &top.ligatures),
        contextual_alternates: pick(&base.contextual_alternates, &top.contextual_alternates),
        extra,
    }
}

// --- style lookup -------------------------------------------------------------------------

/// The paragraph style in effect for `id` (missing or non-paragraph ids fall back to the
/// default paragraph style, then to a style named "Normal").
pub(crate) fn effective_para_style<'a>(
    sheet: &'a StyleSheet,
    id: Option<&str>,
) -> Option<&'a Style> {
    if let Some(s) = id.and_then(|id| sheet.get(id))
        && s.kind == StyleKind::Paragraph
    {
        return Some(s);
    }
    sheet.default_of(StyleKind::Paragraph).or_else(|| {
        sheet
            .by_name("Normal")
            .filter(|s| s.kind == StyleKind::Paragraph)
    })
}

/// The character style an `rStyle` value refers to (following a paragraph style's link).
fn effective_char_style<'a>(sheet: &'a StyleSheet, id: &str) -> Option<&'a Style> {
    let s = sheet.get(id)?;
    match s.kind {
        StyleKind::Character => Some(s),
        StyleKind::Paragraph => {
            let linked = sheet.get(s.link.as_deref()?)?;
            (linked.kind == StyleKind::Character).then_some(linked)
        }
        _ => None,
    }
}

/// `basedOn` chain of `style`, root first.
fn chain_root_first<'a>(sheet: &'a StyleSheet, style: &'a Style) -> Vec<&'a Style> {
    let mut chain = sheet.chain(&style.id);
    if chain.is_empty() {
        chain.push(style);
    }
    chain.reverse();
    chain
}

fn table_style_chain<'a>(sheet: &'a StyleSheet, table_style: Option<&str>) -> Vec<&'a Style> {
    match table_style.and_then(|id| sheet.get(id)) {
        Some(s) if s.kind == StyleKind::Table => chain_root_first(sheet, s),
        _ => Vec::new(),
    }
}

/// The conditional formats of `chain` (root first) for the regions `conds`, in the order
/// they are layered: region by region, each from the root style to the derived one.
fn cond_layers<'a>(chain: &[&'a Style], conds: CondSet) -> Vec<&'a TableCondFormat> {
    let mut out = Vec::new();
    for kind in conds.iter() {
        for s in chain {
            if let Some(f) = s.table.as_ref().and_then(|t| t.cond_format(kind)) {
                out.push(f);
            }
        }
    }
    out
}

// --- paragraph resolution -----------------------------------------------------------------

/// Paragraph properties accumulated layer by layer.
#[derive(Default)]
struct ParaAcc<'a> {
    keep_next: Option<bool>,
    keep_lines: Option<bool>,
    page_break_before: Option<bool>,
    widow_control: Option<bool>,
    numbering: Option<NumRef>,
    top: Option<&'a Border>,
    left: Option<&'a Border>,
    bottom: Option<&'a Border>,
    right: Option<&'a Border>,
    between: Option<&'a Border>,
    bar: Option<&'a Border>,
    shading: Option<&'a Shading>,
    tabs: BTreeMap<Twips, TabStop>,
    suppress_auto_hyphens: Option<bool>,
    space_before: Option<Twips>,
    space_before_auto: Option<bool>,
    space_after: Option<Twips>,
    space_after_auto: Option<bool>,
    line: Option<i32>,
    line_rule: Option<LineRule>,
    ind_left: Option<Twips>,
    ind_right: Option<Twips>,
    ind_first: Option<Twips>,
    contextual_spacing: Option<bool>,
    jc: Option<Justify>,
    outline_lvl: Option<u8>,
    bidi: Option<bool>,
}

fn set<T: Copy>(slot: &mut Option<T>, v: Option<T>) {
    if v.is_some() {
        *slot = v;
    }
}

impl<'a> ParaAcc<'a> {
    fn apply(&mut self, p: &'a ParaProps) {
        set(&mut self.keep_next, p.keep_next);
        set(&mut self.keep_lines, p.keep_lines);
        set(&mut self.page_break_before, p.page_break_before);
        set(&mut self.widow_control, p.widow_control);
        set(&mut self.numbering, p.numbering);
        if let Some(b) = &p.borders {
            let edge = |slot: &mut Option<&'a Border>, v: &'a Option<Border>| {
                if let Some(v) = v {
                    *slot = Some(v);
                }
            };
            edge(&mut self.top, &b.top);
            edge(&mut self.left, &b.left);
            edge(&mut self.bottom, &b.bottom);
            edge(&mut self.right, &b.right);
            edge(&mut self.between, &b.between);
            edge(&mut self.bar, &b.bar);
        }
        if let Some(s) = &p.shading {
            self.shading = Some(s);
        }
        if let Some(tabs) = &p.tabs {
            for t in tabs {
                if t.kind == TabKind::Clear {
                    self.tabs.remove(&t.pos);
                } else {
                    self.tabs.insert(t.pos, *t);
                }
            }
        }
        set(&mut self.suppress_auto_hyphens, p.suppress_auto_hyphens);
        set(&mut self.space_before, p.space_before);
        set(&mut self.space_before_auto, p.space_before_auto);
        set(&mut self.space_after, p.space_after);
        set(&mut self.space_after_auto, p.space_after_auto);
        set(&mut self.line, p.line);
        set(&mut self.line_rule, p.line_rule);
        set(&mut self.ind_left, p.ind_left);
        set(&mut self.ind_right, p.ind_right);
        // Hanging wins over firstLine within one layer; either replaces both from below.
        if let Some(h) = p.ind_hanging {
            self.ind_first = Some(h.saturating_neg());
        } else if let Some(f) = p.ind_first_line {
            self.ind_first = Some(f);
        }
        set(&mut self.contextual_spacing, p.contextual_spacing);
        set(&mut self.jc, p.jc);
        set(&mut self.outline_lvl, p.outline_lvl);
        set(&mut self.bidi, p.bidi);
    }
}

pub(crate) fn resolve_para_impl(
    doc: &Document,
    para: &ParaProps,
    table_style: Option<&str>,
    conds: CondSet,
) -> ResolvedPara {
    // Style lookups use an index from here on (built once per style sheet and thread).
    crate::lookup::index_styles(&doc.styles);
    let sheet = &*doc.styles;
    let mut acc = ParaAcc::default();
    acc.apply(&sheet.default_para);
    let chain = table_style_chain(sheet, table_style);
    for s in &chain {
        acc.apply(&s.para);
    }
    for f in cond_layers(&chain, conds) {
        acc.apply(&f.para);
    }
    let style = effective_para_style(sheet, para.style.as_deref());
    if let Some(style) = style {
        for s in chain_root_first(sheet, style) {
            acc.apply(&s.para);
        }
    }

    // Numbering: direct numPr beats the style's; numId 0 removes it.
    let num_ref = para.numbering.or(acc.numbering).filter(|n| n.num_id != 0);
    if num_ref.is_some() {
        // Numbering lookups (here and for the list label) use an index from here on.
        crate::lookup::index_numbering(&doc.numbering);
    }
    let level = num_ref.and_then(|n| doc.numbering.level(n.num_id, n.ilvl));
    if let Some(level) = level {
        let keep = acc.numbering;
        acc.apply(&level.para);
        acc.numbering = keep;
    }
    acc.apply(para);

    let effective_num = acc
        .numbering
        .filter(|n| n.num_id != 0 && doc.numbering.num(n.num_id).is_some());

    let style_id = match style {
        Some(s) => s.id.clone(),
        None => para.style.clone().unwrap_or_else(|| "Normal".to_owned()),
    };

    ResolvedPara {
        style: style_id,
        keep_next: acc.keep_next.unwrap_or(false),
        keep_lines: acc.keep_lines.unwrap_or(false),
        page_break_before: acc.page_break_before.unwrap_or(false),
        widow_control: acc.widow_control.unwrap_or(true),
        numbering: effective_num,
        space_before: acc.space_before.unwrap_or(0),
        space_before_auto: acc.space_before_auto.unwrap_or(false),
        space_after: acc.space_after.unwrap_or(0),
        space_after_auto: acc.space_after_auto.unwrap_or(false),
        line: acc.line.unwrap_or(240),
        line_rule: acc.line_rule.unwrap_or(LineRule::Auto),
        ind_left: acc.ind_left.unwrap_or(0),
        ind_right: acc.ind_right.unwrap_or(0),
        ind_first: acc.ind_first.unwrap_or(0),
        jc: acc.jc.unwrap_or(Justify::Left),
        contextual_spacing: acc.contextual_spacing.unwrap_or(false),
        outline_lvl: acc.outline_lvl.filter(|&l| l < 9),
        tabs: acc.tabs.into_values().collect(),
        shading_fill: acc.shading.and_then(|s| shading_rgb_impl(doc, s)),
        borders: ParaBorders {
            top: acc.top.cloned(),
            left: acc.left.cloned(),
            bottom: acc.bottom.cloned(),
            right: acc.right.cloned(),
            between: acc.between.cloned(),
            bar: acc.bar.cloned(),
        },
        bidi: acc.bidi.unwrap_or(false),
        suppress_auto_hyphens: acc.suppress_auto_hyphens.unwrap_or(false),
    }
}

// --- run resolution -----------------------------------------------------------------------

/// One `w:rFonts` slot: a theme reference beats an explicit name set at the same layer.
#[derive(Clone, Copy)]
enum FontSlot<'a> {
    Theme(ThemeFont),
    Name(&'a str),
}

fn merge_slot<'a>(
    slot: &mut Option<FontSlot<'a>>,
    name: &'a Option<String>,
    theme: Option<ThemeFont>,
) {
    if let Some(t) = theme {
        *slot = Some(FontSlot::Theme(t));
    } else if let Some(n) = name {
        *slot = Some(FontSlot::Name(n));
    }
}

/// How toggle properties of a layer combine with the value so far.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Toggle {
    /// docDefaults, table and paragraph styles, direct formatting.
    Absolute,
    /// Character styles: `true` flips the value, `false` leaves it.
    Xor,
}

#[derive(Default)]
struct RunAcc<'a> {
    ascii: Option<FontSlot<'a>>,
    h_ansi: Option<FontSlot<'a>>,
    east_asia: Option<FontSlot<'a>>,
    cs: Option<FontSlot<'a>>,
    bold: bool,
    italic: bool,
    caps: bool,
    small_caps: bool,
    strike: bool,
    dstrike: bool,
    hidden: bool,
    color: Option<&'a ColorRef>,
    char_spacing: Option<Twips>,
    scale: Option<u16>,
    kern: Option<HalfPoints>,
    position: Option<i16>,
    size: Option<HalfPoints>,
    highlight: Option<Highlight>,
    underline: Option<&'a Underline>,
    shading: Option<&'a Shading>,
    vert_align: Option<VertAlign>,
    rtl: Option<bool>,
    no_proof: Option<bool>,
    lang: Option<&'a str>,
    ligatures: Option<Ligatures>,
    contextual_alternates: Option<bool>,
}

fn toggle(value: &mut bool, layer: Option<bool>, mode: Toggle) {
    match (mode, layer) {
        (_, None) => {}
        (Toggle::Absolute, Some(v)) => *value = v,
        (Toggle::Xor, Some(true)) => *value = !*value,
        (Toggle::Xor, Some(false)) => {}
    }
}

impl<'a> RunAcc<'a> {
    fn apply(&mut self, r: &'a RunProps, mode: Toggle) {
        if let Some(f) = &r.fonts {
            merge_slot(&mut self.ascii, &f.ascii, f.ascii_theme);
            merge_slot(&mut self.h_ansi, &f.h_ansi, f.h_ansi_theme);
            merge_slot(&mut self.east_asia, &f.east_asia, f.east_asia_theme);
            merge_slot(&mut self.cs, &f.cs, f.cs_theme);
        }
        toggle(&mut self.bold, r.bold, mode);
        toggle(&mut self.italic, r.italic, mode);
        toggle(&mut self.caps, r.caps, mode);
        toggle(&mut self.small_caps, r.small_caps, mode);
        toggle(&mut self.strike, r.strike, mode);
        toggle(&mut self.dstrike, r.dstrike, mode);
        toggle(&mut self.hidden, r.hidden, mode);
        if let Some(c) = &r.color {
            self.color = Some(c);
        }
        set(&mut self.char_spacing, r.char_spacing);
        // Zero sizes/scales are invalid; such a layer leaves the inherited value.
        set(&mut self.scale, r.scale.filter(|&v| v > 0));
        set(&mut self.kern, r.kern);
        set(&mut self.position, r.position);
        set(&mut self.size, r.size.filter(|&v| v > 0));
        set(&mut self.highlight, r.highlight);
        if let Some(u) = &r.underline {
            self.underline = Some(u);
        }
        if let Some(s) = &r.shading {
            self.shading = Some(s);
        }
        set(&mut self.vert_align, r.vert_align);
        set(&mut self.rtl, r.rtl);
        set(&mut self.no_proof, r.no_proof);
        if let Some(l) = &r.lang {
            self.lang = Some(l);
        }
        set(&mut self.ligatures, r.ligatures);
        set(&mut self.contextual_alternates, r.contextual_alternates);
    }
}

fn font_name(doc: &Document, slot: Option<FontSlot<'_>>) -> String {
    let name = match slot {
        Some(FontSlot::Theme(t)) => doc.theme_font(t),
        Some(FontSlot::Name(n)) => n,
        None => FALLBACK_FONT,
    };
    if name.trim().is_empty() {
        FALLBACK_FONT.to_owned()
    } else {
        name.to_owned()
    }
}

pub(crate) fn resolve_run_impl(
    doc: &Document,
    para_style: Option<&str>,
    run: &RunProps,
    table_style: Option<&str>,
    conds: CondSet,
) -> ResolvedRun {
    crate::lookup::index_styles(&doc.styles);
    let sheet = &*doc.styles;
    let mut acc = RunAcc::default();
    acc.apply(&sheet.default_run, Toggle::Absolute);
    let chain = table_style_chain(sheet, table_style);
    for s in &chain {
        acc.apply(&s.run, Toggle::Absolute);
    }
    for f in cond_layers(&chain, conds) {
        acc.apply(&f.run, Toggle::Absolute);
    }
    if let Some(style) = effective_para_style(sheet, para_style) {
        for s in chain_root_first(sheet, style) {
            acc.apply(&s.run, Toggle::Absolute);
        }
    }
    let char_style = run
        .style
        .as_deref()
        .and_then(|id| effective_char_style(sheet, id));
    if let Some(cs) = char_style {
        for s in chain_root_first(sheet, cs) {
            acc.apply(&s.run, Toggle::Xor);
        }
    }
    acc.apply(run, Toggle::Absolute);

    let underline = acc
        .underline
        .map(|u| u.style.clone())
        .unwrap_or(UnderlineStyle::None);
    let underline_color = acc
        .underline
        .and_then(|u| u.color.as_ref())
        .and_then(|c| color_rgb_impl(doc, c));

    ResolvedRun {
        font_ascii: font_name(doc, acc.ascii),
        font_h_ansi: font_name(doc, acc.h_ansi),
        font_east_asia: font_name(doc, acc.east_asia),
        font_cs: font_name(doc, acc.cs),
        bold: acc.bold,
        italic: acc.italic,
        caps: acc.caps,
        small_caps: acc.small_caps,
        strike: acc.strike,
        dstrike: acc.dstrike,
        hidden: acc.hidden,
        color: acc.color.and_then(|c| color_rgb_impl(doc, c)),
        size: acc.size.unwrap_or(FALLBACK_SIZE),
        char_spacing: acc.char_spacing.unwrap_or(0),
        scale: acc.scale.unwrap_or(100),
        kern: acc.kern.filter(|&k| k > 0),
        position: acc.position.unwrap_or(0),
        highlight: acc.highlight.filter(|h| *h != Highlight::None),
        underline,
        underline_color,
        shading_fill: acc.shading.and_then(|s| shading_rgb_impl(doc, s)),
        vert_align: acc.vert_align.unwrap_or(VertAlign::Baseline),
        rtl: acc.rtl.unwrap_or(false),
        no_proof: acc.no_proof.unwrap_or(false),
        lang: acc.lang.map(str::to_owned),
        ligatures: acc
            .ligatures
            .map(Ligatures::features)
            .unwrap_or((false, false, false, false)),
        contextual_alternates: acc.contextual_alternates.unwrap_or(false),
        char_style: char_style.map(|s| s.id.clone()),
    }
}

// --- colours ------------------------------------------------------------------------------

/// Index into `Theme::colors` for a theme colour, using the default clrSchemeMapping.
pub fn theme_color_slot(c: ThemeColor) -> usize {
    match c {
        ThemeColor::Dark1 | ThemeColor::Text1 => 0,
        ThemeColor::Light1 | ThemeColor::Background1 => 1,
        ThemeColor::Dark2 | ThemeColor::Text2 => 2,
        ThemeColor::Light2 | ThemeColor::Background2 => 3,
        ThemeColor::Accent1 => 4,
        ThemeColor::Accent2 => 5,
        ThemeColor::Accent3 => 6,
        ThemeColor::Accent4 => 7,
        ThemeColor::Accent5 => 8,
        ThemeColor::Accent6 => 9,
        ThemeColor::Hyperlink => 10,
        ThemeColor::FollowedHyperlink => 11,
    }
}

impl Theme {
    /// Base RGB of a theme colour slot (before tint/shade).
    pub fn color(&self, c: ThemeColor) -> Rgb {
        self.colors[theme_color_slot(c)] & 0xFF_FFFF
    }
}

pub(crate) fn color_rgb_impl(doc: &Document, c: &ColorRef) -> Option<Rgb> {
    if let Some(t) = c.theme {
        return Some(tint_shade_impl(doc.theme.color(t.color), t.tint, t.shade));
    }
    match c.val {
        ColorVal::Auto => None,
        ColorVal::Rgb(v) => Some(v & 0xFF_FFFF),
    }
}

/// `pctN` pattern percentages (`pct12` = 12.5%).
fn pattern_percent(pattern: &str) -> Option<f64> {
    match pattern {
        "solid" => Some(100.0),
        "pct12" => Some(12.5),
        "pct37" => Some(37.5),
        "pct62" => Some(62.5),
        "pct87" => Some(87.5),
        p => p
            .strip_prefix("pct")
            .and_then(|n| n.parse::<f64>().ok())
            .filter(|v| (0.0..=100.0).contains(v)),
    }
}

pub(crate) fn shading_rgb_impl(doc: &Document, shd: &Shading) -> Option<Rgb> {
    if shd.pattern == "nil" {
        return None;
    }
    let fill = color_rgb_impl(doc, &shd.fill);
    let Some(pct) = pattern_percent(&shd.pattern).filter(|p| *p > 0.0) else {
        // clear, stripes, crosses...: paint the fill only.
        return fill;
    };
    // An auto pattern colour is black, an auto fill is the white page.
    let fg = color_rgb_impl(doc, &shd.color).unwrap_or(0x000000);
    let bg = fill.unwrap_or(0xFF_FFFF);
    let a = pct / 100.0;
    let mix = |shift: u32| -> u32 {
        let f = ((fg >> shift) & 0xFF) as f64;
        let b = ((bg >> shift) & 0xFF) as f64;
        ((f * a + b * (1.0 - a)).round().clamp(0.0, 255.0) as u32) << shift
    };
    Some(mix(16) | mix(8) | mix(0))
}

fn rgb_to_hsl(rgb: Rgb) -> (f64, f64, f64) {
    let r = ((rgb >> 16) & 0xFF) as f64 / 255.0;
    let g = ((rgb >> 8) & 0xFF) as f64 / 255.0;
    let b = (rgb & 0xFF) as f64 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l <= 0.5 {
        d / (max + min)
    } else {
        d / (2.0 - max - min)
    };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

fn hue_to_channel(p: f64, q: f64, t: f64) -> f64 {
    let t = if t < 0.0 {
        t + 1.0
    } else if t > 1.0 {
        t - 1.0
    } else {
        t
    };
    if t < 1.0 / 6.0 {
        p + (q - p) * 6.0 * t
    } else if t < 0.5 {
        q
    } else if t < 2.0 / 3.0 {
        p + (q - p) * (2.0 / 3.0 - t) * 6.0
    } else {
        p
    }
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> Rgb {
    let (r, g, b) = if s == 0.0 {
        (l, l, l)
    } else {
        let q = if l < 0.5 {
            l * (1.0 + s)
        } else {
            l + s - l * s
        };
        let p = 2.0 * l - q;
        (
            hue_to_channel(p, q, h + 1.0 / 3.0),
            hue_to_channel(p, q, h),
            hue_to_channel(p, q, h - 1.0 / 3.0),
        )
    };
    // Word floors each channel; the epsilon absorbs binary rounding of exact results
    // (e.g. 255 * (1 - 165/255) must be 90, not 89.999...).
    let channel = |v: f64| -> u32 { (v * 255.0 + 1e-9).floor().clamp(0.0, 255.0) as u32 };
    (channel(r) << 16) | (channel(g) << 8) | channel(b)
}

/// MS-OE376 theme tint/shade: change HSL luminance only, floor the channels.
///
/// * shade `s`: `L' = L * s / 255`
/// * tint `t`: `L' = L * t / 255 + (1 - t / 255)`
///
/// `0xFF` is the identity for both. When both a real tint and a real shade are given,
/// Word applies the tint (research/word-features.md §3.3); a tint of `FF` alongside a
/// shade (as Word for the web writes for Heading 1) leaves the shade in effect.
pub(crate) fn tint_shade_impl(rgb: Rgb, tint: Option<u8>, shade: Option<u8>) -> Rgb {
    let rgb = rgb & 0xFF_FFFF;
    let tint = tint.filter(|&t| t != 0xFF);
    let shade = shade.filter(|&s| s != 0xFF);
    if tint.is_none() && shade.is_none() {
        return rgb;
    }
    let (h, s, l) = rgb_to_hsl(rgb);
    let l = match (tint, shade) {
        (Some(t), _) => {
            let f = t as f64 / 255.0;
            l * f + (1.0 - f)
        }
        (None, Some(sh)) => l * (sh as f64 / 255.0),
        (None, None) => l,
    };
    hsl_to_rgb(h, s, l.clamp(0.0, 1.0))
}

// --- list labels --------------------------------------------------------------------------

/// The level definition in effect for (num, ilvl): a `lvlOverride/lvl` first, then the
/// abstract definition (following `numStyleLink`).
fn effective_level<'a>(
    numbering: &'a Numbering,
    num: &'a Num,
    abs: &'a AbstractNum,
    ilvl: u8,
) -> Option<&'a Level> {
    numbering
        .override_of(num, ilvl)
        .and_then(|o| o.level.as_ref())
        .or_else(|| numbering.level_of(abs, ilvl))
        .or_else(|| {
            numbering
                .abstract_num(num.abstract_id)
                .and_then(|a| numbering.level_of(a, ilvl))
        })
}

/// Start value of a level in a num: `startOverride` first, then the level's `w:start`
/// (ST_DecimalNumber default 0).
fn level_start(numbering: &Numbering, num: &Num, abs: &AbstractNum, ilvl: u8) -> u32 {
    numbering
        .override_of(num, ilvl)
        .and_then(|o| o.start_override)
        .or_else(|| effective_level(numbering, num, abs, ilvl).and_then(|l| l.start))
        .unwrap_or(0)
}

/// Whether advancing level `advanced` restarts deeper level `deeper` (`lvlRestart`).
fn restarts(level: Option<&Level>, deeper: u8, advanced: u8) -> bool {
    match level.and_then(|l| l.restart) {
        Some(0) => false,
        // One-based "restart after level k"; a k that is not above `deeper` is ignored.
        Some(k) if k <= deeper => advanced < k,
        _ => true,
    }
}

pub(crate) fn next_list_label(
    counters: &mut ListCounters,
    numbering: &Numbering,
    num_id: u32,
    ilvl: u8,
) -> Option<ListLabel> {
    const LEVELS: usize = 9;
    if num_id == 0 || ilvl as usize >= LEVELS {
        return None;
    }
    let num = numbering.num(num_id)?;
    let abs = numbering.resolve_abstract(num.abstract_id)?;
    let level = effective_level(numbering, num, abs, ilvl)?;
    let key = abs.id;

    let slots = counters.counters.entry(key).or_insert([None; LEVELS]);
    // The first paragraph of a num restarts every level it overrides.
    if counters.started_nums.insert(num_id) {
        for o in num.overrides.iter().filter(|o| o.start_override.is_some()) {
            if let Some(slot) = slots.get_mut(o.ilvl as usize) {
                *slot = None;
            }
        }
    }

    let i = ilvl as usize;
    let value = match slots[i] {
        None => level_start(numbering, num, abs, ilvl),
        Some(v) => v.saturating_add(1),
    };
    slots[i] = Some(value);
    for d in (ilvl + 1)..(LEVELS as u8) {
        if restarts(effective_level(numbering, num, abs, d), d, ilvl) {
            slots[d as usize] = None;
        }
    }
    let current = *slots;

    let text = if level.num_fmt == NumFmt::Bullet {
        level.text.clone()
    } else {
        let mut out = String::with_capacity(level.text.len() + 4);
        let mut chars = level.text.chars().peekable();
        while let Some(c) = chars.next() {
            let digit = chars
                .peek()
                .and_then(|d| d.to_digit(10))
                .filter(|d| (1..=9).contains(d));
            match (c, digit) {
                ('%', Some(k)) => {
                    chars.next();
                    let lvl = (k - 1) as u8;
                    let n = current[lvl as usize]
                        .unwrap_or_else(|| level_start(numbering, num, abs, lvl));
                    let fmt = if level.is_legal {
                        NumFmt::Decimal
                    } else {
                        effective_level(numbering, num, abs, lvl)
                            .map(|l| l.num_fmt.clone())
                            .unwrap_or(NumFmt::Decimal)
                    };
                    out.push_str(&format_number(n, &fmt));
                }
                _ => out.push(c),
            }
        }
        out
    };

    Some(ListLabel {
        text,
        run: level.run.clone(),
        suffix: level.suffix,
        jc: level.jc,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tint_identity() {
        assert_eq!(tint_shade_impl(0x123456, None, None), 0x123456);
        assert_eq!(tint_shade_impl(0x123456, Some(0xFF), Some(0xFF)), 0x123456);
        assert_eq!(tint_shade_impl(0xFF123456, None, None), 0x123456);
    }

    #[test]
    fn hsl_round_trip_greys() {
        for v in [0u32, 1, 127, 128, 254, 255] {
            let rgb = v << 16 | v << 8 | v;
            let (h, s, l) = rgb_to_hsl(rgb);
            assert_eq!(hsl_to_rgb(h, s, l), rgb);
        }
    }

    #[test]
    fn restart_rules() {
        let mut lvl = Level {
            ilvl: 2,
            start: Some(1),
            num_fmt: NumFmt::Decimal,
            restart: None,
            p_style: None,
            is_legal: false,
            suffix: Default::default(),
            text: "%3.".into(),
            pic_bullet_id: None,
            jc: Justify::Left,
            para: ParaProps::default(),
            run: RunProps::default(),
            extra: Vec::new(),
        };
        assert!(restarts(Some(&lvl), 2, 0));
        assert!(restarts(Some(&lvl), 2, 1));
        lvl.restart = Some(0);
        assert!(!restarts(Some(&lvl), 2, 1));
        lvl.restart = Some(1);
        assert!(restarts(Some(&lvl), 2, 0));
        assert!(!restarts(Some(&lvl), 2, 1));
        // A restart level that is not above this one is ignored.
        lvl.restart = Some(5);
        assert!(restarts(Some(&lvl), 2, 1));
    }

    #[test]
    fn shading_patterns() {
        let doc = crate::template::new_blank_document(crate::template::Paper::Letter);
        let clear = Shading::fill(0xFFFF00);
        assert_eq!(doc.shading_rgb(&clear), Some(0xFFFF00));
        let nil = Shading {
            pattern: "nil".into(),
            ..Shading::fill(0xFFFF00)
        };
        assert_eq!(doc.shading_rgb(&nil), None);
        let auto = Shading {
            pattern: "clear".into(),
            color: ColorRef::AUTO,
            fill: ColorRef::AUTO,
        };
        assert_eq!(doc.shading_rgb(&auto), None);
        let pct = Shading {
            pattern: "pct10".into(),
            color: ColorRef::AUTO,
            fill: ColorRef::AUTO,
        };
        assert_eq!(doc.shading_rgb(&pct), Some(0xE6E6E6));
        let solid = Shading {
            pattern: "solid".into(),
            color: ColorRef::rgb(0x112233),
            fill: ColorRef::AUTO,
        };
        assert_eq!(doc.shading_rgb(&solid), Some(0x112233));
    }
}
