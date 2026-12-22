//! Reading property containers: `w:rPr`, `w:pPr`, `w:sectPr`, `w:tblPr`, `w:trPr`,
//! `w:tcPr` and their pieces.
//!
//! Every child we do not model is kept verbatim in the container's `extra` list with
//! `after` set to the canonical name of the closest preceding modelled sibling. Known
//! elements carrying attributes we do not model get an *attribute supplement*: an
//! `OpaqueXml` whose `after` is `"@<element path>"` and whose single empty element holds
//! just those attributes; the writer merges them back into the regenerated element.

use aw_model::*;

use crate::dom::{Dom, Element};
use crate::ns::{self, NsId};
use crate::schema;

/// Marker prefix of attribute supplements in `extra` lists.
pub(crate) const SUPPLEMENT: char = '@';

/// `ST_OnOff`.
pub(crate) fn on_off_str(v: &str) -> Option<bool> {
    match v.trim() {
        "true" | "1" | "on" | "True" | "TRUE" => Some(true),
        "false" | "0" | "off" | "none" | "False" | "FALSE" => Some(false),
        _ => None,
    }
}

/// An OnOff element: no `w:val` means true.
pub(crate) fn on_off(el: &Element<'_>) -> Option<bool> {
    match el.wattr("val") {
        None => Some(true),
        Some(v) => on_off_str(v),
    }
}

/// An OnOff element whose value lives in another namespace (e.g. `w14:val`).
pub(crate) fn on_off_ns(el: &Element<'_>, ns: NsId) -> Option<bool> {
    match el.attr(ns, "val").or_else(|| el.wattr("val")) {
        None => Some(true),
        Some(v) => on_off_str(v),
    }
}

/// Integer parsing that tolerates "240.0" and surrounding whitespace.
pub(crate) fn int(s: &str) -> Option<i64> {
    let s = s.trim();
    if let Ok(v) = s.parse::<i64>() {
        return Some(v);
    }
    let f = s.parse::<f64>().ok()?;
    if f.is_finite() && f.abs() < 9.0e15 {
        Some(f.round() as i64)
    } else {
        None
    }
}

/// Parse an integer into a narrower type.
pub(crate) fn num<T: TryFrom<i64>>(s: &str) -> Option<T> {
    T::try_from(int(s)?).ok()
}

/// `w:val` as an integer.
pub(crate) fn val_num<T: TryFrom<i64>>(el: &Element<'_>) -> Option<T> {
    el.wattr("val").and_then(num)
}

/// A hex byte (`themeTint` etc.).
pub(crate) fn hex_u8(s: &str) -> Option<u8> {
    u8::from_str_radix(s.trim(), 16).ok()
}

/// Store `v` in `slot`; returns whether there was a value (i.e. the element was understood).
pub(crate) fn set<T>(slot: &mut Option<T>, v: Option<T>) -> bool {
    match v {
        Some(v) => {
            *slot = Some(v);
            true
        }
        None => false,
    }
}

/// `w:val` text.
pub(crate) fn val_str(el: &Element<'_>) -> Option<String> {
    el.wattr("val").map(str::to_owned)
}

/// A colour value: `auto` or `RRGGBB`.
pub(crate) fn color_val(s: &str) -> Option<ColorVal> {
    let s = s.trim();
    if s.eq_ignore_ascii_case("auto") {
        return Some(ColorVal::Auto);
    }
    if s.len() == 6
        && let Ok(v) = u32::from_str_radix(s, 16)
    {
        return Some(ColorVal::Rgb(v));
    }
    None
}

/// `themeColor` + tint + shade attributes.
pub(crate) fn theme_ref(
    el: &Element<'_>,
    color: &str,
    tint: &str,
    shade: &str,
) -> Option<ThemeColorRef> {
    let c = ThemeColor::from_ooxml(el.wattr(color)?)?;
    Some(ThemeColorRef {
        color: c,
        tint: el.wattr(tint).and_then(hex_u8),
        shade: el.wattr(shade).and_then(hex_u8),
    })
}

/// `w:val` (or another attribute) + theme attributes as a [`ColorRef`].
pub(crate) fn color_ref(el: &Element<'_>, val_attr: &str) -> ColorRef {
    ColorRef {
        val: el
            .wattr(val_attr)
            .and_then(color_val)
            .unwrap_or(ColorVal::Auto),
        theme: theme_ref(el, "themeColor", "themeTint", "themeShade"),
    }
}

/// Build an attribute supplement for the attributes of `el` that are not in `known`
/// (canonical names; unqualified attributes match their `w:` form). `w:rsid*` noise is
/// dropped.
pub(crate) fn supplement(
    d: &Dom<'_>,
    el: &Element<'_>,
    known: &[&str],
    path: &str,
    out: &mut Vec<OpaqueXml>,
) {
    let mut decls: Vec<(String, String)> = Vec::new();
    let mut attrs: Vec<(String, String)> = Vec::new();
    for a in &el.attrs {
        let k = d.canon_attr(a, &mut decls);
        let alt = if a.ns == NsId::NONE {
            format!("w:{k}")
        } else {
            k.clone()
        };
        if known.contains(&k.as_str()) || known.contains(&alt.as_str()) {
            continue;
        }
        if (a.ns == NsId::W || a.ns == NsId::NONE) && a.local().starts_with("rsid") {
            continue;
        }
        attrs.push((k, a.value.to_string()));
    }
    if attrs.is_empty() {
        return;
    }
    let name = d.canon(el);
    out.push(make_supplement(&name, &attrs, &decls, path));
}

/// Synthesize `<name k="v".../>` as a supplement for `path`.
pub(crate) fn make_supplement(
    name: &str,
    attrs: &[(String, String)],
    decls: &[(String, String)],
    path: &str,
) -> OpaqueXml {
    let mut x = crate::xml::X::new();
    x.open(name);
    for (k, v) in attrs {
        x.a(k, v);
    }
    x.empty();
    let mut ns_list: Vec<(String, String)> = Vec::new();
    let mut add = |p: &str| {
        if p.is_empty() || p == "xml" || ns_list.iter().any(|(q, _)| q == p) {
            return;
        }
        let uri = ns::canonical_uri(p)
            .map(str::to_owned)
            .or_else(|| decls.iter().find(|(q, _)| q == p).map(|(_, u)| u.clone()));
        if let Some(u) = uri {
            ns_list.push((p.to_owned(), u));
        }
    };
    if let Some((p, _)) = name.split_once(':') {
        add(p);
    }
    for (k, _) in attrs {
        if let Some((p, _)) = k.split_once(':') {
            add(p);
        }
    }
    OpaqueXml {
        xml: x.s,
        ns: ns_list,
        after: Some(format!("{SUPPLEMENT}{path}")),
        rel_ids: Vec::new(),
    }
}

/// A tracked-change element (`w:ins`, `w:del`, ...) as a [`Revision`].
pub(crate) fn revision(el: &Element<'_>, kind: RevisionKind, is_move: bool) -> Revision {
    Revision {
        kind,
        id: el.wattr("id").and_then(int),
        author: el.wattr("author").map(str::to_owned),
        date: el.wattr("date").map(str::to_owned),
        is_move,
    }
}

/// Revision kind for a canonical element name.
pub(crate) fn revision_kind(name: &str) -> Option<(RevisionKind, bool)> {
    Some(match name {
        "w:ins" => (RevisionKind::Insert, false),
        "w:del" => (RevisionKind::Delete, false),
        "w:moveTo" => (RevisionKind::Insert, true),
        "w:moveFrom" => (RevisionKind::Delete, true),
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Run properties
// ---------------------------------------------------------------------------

const RFONTS_ATTRS: &[&str] = &[
    "w:ascii",
    "w:hAnsi",
    "w:eastAsia",
    "w:cs",
    "w:asciiTheme",
    "w:hAnsiTheme",
    "w:eastAsiaTheme",
    "w:cstheme",
    "w:hint",
];

fn fonts(d: &Dom<'_>, el: &Element<'_>, extra: &mut Vec<OpaqueXml>) -> FontSpec {
    let s = |k: &str| el.wattr(k).map(str::to_owned);
    let t = |k: &str| el.wattr(k).and_then(ThemeFont::from_ooxml);
    supplement(d, el, RFONTS_ATTRS, "w:rFonts", extra);
    FontSpec {
        ascii: s("ascii"),
        h_ansi: s("hAnsi"),
        east_asia: s("eastAsia"),
        cs: s("cs"),
        ascii_theme: t("asciiTheme"),
        h_ansi_theme: t("hAnsiTheme"),
        east_asia_theme: t("eastAsiaTheme"),
        cs_theme: t("cstheme"),
        hint: s("hint"),
    }
}

/// `w:shd`.
pub(crate) fn shading(el: &Element<'_>) -> Shading {
    Shading {
        pattern: el.wattr("val").unwrap_or("clear").to_owned(),
        color: ColorRef {
            val: el
                .wattr("color")
                .and_then(color_val)
                .unwrap_or(ColorVal::Auto),
            theme: theme_ref(el, "themeColor", "themeTint", "themeShade"),
        },
        fill: ColorRef {
            val: el
                .wattr("fill")
                .and_then(color_val)
                .unwrap_or(ColorVal::Auto),
            theme: theme_ref(el, "themeFill", "themeFillTint", "themeFillShade"),
        },
    }
}

const SHD_ATTRS: &[&str] = &[
    "w:val",
    "w:color",
    "w:themeColor",
    "w:themeTint",
    "w:themeShade",
    "w:fill",
    "w:themeFill",
    "w:themeFillTint",
    "w:themeFillShade",
];

/// Read `w:rPr`. With `mark` set, `w:ins`/`w:del`/`w:moveFrom`/`w:moveTo` are the
/// paragraph mark's revision and are returned separately.
pub(crate) fn read_rpr(d: &Dom<'_>, el: &Element<'_>, mark: bool) -> (RunProps, Option<Revision>) {
    let mut rp = RunProps::default();
    // What a U+FFFD of a text file stands for, on a run's `w:rPr` (`textid` checks it).
    if !mark {
        rp.extra.extend(crate::textid::raw_of_rpr(el));
    }
    let mut rev = None;
    let mut last: Option<String> = None;
    for c in el.elems() {
        let name = d.canon(c);
        let ok = match name.as_str() {
            "w:ins" | "w:del" | "w:moveFrom" | "w:moveTo" if mark && rev.is_none() => {
                match revision_kind(&name) {
                    Some((k, m)) => {
                        rev = Some(revision(c, k, m));
                        true
                    }
                    None => false,
                }
            }
            "w:rStyle" => set(&mut rp.style, val_str(c)),
            "w:rFonts" => {
                rp.fonts = Some(fonts(d, c, &mut rp.extra));
                true
            }
            "w:b" => set(&mut rp.bold, on_off(c)),
            "w:bCs" => set(&mut rp.bold_cs, on_off(c)),
            "w:i" => set(&mut rp.italic, on_off(c)),
            "w:iCs" => set(&mut rp.italic_cs, on_off(c)),
            "w:caps" => set(&mut rp.caps, on_off(c)),
            "w:smallCaps" => set(&mut rp.small_caps, on_off(c)),
            "w:strike" => set(&mut rp.strike, on_off(c)),
            "w:dstrike" => set(&mut rp.dstrike, on_off(c)),
            "w:outline" => set(&mut rp.outline, on_off(c)),
            "w:shadow" => set(&mut rp.shadow, on_off(c)),
            "w:emboss" => set(&mut rp.emboss, on_off(c)),
            "w:imprint" => set(&mut rp.imprint, on_off(c)),
            "w:noProof" => set(&mut rp.no_proof, on_off(c)),
            "w:vanish" => set(&mut rp.hidden, on_off(c)),
            "w:rtl" => set(&mut rp.rtl, on_off(c)),
            "w:color" => match c.wattr("val").and_then(color_val) {
                Some(v) => {
                    rp.color = Some(ColorRef {
                        val: v,
                        theme: theme_ref(c, "themeColor", "themeTint", "themeShade"),
                    });
                    true
                }
                None => false,
            },
            "w:spacing" => set(&mut rp.char_spacing, val_num(c)),
            "w:w" => set(&mut rp.scale, val_num(c)),
            "w:kern" => set(&mut rp.kern, val_num(c)),
            "w:position" => set(&mut rp.position, val_num(c)),
            "w:sz" => set(&mut rp.size, val_num(c)),
            "w:szCs" => set(&mut rp.size_cs, val_num(c)),
            "w:highlight" => set(
                &mut rp.highlight,
                c.wattr("val").and_then(Highlight::from_ooxml),
            ),
            "w:u" => {
                let has_color = c.wattr("color").is_some() || c.wattr("themeColor").is_some();
                rp.underline = Some(Underline {
                    style: UnderlineStyle::from_ooxml(c.wattr("val").unwrap_or("single")),
                    color: has_color.then(|| color_ref(c, "color")),
                });
                true
            }
            "w:shd" => {
                rp.shading = Some(shading(c));
                supplement(d, c, SHD_ATTRS, "w:rPr/w:shd", &mut rp.extra);
                true
            }
            "w:vertAlign" => set(
                &mut rp.vert_align,
                match c.wattr("val") {
                    Some("superscript") => Some(VertAlign::Superscript),
                    Some("subscript") => Some(VertAlign::Subscript),
                    Some("baseline") => Some(VertAlign::Baseline),
                    _ => None,
                },
            ),
            "w:lang" => {
                rp.lang = c.wattr("val").map(str::to_owned);
                rp.lang_ea = c.wattr("eastAsia").map(str::to_owned);
                rp.lang_bidi = c.wattr("bidi").map(str::to_owned);
                true
            }
            "w14:ligatures" => set(
                &mut rp.ligatures,
                c.attr(NsId::W14, "val").and_then(Ligatures::from_ooxml),
            ),
            "w14:cntxtAlts" => set(&mut rp.contextual_alternates, on_off_ns(c, NsId::W14)),
            _ => false,
        };
        if !ok {
            rp.extra.push(d.opaque(c, last.clone()));
        }
        if ok || schema::rank(schema::RPR, &name).is_some() {
            last = Some(name);
        }
    }
    (rp, rev)
}

// ---------------------------------------------------------------------------
// Paragraph properties
// ---------------------------------------------------------------------------

/// `w:jc` for paragraphs: (mapped, raw when not an exact Word value).
pub(crate) fn justify(v: &str) -> (Justify, Option<String>) {
    match v {
        "left" => (Justify::Left, None),
        "center" => (Justify::Center, None),
        "right" => (Justify::Right, None),
        "both" => (Justify::Both, None),
        "distribute" => (Justify::Distribute, None),
        "start" => (Justify::Left, Some(v.to_owned())),
        "end" => (Justify::Right, Some(v.to_owned())),
        other => (Justify::Other, Some(other.to_owned())),
    }
}

/// A border edge.
pub(crate) fn border(
    d: &Dom<'_>,
    el: &Element<'_>,
    path: &str,
    extra: &mut Vec<OpaqueXml>,
) -> Border {
    supplement(
        d,
        el,
        &[
            "w:val",
            "w:sz",
            "w:space",
            "w:color",
            "w:themeColor",
            "w:themeTint",
            "w:themeShade",
        ],
        path,
        extra,
    );
    Border {
        style: el.wattr("val").unwrap_or("nil").to_owned(),
        size: el.wattr("sz").and_then(num).unwrap_or(0),
        space: el.wattr("space").and_then(num).unwrap_or(0),
        color: color_ref(el, "color"),
    }
}

fn para_borders(d: &Dom<'_>, el: &Element<'_>, extra: &mut Vec<OpaqueXml>) -> ParaBorders {
    let mut b = ParaBorders::default();
    for c in el.elems() {
        if c.ns != NsId::W {
            continue;
        }
        let edge = match c.local() {
            "top" => &mut b.top,
            "left" | "start" => &mut b.left,
            "bottom" => &mut b.bottom,
            "right" | "end" => &mut b.right,
            "between" => &mut b.between,
            "bar" => &mut b.bar,
            _ => continue,
        };
        let key = format!(
            "w:pBdr/w:{}",
            match c.local() {
                "start" => "left",
                "end" => "right",
                l => l,
            }
        );
        *edge = Some(border(d, c, &key, extra));
    }
    b
}

fn tabs(el: &Element<'_>) -> Vec<TabStop> {
    let mut out = Vec::new();
    for t in el.elems().filter(|c| c.is(NsId::W, "tab")) {
        let kind = match t.wattr("val") {
            Some("left") | Some("start") => TabKind::Left,
            Some("center") => TabKind::Center,
            Some("right") | Some("end") => TabKind::Right,
            Some("decimal") => TabKind::Decimal,
            Some("bar") => TabKind::Bar,
            Some("clear") => TabKind::Clear,
            Some("num") => TabKind::Num,
            _ => continue,
        };
        let leader = match t.wattr("leader") {
            Some("dot") => TabLeader::Dot,
            Some("hyphen") => TabLeader::Hyphen,
            Some("underscore") => TabLeader::Underscore,
            Some("heavy") => TabLeader::Heavy,
            Some("middleDot") => TabLeader::MiddleDot,
            _ => TabLeader::None,
        };
        let Some(pos) = t.wattr("pos").and_then(num) else {
            continue;
        };
        out.push(TabStop { pos, kind, leader });
    }
    out
}

/// What `read_ppr` returns besides the properties.
pub(crate) struct PPrExtras {
    pub mark: Option<RunProps>,
    pub mark_rev: Option<Revision>,
}

/// Read `w:pPr`. `sect` reads a nested `w:sectPr` (it needs the part's relationships).
pub(crate) fn read_ppr(
    d: &Dom<'_>,
    el: &Element<'_>,
    sect: &mut dyn FnMut(&Dom<'_>, &Element<'_>) -> SectionProps,
) -> (ParaProps, PPrExtras) {
    let mut pp = ParaProps::default();
    // A text file's line end, on `w:pPr` (`textid` checks it).
    pp.extra.extend(crate::textid::eol_of_ppr(el));
    let mut ex = PPrExtras {
        mark: None,
        mark_rev: None,
    };
    let mut last: Option<String> = None;
    for c in el.elems() {
        let name = d.canon(c);
        let ok = match name.as_str() {
            "w:pStyle" => set(&mut pp.style, val_str(c)),
            "w:keepNext" => set(&mut pp.keep_next, on_off(c)),
            "w:keepLines" => set(&mut pp.keep_lines, on_off(c)),
            "w:pageBreakBefore" => set(&mut pp.page_break_before, on_off(c)),
            "w:widowControl" => set(&mut pp.widow_control, on_off(c)),
            "w:suppressLineNumbers" => set(&mut pp.suppress_line_numbers, on_off(c)),
            "w:suppressAutoHyphens" => set(&mut pp.suppress_auto_hyphens, on_off(c)),
            "w:contextualSpacing" => set(&mut pp.contextual_spacing, on_off(c)),
            "w:mirrorIndents" => set(&mut pp.mirror_indents, on_off(c)),
            "w:bidi" => set(&mut pp.bidi, on_off(c)),
            "w:numPr" => {
                let ilvl = c.child(NsId::W, "ilvl").and_then(val_num::<u8>);
                let num_id = c.child(NsId::W, "numId").and_then(val_num::<u32>);
                let simple = c
                    .elems()
                    .all(|g| g.is(NsId::W, "ilvl") || g.is(NsId::W, "numId"));
                match num_id {
                    Some(n) if simple => {
                        pp.numbering = Some(NumRef {
                            num_id: n,
                            ilvl: ilvl.unwrap_or(0),
                        });
                        true
                    }
                    _ => false,
                }
            }
            "w:pBdr" => {
                pp.borders = Some(para_borders(d, c, &mut pp.extra));
                true
            }
            "w:shd" => {
                pp.shading = Some(shading(c));
                supplement(d, c, SHD_ATTRS, "w:pPr/w:shd", &mut pp.extra);
                true
            }
            "w:tabs" => {
                pp.tabs = Some(tabs(c));
                true
            }
            "w:spacing" => {
                pp.space_before = c.wattr("before").and_then(num);
                pp.space_before_auto = c.wattr("beforeAutospacing").and_then(on_off_str);
                pp.space_after = c.wattr("after").and_then(num);
                pp.space_after_auto = c.wattr("afterAutospacing").and_then(on_off_str);
                pp.line = c.wattr("line").and_then(num);
                pp.line_rule = match c.wattr("lineRule") {
                    Some("auto") => Some(LineRule::Auto),
                    Some("exact") => Some(LineRule::Exact),
                    Some("atLeast") => Some(LineRule::AtLeast),
                    _ => None,
                };
                supplement(
                    d,
                    c,
                    &[
                        "w:before",
                        "w:beforeAutospacing",
                        "w:after",
                        "w:afterAutospacing",
                        "w:line",
                        "w:lineRule",
                    ],
                    "w:pPr/w:spacing",
                    &mut pp.extra,
                );
                true
            }
            "w:ind" => {
                pp.ind_left = c.wattr("left").or_else(|| c.wattr("start")).and_then(num);
                pp.ind_right = c.wattr("right").or_else(|| c.wattr("end")).and_then(num);
                pp.ind_first_line = c.wattr("firstLine").and_then(num);
                pp.ind_hanging = c.wattr("hanging").and_then(num);
                supplement(
                    d,
                    c,
                    &[
                        "w:left",
                        "w:start",
                        "w:right",
                        "w:end",
                        "w:firstLine",
                        "w:hanging",
                    ],
                    "w:pPr/w:ind",
                    &mut pp.extra,
                );
                true
            }
            "w:jc" => match c.wattr("val") {
                Some(v) => {
                    let (j, raw) = justify(v);
                    pp.jc = Some(j);
                    pp.jc_raw = raw;
                    true
                }
                None => false,
            },
            "w:outlineLvl" => set(&mut pp.outline_lvl, val_num(c)),
            "w:rPr" => {
                let (rp, rev) = read_rpr(d, c, true);
                ex.mark = Some(rp);
                ex.mark_rev = rev;
                true
            }
            "w:sectPr" => {
                pp.section = Some(Box::new(sect(d, c)));
                true
            }
            _ => false,
        };
        if !ok {
            pp.extra.push(d.opaque(c, last.clone()));
        }
        if ok || schema::rank(schema::PPR, &name).is_some() {
            last = Some(name);
        }
    }
    (pp, ex)
}

// ---------------------------------------------------------------------------
// Section properties
// ---------------------------------------------------------------------------

/// Read `w:sectPr`. `hf` maps (header?, reference rel id) to a header/footer id.
pub(crate) fn read_sect(
    d: &Dom<'_>,
    el: &Element<'_>,
    hf: &mut dyn FnMut(HfType, &str) -> Option<HfId>,
) -> SectionProps {
    let mut s = SectionProps::letter();
    s.doc_grid_line_pitch = None;
    let mut last: Option<String> = None;
    for c in el.elems() {
        let name = d.canon(c);
        let ok = match name.as_str() {
            "w:headerReference" | "w:footerReference" => {
                let is_header = name == "w:headerReference";
                let kind = match c.wattr("type") {
                    Some("first") => HdrFtrKind::First,
                    Some("even") => HdrFtrKind::Even,
                    _ => HdrFtrKind::Default,
                };
                let rid = c.attr(NsId::R, "id");
                match rid.and_then(|r| {
                    hf(
                        if is_header {
                            HfType::Header
                        } else {
                            HfType::Footer
                        },
                        r,
                    )
                }) {
                    Some(id) => {
                        let r = HdrFtrRef { kind, id };
                        if is_header {
                            s.headers.push(r);
                        } else {
                            s.footers.push(r);
                        }
                        true
                    }
                    // A reference whose relationship or part is missing (or of the
                    // wrong type) cannot be kept: written back it would point at a
                    // relationship the package no longer has. Drop it, as Word's
                    // repair does.
                    None => true,
                }
            }
            "w:type" => {
                let start = match c.wattr("val") {
                    Some("continuous") => Some(SectionStart::Continuous),
                    Some("evenPage") => Some(SectionStart::EvenPage),
                    Some("oddPage") => Some(SectionStart::OddPage),
                    Some("nextColumn") => Some(SectionStart::NextColumn),
                    Some("nextPage") | None => Some(SectionStart::NextPage),
                    _ => None,
                };
                match start {
                    Some(v) => {
                        s.start = v;
                        true
                    }
                    None => false,
                }
            }
            "w:pgSz" => {
                if let Some(w) = c.wattr("w").and_then(num) {
                    s.page_width = w;
                }
                if let Some(h) = c.wattr("h").and_then(num) {
                    s.page_height = h;
                }
                s.landscape = c.wattr("orient") == Some("landscape");
                supplement(d, c, &["w:w", "w:h", "w:orient"], "w:pgSz", &mut s.extra);
                true
            }
            "w:pgMar" => {
                let g = |k: &str| c.wattr(k).and_then(num);
                if let Some(v) = g("top") {
                    s.margin_top = v;
                }
                if let Some(v) = g("right") {
                    s.margin_right = v;
                }
                if let Some(v) = g("bottom") {
                    s.margin_bottom = v;
                }
                if let Some(v) = g("left") {
                    s.margin_left = v;
                }
                if let Some(v) = g("header") {
                    s.margin_header = v;
                }
                if let Some(v) = g("footer") {
                    s.margin_footer = v;
                }
                if let Some(v) = g("gutter") {
                    s.gutter = v;
                }
                supplement(
                    d,
                    c,
                    &[
                        "w:top", "w:right", "w:bottom", "w:left", "w:header", "w:footer",
                        "w:gutter",
                    ],
                    "w:pgMar",
                    &mut s.extra,
                );
                true
            }
            "w:pgNumType" => {
                s.page_numbering = PageNumbering {
                    fmt: c.wattr("fmt").map(str::to_owned),
                    start: c.wattr("start").and_then(num),
                };
                supplement(d, c, &["w:fmt", "w:start"], "w:pgNumType", &mut s.extra);
                true
            }
            "w:cols" => {
                let mut cols = Columns::default();
                if let Some(n) = c.wattr("num").and_then(num) {
                    cols.count = n;
                }
                if let Some(sp) = c.wattr("space").and_then(num) {
                    cols.space = sp;
                }
                cols.equal_width = c.wattr("equalWidth").and_then(on_off_str).unwrap_or(true);
                cols.separator = c.wattr("sep").and_then(on_off_str).unwrap_or(false);
                for col in c.elems().filter(|e| e.is(NsId::W, "col")) {
                    let w = col.wattr("w").and_then(num).unwrap_or(0);
                    let sp = col.wattr("space").and_then(num).unwrap_or(0);
                    cols.cols.push((w, sp));
                }
                s.columns = cols;
                supplement(
                    d,
                    c,
                    &["w:num", "w:space", "w:equalWidth", "w:sep"],
                    "w:cols",
                    &mut s.extra,
                );
                true
            }
            "w:titlePg" => match on_off(c) {
                Some(v) => {
                    s.title_page = v;
                    true
                }
                None => false,
            },
            "w:vAlign" => match c.wattr("val") {
                Some(v) => {
                    s.v_align = Some(v.to_owned());
                    true
                }
                None => false,
            },
            "w:docGrid" => {
                s.doc_grid_line_pitch = c.wattr("linePitch").and_then(num);
                s.doc_grid_type = c.wattr("type").map(str::to_owned);
                supplement(d, c, &["w:linePitch", "w:type"], "w:docGrid", &mut s.extra);
                true
            }
            _ => false,
        };
        if !ok {
            s.extra.push(d.opaque(c, last.clone()));
        }
        if ok || schema::rank(schema::SECTPR, &name).is_some() {
            last = Some(name);
        }
    }
    s
}

// ---------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------

/// ST_TblWidth.
pub(crate) fn tbl_width(el: &Element<'_>) -> Option<TableWidth> {
    let w = el.wattr("w").unwrap_or("0").trim();
    Some(match el.wattr("type").unwrap_or("dxa") {
        "auto" => TableWidth::Auto,
        "nil" => TableWidth::Nil,
        "pct" => match w.strip_suffix('%') {
            Some(p) => TableWidth::Pct((p.trim().parse::<f64>().ok()? * 50.0).round() as i32),
            None => TableWidth::Pct(num(w)?),
        },
        "dxa" => TableWidth::Dxa(num(w)?),
        _ => return None,
    })
}

fn table_borders(
    d: &Dom<'_>,
    el: &Element<'_>,
    prefix: &str,
    extra: &mut Vec<OpaqueXml>,
) -> TableBorders {
    let mut b = TableBorders::default();
    for c in el.elems() {
        if c.ns != NsId::W {
            continue;
        }
        let (edge, name) = match c.local() {
            "top" => (&mut b.top, "top"),
            "left" | "start" => (&mut b.left, "left"),
            "bottom" => (&mut b.bottom, "bottom"),
            "right" | "end" => (&mut b.right, "right"),
            "insideH" => (&mut b.inside_h, "insideH"),
            "insideV" => (&mut b.inside_v, "insideV"),
            _ => continue,
        };
        *edge = Some(border(d, c, &format!("{prefix}/w:{name}"), extra));
    }
    b
}

fn margins(el: &Element<'_>) -> CellMargins {
    let mut m = CellMargins::default();
    for c in el.elems() {
        if c.ns != NsId::W || c.wattr("type").is_some_and(|t| t != "dxa") {
            continue;
        }
        let v = c.wattr("w").and_then(num);
        match c.local() {
            "top" => m.top = v,
            "left" | "start" => m.left = v,
            "bottom" => m.bottom = v,
            "right" | "end" => m.right = v,
            _ => {}
        }
    }
    m
}

fn margins_simple(el: &Element<'_>) -> bool {
    el.elems().all(|c| {
        c.ns == NsId::W
            && matches!(
                c.local(),
                "top" | "left" | "start" | "bottom" | "right" | "end"
            )
            && c.wattr("type").is_none_or(|t| t == "dxa")
    })
}

/// Read `w:tblPr`.
pub(crate) fn read_tblpr(d: &Dom<'_>, el: &Element<'_>) -> TableProps {
    let mut t = TableProps::default();
    let mut last: Option<String> = None;
    for c in el.elems() {
        let name = d.canon(c);
        let ok = match name.as_str() {
            "w:tblStyle" => set(&mut t.style, val_str(c)),
            "w:tblW" => set(&mut t.width, tbl_width(c)),
            "w:jc" => set(&mut t.jc, val_str(c)),
            "w:tblInd" if c.wattr("type").is_none_or(|v| v == "dxa") => {
                set(&mut t.indent, c.wattr("w").and_then(num))
            }
            "w:tblBorders" => {
                t.borders = Some(table_borders(d, c, "w:tblBorders", &mut t.extra));
                true
            }
            "w:shd" => {
                t.shading = Some(shading(c));
                supplement(d, c, SHD_ATTRS, "w:tblPr/w:shd", &mut t.extra);
                true
            }
            "w:tblLayout" => set(
                &mut t.fixed_layout,
                match c.wattr("type") {
                    Some("fixed") => Some(true),
                    Some("autofit") | None => Some(false),
                    _ => None,
                },
            ),
            "w:tblCellMar" if margins_simple(c) => {
                t.cell_margins = Some(margins(c));
                true
            }
            "w:tblCellSpacing" if c.wattr("type").is_none_or(|v| v == "dxa") => {
                set(&mut t.cell_spacing, c.wattr("w").and_then(num))
            }
            "w:tblLook" => {
                let mut decls = Vec::new();
                let pairs: Vec<(String, String)> = c
                    .attrs
                    .iter()
                    .map(|a| (d.canon_attr(a, &mut decls), a.value.to_string()))
                    .collect();
                if decls.is_empty() {
                    t.look = Some(pairs);
                    true
                } else {
                    false
                }
            }
            "w:tblCaption" => set(&mut t.caption, val_str(c)),
            "w:tblDescription" => set(&mut t.description, val_str(c)),
            _ => false,
        };
        if !ok {
            t.extra.push(d.opaque(c, last.clone()));
        }
        if ok || schema::rank(schema::TBLPR, &name).is_some() {
            last = Some(name);
        }
    }
    t
}

/// Read `w:trPr`.
pub(crate) fn read_trpr(d: &Dom<'_>, el: &Element<'_>) -> RowProps {
    let mut r = RowProps::default();
    let mut last: Option<String> = None;
    for c in el.elems() {
        let name = d.canon(c);
        let ok = match name.as_str() {
            "w:trHeight" => match c.wattr("val").and_then(num) {
                Some(h) => {
                    let rule = match c.wattr("hRule") {
                        Some("exact") => HeightRule::Exact,
                        Some("auto") => HeightRule::Auto,
                        _ => HeightRule::AtLeast,
                    };
                    r.height = Some((h, rule));
                    true
                }
                None => false,
            },
            "w:tblHeader" => set(&mut r.header, on_off(c)),
            "w:cantSplit" => set(&mut r.cant_split, on_off(c)),
            "w:jc" => set(&mut r.jc, val_str(c)),
            "w:gridBefore" => set(&mut r.grid_before, val_num(c)),
            "w:gridAfter" => set(&mut r.grid_after, val_num(c)),
            _ => false,
        };
        if !ok {
            r.extra.push(d.opaque(c, last.clone()));
        }
        if ok || schema::rank(schema::TRPR, &name).is_some() {
            last = Some(name);
        }
    }
    r
}

/// Legacy horizontal merge state found in a `w:tcPr`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HMerge {
    Restart,
    Continue,
}

/// Read `w:tcPr`; also returns a legacy `w:hMerge` state (converted to gridSpan by the
/// caller).
pub(crate) fn read_tcpr(d: &Dom<'_>, el: &Element<'_>) -> (CellProps, Option<HMerge>) {
    let mut t = CellProps::default();
    let mut hmerge = None;
    let mut last: Option<String> = None;
    for c in el.elems() {
        let name = d.canon(c);
        let ok = match name.as_str() {
            "w:tcW" => set(&mut t.width, tbl_width(c)),
            "w:gridSpan" => set(&mut t.grid_span, val_num(c)),
            "w:hMerge" => {
                hmerge = Some(if c.wattr("val") == Some("restart") {
                    HMerge::Restart
                } else {
                    HMerge::Continue
                });
                true
            }
            "w:vMerge" => {
                t.v_merge = Some(if c.wattr("val") == Some("restart") {
                    VMerge::Restart
                } else {
                    VMerge::Continue
                });
                true
            }
            "w:tcBorders" => {
                let b = table_borders(d, c, "w:tcBorders", &mut t.extra);
                let diag: Vec<&Element<'_>> = c
                    .elems()
                    .filter(|e| e.is(NsId::W, "tl2br") || e.is(NsId::W, "tr2bl"))
                    .collect();
                if !diag.is_empty() {
                    t.extra
                        .push(d.opaque_many(&diag, Some(format!("{SUPPLEMENT}w:tcBorders/"))));
                }
                t.borders = Some(b);
                true
            }
            "w:shd" => {
                t.shading = Some(shading(c));
                supplement(d, c, SHD_ATTRS, "w:tcPr/w:shd", &mut t.extra);
                true
            }
            "w:tcMar" if margins_simple(c) => {
                t.margins = Some(margins(c));
                true
            }
            "w:vAlign" => set(
                &mut t.v_align,
                match c.wattr("val") {
                    Some("top") => Some(CellVAlign::Top),
                    Some("center") => Some(CellVAlign::Center),
                    Some("bottom") => Some(CellVAlign::Bottom),
                    _ => None,
                },
            ),
            "w:noWrap" => set(&mut t.no_wrap, on_off(c)),
            "w:textDirection" => set(&mut t.text_direction, val_str(c)),
            _ => false,
        };
        if !ok {
            t.extra.push(d.opaque(c, last.clone()));
        }
        if ok || schema::rank(schema::TCPR, &name).is_some() {
            last = Some(name);
        }
    }
    (t, hmerge)
}

/// Field type of an instruction (first token, upper-cased) when we evaluate it.
pub(crate) fn field_kind(instr: &str) -> Option<FieldKind> {
    let tok = instr.split_whitespace().next()?;
    match tok.to_ascii_uppercase().as_str() {
        "PAGE" => Some(FieldKind::Page),
        "NUMPAGES" => Some(FieldKind::NumPages),
        "SECTIONPAGES" => Some(FieldKind::SectionPages),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::parse;

    fn el_of(xml: &str) -> String {
        format!(
            r#"<x xmlns:w="{}" xmlns:w14="{}" xmlns:r="{}">{xml}</x>"#,
            ns::W,
            ns::W14,
            ns::R
        )
    }

    #[test]
    fn on_off_values() {
        assert_eq!(on_off_str("1"), Some(true));
        assert_eq!(on_off_str("off"), Some(false));
        assert_eq!(on_off_str("maybe"), None);
        assert_eq!(int("240.0"), Some(240));
        assert_eq!(num::<u16>("-1"), None);
        assert_eq!(num::<i16>("-24"), Some(-24));
    }

    #[test]
    fn reads_run_properties_and_keeps_unknown() {
        let src = el_of(
            r#"<w:rPr><w:rStyle w:val="Strong"/><w:b/><w:i w:val="0"/><w:webHidden/><w:color w:val="FF0000" w:themeColor="accent1" w:themeShade="BF"/><w:sz w:val="28"/><w:u w:val="double" w:color="00FF00"/><w14:ligatures w14:val="standardContextual"/><w:lang w:val="en-GB" w:eastAsia="ja-JP"/></w:rPr>"#,
        );
        let d = parse(&src).unwrap();
        let rpr = d.root.elems().next().unwrap();
        let (rp, rev) = read_rpr(&d, rpr, false);
        assert!(rev.is_none());
        assert_eq!(rp.style.as_deref(), Some("Strong"));
        assert_eq!(rp.bold, Some(true));
        assert_eq!(rp.italic, Some(false));
        assert_eq!(rp.size, Some(28));
        let c = rp.color.unwrap();
        assert_eq!(c.val, ColorVal::Rgb(0xFF0000));
        assert_eq!(c.theme.unwrap().shade, Some(0xBF));
        let u = rp.underline.unwrap();
        assert_eq!(u.style, UnderlineStyle::Double);
        assert_eq!(u.color.unwrap().val, ColorVal::Rgb(0x00FF00));
        assert_eq!(rp.ligatures, Some(Ligatures::StandardContextual));
        assert_eq!(rp.lang.as_deref(), Some("en-GB"));
        assert_eq!(rp.lang_ea.as_deref(), Some("ja-JP"));
        assert_eq!(rp.extra.len(), 1);
        assert_eq!(rp.extra[0].xml, "<w:webHidden/>");
        assert_eq!(rp.extra[0].after.as_deref(), Some("w:i"));
    }

    #[test]
    fn invalid_values_are_kept_verbatim() {
        let src = el_of(r#"<w:rPr><w:sz w:val="big"/></w:rPr>"#);
        let d = parse(&src).unwrap();
        let (rp, _) = read_rpr(&d, d.root.elems().next().unwrap(), false);
        assert_eq!(rp.size, None);
        assert_eq!(rp.extra[0].xml, r#"<w:sz w:val="big"/>"#);
    }

    #[test]
    fn reads_paragraph_properties_with_supplements() {
        let src = el_of(
            r#"<w:pPr><w:pStyle w:val="Heading1"/><w:framePr w:w="100"/><w:numPr><w:ilvl w:val="1"/><w:numId w:val="3"/></w:numPr><w:spacing w:before="240" w:beforeLines="100" w:line="360" w:lineRule="auto"/><w:ind w:start="720" w:hanging="360"/><w:jc w:val="end"/><w:rPr><w:ins w:id="4" w:author="A"/><w:b/></w:rPr></w:pPr>"#,
        );
        let d = parse(&src).unwrap();
        let mut sect = |_: &Dom<'_>, _: &Element<'_>| SectionProps::letter();
        let (pp, ex) = read_ppr(&d, d.root.elems().next().unwrap(), &mut sect);
        assert_eq!(pp.style.as_deref(), Some("Heading1"));
        assert_eq!(pp.numbering, Some(NumRef { num_id: 3, ilvl: 1 }));
        assert_eq!(pp.space_before, Some(240));
        assert_eq!(pp.line, Some(360));
        assert_eq!(pp.line_rule, Some(LineRule::Auto));
        assert_eq!(pp.ind_left, Some(720));
        assert_eq!(pp.ind_hanging, Some(360));
        assert_eq!(pp.jc, Some(Justify::Right));
        assert_eq!(pp.jc_raw.as_deref(), Some("end"));
        assert_eq!(ex.mark.unwrap().bold, Some(true));
        assert_eq!(ex.mark_rev.unwrap().id, Some(4));
        assert_eq!(pp.extra.len(), 2);
        assert_eq!(pp.extra[0].xml, r#"<w:framePr w:w="100"/>"#);
        assert_eq!(pp.extra[0].after.as_deref(), Some("w:pStyle"));
        assert_eq!(pp.extra[1].xml, r#"<w:spacing w:beforeLines="100"/>"#);
        assert_eq!(pp.extra[1].after.as_deref(), Some("@w:pPr/w:spacing"));
    }

    #[test]
    fn reads_sections() {
        let src = el_of(
            r#"<w:sectPr><w:headerReference w:type="first" r:id="rId9"/><w:type w:val="continuous"/><w:pgSz w:w="16838" w:h="11906" w:orient="landscape" w:code="9"/><w:pgMar w:top="1417" w:right="1417" w:bottom="1134" w:left="1417" w:header="708" w:footer="708" w:gutter="0"/><w:cols w:num="2" w:space="708"/><w:titlePg/><w:docGrid w:linePitch="360" w:charSpace="4096"/></w:sectPr>"#,
        );
        let d = parse(&src).unwrap();
        let mut hf = |t: HfType, r: &str| (t == HfType::Header && r == "rId9").then_some(HfId(0));
        let s = read_sect(&d, d.root.elems().next().unwrap(), &mut hf);
        assert_eq!(
            s.headers,
            vec![HdrFtrRef {
                kind: HdrFtrKind::First,
                id: HfId(0)
            }]
        );
        assert_eq!(s.start, SectionStart::Continuous);
        assert!(s.landscape);
        assert_eq!((s.page_width, s.page_height), (16838, 11906));
        assert_eq!(s.margin_bottom, 1134);
        assert_eq!(s.columns.count, 2);
        assert_eq!(s.columns.space, 708);
        assert!(s.title_page);
        assert_eq!(s.doc_grid_line_pitch, Some(360));
        let sup: Vec<&str> = s.extra.iter().map(|e| e.xml.as_str()).collect();
        assert_eq!(
            sup,
            vec![
                r#"<w:pgSz w:code="9"/>"#,
                r#"<w:docGrid w:charSpace="4096"/>"#
            ]
        );
    }

    #[test]
    fn table_widths() {
        let src = el_of(
            r#"<w:a w:w="50%" w:type="pct"/><w:b w:w="2500" w:type="pct"/><w:c w:w="0" w:type="auto"/><w:d w:w="9350"/><w:e w:type="weird"/>"#,
        );
        let d = parse(&src).unwrap();
        let v: Vec<Option<TableWidth>> = d.root.elems().map(tbl_width).collect();
        assert_eq!(
            v,
            vec![
                Some(TableWidth::Pct(2500)),
                Some(TableWidth::Pct(2500)),
                Some(TableWidth::Auto),
                Some(TableWidth::Dxa(9350)),
                None
            ]
        );
    }

    #[test]
    fn field_kinds() {
        assert_eq!(
            field_kind(" PAGE   \\* MERGEFORMAT "),
            Some(FieldKind::Page)
        );
        assert_eq!(field_kind("numpages"), Some(FieldKind::NumPages));
        assert_eq!(field_kind(" TOC \\o "), None);
        assert_eq!(field_kind("   "), None);
    }
}
