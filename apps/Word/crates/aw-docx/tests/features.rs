//! write -> read of hand-built documents exercising every modelled feature.

mod common;

use std::sync::Arc;

use aw_model::*;
use common::feature_doc::*;
use common::*;

#[test]
fn feature_document_survives_write_and_read() {
    let doc = feature_doc();
    for p in all_paragraphs(&doc) {
        p.check().unwrap();
    }
    let bytes = aw_docx::write_docx(&doc).expect("write");
    let (back, report) = aw_docx::read_docx(&bytes).expect("read back");
    assert!(report.has_tracked_changes);
    assert!(report.has_comments);
    assert!(report.has_unsupported_objects);
    assert!(!report.is_compatibility_mode);

    let a: Vec<&Block> = doc.body.blocks.iter().map(|b| &**b).collect();
    let b: Vec<&Block> = back.body.blocks.iter().map(|b| &**b).collect();
    assert_eq!(a.len(), b.len(), "block count");
    for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
        assert_eq!(x, y, "block {i} differs");
    }
    assert_eq!(doc.final_section, back.final_section);
    assert_eq!(doc.headers_footers.len(), back.headers_footers.len());
    for (x, y) in doc.headers_footers.iter().zip(back.headers_footers.iter()) {
        assert_eq!(x.kind, y.kind);
        assert_eq!(x.story, y.story);
        assert!(y.part_name.is_some());
    }
    assert_eq!(doc.footnotes, back.footnotes);
    assert_eq!(doc.endnotes, back.endnotes);
    assert_eq!(*doc.styles, *back.styles);
    assert_eq!(*doc.numbering, *back.numbering);
    let (s1, s2) = (&doc.settings, &back.settings);
    assert_eq!(
        (
            s1.default_tab_stop,
            s1.compat_mode,
            s1.even_and_odd_headers,
            s1.mirror_margins,
            s1.track_revisions
        ),
        (
            s2.default_tab_stop,
            s2.compat_mode,
            s2.even_and_odd_headers,
            s2.mirror_margins,
            s2.track_revisions
        )
    );
    assert_eq!(
        (
            s1.do_not_use_html_paragraph_auto_spacing,
            s1.do_not_expand_shift_return,
            s1.zoom_percent
        ),
        (
            s2.do_not_use_html_paragraph_auto_spacing,
            s2.do_not_expand_shift_return,
            s2.zoom_percent
        )
    );
    let (t1, t2) = (&doc.theme, &back.theme);
    assert_eq!(t1.colors, t2.colors);
    assert_eq!(
        (&t1.major_latin, &t1.minor_latin, &t1.minor_east_asia),
        (&t2.major_latin, &t2.minor_latin, &t2.minor_east_asia)
    );
    assert_eq!(*doc.core, *back.core);
    assert_eq!(back.images.images.len(), 1);
    assert_eq!(&*back.images.images[0].bytes, PNG_1X1);
    assert_eq!(back.images.images[0].ext, "png");

    // From here on the document is a fixpoint: read -> write -> read is lossless.
    round_trip(&bytes);
}

#[test]
fn writer_enforces_structural_rules() {
    let mut doc = feature_doc();
    // Body ending in a table; a cell ending in a table; a cell without blocks.
    let mut t = table();
    t.rows[0].cells[0].blocks = vec![Block::Table(table())];
    t.rows[0].cells[1].blocks.clear();
    doc.body = Story::from_blocks(vec![Block::Paragraph(plain("x")), Block::Table(t)]);
    let bytes = aw_docx::write_docx(&doc).unwrap();
    let xml = entry_text(&unzip(&bytes), "word/document.xml");
    assert!(
        xml.contains("</w:tbl><w:p/><w:sectPr>"),
        "a table at the end of the body is followed by an empty paragraph"
    );
    assert!(
        xml.ends_with("</w:sectPr></w:body></w:document>"),
        "sectPr is the last child of the body"
    );
    assert!(
        !xml.contains("<w:tc></w:tc>") && !xml.contains("</w:tcPr></w:tc>"),
        "every cell has a paragraph"
    );
    assert!(
        xml.contains("</w:tbl><w:p/></w:tc>"),
        "a nested table that ends a cell is followed by a paragraph"
    );
    let (back, _) = aw_docx::read_docx(&bytes).unwrap();
    assert!(matches!(
        back.body.blocks.last().map(|b| &**b),
        Some(Block::Paragraph(_))
    ));
}

#[test]
fn ids_are_unique_and_renumbered() {
    let mut doc = base_doc();
    let mut images = ImageStore::default();
    let img = images.add(Arc::from(PNG_1X1), "png");
    doc.images = Arc::new(images);
    let image = |n: &str| {
        InlineObject::Image(InlineImage {
            image: img,
            cx: 9525,
            cy: 9525,
            name: n.into(),
            descr: None,
            original: None,
        })
    };
    let anchored = |id: u32| InlineObject::Opaque {
        xml: op(
            &format!(
                r#"<w:drawing><wp:anchor><wp:docPr id="{id}" name="Shape"/></wp:anchor></w:drawing>"#
            ),
            &[
                ("w", W),
                (
                    "wp",
                    "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing",
                ),
            ],
            None,
        ),
        fallback_image: None,
        anchored: true,
        drawing: Default::default(),
    };
    let dup_rev = rev(RevisionKind::Insert, 7, false);
    doc.body = Story::from_blocks(vec![
        Block::Paragraph(
            PB::new()
                .marker(MarkerKind::BookmarkStart {
                    id: 41,
                    name: "a".into(),
                })
                .obj(image("one"), RunProps::default())
                .obj(anchored(5), RunProps::default())
                .marker(MarkerKind::BookmarkEnd { id: 41 })
                .attrs(&[("w14:paraId", "0000000A")])
                .build(),
        ),
        Block::Paragraph(
            PB::new()
                .marker(MarkerKind::BookmarkStart {
                    id: 41,
                    name: "b".into(),
                })
                .obj(image("two"), RunProps::default())
                .obj(anchored(5), RunProps::default())
                .in_rev(Some(dup_rev.clone()))
                .text("a", RunProps::default())
                .in_rev(None)
                .text("|", RunProps::default())
                .in_rev(Some(dup_rev))
                .text("b", RunProps::default())
                .marker(MarkerKind::BookmarkEnd { id: 41 })
                .attrs(&[("w14:paraId", "0000000A")])
                .build(),
        ),
    ]);
    let bytes = aw_docx::write_docx(&doc).unwrap();
    let xml = entry_text(&unzip(&bytes), "word/document.xml");
    let ids = |pat: &str| -> Vec<String> {
        xml.match_indices(pat)
            .map(|(i, _)| {
                let rest = &xml[i + pat.len()..];
                rest[..rest.find('"').unwrap()].to_owned()
            })
            .collect()
    };
    let docpr = ids("<wp:docPr id=\"");
    assert_eq!(docpr.len(), 4);
    let mut uniq = docpr.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), 4, "docPr ids must be unique: {docpr:?}");
    assert!(
        docpr.contains(&"5".to_owned()),
        "the first copy keeps its id"
    );
    assert_eq!(
        ids("<w:bookmarkStart w:id=\""),
        vec!["41", "42"],
        "unique ids are kept, duplicates get fresh ones"
    );
    assert_eq!(
        ids("<w:bookmarkEnd w:id=\""),
        vec!["41", "42"],
        "ends follow their starts"
    );
    let revs = ids("<w:ins w:id=\"");
    assert_eq!(revs.len(), 2);
    assert_ne!(revs[0], revs[1], "revision ids must be unique");
    assert_eq!(
        xml.matches("w14:paraId=").count(),
        1,
        "duplicate paraIds are dropped"
    );
}

#[test]
fn comment_anchors_without_a_comment_are_dropped() {
    let mut doc = feature_doc();
    doc.package = Arc::new(Package::default());
    let bytes = aw_docx::write_docx(&doc).unwrap();
    let xml = entry_text(&unzip(&bytes), "word/document.xml");
    assert!(
        !xml.contains("commentRangeStart") && !xml.contains("commentReference"),
        "dangling comment anchors are not written"
    );
    let (back, _) = aw_docx::read_docx(&bytes).unwrap();
    assert!(
        all_paragraphs(&back)
            .iter()
            .all(|p| p.markers.iter().all(|m| !matches!(
                m.kind,
                MarkerKind::CommentStart { .. }
                    | MarkerKind::CommentEnd { .. }
                    | MarkerKind::CommentRef { .. }
            )))
    );
}

#[test]
fn verbatim_bookmarks_share_the_id_space() {
    // A table-column bookmark (colFirst/colLast) is kept verbatim; a modelled bookmark with
    // the same id must not collide with it, and each end must follow its own start.
    let col = op(
        r#"<w:bookmarkStart w:id="3" w:name="cols" w:colFirst="0" w:colLast="1"/>"#,
        &[("w", W)],
        None,
    );
    let mut doc = base_doc();
    doc.body = Story::from_blocks(vec![
        Block::Paragraph(
            PB::new()
                .marker(MarkerKind::Opaque(col))
                .text("a", RunProps::default())
                .marker(MarkerKind::BookmarkEnd { id: 3 })
                .build(),
        ),
        Block::Paragraph(
            PB::new()
                .marker(MarkerKind::BookmarkStart {
                    id: 3,
                    name: "plain".into(),
                })
                .text("b", RunProps::default())
                .marker(MarkerKind::BookmarkEnd { id: 3 })
                .build(),
        ),
    ]);
    let bytes = aw_docx::write_docx(&doc).unwrap();
    let xml = entry_text(&unzip(&bytes), "word/document.xml");
    assert!(xml.contains(r#"<w:bookmarkStart w:id="3" w:name="cols" w:colFirst="0" w:colLast="1"/><w:r><w:t>a</w:t></w:r><w:bookmarkEnd w:id="3"/>"#), "{xml}");
    assert!(xml.contains(r#"<w:bookmarkStart w:id="4" w:name="plain"/><w:r><w:t>b</w:t></w:r><w:bookmarkEnd w:id="4"/>"#), "{xml}");
    round_trip(&bytes);
}

#[test]
fn deterministic_output() {
    let doc = feature_doc();
    let a = aw_docx::write_docx(&doc).unwrap();
    let b = aw_docx::write_docx(&doc.clone()).unwrap();
    assert_eq!(a, b);
}

#[test]
fn text_needing_preserve_and_illegal_characters() {
    let mut doc = base_doc();
    doc.body = Story::from_blocks(vec![Block::Paragraph(plain(
        " lead and trail  \u{1}\u{FFFF}<&>",
    ))]);
    let bytes = aw_docx::write_docx(&doc).unwrap();
    let xml = entry_text(&unzip(&bytes), "word/document.xml");
    assert!(
        xml.contains(r#"<w:t xml:space="preserve"> lead and trail  &lt;&amp;&gt;</w:t>"#),
        "{xml}"
    );
    let (back, _) = aw_docx::read_docx(&bytes).unwrap();
    assert_eq!(top_paragraphs(&back)[0].text, " lead and trail  <&>");
}

#[test]
fn minimal_document_writes_a_valid_package() {
    let doc = base_doc();
    let bytes = aw_docx::write_docx(&doc).unwrap();
    let entries = unzip(&bytes);
    let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
    for required in [
        "[Content_Types].xml",
        "_rels/.rels",
        "word/document.xml",
        "word/styles.xml",
        "word/settings.xml",
        "word/theme/theme1.xml",
        "docProps/core.xml",
        "docProps/app.xml",
    ] {
        assert!(names.contains(&required), "missing {required}");
    }
    assert!(
        !names.contains(&"word/numbering.xml"),
        "no numbering part without lists"
    );
    let xml = entry_text(&entries, "word/document.xml");
    assert!(
        xml.contains("<w:body><w:p/><w:sectPr>"),
        "an empty body still has a paragraph"
    );
    let settings = entry_text(&entries, "word/settings.xml");
    assert!(settings.contains("<w15:docId w15:val=\"{"));
    let (back, report) = aw_docx::read_docx(&bytes).unwrap();
    assert!(report.warnings.is_empty());
    assert_eq!(back.body.blocks.len(), 1);
    round_trip(&bytes);
}

#[test]
fn import_plain_text_uses_the_blank_template() {
    let doc = aw_docx::import_plain_text("First\tline\r\nSecond line\n\nFourth\n");
    let paras = top_paragraphs(&doc);
    assert_eq!(
        paras.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(),
        vec!["First\tline", "Second line", "", "Fourth"]
    );
    for p in &paras {
        p.check().unwrap();
        assert!(p.props.style.is_none(), "Normal paragraphs");
    }
    assert!(
        doc.styles.by_name("Normal").is_some(),
        "the blank template's styles are present"
    );
    assert_eq!(
        aw_docx::export_plain_text(&doc),
        "First\tline\nSecond line\n\nFourth\n"
    );
    // The template document writes and reads back cleanly.
    let bytes = aw_docx::write_docx(&doc).unwrap();
    let (back, report) = aw_docx::read_docx(&bytes).unwrap();
    assert!(report.warnings.is_empty() && !report.is_compatibility_mode);
    assert_eq!(top_paragraphs(&back).len(), 4);
    assert_eq!(doc.body, back.body);
    assert_eq!(doc.final_section, back.final_section);
    assert_eq!(
        *doc.styles, *back.styles,
        "the template's styles survive write -> read"
    );
    assert_eq!(*doc.numbering, *back.numbering);
    assert_eq!(*doc.core, *back.core);
    round_trip(&bytes);
}
