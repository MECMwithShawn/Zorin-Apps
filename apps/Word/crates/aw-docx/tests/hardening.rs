//! Regression tests from the independent review: id ranges, wrapper nesting after
//! edits, unclosed fields, dangling references, table-shaped content controls and
//! package consistency of everything the writer produces.

mod common;

use aw_model::*;
use common::feature_doc::feature_doc;
use common::*;

const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";

fn doc_with(blocks: Vec<Block>) -> Document {
    let mut d = base_doc();
    d.body = Story::from_blocks(blocks);
    d
}

/// A three-part package whose body is `body`.
fn body_package(body: &str) -> Vec<u8> {
    let entries = vec![
        (
            "[Content_Types].xml".to_owned(),
            br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#.to_vec(),
        ),
        (
            "_rels/.rels".to_owned(),
            br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.to_vec(),
        ),
        (
            "word/document.xml".to_owned(),
            format!(r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="{W}" xmlns:r="{R}" xmlns:wp="{WP}"><w:body>{body}</w:body></w:document>"#).into_bytes(),
        ),
    ];
    rezip(&entries)
}

fn document_xml(bytes: &[u8]) -> String {
    entry_text(&unzip(bytes), "word/document.xml")
}

/// The part of document.xml between `<w:body>` and the final `<w:sectPr>`.
fn body_xml(bytes: &[u8]) -> String {
    let x = document_xml(bytes);
    let start = x.find("<w:body>").map(|i| i + 8).unwrap_or(0);
    let end = x.rfind("<w:sectPr>").unwrap_or(x.len());
    x[start..end].to_owned()
}

fn attr_values(xml: &str, tag: &str, attr: &str) -> Vec<i64> {
    let mut out = Vec::new();
    let open = format!("<{tag} ");
    for (i, _) in xml.match_indices(&open) {
        let rest = &xml[i..];
        let end = rest.find('>').unwrap_or(rest.len());
        let t = &rest[..end];
        let key = format!(" {attr}=\"");
        if let Some(j) = t.find(&key) {
            let v = &t[j + key.len()..];
            let v = &v[..v.find('"').unwrap_or(v.len())];
            out.push(v.parse().expect("numeric id"));
        }
    }
    out
}

#[test]
fn out_of_range_ids_are_renumbered_without_overflow() {
    // Bookmark ids at the top of i64 (twice), revision ids likewise: the writer must
    // neither overflow nor write ids Word cannot store in 32 bits.
    let rev = |author: &str| Revision {
        kind: RevisionKind::Insert,
        id: Some(i64::MAX),
        author: Some(author.into()),
        date: None,
        is_move: false,
    };
    let p = PB::new()
        .marker(MarkerKind::BookmarkStart {
            id: i64::MAX,
            name: "a".into(),
        })
        .text("x", RunProps::default())
        .marker(MarkerKind::BookmarkEnd { id: i64::MAX })
        .marker(MarkerKind::BookmarkStart {
            id: i64::MAX,
            name: "b".into(),
        })
        .marker(MarkerKind::BookmarkEnd { id: i64::MAX })
        .in_rev(Some(rev("A")))
        .text("y", RunProps::default())
        .in_rev(Some(rev("B")))
        .text("z", RunProps::default())
        .build();
    let doc = doc_with(vec![Block::Paragraph(p)]);
    let out = aw_docx::write_docx(&doc).expect("write");
    let xml = document_xml(&out);
    let starts = attr_values(&xml, "w:bookmarkStart", "w:id");
    let ends = attr_values(&xml, "w:bookmarkEnd", "w:id");
    assert_eq!(starts.len(), 2);
    assert_ne!(starts[0], starts[1]);
    assert_eq!(starts, ends, "ends follow their starts");
    let revs = attr_values(&xml, "w:ins", "w:id");
    assert_eq!(revs.len(), 2);
    assert_ne!(revs[0], revs[1]);
    for id in starts.iter().chain(revs.iter()) {
        assert!((0..=i64::from(i32::MAX)).contains(id), "{id}");
    }
    check_package(&out).unwrap();
    round_trip(&out);
}

#[test]
fn verbatim_docpr_ids_stay_valid_unsigned_ints() {
    // Two verbatim drawings with the largest u64 as docPr id.
    let xml = r#"<w:drawing><wp:anchor><wp:docPr id="18446744073709551615" name="a"/></wp:anchor></w:drawing>"#;
    let o = InlineObject::Opaque {
        xml: op(xml, &[("w", W), ("wp", WP)], None),
        fallback_image: None,
        anchored: true,
        drawing: Default::default(),
    };
    let p = PB::new()
        .obj(o.clone(), RunProps::default())
        .obj(o, RunProps::default())
        .build();
    let out = aw_docx::write_docx(&doc_with(vec![Block::Paragraph(p)])).expect("write");
    let ids = attr_values(&document_xml(&out), "wp:docPr", "id");
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    for id in ids {
        assert!((1..=i64::from(u32::MAX)).contains(&id), "{id}");
    }
    check_package(&out).unwrap();
}

#[test]
fn a_wrapper_end_moved_into_a_cell_cannot_break_the_xml() {
    // A block content control; then its end mark is moved into a table cell, as a
    // cut-and-paste could do. The cell must not close the body-level control.
    let bytes = body_package(
        r#"<w:sdt><w:sdtPr><w:alias w:val="A"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>one</w:t></w:r></w:p><w:p><w:r><w:t>two</w:t></w:r></w:p></w:sdtContent></w:sdt><w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="100"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/>"#,
    );
    let (mut d, _) = aw_docx::read_docx(&bytes).unwrap();
    let mut blocks: Vec<Block> = d.body.blocks.iter().map(|b| (**b).clone()).collect();
    let end = {
        let Block::Paragraph(p) = &mut blocks[1] else {
            panic!("paragraph expected")
        };
        let i = p
            .markers
            .iter()
            .position(|m| {
                matches!(&m.kind, MarkerKind::Opaque(o)
                    if o.after.as_deref() == Some(aw_docx::conv::WRAP_BLOCK_END))
            })
            .expect("block wrapper end");
        p.markers.remove(i)
    };
    let Block::Table(t) = &mut blocks[2] else {
        panic!("table expected")
    };
    let Block::Paragraph(cp) = &mut t.rows[0].cells[0].blocks[0] else {
        panic!("cell paragraph expected")
    };
    cp.markers.push(Marker { offset: 0, ..end });
    d.body = Story::from_blocks(blocks);
    let out = aw_docx::write_docx(&d).unwrap();
    let (back, _) = aw_docx::read_docx(&out).expect("written document must be well-formed");
    check_package(&out).unwrap();
    assert_eq!(back.plain_text(), "one\ntwo\ncell\n\n");
    // The control is closed at the end of its own block list instead.
    let body = body_xml(&out);
    assert!(body.starts_with("<w:sdt>"), "{body}");
    assert!(body.ends_with("</w:sdtContent></w:sdt>"), "{body}");
}

#[test]
fn an_unclosed_field_does_not_swallow_the_rest_of_the_story() {
    let bytes = body_package(
        r#"<w:p><w:r><w:t>before</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> PAGE </w:instrText></w:r></w:p><w:p><w:r><w:t>after one</w:t></w:r></w:p><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> REF x </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>result</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t xml:space="preserve"> after two</w:t></w:r></w:p>"#,
    );
    let (d, report) = aw_docx::read_docx(&bytes).unwrap();
    assert_eq!(d.plain_text(), "before\nafter one\nresult after two\n");
    assert!(
        report.warnings.iter().any(|w| w.contains("not closed")),
        "{:?}",
        report.warnings
    );
    // The closed REF field is still a field.
    let ps = top_paragraphs(&d);
    assert!(
        ps[2]
            .markers
            .iter()
            .any(|m| matches!(&m.kind, MarkerKind::FieldBegin { instr, .. } if instr == " REF x "))
    );
    let (back, _) = round_trip(&aw_docx::write_docx(&d).unwrap());
    assert_eq!(back.plain_text(), d.plain_text());
    // Well-formed documents are unaffected.
    let (fx, report) = aw_docx::read_docx(&fixture("minimal-sample.docx")).unwrap();
    assert!(!report.warnings.iter().any(|w| w.contains("not closed")));
    assert!(fx.plain_text().contains("Axentra Word sample"));
}

#[test]
fn unresolvable_header_references_are_dropped() {
    // A header reference whose relationship does not exist, and one whose
    // relationship points at a missing part.
    let mut entries = unzip(&fixture("minimal-sample.docx"));
    let xml = entry_text(&entries, "word/document.xml");
    let xml = xml.replacen(
        "<w:sectPr>",
        r#"<w:sectPr><w:headerReference w:type="first" r:id="rIdNope"/><w:footerReference w:type="even" r:id="rIdGone"/>"#,
        1,
    );
    set_entry(&mut entries, "word/document.xml", xml.into_bytes());
    let rels = entry_text(&entries, "word/_rels/document.xml.rels").replacen(
        "</Relationships>",
        r#"<Relationship Id="rIdGone" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer" Target="footer9.xml"/></Relationships>"#,
        1,
    );
    set_entry(
        &mut entries,
        "word/_rels/document.xml.rels",
        rels.into_bytes(),
    );
    let (d, _) = aw_docx::read_docx(&rezip(&entries)).unwrap();
    assert!(
        d.final_section
            .headers
            .iter()
            .all(|r| r.kind == HdrFtrKind::Default)
    );
    assert!(
        d.final_section
            .footers
            .iter()
            .all(|r| r.kind == HdrFtrKind::Default)
    );
    let out = aw_docx::write_docx(&d).unwrap();
    let x = document_xml(&out);
    assert!(!x.contains("rIdNope") && !x.contains("rIdGone"), "{x}");
    check_package(&out).unwrap();
}

#[test]
fn relationships_used_by_kept_property_children_survive() {
    // `w:printerSettings` in a sectPr references a printer-settings part through a
    // relationship of a type the writer regenerates (here: an image relationship, to
    // force the case); it must stay.
    let mut entries = unzip(&fixture("minimal-sample.docx"));
    let xml = entry_text(&entries, "word/document.xml").replacen(
        "</w:sectPr></w:body>",
        r#"<w:printerSettings r:id="rIdPs"/></w:sectPr></w:body>"#,
        1,
    );
    set_entry(&mut entries, "word/document.xml", xml.into_bytes());
    let rels = entry_text(&entries, "word/_rels/document.xml.rels").replacen(
        "</Relationships>",
        r#"<Relationship Id="rIdPs" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/printer.bin"/></Relationships>"#,
        1,
    );
    set_entry(
        &mut entries,
        "word/_rels/document.xml.rels",
        rels.into_bytes(),
    );
    entries.push(("word/media/printer.bin".to_owned(), vec![1, 2, 3]));
    let ct = entry_text(&entries, "[Content_Types].xml").replacen(
        "<Default Extension=\"xml\"",
        "<Default Extension=\"bin\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.printerSettings\"/><Default Extension=\"xml\"",
        1,
    );
    set_entry(&mut entries, "[Content_Types].xml", ct.into_bytes());
    let (_, out) = round_trip(&rezip(&entries));
    let x = document_xml(&out);
    assert!(x.contains(r#"<w:printerSettings r:id="rIdPs"/>"#), "{x}");
    assert_eq!(entry(&unzip(&out), "word/media/printer.bin"), &[1, 2, 3]);
}

#[test]
fn a_missing_body_reads_as_one_empty_paragraph() {
    let entries = unzip(&body_package(""));
    let mut e = entries.clone();
    set_entry(
        &mut e,
        "word/document.xml",
        format!(r#"<w:document xmlns:w="{W}"/>"#).into_bytes(),
    );
    let (d, _) = aw_docx::read_docx(&rezip(&e)).unwrap();
    assert_eq!(d.body.blocks.len(), 1);
    assert!(d.body.blocks[0].as_paragraph().is_some());
    round_trip(&aw_docx::write_docx(&d).unwrap());
}

#[test]
fn tables_without_rows_are_not_written_and_short_grids_grow() {
    let empty = Table {
        props: TableProps::default(),
        grid: vec![],
        rows: vec![],
    };
    let row = Row {
        props: RowProps::default(),
        cells: vec![Cell::empty(), Cell::empty(), Cell::empty()],
        extra: vec![],
        attrs: vec![],
    };
    let short = Table {
        props: TableProps::default(),
        grid: vec![3000],
        rows: vec![row],
    };
    let doc = doc_with(vec![
        Block::Table(empty),
        Block::Paragraph(plain("x")),
        Block::Table(short),
    ]);
    let out = aw_docx::write_docx(&doc).unwrap();
    let body = body_xml(&out);
    assert_eq!(body.matches("<w:tbl>").count(), 1, "{body}");
    assert_eq!(
        body.matches("<w:gridCol w:w=\"3000\"/>").count(),
        3,
        "{body}"
    );
    check_package(&out).unwrap();
    let (back, _) = round_trip(&out);
    let t = back.body.blocks[1].as_table().expect("table");
    assert_eq!(t.grid, vec![3000, 3000, 3000]);
    // Absurd spans cannot blow up the derived grid.
    let mut wide = Cell::empty();
    wide.props.grid_span = Some(u16::MAX);
    let huge = Table {
        props: TableProps::default(),
        grid: vec![],
        rows: vec![Row {
            props: RowProps::default(),
            cells: vec![wide; 50],
            extra: vec![],
            attrs: vec![],
        }],
    };
    let out = aw_docx::write_docx(&doc_with(vec![Block::Table(huge)])).unwrap();
    assert!(body_xml(&out).matches("<w:gridCol").count() <= 1024);
}

const TBL: &str =
    r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>"#;

#[test]
fn table_shaped_content_controls_keep_their_properties() {
    let body = format!(
        concat!(
            // A control around a table only.
            r#"<w:sdt><w:sdtPr><w:alias w:val="OnlyTable"/><w:id w:val="1"/></w:sdtPr><w:sdtContent>{tbl}<w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl></w:sdtContent></w:sdt>"#,
            // A control starting with a table and ending with a paragraph.
            r#"<w:sdt><w:sdtPr><w:alias w:val="TableFirst"/><w:id w:val="2"/></w:sdtPr><w:sdtContent>{tbl}<w:tr><w:tc><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl><w:p><w:r><w:t>b</w:t></w:r></w:p></w:sdtContent></w:sdt>"#,
            // A table with a repeating-section control around two rows, a plain row,
            // and a control around one cell; custom XML around a row.
            r#"{tbl}<w:sdt><w:sdtPr><w:alias w:val="Rows"/><w:id w:val="3"/></w:sdtPr><w:sdtContent><w:tr><w:tc><w:p><w:r><w:t>r1</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>r2</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr></w:sdtContent></w:sdt>"#,
            r#"<w:tr><w:tc><w:p/></w:tc><w:sdt><w:sdtPr><w:alias w:val="Cell"/><w:id w:val="4"/></w:sdtPr><w:sdtContent><w:tc><w:p><w:r><w:t>c</w:t></w:r></w:p></w:tc></w:sdtContent></w:sdt></w:tr>"#,
            r#"<w:customXml w:element="item"><w:tr><w:tc><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr></w:customXml></w:tbl><w:p/>"#,
        ),
        tbl = TBL
    );
    // (A package without settings.xml gains Word's default settings on its first
    // save, so the round trip starts from a written copy.)
    let (first, _) = aw_docx::read_docx(&body_package(&body)).unwrap();
    let (d, out) = round_trip(&aw_docx::write_docx(&first).unwrap());
    assert_eq!(d.plain_text(), "a\t\n\t\nb\nr1\t\nr2\t\n\tc\n\t\n\n");
    let x = body_xml(&out);
    let expect_in_order = [
        r#"<w:sdt><w:sdtPr><w:alias w:val="OnlyTable"/><w:id w:val="1"/></w:sdtPr><w:sdtContent><w:tbl>"#,
        "</w:tbl></w:sdtContent></w:sdt>",
        r#"<w:sdt><w:sdtPr><w:alias w:val="TableFirst"/><w:id w:val="2"/></w:sdtPr><w:sdtContent><w:tbl>"#,
        r#"<w:t>b</w:t></w:r></w:p></w:sdtContent></w:sdt>"#,
        r#"<w:sdt><w:sdtPr><w:alias w:val="Rows"/><w:id w:val="3"/></w:sdtPr><w:sdtContent><w:tr>"#,
        r#"<w:t>r2</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr></w:sdtContent></w:sdt><w:tr>"#,
        r#"<w:sdt><w:sdtPr><w:alias w:val="Cell"/><w:id w:val="4"/></w:sdtPr><w:sdtContent><w:tc>"#,
        r#"<w:t>c</w:t></w:r></w:p></w:tc></w:sdtContent></w:sdt></w:tr>"#,
        r#"<w:customXml w:element="item"><w:tr>"#,
        "</w:tr></w:customXml></w:tbl>",
    ];
    let mut at = 0;
    for e in expect_in_order {
        match x[at..].find(e) {
            Some(i) => at += i + e.len(),
            None => panic!("missing (in order) {e}\nin {x}"),
        }
    }
    // The marks never leak into the property containers.
    assert!(
        !x.contains("<w:tcPr><w:sdt") && !x.contains("<w:tblPr><w:sdt"),
        "{x}"
    );
}

#[test]
fn everything_the_writer_produces_is_a_consistent_package() {
    let mut docs: Vec<Vec<u8>> = vec![
        aw_docx::write_docx(&feature_doc()).unwrap(),
        aw_docx::write_docx(&base_doc()).unwrap(),
        aw_docx::write_docx(&aw_docx::import_plain_text("a\tb\nc")).unwrap(),
    ];
    for f in FIXTURES {
        let (d, _) = aw_docx::read_docx(&fixture(f)).unwrap();
        docs.push(aw_docx::write_docx(&d).unwrap());
    }
    for (i, bytes) in docs.iter().enumerate() {
        if let Err(e) = check_package(bytes) {
            panic!("document {i}: {e}");
        }
    }
}

#[test]
fn repeated_attributes_from_edits_stay_well_formed() {
    // Attribute lists edited by other code may repeat a key; the part must still be
    // well-formed (the first value wins).
    let p = PB::new()
        .attrs(&[("w14:paraId", "00000001"), ("w14:paraId", "00000002")])
        .in_link(Some(Hyperlink {
            anchor: Some("top".into()),
            extra_attrs: vec![
                ("w:anchor".into(), "other".into()),
                ("w:tgtFrame".into(), "_blank".into()),
                ("w:tgtFrame".into(), "_top".into()),
            ],
            ..Hyperlink::default()
        }))
        .text("link", RunProps::default())
        .build();
    let table = Table {
        props: TableProps {
            look: Some(vec![
                ("w:val".into(), "04A0".into()),
                ("w:val".into(), "0000".into()),
            ]),
            ..TableProps::default()
        },
        grid: vec![2000],
        rows: vec![Row {
            props: RowProps::default(),
            cells: vec![Cell::empty()],
            extra: vec![],
            attrs: vec![
                ("w14:paraId".into(), "00000003".into()),
                ("w:rsidR".into(), "00AA".into()),
                ("w:rsidR".into(), "00BB".into()),
            ],
        }],
    };
    let doc = doc_with(vec![Block::Paragraph(p), Block::Table(table)]);
    let out = aw_docx::write_docx(&doc).unwrap();
    check_package(&out).unwrap();
    let (back, _) = round_trip(&out);
    let p = top_paragraphs(&back)[0];
    assert_eq!(
        p.attrs,
        vec![("w14:paraId".to_owned(), "00000001".to_owned())]
    );
    let link = p.spans[0].link.as_deref().expect("link");
    assert_eq!(link.anchor.as_deref(), Some("top"));
    assert_eq!(
        link.extra_attrs,
        vec![("w:tgtFrame".to_owned(), "_blank".to_owned())]
    );
}

#[test]
fn a_picture_relationship_used_twice_in_one_drawing_is_kept() {
    // The picture's blip and an image-layer extension refer to the same relationship.
    // The writer gives the picture a relationship of its own; the extension's
    // reference must still resolve.
    let mut entries = unzip(&fixture("minimal-sample.docx"));
    let xml = entry_text(&entries, "word/document.xml").replacen(
        r#"<a:blip r:embed="rId7"/>"#,
        r#"<a:blip r:embed="rId7"><a:extLst><a:ext uri="{BEBA8EAE-BF5A-486C-A8C5-ECC9F3942E4B}"><a14:imgProps xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main"><a14:imgLayer r:embed="rId7"/></a14:imgProps></a:ext></a:extLst></a:blip>"#,
        1,
    );
    set_entry(&mut entries, "word/document.xml", xml.into_bytes());
    let (d, out) = round_trip(&rezip(&entries));
    let img = all_paragraphs(&d)
        .iter()
        .flat_map(|p| p.objects.iter())
        .find_map(|o| match o {
            InlineObject::Image(i) => Some(i.clone()),
            _ => None,
        })
        .expect("picture");
    assert!(
        img.original.is_some(),
        "a picture with an extension is kept"
    );
    let x = document_xml(&out);
    assert!(x.contains(r#"<a14:imgLayer r:embed="rId7"/>"#), "{x}");
    check_package(&out).unwrap();
    // Both references share one media part (no duplicate copy of the bytes).
    let media: Vec<String> = unzip(&out)
        .into_iter()
        .map(|(n, _)| n)
        .filter(|n| n.starts_with("word/media/"))
        .collect();
    assert_eq!(media, vec!["word/media/image1.png".to_owned()]);
}

#[test]
fn field_runs_do_not_repeat_verbatim_run_properties() {
    // A PAGE field whose result run carries a tracked formatting change: its revision
    // id must appear once, not on every run of the field.
    let mut entries = unzip(&fixture("minimal-sample.docx"));
    let footer = entry_text(&entries, "word/footer1.xml").replacen(
        r#"<w:rPr><w:noProof/></w:rPr><w:t>1</w:t>"#,
        r#"<w:rPr><w:noProof/><w:rPrChange w:id="77" w:author="A"><w:rPr/></w:rPrChange></w:rPr><w:t>1</w:t>"#,
        1,
    );
    set_entry(&mut entries, "word/footer1.xml", footer.into_bytes());
    let (d, out) = round_trip(&rezip(&entries));
    let f = entry_text(&unzip(&out), "word/footer1.xml");
    assert_eq!(f.matches(r#"w:rPrChange w:id="77""#).count(), 1, "{f}");
    // The field is still a PAGE field object with its cached result.
    let fp = d
        .headers_footers
        .iter()
        .find(|h| h.kind == HfType::Footer)
        .unwrap();
    let p = fp.story.blocks[0].as_paragraph().unwrap();
    assert!(p.objects.iter().any(|o| matches!(
        o,
        InlineObject::Field { kind: FieldKind::Page, cached, .. } if cached == "1"
    )));
}

#[test]
fn range_markup_between_rows_and_cells_is_kept() {
    let body = format!(
        concat!(
            "{tbl}",
            r#"<w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr>"#,
            r#"<w:moveFromRangeStart w:id="5" w:author="A" w:name="move1"/>"#,
            r#"<w:tr><w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc>"#,
            r#"<w:customXmlInsRangeStart w:id="6" w:author="A"/><w:tc><w:p/></w:tc></w:tr>"#,
            r#"</w:tbl><w:p><w:moveFromRangeEnd w:id="5"/><w:customXmlInsRangeEnd w:id="6"/></w:p>"#,
        ),
        tbl = TBL
    );
    let (first, _) = aw_docx::read_docx(&body_package(&body)).unwrap();
    let (_, out) = round_trip(&aw_docx::write_docx(&first).unwrap());
    let x = body_xml(&out);
    for frag in [
        r#"<w:moveFromRangeStart w:id="5" w:author="A" w:name="move1"/>"#,
        r#"<w:customXmlInsRangeStart w:id="6" w:author="A"/>"#,
        r#"<w:moveFromRangeEnd w:id="5"/>"#,
    ] {
        assert!(x.contains(frag), "{frag} missing in {x}");
    }
}

#[test]
fn tracked_grid_changes_are_kept() {
    let body = r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="2000"/><w:tblGridChange w:id="8"><w:tblGrid><w:gridCol w:w="2500"/><w:gridCol w:w="2500"/></w:tblGrid></w:tblGridChange></w:tblGrid><w:tr><w:tc><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl><w:p/>"#;
    let (first, report) = aw_docx::read_docx(&body_package(body)).unwrap();
    assert!(report.has_tracked_changes);
    let t = first.body.blocks[0].as_table().expect("table");
    assert_eq!(t.grid, vec![3000, 2000]);
    let (_, out) = round_trip(&aw_docx::write_docx(&first).unwrap());
    assert!(
        body_xml(&out).contains(
            r#"<w:gridCol w:w="2000"/><w:tblGridChange w:id="8"><w:tblGrid><w:gridCol w:w="2500"/>"#
        ),
        "{}",
        body_xml(&out)
    );
}
