//! Lossless handling of content the model does not interpret: unknown elements and
//! attributes, passthrough parts, tracked changes, complex fields, wrappers that are
//! read through, mc:AlternateContent and anchored drawings.

mod common;

use aw_model::*;
use common::*;

/// The compact fixture with `document.xml` edited by `f`.
fn edited_fixture(f: impl FnOnce(String) -> String) -> Vec<u8> {
    let mut entries = unzip(&fixture("minimal-sample.docx"));
    let xml = entry_text(&entries, "word/document.xml");
    let new = f(xml);
    set_entry(&mut entries, "word/document.xml", new.into_bytes());
    rezip(&entries)
}

fn replace_once(s: &str, from: &str, to: &str) -> String {
    assert!(s.contains(from), "fixture text not found: {from}");
    s.replacen(from, to, 1)
}

const ZZ: &str = "urn:axentra:zz";

#[test]
fn unknown_elements_and_attributes_survive_byte_identical() {
    let block = r#"<x:block xmlns:x="urn:axentra:test" x:attr="1"><x:child>text &amp; more</x:child></x:block>"#;
    let inline =
        r#"<x:inline xmlns:x="urn:axentra:test" x:k="v"><w:r><w:t>inside</w:t></w:r></x:inline>"#;
    let run_child = r#"<zz:runThing zz:n="2"/>"#;
    let ppr_child = r#"<zz:paraProp zz:a="b"/>"#;
    let rpr_child = r#"<zz:runProp>1</zz:runProp>"#;
    let sect_child = r#"<zz:sect/>"#;
    let tbl_child = r#"<zz:tbl zz:w="3"/>"#;
    let tc_child = r#"<zz:cell/>"#;
    let marker = r#"<zz:zeroWidth zz:id="9"/>"#;
    let bytes = edited_fixture(|x| {
        let x = replace_once(&x, "xmlns:wps=", &format!("xmlns:zz=\"{ZZ}\" xmlns:wps="));
        let x = replace_once(&x, "<w:body>", &format!("<w:body>{block}"));
        let x = replace_once(
            &x,
            "<w:t>Axentra Word sample</w:t></w:r>",
            &format!("<w:t>Axentra Word sample</w:t></w:r>{inline}{marker}"),
        );
        let x = replace_once(
            &x,
            "<w:pPr><w:pStyle w:val=\"Title\"/></w:pPr>",
            &format!("<w:pPr><w:pStyle w:val=\"Title\"/>{ppr_child}</w:pPr>"),
        );
        let x = replace_once(
            &x,
            "<w:rPr><w:b/><w:bCs/></w:rPr><w:t>bold</w:t>",
            &format!("<w:rPr><w:b/>{rpr_child}<w:bCs/></w:rPr><w:t>bold</w:t>{run_child}"),
        );
        let x = replace_once(
            &x,
            "<w:docGrid w:linePitch=\"360\"/></w:sectPr>",
            &format!("<w:docGrid w:linePitch=\"360\"/>{sect_child}</w:sectPr>"),
        );
        let x = replace_once(
            &x,
            "<w:tblStyle w:val=\"TableGrid\"/>",
            &format!("<w:tblStyle w:val=\"TableGrid\"/>{tbl_child}"),
        );
        let x = replace_once(
            &x,
            "<w:vAlign w:val=\"center\"/></w:tcPr>",
            &format!("<w:vAlign w:val=\"center\"/>{tc_child}</w:tcPr>"),
        );
        replace_once(
            &x,
            "<w:p><w:pPr><w:pStyle w:val=\"Heading2\"/>",
            "<w:p zz:custom=\"q\"><w:pPr><w:pStyle w:val=\"Heading2\"/>",
        )
    });
    let (doc, report) = aw_docx::read_docx(&bytes).expect("read");
    assert!(report.has_unsupported_objects);
    // Block level.
    match &*doc.body.blocks[0] {
        Block::Opaque(op) => {
            assert_eq!(op.xml, block);
            assert!(op.ns.is_empty(), "the block declares its own namespace");
        }
        other => panic!("expected an opaque block, got {other:?}"),
    }
    // Inline (paragraph level, visible content) and zero-width marker.
    let title = doc.body.blocks[1].as_paragraph().unwrap();
    assert_eq!(title.text, "Axentra Word sample\u{FFFC}");
    match &title.objects[0] {
        InlineObject::Opaque { xml, .. } => {
            assert_eq!(xml.xml, inline);
            assert_eq!(xml.after.as_deref(), Some(aw_docx::conv::PARA_LEVEL));
        }
        other => panic!("{other:?}"),
    }
    let m = title.markers.iter().find_map(|m| match &m.kind {
        MarkerKind::Opaque(op) => Some(op),
        _ => None,
    });
    assert_eq!(m.unwrap().xml, marker);
    assert_eq!(
        m.unwrap().ns,
        vec![("zz".to_owned(), ZZ.to_owned())],
        "namespace declared on the root is captured"
    );
    // Property level.
    assert_eq!(title.props.extra[0].xml, ppr_child);
    assert_eq!(title.props.extra[0].after.as_deref(), Some("w:pStyle"));
    let fmt = doc.body.blocks[3].as_paragraph().unwrap();
    let bold = &fmt.spans[fmt
        .span_index_at(fmt.text.find("bold").unwrap() as u32)
        .unwrap()]
    .props;
    assert_eq!(bold.extra[0].xml, rpr_child);
    assert_eq!(bold.extra[0].after.as_deref(), Some("w:b"));
    assert!(
        fmt.objects
            .iter()
            .any(|o| matches!(o, InlineObject::Opaque { xml, .. } if xml.xml == run_child))
    );
    assert_eq!(doc.final_section.extra.last().unwrap().xml, sect_child);
    let t = doc.body.blocks.iter().find_map(|b| b.as_table()).unwrap();
    assert_eq!(t.props.extra[0].xml, tbl_child);
    assert_eq!(t.rows[0].cells[0].props.extra[0].xml, tc_child);
    let h2 = top_paragraphs(&doc)
        .into_iter()
        .find(|p| p.props.style.as_deref() == Some("Heading2"))
        .unwrap();
    assert!(h2.attrs.contains(&("zz:custom".to_owned(), "q".to_owned())));

    let out = aw_docx::write_docx(&doc).unwrap();
    let xml = entry_text(&unzip(&out), "word/document.xml");
    for frag in [
        block, inline, run_child, ppr_child, rpr_child, sect_child, tbl_child, tc_child, marker,
    ] {
        assert!(xml.contains(frag), "fragment not written verbatim: {frag}");
    }
    assert!(
        xml.contains(&format!("xmlns:zz=\"{ZZ}\"")),
        "the root declares namespaces used by kept fragments"
    );
    // Order inside schema-ordered containers is kept.
    assert!(xml.contains(&format!(
        "<w:pPr><w:pStyle w:val=\"Title\"/>{ppr_child}</w:pPr>"
    )));
    assert!(xml.contains(&format!("<w:rPr><w:b/>{rpr_child}<w:bCs/></w:rPr>")));
    assert!(xml.contains(&format!(
        "<w:docGrid w:linePitch=\"360\"/>{sect_child}</w:sectPr>"
    )));
    round_trip(&bytes);
}

#[test]
fn ignorable_namespaces_of_kept_fragments_stay_ignorable() {
    let bytes = edited_fixture(|x| {
        let x = replace_once(&x, "xmlns:wps=", "xmlns:zz=\"urn:axentra:zz\" xmlns:wps=");
        let x = replace_once(&x, "w16du wp14\"", "w16du wp14 zz\"");
        replace_once(
            &x,
            "<w:pPr><w:pStyle w:val=\"Title\"/></w:pPr>",
            "<w:pPr><w:pStyle w:val=\"Title\"/><zz:x/></w:pPr>",
        )
    });
    let (doc, _) = aw_docx::read_docx(&bytes).unwrap();
    let out = aw_docx::write_docx(&doc).unwrap();
    let xml = entry_text(&unzip(&out), "word/document.xml");
    assert!(
        xml.contains("w16du wp14 zz\""),
        "zz is still listed in mc:Ignorable"
    );
    round_trip(&bytes);
}

#[test]
fn passthrough_parts_and_relationships_survive() {
    let comments = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:comment w:id="0" w:author="A" w:initials="A"><w:p><w:r><w:t>A comment</w:t></w:r></w:p></w:comment></w:comments>"#;
    let item = b"<root><value>42</value></root>";
    let item_props = br#"<?xml version="1.0" encoding="UTF-8" standalone="no"?><ds:datastoreItem ds:itemID="{11111111-2222-3333-4444-555555555555}" xmlns:ds="http://schemas.openxmlformats.org/officeDocument/2006/customXml"/>"#;
    let item_rels = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXmlProps" Target="itemProps1.xml"/></Relationships>"#;
    let custom = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"><property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="Project"><vt:lpwstr>Axentra</vt:lpwstr></property></Properties>"#;
    let mut entries = unzip(&fixture("minimal-sample.docx"));
    set_entry(&mut entries, "word/comments.xml", comments.to_vec());
    set_entry(&mut entries, "customXml/item1.xml", item.to_vec());
    set_entry(
        &mut entries,
        "customXml/itemProps1.xml",
        item_props.to_vec(),
    );
    set_entry(
        &mut entries,
        "customXml/_rels/item1.xml.rels",
        item_rels.to_vec(),
    );
    set_entry(&mut entries, "docProps/custom.xml", custom.to_vec());
    let rels = entry_text(&entries, "word/_rels/document.xml.rels").replace(
        "</Relationships>",
        r#"<Relationship Id="rId99" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="comments.xml"/><Relationship Id="rId98" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml" Target="../customXml/item1.xml"/></Relationships>"#,
    );
    set_entry(
        &mut entries,
        "word/_rels/document.xml.rels",
        rels.into_bytes(),
    );
    let pkg_rels = entry_text(&entries, "_rels/.rels").replace(
        "</Relationships>",
        r#"<Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties" Target="docProps/custom.xml"/></Relationships>"#,
    );
    set_entry(&mut entries, "_rels/.rels", pkg_rels.into_bytes());
    let ct = entry_text(&entries, "[Content_Types].xml").replace(
        "</Types>",
        r#"<Override PartName="/word/comments.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"/><Override PartName="/customXml/itemProps1.xml" ContentType="application/vnd.openxmlformats-officedocument.customXmlProperties+xml"/><Override PartName="/docProps/custom.xml" ContentType="application/vnd.openxmlformats-officedocument.custom-properties+xml"/></Types>"#,
    );
    set_entry(&mut entries, "[Content_Types].xml", ct.into_bytes());
    let bytes = rezip(&entries);

    let (doc, report) = aw_docx::read_docx(&bytes).unwrap();
    assert!(report.has_comments, "a comments part is reported");
    let names: Vec<&str> = doc.package.parts.iter().map(|p| p.name.as_str()).collect();
    for n in [
        "word/comments.xml",
        "customXml/item1.xml",
        "customXml/itemProps1.xml",
        "docProps/custom.xml",
    ] {
        assert!(names.contains(&n), "{n} not kept: {names:?}");
    }
    assert!(
        doc.package
            .doc_rels
            .iter()
            .any(|r| r.id == "rId99" && r.target == "comments.xml")
    );
    assert!(
        doc.package
            .doc_rels
            .iter()
            .any(|r| r.id == "rId98" && r.target == "../customXml/item1.xml")
    );
    assert!(doc.package.part_rels.contains_key("customXml/item1.xml"));

    let out = aw_docx::write_docx(&doc).unwrap();
    let written = unzip(&out);
    assert_eq!(entry(&written, "word/comments.xml"), comments);
    assert_eq!(entry(&written, "customXml/item1.xml"), item);
    assert_eq!(entry(&written, "customXml/itemProps1.xml"), item_props);
    assert_eq!(entry(&written, "customXml/_rels/item1.xml.rels"), item_rels);
    assert_eq!(entry(&written, "docProps/custom.xml"), custom);
    let doc_rels = entry_text(&written, "word/_rels/document.xml.rels");
    assert!(doc_rels.contains(r#"<Relationship Id="rId99" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="comments.xml"/>"#));
    assert!(doc_rels.contains(r#"Id="rId98""#));
    let pkg = entry_text(&written, "_rels/.rels");
    assert!(pkg.contains(r#"Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties""#));
    let ct = entry_text(&written, "[Content_Types].xml");
    assert!(ct.contains(r#"<Override PartName="/word/comments.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"/>"#));
    assert!(ct.contains(r#"PartName="/docProps/custom.xml""#));
    round_trip(&bytes);
}

#[test]
fn tracked_changes_survive() {
    let bytes = edited_fixture(|x| {
        let x = replace_once(
            &x,
            "<w:p><w:pPr><w:pStyle w:val=\"Heading2\"/></w:pPr><w:r><w:t>Page two</w:t></w:r></w:p>",
            concat!(
                r#"<w:p><w:pPr><w:pStyle w:val="Heading2"/><w:rPr><w:ins w:id="20" w:author="B" w:date="2026-10-21T01:00:00Z"/></w:rPr>"#,
                r#"<w:pPrChange w:id="21" w:author="B"><w:pPr/></w:pPrChange></w:pPr>"#,
                r#"<w:moveFromRangeStart w:id="22" w:name="move1"/><w:moveFrom w:id="23" w:author="B"><w:r><w:t xml:space="preserve">Moved </w:t></w:r></w:moveFrom><w:moveFromRangeEnd w:id="22"/>"#,
                r#"<w:r><w:rPr><w:b/><w:rPrChange w:id="24" w:author="B"><w:rPr/></w:rPrChange></w:rPr><w:t>Page two</w:t></w:r>"#,
                r#"<w:moveTo w:id="25" w:author="B"><w:r><w:t xml:space="preserve"> moved</w:t></w:r></w:moveTo></w:p>"#
            ),
        );
        replace_once(
            &x,
            "<w:tr>",
            r#"<w:tr><w:trPr><w:ins w:id="26" w:author="B"/></w:trPr>"#,
        )
    });
    let (doc, report) = aw_docx::read_docx(&bytes).unwrap();
    assert!(report.has_tracked_changes);
    let p = top_paragraphs(&doc)
        .into_iter()
        .find(|p| p.props.style.as_deref() == Some("Heading2"))
        .unwrap();
    assert_eq!(p.text, "Moved Page two moved");
    let r = |s: &str| {
        p.spans[p.span_index_at(p.text.find(s).unwrap() as u32).unwrap()]
            .rev
            .clone()
    };
    let from = r("Moved").unwrap();
    assert_eq!(
        (from.kind, from.is_move, from.id),
        (RevisionKind::Delete, true, Some(23))
    );
    let to = r(" moved").unwrap();
    assert_eq!(
        (to.kind, to.is_move, to.id),
        (RevisionKind::Insert, true, Some(25))
    );
    assert!(r("Page").is_none());
    assert_eq!(p.mark_rev.as_ref().unwrap().id, Some(20));
    assert!(
        p.props
            .extra
            .iter()
            .any(|e| e.xml.starts_with("<w:pPrChange"))
    );
    let bold = &p.spans[p
        .span_index_at(p.text.find("Page").unwrap() as u32)
        .unwrap()]
    .props;
    assert!(bold.extra.iter().any(|e| e.xml.starts_with("<w:rPrChange")));
    let t = doc.body.blocks.iter().find_map(|b| b.as_table()).unwrap();
    assert!(t.rows[0].props.extra[0].xml.starts_with("<w:ins"));

    let out = aw_docx::write_docx(&doc).unwrap();
    let xml = entry_text(&unzip(&out), "word/document.xml");
    for needle in [
        r#"<w:moveFrom w:id="23" w:author="B"><w:r><w:delText xml:space="preserve">Moved </w:delText></w:r>"#,
        r#"<w:moveTo w:id="25" w:author="B">"#,
        r#"<w:rPrChange w:id="24" w:author="B"><w:rPr/></w:rPrChange>"#,
        r#"<w:rPr><w:ins w:id="20" w:author="B" w:date="2026-10-21T01:00:00Z"/></w:rPr><w:pPrChange"#,
        r#"<w:moveFromRangeStart w:id="22" w:name="move1"/>"#,
        r#"<w:trPr><w:ins w:id="26" w:author="B"/></w:trPr>"#,
        r#"<w:ins w:id="1" w:author="Axentra" w:date="2026-10-21T00:00:00Z"><w:r><w:t>inserted</w:t></w:r></w:ins>"#,
        r#"<w:del w:id="2" w:author="Axentra" w:date="2026-10-21T00:00:00Z"><w:r><w:delText xml:space="preserve"> deleted</w:delText></w:r></w:del>"#,
    ] {
        assert!(xml.contains(needle), "missing {needle}");
    }
    round_trip(&bytes);
}

#[test]
fn complex_fields_survive() {
    let toc = concat!(
        r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o "1-3" \h \z \u </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>"#,
        r#"<w:hyperlink w:anchor="_Ref1" w:history="1"><w:r><w:t>Heading one</w:t></w:r><w:r><w:tab/></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGEREF _Ref1 \h </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:hyperlink></w:p>"#,
        r#"<w:p><w:r><w:t>last line</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#,
        r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> IF </w:instrText></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> MERGEFIELD Gender </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>«Gender»</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:instrText xml:space="preserve"> = "F" "Ms" "Mr" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Mr</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#,
        r#"<w:p><w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="Check1"/><w:enabled/><w:checkBox><w:sizeAuto/><w:default w:val="0"/></w:checkBox></w:ffData></w:fldChar></w:r><w:r><w:instrText xml:space="preserve"> FORMCHECKBOX </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#,
        r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText>PAGE</w:instrText><w:fldChar w:fldCharType="separate"/><w:t>7</w:t><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t xml:space="preserve"> and </w:t></w:r><w:fldSimple w:instr=" AUTHOR "><w:r><w:t>Ada</w:t></w:r></w:fldSimple></w:p>"#,
    );
    let bytes = edited_fixture(|x| replace_once(&x, "<w:body>", &format!("<w:body>{toc}")));
    let (doc, _) = aw_docx::read_docx(&bytes).unwrap();
    let ps = top_paragraphs(&doc);
    // TOC: begin + separate in the first paragraph, end in the second; the PAGEREF inside
    // the result is its own field; result text is ordinary text.
    assert_eq!(ps[0].text, "Heading one\t1");
    let kinds: Vec<String> = ps[0]
        .markers
        .iter()
        .map(|m| match &m.kind {
            MarkerKind::FieldBegin { instr, .. } => {
                format!("B{}", instr.split_whitespace().next().unwrap_or(""))
            }
            MarkerKind::FieldSeparate => "S".into(),
            MarkerKind::FieldEnd => "E".into(),
            _ => "?".into(),
        })
        .collect();
    assert_eq!(kinds, vec!["BTOC", "S", "BPAGEREF", "S", "E"]);
    assert!(matches!(
        ps[1].markers.last().unwrap().kind,
        MarkerKind::FieldEnd
    ));
    // Nested field inside an instruction is encoded in the outer instruction.
    match &ps[2].markers[0].kind {
        MarkerKind::FieldBegin { instr, extra } => {
            assert_eq!(
                instr,
                " IF \u{1} MERGEFIELD Gender \u{2}«Gender»\u{3} = \"F\" \"Ms\" \"Mr\" "
            );
            assert!(extra.is_none());
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(ps[2].text, "Mr");
    // Form field: the begin fldChar with ffData is kept verbatim.
    match &ps[3].markers[0].kind {
        MarkerKind::FieldBegin { instr, extra } => {
            assert_eq!(instr.trim(), "FORMCHECKBOX");
            assert!(extra.as_ref().unwrap().xml.contains("<w:checkBox>"));
        }
        other => panic!("{other:?}"),
    }
    // PAGE in one run becomes an evaluated field object; AUTHOR keeps its result text.
    assert!(
        matches!(&ps[4].objects[0], InlineObject::Field { kind: FieldKind::Page, cached, .. } if cached == "7")
    );
    assert_eq!(ps[4].text, "\u{FFFC} and Ada");

    let out = aw_docx::write_docx(&doc).unwrap();
    let xml = entry_text(&unzip(&out), "word/document.xml");
    assert!(
        xml.contains(r#"<w:instrText xml:space="preserve"> TOC \o "1-3" \h \z \u </w:instrText>"#)
    );
    assert!(xml.contains(r#"<w:instrText xml:space="preserve"> MERGEFIELD Gender </w:instrText>"#));
    assert!(xml.contains("<w:ffData><w:name w:val=\"Check1\"/>"));
    round_trip(&bytes);
}

#[test]
fn wrappers_are_read_through_and_kept() {
    let content = concat!(
        r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/><w:docPartUnique/></w:docPartObj></w:sdtPr><w:sdtEndPr/><w:sdtContent>"#,
        r#"<w:p><w:r><w:t>Block one</w:t></w:r></w:p><w:p><w:r><w:t>Block two</w:t></w:r></w:p></w:sdtContent></w:sdt>"#,
        r#"<w:p><w:r><w:t xml:space="preserve">Hello </w:t></w:r><w:sdt><w:sdtPr><w:alias w:val="Name"/><w:tag w:val="name"/><w:id w:val="-1"/></w:sdtPr><w:sdtContent><w:r><w:t>Ada</w:t></w:r></w:sdtContent></w:sdt>"#,
        r#"<w:smartTag w:uri="urn:schemas-microsoft-com:office:smarttags" w:element="place"><w:smartTagPr><w:attr w:name="n" w:val="v"/></w:smartTagPr><w:r><w:t xml:space="preserve"> in Paris</w:t></w:r></w:smartTag>"#,
        r#"<w:customXml w:uri="urn:x" w:element="who"><w:r><w:t xml:space="preserve"> today</w:t></w:r></w:customXml></w:p>"#,
    );
    let bytes = edited_fixture(|x| replace_once(&x, "<w:body>", &format!("<w:body>{content}")));
    let (doc, _) = aw_docx::read_docx(&bytes).unwrap();
    let ps = top_paragraphs(&doc);
    assert_eq!(ps[0].text, "Block one");
    assert_eq!(ps[1].text, "Block two");
    assert_eq!(ps[2].text, "Hello Ada in Paris today");
    match &ps[0].markers[0].kind {
        MarkerKind::Opaque(op) => {
            assert_eq!(op.after.as_deref(), Some(aw_docx::conv::WRAP_BLOCK));
            assert!(op.xml.starts_with("<w:sdt><w:sdtPr><w:docPartObj>"));
            assert!(op.xml.ends_with("<w:sdtEndPr/></w:sdt>"));
        }
        other => panic!("{other:?}"),
    }
    let wraps = ps[2].markers.iter().filter(|m| matches!(&m.kind, MarkerKind::Opaque(o) if o.after.as_deref() == Some(aw_docx::conv::WRAP_INLINE))).count();
    assert_eq!(wraps, 3);

    let out = aw_docx::write_docx(&doc).unwrap();
    let xml = entry_text(&unzip(&out), "word/document.xml");
    assert!(xml.contains(r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/><w:docPartUnique/></w:docPartObj></w:sdtPr><w:sdtEndPr/><w:sdtContent><w:p>"#));
    assert!(xml.contains("</w:p></w:sdtContent></w:sdt>"));
    assert!(xml.contains(r#"<w:sdt><w:sdtPr><w:alias w:val="Name"/><w:tag w:val="name"/><w:id w:val="-1"/></w:sdtPr><w:sdtContent><w:r><w:t>Ada</w:t></w:r></w:sdtContent></w:sdt>"#));
    assert!(xml.contains(r#"<w:smartTag w:uri="urn:schemas-microsoft-com:office:smarttags" w:element="place"><w:smartTagPr><w:attr w:name="n" w:val="v"/></w:smartTagPr><w:r>"#));
    assert!(xml.contains(r#"<w:customXml w:uri="urn:x" w:element="who"><w:r>"#));
    round_trip(&bytes);
}

#[test]
fn alternate_content_and_anchored_drawings_are_opaque_with_fallback_pictures() {
    let alt = concat!(
        r#"<mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="251659264" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">"#,
        r#"<wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>"#,
        r#"<wp:extent cx="1828800" cy="914400"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapSquare wrapText="bothSides"/><wp:docPr id="1" name="Text Box 1"/><wp:cNvGraphicFramePr/>"#,
        r#"<a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice>"#,
        r#"<mc:Fallback><w:pict><v:shape style="position:absolute;width:144pt;height:72pt"><v:imagedata r:id="rId7" o:title=""/></v:shape></w:pict></mc:Fallback></mc:AlternateContent>"#,
    );
    let anchored = concat!(
        r#"<w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="2" behindDoc="1" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>"#,
        r#"<wp:positionH relativeFrom="page"><wp:align>center</wp:align></wp:positionH><wp:positionV relativeFrom="page"><wp:align>top</wp:align></wp:positionV><wp:extent cx="457200" cy="457200"/><wp:wrapNone/><wp:docPr id="1" name="Picture 9"/>"#,
        r#"<a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:nvPicPr><pic:cNvPr id="0" name="p"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId7"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="457200" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:anchor></w:drawing>"#,
    );
    let bytes = edited_fixture(|x| {
        replace_once(
            &x,
            "<w:t>Axentra Word sample</w:t></w:r>",
            &format!("<w:t>Axentra Word sample</w:t></w:r><w:r>{alt}</w:r><w:r>{anchored}</w:r>"),
        )
    });
    let (doc, report) = aw_docx::read_docx(&bytes).unwrap();
    // Both drawings are understood (an empty text box shape and a picture), so nothing
    // is reported as an object that can't be shown.
    assert!(!report.has_unsupported_objects);
    let title = top_paragraphs(&doc)[0];
    assert_eq!(title.objects.len(), 2);
    for o in &title.objects {
        let InlineObject::Opaque { drawing, .. } = o else {
            panic!("{o:?}");
        };
        assert!(drawing.get().is_some_and(|d| d.complete), "{o:?}");
    }
    match &title.objects[0] {
        InlineObject::Opaque {
            xml,
            fallback_image,
            anchored,
            ..
        } => {
            assert_eq!(xml.xml, alt);
            assert!(*anchored);
            let (img, cx, cy) = fallback_image.unwrap();
            assert_eq!((cx, cy), (1_828_800, 914_400));
            assert!(doc.images.get(img).unwrap().bytes.starts_with(b"\x89PNG"));
            assert!(xml.rel_ids.contains(&"rId7".to_owned()));
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        &title.objects[1],
        InlineObject::Opaque {
            anchored: true,
            fallback_image: Some(_),
            ..
        }
    ));
    assert!(
        doc.package.doc_rels.iter().any(|r| r.id == "rId7"),
        "relationships used by kept XML keep their ids"
    );

    let out = aw_docx::write_docx(&doc).unwrap();
    let entries = unzip(&out);
    let xml = entry_text(&entries, "word/document.xml");
    assert!(
        xml.contains(alt),
        "AlternateContent written verbatim (its docPr id 1 is the first use)"
    );
    let rels = entry_text(&entries, "word/_rels/document.xml.rels");
    assert!(rels.contains(r#"Id="rId7" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png""#));
    assert!(entries.iter().any(|(n, _)| n == "word/media/image1.png"));
    // docPr ids are unique: the anchored picture and the inline picture got new ids.
    let mut ids: Vec<&str> = xml
        .match_indices("<wp:docPr id=\"")
        .map(|(i, m)| &xml[i + m.len()..][..xml[i + m.len()..].find('"').unwrap()])
        .collect();
    let n = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), n, "duplicate docPr ids");
    assert!(
        !xml.contains(r#"<wp:docPr id="1" name="Picture 9"/>"#),
        "the second copy of id 1 was renumbered"
    );
    // The input had duplicate ids, so the written package (not the input) is the fixpoint.
    round_trip(&out);
}

#[test]
fn pictures_with_effects_keep_their_xml_and_follow_model_edits() {
    let drawing = concat!(
        r#"<w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0" wp14:anchorId="46569DD3" wp14:editId="16A2F8A4"><wp:extent cx="914400" cy="457200"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="77" name="Cropped" descr="old"/>"#,
        r#"<wp:cNvGraphicFramePr><a:graphicFrameLocks xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" noChangeAspect="1"/></wp:cNvGraphicFramePr><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">"#,
        r#"<pic:pic xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:nvPicPr><pic:cNvPr id="77" name="Cropped"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId7" cstate="print"><a:extLst><a:ext uri="{28A0092B-C50C-407E-A947-70E740481C1C}"><a14:useLocalDpi xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main" val="0"/></a:ext></a:extLst></a:blip><a:srcRect l="10000" r="10000"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>"#,
        r#"<pic:spPr><a:xfrm rot="5400000"><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#,
    );
    let bytes = edited_fixture(|x| {
        replace_once(
            &x,
            "<w:t>Axentra Word sample</w:t></w:r>",
            &format!("<w:t>Axentra Word sample</w:t></w:r><w:r>{drawing}</w:r>"),
        )
    });
    let (doc, _) = aw_docx::read_docx(&bytes).unwrap();
    let mut doc = doc;
    let img = match &top_paragraphs(&doc)[0].objects[0] {
        InlineObject::Image(i) => i.clone(),
        other => panic!("{other:?}"),
    };
    let original = img
        .original
        .clone()
        .expect("a cropped, rotated picture keeps its XML");
    assert!(original.xml.contains(r#"<a:srcRect l="10000" r="10000"/>"#));
    assert!(
        original.xml.contains(r#"r:embed="""#),
        "the image relationship is a placeholder"
    );
    round_trip(&bytes);

    // Resize and change the alt text in the model; the writer patches the kept XML.
    {
        let p = Arc::make_mut(&mut doc.body.blocks[0])
            .as_paragraph_mut()
            .unwrap();
        if let InlineObject::Image(i) = &mut p.objects[0] {
            i.cx = 1_828_800;
            i.cy = 914_400;
            i.descr = Some("new alt".into());
        }
    }
    let out = aw_docx::write_docx(&doc).unwrap();
    let xml = entry_text(&unzip(&out), "word/document.xml");
    assert!(xml.contains(r#"<wp:extent cx="1828800" cy="914400"/>"#));
    assert!(xml.contains(r#"<a:ext cx="1828800" cy="914400"/>"#));
    assert!(xml.contains(r#"descr="new alt""#));
    assert!(xml.contains(r#"<a:srcRect l="10000" r="10000"/>"#));
    assert!(xml.contains(r#"<a:xfrm rot="5400000">"#));
    assert!(
        !xml.contains(r#"r:embed="""#),
        "the placeholder is replaced by a real relationship id"
    );
    let (back, _) = aw_docx::read_docx(&out).unwrap();
    match &top_paragraphs(&back)[0].objects[0] {
        InlineObject::Image(i) => assert_eq!(
            (i.cx, i.cy, i.descr.as_deref()),
            (1_828_800, 914_400, Some("new alt"))
        ),
        other => panic!("{other:?}"),
    }
}

use std::sync::Arc;

#[test]
fn names_are_resolved_by_namespace_uri_not_prefix() {
    let ct = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/content/main.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="x1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="/content/main.xml"/></Relationships>"#;
    let main = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><document xmlns="{W}" xmlns:ns0="{W}"><body><p><ns0:pPr><ns0:jc ns0:val="center"/></ns0:pPr><r><rPr><b/></rPr><t>Default namespace</t></r></p><ns0:p><ns0:r><ns0:t>Other prefix</ns0:t></ns0:r></ns0:p></body></document>"#
    );
    let bytes = rezip(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes().to_vec()),
        ("_rels/.rels".to_owned(), rels.as_bytes().to_vec()),
        ("content/main.xml".to_owned(), main.into_bytes()),
    ]);
    let (doc, _) = aw_docx::read_docx(&bytes).unwrap();
    let ps = top_paragraphs(&doc);
    assert_eq!(ps[0].text, "Default namespace");
    assert_eq!(ps[0].props.jc, Some(Justify::Center));
    assert_eq!(
        ps[0].spans[0].props.bold,
        Some(true),
        "unqualified w:val on a default-namespace element still counts"
    );
    assert_eq!(ps[1].text, "Other prefix");
    // The main part is found through the relationship, not by name; we write it in
    // Word's standard place.
    let out = aw_docx::write_docx(&doc).unwrap();
    let entries = unzip(&out);
    assert!(entry_text(&entries, "word/document.xml").contains("<w:t>Other prefix</w:t>"));
    round_trip(&out);
}

#[test]
fn theme_is_kept_when_unchanged_and_regenerated_when_edited() {
    let original = entry(
        &unzip(&fixture("word365-sample.docx")),
        "word/theme/theme1.xml",
    )
    .to_vec();
    let (mut doc, _) = aw_docx::read_docx(&fixture("word365-sample.docx")).unwrap();
    let out = aw_docx::write_docx(&doc).unwrap();
    let written = entry(&unzip(&out), "word/theme/theme1.xml").to_vec();
    assert_eq!(
        &written[..],
        &original[3..],
        "theme written verbatim (minus the BOM)"
    );
    let t = Arc::make_mut(&mut doc.theme);
    t.colors[4] = 0xABCDEF;
    t.minor_latin = "Verdana".into();
    let out = aw_docx::write_docx(&doc).unwrap();
    let written = entry_text(&unzip(&out), "word/theme/theme1.xml");
    assert!(written.contains(r#"<a:accent1><a:srgbClr val="ABCDEF"/></a:accent1>"#));
    assert!(written.contains(r#"<a:minorFont><a:latin typeface="Verdana"/>"#));
    let (back, _) = aw_docx::read_docx(&out).unwrap();
    assert_eq!(back.theme.colors[4], 0xABCDEF);
    assert_eq!(back.theme.minor_latin, "Verdana");
}

#[test]
fn settings_children_we_do_not_model_are_kept() {
    let (doc, _) = aw_docx::read_docx(&fixture("word365-sample.docx")).unwrap();
    let out = aw_docx::write_docx(&doc).unwrap();
    let s = entry_text(&unzip(&out), "word/settings.xml");
    for needle in [
        r#"<w:proofState w:spelling="clean" w:grammar="dirty" />"#,
        r#"<w:rsids><w:rsidRoot w:val="12097490" />"#,
        r#"<w14:docId w14:val="73FA62AB" />"#,
        r#"<w15:docId w15:val="{F41E4871-09E0-4399-925B-5699322EB4F7}" />"#,
        r#"<w:compatSetting w:name="useWord2013TrackBottomHyphenation" w:uri="http://schemas.microsoft.com/office/word" w:val="0"/>"#,
    ] {
        assert!(s.contains(needle), "missing {needle} in {s}");
    }
    let rsids = s.find("<w:rsids>").unwrap();
    let compat = s.find("<w:compat>").unwrap();
    let math = s.find("<m:mathPr>").unwrap();
    assert!(
        compat < rsids && rsids < math,
        "settings children stay in schema order"
    );
}
