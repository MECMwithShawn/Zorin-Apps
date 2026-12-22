//! Reading the validated fixture package and the real Word 365 document, and lossless
//! round trips of every fixture.

mod common;

use aw_model::*;
use common::*;

#[test]
fn every_fixture_round_trips_to_an_equal_model() {
    for name in FIXTURES {
        let bytes = fixture(name);
        let (doc, out) = round_trip(&bytes);
        assert!(!doc.body.blocks.is_empty(), "{name}: empty body");
        // Writing is deterministic.
        assert_eq!(
            out,
            aw_docx::write_docx(&doc).unwrap(),
            "{name}: write is not deterministic"
        );
    }
}

#[test]
fn compact_and_indented_fixture_read_the_same_content() {
    let (a, _) = aw_docx::read_docx(&fixture("minimal-sample.docx")).unwrap();
    let (b, _) = aw_docx::read_docx(&fixture("minimal-sample-readable.docx")).unwrap();
    assert_eq!(a.body, b.body);
    assert_eq!(a.final_section, b.final_section);
    assert_eq!(a.styles.styles, b.styles.styles);
    assert_eq!(a.numbering, b.numbering);
    let sa: Vec<_> = a.headers_footers.iter().map(|h| &h.story).collect();
    let sb: Vec<_> = b.headers_footers.iter().map(|h| &h.story).collect();
    assert_eq!(sa, sb);
}

#[test]
fn reads_every_feature_of_the_fixture() {
    let (doc, report) = aw_docx::read_docx(&fixture("minimal-sample.docx")).unwrap();
    assert!(report.has_tracked_changes);
    assert!(!report.has_comments);
    assert!(!report.has_unsupported_objects);
    assert!(!report.is_compatibility_mode);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);

    let paras = top_paragraphs(&doc);
    // Title and heading with a bookmark.
    assert_eq!(paras[0].props.style.as_deref(), Some("Title"));
    assert_eq!(paras[0].text, "Axentra Word sample");
    assert_eq!(paras[1].props.style.as_deref(), Some("Heading1"));
    assert_eq!(
        paras[1].markers,
        vec![
            Marker {
                offset: 0,
                kind: MarkerKind::BookmarkStart {
                    id: 0,
                    name: "_Ref1".into()
                }
            },
            Marker {
                offset: 11,
                kind: MarkerKind::BookmarkEnd { id: 0 }
            },
        ]
    );
    // Character formatting.
    let p = paras[2];
    assert_eq!(
        p.text,
        "Plain, bold, italic, underlined and red 14pt mono on yellow. H2O and x2."
    );
    let props_of = |needle: &str| {
        let at = p.text.find(needle).unwrap() as u32;
        let i = p.span_index_at(at).unwrap();
        p.spans[i].props.clone()
    };
    assert_eq!(props_of("bold").bold, Some(true));
    assert_eq!(props_of("bold").bold_cs, Some(true));
    assert_eq!(props_of("italic").italic, Some(true));
    assert_eq!(
        props_of("underlined").underline.as_ref().unwrap().style,
        UnderlineStyle::Single
    );
    let red = props_of("red 14pt");
    assert_eq!(red.color.unwrap().val, ColorVal::Rgb(0xC00000));
    assert_eq!(red.size, Some(28));
    assert_eq!(red.highlight, Some(Highlight::Yellow));
    assert_eq!(
        red.fonts.as_ref().unwrap().ascii.as_deref(),
        Some("Courier New")
    );
    assert_eq!(props_of("2O").vert_align, Some(VertAlign::Subscript));
    // Hyperlinks.
    let p = paras[3];
    let links: Vec<_> = p.spans.iter().filter_map(|s| s.link.clone()).collect();
    assert_eq!(links.len(), 2);
    assert_eq!(links[0].url.as_deref(), Some("https://example.com/"));
    assert!(links[0].history);
    assert_eq!(links[1].anchor.as_deref(), Some("_Ref1"));
    // Lists.
    assert_eq!(
        paras[4].props.numbering,
        Some(NumRef { num_id: 1, ilvl: 0 })
    );
    assert_eq!(
        paras[5].props.numbering,
        Some(NumRef { num_id: 1, ilvl: 1 })
    );
    assert_eq!(
        paras[7].props.numbering,
        Some(NumRef { num_id: 2, ilvl: 1 })
    );
    // Table with vMerge, shading and gridSpan, followed by an empty paragraph.
    let t = doc.body.blocks.iter().find_map(|b| b.as_table()).unwrap();
    assert_eq!(t.grid, vec![4675, 4675]);
    assert_eq!(t.props.style.as_deref(), Some("TableGrid"));
    assert_eq!(t.props.width, Some(TableWidth::Auto));
    assert_eq!(
        t.props.look.as_ref().unwrap()[0],
        ("w:val".to_owned(), "04A0".to_owned())
    );
    assert_eq!(t.rows[0].cells[0].props.v_merge, Some(VMerge::Restart));
    assert_eq!(t.rows[0].cells[0].props.v_align, Some(CellVAlign::Center));
    assert_eq!(t.rows[1].cells[0].props.v_merge, Some(VMerge::Continue));
    let shd = t.rows[1].cells[1].props.shading.as_ref().unwrap();
    assert_eq!(shd.fill.val, ColorVal::Rgb(0xC1E4F5));
    assert_eq!(shd.fill.theme.unwrap().tint, Some(0x33));
    assert_eq!(t.rows[2].cells[0].props.grid_span, Some(2));
    assert_eq!(t.rows[2].cells[0].props.width, Some(TableWidth::Dxa(9350)));
    let ti = doc
        .body
        .blocks
        .iter()
        .position(|b| b.as_table().is_some())
        .unwrap();
    assert!(doc.body.blocks[ti + 1].as_paragraph().unwrap().is_empty());
    // Inline image.
    let img_para = doc.body.blocks[ti + 2].as_paragraph().unwrap();
    match &img_para.objects[0] {
        InlineObject::Image(img) => {
            assert_eq!((img.cx, img.cy), (914_400, 914_400));
            assert_eq!(img.name, "Picture 1");
            assert_eq!(img.descr.as_deref(), Some("Gradient test image"));
            assert!(
                img.original.is_none(),
                "a plain picture needs no verbatim copy"
            );
            let e = doc.images.get(img.image).unwrap();
            assert_eq!(e.ext, "png");
            assert!(e.bytes.starts_with(b"\x89PNG"));
        }
        other => panic!("expected an image, got {other:?}"),
    }
    assert_eq!(img_para.spans[0].props.no_proof, Some(true));
    // Page break, tab with dot leader, soft break, symbol.
    let pb = doc.body.blocks[ti + 3].as_paragraph().unwrap();
    assert_eq!(pb.text, CH_PAGE_BREAK.to_string());
    let tabp = doc.body.blocks[ti + 5].as_paragraph().unwrap();
    assert_eq!(
        tabp.props.tabs.as_ref().unwrap()[0],
        TabStop {
            pos: 9350,
            kind: TabKind::Right,
            leader: TabLeader::Dot
        }
    );
    assert!(
        tabp.text
            .starts_with("Tab:\tright-aligned with dot leader\u{000B}Line two")
    );
    assert_eq!(
        tabp.objects,
        vec![InlineObject::Symbol {
            font: "Wingdings".into(),
            code: 0xF04A
        }]
    );
    // Spacing, indents, justification and tracked changes.
    let j = doc.body.blocks[ti + 6].as_paragraph().unwrap();
    assert_eq!(j.props.space_before, Some(240));
    assert_eq!(j.props.space_after, Some(240));
    assert_eq!(j.props.line, Some(360));
    assert_eq!(j.props.line_rule, Some(LineRule::Auto));
    assert_eq!(
        (j.props.ind_left, j.props.ind_right, j.props.ind_first_line),
        (Some(720), Some(720), Some(360))
    );
    assert_eq!(j.props.jc, Some(Justify::Both));
    let ins = j
        .spans
        .iter()
        .find(|s| {
            s.rev
                .as_ref()
                .is_some_and(|r| r.kind == RevisionKind::Insert)
        })
        .unwrap();
    assert_eq!(ins.rev.as_ref().unwrap().author.as_deref(), Some("Axentra"));
    let del_at = j.text.rfind(" deleted").unwrap() as u32;
    let del = &j.spans[j.span_index_at(del_at).unwrap()];
    assert_eq!(
        del.rev.as_ref().unwrap().kind,
        RevisionKind::Delete,
        "w:delText is kept as text with a Delete revision"
    );
    // Section with header and footer.
    let s = &doc.final_section;
    assert_eq!((s.page_width, s.page_height), (12240, 15840));
    assert_eq!(s.headers.len(), 1);
    assert_eq!(s.footers.len(), 1);
    let footer = doc.header_footer(s.footers[0].id).unwrap();
    assert_eq!(footer.kind, HfType::Footer);
    let fp = footer.story.blocks[0].as_paragraph().unwrap();
    assert_eq!(fp.props.jc, Some(Justify::Center));
    let fields: Vec<_> = fp
        .objects
        .iter()
        .map(|o| match o {
            InlineObject::Field {
                kind,
                cached,
                simple,
                ..
            } => (*kind, cached.as_str(), *simple),
            other => panic!("unexpected object {other:?}"),
        })
        .collect();
    assert_eq!(
        fields,
        vec![
            (FieldKind::Page, "1", false),
            (FieldKind::NumPages, "2", true)
        ]
    );
    let header = doc.header_footer(s.headers[0].id).unwrap();
    assert_eq!(
        header.story.blocks[0].as_paragraph().unwrap().text,
        "Axentra Word\t\tHeader (right)"
    );
    // Styles, numbering, settings, theme, properties.
    assert_eq!(doc.styles.by_name("heading 1").unwrap().run.size, Some(40));
    assert_eq!(doc.styles.default_run.kern, Some(2));
    assert_eq!(
        doc.styles.default_run.ligatures,
        Some(Ligatures::StandardContextual)
    );
    assert_eq!(doc.styles.default_para.line, Some(278));
    assert_eq!(doc.numbering.abstracts.len(), 2);
    assert_eq!(doc.numbering.level(1, 0).unwrap().text, "\u{F0B7}");
    assert_eq!(
        doc.numbering.level(2, 2).unwrap().num_fmt,
        NumFmt::LowerRoman
    );
    assert_eq!(doc.settings.compat_mode, 15);
    assert_eq!(doc.settings.default_tab_stop, 720);
    assert_eq!(doc.theme.minor_latin, "Aptos");
    assert_eq!(doc.theme.colors[4], 0x156082);
    assert_eq!(doc.core.title.as_deref(), Some("Axentra Word sample"));
    assert_eq!(doc.core.created.as_deref(), Some("2026-10-21T00:00:00Z"));
    for p in all_paragraphs(&doc) {
        p.check().unwrap();
    }
}

#[test]
fn reads_the_word_for_the_web_document() {
    let (doc, report) = aw_docx::read_docx(&fixture("word365-sample.docx")).unwrap();
    assert!(!report.has_tracked_changes);
    assert!(!report.is_compatibility_mode);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    let paras = top_paragraphs(&doc);
    assert_eq!(paras[0].text, "Axentra Word study");
    assert_eq!(paras[0].props.style.as_deref(), Some("Heading1"));
    assert!(
        paras[1]
            .text
            .starts_with("This is a normal paragraph with \"quotes\" -- and a dash.")
    );
    assert_eq!(
        paras[4].text, "Nestedbullet ",
        "xml:space=preserve keeps the trailing space"
    );
    assert_eq!(paras.len(), 9);
    // Paragraph identity attributes are kept, with the paraId namespace resolved by URI
    // (the file binds the prefix wp14 to the w14 namespace on the element itself).
    assert!(
        paras[0]
            .attrs
            .iter()
            .any(|(k, v)| k == "w14:paraId" && v == "2C078E63"),
        "{:?}",
        paras[0].attrs
    );
    // Word for the web writes style children out of schema order; we read them anyway.
    let h1 = doc.styles.get("Heading1").unwrap();
    assert_eq!(h1.name, "heading 1");
    assert_eq!(h1.ui_priority, Some(9));
    assert_eq!(h1.para.keep_next, Some(true));
    assert_eq!(h1.run.size, Some(40));
    let fonts = h1.run.fonts.as_ref().unwrap();
    assert_eq!(fonts.ascii_theme, Some(ThemeFont::MajorAscii));
    assert_eq!(fonts.east_asia.as_deref(), Some(""));
    assert_eq!(h1.run.color.unwrap().theme.unwrap().tint, Some(0xFF));
    assert_eq!(doc.styles.default_para.line, Some(279));
    assert_eq!(doc.styles.default_run.lang_ea.as_deref(), Some("ja-JP"));
    assert_eq!(doc.styles.default_run.kern, None);
    assert!(doc.styles.latent.is_some());
    // Settings and properties.
    assert_eq!(doc.settings.compat_mode, 15);
    assert!(!doc.settings.track_revisions);
    assert_eq!(doc.final_section.page_width, 12240);
    // The reference file's author is read (its value is not repeated here).
    assert!(
        doc.core
            .creator
            .as_deref()
            .is_some_and(|c| !c.trim().is_empty())
    );
    assert_eq!(doc.core.keywords.as_deref(), Some(""));
    assert_eq!(
        doc.core.modified.as_deref(),
        Some("2026-10-21T12:19:07.2873769Z")
    );
    assert_eq!(doc.core.company.as_deref(), Some(""));
    assert_eq!(doc.theme.major_latin, "Aptos Display");
    assert!(doc.theme.raw.is_some());
    // Font table and web settings are kept verbatim (without the UTF-8 BOM).
    let ft = doc.package.raw_parts.get("word/fontTable.xml").unwrap();
    assert!(ft.starts_with(b"<?xml"));
}

#[test]
fn written_reference_document_fixes_word_for_the_web_style_order() {
    let (doc, _) = aw_docx::read_docx(&fixture("word365-sample.docx")).unwrap();
    let out = aw_docx::write_docx(&doc).unwrap();
    let entries = unzip(&out);
    let styles = entry_text(&entries, "word/styles.xml");
    let h1 = &styles[styles.find(r#"w:styleId="Heading1""#).unwrap()..];
    let name = h1.find("<w:name ").unwrap();
    let prio = h1.find("<w:uiPriority ").unwrap();
    let ppr = h1.find("<w:pPr>").unwrap();
    let rpr = h1.find("<w:rPr>").unwrap();
    assert!(
        name < prio && prio < ppr && ppr < rpr,
        "style children must be in schema order"
    );
    // No BOM in parts we generate; our application in app.xml.
    let doc_xml = entry(&entries, "word/document.xml");
    assert!(doc_xml.starts_with(b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>"));
    let app = entry_text(&entries, "docProps/app.xml");
    assert!(
        app.contains("<Application>Axentra Word</Application>"),
        "{app}"
    );
    assert!(app.contains("<AppVersion>01.0000</AppVersion>"));
    assert!(!app.contains("Microsoft Word for the web"));
}

#[test]
fn written_parts_use_words_namespace_sets() {
    let (doc, _) = aw_docx::read_docx(&fixture("minimal-sample.docx")).unwrap();
    let out = aw_docx::write_docx(&doc).unwrap();
    let entries = unzip(&out);
    let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(&names[..2], &["[Content_Types].xml", "_rels/.rels"]);
    let fixture_entries = unzip(&fixture("minimal-sample.docx"));
    for part in [
        "word/document.xml",
        "word/styles.xml",
        "word/settings.xml",
        "word/header1.xml",
        "word/numbering.xml",
    ] {
        let ours = entry_text(&entries, part);
        let theirs = entry_text(&fixture_entries, part);
        let root = |s: &str| {
            let start = s.find("?>").map(|i| i + 2).unwrap_or(0);
            let s = s[start..].trim_start();
            s[..s.find('>').unwrap() + 1].to_owned()
        };
        assert_eq!(
            root(&ours),
            root(&theirs),
            "{part}: root element differs from Word's"
        );
    }
    let settings = entry_text(&entries, "word/settings.xml");
    assert!(settings.contains(r#"<w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/>"#));
    // Media are stored with a Default content type.
    let ct = entry_text(&entries, "[Content_Types].xml");
    assert!(ct.contains(r#"<Default Extension="png" ContentType="image/png"/>"#));
    assert!(names.contains(&"word/media/image1.png"));
}
