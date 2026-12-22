//! Paragraph layout: itemisation by run and font (with fallback and symbol-font recoding),
//! caps transforms, shaping, UAX #14 line breaking, tabs and leaders, list labels,
//! justification, Word line heights and the paint items of every line.
//!
//! The result ([`ParaLayout`]) is independent of the page: lines are relative to the
//! container's left edge (column or cell content box) and their own top, so the cache can
//! reuse it wherever the paragraph lands.

use std::sync::Arc;

use aw_model::{
    BlockPath, CH_COLUMN_BREAK, CH_LINE_BREAK, CH_NB_HYPHEN, CH_OBJECT, CH_PAGE_BREAK,
    CH_SOFT_HYPHEN, CH_TAB, Document, FieldKind, Hyperlink, ImageId, InlineObject, Justify,
    LevelSuffix, LineRule, ListLabel, MarkerKind, NoteId, NumFmt, Paragraph, ResolvedPara,
    ResolvedRun, RevisionKind, Rgb, StoryId, TabKind, TabLeader, UnderlineStyle, VertAlign,
    emu_to_pt, format_field_number, format_number,
};
use aw_text::{FaceId, FontSystem, LineMetrics, ShapeFeatures};
use unicode_segmentation::UnicodeSegmentation;

use crate::frag::Frag;
use crate::text::TextCache;
use crate::util::{COMMENT_FILL, EPS, Edge, auto_color, clamp_len, pos_len, tw};
use crate::{
    GlyphRun, Item, LayoutOptions, LineBox, LineStyle, MarkKind, ObjectBox, PlacedGlyph, Rect,
};

/// Superscript/subscript size factor and offsets (research/GAPS.md §3.5).
const SUPER_SCALE: f32 = 0.58;
const SUPER_RAISE: f32 = 0.33;
const SUB_LOWER: f32 = 0.08;
/// Small caps size factor.
const SMALL_CAPS_SCALE: f32 = 0.8;
/// Longest look-ahead (units) for right/centre/decimal tab segments.
const TAB_LOOKAHEAD: usize = 2048;

/// Word's vertical metrics (ascent, descent; em) of the symbol-encoded fonts it ships.
/// Documents name them for bullets (Symbol U+F0B7 is Word's default bullet) and `w:sym`
/// characters; we draw those glyphs from a Unicode substitute whose own metrics differ, but
/// the line must be as tall as in Word. Symbol, measured in Word for the web: a line with a
/// 10 pt Symbol bullet is 0.48 pt taller than a plain Calibri 10 pt line at 1.2 line
/// spacing (a 0.99 em ascent; the descent stays below Calibri's 0.27 em).
const WORD_SYMBOL_METRICS: &[(&str, f32, f32)] =
    &[("Symbol", 0.992, 0.222), ("Symbol MT", 0.992, 0.222)];

/// Line metrics of a text segment: the font system's (Word's metric for the requested
/// family when it knows it), or Word's own metrics of a symbol-encoded font.
fn seg_metrics(fonts: &FontSystem, face: FaceId, size: f32, family: &str) -> LineMetrics {
    let lm = fonts.line_metrics(face, size, family);
    let name = family.trim().trim_start_matches('@');
    match WORD_SYMBOL_METRICS
        .iter()
        .find(|(n, _, _)| n.eq_ignore_ascii_case(name))
    {
        Some(&(_, asc, desc)) if size.is_finite() && size > 0.0 => LineMetrics {
            ascent: asc * size,
            descent: desc * size,
            single: (asc + desc) * size,
            ..lm
        },
        _ => lm,
    }
}

/// Room (above, below) a run's text effects add to its line. Word grows a line that
/// carries a `w14:shadow` text effect by the shadow's vertical offset (`dist`·sin `dir`):
/// below the text for a shadow that falls down, above it for one that rises, on top of the
/// line spacing (Word for the web: 3 pt at 45° makes single, 1.2 and 1.5-spaced lines
/// 2.1 pt taller). The run's own formatting wins over its character and paragraph styles.
fn text_effect_extent(
    doc: &Document,
    pstyle: Option<&str>,
    props: &aw_model::RunProps,
) -> (f32, f32) {
    let sheet = &doc.styles;
    let mut layers: Vec<&[aw_model::OpaqueXml]> = vec![&props.extra];
    if let Some(cs) = props.style.as_deref() {
        layers.extend(sheet.chain(cs).into_iter().map(|s| s.run.extra.as_slice()));
    }
    if let Some(ps) = pstyle {
        layers.extend(sheet.chain(ps).into_iter().map(|s| s.run.extra.as_slice()));
    }
    layers.push(&sheet.default_run.extra);
    for layer in layers {
        for x in layer {
            if let Some(off) = shadow_offset(x) {
                return if off >= 0.0 { (0.0, off) } else { (-off, 0.0) };
            }
        }
    }
    (0.0, 0.0)
}

/// Namespace of the Word 2010 text effects.
const W14_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordml";

/// Vertical offset in points (positive = down) of a `w14:shadow` element in `x`, if any.
fn shadow_offset(x: &aw_model::OpaqueXml) -> Option<f32> {
    let prefix =
        x.ns.iter()
            .find(|(_, uri)| uri == W14_NS)
            .map_or("w14", |(p, _)| p.as_str());
    let open = format!("<{prefix}:shadow");
    let at = x.xml.find(&open)?;
    let rest = &x.xml[at + open.len()..];
    // Only `<w14:shadow ...>` / `<w14:shadow/>`, not a longer element name.
    if !rest.starts_with([' ', '\t', '\n', '\r', '/', '>']) {
        return None;
    }
    let tag = &rest[..rest.find('>').unwrap_or(rest.len())];
    let attr = |name: &str| -> Option<f64> {
        let key = format!("{prefix}:{name}=");
        let i = tag.find(&key)? + key.len();
        let q = tag[i..]
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\''))?;
        let v = &tag[i + 1..];
        v[..v.find(q)?].trim().parse::<f64>().ok()
    };
    // EMU and 60000ths of a degree.
    let dist = attr("dist").unwrap_or(0.0) / 12_700.0;
    let dir = attr("dir").unwrap_or(0.0) / 60_000.0;
    let off = (dist * dir.to_radians().sin()) as f32;
    Some(if off.is_finite() {
        off.clamp(-100.0, 100.0)
    } else {
        0.0
    })
}

// ---------------------------------------------------------------------------
// Public (crate) types
// ---------------------------------------------------------------------------

/// Numbers fed to PAGE / NUMPAGES / SECTIONPAGES fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct FieldNums {
    pub page: u32,
    pub pages: u32,
    pub section_pages: u32,
    /// `w:pgNumType w:fmt` of the section the field is in.
    pub fmt: Option<String>,
}

/// Inputs to a paragraph's layout that come from its context in the story rather than
/// from the paragraph itself. Part of the cache key.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ParaCtx {
    /// List label computed in document order.
    pub label: Option<ListLabel>,
    /// Display numbers of the footnote/endnote references in this paragraph, in order.
    pub note_numbers: Vec<u32>,
    /// A comment range is open at the start of the paragraph.
    pub comment_open: bool,
    /// Field values (only for paragraphs that contain fields).
    pub fields: Option<FieldNums>,
    /// Same borders as the previous / next paragraph of the container (one box).
    pub border_prev: bool,
    pub border_next: bool,
}

impl ParaCtx {
    pub(crate) fn hash_into(&self, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        match &self.label {
            Some(l) => {
                1u8.hash(h);
                l.text.hash(h);
                l.run.hash(h);
                l.suffix.hash(h);
                l.jc.hash(h);
            }
            None => 0u8.hash(h),
        }
        self.note_numbers.hash(h);
        self.comment_open.hash(h);
        self.fields.hash(h);
        self.border_prev.hash(h);
        self.border_next.hash(h);
    }
}

/// A page-level break requested after a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FlowBreak {
    Page,
    Column,
}

/// One laid-out line, relative to (container left, line top).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PLine {
    pub height: f32,
    pub frag: Frag,
    pub brk: Option<FlowBreak>,
    /// Footnotes referenced on this line (their text must land on the same page).
    pub notes: Vec<NoteId>,
    /// The line contains tracked changes (change bar).
    pub revised: bool,
    /// `(outline level, text)` on the first line of a heading paragraph.
    pub heading: Option<(u8, String)>,
}

/// Paragraph borders and shading, drawn when the lines are placed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ParaDeco {
    /// Text extents (container-relative) between the indents.
    pub left: f32,
    pub right: f32,
    pub fill: Option<Rgb>,
    pub top: Option<Edge>,
    pub bottom: Option<Edge>,
    pub left_edge: Option<Edge>,
    pub right_edge: Option<Edge>,
    /// Same borders as the previous paragraph: the box continues through the gap above.
    pub join_prev: bool,
}

/// A paragraph laid out at one width.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ParaLayout {
    pub lines: Vec<PLine>,
    /// Space before/after in points.
    pub before: f32,
    pub after: f32,
    pub contextual: bool,
    /// Paragraph style id (spacing collapse compares styles).
    pub style: String,
    pub keep_next: bool,
    pub keep_lines: bool,
    pub widow_control: bool,
    pub page_break_before: bool,
    pub deco: Option<ParaDeco>,
    /// The paragraph contains PAGE/NUMPAGES/SECTIONPAGES fields.
    pub has_fields: bool,
}

impl ParaLayout {
    /// Sum of line heights.
    pub(crate) fn lines_height(&self) -> f32 {
        self.lines.iter().map(|l| l.height).sum()
    }
}

/// Environment shared by every paragraph of one story.
pub(crate) struct Env<'a> {
    pub doc: &'a Document,
    pub fonts: &'a FontSystem,
    pub opts: &'a LayoutOptions,
    pub story: StoryId,
    /// Number shown by `NoteNumber` objects (in a note's own text) and whether the
    /// story is an endnote (lower-roman numbering).
    pub note_number: Option<(u32, bool)>,
}

/// One paragraph to lay out.
pub(crate) struct ParaSpec<'a> {
    pub para: &'a Paragraph,
    pub rp: &'a ResolvedPara,
    pub path: BlockPath,
    /// Container width in points.
    pub width: f32,
    pub table_style: Option<&'a str>,
    /// The table-style regions (header row, bands ...) of the cell the paragraph is in.
    pub conds: aw_model::CondSet,
    /// Shading behind the paragraph (cell shading), for `auto` text colour.
    pub bg: Option<Rgb>,
    /// Last paragraph of a table cell (the end mark is ¤, not ¶).
    pub cell_end: bool,
    pub ctx: &'a ParaCtx,
}

// ---------------------------------------------------------------------------
// Runs
// ---------------------------------------------------------------------------

/// A span with everything layout needs resolved.
struct RunInfo {
    start: u32,
    end: u32,
    rr: ResolvedRun,
    /// Not drawn and zero width (hidden text, deleted revision).
    invisible: bool,
    /// Hidden text shown because "show hidden text" is on (dotted underline).
    hidden_shown: bool,
    link: Option<Arc<Hyperlink>>,
    revised: bool,
    color: Rgb,
    /// Point size before super/subscript scaling.
    base_size: f32,
    /// Effective point size.
    size: f32,
    /// Baseline raise in points (positive = up).
    rise: f32,
    features: ShapeFeatures,
    faces: [Option<FaceId>; 4],
    symbol: [bool; 4],
    /// Room (above, below) the run's text effects add to its line.
    effect: (f32, f32),
}

/// Bidirectional formatting characters (marks, embeddings, overrides, isolates): invisible
/// and zero-width in Word. They only steer the bidi algorithm, which reads them from the
/// text, so layout skips them; otherwise font fallback would pick a face that has them
/// and that face's taller line metrics would grow the line.
fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn is_symbol_family(name: &str) -> bool {
    let n = name.trim().trim_start_matches('@').to_ascii_lowercase();
    matches!(
        n.as_str(),
        "symbol" | "symbol mt" | "wingdings" | "wingdings 2" | "wingdings 3" | "webdings"
    )
}

fn slot_of(rr: &ResolvedRun, ch: char) -> usize {
    let f: *const str = rr.font_for(ch);
    if std::ptr::eq(f, rr.font_ascii.as_str()) {
        0
    } else if std::ptr::eq(f, rr.font_h_ansi.as_str()) {
        1
    } else if std::ptr::eq(f, rr.font_east_asia.as_str()) {
        2
    } else {
        3
    }
}

fn slot_family(rr: &ResolvedRun, slot: usize) -> &str {
    match slot {
        0 => &rr.font_ascii,
        1 => &rr.font_h_ansi,
        2 => &rr.font_east_asia,
        _ => &rr.font_cs,
    }
}

impl RunInfo {
    #[allow(clippy::too_many_arguments)]
    fn new(
        doc: &Document,
        opts: &LayoutOptions,
        rr: ResolvedRun,
        start: u32,
        end: u32,
        link: Option<Arc<Hyperlink>>,
        rev: Option<RevisionKind>,
        outer_bg: Option<Rgb>,
    ) -> Self {
        let deleted = rev == Some(RevisionKind::Delete);
        let invisible = deleted || (rr.hidden && !opts.show_hidden_text);
        let hidden_shown = rr.hidden && opts.show_hidden_text && !deleted;
        let base_size = (rr.size_pt()).clamp(0.5, 1638.0);
        let pos = f32::from(rr.position) / 2.0;
        let (size, rise) = match rr.vert_align {
            VertAlign::Baseline => (base_size, pos),
            VertAlign::Superscript => (base_size * SUPER_SCALE, base_size * SUPER_RAISE + pos),
            VertAlign::Subscript => (base_size * SUPER_SCALE, pos - base_size * SUB_LOWER),
        };
        // OpenType typography (ligatures, contextual alternates) needs Word 2010+ mode;
        // pair kerning ("Kerning for fonts") predates it and works in every mode.
        let open_type = doc.settings.compat_mode >= 14;
        let (liga, clig, hlig, dlig) = rr.ligatures;
        let features = ShapeFeatures {
            kern: rr.kern.is_some_and(|k| rr.size >= k),
            liga: open_type && liga,
            clig: open_type && clig,
            calt: open_type && rr.contextual_alternates,
            hlig: open_type && hlig,
            dlig: open_type && dlig,
            extra: Vec::new(),
            rtl: false,
        };
        let bg = rr.shading_fill.or(outer_bg);
        let color = rr.color.unwrap_or_else(|| auto_color(bg));
        let symbol = [
            is_symbol_family(&rr.font_ascii),
            is_symbol_family(&rr.font_h_ansi),
            is_symbol_family(&rr.font_east_asia),
            is_symbol_family(&rr.font_cs),
        ];
        RunInfo {
            start,
            end,
            invisible,
            hidden_shown,
            link,
            revised: rev.is_some(),
            color,
            base_size,
            size,
            rise,
            features,
            faces: [None; 4],
            symbol,
            effect: (0.0, 0.0),
            rr,
        }
    }

    fn face(&mut self, fonts: &FontSystem, slot: usize) -> FaceId {
        if let Some(f) = self.faces[slot] {
            return f;
        }
        let f = fonts.resolve(slot_family(&self.rr, slot), self.rr.bold, self.rr.italic);
        self.faces[slot] = Some(f);
        f
    }

    /// Metrics of the run's Latin font at the effective size, shifted by the raise.
    fn base_metrics(&mut self, fonts: &FontSystem) -> (f32, f32, LineMetrics) {
        let face = self.face(fonts, 0);
        let lm = fonts.line_metrics(face, self.size, &self.rr.font_ascii);
        (lm.ascent + self.rise, (lm.descent - self.rise).max(0.0), lm)
    }
}

// ---------------------------------------------------------------------------
// Segments
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BreakKind {
    Line,
    Page,
    Column,
}

#[derive(Clone, Copy, Debug)]
struct G {
    gid: u16,
    /// Source byte offset of the char this glyph's cluster starts at.
    src: u32,
    /// Offset from that char's pen position (preceding glyphs of the same char).
    dx: f32,
    x_off: f32,
    y_off: f32,
    adv: f32,
    /// Transformed-text byte range of the cluster.
    ts: u32,
    te: u32,
    /// Source byte offset where the cluster ends.
    src_end: u32,
}

struct TextSeg {
    face: FaceId,
    size: f32,
    rise: f32,
    lm: LineMetrics,
    /// Text as shaped (after caps transform, symbol recoding, field evaluation).
    text: String,
    /// Source byte offset for every byte of `text`.
    t2s: Vec<u32>,
    glyphs: Vec<G>,
    synthetic_bold: bool,
    synthetic_italic: bool,
    /// Shaped right-to-left (glyphs in visual order); drawn mirrored within its span.
    rtl: bool,
    /// `glyphs` are sorted by source offset, so a line's glyphs are found by binary
    /// search (a long single-run paragraph would otherwise be scanned once per line).
    sorted: bool,
}

impl TextSeg {
    /// Glyphs whose source character lies in `a..b`, in visual order.
    fn glyphs_in(&self, a: u32, b: u32) -> Vec<&G> {
        if self.sorted {
            let lo = self.glyphs.partition_point(|g| g.src < a);
            let hi = lo + self.glyphs[lo..].partition_point(|g| g.src < b);
            self.glyphs[lo..hi].iter().collect()
        } else {
            self.glyphs
                .iter()
                .filter(|g| g.src >= a && g.src < b)
                .collect()
        }
    }
}

enum SegKind {
    Text(Box<TextSeg>),
    Tab,
    Break(BreakKind),
    Image {
        w: f32,
        h: f32,
        image: Option<ImageId>,
    },
    Placeholder {
        w: f32,
        h: f32,
    },
    /// Invisible or zero-width characters.
    Skip,
}

struct Seg {
    start: u32,
    end: u32,
    run: usize,
    kind: SegKind,
    /// Footnote referenced by this object.
    note: Option<NoteId>,
}

/// Builds text segments while walking characters.
struct Pending {
    run: usize,
    face: FaceId,
    factor_bits: u32,
    family: String,
    start: u32,
    end: u32,
    text: String,
    t2s: Vec<u32>,
    size: f32,
    rise: f32,
    rtl: bool,
}

/// Choose face and output characters for `ch` in `run`. Returns
/// (face, transformed chars, size factor, family for metrics).
fn pick(
    fonts: &FontSystem,
    tc: &mut TextCache,
    run: &mut RunInfo,
    ch: char,
    transform_case: bool,
) -> (FaceId, CharOut, f32, String) {
    let slot = slot_of(&run.rr, ch);
    if run.symbol[slot] {
        let fam = slot_family(&run.rr, slot).to_owned();
        let (face, mapped) = fonts.resolve_symbol(&fam, ch, run.rr.bold, run.rr.italic);
        // The symbol font's name, so the line gets Word's metrics of that font.
        return (face, CharOut::One(mapped), 1.0, fam);
    }
    let base = run.face(fonts, slot);
    let mut c = ch;
    if c == CH_NB_HYPHEN && !tc.covers(fonts, base, c) {
        c = '-';
    } else if c == '\u{00A0}' && !tc.covers(fonts, base, c) {
        c = ' ';
    }
    let (out, factor) = if transform_case && run.rr.caps {
        (CharOut::upper(c), 1.0)
    } else if transform_case && run.rr.small_caps && c.is_lowercase() {
        (CharOut::upper(c), SMALL_CAPS_SCALE)
    } else {
        (CharOut::One(c), 1.0)
    };
    let probe = out.first();
    let face = if probe.is_whitespace() {
        base
    } else {
        tc.face_for(fonts, base, probe)
    };
    let family = if face == base {
        slot_family(&run.rr, slot).to_owned()
    } else {
        tc.meta(fonts, face).family.clone()
    };
    (face, out, factor, family)
}

/// One char or its upper-case expansion.
enum CharOut {
    One(char),
    Many(Vec<char>),
}

impl CharOut {
    fn upper(c: char) -> Self {
        let mut it = c.to_uppercase();
        match (it.next(), it.next()) {
            (Some(a), None) => CharOut::One(a),
            (Some(a), Some(b)) => {
                let mut v = vec![a, b];
                v.extend(it);
                CharOut::Many(v)
            }
            _ => CharOut::One(c),
        }
    }

    fn first(&self) -> char {
        match self {
            CharOut::One(c) => *c,
            CharOut::Many(v) => v[0],
        }
    }

    fn push_into(&self, s: &mut String, t2s: &mut Vec<u32>, src: u32) {
        let mut push = |c: char| {
            s.push(c);
            for _ in 0..c.len_utf8() {
                t2s.push(src);
            }
        };
        match self {
            CharOut::One(c) => push(*c),
            CharOut::Many(v) => v.iter().copied().for_each(push),
        }
    }
}

/// Shape a text segment word by word (cache friendly), distribute cluster advances over
/// source characters into `cadv` (indexed by source byte) and fill `glyphs`.
fn shape_seg(
    fonts: &FontSystem,
    seg: &mut TextSeg,
    features: &ShapeFeatures,
    src_end: u32,
    mut dist: Option<(&str, &mut [f32])>,
    spacing: f32,
) {
    let text = seg.text.as_str();
    let tlen = text.len() as u32;
    let mut chunks: Vec<(usize, usize)> = Vec::new();
    let mut start = 0usize;
    let mut prev_space = false;
    if !seg.rtl {
        // Word by word, so the shaping cache serves repeated words.
        for (i, c) in text.char_indices() {
            let sp = c == ' ';
            if prev_space && !sp {
                chunks.push((start, i));
                start = i;
            }
            prev_space = sp;
        }
    }
    if start < text.len() {
        chunks.push((start, text.len()));
    }
    let src_at = |t: u32| -> u32 {
        if t >= tlen {
            src_end
        } else {
            seg.t2s[t as usize]
        }
    };
    let mut glyphs: Vec<G> = Vec::with_capacity(text.len());
    for (a, b) in chunks {
        let shaped = fonts.shape(seg.face, seg.size, &text[a..b], features);
        // Distinct cluster starts, sorted, to find each cluster's end.
        let mut starts: Vec<u32> = shaped.iter().map(|g| g.cluster + a as u32).collect();
        starts.sort_unstable();
        starts.dedup();
        let cluster_end = |c: u32| -> u32 {
            let i = starts.partition_point(|&s| s <= c);
            starts.get(i).copied().unwrap_or(b as u32)
        };
        // Advance per cluster.
        let mut sums = vec![0.0f32; starts.len()];
        for g in &shaped {
            if let Ok(i) = starts.binary_search(&(g.cluster + a as u32)) {
                sums[i] += g.x_advance;
            }
        }
        if let Some((source, cadv)) = dist.as_mut() {
            for (&c, &total) in starts.iter().zip(&sums) {
                let ce = cluster_end(c);
                let (sa, sb) = (src_at(c), src_at(ce));
                let range = source.get(sa as usize..sb as usize).unwrap_or("");
                let n = range.chars().count();
                if n == 0 {
                    if let Some(v) = cadv.get_mut(sa as usize) {
                        *v += total;
                    }
                } else {
                    let share = total / n as f32;
                    for (i, _) in range.char_indices() {
                        if let Some(v) = cadv.get_mut(sa as usize + i) {
                            *v += share;
                        }
                    }
                }
            }
        }
        let mut last_src = u32::MAX;
        let mut dx = 0.0;
        for g in &shaped {
            let c = g.cluster + a as u32;
            let src = src_at(c);
            if src != last_src {
                dx = 0.0;
                last_src = src;
            }
            let te = cluster_end(c);
            glyphs.push(G {
                gid: g.gid,
                src,
                dx,
                x_off: g.x_offset,
                y_off: g.y_offset,
                adv: g.x_advance,
                ts: c,
                te,
                src_end: src_at(te),
            });
            dx += g.x_advance;
        }
    }
    // Character spacing: once per source character of the segment.
    if spacing != 0.0
        && let Some((_, cadv)) = dist.as_mut()
    {
        let mut last = u32::MAX;
        for &s in &seg.t2s {
            if s != last {
                last = s;
                if let Some(v) = cadv.get_mut(s as usize) {
                    *v += spacing;
                }
            }
        }
    }
    seg.sorted = glyphs.windows(2).all(|w| w[0].src <= w[1].src);
    seg.glyphs = glyphs;
}

// ---------------------------------------------------------------------------
// Units (graphemes)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UKind {
    Text,
    /// Stretchable, hanging space.
    Space,
    Tab,
    Break(BreakKind),
    Object,
    /// Zero width (hidden, deleted, control, soft hyphen).
    Zero,
}

#[derive(Clone, Copy, Debug)]
struct TabStopInfo {
    pos: f32,
    kind: TabKind,
    leader: TabLeader,
}

/// One line before assembly.
struct LineSpec {
    s: usize,
    e: usize,
    end: LineEnd,
    first: bool,
    /// (unit, width, stop) of every tab on the line.
    tabs: Vec<(usize, f32, TabStopInfo)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineEnd {
    /// Soft wrap: the next line starts at the same offset.
    Soft,
    /// A manual break char ends the line (not the paragraph).
    Hard(BreakKind),
    /// End of paragraph.
    Para,
    /// A page/column break that is the last character of the paragraph (¶ on this line).
    ParaBreak(BreakKind),
}

struct Label {
    segs: Vec<TextSeg>,
    width: f32,
    color: Rgb,
    asc: f32,
    desc: f32,
    suffix: LevelSuffix,
    jc: Justify,
    space_w: f32,
}

// ---------------------------------------------------------------------------
// Paragraph layout
// ---------------------------------------------------------------------------

struct Ctx<'a, 'b> {
    env: &'a Env<'b>,
    spec: &'a ParaSpec<'b>,
    text: &'a str,
    runs: Vec<RunInfo>,
    segs: Vec<Seg>,
    /// Seg index of the char starting at each byte.
    byte_seg: Vec<u32>,
    /// Advance of the char starting at each byte.
    cadv: Vec<f32>,
    /// Unit (grapheme) boundaries, including 0 and len.
    gb: Vec<u32>,
    uw: Vec<f32>,
    ukind: Vec<UKind>,
    allow: Vec<bool>,
    shy: Vec<bool>,
    // paragraph geometry (points, container-relative)
    ind_left: f32,
    ind_right: f32,
    ind_first: f32,
    width: f32,
    tabs: Vec<TabStopInfo>,
    /// Bar tab positions (vertical lines drawn on every line).
    bars: Vec<f32>,
    default_tab: f32,
    label: Option<Label>,
    mark: RunInfo,
    comments: Vec<(u32, u32)>,
    has_fields: bool,
    /// Per byte: the char starting there is laid out right to left.
    rtl: Vec<bool>,
}

/// Lay out one paragraph.
pub(crate) fn layout_paragraph(env: &Env, tc: &mut TextCache, spec: &ParaSpec) -> ParaLayout {
    let doc = env.doc;
    let para = spec.para;
    let rp = spec.rp;
    let text = para.text.as_str();
    let len = text.len() as u32;
    let pstyle = para.props.style.as_deref();

    // --- runs, robust against spans that do not cover the text exactly -----------------
    let mark_rr = doc.resolve_mark_in(para, spec.table_style, spec.conds);
    let mark_effect = text_effect_extent(doc, pstyle, &para.mark);
    let outer_bg = rp.shading_fill.or(spec.bg);
    let mut runs: Vec<RunInfo> = Vec::with_capacity(para.spans.len() + 1);
    let mut covered = 0u32;
    for (range, span) in para.spans_with_ranges() {
        let s = floor_boundary(text, range.start.min(len));
        let e = floor_boundary(text, range.end.min(len));
        if e <= s || s < covered {
            continue;
        }
        if s > covered {
            let mut gap = RunInfo::new(
                doc,
                env.opts,
                mark_rr.clone(),
                covered,
                s,
                None,
                None,
                outer_bg,
            );
            gap.effect = mark_effect;
            runs.push(gap);
        }
        let rr = doc.resolve_run_in(pstyle, &span.props, spec.table_style, spec.conds);
        let mut run = RunInfo::new(
            doc,
            env.opts,
            rr,
            s,
            e,
            span.link.clone(),
            span.rev.as_ref().map(|r| r.kind),
            outer_bg,
        );
        run.effect = text_effect_extent(doc, pstyle, &span.props);
        runs.push(run);
        covered = e;
    }
    if covered < len {
        let mut gap = RunInfo::new(
            doc,
            env.opts,
            mark_rr.clone(),
            covered,
            len,
            None,
            None,
            outer_bg,
        );
        gap.effect = mark_effect;
        runs.push(gap);
    }
    let mark_rev = para.mark_rev.as_ref().map(|r| r.kind);
    let mut mark = RunInfo::new(doc, env.opts, mark_rr, len, len, None, mark_rev, outer_bg);
    mark.effect = mark_effect;

    let width = pos_len(spec.width);
    let ind_left = tw(rp.ind_left);
    let ind_right = tw(rp.ind_right);
    let ind_first = tw(rp.ind_first);
    let tabs = rp
        .tabs
        .iter()
        .filter(|t| !matches!(t.kind, TabKind::Clear | TabKind::Bar))
        .map(|t| TabStopInfo {
            pos: tw(t.pos),
            kind: t.kind,
            leader: t.leader,
        })
        .collect();

    let bars = rp
        .tabs
        .iter()
        .filter(|t| t.kind == TabKind::Bar)
        .map(|t| tw(t.pos))
        .collect();
    let mut cx = Ctx {
        env,
        spec,
        text,
        runs,
        segs: Vec::new(),
        byte_seg: vec![0; text.len()],
        cadv: vec![0.0; text.len()],
        gb: Vec::new(),
        uw: Vec::new(),
        ukind: Vec::new(),
        allow: Vec::new(),
        shy: Vec::new(),
        ind_left,
        ind_right,
        ind_first,
        width,
        tabs,
        bars,
        default_tab: tw(doc.default_tab_stop()).max(1.0),
        label: None,
        mark,
        comments: Vec::new(),
        has_fields: false,
        rtl: resolve_rtl(text),
    };
    cx.itemize(tc);
    cx.build_units();
    cx.build_label(tc);
    cx.build_comments();

    let specs = cx.break_lines();
    let n_lines = specs.len();
    let deco = cx.deco();
    let (top_pad, bottom_pad) = deco
        .as_ref()
        .map(|d| {
            (
                d.top.map_or(0.0, |e| e.space + e.width),
                d.bottom.map_or(0.0, |e| e.space + e.width),
            )
        })
        .unwrap_or((0.0, 0.0));
    let heading = rp.outline_lvl.map(|lvl| (lvl, heading_text(&cx)));
    let mut lines = Vec::with_capacity(n_lines);
    for (i, ls) in specs.iter().enumerate() {
        let last = i + 1 == n_lines;
        let mut pl = cx.assemble(tc, ls, last);
        if i == 0 && top_pad > 0.0 {
            pl.frag = shifted(&pl.frag, top_pad);
            pl.height += top_pad;
        }
        if last {
            pl.height += bottom_pad;
        }
        if i == 0 {
            pl.heading = heading.clone();
        }
        lines.push(pl);
    }

    // A paragraph whose text and mark are all hidden collapses (Word hides it entirely).
    let all_hidden = cx.mark.invisible && cx.runs.iter().all(|r| r.invisible);
    let (before, after) = if all_hidden {
        for l in &mut lines {
            l.height = 0.0;
        }
        (0.0, 0.0)
    } else {
        (
            spacing(rp.space_before, rp.space_before_auto),
            spacing(rp.space_after, rp.space_after_auto),
        )
    };

    ParaLayout {
        lines,
        before,
        after,
        contextual: rp.contextual_spacing,
        style: rp.style.clone(),
        keep_next: rp.keep_next,
        keep_lines: rp.keep_lines,
        widow_control: rp.widow_control,
        page_break_before: rp.page_break_before,
        deco,
        has_fields: cx.has_fields,
    }
}

/// Space before/after in points (`auto` spacing is 14 pt in print layout).
fn spacing(v: i32, auto: bool) -> f32 {
    if auto { 14.0 } else { pos_len(tw(v)) }
}

fn floor_boundary(text: &str, mut i: u32) -> u32 {
    while i > 0 && !text.is_char_boundary(i as usize) {
        i -= 1;
    }
    i
}

fn shifted(f: &Frag, dy: f32) -> Frag {
    let mut out = Frag::default();
    out.append(f, 0.0, dy);
    out
}

/// Visible text of a heading for the Navigation pane.
fn heading_text(cx: &Ctx) -> String {
    let mut s = String::new();
    for r in &cx.runs {
        if r.invisible {
            continue;
        }
        if let Some(t) = cx.text.get(r.start as usize..r.end as usize) {
            for c in t.chars() {
                match c {
                    CH_TAB | CH_LINE_BREAK => s.push(' '),
                    CH_OBJECT | CH_PAGE_BREAK | CH_COLUMN_BREAK | CH_SOFT_HYPHEN => {}
                    CH_NB_HYPHEN => s.push('-'),
                    c if c.is_control() || is_bidi_control(c) => {}
                    c => s.push(c),
                }
            }
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Ctx<'_, '_> {
    fn fonts(&self) -> &FontSystem {
        self.env.fonts
    }

    // --- itemisation ---------------------------------------------------------------------

    fn itemize(&mut self, tc: &mut TextCache) {
        let fonts = self.env.fonts;
        let text = self.text;
        let rtl = std::mem::take(&mut self.rtl);
        let mut pending: Option<Pending> = None;
        let mut run_i = 0usize;
        let mut obj_i = 0usize;
        let mut note_i = 0usize;
        for (off, ch) in text.char_indices() {
            let off = off as u32;
            let clen = ch.len_utf8() as u32;
            while run_i + 1 < self.runs.len() && off >= self.runs[run_i].end {
                run_i += 1;
            }
            let obj = (ch == CH_OBJECT).then(|| {
                obj_i += 1;
                obj_i - 1
            });
            if self.runs.is_empty() || self.runs[run_i].invisible {
                self.flush(&mut pending, tc);
                self.push_seg(off, off + clen, run_i, SegKind::Skip, None);
                continue;
            }
            let special = match ch {
                CH_TAB => Some(SegKind::Tab),
                CH_LINE_BREAK | '\n' | '\r' => Some(SegKind::Break(BreakKind::Line)),
                CH_PAGE_BREAK => Some(SegKind::Break(BreakKind::Page)),
                CH_COLUMN_BREAK => Some(SegKind::Break(BreakKind::Column)),
                CH_SOFT_HYPHEN => Some(SegKind::Skip),
                c if c.is_control() || c == '\u{200B}' || is_bidi_control(c) => Some(SegKind::Skip),
                _ => None,
            };
            if let Some(kind) = special {
                self.flush(&mut pending, tc);
                self.push_seg(off, off + clen, run_i, kind, None);
                continue;
            }
            if let Some(k) = obj {
                self.flush(&mut pending, tc);
                self.object(tc, off, clen, run_i, k, &mut note_i);
                continue;
            }
            let run = &mut self.runs[run_i];
            let (face, out, factor, family) = pick(fonts, tc, run, ch, true);
            let size = run.size * factor;
            let rise = run.rise;
            let fb = factor.to_bits();
            let is_rtl = rtl.get(off as usize).copied().unwrap_or(false);
            let same = pending.as_ref().is_some_and(|p| {
                p.run == run_i && p.face == face && p.factor_bits == fb && p.rtl == is_rtl
            });
            if !same {
                self.flush(&mut pending, tc);
                pending = Some(Pending {
                    run: run_i,
                    face,
                    factor_bits: fb,
                    family,
                    start: off,
                    end: off,
                    text: String::new(),
                    t2s: Vec::new(),
                    size,
                    rise,
                    rtl: is_rtl,
                });
            }
            if let Some(p) = pending.as_mut() {
                out.push_into(&mut p.text, &mut p.t2s, off);
                p.end = off + clen;
            }
        }
        self.flush(&mut pending, tc);
        self.rtl = rtl;
    }

    fn push_seg(&mut self, start: u32, end: u32, run: usize, kind: SegKind, note: Option<NoteId>) {
        // Merge consecutive skips of one run.
        if matches!(kind, SegKind::Skip)
            && let Some(last) = self.segs.last_mut()
            && matches!(last.kind, SegKind::Skip)
            && last.run == run
            && last.end == start
        {
            last.end = end;
            let idx = (self.segs.len() - 1) as u32;
            self.byte_seg[start as usize..end as usize].fill(idx);
            return;
        }
        let idx = self.segs.len() as u32;
        if let Some(slice) = self.byte_seg.get_mut(start as usize..end as usize) {
            slice.fill(idx);
        }
        self.segs.push(Seg {
            start,
            end,
            run,
            kind,
            note,
        });
    }

    fn flush(&mut self, pending: &mut Option<Pending>, tc: &mut TextCache) {
        let Some(p) = pending.take() else { return };
        let fonts = self.env.fonts;
        let meta = tc.meta(fonts, p.face).clone();
        let lm = seg_metrics(fonts, p.face, p.size, &p.family);
        let mut seg = TextSeg {
            face: p.face,
            size: p.size,
            rise: p.rise,
            lm,
            text: p.text,
            t2s: p.t2s,
            glyphs: Vec::new(),
            synthetic_bold: meta.synthetic_bold,
            synthetic_italic: meta.synthetic_italic,
            rtl: p.rtl,
            sorted: false,
        };
        let spacing = tw(self.runs[p.run].rr.char_spacing);
        let mut features = self.runs[p.run].features.clone();
        features.rtl = p.rtl;
        shape_seg(
            fonts,
            &mut seg,
            &features,
            p.end,
            Some((self.text, &mut self.cadv)),
            spacing,
        );
        self.push_seg(p.start, p.end, p.run, SegKind::Text(Box::new(seg)), None);
    }

    /// Lay out the inline object at `off` (the k-th CH_OBJECT).
    fn object(
        &mut self,
        tc: &mut TextCache,
        off: u32,
        clen: u32,
        run_i: usize,
        k: usize,
        note_i: &mut usize,
    ) {
        let para = self.spec.para;
        let size = self.runs[run_i].size;
        let placeholder = |w: f32| SegKind::Placeholder { w, h: size * 0.8 };
        // (text, force superscript, footnote)
        let text: (String, bool, Option<NoteId>) = match para.objects.get(k) {
            Some(InlineObject::Image(img)) => {
                let (w, h) = image_size(emu_to_pt(img.cx), emu_to_pt(img.cy));
                let kind = SegKind::Image {
                    w,
                    h,
                    image: Some(img.image),
                };
                self.push_seg(off, off + clen, run_i, kind, None);
                return;
            }
            Some(InlineObject::Opaque {
                fallback_image,
                anchored,
                drawing,
                ..
            }) => {
                // An inline DrawingML graphic (shape, group, canvas) reserves its extent
                // plus effect extent; `float` draws it into that box.
                let inline_drawing = drawing
                    .get()
                    .filter(|d| !*anchored && d.placement == aw_model::drawing::Placement::Inline);
                let kind = match (fallback_image, anchored, inline_drawing) {
                    (_, _, Some(d)) => {
                        let [l, t, r, b] = d.effect;
                        let (w, h) = image_size(
                            emu_to_pt(d.cx.saturating_add(l).saturating_add(r)),
                            emu_to_pt(d.cy.saturating_add(t).saturating_add(b)),
                        );
                        SegKind::Image { w, h, image: None }
                    }
                    (Some((img, cx, cy)), false, None) => {
                        let (w, h) = image_size(emu_to_pt(*cx), emu_to_pt(*cy));
                        SegKind::Image {
                            w,
                            h,
                            image: Some(*img),
                        }
                    }
                    // Floating objects take no room in the line (`float` positions them).
                    (_, true, None) => placeholder(0.0),
                    (None, false, None) => placeholder(size),
                };
                self.push_seg(off, off + clen, run_i, kind, None);
                return;
            }
            None => {
                self.push_seg(off, off + clen, run_i, placeholder(size), None);
                return;
            }
            Some(InlineObject::Symbol { font, code }) => {
                let ch = char::from_u32(u32::from(*code)).unwrap_or('\u{FFFD}');
                let run = &self.runs[run_i];
                let (face, mapped) =
                    self.env
                        .fonts
                        .resolve_symbol(font, ch, run.rr.bold, run.rr.italic);
                // The symbol font's name, so the line gets Word's metrics of that font.
                let family = font.clone();
                let p = Pending {
                    run: run_i,
                    face,
                    factor_bits: 1.0f32.to_bits(),
                    family,
                    start: off,
                    end: off + clen,
                    text: mapped.to_string(),
                    t2s: vec![off; mapped.len_utf8()],
                    size,
                    rise: run.rise,
                    rtl: false,
                };
                self.flush(&mut Some(p), tc);
                return;
            }
            Some(InlineObject::Field {
                kind,
                instr,
                cached,
                ..
            }) => {
                self.has_fields = true;
                let s = match &self.spec.ctx.fields {
                    Some(f) => {
                        // Format Page Numbers (pgNumType fmt) applies to PAGE only; page
                        // counts stay Arabic unless the field has a \* switch.
                        let (n, fmt) = match kind {
                            FieldKind::Page => (f.page, f.fmt.as_deref()),
                            FieldKind::NumPages => (f.pages, None),
                            FieldKind::SectionPages => (f.section_pages, None),
                        };
                        format_field_number(n.max(1), instr, fmt)
                    }
                    None if !cached.is_empty() => cached.clone(),
                    None => "1".to_owned(),
                };
                (s, false, None)
            }
            Some(InlineObject::FootnoteRef(id)) => {
                (self.next_note(note_i).to_string(), true, Some(*id))
            }
            Some(InlineObject::EndnoteRef(_)) => (
                format_number(self.next_note(note_i), &NumFmt::LowerRoman),
                true,
                None,
            ),
            Some(InlineObject::NoteNumber) => {
                let s = match self.env.note_number {
                    Some((n, true)) => format_number(n, &NumFmt::LowerRoman),
                    Some((n, false)) => n.to_string(),
                    None => "1".to_owned(),
                };
                (s, true, None)
            }
        };
        let (s, sup, note) = text;
        if s.is_empty() {
            self.push_seg(off, off + clen, run_i, SegKind::Skip, note);
            return;
        }
        let fonts = self.env.fonts;
        let run = &mut self.runs[run_i];
        let base = run.base_size;
        let (size, rise) = if sup && run.rr.vert_align == VertAlign::Baseline {
            (base * SUPER_SCALE, base * SUPER_RAISE + run.rise)
        } else {
            (run.size, run.rise)
        };
        let first = s.chars().next().unwrap_or('0');
        let (face, _, _, family) = pick(fonts, tc, run, first, false);
        let p = Pending {
            run: run_i,
            face,
            factor_bits: 1.0f32.to_bits(),
            family,
            start: off,
            end: off + clen,
            t2s: vec![off; s.len()],
            text: s,
            size,
            rise,
            rtl: false,
        };
        self.flush(&mut Some(p), tc);
        if let Some(last) = self.segs.last_mut() {
            last.note = note;
        }
    }

    /// Display number of the next note reference in this paragraph.
    fn next_note(&self, note_i: &mut usize) -> u32 {
        let n = self
            .spec
            .ctx
            .note_numbers
            .get(*note_i)
            .copied()
            .unwrap_or(*note_i as u32 + 1);
        *note_i += 1;
        n
    }

    // --- units -----------------------------------------------------------------------------

    fn build_units(&mut self) {
        let text = self.text;
        let len = text.len() as u32;
        self.gb = text
            .grapheme_indices(true)
            .map(|(i, _)| i as u32)
            .chain(std::iter::once(len))
            .collect();
        if self.gb.first() != Some(&0) {
            self.gb.insert(0, 0);
        }
        let n = self.gb.len() - 1;
        self.uw = Vec::with_capacity(n);
        self.ukind = Vec::with_capacity(n);
        self.shy = Vec::with_capacity(n);
        for u in 0..n {
            let (a, b) = (self.gb[u] as usize, self.gb[u + 1] as usize);
            let w: f32 = self.cadv[a..b].iter().sum();
            let seg = &self.segs[self.byte_seg[a] as usize];
            let ch = text[a..].chars().next().unwrap_or(' ');
            let kind = match &seg.kind {
                SegKind::Skip => UKind::Zero,
                SegKind::Tab => UKind::Tab,
                SegKind::Break(k) => UKind::Break(*k),
                SegKind::Image { .. } | SegKind::Placeholder { .. } => UKind::Object,
                SegKind::Text(_) if ch == ' ' || ch == '\u{3000}' => UKind::Space,
                SegKind::Text(_) => UKind::Text,
            };
            let w = match &seg.kind {
                SegKind::Image { w, .. } | SegKind::Placeholder { w, .. } => {
                    *w + tw(self.runs[seg.run].rr.char_spacing)
                }
                SegKind::Break(BreakKind::Page | BreakKind::Column) if b == text.len() => {
                    // The ¶ that follows sits after the break on the same line.
                    self.runs[seg.run].size * 0.25
                }
                SegKind::Text(_) => w,
                _ => 0.0,
            };
            self.uw.push(clamp_len(w));
            self.ukind.push(kind);
            self.shy.push(ch == CH_SOFT_HYPHEN);
        }
        // Break opportunities (before unit u).
        self.allow = vec![false; n + 1];
        if n > 0 {
            for (idx, _) in unicode_linebreak::linebreaks(text) {
                let idx = idx as u32;
                if idx >= len {
                    continue;
                }
                if let Ok(u) = self.gb.binary_search(&idx) {
                    self.allow[u] = true;
                }
            }
            for u in 0..n {
                if matches!(self.ukind[u], UKind::Tab | UKind::Object) {
                    self.allow[u + 1] = true;
                }
                if self.ukind[u] == UKind::Object {
                    self.allow[u] = true;
                }
            }
        }
    }

    // --- list label --------------------------------------------------------------------

    fn build_label(&mut self, tc: &mut TextCache) {
        let Some(label) = &self.spec.ctx.label else {
            return;
        };
        if label.text.is_empty() {
            return;
        }
        let doc = self.env.doc;
        let fonts = self.env.fonts;
        let rr = doc.resolve_list_label_in(
            self.spec.para,
            label,
            self.spec.table_style,
            self.spec.conds,
        );
        let outer_bg = self.spec.rp.shading_fill.or(self.spec.bg);
        let mut run = RunInfo::new(doc, self.env.opts, rr, 0, 0, None, None, outer_bg);
        if run.invisible && !self.mark.invisible {
            run.invisible = false;
        }
        let mut segs: Vec<TextSeg> = Vec::new();
        let mut cur: Option<(FaceId, u32, String, String, Vec<u32>)> = None;
        let finish = |cur: &mut Option<(FaceId, u32, String, String, Vec<u32>)>,
                      segs: &mut Vec<TextSeg>,
                      tc: &mut TextCache,
                      run: &RunInfo| {
            if let Some((face, fb, family, text, t2s)) = cur.take() {
                let size = run.size * f32::from_bits(fb);
                let meta = tc.meta(fonts, face).clone();
                let lm = seg_metrics(fonts, face, size, &family);
                let mut seg = TextSeg {
                    face,
                    size,
                    rise: run.rise,
                    lm,
                    t2s,
                    text,
                    glyphs: Vec::new(),
                    synthetic_bold: meta.synthetic_bold,
                    synthetic_italic: meta.synthetic_italic,
                    rtl: false,
                    sorted: false,
                };
                let end = seg.text.len() as u32;
                shape_seg(fonts, &mut seg, &run.features, end, None, 0.0);
                segs.push(seg);
            }
        };
        for (i, ch) in label.text.char_indices() {
            let (face, out, factor, family) = pick(fonts, tc, &mut run, ch, true);
            let fb = factor.to_bits();
            if cur.as_ref().is_none_or(|c| c.0 != face || c.1 != fb) {
                finish(&mut cur, &mut segs, tc, &run);
                cur = Some((face, fb, family, String::new(), Vec::new()));
            }
            if let Some(c) = cur.as_mut() {
                out.push_into(&mut c.3, &mut c.4, i as u32);
            }
        }
        finish(&mut cur, &mut segs, tc, &run);
        let width: f32 = segs
            .iter()
            .map(|s| s.glyphs.iter().map(|g| g.adv).sum::<f32>())
            .sum();
        let (mut asc, mut desc) = (0.0f32, 0.0f32);
        for s in &segs {
            asc = asc.max(s.lm.ascent + s.rise);
            desc = desc.max(s.lm.descent - s.rise);
        }
        let space_w = segs
            .first()
            .map(|s| {
                fonts
                    .shape(s.face, s.size, " ", &ShapeFeatures::default())
                    .first()
                    .map_or(s.size * 0.25, |g| g.x_advance)
            })
            .unwrap_or(run.size * 0.25);
        self.label = Some(Label {
            segs,
            width: clamp_len(width),
            color: run.color,
            asc,
            desc,
            suffix: label.suffix,
            jc: label.jc,
            space_w,
        });
    }

    // --- comments ------------------------------------------------------------------------

    fn build_comments(&mut self) {
        let len = self.text.len() as u32;
        let mut markers: Vec<(u32, i64, bool)> = self
            .spec
            .para
            .markers
            .iter()
            .filter_map(|m| match m.kind {
                MarkerKind::CommentStart { id } => Some((m.offset.min(len), id, true)),
                MarkerKind::CommentEnd { id } => Some((m.offset.min(len), id, false)),
                _ => None,
            })
            .collect();
        markers.sort_by_key(|m| m.0);
        let mut open: Vec<i64> = Vec::new();
        // An anonymous open range carried in from earlier paragraphs.
        let carried = self.spec.ctx.comment_open;
        let mut start = 0u32;
        let mut active = carried;
        let mut carried_open = carried;
        for (off, id, is_start) in markers {
            if is_start {
                open.push(id);
            } else if let Some(i) = open.iter().position(|&o| o == id) {
                open.remove(i);
            } else {
                carried_open = false;
            }
            let now = carried_open || !open.is_empty();
            if now != active {
                if active && off > start {
                    self.comments.push((start, off));
                }
                start = off;
                active = now;
            }
        }
        if active && len > start {
            self.comments.push((start, len));
        }
    }

    // --- tabs ------------------------------------------------------------------------------

    /// The stop a tab at `pen` goes to.
    fn tab_stop(&self, pen: f32, first: bool) -> TabStopInfo {
        let mut best: Option<TabStopInfo> = None;
        for t in &self.tabs {
            if t.pos > pen + EPS && best.is_none_or(|b| t.pos < b.pos) {
                best = Some(*t);
            }
        }
        if first && self.ind_first < 0.0 && self.ind_left > pen + EPS {
            let hang = TabStopInfo {
                pos: self.ind_left,
                kind: TabKind::Left,
                leader: TabLeader::None,
            };
            if best.is_none_or(|b| hang.pos < b.pos) {
                best = Some(hang);
            }
        }
        best.unwrap_or_else(|| {
            let d = self.default_tab;
            let k = ((pen + EPS) / d).floor() + 1.0;
            TabStopInfo {
                pos: k * d,
                kind: TabKind::Left,
                leader: TabLeader::None,
            }
        })
    }

    /// Width of the text after tab unit `u` up to the next tab/break (for decimal tabs, up
    /// to the first '.').
    fn tab_segment_width(&self, u: usize, decimal: bool) -> f32 {
        let n = self.uw.len();
        let mut w = 0.0;
        for v in (u + 1)..n.min(u + 1 + TAB_LOOKAHEAD) {
            match self.ukind[v] {
                UKind::Tab | UKind::Break(_) => break,
                _ => {}
            }
            if decimal && self.text.as_bytes().get(self.gb[v] as usize) == Some(&b'.') {
                break;
            }
            w += self.uw[v];
        }
        w
    }

    /// (width, stop, beyond-right-edge) of tab unit `u` at `pen`.
    fn tab_width(&self, u: usize, pen: f32, first: bool, right: f32) -> (f32, TabStopInfo, bool) {
        let stop = self.tab_stop(pen, first);
        let w = match stop.kind {
            TabKind::Right => stop.pos - pen - self.tab_segment_width(u, false),
            TabKind::Center => stop.pos - pen - self.tab_segment_width(u, false) / 2.0,
            TabKind::Decimal => stop.pos - pen - self.tab_segment_width(u, true),
            _ => stop.pos - pen,
        };
        (clamp_len(w).max(0.0), stop, stop.pos > right + EPS)
    }

    // --- line breaking ---------------------------------------------------------------------

    fn first_left(&self) -> f32 {
        self.ind_left + self.ind_first
    }

    fn right(&self) -> f32 {
        self.width - self.ind_right
    }

    /// Label start x and the pen after label and suffix on the first line.
    fn label_geometry(&self) -> Option<(f32, f32)> {
        let l = self.label.as_ref()?;
        let left = self.first_left();
        let x = match l.jc {
            Justify::Center => left - l.width / 2.0,
            Justify::Right => left - l.width,
            _ => left,
        };
        let end = x + l.width;
        let pen = match l.suffix {
            LevelSuffix::Tab => self.tab_stop(end, true).pos.max(end),
            LevelSuffix::Space => end + l.space_w,
            LevelSuffix::Nothing => end,
        };
        Some((x, pen))
    }

    fn line_start_x(&self, first: bool) -> f32 {
        if first {
            self.label_geometry()
                .map_or(self.first_left(), |(_, pen)| pen)
        } else {
            self.ind_left
        }
    }

    fn break_lines(&self) -> Vec<LineSpec> {
        let n = self.uw.len();
        let right = self.right();
        let mut out = Vec::new();
        let mut s = 0usize;
        let mut first = true;
        loop {
            let mut x = self.line_start_x(first);
            let mut i = s;
            let mut tabs: Vec<(usize, f32, TabStopInfo)> = Vec::new();
            // (unit, tabs on line, pen x, after soft hyphen)
            let mut cands: Vec<(usize, usize, f32, bool)> = Vec::new();
            let mut any_width = false;
            let end;
            let mut e;
            loop {
                if i >= n {
                    end = LineEnd::Para;
                    e = n;
                    break;
                }
                if i > s && self.allow[i] {
                    cands.push((i, tabs.len(), x, self.shy[i - 1]));
                }
                match self.ukind[i] {
                    UKind::Break(k) => {
                        i += 1;
                        e = i;
                        end = if i == n && k != BreakKind::Line {
                            LineEnd::ParaBreak(k)
                        } else {
                            LineEnd::Hard(k)
                        };
                        break;
                    }
                    UKind::Tab => {
                        let (w, stop, beyond) = self.tab_width(i, x, first, right);
                        if beyond && any_width {
                            e = i;
                            end = LineEnd::Soft;
                            break;
                        }
                        let w = if beyond {
                            (right - x).max(0.0).min(w)
                        } else {
                            w
                        };
                        tabs.push((i, w, stop));
                        x += w;
                        any_width |= w > 0.0;
                        i += 1;
                    }
                    UKind::Space | UKind::Zero => {
                        x += self.uw[i];
                        i += 1;
                    }
                    UKind::Text | UKind::Object => {
                        let w = self.uw[i];
                        if x + w > right + EPS && any_width {
                            let hyph = self.hyphen_width(i);
                            let pick = cands
                                .iter()
                                .rev()
                                .find(|c| !c.3 || c.2 + hyph <= right + EPS)
                                .copied();
                            match pick {
                                Some((b, nt, _, _)) => {
                                    e = b;
                                    tabs.truncate(nt);
                                }
                                None => e = i,
                            }
                            end = LineEnd::Soft;
                            break;
                        }
                        x += w;
                        any_width |= w > 0.0;
                        i += 1;
                    }
                }
            }
            if e <= s && s < n {
                // Never produce an empty soft line: take at least one unit.
                e = s + 1;
            }
            out.push(LineSpec {
                s,
                e,
                end,
                first,
                tabs,
            });
            first = false;
            s = e;
            match end {
                LineEnd::Para | LineEnd::ParaBreak(_) => break,
                LineEnd::Hard(_) if s >= n => {
                    // A manual break at the very end: the ¶ goes on its own (empty) line.
                    out.push(LineSpec {
                        s: n,
                        e: n,
                        end: LineEnd::Para,
                        first: false,
                        tabs: Vec::new(),
                    });
                    break;
                }
                _ => {}
            }
            if out.len() > 1_000_000 {
                break;
            }
        }
        out
    }

    /// Width of a '-' drawn at a soft hyphen break near unit `u`.
    fn hyphen_width(&self, u: usize) -> f32 {
        let seg = self
            .gb
            .get(u)
            .and_then(|&o| self.byte_seg.get(o as usize))
            .map(|&s| &self.segs[s as usize]);
        seg.map_or(0.0, |s| self.runs[s.run].size * 0.33)
    }

    // --- decoration ----------------------------------------------------------------------

    fn deco(&self) -> Option<ParaDeco> {
        let rp = self.spec.rp;
        let doc = self.env.doc;
        let b = &rp.borders;
        let edge =
            |e: &Option<aw_model::Border>| e.as_ref().and_then(|b| Edge::from_border(doc, b));
        let ctx = self.spec.ctx;
        let top = if ctx.border_prev {
            edge(&b.between)
        } else {
            edge(&b.top)
        };
        let bottom = if ctx.border_next {
            None
        } else {
            edge(&b.bottom)
        };
        let left_edge = edge(&b.left);
        let right_edge = edge(&b.right);
        let fill = rp.shading_fill;
        if top.is_none()
            && bottom.is_none()
            && left_edge.is_none()
            && right_edge.is_none()
            && fill.is_none()
        {
            return None;
        }
        Some(ParaDeco {
            left: self.ind_left.min(self.first_left()),
            right: self.right(),
            fill,
            top,
            bottom,
            left_edge,
            right_edge,
            join_prev: ctx.border_prev,
        })
    }

    // --- line assembly -------------------------------------------------------------------

    #[allow(clippy::too_many_lines)]
    fn assemble(&mut self, tc: &mut TextCache, ls: &LineSpec, last: bool) -> PLine {
        let n = self.uw.len();
        let (s, e) = (ls.s.min(n), ls.e.min(n));
        let right = self.right();
        let line_left = if ls.first {
            self.first_left()
        } else {
            self.ind_left
        };
        let start_x = self.line_start_x(ls.first);

        // Widths for this line (tabs are dynamic).
        let mut w: Vec<f32> = self.uw[s..e].to_vec();
        for &(u, tw_, _) in &ls.tabs {
            if (s..e).contains(&u) {
                w[u - s] = tw_;
            }
        }
        // Content end: last unit that is not a hanging space/zero/break.
        let mut le = e;
        while le > s
            && matches!(
                self.ukind[le - 1],
                UKind::Space | UKind::Zero | UKind::Break(_)
            )
        {
            le -= 1;
        }
        // Keep a trailing page/column-break unit's width out of alignment.
        let content_w: f32 = w[..le - s].iter().sum();
        let content_end = start_x + content_w;
        let last_tab = ls
            .tabs
            .iter()
            .filter(|t| (s..e).contains(&t.0))
            .map(|t| t.0)
            .max();
        let jstart = last_tab.map_or(s, |t| t + 1);
        let settings = &self.env.doc.settings;
        let jc = self.spec.rp.jc;
        let justify = match ls.end {
            LineEnd::Soft => true,
            LineEnd::Hard(BreakKind::Line) => !settings.do_not_expand_shift_return,
            _ => false,
        };
        let mut shift = 0.0;
        match jc {
            Justify::Center => shift = ((right - content_end) / 2.0).max(0.0),
            Justify::Right => shift = (right - content_end).max(0.0),
            Justify::Both | Justify::Other if justify => {
                let extra = right - content_end;
                let spaces: Vec<usize> = (jstart..le)
                    .filter(|&u| self.ukind[u] == UKind::Space)
                    .collect();
                if extra > EPS && !spaces.is_empty() {
                    let per = extra / spaces.len() as f32;
                    for u in spaces {
                        w[u - s] += per;
                    }
                }
            }
            Justify::Distribute => {
                let extra = right - content_end;
                let units: Vec<usize> = (jstart..le).filter(|&u| w[u - s] > 0.0).collect();
                if extra > EPS && units.len() > 1 {
                    let per = extra / (units.len() - 1) as f32;
                    for &u in &units[..units.len() - 1] {
                        w[u - s] += per;
                    }
                }
            }
            _ => {}
        }
        // Unit x positions.
        let mut xs = Vec::with_capacity(e - s + 1);
        let mut x = start_x + shift;
        for wi in &w {
            xs.push(x);
            x += wi;
        }
        xs.push(x);
        let ux = |u: usize| xs[u.clamp(s, e) - s];
        // Per-char x (source byte indexed) for glyph placement.
        let lo = self.gb[s] as usize;
        let hi = self.gb[e] as usize;
        let mut xb: Vec<f32> = vec![f32::NAN; hi - lo];
        for u in s..e {
            let mut cxp = ux(u);
            let (a, b) = (self.gb[u] as usize, self.gb[u + 1] as usize);
            for (i, _) in self.text[a..b].char_indices() {
                xb[a + i - lo] = cxp;
                cxp += self.cadv[a + i];
            }
        }
        let end_x = ux(e);
        let xat = |o: u32| -> f32 {
            match (o as usize).checked_sub(lo).and_then(|i| xb.get(i)) {
                Some(v) if v.is_finite() => *v,
                _ => end_x,
            }
        };
        let content_end_x = ux(le);
        // Maximal right-to-left ranges on this line: (start, end, x0, x1). Their content is
        // drawn mirrored within [x0, x1] (single-level bidi reordering in an LTR paragraph).
        let mut rtl_ranges: Vec<(u32, u32, f32, f32)> = Vec::new();
        if self.rtl[lo..hi].iter().any(|&r| r) {
            let mut open: Option<u32> = None;
            for (i, _) in self.text[lo..hi].char_indices() {
                let o = (lo + i) as u32;
                match (self.rtl[lo + i], open) {
                    (true, None) => open = Some(o),
                    (false, Some(a)) => {
                        rtl_ranges.push((a, o, xat(a), xat(o)));
                        open = None;
                    }
                    _ => {}
                }
            }
            if let Some(a) = open {
                rtl_ranges.push((a, hi as u32, xat(a), end_x));
            }
        }
        let rtl_range = |o: u32| rtl_ranges.iter().find(|r| r.0 <= o && o < r.1).copied();

        // --- vertical metrics -------------------------------------------------------------
        let (mut asc, mut desc) = (0.0f32, 0.0f32);
        // Room text effects add above and below the line (on top of the line spacing).
        let (mut fx_above, mut fx_below) = (0.0f32, 0.0f32);
        let mut any = false;
        let fonts = self.env.fonts;
        let first_seg = self.segs.partition_point(|sg| sg.end as usize <= lo);
        let last_seg = if hi > lo {
            first_seg + self.segs[first_seg..].partition_point(|sg| (sg.start as usize) < hi)
        } else {
            first_seg
        };
        let seg_range = first_seg..last_seg;
        for si in seg_range.clone() {
            let (a, d) = match &self.segs[si].kind {
                SegKind::Skip => continue,
                SegKind::Text(t) => (t.lm.ascent + t.rise, t.lm.descent - t.rise),
                SegKind::Image { h, .. } => {
                    let r = self.runs[self.segs[si].run].rise;
                    (h + r, -r)
                }
                // A floating (anchored) object takes no room in the line: its run's font
                // does not size the line, as in Word.
                SegKind::Placeholder { w, .. } if *w <= 0.0 => continue,
                SegKind::Tab | SegKind::Break(_) | SegKind::Placeholder { .. } => {
                    let run = self.segs[si].run;
                    let (a, d, _) = self.runs[run].base_metrics(fonts);
                    (a, d)
                }
            };
            asc = asc.max(a);
            desc = desc.max(d.max(0.0));
            let fx = self.runs[self.segs[si].run].effect;
            fx_above = fx_above.max(fx.0);
            fx_below = fx_below.max(fx.1);
            any = true;
        }
        if ls.first
            && let Some(l) = &self.label
        {
            asc = asc.max(l.asc);
            desc = desc.max(l.desc);
            any = true;
        }
        // The paragraph mark's font counts on the last line (and on lines with nothing
        // visible), as in Word.
        if !any || (last && !self.mark.invisible) {
            let (a, d, _) = self.mark.base_metrics(fonts);
            asc = asc.max(a);
            desc = desc.max(d);
            fx_above = fx_above.max(self.mark.effect.0);
            fx_below = fx_below.max(self.mark.effect.1);
        }
        let natural = asc + desc;
        let rp = self.spec.rp;
        let (height, baseline) = match rp.line_rule {
            LineRule::Auto => {
                let mult = if rp.line > 0 {
                    rp.line as f32 / 240.0
                } else {
                    1.0
                };
                let mult = mult.clamp(0.06, 132.0);
                // Text effects count as part of the line's natural height, so the multiple
                // scales them too (a 1.2-spaced line with Word's "Offset: Bottom Right"
                // shadow is (12.21 + 2.12) x 1.2 pt for Calibri 10, measured against Word
                // for the web on 1.15- and 1.2-spaced headings).
                let h = (natural + fx_above + fx_below) * mult;
                // Word puts the extra leading of a multiple above one *below* the text (the
                // baseline stays at the ascent: Word for the web, 1.2 and 1.5 spacing); a
                // multiple below one cuts from the top.
                let baseline = (asc + fx_above).min(h - desc - fx_below);
                (h, baseline)
            }
            LineRule::AtLeast => {
                let h = (natural + fx_above + fx_below).max(pos_len(tw(rp.line)));
                (h, h - desc - fx_below)
            }
            LineRule::Exact => {
                let v = pos_len(tw(rp.line.saturating_abs()));
                if v > 0.0 {
                    (v, v - desc)
                } else {
                    (natural, asc)
                }
            }
        };
        let text_top = baseline - asc;

        // --- items ----------------------------------------------------------------------
        let mut frag = Frag::default();
        let story = self.env.story;
        let show_marks = self.env.opts.show_marks;
        let mut notes = Vec::new();
        let mut revised = false;
        let mut fills: Vec<Item> = Vec::new();
        let mut glyph_items: Vec<Item> = Vec::new();
        let mut decos: Vec<Item> = Vec::new();
        let mut objs: Vec<Item> = Vec::new();
        let mut marks: Vec<Item> = Vec::new();

        // Comment ranges.
        for &(a, b) in &self.comments {
            let (a, b) = (a.max(lo as u32), b.min(hi as u32));
            if b > a {
                let x0 = xat(a);
                let x1 = xat(b).min(content_end_x.max(x0));
                if x1 > x0 {
                    fills.push(Item::Fill {
                        rect: Rect::new(x0, text_top, x1 - x0, natural),
                        color: COMMENT_FILL,
                    });
                }
            }
        }

        // List label.
        if ls.first
            && let (Some(l), Some((lx, _))) = (&self.label, self.label_geometry())
        {
            let mut pen = lx + shift;
            for sg in &l.segs {
                let glyphs: Vec<PlacedGlyph> = {
                    let mut gx = 0.0;
                    sg.glyphs
                        .iter()
                        .map(|g| {
                            let pg = PlacedGlyph {
                                gid: g.gid,
                                x: gx + g.x_off,
                                y: -sg.rise - g.y_off,
                                advance: g.adv,
                                text_start: g.ts,
                                text_end: g.te,
                            };
                            gx += g.adv;
                            pg
                        })
                        .collect()
                };
                let adv: f32 = sg.glyphs.iter().map(|g| g.adv).sum();
                glyph_items.push(Item::Glyphs(GlyphRun {
                    face: sg.face,
                    size: sg.size,
                    color: l.color,
                    origin: (pen, baseline),
                    glyphs,
                    text: sg.text.clone(),
                    synthetic_bold: sg.synthetic_bold,
                    synthetic_italic: sg.synthetic_italic,
                    link: None,
                    story,
                }));
                pen += adv;
            }
        }

        for si in seg_range.clone() {
            let sg = &self.segs[si];
            let run = &self.runs[sg.run];
            revised |= run.revised;
            let a = (sg.start as usize).max(lo) as u32;
            let b = (sg.end as usize).min(hi) as u32;
            if b <= a {
                continue;
            }
            let x0 = xat(a);
            let x1_full = if (b as usize) < hi { xat(b) } else { ux(e) };
            // Decorations stop at the content end (trailing spaces hang undecorated).
            let x1 = if x1_full > content_end_x {
                content_end_x.max(x0)
            } else {
                x1_full
            };
            // Right-to-left text: mirror the extent within its range.
            let (x0, x1) = match (&sg.kind, rtl_range(a)) {
                (SegKind::Text(t), Some((_, _, r0, r1))) if t.rtl => (r0 + r1 - x1, r0 + r1 - x0),
                _ => (x0, x1),
            };
            if let Some(id) = sg.note {
                notes.push(id);
            }
            match &sg.kind {
                SegKind::Skip => {}
                SegKind::Break(k) => {
                    if show_marks {
                        let (kind, w) = match k {
                            BreakKind::Line => (MarkKind::LineBreak, run.size * 0.6),
                            _ => (MarkKind::PageBreak, (right - x0).max(run.size)),
                        };
                        marks.push(Item::Mark {
                            kind,
                            rect: Rect::new(x0, text_top, w, natural),
                            baseline,
                            size: run.size,
                            story,
                        });
                    }
                }
                SegKind::Tab => {
                    if let Some(&(_, tw_, stop)) = ls.tabs.iter().find(|t| {
                        let o = self.gb[t.0];
                        o >= a && o < b
                    }) && stop.leader != TabLeader::None
                        && tw_ > 0.0
                    {
                        let fills_to = x0 + w[self.unit_of(a) - s];
                        if let Some(item) =
                            self.leader(tc, sg.run, stop.leader, x0, fills_to, baseline)
                        {
                            glyph_items.push(item);
                        }
                    }
                    if show_marks {
                        marks.push(Item::Mark {
                            kind: MarkKind::Tab,
                            rect: Rect::new(x0, text_top, (x1_full - x0).max(0.0), natural),
                            baseline,
                            size: run.size,
                            story,
                        });
                    }
                }
                SegKind::Image {
                    w: iw,
                    h: ih,
                    image,
                } => {
                    let rect = Rect::new(x0, baseline - run.rise - ih, *iw, *ih);
                    if let Some(img) = image {
                        objs.push(Item::Image { rect, image: *img });
                    }
                    frag.objects.push(ObjectBox {
                        story,
                        path: self.spec.path.clone(),
                        offset: sg.start,
                        rect,
                        image: *image,
                    });
                }
                SegKind::Placeholder { w: pw, h: ph } => {
                    let rect = Rect::new(x0, baseline - run.rise - ph, pw.max(0.0), *ph);
                    let mark_rect = if *pw > 0.0 {
                        rect
                    } else {
                        Rect::new(x0, baseline - ph, ph * 0.75, *ph)
                    };
                    objs.push(Item::Mark {
                        kind: if *pw > 0.0 {
                            MarkKind::ObjectPlaceholder
                        } else {
                            MarkKind::ObjectAnchor
                        },
                        rect: mark_rect,
                        baseline,
                        size: run.size,
                        story,
                    });
                    frag.objects.push(ObjectBox {
                        story,
                        path: self.spec.path.clone(),
                        offset: sg.start,
                        rect: mark_rect,
                        image: None,
                    });
                }
                SegKind::Text(t) => {
                    let glyphs = t.glyphs_in(a, b);
                    if !glyphs.is_empty() {
                        let t_lo = glyphs.iter().map(|g| g.ts).min().unwrap_or(0);
                        let t_hi = glyphs.iter().map(|g| g.te).max().unwrap_or(t_lo);
                        let origin_x = x0;
                        // Right-to-left text is mirrored within its range on this line.
                        let pen = |g: &G| -> f32 {
                            match rtl_range(g.src).filter(|_| t.rtl) {
                                Some((_, rb, r0, r1)) => {
                                    let right = if g.src_end < rb { xat(g.src_end) } else { r1 };
                                    r0 + r1 - right + g.dx
                                }
                                None => xat(g.src) + g.dx,
                            }
                        };
                        let placed: Vec<PlacedGlyph> = glyphs
                            .iter()
                            .map(|g| PlacedGlyph {
                                gid: g.gid,
                                x: pen(g) + g.x_off - origin_x,
                                y: -t.rise - g.y_off,
                                advance: g.adv,
                                text_start: g.ts - t_lo,
                                text_end: g.te - t_lo,
                            })
                            .collect();
                        let text = t
                            .text
                            .get(t_lo as usize..t_hi as usize)
                            .unwrap_or("")
                            .to_owned();
                        glyph_items.push(Item::Glyphs(GlyphRun {
                            face: t.face,
                            size: t.size,
                            color: run.color,
                            origin: (origin_x, baseline),
                            glyphs: placed,
                            text,
                            synthetic_bold: t.synthetic_bold,
                            synthetic_italic: t.synthetic_italic,
                            link: run.link.clone(),
                            story,
                        }));
                    }
                    if show_marks {
                        for u in self.unit_of(a)..self.unit_of_end(b) {
                            if self.ukind[u] == UKind::Space && (s..e).contains(&u) {
                                marks.push(Item::Mark {
                                    kind: MarkKind::Space,
                                    rect: Rect::new(ux(u), text_top, w[u - s], natural),
                                    baseline,
                                    size: t.size,
                                    story,
                                });
                            }
                        }
                    }
                    // Strike-through.
                    if (run.rr.strike || run.rr.dstrike) && x1 > x0 {
                        let lm = &t.lm;
                        let th = lm.strikeout_thickness.max(0.3);
                        let y = baseline - t.rise + lm.strikeout_position + th / 2.0;
                        if run.rr.dstrike {
                            for dy in [-th, th] {
                                decos.push(line(
                                    x0,
                                    x1,
                                    y + dy,
                                    th * 0.8,
                                    run.color,
                                    LineStyle::Solid,
                                ));
                            }
                        } else {
                            decos.push(line(x0, x1, y, th, run.color, LineStyle::Solid));
                        }
                    }
                }
            }
            // Fills (run shading, highlight) for visible content.
            if !matches!(sg.kind, SegKind::Skip | SegKind::Break(_)) && x1 > x0 {
                if let Some(fill) = run.rr.shading_fill {
                    fills.push(Item::Fill {
                        rect: Rect::new(x0, text_top, x1 - x0, natural),
                        color: fill,
                    });
                }
                if let Some(h) = run.rr.highlight.and_then(|h| h.rgb()) {
                    fills.push(Item::Fill {
                        rect: Rect::new(x0, text_top, x1 - x0, natural),
                        color: h,
                    });
                }
            }
            // Underline (text, tabs, objects).
            if !matches!(sg.kind, SegKind::Skip | SegKind::Break(_)) && x1 > x0 {
                self.underline(
                    sg,
                    run,
                    a,
                    b,
                    x0,
                    x1,
                    baseline,
                    &xat,
                    content_end_x,
                    &mut decos,
                );
            }
        }

        // Soft hyphen at a soft break: draw '-'.
        if ls.end == LineEnd::Soft && e > s && self.shy[e - 1] {
            let sg_idx = self.byte_seg[self.gb[e - 1] as usize] as usize;
            let run_i = self.segs[sg_idx].run;
            if let Some(item) = self.hyphen_glyph(run_i, ux(e), baseline) {
                glyph_items.push(item);
            }
        }

        // Paragraph mark / cell end / section break marks.
        let mark_x = ux(e);
        if last && show_marks {
            let kind = if self.spec.cell_end {
                MarkKind::CellEnd
            } else {
                MarkKind::Pilcrow
            };
            let pw = self.mark.size * 0.6;
            marks.push(Item::Mark {
                kind,
                rect: Rect::new(mark_x, text_top, pw, natural),
                baseline,
                size: self.mark.size,
                story,
            });
            if self.spec.para.props.section.is_some() {
                let sx = mark_x + pw;
                marks.push(Item::Mark {
                    kind: MarkKind::SectionBreak,
                    rect: Rect::new(sx, text_top, (right - sx).max(self.mark.size), natural),
                    baseline,
                    size: self.mark.size,
                    story,
                });
            }
        }
        if last && self.mark.revised {
            revised = true;
        }

        frag.items
            .reserve(fills.len() + glyph_items.len() + decos.len() + objs.len() + marks.len());
        frag.items.extend(fills);
        for &bx in &self.bars {
            frag.items.push(Item::Line {
                x0: bx,
                y0: 0.0,
                x1: bx,
                y1: height,
                width: 0.75,
                color: auto_color(self.spec.rp.shading_fill.or(self.spec.bg)),
                style: LineStyle::Solid,
            });
        }
        frag.items.extend(glyph_items);
        frag.items.extend(decos);
        frag.items.extend(objs);
        frag.items.extend(marks);

        // --- caret stops ------------------------------------------------------------------
        let len = self.text.len() as u32;
        let caret_end_unit = match ls.end {
            LineEnd::Hard(_) => e.saturating_sub(1).max(s),
            _ => e,
        };
        let mut carets: Vec<(u32, f32)> = (s..=caret_end_unit)
            .map(|u| (self.gb[u.min(n)], ux(u)))
            .collect();
        if carets.is_empty() {
            carets.push((self.gb[s.min(n)], start_x + shift));
        }
        let (start_off, end_off) = (self.gb[s.min(n)], self.gb[caret_end_unit.min(n)]);
        let ends_paragraph = last;
        debug_assert!(!ends_paragraph || end_off == len);

        frag.lines.push(LineBox {
            story,
            path: self.spec.path.clone(),
            start: start_off,
            end: end_off,
            ends_paragraph,
            rect: Rect::new(line_left, 0.0, (right - line_left).max(0.0), height),
            baseline,
            text_top,
            text_height: natural,
            carets,
            cell: None,
        });

        let brk = match ls.end {
            LineEnd::Hard(BreakKind::Page) | LineEnd::ParaBreak(BreakKind::Page) => {
                Some(FlowBreak::Page)
            }
            LineEnd::Hard(BreakKind::Column) | LineEnd::ParaBreak(BreakKind::Column) => {
                Some(FlowBreak::Column)
            }
            _ => None,
        };
        PLine {
            height: pos_len(height),
            frag,
            brk,
            notes,
            revised,
            heading: None,
        }
    }

    /// Unit index containing byte `o`.
    fn unit_of(&self, o: u32) -> usize {
        match self.gb.binary_search(&o) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        }
        .min(self.uw.len().saturating_sub(1))
    }

    /// Exclusive unit index for an end byte offset.
    fn unit_of_end(&self, o: u32) -> usize {
        match self.gb.binary_search(&o) {
            Ok(i) => i,
            Err(i) => i,
        }
        .min(self.uw.len())
    }

    #[allow(clippy::too_many_arguments)]
    fn underline(
        &self,
        sg: &Seg,
        run: &RunInfo,
        a: u32,
        b: u32,
        x0: f32,
        x1: f32,
        baseline: f32,
        xat: &dyn Fn(u32) -> f32,
        content_end_x: f32,
        out: &mut Vec<Item>,
    ) {
        let style = &run.rr.underline;
        let (lm, rise) = match &sg.kind {
            SegKind::Text(t) => (t.lm, t.rise),
            _ => {
                let fonts = self.fonts();
                let face = run.faces[0].unwrap_or_else(|| {
                    fonts.resolve(&run.rr.font_ascii, run.rr.bold, run.rr.italic)
                });
                (
                    fonts.line_metrics(face, run.size, &run.rr.font_ascii),
                    run.rise,
                )
            }
        };
        let color = run.rr.underline_color.unwrap_or(run.color);
        let th = lm.underline_thickness.max(0.3);
        let y = baseline - rise + lm.underline_position + th / 2.0;
        if run.hidden_shown {
            out.push(line(x0, x1, y, th, color, LineStyle::Dotted));
        }
        let (ls, width, double) = match style {
            UnderlineStyle::None => return,
            UnderlineStyle::Single | UnderlineStyle::Words | UnderlineStyle::Other(_) => {
                (LineStyle::Solid, th, false)
            }
            UnderlineStyle::Double => (LineStyle::Solid, th, true),
            UnderlineStyle::Thick => (LineStyle::Solid, th * 2.0, false),
            UnderlineStyle::Dotted => (LineStyle::Dotted, th, false),
            UnderlineStyle::DottedHeavy => (LineStyle::Dotted, th * 2.0, false),
            UnderlineStyle::Dash | UnderlineStyle::DashLong => (LineStyle::Dashed, th, false),
            UnderlineStyle::DashedHeavy | UnderlineStyle::DashLongHeavy => {
                (LineStyle::Dashed, th * 2.0, false)
            }
            UnderlineStyle::DotDash | UnderlineStyle::DotDotDash => (LineStyle::DashDot, th, false),
            UnderlineStyle::DashDotHeavy | UnderlineStyle::DashDotDotHeavy => {
                (LineStyle::DashDot, th * 2.0, false)
            }
            UnderlineStyle::Wave => (LineStyle::Wavy, th, false),
            UnderlineStyle::WavyHeavy => (LineStyle::Wavy, th * 2.0, false),
            UnderlineStyle::WavyDouble => (LineStyle::Wavy, th, true),
        };
        let mut push = |xa: f32, xb: f32| {
            if xb <= xa {
                return;
            }
            if double {
                out.push(line(xa, xb, y - th, width, color, ls));
                out.push(line(xa, xb, y + th, width, color, ls));
            } else {
                out.push(line(xa, xb, y, width, color, ls));
            }
        };
        if matches!(style, UnderlineStyle::Words) {
            // Only under non-space characters.
            let mut start: Option<f32> = None;
            for u in self.unit_of(a)..self.unit_of_end(b) {
                let ux0 = xat(self.gb[u]);
                let space = matches!(self.ukind[u], UKind::Space | UKind::Tab);
                match (space, start) {
                    (true, Some(sx)) => {
                        push(sx, ux0.min(content_end_x));
                        start = None;
                    }
                    (false, None) => start = Some(ux0),
                    _ => {}
                }
            }
            if let Some(sx) = start {
                push(sx, x1);
            }
        } else {
            push(x0, x1);
        }
    }

    /// A run of leader glyphs filling a tab from x0 to x1.
    fn leader(
        &self,
        tc: &mut TextCache,
        run_i: usize,
        leader: TabLeader,
        x0: f32,
        x1: f32,
        baseline: f32,
    ) -> Option<Item> {
        let ch = match leader {
            TabLeader::Dot => '.',
            TabLeader::Hyphen => '-',
            TabLeader::Underscore | TabLeader::Heavy => '_',
            TabLeader::MiddleDot => '\u{00B7}',
            TabLeader::None => return None,
        };
        let run = &self.runs[run_i];
        let fonts = self.fonts();
        let face = run
            .faces
            .first()
            .copied()
            .flatten()
            .unwrap_or_else(|| fonts.resolve(&run.rr.font_ascii, run.rr.bold, run.rr.italic));
        let face = tc.face_for(fonts, face, ch);
        let shaped = fonts.shape(face, run.size, &ch.to_string(), &ShapeFeatures::default());
        let g = shaped.first()?;
        let adv = g.x_advance;
        if adv <= 0.1 {
            return None;
        }
        // Align leader characters to a grid so leaders on consecutive lines line up, and
        // leave a little room before the following text.
        let start = (x0 / adv).ceil() * adv;
        let end = x1 - adv * 0.3;
        let mut glyphs = Vec::new();
        let mut text = String::new();
        let mut x = start;
        while x + adv <= end + EPS && glyphs.len() < 4096 {
            let i = text.len() as u32;
            text.push(ch);
            glyphs.push(PlacedGlyph {
                gid: g.gid,
                x: x - start,
                y: -run.rise,
                advance: adv,
                text_start: i,
                text_end: i + ch.len_utf8() as u32,
            });
            x += adv;
        }
        if glyphs.is_empty() {
            return None;
        }
        let meta = tc.meta(fonts, face);
        Some(Item::Glyphs(GlyphRun {
            face,
            size: run.size,
            color: run.color,
            origin: (start, baseline),
            glyphs,
            text,
            synthetic_bold: meta.synthetic_bold,
            synthetic_italic: meta.synthetic_italic,
            link: None,
            story: self.env.story,
        }))
    }

    /// '-' drawn for a soft hyphen at a line break.
    fn hyphen_glyph(&self, run_i: usize, x: f32, baseline: f32) -> Option<Item> {
        let run = &self.runs[run_i];
        let fonts = self.fonts();
        let face = fonts.resolve(&run.rr.font_ascii, run.rr.bold, run.rr.italic);
        let g = *fonts.shape(face, run.size, "-", &run.features).first()?;
        let info = fonts.face_info(face);
        Some(Item::Glyphs(GlyphRun {
            face,
            size: run.size,
            color: run.color,
            origin: (x, baseline),
            glyphs: vec![PlacedGlyph {
                gid: g.gid,
                x: g.x_offset,
                y: -run.rise - g.y_offset,
                advance: g.x_advance,
                text_start: 0,
                text_end: 1,
            }],
            text: "-".to_owned(),
            synthetic_bold: info.synthetic_bold,
            synthetic_italic: info.synthetic_italic,
            link: run.link.clone(),
            story: self.env.story,
        }))
    }
}

/// Strongly right-to-left character (Hebrew, Arabic, Syriac, Thaana, N'Ko, ...).
fn strong_rtl(c: char) -> bool {
    matches!(c as u32,
        0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF)
}

/// Per byte: the character starting there is laid out right to left. Strong RTL characters
/// are, and so are neutrals (spaces, punctuation) between two of them; digits and Latin stay
/// left to right. A simplified bidi pass for paragraphs whose base direction is LTR.
fn resolve_rtl(text: &str) -> Vec<bool> {
    let mut out = vec![false; text.len()];
    if !text.chars().any(strong_rtl) {
        return out;
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    // Strong direction of each char: Some(true) RTL, Some(false) LTR, None neutral.
    let strong: Vec<Option<bool>> = chars
        .iter()
        .map(|&(_, c)| {
            if strong_rtl(c) {
                Some(true)
            } else if c.is_alphanumeric() || c.is_control() || c == CH_OBJECT {
                Some(false)
            } else {
                None
            }
        })
        .collect();
    let mut next_strong = vec![None; chars.len() + 1];
    for i in (0..chars.len()).rev() {
        next_strong[i] = strong[i].or(next_strong[i + 1]);
    }
    let mut prev: Option<bool> = None;
    for (i, &(off, _)) in chars.iter().enumerate() {
        let r = match strong[i] {
            Some(d) => {
                prev = Some(d);
                d
            }
            None => prev == Some(true) && next_strong[i + 1] == Some(true),
        };
        out[off] = r;
    }
    out
}

fn line(x0: f32, x1: f32, y: f32, width: f32, color: Rgb, style: LineStyle) -> Item {
    Item::Line {
        x0,
        y0: y,
        x1,
        y1: y,
        width,
        color,
        style,
    }
}

/// Clamp an image size from the file.
fn image_size(w: f32, h: f32) -> (f32, f32) {
    let f = |v: f32| {
        if v.is_finite() {
            v.clamp(0.0, 4000.0)
        } else {
            0.0
        }
    };
    (f(w), f(h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbol_families() {
        assert!(is_symbol_family("Symbol"));
        assert!(is_symbol_family(" wingdings 2 "));
        assert!(is_symbol_family("@Wingdings"));
        assert!(!is_symbol_family("Segoe UI Symbol"));
        assert!(!is_symbol_family("Aptos"));
    }

    #[test]
    fn upper_case_expansion_keeps_source_offsets() {
        let mut s = String::new();
        let mut t2s = Vec::new();
        CharOut::upper('ß').push_into(&mut s, &mut t2s, 7);
        CharOut::upper('a').push_into(&mut s, &mut t2s, 9);
        assert_eq!(s, "SSA");
        assert_eq!(t2s, vec![7, 7, 9]);
        assert_eq!(CharOut::upper('1').first(), '1');
    }

    #[test]
    fn rtl_resolution() {
        let t = "abc \u{5D0}\u{5D1} \u{5D2} def";
        let r = resolve_rtl(t);
        let at = |s: &str| r[t.find(s).unwrap()];
        assert!(!at("abc"));
        assert!(at("\u{5D0}"));
        assert!(at(" \u{5D2}"), "space between Hebrew words is RTL");
        assert!(!at(" def"), "space before Latin stays LTR");
        assert!(resolve_rtl("plain").iter().all(|v| !v));
    }

    #[test]
    fn spacing_values() {
        assert_eq!(spacing(160, false), 8.0);
        assert_eq!(spacing(-40, false), 0.0);
        assert_eq!(spacing(0, true), 14.0);
        assert_eq!(floor_boundary("héllo", 2), 1);
        assert_eq!(image_size(f32::NAN, 1e9), (0.0, 4000.0));
    }
}
