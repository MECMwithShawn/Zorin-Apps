//! The new-document template against Word 365's own files (research/docx-fixtures).

use std::sync::Arc;

use aw_model::template::{
    Paper, add_bullet_list, add_numbered_list, builtin_style, builtin_ui_name, header_footer_tabs,
    new_blank_document, new_blank_document_with_lang,
};
use aw_model::*;

const FIXTURE_STYLES: &str =
    include_str!("../../../research/docx-fixtures/minimal-package-readable/word/styles.xml");
const FIXTURE_NUMBERING: &str =
    include_str!("../../../research/docx-fixtures/minimal-package-readable/word/numbering.xml");

// --- a tiny attribute scanner, enough for Word's flat XML ---------------------------------

/// The text of the first `<tag ...>` start tag in `xml`.
fn start_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let needle = format!("<{tag}");
    let mut from = 0;
    while let Some(i) = xml[from..].find(&needle) {
        let at = from + i;
        let after = &xml[at + needle.len()..];
        if after.starts_with([' ', '/', '>']) {
            let end = after.find('>')?;
            return Some(&after[..end]);
        }
        from = at + needle.len();
    }
    None
}

fn attr(tag_text: &str, name: &str) -> Option<String> {
    let needle = format!(" {name}=\"");
    let i = tag_text.find(&needle)? + needle.len();
    let j = tag_text[i..].find('"')? + i;
    Some(tag_text[i..j].to_owned())
}

fn el_attr(xml: &str, tag: &str, name: &str) -> Option<String> {
    attr(start_tag(xml, tag)?, name)
}

fn section<'a>(xml: &'a str, tag: &str) -> &'a str {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    match (xml.find(&open), xml.find(&close)) {
        (Some(i), Some(j)) if j > i => &xml[i..j],
        _ => "",
    }
}

fn blocks<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let open = format!("<{tag} ");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find(&open) {
        let Some(j) = rest[i..].find(&close) else {
            break;
        };
        out.push(&rest[i..i + j]);
        rest = &rest[i + j..];
    }
    out
}

fn decode(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("&#x") {
        out.push_str(&rest[..i]);
        let j = rest[i..].find(';').unwrap() + i;
        let code = u32::from_str_radix(&rest[i + 3..j], 16).unwrap();
        out.push(char::from_u32(code).unwrap());
        rest = &rest[j + 1..];
    }
    out.push_str(rest);
    out
}

fn num(s: Option<String>) -> Option<i32> {
    s.map(|v| v.parse().unwrap())
}

fn letter() -> Document {
    new_blank_document(Paper::Letter)
}

// --- styles ---------------------------------------------------------------------------------

#[test]
fn styles_match_the_word_fixture_one_by_one() {
    let doc = letter();
    let fixture = blocks(FIXTURE_STYLES, "w:style");
    assert_eq!(fixture.len(), 19);
    let ids: Vec<&str> = doc.styles.styles.iter().map(|s| s.id.as_str()).collect();
    let fixture_ids: Vec<String> = fixture
        .iter()
        .map(|b| el_attr(b, "w:style", "w:styleId").unwrap())
        .collect();
    assert_eq!(
        ids, fixture_ids,
        "same styles in the same order as Word writes them"
    );

    for x in fixture {
        let id = el_attr(x, "w:style", "w:styleId").unwrap();
        let s = doc.styles.get(&id).unwrap();
        let kind = match el_attr(x, "w:style", "w:type").unwrap().as_str() {
            "paragraph" => StyleKind::Paragraph,
            "character" => StyleKind::Character,
            "table" => StyleKind::Table,
            _ => StyleKind::Numbering,
        };
        assert_eq!(s.kind, kind, "{id}");
        assert_eq!(
            Some(s.name.clone()),
            el_attr(x, "w:name", "w:val"),
            "{id} name"
        );
        assert_eq!(
            s.is_default,
            el_attr(x, "w:style", "w:default").as_deref() == Some("1"),
            "{id} default"
        );
        assert_eq!(
            s.custom,
            el_attr(x, "w:style", "w:customStyle").as_deref() == Some("1"),
            "{id} custom"
        );
        assert_eq!(s.based_on, el_attr(x, "w:basedOn", "w:val"), "{id} basedOn");
        assert_eq!(s.next, el_attr(x, "w:next", "w:val"), "{id} next");
        assert_eq!(s.link, el_attr(x, "w:link", "w:val"), "{id} link");
        assert_eq!(
            s.ui_priority,
            el_attr(x, "w:uiPriority", "w:val").map(|v| v.parse().unwrap()),
            "{id} uiPriority"
        );
        assert_eq!(s.q_format, x.contains("<w:qFormat/>"), "{id} qFormat");
        assert_eq!(
            s.semi_hidden,
            x.contains("<w:semiHidden/>"),
            "{id} semiHidden"
        );
        assert_eq!(
            s.unhide_when_used,
            x.contains("<w:unhideWhenUsed/>"),
            "{id} unhideWhenUsed"
        );

        let ppr = section(x, "w:pPr");
        assert_eq!(
            s.para.space_before,
            num(el_attr(ppr, "w:spacing", "w:before")),
            "{id} before"
        );
        assert_eq!(
            s.para.space_after,
            num(el_attr(ppr, "w:spacing", "w:after")),
            "{id} after"
        );
        assert_eq!(
            s.para.line,
            num(el_attr(ppr, "w:spacing", "w:line")),
            "{id} line"
        );
        assert_eq!(
            s.para.keep_next.is_some(),
            ppr.contains("<w:keepNext/>"),
            "{id} keepNext"
        );
        assert_eq!(
            s.para.keep_lines.is_some(),
            ppr.contains("<w:keepLines/>"),
            "{id} keepLines"
        );
        assert_eq!(
            s.para.contextual_spacing.is_some(),
            ppr.contains("<w:contextualSpacing/>"),
            "{id} contextualSpacing"
        );
        assert_eq!(
            s.para.outline_lvl.map(i32::from),
            num(el_attr(ppr, "w:outlineLvl", "w:val")),
            "{id} outlineLvl"
        );
        assert_eq!(
            s.para.ind_left,
            num(el_attr(ppr, "w:ind", "w:left")),
            "{id} ind"
        );
        let fixture_tabs: Vec<(String, i32)> = ppr
            .match_indices("<w:tab ")
            .map(|(i, _)| {
                let t = start_tag(&ppr[i..], "w:tab").unwrap();
                (
                    attr(t, "w:val").unwrap(),
                    attr(t, "w:pos").unwrap().parse().unwrap(),
                )
            })
            .collect();
        let ours: Vec<(String, i32)> = s
            .para
            .tabs
            .iter()
            .flatten()
            .map(|t| {
                let kind = match t.kind {
                    TabKind::Center => "center",
                    TabKind::Right => "right",
                    TabKind::Left => "left",
                    _ => "other",
                };
                (kind.to_owned(), t.pos)
            })
            .collect();
        assert_eq!(ours, fixture_tabs, "{id} tabs");

        let rpr = section(x, "w:rPr");
        assert_eq!(
            s.run.size.map(i32::from),
            num(el_attr(rpr, "w:sz", "w:val")),
            "{id} sz"
        );
        assert_eq!(
            s.run.size_cs.map(i32::from),
            num(el_attr(rpr, "w:szCs", "w:val")),
            "{id} szCs"
        );
        assert_eq!(
            s.run.char_spacing,
            num(el_attr(rpr, "w:spacing", "w:val")),
            "{id} char spacing"
        );
        assert_eq!(
            s.run.kern.map(i32::from),
            num(el_attr(rpr, "w:kern", "w:val")),
            "{id} kern"
        );
        let fonts = s.run.fonts.clone().unwrap_or_default();
        let theme = |t: Option<ThemeFont>| t.map(|t| t.as_ooxml().to_owned());
        assert_eq!(
            theme(fonts.ascii_theme),
            el_attr(rpr, "w:rFonts", "w:asciiTheme"),
            "{id} asciiTheme"
        );
        assert_eq!(
            theme(fonts.h_ansi_theme),
            el_attr(rpr, "w:rFonts", "w:hAnsiTheme"),
            "{id} hAnsiTheme"
        );
        assert_eq!(
            theme(fonts.east_asia_theme),
            el_attr(rpr, "w:rFonts", "w:eastAsiaTheme"),
            "{id} eastAsiaTheme"
        );
        assert_eq!(
            theme(fonts.cs_theme),
            el_attr(rpr, "w:rFonts", "w:cstheme"),
            "{id} cstheme"
        );
        match (&s.run.color, start_tag(rpr, "w:color")) {
            (None, None) => {}
            (Some(c), Some(tag)) => {
                let val = match c.val {
                    ColorVal::Rgb(v) => format!("{v:06X}"),
                    ColorVal::Auto => "auto".into(),
                };
                assert_eq!(Some(val), attr(tag, "w:val"), "{id} color");
                let t = c.theme.unwrap();
                assert_eq!(
                    Some(t.color.as_ooxml().to_owned()),
                    attr(tag, "w:themeColor"),
                    "{id} themeColor"
                );
                assert_eq!(
                    t.shade.map(|v| format!("{v:02X}")),
                    attr(tag, "w:themeShade"),
                    "{id} themeShade"
                );
                assert_eq!(
                    t.tint.map(|v| format!("{v:02X}")),
                    attr(tag, "w:themeTint"),
                    "{id} themeTint"
                );
            }
            (ours, theirs) => panic!("{id} color mismatch: {ours:?} vs {theirs:?}"),
        }
        assert_eq!(
            s.run
                .underline
                .as_ref()
                .map(|u| u.style.as_ooxml().to_owned()),
            el_attr(rpr, "w:u", "w:val"),
            "{id} u"
        );
    }
}

#[test]
fn doc_defaults_match_the_fixture() {
    let doc = letter();
    let r = &doc.styles.default_run;
    let f = r.fonts.as_ref().unwrap();
    assert_eq!(f.ascii_theme, Some(ThemeFont::MinorHAnsi));
    assert_eq!(f.h_ansi_theme, Some(ThemeFont::MinorHAnsi));
    assert_eq!(f.east_asia_theme, Some(ThemeFont::MinorHAnsi));
    assert_eq!(f.cs_theme, Some(ThemeFont::MinorBidi));
    assert_eq!(r.kern, Some(2));
    assert_eq!((r.size, r.size_cs), (Some(24), Some(24)));
    assert_eq!(r.lang.as_deref(), Some("en-US"));
    assert_eq!(r.lang_ea.as_deref(), Some("en-US"));
    assert_eq!(r.lang_bidi.as_deref(), Some("ar-SA"));
    assert_eq!(r.ligatures, Some(Ligatures::StandardContextual));
    let p = &doc.styles.default_para;
    assert_eq!(
        (p.space_after, p.line, p.line_rule),
        (Some(160), Some(278), Some(LineRule::Auto))
    );
    assert_eq!(
        el_attr(FIXTURE_STYLES, "w:spacing", "w:line").as_deref(),
        Some("278")
    );
    assert_eq!(
        el_attr(FIXTURE_STYLES, "w:kern", "w:val").as_deref(),
        Some("2")
    );
}

#[test]
fn rest_of_the_document_is_word_blank() {
    let doc = letter();
    assert_eq!(doc.body.blocks.len(), 1);
    let p = doc.body.blocks[0].as_paragraph().unwrap();
    assert!(p.is_empty() && p.props == ParaProps::default() && p.mark.is_empty());
    assert_eq!(*doc.theme, Theme::default());
    assert_eq!(*doc.settings, Settings::default());
    assert_eq!(*doc.core, CoreProps::default());
    assert_eq!(*doc.numbering, Numbering::default());
    assert!(doc.headers_footers.is_empty() && doc.footnotes.is_empty() && doc.endnotes.is_empty());
    assert_eq!(doc.final_section, SectionProps::letter());
    let latent = doc.styles.latent.as_ref().unwrap();
    assert!(
        latent.xml.starts_with("<w:latentStyles ") && latent.xml.ends_with("</w:latentStyles>")
    );
    assert_eq!(latent.xml.matches("<w:lsdException ").count(), 376);
    assert!(
        latent
            .xml
            .contains(r#"<w:lsdException w:name="Table Grid" w:uiPriority="39"/>"#)
    );
    doc.check().unwrap();
}

#[test]
fn a4_document() {
    let doc = new_blank_document(Paper::A4);
    let s = &doc.final_section;
    assert_eq!((s.page_width, s.page_height), (11906, 16838));
    assert_eq!(
        (s.margin_top, s.margin_right, s.margin_bottom, s.margin_left),
        (1440, 1440, 1440, 1440)
    );
    assert_eq!(
        (s.margin_header, s.margin_footer, s.columns.space),
        (708, 708, 708)
    );
    for id in ["Header", "Footer"] {
        let tabs = doc.styles.get(id).unwrap().para.tabs.clone().unwrap();
        assert_eq!(
            tabs.iter().map(|t| t.pos).collect::<Vec<_>>(),
            vec![4513, 9026],
            "{id}"
        );
    }
    assert_eq!(header_footer_tabs(9026)[0].kind, TabKind::Center);
    assert_eq!(header_footer_tabs(9026)[1].kind, TabKind::Right);
}

#[test]
fn letter_section_values() {
    let s = letter().final_section;
    assert_eq!((s.page_width, s.page_height), (12240, 15840));
    assert_eq!((s.margin_header, s.margin_footer, s.gutter), (720, 720, 0));
    assert_eq!(s.columns.space, 720);
    assert_eq!(s.doc_grid_line_pitch, Some(360));
    assert_eq!(s.text_width(), 9360);
}

#[test]
fn document_language_override() {
    let doc = new_blank_document_with_lang(Paper::A4, "en-GB");
    assert_eq!(doc.styles.default_run.lang.as_deref(), Some("en-GB"));
    assert_eq!(doc.styles.default_run.lang_ea.as_deref(), Some("en-GB"));
    assert_eq!(doc.styles.default_run.lang_bidi.as_deref(), Some("ar-SA"));
    let bad = new_blank_document_with_lang(Paper::A4, "en GB\"<");
    assert_eq!(bad.styles.default_run.lang.as_deref(), Some("en-US"));
}

// --- resolved values ------------------------------------------------------------------------

fn para_with_style(id: &str) -> ParaProps {
    ParaProps {
        style: Some(id.to_owned()),
        ..ParaProps::default()
    }
}

#[test]
fn normal_resolves_to_aptos_12() {
    let doc = letter();
    let p = doc.resolve_para(&ParaProps::default(), None);
    assert_eq!(p.style, "Normal");
    assert_eq!(
        (p.space_before, p.space_after, p.line, p.line_rule),
        (0, 160, 278, LineRule::Auto)
    );
    assert!(p.widow_control && !p.keep_next && !p.contextual_spacing);
    assert_eq!(
        (p.ind_left, p.ind_right, p.ind_first, p.jc),
        (0, 0, 0, Justify::Left)
    );
    assert_eq!(p.outline_lvl, None);
    let r = doc.resolve_run(None, &RunProps::default(), None);
    assert_eq!(r.font_ascii, "Aptos");
    assert_eq!(r.font_h_ansi, "Aptos");
    assert_eq!(r.font_east_asia, "Aptos");
    assert_eq!(r.font_cs, "Aptos");
    assert_eq!(r.size, 24);
    assert_eq!(r.size_pt(), 12.0);
    assert_eq!(r.color, None);
    assert_eq!(r.kern, Some(2));
    assert_eq!(r.ligatures, (true, true, false, false));
    assert_eq!(r.lang.as_deref(), Some("en-US"));
    assert!(!r.bold && !r.italic && r.char_style.is_none());
    assert_eq!((r.scale, r.char_spacing, r.position), (100, 0, 0));
}

#[test]
fn heading1_resolves_like_word() {
    let doc = letter();
    let p = doc.resolve_para(&para_with_style("Heading1"), None);
    assert_eq!(p.style, "Heading1");
    assert!(p.keep_next && p.keep_lines);
    assert_eq!((p.space_before, p.space_after), (360, 80));
    assert_eq!((p.line, p.line_rule), (278, LineRule::Auto));
    assert_eq!(p.outline_lvl, Some(0));
    let r = doc.resolve_run(Some("Heading1"), &RunProps::default(), None);
    assert_eq!(r.font_ascii, "Aptos Display");
    assert_eq!(r.font_h_ansi, "Aptos Display");
    assert_eq!(r.size_pt(), 20.0);
    assert_eq!(r.color, Some(0x0F4761));
    assert!(!r.bold);
}

#[test]
fn heading2_and_3_fonts() {
    let doc = letter();
    let h2 = doc.resolve_run(Some("Heading2"), &RunProps::default(), None);
    assert_eq!((h2.font_ascii.as_str(), h2.size), ("Aptos Display", 32));
    // Heading 3 sets only eastAsia/cs theme fonts: Latin text stays in the body font.
    let h3 = doc.resolve_run(Some("Heading3"), &RunProps::default(), None);
    assert_eq!(
        (h3.font_ascii.as_str(), h3.font_h_ansi.as_str(), h3.size),
        ("Aptos", "Aptos", 28)
    );
    assert_eq!(h3.color, Some(0x0F4761));
    let p = doc.resolve_para(&para_with_style("Heading3"), None);
    assert_eq!(
        (p.space_before, p.space_after, p.outline_lvl),
        (160, 80, Some(2))
    );
}

#[test]
fn title_resolves_like_word() {
    let doc = letter();
    let p = doc.resolve_para(&para_with_style("Title"), None);
    assert_eq!(
        (p.space_before, p.space_after, p.line, p.line_rule),
        (0, 80, 240, LineRule::Auto)
    );
    assert!(p.contextual_spacing && !p.keep_next);
    let r = doc.resolve_run(Some("Title"), &RunProps::default(), None);
    assert_eq!(r.font_ascii, "Aptos Display");
    assert_eq!(r.size_pt(), 28.0);
    assert_eq!(r.char_spacing, -10);
    assert_eq!(r.kern, Some(28));
    assert_eq!(r.color, None);
}

#[test]
fn list_paragraph_resolves_like_word() {
    let doc = letter();
    let p = doc.resolve_para(&para_with_style("ListParagraph"), None);
    assert_eq!((p.ind_left, p.ind_first, p.space_after), (720, 0, 160));
    assert!(p.contextual_spacing);
}

#[test]
fn header_and_footer_resolve_single_spaced_with_tabs() {
    let doc = letter();
    for id in ["Header", "Footer"] {
        let p = doc.resolve_para(&para_with_style(id), None);
        assert_eq!((p.space_after, p.line), (0, 240), "{id}");
        let tabs: Vec<(Twips, TabKind)> = p.tabs.iter().map(|t| (t.pos, t.kind)).collect();
        assert_eq!(
            tabs,
            vec![(4680, TabKind::Center), (9360, TabKind::Right)],
            "{id}"
        );
    }
}

#[test]
fn table_grid_and_normal_table() {
    let doc = letter();
    let grid = doc.styles.get("TableGrid").unwrap();
    assert_eq!(grid.ui_priority, Some(39));
    assert_eq!(grid.based_on.as_deref(), Some("TableNormal"));
    let b = grid.table.as_ref().unwrap().table.borders.as_ref().unwrap();
    for edge in [
        &b.top,
        &b.left,
        &b.bottom,
        &b.right,
        &b.inside_h,
        &b.inside_v,
    ] {
        let e = edge.as_ref().unwrap();
        assert_eq!(
            (e.style.as_str(), e.size, e.space, e.color),
            ("single", 4, 0, ColorRef::AUTO)
        );
        assert!(e.is_visible());
    }
    let normal = doc.styles.get("TableNormal").unwrap();
    assert!(normal.is_default);
    let t = &normal.table.as_ref().unwrap().table;
    assert_eq!(t.indent, Some(0));
    let m = t.cell_margins.as_ref().unwrap();
    assert_eq!(
        (m.top, m.left, m.bottom, m.right),
        (Some(0), Some(108), Some(0), Some(108))
    );
    // A Normal paragraph in a Table Grid table: single spacing, nothing after.
    let p = doc.resolve_para(&ParaProps::default(), Some("TableGrid"));
    assert_eq!(
        (p.space_after, p.line, p.line_rule),
        (0, 240, LineRule::Auto)
    );
    // Heading 1's own spacing still beats the table style.
    let h = doc.resolve_para(&para_with_style("Heading1"), Some("TableGrid"));
    assert_eq!((h.space_before, h.space_after, h.line), (360, 80, 240));
}

#[test]
fn hyperlink_style() {
    let doc = letter();
    let r = doc.resolve_run(
        None,
        &RunProps {
            style: Some("Hyperlink".into()),
            ..RunProps::default()
        },
        None,
    );
    assert_eq!(r.color, Some(0x467886));
    assert_eq!(r.underline, UnderlineStyle::Single);
    assert_eq!(r.underline_color, None);
    assert_eq!(r.char_style.as_deref(), Some("Hyperlink"));
}

// --- built-in styles beyond the template ------------------------------------------------------

#[test]
fn every_requested_builtin_exists() {
    let names = [
        "Normal",
        "No Spacing",
        "heading 1",
        "heading 2",
        "heading 3",
        "heading 4",
        "heading 5",
        "heading 6",
        "heading 7",
        "heading 8",
        "heading 9",
        "Heading 1 Char",
        "Heading 9 Char",
        "Title",
        "Subtitle",
        "Subtle Emphasis",
        "Emphasis",
        "Intense Emphasis",
        "Strong",
        "Quote",
        "Intense Quote",
        "Subtle Reference",
        "Intense Reference",
        "Book Title",
        "List Paragraph",
        "Caption",
        "TOC Heading",
        "toc 1",
        "toc 2",
        "toc 3",
        "header",
        "footer",
        "Hyperlink",
        "FollowedHyperlink",
        "footnote text",
        "footnote reference",
        "Table Grid",
        "Normal Table",
        "No List",
        "Default Paragraph Font",
        "Balloon Text",
    ];
    for n in names {
        let s = builtin_style(n).unwrap_or_else(|| panic!("missing built-in {n}"));
        assert!(s.name.eq_ignore_ascii_case(n), "{n} -> {}", s.name);
    }
    // Case-insensitive, by id and by UI name.
    assert_eq!(builtin_style("HEADING 4").unwrap().id, "Heading4");
    assert_eq!(builtin_style("Heading4").unwrap().name, "heading 4");
    assert_eq!(
        builtin_style("Comment Text").unwrap().name,
        "annotation text"
    );
    assert_eq!(builtin_style("  Quote ").unwrap().id, "Quote");
    for unknown in ["Fancy", "heading 10", "TOC0", "", "Heading0Char"] {
        assert!(builtin_style(unknown).is_none(), "{unknown}");
    }
    assert_eq!(builtin_ui_name("toc 2"), Some("TOC 2"));
    assert_eq!(builtin_ui_name("Fancy"), None);
}

fn with_style(name: &str) -> (Document, String) {
    let mut doc = letter();
    let id = doc.ensure_builtin_style(name);
    (doc, id)
}

#[test]
fn headings_4_to_9() {
    let expect = [
        (4, Some(0x0F4761), true, 80, 40),
        (5, Some(0x0F4761), false, 80, 40),
        (6, Some(0x595959), true, 40, 0),
        (7, Some(0x595959), false, 40, 0),
        (8, Some(0x272727), true, 0, 0),
        (9, Some(0x272727), false, 0, 0),
    ];
    for (n, color, italic, before, after) in expect {
        let (doc, id) = with_style(&format!("heading {n}"));
        assert_eq!(id, format!("Heading{n}"));
        assert!(
            doc.styles.get(&format!("Heading{n}Char")).is_some(),
            "linked char style added"
        );
        let p = doc.resolve_para(&para_with_style(&id), None);
        assert!(p.keep_next && p.keep_lines);
        assert_eq!(
            (p.space_before, p.space_after, p.outline_lvl),
            (before, after, Some(n - 1)),
            "heading {n}"
        );
        let r = doc.resolve_run(Some(&id), &RunProps::default(), None);
        assert_eq!(
            (r.font_ascii.as_str(), r.size, r.color, r.italic),
            ("Aptos", 24, color, italic),
            "heading {n}"
        );
    }
}

#[test]
fn subtitle_quote_and_intense_quote() {
    let (doc, id) = with_style("Subtitle");
    let r = doc.resolve_run(Some(&id), &RunProps::default(), None);
    assert_eq!((r.size, r.char_spacing, r.color), (28, 15, Some(0x595959)));
    assert_eq!(r.font_ascii, "Aptos");
    let s = doc.styles.get(&id).unwrap();
    assert!(
        s.para.extra[0].xml.contains("<w:ilvl w:val=\"1\"/>"),
        "Word's numPr quirk is kept"
    );
    assert!(
        doc.resolve_para(&para_with_style(&id), None)
            .numbering
            .is_none()
    );

    let (doc, id) = with_style("Quote");
    let p = doc.resolve_para(&para_with_style(&id), None);
    assert_eq!(
        (p.space_before, p.space_after, p.jc),
        (160, 160, Justify::Center)
    );
    let r = doc.resolve_run(Some(&id), &RunProps::default(), None);
    assert!(r.italic);
    assert_eq!(r.color, Some(0x404040));

    let (doc, id) = with_style("Intense Quote");
    let p = doc.resolve_para(&para_with_style(&id), None);
    assert_eq!(
        (p.space_before, p.space_after, p.ind_left, p.ind_right),
        (360, 360, 864, 864)
    );
    let top = p.borders.top.unwrap();
    assert_eq!((top.style.as_str(), top.size, top.space), ("single", 4, 10));
    assert_eq!(doc.color_rgb(&top.color), Some(0x0F4761));
    assert!(p.borders.bottom.is_some() && p.borders.left.is_none());
    let r = doc.resolve_run(Some(&id), &RunProps::default(), None);
    assert!(r.italic);
    assert_eq!(r.color, Some(0x0F4761));
}

#[test]
fn character_builtins() {
    let run = |name: &str| {
        let (doc, id) = with_style(name);
        doc.resolve_run(
            None,
            &RunProps {
                style: Some(id),
                ..RunProps::default()
            },
            None,
        )
    };
    let r = run("Strong");
    assert!(r.bold && !r.italic);
    let r = run("Emphasis");
    assert!(r.italic && !r.bold);
    let r = run("Subtle Emphasis");
    assert!(r.italic);
    assert_eq!(r.color, Some(0x404040));
    let r = run("Intense Emphasis");
    assert!(r.italic);
    assert_eq!(r.color, Some(0x0F4761));
    let r = run("Subtle Reference");
    assert!(r.small_caps);
    assert_eq!(r.color, Some(0x5A5A5A));
    let r = run("Intense Reference");
    assert!(r.bold && r.small_caps);
    assert_eq!((r.color, r.char_spacing), (Some(0x0F4761), 5));
    let r = run("Book Title");
    assert!(r.bold && r.italic);
    assert_eq!(r.char_spacing, 5);
    let r = run("FollowedHyperlink");
    assert_eq!(
        (r.color, r.underline),
        (Some(0x96607D), UnderlineStyle::Single)
    );
    let r = run("footnote reference");
    assert_eq!(r.vert_align, VertAlign::Superscript);
}

#[test]
fn caption_toc_no_spacing_footnote_balloon() {
    let (doc, id) = with_style("Caption");
    let p = doc.resolve_para(&para_with_style(&id), None);
    assert_eq!((p.space_after, p.line), (200, 240));
    let r = doc.resolve_run(Some(&id), &RunProps::default(), None);
    assert_eq!((r.size, r.italic, r.color), (18, true, Some(0x0E2841)));

    let (doc, id) = with_style("TOC Heading");
    let p = doc.resolve_para(&para_with_style(&id), None);
    assert_eq!(p.outline_lvl, None, "outline level 9 = body text");
    assert_eq!((p.space_before, p.space_after, p.line), (240, 0, 259));
    assert!(p.keep_next, "inherits Heading 1");
    let r = doc.resolve_run(Some(&id), &RunProps::default(), None);
    assert_eq!(
        (r.font_ascii.as_str(), r.size, r.kern, r.ligatures),
        ("Aptos Display", 32, None, (false, false, false, false))
    );
    assert_eq!(r.color, Some(0x0F4761));

    for (n, left) in [(1, 0), (2, 240), (3, 480)] {
        let (doc, id) = with_style(&format!("TOC {n}"));
        assert_eq!(id, format!("TOC{n}"));
        let p = doc.resolve_para(&para_with_style(&id), None);
        assert_eq!((p.space_after, p.ind_left), (100, left), "TOC {n}");
        assert!(
            doc.styles.get(&id).unwrap().extra[0]
                .xml
                .contains("autoRedefine")
        );
    }

    let (doc, id) = with_style("No Spacing");
    let s = doc.styles.get(&id).unwrap();
    assert_eq!(s.based_on, None, "Word's No Spacing is not based on Normal");
    let p = doc.resolve_para(&para_with_style(&id), None);
    assert_eq!((p.space_after, p.line), (0, 240));

    let (doc, id) = with_style("footnote text");
    let p = doc.resolve_para(&para_with_style(&id), None);
    assert_eq!((p.space_after, p.line), (0, 240));
    assert_eq!(
        doc.resolve_run(Some(&id), &RunProps::default(), None).size,
        20
    );
    assert_eq!(
        doc.styles.get(&id).unwrap().link.as_deref(),
        Some("FootnoteTextChar")
    );

    let (doc, id) = with_style("Balloon Text");
    assert_eq!(
        doc.resolve_run(Some(&id), &RunProps::default(), None)
            .font_ascii,
        "Segoe UI"
    );
}

// --- numbering ------------------------------------------------------------------------------

#[test]
fn default_lists_match_the_word_fixture() {
    let mut n = Numbering::default();
    let bullets = add_bullet_list(&mut n);
    let numbers = add_numbered_list(&mut n);
    assert_eq!((bullets, numbers), (1, 2), "numIds as in the fixture");
    let fixture = blocks(FIXTURE_NUMBERING, "w:abstractNum");
    assert_eq!(fixture.len(), 2);
    for (x, ours) in fixture.iter().zip(&n.abstracts) {
        assert_eq!(
            ours.id.to_string(),
            el_attr(x, "w:abstractNum", "w:abstractNumId").unwrap()
        );
        assert_eq!(ours.nsid, el_attr(x, "w:nsid", "w:val"));
        assert_eq!(ours.tmpl, el_attr(x, "w:tmpl", "w:val"));
        assert_eq!(
            ours.multi_level_type,
            el_attr(x, "w:multiLevelType", "w:val")
        );
        let lvls = blocks(x, "w:lvl");
        assert_eq!(lvls.len(), 9);
        assert_eq!(ours.levels.len(), 9);
        for (lx, l) in lvls.iter().zip(&ours.levels) {
            let ilvl = el_attr(lx, "w:lvl", "w:ilvl").unwrap();
            assert_eq!(l.ilvl.to_string(), ilvl);
            assert_eq!(
                l.start.map(|s| s.to_string()),
                el_attr(lx, "w:start", "w:val"),
                "lvl {ilvl}"
            );
            assert_eq!(
                Some(l.num_fmt.as_ooxml().to_owned()),
                el_attr(lx, "w:numFmt", "w:val"),
                "lvl {ilvl}"
            );
            assert_eq!(
                Some(l.text.clone()),
                el_attr(lx, "w:lvlText", "w:val").map(|t| decode(&t)),
                "lvl {ilvl}"
            );
            let jc = match l.jc {
                Justify::Right => "right",
                Justify::Center => "center",
                _ => "left",
            };
            assert_eq!(
                Some(jc.to_owned()),
                el_attr(lx, "w:lvlJc", "w:val"),
                "lvl {ilvl}"
            );
            assert_eq!(
                l.para.ind_left,
                num(el_attr(lx, "w:ind", "w:left")),
                "lvl {ilvl}"
            );
            assert_eq!(
                l.para.ind_hanging,
                num(el_attr(lx, "w:ind", "w:hanging")),
                "lvl {ilvl}"
            );
            let f = l.run.fonts.clone().unwrap_or_default();
            assert_eq!(f.ascii, el_attr(lx, "w:rFonts", "w:ascii"), "lvl {ilvl}");
            assert_eq!(f.h_ansi, el_attr(lx, "w:rFonts", "w:hAnsi"), "lvl {ilvl}");
            assert_eq!(f.cs, el_attr(lx, "w:rFonts", "w:cs"), "lvl {ilvl}");
            assert_eq!(f.hint, el_attr(lx, "w:rFonts", "w:hint"), "lvl {ilvl}");
            assert_eq!(l.suffix, LevelSuffix::Tab);
        }
    }
    let nums: Vec<(u32, u32)> = n.nums.iter().map(|x| (x.id, x.abstract_id)).collect();
    assert_eq!(nums, vec![(1, 0), (2, 1)]);
}

#[test]
fn list_definitions_are_deterministic_and_unique() {
    let build = || {
        let mut n = Numbering::default();
        for _ in 0..3 {
            add_bullet_list(&mut n);
            add_numbered_list(&mut n);
        }
        n
    };
    let a = build();
    assert_eq!(a, build(), "no randomness");
    let mut nsids: Vec<_> = a
        .abstracts
        .iter()
        .map(|x| x.nsid.clone().unwrap())
        .collect();
    nsids.sort();
    nsids.dedup();
    assert_eq!(nsids.len(), 6);
    assert!(
        a.abstracts
            .iter()
            .all(|x| x.nsid.as_ref().unwrap().len() == 8)
    );
    assert_eq!(
        a.nums.iter().map(|x| x.id).collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5, 6]
    );
}

#[test]
fn lists_added_to_a_shared_numbering_copy_on_write() {
    let doc = letter();
    let mut copy = doc.clone();
    let id = add_numbered_list(Arc::make_mut(&mut copy.numbering));
    assert_eq!(id, 1);
    assert!(
        doc.numbering.nums.is_empty(),
        "the undo snapshot is untouched"
    );
}
