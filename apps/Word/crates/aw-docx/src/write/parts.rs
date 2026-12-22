//! Writing the non-story parts: styles, numbering, settings, theme, font table, web
//! settings, core and app properties.

use aw_model::*;

use super::props::{self as wp, Ordered};
use crate::conv;
use crate::dom;
use crate::ns::{self, RootNs};
use crate::schema;
use crate::xml::{self, NsTracker, X};

fn finish_part(root: &str, ns: &NsTracker, body: &str) -> String {
    let mut s = String::with_capacity(body.len() + 2048);
    s.push_str(xml::DECL);
    s.push_str(&ns.root_start(root));
    s.push_str(body);
    s.push_str("</");
    s.push_str(root);
    s.push('>');
    s
}

fn val_el(name: &str, v: &str) -> String {
    let mut x = X::new();
    x.val(name, v);
    x.s
}

// ---------------------------------------------------------------------------
// Styles
// ---------------------------------------------------------------------------

/// `word/styles.xml`.
pub(crate) fn write_styles(sheet: &StyleSheet) -> String {
    let mut ns = NsTracker::new(&ns::STYLES_ROOT);
    let mut o = Ordered::new(schema::STYLES_ROOT);
    {
        let mut d = String::from("<w:docDefaults>");
        let mut r = String::new();
        wp::write_rpr(&sheet.default_run, None, &mut ns, &mut r);
        if r.is_empty() {
            d.push_str("<w:rPrDefault/>");
        } else {
            d.push_str("<w:rPrDefault>");
            d.push_str(&r);
            d.push_str("</w:rPrDefault>");
        }
        let mut p = String::new();
        wp::write_ppr(
            &sheet.default_para,
            &RunProps::default(),
            None,
            None,
            &mut ns,
            &mut p,
        );
        if p.is_empty() {
            d.push_str("<w:pPrDefault/>");
        } else {
            d.push_str("<w:pPrDefault>");
            d.push_str(&p);
            d.push_str("</w:pPrDefault>");
        }
        d.push_str("</w:docDefaults>");
        o.push("w:docDefaults", d);
    }
    if let Some(l) = &sheet.latent {
        o.extras(std::slice::from_ref(l));
    }
    for s in &sheet.styles {
        let x = write_style(s, &mut ns);
        o.push("w:style", x);
    }
    o.extras(&sheet.extra);
    let mut body = String::new();
    o.finish(&mut ns, &mut body);
    finish_part("w:styles", &ns, &body)
}

fn write_style(s: &Style, ns: &mut NsTracker) -> String {
    let kind = match s.kind {
        StyleKind::Paragraph => "paragraph",
        StyleKind::Character => "character",
        StyleKind::Table => "table",
        StyleKind::Numbering => "numbering",
    };
    let supp = wp::supplement_attrs(&s.extra, "w:style", ns);
    let mut x = X::new();
    x.open("w:style").a("w:type", kind);
    if s.is_default {
        x.a("w:default", "1");
    }
    if s.custom {
        x.a("w:customStyle", "1");
    }
    x.a("w:styleId", &s.id);
    for (k, v) in &supp {
        x.a(k, v);
    }
    x.gt();
    let mut o = Ordered::new(schema::STYLE);
    o.push("w:name", val_el("w:name", &s.name));
    for (name, v) in [
        ("w:aliases", &s.aliases),
        ("w:basedOn", &s.based_on),
        ("w:next", &s.next),
        ("w:link", &s.link),
    ] {
        if let Some(v) = v {
            o.push(name, val_el(name, v));
        }
    }
    if let Some(p) = s.ui_priority {
        o.push("w:uiPriority", val_el("w:uiPriority", &p.to_string()));
    }
    for (name, v) in [
        ("w:hidden", s.hidden),
        ("w:semiHidden", s.semi_hidden),
        ("w:unhideWhenUsed", s.unhide_when_used),
        ("w:qFormat", s.q_format),
        ("w:locked", s.locked),
    ] {
        if v {
            o.push(name, format!("<{name}/>"));
        }
    }
    let mut p = String::new();
    wp::write_ppr(&s.para, &RunProps::default(), None, None, ns, &mut p);
    if !p.is_empty() {
        o.push("w:pPr", p);
    }
    let mut r = String::new();
    wp::write_rpr(&s.run, None, ns, &mut r);
    if !r.is_empty() {
        o.push("w:rPr", r);
    }
    if let Some(t) = &s.table {
        let mut tb = String::new();
        wp::write_tblpr(&t.table, ns, &mut tb, false);
        if !tb.is_empty() {
            o.push("w:tblPr", tb);
        }
        let mut tr = String::new();
        wp::write_trpr(&t.row, ns, &mut tr);
        if !tr.is_empty() {
            o.push("w:trPr", tr);
        }
        let mut tc = String::new();
        wp::write_tcpr(&t.cell, ns, &mut tc);
        if !tc.is_empty() {
            o.push("w:tcPr", tc);
        }
        if t.conditional.is_empty() {
            // A built-in style added in memory: its conditional formats from properties.
            for f in &t.cond {
                o.push("w:tblStylePr", write_cond_format(f, ns));
            }
        } else {
            o.extras(&t.conditional);
        }
    }
    o.extras(&s.extra);
    o.finish(ns, &mut x.s);
    x.end("w:style");
    x.s
}

/// `<w:tblStylePr w:type="...">` with its pPr, rPr, tblPr, trPr and tcPr (in that order).
fn write_cond_format(f: &TableCondFormat, ns: &mut NsTracker) -> String {
    let mut x = X::new();
    x.open("w:tblStylePr").a("w:type", f.kind.xml_name()).gt();
    wp::write_ppr(&f.para, &RunProps::default(), None, None, ns, &mut x.s);
    wp::write_rpr(&f.run, None, ns, &mut x.s);
    wp::write_tblpr(&f.table, ns, &mut x.s, false);
    wp::write_trpr(&f.row, ns, &mut x.s);
    wp::write_tcpr(&f.cell, ns, &mut x.s);
    x.end("w:tblStylePr");
    x.s
}

// ---------------------------------------------------------------------------
// Numbering
// ---------------------------------------------------------------------------

/// True when there is anything to write in `numbering.xml`.
pub(crate) fn has_numbering(n: &Numbering) -> bool {
    !n.abstracts.is_empty() || !n.nums.is_empty() || !n.extra.is_empty()
}

/// `word/numbering.xml`.
pub(crate) fn write_numbering(n: &Numbering) -> String {
    let mut ns = NsTracker::new(&ns::NUMBERING_ROOT);
    let mut o = Ordered::new(schema::NUMBERING);
    for a in &n.abstracts {
        let x = write_abstract(a, &mut ns);
        o.push("w:abstractNum", x);
    }
    for num in &n.nums {
        let x = write_num(num, &mut ns);
        o.push("w:num", x);
    }
    o.extras(&n.extra);
    let mut body = String::new();
    o.finish(&mut ns, &mut body);
    finish_part("w:numbering", &ns, &body)
}

fn write_abstract(a: &AbstractNum, ns: &mut NsTracker) -> String {
    let supp = wp::supplement_attrs(&a.extra, "w:abstractNum", ns);
    let mut x = X::new();
    x.open("w:abstractNum").an("w:abstractNumId", a.id);
    for (k, v) in &supp {
        x.a(k, v);
    }
    x.gt();
    let mut o = Ordered::new(schema::ABSTRACT_NUM);
    for (name, v) in [
        ("w:nsid", &a.nsid),
        ("w:multiLevelType", &a.multi_level_type),
        ("w:tmpl", &a.tmpl),
        ("w:name", &a.name),
        ("w:styleLink", &a.style_link),
        ("w:numStyleLink", &a.num_style_link),
    ] {
        if let Some(v) = v {
            o.push(name, val_el(name, v));
        }
    }
    for l in &a.levels {
        let lx = write_level(l, ns);
        o.push("w:lvl", lx);
    }
    o.extras(&a.extra);
    o.finish(ns, &mut x.s);
    x.end("w:abstractNum");
    x.s
}

fn write_level(l: &Level, ns: &mut NsTracker) -> String {
    let supp = wp::supplement_attrs(&l.extra, "w:lvl", ns);
    let mut x = X::new();
    x.open("w:lvl").an("w:ilvl", l.ilvl);
    for (k, v) in &supp {
        x.a(k, v);
    }
    x.gt();
    let mut o = Ordered::new(schema::LVL);
    if let Some(s) = l.start {
        o.push("w:start", val_el("w:start", &s.to_string()));
    }
    {
        let supp = wp::supplement_attrs(&l.extra, "w:numFmt", ns);
        let mut f = X::new();
        f.open("w:numFmt").a("w:val", l.num_fmt.as_ooxml());
        for (k, v) in &supp {
            f.a(k, v);
        }
        f.empty();
        o.push("w:numFmt", f.s);
    }
    if let Some(r) = l.restart {
        o.push("w:lvlRestart", val_el("w:lvlRestart", &r.to_string()));
    }
    if let Some(p) = &l.p_style {
        o.push("w:pStyle", val_el("w:pStyle", p));
    }
    if l.is_legal {
        o.push("w:isLgl", "<w:isLgl/>".to_owned());
    }
    match l.suffix {
        LevelSuffix::Tab => {}
        LevelSuffix::Space => o.push("w:suff", val_el("w:suff", "space")),
        LevelSuffix::Nothing => o.push("w:suff", val_el("w:suff", "nothing")),
    }
    {
        let supp = wp::supplement_attrs(&l.extra, "w:lvlText", ns);
        let mut t = X::new();
        t.open("w:lvlText").a("w:val", &l.text);
        for (k, v) in &supp {
            t.a(k, v);
        }
        t.empty();
        o.push("w:lvlText", t.s);
    }
    if let Some(p) = l.pic_bullet_id {
        o.push(
            "w:lvlPicBulletId",
            val_el("w:lvlPicBulletId", &p.to_string()),
        );
    }
    let jc = match l.jc {
        Justify::Center => "center",
        Justify::Right => "right",
        Justify::Both => "both",
        _ => "left",
    };
    o.push("w:lvlJc", val_el("w:lvlJc", jc));
    let mut p = String::new();
    wp::write_ppr(&l.para, &RunProps::default(), None, None, ns, &mut p);
    if !p.is_empty() {
        o.push("w:pPr", p);
    }
    let mut r = String::new();
    wp::write_rpr(&l.run, None, ns, &mut r);
    if !r.is_empty() {
        o.push("w:rPr", r);
    }
    o.extras(&l.extra);
    o.finish(ns, &mut x.s);
    x.end("w:lvl");
    x.s
}

fn write_num(n: &Num, ns: &mut NsTracker) -> String {
    let supp = wp::supplement_attrs(&n.extra, "w:num", ns);
    let mut x = X::new();
    x.open("w:num").an("w:numId", n.id);
    for (k, v) in &supp {
        x.a(k, v);
    }
    x.gt();
    let mut o = Ordered::new(schema::NUM);
    o.push(
        "w:abstractNumId",
        val_el("w:abstractNumId", &n.abstract_id.to_string()),
    );
    for ov in &n.overrides {
        let mut y = X::new();
        y.open("w:lvlOverride").an("w:ilvl", ov.ilvl).gt();
        if let Some(s) = ov.start_override {
            y.val("w:startOverride", &s.to_string());
        }
        if let Some(l) = &ov.level {
            let lx = write_level(l, ns);
            y.raw(&lx);
        }
        y.end("w:lvlOverride");
        o.push("w:lvlOverride", y.s);
    }
    o.extras(&n.extra);
    o.finish(ns, &mut x.s);
    x.end("w:num");
    x.s
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

/// Word 365's standard settings children for a new document (fixture values).
const NEW_DOC_SETTINGS: &[(&str, &str)] = &[
    (
        "w:characterSpacingControl",
        r#"<w:characterSpacingControl w:val="doNotCompress"/>"#,
    ),
    (
        "m:mathPr",
        r#"<m:mathPr><m:mathFont m:val="Cambria Math"/><m:brkBin m:val="before"/><m:brkBinSub m:val="--"/><m:smallFrac m:val="0"/><m:dispDef/><m:lMargin m:val="0"/><m:rMargin m:val="0"/><m:defJc m:val="centerGroup"/><m:wrapIndent m:val="1440"/><m:intLim m:val="subSup"/><m:naryLim m:val="undOvr"/></m:mathPr>"#,
    ),
    ("w:themeFontLang", r#"<w:themeFontLang w:val="en-US"/>"#),
    (
        "w:clrSchemeMapping",
        r#"<w:clrSchemeMapping w:bg1="light1" w:t1="dark1" w:bg2="light2" w:t2="dark2" w:accent1="accent1" w:accent2="accent2" w:accent3="accent3" w:accent4="accent4" w:accent5="accent5" w:accent6="accent6" w:hyperlink="hyperlink" w:followedHyperlink="followedHyperlink"/>"#,
    ),
    (
        "w:shapeDefaults",
        r#"<w:shapeDefaults><o:shapedefaults v:ext="edit" spidmax="1026"/><o:shapelayout v:ext="edit"><o:idmap v:ext="edit" data="1"/></o:shapelayout></w:shapeDefaults>"#,
    ),
    ("w:decimalSymbol", r#"<w:decimalSymbol w:val="."/>"#),
    ("w:listSeparator", r#"<w:listSeparator w:val=","/>"#),
    ("w15:chartTrackingRefBased", "<w15:chartTrackingRefBased/>"),
];

/// A deterministic `{GUID}` derived from document content.
pub(crate) fn guid_from(seed: &[u8]) -> String {
    let h1 = fnv1a(seed, 0xcbf2_9ce4_8422_2325);
    let h2 = fnv1a(seed, 0x8422_2325_cbf2_9ce4);
    let b: [u8; 16] = {
        let mut v = [0u8; 16];
        v[..8].copy_from_slice(&h1.to_be_bytes());
        v[8..].copy_from_slice(&h2.to_be_bytes());
        v[6] = (v[6] & 0x0F) | 0x40;
        v[8] = (v[8] & 0x3F) | 0x80;
        v
    };
    format!(
        "{{{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    )
}

fn fnv1a(data: &[u8], seed: u64) -> u64 {
    let mut h = seed;
    for b in data {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

/// The children of the kept `w:compat` shell: legacy flags and compat settings.
struct CompatParts {
    flags: Vec<(String, String)>,
    settings: Vec<(String, String)>,
}

fn compat_parts(op: &OpaqueXml) -> CompatParts {
    let mut parts = CompatParts {
        flags: Vec::new(),
        settings: Vec::new(),
    };
    let _ = dom::with_fragment(op, |d, _| {
        let Some(compat) = d.root.elems().next() else {
            return;
        };
        for c in compat.elems() {
            let name = d.canon(c);
            let raw = d.raw(c).to_owned();
            if name == "w:compatSetting" {
                parts
                    .settings
                    .push((c.wattr("name").unwrap_or("").to_owned(), raw));
            } else {
                parts.flags.push((name, raw));
            }
        }
    });
    parts
}

fn compat_setting(name: &str, val: &str) -> String {
    let mut x = X::new();
    x.open("w:compatSetting")
        .a("w:name", name)
        .a("w:uri", schema::COMPAT_URI)
        .a("w:val", val)
        .empty();
    x.s
}

/// `word/settings.xml`. Always carries compatibilityMode 15 and Word's other standard
/// compatSettings; a new document (no kept children) gets Word's full default set.
pub(crate) fn write_settings(s: &Settings, seed: &[u8]) -> String {
    let mut ns = NsTracker::new(&ns::SETTINGS_ROOT);
    let mut o = Ordered::new(schema::SETTINGS);
    let has = |n: &str| {
        s.extra
            .iter()
            .any(|e| xml::opaque_name(e).as_deref() == Some(n))
    };
    if let Some(z) = s.zoom_percent.filter(|_| !has("w:zoom")) {
        let mut x = X::new();
        x.open("w:zoom").an("w:percent", z).empty();
        o.push("w:zoom", x.s);
    }
    if s.mirror_margins {
        o.push("w:mirrorMargins", "<w:mirrorMargins/>".to_owned());
    }
    if s.track_revisions {
        o.push("w:trackRevisions", "<w:trackRevisions/>".to_owned());
    }
    o.push(
        "w:defaultTabStop",
        val_el("w:defaultTabStop", &s.default_tab_stop.to_string()),
    );
    if s.even_and_odd_headers {
        o.push("w:evenAndOddHeaders", "<w:evenAndOddHeaders/>".to_owned());
    }
    // w:compat: kept legacy flags + modelled flags, then the compat settings.
    let compat_op = s
        .extra
        .iter()
        .find(|e| xml::opaque_name(e).as_deref() == Some("w:compat"));
    let parts = compat_op.map(compat_parts).unwrap_or(CompatParts {
        flags: Vec::new(),
        settings: Vec::new(),
    });
    if let Some(op) = compat_op {
        for (p, u) in &op.ns {
            ns.register(p, u);
        }
    }
    let mut flags = parts.flags;
    if s.do_not_expand_shift_return {
        flags.push((
            "w:doNotExpandShiftReturn".to_owned(),
            "<w:doNotExpandShiftReturn/>".to_owned(),
        ));
    }
    if s.do_not_use_html_paragraph_auto_spacing {
        flags.push((
            "w:doNotUseHTMLParagraphAutoSpacing".to_owned(),
            "<w:doNotUseHTMLParagraphAutoSpacing/>".to_owned(),
        ));
    }
    flags.sort_by_key(|(n, _)| schema::rank(schema::COMPAT, n).unwrap_or(usize::MAX));
    let mut compat = String::from("<w:compat>");
    for (_, raw) in &flags {
        compat.push_str(raw);
    }
    compat.push_str(&compat_setting(
        "compatibilityMode",
        &s.compat_mode.max(15).to_string(),
    ));
    for (name, default) in schema::STANDARD_COMPAT_SETTINGS {
        match parts.settings.iter().find(|(n, _)| n == name) {
            Some((_, raw)) => compat.push_str(raw),
            None => compat.push_str(&compat_setting(name, default)),
        }
    }
    for (name, raw) in &parts.settings {
        if name != "compatibilityMode"
            && !schema::STANDARD_COMPAT_SETTINGS
                .iter()
                .any(|(n, _)| n == name)
        {
            compat.push_str(raw);
        }
    }
    compat.push_str("</w:compat>");
    o.push("w:compat", compat);
    if s.extra.is_empty() {
        for (name, xml) in NEW_DOC_SETTINGS {
            o.push(name, (*xml).to_owned());
        }
        o.push("w15:docId", {
            let mut x = X::new();
            x.open("w15:docId").a("w15:val", &guid_from(seed)).empty();
            x.s
        });
    }
    o.extras(
        s.extra
            .iter()
            .filter(|e| xml::opaque_name(e).as_deref() != Some("w:compat")),
    );
    let mut body = String::new();
    o.finish(&mut ns, &mut body);
    finish_part("w:settings", &ns, &body)
}

// ---------------------------------------------------------------------------
// Theme, font table, web settings
// ---------------------------------------------------------------------------

const THEME_TEMPLATE: &str = include_str!("../assets/theme1.xml");
const APTOS_PANOSE: &str = "02110004020202020204";

/// The theme part: the kept original when it still matches the model, else the
/// Office 2023+ theme with the model's colours and fonts. The flag says whether the
/// original's relationships still apply.
pub(crate) fn theme_bytes(t: &Theme) -> (Vec<u8>, bool) {
    if let Some(raw) = &t.raw
        && let Ok(text) = std::str::from_utf8(raw)
        && let Ok(d) = dom::parse(text.trim_start_matches('\u{FEFF}'))
    {
        let parsed = crate::read::theme_from(&d, raw);
        let same = parsed.colors == t.colors
            && parsed.major_latin == t.major_latin
            && parsed.minor_latin == t.minor_latin
            && parsed.major_east_asia == t.major_east_asia
            && parsed.minor_east_asia == t.minor_east_asia
            && parsed.major_cs == t.major_cs
            && parsed.minor_cs == t.minor_cs;
        if same {
            return (raw.to_vec(), true);
        }
    }
    let attr = |v: &str| {
        let mut s = String::new();
        xml::esc_attr_into(&mut s, v);
        s
    };
    let panose = |face: &str| {
        if face.starts_with("Aptos") {
            format!(" panose=\"{APTOS_PANOSE}\"")
        } else {
            String::new()
        }
    };
    let names = [
        "dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5",
        "accent6", "hlink", "folHlink",
    ];
    let mut s = THEME_TEMPLATE.to_owned();
    for (i, n) in names.iter().enumerate() {
        s = s.replace(
            &format!("{{{{{n}}}}}"),
            &format!("{:06X}", t.colors[i] & 0xFF_FFFF),
        );
    }
    for (key, v) in [
        ("{{major_latin}}", attr(&t.major_latin)),
        ("{{major_panose}}", panose(&t.major_latin)),
        ("{{major_ea}}", attr(&t.major_east_asia)),
        ("{{major_cs}}", attr(&t.major_cs)),
        ("{{minor_latin}}", attr(&t.minor_latin)),
        ("{{minor_panose}}", panose(&t.minor_latin)),
        ("{{minor_ea}}", attr(&t.minor_east_asia)),
        ("{{minor_cs}}", attr(&t.minor_cs)),
    ] {
        s = s.replace(key, &v);
    }
    (s.into_bytes(), false)
}

/// Word 365's font table for a new document (fixture values).
const FONT_TABLE_BODY: &str = r#"<w:font w:name="Aptos"><w:charset w:val="00"/><w:family w:val="swiss"/><w:pitch w:val="variable"/><w:sig w:usb0="20000287" w:usb1="00000003" w:usb2="00000000" w:usb3="00000000" w:csb0="0000019F" w:csb1="00000000"/></w:font><w:font w:name="Times New Roman"><w:panose1 w:val="02020603050405020304"/><w:charset w:val="00"/><w:family w:val="roman"/><w:pitch w:val="variable"/><w:sig w:usb0="E0002EFF" w:usb1="C000785B" w:usb2="00000009" w:usb3="00000000" w:csb0="000001FF" w:csb1="00000000"/></w:font><w:font w:name="Symbol"><w:panose1 w:val="05050102010706020507"/><w:charset w:val="02"/><w:family w:val="roman"/><w:pitch w:val="variable"/><w:sig w:usb0="00000000" w:usb1="10000000" w:usb2="00000000" w:usb3="00000000" w:csb0="80000000" w:csb1="00000000"/></w:font><w:font w:name="Courier New"><w:panose1 w:val="02070309020205020404"/><w:charset w:val="00"/><w:family w:val="modern"/><w:pitch w:val="fixed"/><w:sig w:usb0="E0002EFF" w:usb1="C0007843" w:usb2="00000009" w:usb3="00000000" w:csb0="000001FF" w:csb1="00000000"/></w:font><w:font w:name="Wingdings"><w:panose1 w:val="05000000000000000000"/><w:charset w:val="02"/><w:family w:val="auto"/><w:pitch w:val="variable"/><w:sig w:usb0="00000000" w:usb1="10000000" w:usb2="00000000" w:usb3="00000000" w:csb0="80000000" w:csb1="00000000"/></w:font><w:font w:name="Aptos Display"><w:charset w:val="00"/><w:family w:val="swiss"/><w:pitch w:val="variable"/><w:sig w:usb0="20000287" w:usb1="00000003" w:usb2="00000000" w:usb3="00000000" w:csb0="0000019F" w:csb1="00000000"/></w:font>"#;

/// `word/fontTable.xml` for a document without a kept one.
pub(crate) fn default_font_table() -> String {
    finish_part("w:fonts", &NsTracker::new(&ns::FONTS_ROOT), FONT_TABLE_BODY)
}

/// `word/webSettings.xml` for a document without a kept one.
pub(crate) fn default_web_settings() -> String {
    finish_part(
        "w:webSettings",
        &NsTracker::new(&ns::FONTS_ROOT),
        "<w:optimizeForBrowser/><w:allowPNG/>",
    )
}

// ---------------------------------------------------------------------------
// Core and app properties
// ---------------------------------------------------------------------------

static CORE_ROOT: RootNs = RootNs {
    decls: &[
        ("cp", ns::CP),
        ("dc", ns::DC),
        ("dcterms", ns::DCTERMS),
        ("dcmitype", ns::DCMITYPE),
        ("xsi", ns::XSI),
    ],
    ignorable: "",
};

/// `docProps/core.xml`: what is in `CoreProps`, plus kept unknown children.
pub(crate) fn write_core(c: &CoreProps, extra: Option<&[u8]>) -> String {
    let mut ns = NsTracker::new(&CORE_ROOT);
    let mut body = X::new();
    let simple = |x: &mut X, name: &str, v: &Option<String>| {
        if let Some(v) = v {
            x.open(name).gt().text(v).end(name);
        }
    };
    simple(&mut body, "dc:title", &c.title);
    simple(&mut body, "dc:subject", &c.subject);
    simple(&mut body, "dc:creator", &c.creator);
    simple(&mut body, "cp:keywords", &c.keywords);
    simple(&mut body, "dc:description", &c.description);
    simple(&mut body, "cp:lastModifiedBy", &c.last_modified_by);
    simple(&mut body, "cp:revision", &c.revision);
    for (name, v) in [
        ("dcterms:created", &c.created),
        ("dcterms:modified", &c.modified),
    ] {
        if let Some(v) = v {
            body.open(name)
                .a("xsi:type", "dcterms:W3CDTF")
                .gt()
                .text(v)
                .end(name);
        }
    }
    simple(&mut body, "cp:category", &c.category);
    if let Some(extra) = extra.and_then(|b| std::str::from_utf8(b).ok())
        && let Ok(d) = dom::parse(extra)
    {
        for e in d.root.elems() {
            let op = d.opaque(e, None);
            ns.emit(&mut body.s, &op);
        }
    }
    finish_part("cp:coreProperties", &ns, &body.s)
}

/// Document statistics for `app.xml`.
fn stats(doc: &Document) -> (usize, usize, usize, usize) {
    fn walk(blocks: &mut dyn Iterator<Item = &Block>, acc: &mut (usize, usize, usize, usize)) {
        for b in blocks {
            match b {
                Block::Paragraph(p) => {
                    let t = p.plain_text();
                    acc.0 += t.split_whitespace().count();
                    acc.1 += t.chars().filter(|c| !c.is_whitespace()).count();
                    acc.2 += t.chars().filter(|c| *c != '\n').count();
                    if !t.trim().is_empty() {
                        acc.3 += 1;
                    }
                }
                Block::Table(t) => {
                    for r in &t.rows {
                        for c in &r.cells {
                            walk(&mut c.blocks.iter(), acc);
                        }
                    }
                }
                Block::Opaque(_) => {}
            }
        }
    }
    let mut acc = (0, 0, 0, 0);
    walk(&mut doc.body.blocks.iter().map(|b| &**b), &mut acc);
    acc
}

/// `docProps/app.xml`: computed statistics + the kept (normalised) properties, or
/// Word's defaults with our application name.
pub(crate) fn write_app(doc: &Document) -> String {
    let (words, chars, chars_sp, paras) = stats(doc);
    let mut st = X::new();
    for (n, v) in [
        ("Words", words),
        ("Characters", chars),
        ("Paragraphs", paras),
        ("CharactersWithSpaces", chars_sp),
    ] {
        st.open(n).gt().text(&v.to_string()).end(n);
    }
    let company = doc.core.company.as_deref();
    let kept = doc
        .package
        .raw_parts
        .get(conv::RAW_APP)
        .and_then(|b| std::str::from_utf8(b).ok());
    let normalized = match kept.and_then(|t| dom::parse(t).ok()) {
        Some(d) => crate::read::normalize_app(&d, company, doc.core.total_time, true).0,
        None => {
            let mut base = X::new();
            base.raw(xml::DECL)
                .open("Properties")
                .a("xmlns", ns::EP)
                .a("xmlns:vt", ns::VT)
                .gt();
            let total = doc.core.total_time.unwrap_or(0).to_string();
            for (n, v) in [("Template", "Normal.dotm"), ("TotalTime", total.as_str())] {
                base.open(n).gt().text(v).end(n);
            }
            base.open("Application")
                .gt()
                .text(crate::read::APP_NAME)
                .end("Application");
            for (n, v) in [("DocSecurity", "0"), ("ScaleCrop", "false")] {
                base.open(n).gt().text(v).end(n);
            }
            if let Some(c) = company {
                base.open("Company").gt().text(c).end("Company");
            }
            for (n, v) in [
                ("LinksUpToDate", "false"),
                ("SharedDoc", "false"),
                ("HyperlinksChanged", "false"),
            ] {
                base.open(n).gt().text(v).end(n);
            }
            base.open("AppVersion")
                .gt()
                .text(crate::read::APP_VERSION)
                .end("AppVersion");
            base.end("Properties");
            base.s
        }
    };
    // Insert the statistics right after the root start tag.
    match normalized
        .find("<Properties")
        .and_then(|i| normalized[i..].find('>').map(|j| i + j + 1))
    {
        Some(at) => {
            let mut s = String::with_capacity(normalized.len() + st.s.len());
            s.push_str(&normalized[..at]);
            s.push_str(&st.s);
            s.push_str(&normalized[at..]);
            s
        }
        None => normalized,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guid_is_deterministic_and_well_formed() {
        let g = guid_from(b"abc");
        assert_eq!(g, guid_from(b"abc"));
        assert_ne!(g, guid_from(b"abd"));
        assert_eq!(g.len(), 38);
        assert!(g.starts_with('{') && g.ends_with('}'));
    }

    #[test]
    fn default_theme_has_no_placeholders() {
        let (b, keep) = theme_bytes(&Theme::default());
        assert!(!keep);
        let s = String::from_utf8(b).unwrap();
        assert!(!s.contains("{{"));
        assert!(s.contains(r#"<a:accent1><a:srgbClr val="156082"/></a:accent1>"#));
        assert!(s.contains(r#"<a:latin typeface="Aptos Display" panose="02110004020202020204"/>"#));
        dom::parse(&s).unwrap();
    }

    #[test]
    fn total_editing_time_is_written_and_read_back() {
        // A new document: the minutes it has been edited.
        let mut doc = crate::import_plain_text("x");
        std::sync::Arc::make_mut(&mut doc.core).total_time = Some(13);
        let app = write_app(&doc);
        assert!(app.contains("<TotalTime>13</TotalTime>"), "{app}");
        let bytes = crate::write_docx(&doc).unwrap();
        let (back, _) = crate::read_docx(&bytes).unwrap();
        assert_eq!(back.core.total_time, Some(13));
        // A file from Word keeps its app.xml; the minutes are this document's now.
        let mut again = back.clone();
        std::sync::Arc::make_mut(&mut again.core).total_time = Some(20);
        let app = write_app(&again);
        assert!(app.contains("<TotalTime>20</TotalTime>"), "{app}");
        assert_eq!(app.matches("<TotalTime>").count(), 1, "{app}");
        let (back, _) = crate::read_docx(&crate::write_docx(&again).unwrap()).unwrap();
        assert_eq!(back.core.total_time, Some(20));
        // Never edited: 0, as Word writes it.
        assert!(write_app(&crate::import_plain_text("y")).contains("<TotalTime>0</TotalTime>"));
    }

    #[test]
    fn settings_always_have_compat_mode_15() {
        let s = write_settings(
            &Settings {
                compat_mode: 14,
                ..Settings::default()
            },
            b"x",
        );
        assert!(s.contains(r#"<w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/>"#));
        assert!(s.contains("useWord2013TrackBottomHyphenation"));
        assert!(s.contains("w15:docId"));
        dom::parse(&s).unwrap();
    }
}
