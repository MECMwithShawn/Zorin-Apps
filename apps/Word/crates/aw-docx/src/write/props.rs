//! Writing property containers in schema order, merging back the verbatim children and
//! attribute supplements the reader kept.

use aw_model::*;

use crate::conv;
use crate::schema;
use crate::xml::{self, NsTracker, X};

/// Marker that starts the `after` of an attribute supplement (see `read::props`).
const SUPPLEMENT: char = '@';

/// One child of a schema-ordered container.
enum Item<'a> {
    Gen(String),
    Op(&'a OpaqueXml),
}

/// Collects known (generated) and preserved children and emits them in schema order:
/// generated elements by their own rank, preserved ones by their own rank when the
/// name is in the order list, otherwise right after the sibling they followed.
pub(crate) struct Ordered<'a> {
    order: &'static [&'static str],
    items: Vec<((usize, u8, usize), Item<'a>)>,
    seq: usize,
}

impl<'a> Ordered<'a> {
    pub fn new(order: &'static [&'static str]) -> Self {
        Self {
            order,
            items: Vec::new(),
            seq: 0,
        }
    }

    fn key(&mut self, rank: usize, minor: u8) -> (usize, u8, usize) {
        self.seq += 1;
        (rank, minor, self.seq)
    }

    /// A generated element named `name` (canonical).
    pub fn push(&mut self, name: &str, xml: String) {
        let rank = schema::rank(self.order, name)
            .map(|r| r + 1)
            .unwrap_or(usize::MAX - 1);
        let k = self.key(rank, 1);
        self.items.push((k, Item::Gen(xml)));
    }

    /// Preserved children (attribute supplements and wrapper marks, which are not
    /// children of the container, are skipped).
    pub fn extras(&mut self, extras: impl IntoIterator<Item = &'a OpaqueXml>) {
        for op in extras {
            if op
                .after
                .as_deref()
                .is_some_and(|a| a.starts_with(SUPPLEMENT) || a.starts_with(conv::WRAP_PREFIX))
            {
                continue;
            }
            let own = xml::opaque_name(op).and_then(|n| schema::rank(self.order, &n));
            let k = match (own, op.after.as_deref()) {
                (Some(r), _) => self.key(r + 1, 2),
                (None, Some(after)) => match schema::rank(self.order, after) {
                    Some(r) => self.key(r + 1, 3),
                    None => self.key(usize::MAX, 0),
                },
                (None, None) => self.key(0, 0),
            };
            self.items.push((k, Item::Op(op)));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Emit the children in order.
    pub fn finish(mut self, ns: &mut NsTracker, out: &mut String) {
        self.items.sort_by_key(|(k, _)| *k);
        for (_, it) in self.items {
            match it {
                Item::Gen(s) => out.push_str(&s),
                Item::Op(op) => ns.emit(out, op),
            }
        }
    }

    /// Emit `<tag>children</tag>`, or nothing when empty.
    pub fn wrap(self, tag: &str, ns: &mut NsTracker, out: &mut String) {
        self.wrap_attrs(tag, &[], ns, out);
    }

    /// [`Ordered::wrap`] with attributes on `tag` itself (written even without
    /// children: `<tag a="1"/>`).
    pub fn wrap_attrs(
        self,
        tag: &str,
        attrs: &[(String, String)],
        ns: &mut NsTracker,
        out: &mut String,
    ) {
        if self.is_empty() && attrs.is_empty() {
            return;
        }
        let mut x = X::new();
        x.open(tag);
        for (k, v) in attrs {
            x.a(k, v);
        }
        if self.is_empty() {
            x.empty();
            out.push_str(&x.s);
            return;
        }
        x.gt();
        out.push_str(&x.s);
        self.finish(ns, out);
        out.push_str("</");
        out.push_str(tag);
        out.push('>');
    }
}

/// Attributes from the supplement for `path`, with namespace declarations registered
/// on the root (or returned as local `xmlns` attributes on conflict).
pub(crate) fn supplement_attrs(
    extras: &[OpaqueXml],
    path: &str,
    ns: &mut NsTracker,
) -> Vec<(String, String)> {
    let key = format!("{SUPPLEMENT}{path}");
    let mut out = Vec::new();
    for op in extras
        .iter()
        .filter(|o| o.after.as_deref() == Some(key.as_str()))
    {
        for (p, u) in &op.ns {
            if !ns.register(p, u) {
                out.push((
                    if p.is_empty() {
                        "xmlns".to_owned()
                    } else {
                        format!("xmlns:{p}")
                    },
                    u.clone(),
                ));
            }
        }
        out.extend(xml::fragment_attrs(op));
    }
    out
}

/// Child supplements (`after == "@<path>/"`), emitted inside a regenerated element.
pub(crate) fn supplement_children<'a>(
    extras: &'a [OpaqueXml],
    path: &str,
) -> impl Iterator<Item = &'a OpaqueXml> {
    let key = format!("{SUPPLEMENT}{path}/");
    extras
        .iter()
        .filter(move |o| o.after.as_deref() == Some(key.as_str()))
}

fn has_supplement(extras: &[OpaqueXml], path: &str) -> bool {
    let key = format!("{SUPPLEMENT}{path}");
    extras
        .iter()
        .any(|o| o.after.as_deref() == Some(key.as_str()))
}

/// Add supplement attributes to an open start tag, skipping ones already written.
fn add_supp(x: &mut X, written: &[&str], supp: &[(String, String)]) {
    for (k, v) in supp {
        if !written.contains(&k.as_str()) {
            x.a(k, v);
        }
    }
}

/// Hex colour or `auto`.
pub(crate) fn color_str(v: ColorVal) -> String {
    match v {
        ColorVal::Auto => "auto".to_owned(),
        ColorVal::Rgb(c) => format!("{:06X}", c & 0xFF_FFFF),
    }
}

fn hex2(v: u8) -> String {
    format!("{v:02X}")
}

fn theme_attrs(x: &mut X, t: &Option<ThemeColorRef>, color: &str, tint: &str, shade: &str) {
    if let Some(t) = t {
        x.a(color, t.color.as_ooxml());
        if let Some(v) = t.tint {
            x.a(tint, &hex2(v));
        }
        if let Some(v) = t.shade {
            x.a(shade, &hex2(v));
        }
    }
}

fn on_off(name: &str, v: Option<bool>) -> Option<String> {
    v.map(|b| {
        if b {
            format!("<{name}/>")
        } else {
            format!("<{name} w:val=\"0\"/>")
        }
    })
}

fn val_el(name: &str, v: &str) -> String {
    let mut x = X::new();
    x.val(name, v);
    x.s
}

/// `w:shd`.
pub(crate) fn shading(name: &str, s: &Shading, supp: &[(String, String)]) -> String {
    let mut x = X::new();
    x.open(name)
        .a("w:val", &s.pattern)
        .a("w:color", &color_str(s.color.val));
    theme_attrs(
        &mut x,
        &s.color.theme,
        "w:themeColor",
        "w:themeTint",
        "w:themeShade",
    );
    x.a("w:fill", &color_str(s.fill.val));
    theme_attrs(
        &mut x,
        &s.fill.theme,
        "w:themeFill",
        "w:themeFillTint",
        "w:themeFillShade",
    );
    add_supp(&mut x, &[], supp);
    x.empty();
    x.s
}

/// A border edge.
pub(crate) fn border(name: &str, b: &Border, supp: &[(String, String)]) -> String {
    let mut x = X::new();
    x.open(name)
        .a("w:val", &b.style)
        .an("w:sz", b.size)
        .an("w:space", b.space)
        .a("w:color", &color_str(b.color.val));
    theme_attrs(
        &mut x,
        &b.color.theme,
        "w:themeColor",
        "w:themeTint",
        "w:themeShade",
    );
    add_supp(&mut x, &[], supp);
    x.empty();
    x.s
}

// ---------------------------------------------------------------------------
// Run properties
// ---------------------------------------------------------------------------

/// The revision element name for a revision.
pub(crate) fn revision_name(r: &Revision) -> &'static str {
    match (r.kind, r.is_move) {
        (RevisionKind::Insert, false) => "w:ins",
        (RevisionKind::Insert, true) => "w:moveTo",
        (RevisionKind::Delete, false) => "w:del",
        (RevisionKind::Delete, true) => "w:moveFrom",
    }
}

/// Open tag attributes of a revision element.
pub(crate) fn revision_attrs(x: &mut X, r: &Revision, id: i64) {
    x.an("w:id", id);
    if let Some(a) = &r.author {
        x.a("w:author", a);
    }
    if let Some(d) = &r.date {
        x.a("w:date", d);
    }
}

/// Write `w:rPr` (nothing when empty). `mark_rev` is the paragraph mark's revision.
pub(crate) fn write_rpr(
    rp: &RunProps,
    mark_rev: Option<(&Revision, i64)>,
    ns: &mut NsTracker,
    out: &mut String,
) {
    if rp.is_empty() && mark_rev.is_none() {
        return;
    }
    let mut o = Ordered::new(schema::RPR);
    if let Some((r, id)) = mark_rev {
        let name = revision_name(r);
        let mut x = X::new();
        x.open(name);
        revision_attrs(&mut x, r, id);
        x.empty();
        o.push(name, x.s);
    }
    if let Some(s) = &rp.style {
        o.push("w:rStyle", val_el("w:rStyle", s));
    }
    if let Some(f) = &rp.fonts {
        let supp = supplement_attrs(&rp.extra, "w:rFonts", ns);
        let mut x = X::new();
        x.open("w:rFonts")
            .ao("w:ascii", f.ascii.as_deref())
            .ao("w:hAnsi", f.h_ansi.as_deref())
            .ao("w:eastAsia", f.east_asia.as_deref())
            .ao("w:cs", f.cs.as_deref())
            .ao("w:asciiTheme", f.ascii_theme.map(ThemeFont::as_ooxml))
            .ao("w:hAnsiTheme", f.h_ansi_theme.map(ThemeFont::as_ooxml))
            .ao(
                "w:eastAsiaTheme",
                f.east_asia_theme.map(ThemeFont::as_ooxml),
            )
            .ao("w:cstheme", f.cs_theme.map(ThemeFont::as_ooxml))
            .ao("w:hint", f.hint.as_deref());
        add_supp(&mut x, &[], &supp);
        x.empty();
        o.push("w:rFonts", x.s);
    }
    let toggles: [(&str, Option<bool>); 15] = [
        ("w:b", rp.bold),
        ("w:bCs", rp.bold_cs),
        ("w:i", rp.italic),
        ("w:iCs", rp.italic_cs),
        ("w:caps", rp.caps),
        ("w:smallCaps", rp.small_caps),
        ("w:strike", rp.strike),
        ("w:dstrike", rp.dstrike),
        ("w:outline", rp.outline),
        ("w:shadow", rp.shadow),
        ("w:emboss", rp.emboss),
        ("w:imprint", rp.imprint),
        ("w:noProof", rp.no_proof),
        ("w:vanish", rp.hidden),
        ("w:rtl", rp.rtl),
    ];
    for (name, v) in toggles {
        if let Some(s) = on_off(name, v) {
            o.push(name, s);
        }
    }
    if let Some(c) = &rp.color {
        let mut x = X::new();
        x.open("w:color").a("w:val", &color_str(c.val));
        theme_attrs(
            &mut x,
            &c.theme,
            "w:themeColor",
            "w:themeTint",
            "w:themeShade",
        );
        x.empty();
        o.push("w:color", x.s);
    }
    if let Some(v) = rp.char_spacing {
        o.push("w:spacing", val_el("w:spacing", &v.to_string()));
    }
    if let Some(v) = rp.scale {
        o.push("w:w", val_el("w:w", &v.to_string()));
    }
    if let Some(v) = rp.kern {
        o.push("w:kern", val_el("w:kern", &v.to_string()));
    }
    if let Some(v) = rp.position {
        o.push("w:position", val_el("w:position", &v.to_string()));
    }
    if let Some(v) = rp.size {
        o.push("w:sz", val_el("w:sz", &v.to_string()));
    }
    if let Some(v) = rp.size_cs {
        o.push("w:szCs", val_el("w:szCs", &v.to_string()));
    }
    if let Some(h) = rp.highlight {
        o.push("w:highlight", val_el("w:highlight", h.as_ooxml()));
    }
    if let Some(u) = &rp.underline {
        let mut x = X::new();
        x.open("w:u").a("w:val", u.style.as_ooxml());
        if let Some(c) = &u.color {
            x.a("w:color", &color_str(c.val));
            theme_attrs(
                &mut x,
                &c.theme,
                "w:themeColor",
                "w:themeTint",
                "w:themeShade",
            );
        }
        x.empty();
        o.push("w:u", x.s);
    }
    if let Some(s) = &rp.shading {
        let supp = supplement_attrs(&rp.extra, "w:rPr/w:shd", ns);
        o.push("w:shd", shading("w:shd", s, &supp));
    }
    if let Some(v) = rp.vert_align {
        let s = match v {
            VertAlign::Baseline => "baseline",
            VertAlign::Superscript => "superscript",
            VertAlign::Subscript => "subscript",
        };
        o.push("w:vertAlign", val_el("w:vertAlign", s));
    }
    if rp.lang.is_some() || rp.lang_ea.is_some() || rp.lang_bidi.is_some() {
        let mut x = X::new();
        x.open("w:lang")
            .ao("w:val", rp.lang.as_deref())
            .ao("w:eastAsia", rp.lang_ea.as_deref())
            .ao("w:bidi", rp.lang_bidi.as_deref())
            .empty();
        o.push("w:lang", x.s);
    }
    if let Some(l) = rp.ligatures {
        let mut x = X::new();
        x.open("w14:ligatures").a("w14:val", l.as_ooxml()).empty();
        o.push("w14:ligatures", x.s);
    }
    if let Some(v) = rp.contextual_alternates {
        let mut x = X::new();
        x.open("w14:cntxtAlts");
        if !v {
            x.a("w14:val", "0");
        }
        x.empty();
        o.push("w14:cntxtAlts", x.s);
    }
    o.extras(&rp.extra);
    // Attributes of `w:rPr` itself (what a U+FFFD of a text file stands for, written
    // only into Axentra's own packages: see `textid`).
    let own = supplement_attrs(&rp.extra, "", ns);
    o.wrap_attrs("w:rPr", &own, ns, out);
}

// ---------------------------------------------------------------------------
// Paragraph properties
// ---------------------------------------------------------------------------

/// `w:jc` text for a paragraph.
pub(crate) fn jc_str(j: Justify, raw: Option<&str>) -> String {
    let base = match j {
        Justify::Left => "left",
        Justify::Center => "center",
        Justify::Right => "right",
        Justify::Both => "both",
        Justify::Distribute => "distribute",
        Justify::Other => return raw.unwrap_or("both").to_owned(),
    };
    match raw {
        Some(r) if crate::read::justify_of(r) == j => r.to_owned(),
        _ => base.to_owned(),
    }
}

fn tab_kind(k: TabKind) -> &'static str {
    match k {
        TabKind::Left => "left",
        TabKind::Center => "center",
        TabKind::Right => "right",
        TabKind::Decimal => "decimal",
        TabKind::Bar => "bar",
        TabKind::Clear => "clear",
        TabKind::Num => "num",
    }
}

fn tab_leader(l: TabLeader) -> Option<&'static str> {
    Some(match l {
        TabLeader::None => return None,
        TabLeader::Dot => "dot",
        TabLeader::Hyphen => "hyphen",
        TabLeader::Underscore => "underscore",
        TabLeader::Heavy => "heavy",
        TabLeader::MiddleDot => "middleDot",
    })
}

/// Write `w:pPr`. `sect` is a pre-rendered `w:sectPr` (it needs part relationships).
pub(crate) fn write_ppr(
    pp: &ParaProps,
    mark: &RunProps,
    mark_rev: Option<(&Revision, i64)>,
    sect: Option<String>,
    ns: &mut NsTracker,
    out: &mut String,
) {
    let mut o = Ordered::new(schema::PPR);
    if let Some(s) = &pp.style {
        o.push("w:pStyle", val_el("w:pStyle", s));
    }
    let flags: [(&str, Option<bool>); 9] = [
        ("w:keepNext", pp.keep_next),
        ("w:keepLines", pp.keep_lines),
        ("w:pageBreakBefore", pp.page_break_before),
        ("w:widowControl", pp.widow_control),
        ("w:suppressLineNumbers", pp.suppress_line_numbers),
        ("w:suppressAutoHyphens", pp.suppress_auto_hyphens),
        ("w:bidi", pp.bidi),
        ("w:contextualSpacing", pp.contextual_spacing),
        ("w:mirrorIndents", pp.mirror_indents),
    ];
    for (name, v) in flags {
        if let Some(s) = on_off(name, v) {
            o.push(name, s);
        }
    }
    if let Some(n) = pp.numbering {
        let mut x = X::new();
        x.open("w:numPr")
            .gt()
            .val("w:ilvl", &n.ilvl.to_string())
            .val("w:numId", &n.num_id.to_string())
            .end("w:numPr");
        o.push("w:numPr", x.s);
    }
    if let Some(b) = &pp.borders {
        let mut x = X::new();
        x.open("w:pBdr").gt();
        let edges: [(&str, &Option<Border>); 6] = [
            ("w:top", &b.top),
            ("w:left", &b.left),
            ("w:bottom", &b.bottom),
            ("w:right", &b.right),
            ("w:between", &b.between),
            ("w:bar", &b.bar),
        ];
        let mut any = false;
        for (name, e) in edges {
            if let Some(e) = e {
                let supp = supplement_attrs(&pp.extra, &format!("w:pBdr/{name}"), ns);
                x.raw(&border(name, e, &supp));
                any = true;
            }
        }
        x.end("w:pBdr");
        if any {
            o.push("w:pBdr", x.s);
        }
    }
    if let Some(s) = &pp.shading {
        let supp = supplement_attrs(&pp.extra, "w:pPr/w:shd", ns);
        o.push("w:shd", shading("w:shd", s, &supp));
    }
    if let Some(tabs) = pp.tabs.as_ref().filter(|t| !t.is_empty()) {
        let mut x = X::new();
        x.open("w:tabs").gt();
        for t in tabs {
            x.open("w:tab")
                .a("w:val", tab_kind(t.kind))
                .ao("w:leader", tab_leader(t.leader))
                .an("w:pos", t.pos)
                .empty();
        }
        x.end("w:tabs");
        o.push("w:tabs", x.s);
    }
    let spacing_supp = has_supplement(&pp.extra, "w:pPr/w:spacing");
    if pp.space_before.is_some()
        || pp.space_before_auto.is_some()
        || pp.space_after.is_some()
        || pp.space_after_auto.is_some()
        || pp.line.is_some()
        || pp.line_rule.is_some()
        || spacing_supp
    {
        let supp = supplement_attrs(&pp.extra, "w:pPr/w:spacing", ns);
        let mut x = X::new();
        x.open("w:spacing");
        if let Some(v) = pp.space_before {
            x.an("w:before", v);
        }
        if let Some(v) = pp.space_before_auto {
            x.a("w:beforeAutospacing", if v { "1" } else { "0" });
        }
        if let Some(v) = pp.space_after {
            x.an("w:after", v);
        }
        if let Some(v) = pp.space_after_auto {
            x.a("w:afterAutospacing", if v { "1" } else { "0" });
        }
        if let Some(v) = pp.line {
            x.an("w:line", v);
        }
        if let Some(r) = pp.line_rule {
            x.a(
                "w:lineRule",
                match r {
                    LineRule::Auto => "auto",
                    LineRule::Exact => "exact",
                    LineRule::AtLeast => "atLeast",
                },
            );
        }
        add_supp(&mut x, &[], &supp);
        x.empty();
        o.push("w:spacing", x.s);
    }
    let ind_supp = has_supplement(&pp.extra, "w:pPr/w:ind");
    if pp.ind_left.is_some()
        || pp.ind_right.is_some()
        || pp.ind_first_line.is_some()
        || pp.ind_hanging.is_some()
        || ind_supp
    {
        let supp = supplement_attrs(&pp.extra, "w:pPr/w:ind", ns);
        let mut x = X::new();
        x.open("w:ind");
        if let Some(v) = pp.ind_left {
            x.an("w:left", v);
        }
        if let Some(v) = pp.ind_right {
            x.an("w:right", v);
        }
        if let Some(v) = pp.ind_first_line {
            x.an("w:firstLine", v);
        }
        if let Some(v) = pp.ind_hanging {
            x.an("w:hanging", v);
        }
        add_supp(&mut x, &[], &supp);
        x.empty();
        o.push("w:ind", x.s);
    }
    if let Some(j) = pp.jc {
        o.push("w:jc", val_el("w:jc", &jc_str(j, pp.jc_raw.as_deref())));
    }
    if let Some(l) = pp.outline_lvl {
        o.push("w:outlineLvl", val_el("w:outlineLvl", &l.to_string()));
    }
    if !mark.is_empty() || mark_rev.is_some() {
        let mut s = String::new();
        write_rpr(mark, mark_rev, ns, &mut s);
        o.push("w:rPr", s);
    }
    if let Some(s) = sect {
        o.push("w:sectPr", s);
    }
    o.extras(&pp.extra);
    // Attributes of `w:pPr` itself (a text file's line end: see `textid`).
    let own = supplement_attrs(&pp.extra, "", ns);
    o.wrap_attrs("w:pPr", &own, ns, out);
}

// ---------------------------------------------------------------------------
// Sections
// ---------------------------------------------------------------------------

/// Write `w:sectPr`. `refs` are pre-rendered header/footer references.
pub(crate) fn write_sect(
    s: &SectionProps,
    refs: Vec<(&'static str, String)>,
    ns: &mut NsTracker,
    out: &mut String,
) {
    let mut o = Ordered::new(schema::SECTPR);
    for (name, xml) in refs {
        o.push(name, xml);
    }
    if s.start != SectionStart::NextPage {
        let v = match s.start {
            SectionStart::Continuous => "continuous",
            SectionStart::EvenPage => "evenPage",
            SectionStart::OddPage => "oddPage",
            SectionStart::NextColumn => "nextColumn",
            SectionStart::NextPage => "nextPage",
        };
        o.push("w:type", val_el("w:type", v));
    }
    {
        let supp = supplement_attrs(&s.extra, "w:pgSz", ns);
        let mut x = X::new();
        x.open("w:pgSz")
            .an("w:w", s.page_width)
            .an("w:h", s.page_height);
        if s.landscape {
            x.a("w:orient", "landscape");
        }
        add_supp(&mut x, &[], &supp);
        x.empty();
        o.push("w:pgSz", x.s);
    }
    {
        let supp = supplement_attrs(&s.extra, "w:pgMar", ns);
        let mut x = X::new();
        x.open("w:pgMar")
            .an("w:top", s.margin_top)
            .an("w:right", s.margin_right)
            .an("w:bottom", s.margin_bottom)
            .an("w:left", s.margin_left)
            .an("w:header", s.margin_header)
            .an("w:footer", s.margin_footer)
            .an("w:gutter", s.gutter);
        add_supp(&mut x, &[], &supp);
        x.empty();
        o.push("w:pgMar", x.s);
    }
    if s.page_numbering.fmt.is_some()
        || s.page_numbering.start.is_some()
        || has_supplement(&s.extra, "w:pgNumType")
    {
        let supp = supplement_attrs(&s.extra, "w:pgNumType", ns);
        let mut x = X::new();
        x.open("w:pgNumType")
            .ao("w:fmt", s.page_numbering.fmt.as_deref());
        if let Some(v) = s.page_numbering.start {
            x.an("w:start", v);
        }
        add_supp(&mut x, &[], &supp);
        x.empty();
        o.push("w:pgNumType", x.s);
    }
    {
        let c = &s.columns;
        let supp = supplement_attrs(&s.extra, "w:cols", ns);
        let mut x = X::new();
        x.open("w:cols");
        if c.count != 1 {
            x.an("w:num", c.count);
        }
        if c.separator {
            x.a("w:sep", "1");
        }
        x.an("w:space", c.space);
        if !c.equal_width {
            x.a("w:equalWidth", "0");
        }
        add_supp(&mut x, &[], &supp);
        if c.cols.is_empty() {
            x.empty();
        } else {
            x.gt();
            for (w, sp) in &c.cols {
                x.open("w:col").an("w:w", *w).an("w:space", *sp).empty();
            }
            x.end("w:cols");
        }
        o.push("w:cols", x.s);
    }
    if let Some(v) = &s.v_align {
        o.push("w:vAlign", val_el("w:vAlign", v));
    }
    if s.title_page {
        o.push("w:titlePg", "<w:titlePg/>".to_owned());
    }
    if s.doc_grid_line_pitch.is_some()
        || s.doc_grid_type.is_some()
        || has_supplement(&s.extra, "w:docGrid")
    {
        let supp = supplement_attrs(&s.extra, "w:docGrid", ns);
        let mut x = X::new();
        x.open("w:docGrid").ao("w:type", s.doc_grid_type.as_deref());
        if let Some(v) = s.doc_grid_line_pitch {
            x.an("w:linePitch", v);
        }
        add_supp(&mut x, &[], &supp);
        x.empty();
        o.push("w:docGrid", x.s);
    }
    o.extras(&s.extra);
    out.push_str("<w:sectPr>");
    o.finish(ns, out);
    out.push_str("</w:sectPr>");
}

// ---------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------

/// `w:w` + `w:type` of a width.
pub(crate) fn width_el(name: &str, w: TableWidth) -> String {
    let (v, t) = match w {
        TableWidth::Auto => (0, "auto"),
        TableWidth::Nil => (0, "nil"),
        TableWidth::Dxa(v) => (v, "dxa"),
        TableWidth::Pct(v) => (v, "pct"),
    };
    let mut x = X::new();
    x.open(name).an("w:w", v).a("w:type", t).empty();
    x.s
}

fn dxa_el(name: &str, v: Twips) -> String {
    width_el(name, TableWidth::Dxa(v))
}

fn table_borders(name: &str, b: &TableBorders, extra: &[OpaqueXml], ns: &mut NsTracker) -> String {
    let mut x = X::new();
    x.open(name).gt();
    let edges: [(&str, &Option<Border>); 6] = [
        ("w:top", &b.top),
        ("w:left", &b.left),
        ("w:bottom", &b.bottom),
        ("w:right", &b.right),
        ("w:insideH", &b.inside_h),
        ("w:insideV", &b.inside_v),
    ];
    for (en, e) in edges {
        if let Some(e) = e {
            let supp = supplement_attrs(extra, &format!("{name}/{en}"), ns);
            x.raw(&border(en, e, &supp));
        }
    }
    for op in supplement_children(extra, name) {
        ns.emit(&mut x.s, op);
    }
    x.end(name);
    x.s
}

fn margins(name: &str, m: &CellMargins) -> String {
    let mut x = X::new();
    x.open(name).gt();
    for (n, v) in [
        ("w:top", m.top),
        ("w:left", m.left),
        ("w:bottom", m.bottom),
        ("w:right", m.right),
    ] {
        if let Some(v) = v {
            x.raw(&dxa_el(n, v));
        }
    }
    x.end(name);
    x.s
}

/// Write `w:tblPr` (always present in a table; may be empty).
pub(crate) fn write_tblpr(t: &TableProps, ns: &mut NsTracker, out: &mut String, always: bool) {
    let mut o = Ordered::new(schema::TBLPR);
    if let Some(s) = &t.style {
        o.push("w:tblStyle", val_el("w:tblStyle", s));
    }
    if let Some(w) = t.width {
        o.push("w:tblW", width_el("w:tblW", w));
    }
    if let Some(j) = &t.jc {
        o.push("w:jc", val_el("w:jc", j));
    }
    if let Some(v) = t.cell_spacing {
        o.push("w:tblCellSpacing", dxa_el("w:tblCellSpacing", v));
    }
    if let Some(v) = t.indent {
        o.push("w:tblInd", dxa_el("w:tblInd", v));
    }
    if let Some(b) = &t.borders {
        o.push(
            "w:tblBorders",
            table_borders("w:tblBorders", b, &t.extra, ns),
        );
    }
    if let Some(s) = &t.shading {
        let supp = supplement_attrs(&t.extra, "w:tblPr/w:shd", ns);
        o.push("w:shd", shading("w:shd", s, &supp));
    }
    if let Some(f) = t.fixed_layout {
        let mut x = X::new();
        x.open("w:tblLayout")
            .a("w:type", if f { "fixed" } else { "autofit" })
            .empty();
        o.push("w:tblLayout", x.s);
    }
    if let Some(m) = &t.cell_margins {
        o.push("w:tblCellMar", margins("w:tblCellMar", m));
    }
    if let Some(look) = &t.look {
        let mut x = X::new();
        x.open("w:tblLook");
        for (k, v) in look {
            x.a(k, v);
        }
        x.empty();
        o.push("w:tblLook", x.s);
    }
    if let Some(c) = &t.caption {
        o.push("w:tblCaption", val_el("w:tblCaption", c));
    }
    if let Some(c) = &t.description {
        o.push("w:tblDescription", val_el("w:tblDescription", c));
    }
    o.extras(&t.extra);
    if o.is_empty() {
        if always {
            out.push_str("<w:tblPr/>");
        }
        return;
    }
    o.wrap("w:tblPr", ns, out);
}

/// Write `w:trPr` (nothing when empty).
pub(crate) fn write_trpr(r: &RowProps, ns: &mut NsTracker, out: &mut String) {
    let mut o = Ordered::new(schema::TRPR);
    if let Some(v) = r.grid_before {
        o.push("w:gridBefore", val_el("w:gridBefore", &v.to_string()));
    }
    if let Some(v) = r.grid_after {
        o.push("w:gridAfter", val_el("w:gridAfter", &v.to_string()));
    }
    if let Some(s) = on_off("w:cantSplit", r.cant_split) {
        o.push("w:cantSplit", s);
    }
    if let Some((h, rule)) = r.height {
        let mut x = X::new();
        x.open("w:trHeight").an("w:val", h);
        match rule {
            HeightRule::Exact => {
                x.a("w:hRule", "exact");
            }
            HeightRule::Auto => {
                x.a("w:hRule", "auto");
            }
            HeightRule::AtLeast => {}
        }
        x.empty();
        o.push("w:trHeight", x.s);
    }
    if let Some(s) = on_off("w:tblHeader", r.header) {
        o.push("w:tblHeader", s);
    }
    if let Some(j) = &r.jc {
        o.push("w:jc", val_el("w:jc", j));
    }
    o.extras(&r.extra);
    o.wrap("w:trPr", ns, out);
}

/// Write `w:tcPr` (nothing when empty).
pub(crate) fn write_tcpr(c: &CellProps, ns: &mut NsTracker, out: &mut String) {
    let mut o = Ordered::new(schema::TCPR);
    if let Some(w) = c.width {
        o.push("w:tcW", width_el("w:tcW", w));
    }
    if let Some(v) = c.grid_span {
        o.push("w:gridSpan", val_el("w:gridSpan", &v.to_string()));
    }
    if let Some(v) = c.v_merge {
        o.push(
            "w:vMerge",
            match v {
                VMerge::Restart => val_el("w:vMerge", "restart"),
                VMerge::Continue => "<w:vMerge/>".to_owned(),
            },
        );
    }
    if let Some(b) = &c.borders {
        o.push("w:tcBorders", table_borders("w:tcBorders", b, &c.extra, ns));
    }
    if let Some(s) = &c.shading {
        let supp = supplement_attrs(&c.extra, "w:tcPr/w:shd", ns);
        o.push("w:shd", shading("w:shd", s, &supp));
    }
    if let Some(s) = on_off("w:noWrap", c.no_wrap) {
        o.push("w:noWrap", s);
    }
    if let Some(m) = &c.margins {
        o.push("w:tcMar", margins("w:tcMar", m));
    }
    if let Some(t) = &c.text_direction {
        o.push("w:textDirection", val_el("w:textDirection", t));
    }
    if let Some(v) = c.v_align {
        let s = match v {
            CellVAlign::Top => "top",
            CellVAlign::Center => "center",
            CellVAlign::Bottom => "bottom",
        };
        o.push("w:vAlign", val_el("w:vAlign", s));
    }
    o.extras(&c.extra);
    o.wrap("w:tcPr", ns, out);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ns;

    fn op(xml: &str, after: Option<&str>) -> OpaqueXml {
        OpaqueXml {
            xml: xml.into(),
            ns: vec![("w".into(), ns::W.into())],
            after: after.map(Into::into),
            rel_ids: vec![],
        }
    }

    #[test]
    fn rpr_is_in_word_order_with_extras() {
        let mut rp = RunProps {
            size: Some(28),
            bold: Some(true),
            style: Some("Strong".into()),
            ..RunProps::default()
        };
        rp.extra.push(op("<w:webHidden/>", Some("w:i")));
        rp.extra.push(op("<w:snapToGrid w:val=\"0\"/>", None));
        let mut ns = NsTracker::new(&ns::DOC_ROOT);
        let mut out = String::new();
        write_rpr(&rp, None, &mut ns, &mut out);
        assert_eq!(
            out,
            "<w:rPr><w:rStyle w:val=\"Strong\"/><w:b/><w:snapToGrid w:val=\"0\"/><w:webHidden/><w:sz w:val=\"28\"/></w:rPr>"
        );
    }

    #[test]
    fn ppr_orders_known_and_preserved_children() {
        let mut pp = ParaProps {
            style: Some("Heading1".into()),
            keep_next: Some(true),
            jc: Some(Justify::Center),
            space_before: Some(240),
            ..ParaProps::default()
        };
        pp.extra
            .push(op("<w:framePr w:w=\"100\"/>", Some("w:pStyle")));
        pp.extra.push(op(
            "<w:spacing w:beforeLines=\"100\"/>",
            Some("@w:pPr/w:spacing"),
        ));
        let mut ns = NsTracker::new(&ns::DOC_ROOT);
        let mut out = String::new();
        write_ppr(&pp, &RunProps::default(), None, None, &mut ns, &mut out);
        assert_eq!(
            out,
            "<w:pPr><w:pStyle w:val=\"Heading1\"/><w:keepNext/><w:framePr w:w=\"100\"/><w:spacing w:before=\"240\" w:beforeLines=\"100\"/><w:jc w:val=\"center\"/></w:pPr>"
        );
    }

    #[test]
    fn empty_ppr_writes_nothing() {
        let mut ns = NsTracker::new(&ns::DOC_ROOT);
        let mut out = String::new();
        write_ppr(
            &ParaProps::default(),
            &RunProps::default(),
            None,
            None,
            &mut ns,
            &mut out,
        );
        assert!(out.is_empty());
    }

    #[test]
    fn sect_matches_fixture_order() {
        let mut ns = NsTracker::new(&ns::DOC_ROOT);
        let mut out = String::new();
        write_sect(&SectionProps::letter(), Vec::new(), &mut ns, &mut out);
        assert_eq!(
            out,
            "<w:sectPr><w:pgSz w:w=\"12240\" w:h=\"15840\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"720\" w:footer=\"720\" w:gutter=\"0\"/><w:cols w:space=\"720\"/><w:docGrid w:linePitch=\"360\"/></w:sectPr>"
        );
    }

    #[test]
    fn jc_raw_is_kept_only_when_consistent() {
        assert_eq!(jc_str(Justify::Right, Some("end")), "end");
        assert_eq!(jc_str(Justify::Center, Some("end")), "center");
        assert_eq!(
            jc_str(Justify::Other, Some("thaiDistribute")),
            "thaiDistribute"
        );
    }
}
