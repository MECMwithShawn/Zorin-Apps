//! Reading the non-story parts: styles, numbering, settings, theme, core and app
//! properties.

use aw_model::*;

use super::props::{self, num, on_off, on_off_str, set, supplement, val_num, val_str};
use crate::dom::{Dom, Element};
use crate::ns::{self, NsId};
use crate::schema;
use crate::xml::{self, X};

fn no_sect(_: &Dom<'_>, _: &Element<'_>) -> SectionProps {
    SectionProps::letter()
}

// ---------------------------------------------------------------------------
// Styles
// ---------------------------------------------------------------------------

/// Read `w:styles`.
pub(crate) fn read_styles(d: &Dom<'_>) -> StyleSheet {
    let mut sheet = StyleSheet::default();
    let mut last: Option<String> = None;
    for c in d.root.elems() {
        let name = d.canon(c);
        let ok = match name.as_str() {
            "w:docDefaults" => {
                if let Some(rpr) = c
                    .child(NsId::W, "rPrDefault")
                    .and_then(|e| e.child(NsId::W, "rPr"))
                {
                    sheet.default_run = props::read_rpr(d, rpr, false).0;
                }
                if let Some(ppr) = c
                    .child(NsId::W, "pPrDefault")
                    .and_then(|e| e.child(NsId::W, "pPr"))
                {
                    sheet.default_para = props::read_ppr(d, ppr, &mut no_sect).0;
                }
                true
            }
            "w:latentStyles" => {
                sheet.latent = Some(d.opaque(c, last.clone()));
                true
            }
            "w:style" => match read_style(d, c) {
                Some(s) => {
                    sheet.styles.push(s);
                    true
                }
                None => false,
            },
            _ => false,
        };
        if !ok {
            sheet.extra.push(d.opaque(c, last.clone()));
        }
        if ok || schema::rank(schema::STYLES_ROOT, &name).is_some() {
            last = Some(name);
        }
    }
    sheet
}

fn read_style(d: &Dom<'_>, el: &Element<'_>) -> Option<Style> {
    let id = el.wattr("styleId")?.to_owned();
    let kind = match el.wattr("type").unwrap_or("paragraph") {
        "paragraph" => StyleKind::Paragraph,
        "character" => StyleKind::Character,
        "table" => StyleKind::Table,
        "numbering" => StyleKind::Numbering,
        _ => return None,
    };
    let mut s = Style::new(&id, "", kind);
    s.is_default = el.wattr("default").and_then(on_off_str).unwrap_or(false);
    s.custom = el
        .wattr("customStyle")
        .and_then(on_off_str)
        .unwrap_or(false);
    supplement(
        d,
        el,
        &["w:type", "w:styleId", "w:default", "w:customStyle"],
        "w:style",
        &mut s.extra,
    );
    let mut table = TableStyleProps::default();
    let mut has_table = kind == StyleKind::Table;
    let mut last: Option<String> = None;
    for c in el.elems() {
        let name = d.canon(c);
        let flag = |slot: &mut bool| match on_off(c) {
            Some(v) => {
                *slot = v;
                true
            }
            None => false,
        };
        let ok = match name.as_str() {
            "w:name" => match c.wattr("val") {
                Some(v) => {
                    s.name = v.to_owned();
                    true
                }
                None => false,
            },
            "w:aliases" => set(&mut s.aliases, val_str(c)),
            "w:basedOn" => set(&mut s.based_on, val_str(c)),
            "w:next" => set(&mut s.next, val_str(c)),
            "w:link" => set(&mut s.link, val_str(c)),
            "w:uiPriority" => set(&mut s.ui_priority, val_num(c)),
            "w:hidden" => flag(&mut s.hidden),
            "w:semiHidden" => flag(&mut s.semi_hidden),
            "w:unhideWhenUsed" => flag(&mut s.unhide_when_used),
            "w:qFormat" => flag(&mut s.q_format),
            "w:locked" => flag(&mut s.locked),
            "w:pPr" => {
                s.para = props::read_ppr(d, c, &mut no_sect).0;
                true
            }
            "w:rPr" => {
                s.run = props::read_rpr(d, c, false).0;
                true
            }
            "w:tblPr" => {
                table.table = props::read_tblpr(d, c);
                has_table = true;
                true
            }
            "w:trPr" => {
                table.row = props::read_trpr(d, c);
                has_table = true;
                true
            }
            "w:tcPr" => {
                table.cell = props::read_tcpr(d, c).0;
                has_table = true;
                true
            }
            "w:tblStylePr" => {
                table.conditional.push(d.opaque(c, None));
                table.cond.extend(read_cond_format(d, c));
                has_table = true;
                true
            }
            _ => false,
        };
        if !ok {
            s.extra.push(d.opaque(c, last.clone()));
        }
        if ok || schema::rank(schema::STYLE, &name).is_some() {
            last = Some(name);
        }
    }
    if has_table {
        s.table = Some(table);
    }
    Some(s)
}

/// A `w:tblStylePr` read into properties (for rendering; the element itself is kept
/// verbatim for writing).
fn read_cond_format(d: &Dom<'_>, el: &Element<'_>) -> Option<TableCondFormat> {
    let kind = TableCond::from_xml(el.wattr("type")?)?;
    let mut f = TableCondFormat {
        kind,
        ..TableCondFormat::default()
    };
    for c in el.elems() {
        match d.canon(c).as_str() {
            "w:pPr" => f.para = props::read_ppr(d, c, &mut no_sect).0,
            "w:rPr" => f.run = props::read_rpr(d, c, false).0,
            "w:tblPr" => f.table = props::read_tblpr(d, c),
            "w:trPr" => f.row = props::read_trpr(d, c),
            "w:tcPr" => f.cell = props::read_tcpr(d, c).0,
            _ => {}
        }
    }
    Some(f)
}

// ---------------------------------------------------------------------------
// Numbering
// ---------------------------------------------------------------------------

/// Read `w:numbering`.
pub(crate) fn read_numbering(d: &Dom<'_>) -> Numbering {
    let mut n = Numbering::default();
    let mut last: Option<String> = None;
    for c in d.root.elems() {
        let name = d.canon(c);
        let ok = match name.as_str() {
            "w:abstractNum" => match read_abstract(d, c) {
                Some(a) => {
                    n.abstracts.push(a);
                    true
                }
                None => false,
            },
            "w:num" => match read_num(d, c) {
                Some(x) => {
                    n.nums.push(x);
                    true
                }
                None => false,
            },
            _ => false,
        };
        if !ok {
            n.extra.push(d.opaque(c, last.clone()));
        }
        if ok || schema::rank(schema::NUMBERING, &name).is_some() {
            last = Some(name);
        }
    }
    n
}

fn read_abstract(d: &Dom<'_>, el: &Element<'_>) -> Option<AbstractNum> {
    let id = el.wattr("abstractNumId").and_then(num)?;
    let mut a = AbstractNum {
        id,
        nsid: None,
        multi_level_type: None,
        tmpl: None,
        name: None,
        style_link: None,
        num_style_link: None,
        levels: Vec::new(),
        extra: Vec::new(),
    };
    supplement(d, el, &["w:abstractNumId"], "w:abstractNum", &mut a.extra);
    let mut last: Option<String> = None;
    for c in el.elems() {
        let name = d.canon(c);
        let ok = match name.as_str() {
            "w:nsid" => set(&mut a.nsid, val_str(c)),
            "w:multiLevelType" => set(&mut a.multi_level_type, val_str(c)),
            "w:tmpl" => set(&mut a.tmpl, val_str(c)),
            "w:name" => set(&mut a.name, val_str(c)),
            "w:styleLink" => set(&mut a.style_link, val_str(c)),
            "w:numStyleLink" => set(&mut a.num_style_link, val_str(c)),
            "w:lvl" => match read_level(d, c) {
                Some(l) => {
                    a.levels.push(l);
                    true
                }
                None => false,
            },
            _ => false,
        };
        if !ok {
            a.extra.push(d.opaque(c, last.clone()));
        }
        if ok || schema::rank(schema::ABSTRACT_NUM, &name).is_some() {
            last = Some(name);
        }
    }
    Some(a)
}

fn level_jc(v: &str) -> Justify {
    match v {
        "center" => Justify::Center,
        "right" | "end" => Justify::Right,
        "both" => Justify::Both,
        _ => Justify::Left,
    }
}

pub(crate) fn read_level(d: &Dom<'_>, el: &Element<'_>) -> Option<Level> {
    let ilvl = el.wattr("ilvl").and_then(num)?;
    let mut l = Level {
        ilvl,
        start: None,
        num_fmt: NumFmt::Decimal,
        restart: None,
        p_style: None,
        is_legal: false,
        suffix: LevelSuffix::Tab,
        text: String::new(),
        pic_bullet_id: None,
        jc: Justify::Left,
        para: ParaProps::default(),
        run: RunProps::default(),
        extra: Vec::new(),
    };
    supplement(d, el, &["w:ilvl"], "w:lvl", &mut l.extra);
    let mut last: Option<String> = None;
    for c in el.elems() {
        let name = d.canon(c);
        let ok = match name.as_str() {
            "w:start" => set(&mut l.start, val_num(c)),
            "w:numFmt" => match c.wattr("val") {
                Some(v) => {
                    l.num_fmt = NumFmt::from_ooxml(v);
                    supplement(d, c, &["w:val"], "w:numFmt", &mut l.extra);
                    true
                }
                None => false,
            },
            "w:lvlRestart" => set(&mut l.restart, val_num(c)),
            "w:pStyle" => set(&mut l.p_style, val_str(c)),
            "w:isLgl" => match on_off(c) {
                Some(v) => {
                    l.is_legal = v;
                    true
                }
                None => false,
            },
            "w:suff" => {
                l.suffix = match c.wattr("val") {
                    Some("space") => LevelSuffix::Space,
                    Some("nothing") => LevelSuffix::Nothing,
                    _ => LevelSuffix::Tab,
                };
                true
            }
            "w:lvlText" => {
                l.text = c.wattr("val").unwrap_or("").to_owned();
                supplement(d, c, &["w:val"], "w:lvlText", &mut l.extra);
                true
            }
            "w:lvlPicBulletId" => set(&mut l.pic_bullet_id, val_num(c)),
            "w:lvlJc" => match c.wattr("val") {
                Some(v) => {
                    l.jc = level_jc(v);
                    true
                }
                None => false,
            },
            "w:pPr" => {
                l.para = props::read_ppr(d, c, &mut no_sect).0;
                true
            }
            "w:rPr" => {
                l.run = props::read_rpr(d, c, false).0;
                true
            }
            _ => false,
        };
        if !ok {
            l.extra.push(d.opaque(c, last.clone()));
        }
        if ok || schema::rank(schema::LVL, &name).is_some() {
            last = Some(name);
        }
    }
    Some(l)
}

fn read_num(d: &Dom<'_>, el: &Element<'_>) -> Option<Num> {
    let id = el.wattr("numId").and_then(num)?;
    let mut n = Num {
        id,
        abstract_id: 0,
        overrides: Vec::new(),
        extra: Vec::new(),
    };
    supplement(d, el, &["w:numId"], "w:num", &mut n.extra);
    let mut have_abstract = false;
    let mut last: Option<String> = None;
    for c in el.elems() {
        let name = d.canon(c);
        let ok = match name.as_str() {
            "w:abstractNumId" => match val_num(c) {
                Some(v) => {
                    n.abstract_id = v;
                    have_abstract = true;
                    true
                }
                None => false,
            },
            "w:lvlOverride" => match c.wattr("ilvl").and_then(num) {
                Some(ilvl)
                    if c.elems()
                        .all(|g| g.is(NsId::W, "startOverride") || g.is(NsId::W, "lvl")) =>
                {
                    let start_override = c.child(NsId::W, "startOverride").and_then(val_num);
                    let level = c.child(NsId::W, "lvl").and_then(|l| read_level(d, l));
                    n.overrides.push(LevelOverride {
                        ilvl,
                        start_override,
                        level,
                    });
                    true
                }
                _ => false,
            },
            _ => false,
        };
        if !ok {
            n.extra.push(d.opaque(c, last.clone()));
        }
        if ok || schema::rank(schema::NUM, &name).is_some() {
            last = Some(name);
        }
    }
    have_abstract.then_some(n)
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

/// Read `w:settings`. Word's standard compatSettings with their default values are
/// implicit (the writer always writes them); everything else is kept.
pub(crate) fn read_settings(d: &Dom<'_>) -> Settings {
    let mut s = Settings {
        zoom_percent: None,
        compat_mode: 12,
        ..Settings::default()
    };
    let mut last: Option<String> = None;
    for c in d.root.elems() {
        let name = d.canon(c);
        let ok = match name.as_str() {
            "w:zoom" => {
                s.zoom_percent = c.wattr("percent").and_then(num);
                // Keep zoom verbatim when it carries more than the percentage.
                c.attrs.iter().all(|a| a.local() == "percent") && s.zoom_percent.is_some()
            }
            "w:defaultTabStop" => match val_num(c) {
                Some(v) => {
                    s.default_tab_stop = v;
                    true
                }
                None => false,
            },
            "w:evenAndOddHeaders" => on_off(c).map(|v| s.even_and_odd_headers = v).is_some(),
            "w:mirrorMargins" => on_off(c).map(|v| s.mirror_margins = v).is_some(),
            "w:trackRevisions" => on_off(c).map(|v| s.track_revisions = v).is_some(),
            "w:compat" => {
                let mut rest: Vec<&Element<'_>> = Vec::new();
                for g in c.elems() {
                    let gname = d.canon(g);
                    match gname.as_str() {
                        "w:compatSetting" => {
                            let n = g.wattr("name").unwrap_or("");
                            let uri_ok = g.wattr("uri").is_none_or(|u| u == schema::COMPAT_URI);
                            let v = g.wattr("val").unwrap_or("");
                            if uri_ok && n == "compatibilityMode" {
                                match num::<u32>(v) {
                                    Some(m) => s.compat_mode = m,
                                    None => rest.push(g),
                                }
                            } else if uri_ok
                                && schema::STANDARD_COMPAT_SETTINGS
                                    .iter()
                                    .any(|(sn, sv)| *sn == n && *sv == v)
                            {
                            } else {
                                rest.push(g);
                            }
                        }
                        "w:doNotUseHTMLParagraphAutoSpacing" => match on_off(g) {
                            Some(v) => s.do_not_use_html_paragraph_auto_spacing = v,
                            None => rest.push(g),
                        },
                        "w:doNotExpandShiftReturn" => match on_off(g) {
                            Some(v) => s.do_not_expand_shift_return = v,
                            None => rest.push(g),
                        },
                        _ => rest.push(g),
                    }
                }
                if !rest.is_empty() || !c.attrs.is_empty() {
                    s.extra.push(d.shell(c, &rest, last.clone()));
                }
                true
            }
            _ => false,
        };
        if !ok {
            s.extra.push(d.opaque(c, last.clone()));
        }
        if ok || schema::rank(schema::SETTINGS, &name).is_some() {
            last = Some(name);
        }
    }
    s
}

// ---------------------------------------------------------------------------
// Theme
// ---------------------------------------------------------------------------

/// Read the theme's colours and fonts; `raw` keeps the part for writing back.
pub(crate) fn read_theme(d: &Dom<'_>, raw: &[u8]) -> Theme {
    let mut t = Theme::default();
    let elements = d.root.child(NsId::A, "themeElements");
    if let Some(cs) = elements.and_then(|e| e.child(NsId::A, "clrScheme")) {
        const SLOTS: [&str; 12] = [
            "dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5",
            "accent6", "hlink", "folHlink",
        ];
        for (i, slot) in SLOTS.iter().enumerate() {
            let Some(e) = cs.child(NsId::A, slot) else {
                continue;
            };
            let v = e
                .child(NsId::A, "srgbClr")
                .and_then(|c| c.attr(NsId::NONE, "val"))
                .or_else(|| {
                    e.child(NsId::A, "sysClr")
                        .and_then(|c| c.attr(NsId::NONE, "lastClr"))
                });
            if let Some(rgb) = v.and_then(|v| u32::from_str_radix(v.trim(), 16).ok()) {
                t.colors[i] = rgb & 0xFF_FFFF;
            }
        }
    }
    if let Some(fs) = elements.and_then(|e| e.child(NsId::A, "fontScheme")) {
        let face = |font: &Element<'_>, slot: &str| {
            font.child(NsId::A, slot)
                .and_then(|e| e.attr(NsId::NONE, "typeface"))
                .map(str::to_owned)
        };
        if let Some(m) = fs.child(NsId::A, "majorFont") {
            t.major_latin = face(m, "latin").unwrap_or_default();
            t.major_east_asia = face(m, "ea").unwrap_or_default();
            t.major_cs = face(m, "cs").unwrap_or_default();
        }
        if let Some(m) = fs.child(NsId::A, "minorFont") {
            t.minor_latin = face(m, "latin").unwrap_or_default();
            t.minor_east_asia = face(m, "ea").unwrap_or_default();
            t.minor_cs = face(m, "cs").unwrap_or_default();
        }
    }
    t.raw = Some(raw.into());
    t
}

// ---------------------------------------------------------------------------
// Core and app properties
// ---------------------------------------------------------------------------

/// Read `cp:coreProperties`; unknown children are returned as a normalised shell for
/// `Package::raw_parts` (see `conv::RAW_CORE`).
pub(crate) fn read_core(d: &Dom<'_>) -> (CoreProps, Option<String>) {
    let mut c = CoreProps::default();
    let mut unknown: Vec<&Element<'_>> = Vec::new();
    for e in d.root.elems() {
        let slot = match (e.ns, e.local()) {
            (NsId::DC, "title") => &mut c.title,
            (NsId::DC, "subject") => &mut c.subject,
            (NsId::DC, "creator") => &mut c.creator,
            (NsId::CP, "keywords") => &mut c.keywords,
            (NsId::DC, "description") => &mut c.description,
            (NsId::CP, "lastModifiedBy") => &mut c.last_modified_by,
            (NsId::CP, "revision") => &mut c.revision,
            (NsId::DCTERMS, "created") => &mut c.created,
            (NsId::DCTERMS, "modified") => &mut c.modified,
            (NsId::CP, "category") => &mut c.category,
            _ => {
                unknown.push(e);
                continue;
            }
        };
        if e.elems().next().is_some() {
            unknown.push(e);
            continue;
        }
        *slot = Some(e.text());
    }
    let shell = (!unknown.is_empty()).then(|| {
        let op = d.opaque_many(&unknown, None);
        let mut x = X::new();
        x.raw(xml::DECL)
            .open("aw:coreExtra")
            .a("xmlns:aw", "urn:axentra:core-extra");
        for (p, u) in &op.ns {
            x.a(
                &if p.is_empty() {
                    "xmlns".to_owned()
                } else {
                    format!("xmlns:{p}")
                },
                u,
            );
        }
        x.gt().raw(&op.xml).end("aw:coreExtra");
        x.s
    });
    (c, shell)
}

/// Statistics Word recomputes; we never store them (the writer computes its own).
const APP_STATS: &[&str] = &[
    "Pages",
    "Words",
    "Characters",
    "Lines",
    "Paragraphs",
    "CharactersWithSpaces",
];

/// Our application identity in `app.xml`.
pub(crate) const APP_NAME: &str = "Axentra Word";
pub(crate) const APP_VERSION: &str = "01.0000";

/// What [`normalize_app`] found in `app.xml`.
#[derive(Default)]
pub(crate) struct AppFound {
    pub company: Option<String>,
    /// `TotalTime` (minutes of editing).
    pub total_time: Option<u64>,
}

/// Normalise `docProps/app.xml`: statistics removed, Application and AppVersion set to
/// ours, Company and TotalTime set from `company` / `total_time` when `override_values`
/// (else kept; a TotalTime is only replaced by a known value). Returns the normalised
/// text and what it held. Idempotent.
pub(crate) fn normalize_app(
    d: &Dom<'_>,
    company: Option<&str>,
    total_time: Option<u64>,
    override_values: bool,
) -> (String, AppFound) {
    let override_company = override_values;
    let mut found_company: Option<String> = None;
    let mut found_total: Option<u64> = None;
    let mut have_total = false;
    let mut body = String::new();
    let mut needed: Vec<(String, String)> = Vec::new();
    let mut have_app = false;
    let mut have_ver = false;
    let mut have_company = false;
    let simple = |x: &mut String, name: &str, v: &str| {
        let mut b = X::new();
        b.open(name).gt().text(v).end(name);
        x.push_str(&b.s);
    };
    for e in d.root.elems() {
        if e.ns == NsId::EP {
            match e.local() {
                l if APP_STATS.contains(&l) => continue,
                "Application" => {
                    have_app = true;
                    simple(&mut body, "Application", APP_NAME);
                    continue;
                }
                "AppVersion" => {
                    have_ver = true;
                    simple(&mut body, "AppVersion", APP_VERSION);
                    continue;
                }
                "TotalTime" => {
                    have_total = true;
                    found_total = e.text().trim().parse().ok();
                    let v = match total_time.filter(|_| override_values) {
                        Some(t) => t.to_string(),
                        None => e.text(),
                    };
                    simple(&mut body, "TotalTime", &v);
                    continue;
                }
                "Company" => {
                    have_company = true;
                    found_company = Some(e.text());
                    let v = if override_company {
                        company.map(str::to_owned)
                    } else {
                        Some(e.text())
                    };
                    if let Some(v) = v {
                        simple(&mut body, "Company", &v);
                    }
                    continue;
                }
                _ => {}
            }
        }
        let op = d.opaque(e, None);
        for (p, u) in op.ns {
            if !needed.iter().any(|(q, _)| *q == p)
                && !(p.is_empty() && u == ns::EP)
                && !(p == "vt" && u == ns::VT)
            {
                needed.push((p, u));
            }
        }
        body.push_str(&op.xml);
    }
    if !have_company
        && override_company
        && let Some(v) = company
    {
        simple(&mut body, "Company", v);
    }
    if !have_total
        && override_values
        && let Some(t) = total_time
    {
        simple(&mut body, "TotalTime", &t.to_string());
    }
    if !have_app {
        simple(&mut body, "Application", APP_NAME);
    }
    if !have_ver {
        simple(&mut body, "AppVersion", APP_VERSION);
    }
    let mut x = X::new();
    x.raw(xml::DECL)
        .open("Properties")
        .a("xmlns", ns::EP)
        .a("xmlns:vt", ns::VT);
    for (p, u) in &needed {
        x.a(
            &if p.is_empty() {
                "xmlns".to_owned()
            } else {
                format!("xmlns:{p}")
            },
            u,
        );
    }
    x.gt().raw(&body).end("Properties");
    (
        x.s,
        AppFound {
            company: found_company,
            total_time: found_total,
        },
    )
}

/// Revision markup names whose presence means the document has tracked changes.
pub(crate) const REVISION_NAMES: &[&str] = &[
    "ins",
    "del",
    "moveFrom",
    "moveTo",
    "rPrChange",
    "pPrChange",
    "sectPrChange",
    "tblPrChange",
    "trPrChange",
    "tcPrChange",
    "tblGridChange",
    "numberingChange",
    "cellIns",
    "cellDel",
    "cellMerge",
];

/// True when the part contains any revision markup.
pub(crate) fn has_revisions(el: &Element<'_>) -> bool {
    el.find(&|e: &Element<'_>| e.ns == NsId::W && REVISION_NAMES.contains(&e.local()))
        .is_some()
}
