//! Package integrity the writer guarantees for edited documents: unique revision ids
//! (verbatim markup copied by a paste repeats them), note references in runs of their
//! own, one media part per picture, macro-enabled packages, comment bodies, and the
//! warnings for review settings the editor cannot honour.

mod common;

use std::collections::BTreeSet;
use std::sync::Arc;

use aw_docx::package::{self, CommentBody, MainKind};
use aw_model::*;
use common::*;

fn doc_with(paras: Vec<Paragraph>) -> Document {
    let mut d = base_doc();
    d.body = Story::from_blocks(paras.into_iter().map(Block::Paragraph).collect());
    d
}

fn count(s: &str, needle: &str) -> usize {
    s.matches(needle).count()
}

#[test]
fn copied_format_changes_get_unique_revision_ids() {
    // Two runs carrying the same w:rPrChange (a pasted copy of the first).
    let change = op(
        r#"<w:rPrChange w:id="7" w:author="R" w:date="2026-01-01T00:00:00Z"><w:rPr/></w:rPrChange>"#,
        &[("w", W)],
        None,
    );
    let rp = RunProps {
        bold: Some(true),
        extra: vec![change],
        ..RunProps::default()
    };
    let p1 = PB::new().text("first", rp.clone()).build();
    let p2 = PB::new().text("second", rp).build();
    let mut d = doc_with(vec![p1, p2]);
    let inserted = Revision {
        kind: RevisionKind::Insert,
        id: Some(8),
        author: Some("R".into()),
        date: None,
        is_move: false,
    };
    d.body = Story::from_blocks(
        d.body
            .blocks
            .iter()
            .map(|b| (**b).clone())
            .chain([Block::Paragraph(
                PB::new()
                    .in_rev(Some(inserted.clone()))
                    .text("ins", RunProps::default())
                    .build(),
            )])
            .chain([Block::Paragraph(
                PB::new()
                    .in_rev(Some(inserted))
                    .text("ins again", RunProps::default())
                    .build(),
            )])
            .collect(),
    );
    let bytes = aw_docx::write_docx(&d).unwrap();
    check_package(&bytes).unwrap();
    let xml = entry_text(&unzip(&bytes), "word/document.xml");
    let mut ids = Vec::new();
    for tag in ["<w:rPrChange ", "<w:ins "] {
        for part in xml.split(tag).skip(1) {
            let v = part
                .split("w:id=\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap();
            ids.push(v.to_owned());
        }
    }
    assert_eq!(ids.len(), 4, "{xml}");
    let unique: BTreeSet<&String> = ids.iter().collect();
    assert_eq!(unique.len(), 4, "revision ids repeat: {ids:?}");
    assert!(ids.contains(&"7".to_owned()), "the first keeps its id");
}

#[test]
fn a_note_reference_has_a_run_of_its_own() {
    let del = Revision {
        kind: RevisionKind::Delete,
        id: Some(3),
        author: Some("R".into()),
        date: None,
        is_move: false,
    };
    let p = PB::new()
        .in_rev(Some(del))
        .text("gone", RunProps::default())
        .obj(InlineObject::FootnoteRef(NoteId(1)), RunProps::default())
        .text("too", RunProps::default())
        .build();
    assert_eq!(p.spans.len(), 1, "one span: text, reference, text");
    let mut d = doc_with(vec![p]);
    d.footnotes = vec![Note {
        id: NoteId(1),
        kind: NoteKind::Footnote,
        special: None,
        story: Story::from_blocks(vec![Block::Paragraph(plain("note"))]),
    }];
    let bytes = aw_docx::write_docx(&d).unwrap();
    let xml = entry_text(&unzip(&bytes), "word/document.xml");
    let reference = xml.find("<w:footnoteReference").unwrap();
    let run_start = xml[..reference].rfind("<w:r>").unwrap();
    let run_end = reference + xml[reference..].find("</w:r>").unwrap();
    let run = &xml[run_start..run_end];
    assert!(
        !run.contains("delText"),
        "the reference shares a run: {run}"
    );
    // Text, reference, text: three runs inside the deletion.
    let del_xml = &xml[xml.find("<w:del ").unwrap()..xml.find("</w:del>").unwrap()];
    assert_eq!(count(del_xml, "<w:r>"), 3, "{del_xml}");
    let (back, _) = aw_docx::read_docx(&bytes).unwrap();
    let bp = back.body.blocks[0].as_paragraph().unwrap();
    assert_eq!(bp.text, "gone\u{FFFC}too");
}

#[test]
fn identical_pictures_share_one_media_part() {
    let mut d = base_doc();
    let images = Arc::make_mut(&mut d.images);
    let a = images.add(Arc::from(PNG_1X1), "png");
    let b = images.add(Arc::from(PNG_1X1), "png");
    assert_ne!(a, b);
    let pic = |id| {
        InlineObject::Image(InlineImage {
            image: id,
            cx: 9525,
            cy: 9525,
            name: "Picture".into(),
            descr: None,
            original: None,
        })
    };
    d.body = Story::from_blocks(vec![Block::Paragraph(
        PB::new()
            .obj(pic(a), RunProps::default())
            .obj(pic(b), RunProps::default())
            .build(),
    )]);
    let bytes = aw_docx::write_docx(&d).unwrap();
    check_package(&bytes).unwrap();
    let media: Vec<String> = unzip(&bytes)
        .into_iter()
        .map(|(n, _)| n)
        .filter(|n| n.starts_with("word/media/"))
        .collect();
    assert_eq!(media.len(), 1, "{media:?}");
    // Each picture still writes its own run.
    let xml = entry_text(&unzip(&bytes), "word/document.xml");
    assert_eq!(count(&xml, "<w:r><w:drawing>"), 2, "{xml}");
}

const VBA_REL: &str = "http://schemas.microsoft.com/office/2006/relationships/vbaProject";

fn macro_doc() -> Document {
    let mut d = doc_with(vec![plain("macro text")]);
    let pkg = Arc::make_mut(&mut d.package);
    pkg.parts.push(PassthroughPart {
        name: "word/vbaProject.bin".into(),
        content_type: package::CT_VBA_PROJECT.into(),
        data: Arc::from(&b"VBA!"[..]),
    });
    pkg.parts.push(PassthroughPart {
        name: "word/vbaData.xml".into(),
        content_type: "application/vnd.ms-word.vbaData+xml".into(),
        data: Arc::from(
            &br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><wne:vbaSuppData xmlns:wne="http://schemas.microsoft.com/office/word/2006/wordml"/>"#[..],
        ),
    });
    pkg.part_rels.insert(
        "word/vbaProject.bin".into(),
        Arc::from(
            &br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.microsoft.com/office/2006/relationships/wordVbaData" Target="vbaData.xml"/></Relationships>"#[..],
        ),
    );
    pkg.doc_rels.push(Relationship {
        id: "rIdVba".into(),
        rel_type: VBA_REL.into(),
        target: "vbaProject.bin".into(),
        external: false,
    });
    package::set_main_kind(&mut d, MainKind::MacroDocument);
    d
}

#[test]
fn macro_enabled_documents_keep_their_content_type_and_project() {
    let d = macro_doc();
    let bytes = aw_docx::write_docx(&d).unwrap();
    check_package(&bytes).unwrap();
    let entries = unzip(&bytes);
    let ct = entry_text(&entries, "[Content_Types].xml");
    assert!(
        ct.contains("application/vnd.ms-word.document.macroEnabled.main+xml"),
        "{ct}"
    );
    assert!(ct.contains(package::CT_VBA_PROJECT), "{ct}");
    let (back, report) = aw_docx::read_docx(&bytes).unwrap();
    assert_eq!(package::main_kind(&back), MainKind::MacroDocument);
    assert!(package::has_macros(&back));
    assert!(report.warnings.iter().any(|w| w.contains("macros")));
    // Saved as a .docx: the project and its data go, the main part is a document.
    let mut plain_doc = back.clone();
    package::set_main_kind(&mut plain_doc, MainKind::Document);
    assert!(package::remove_macros(&mut plain_doc));
    assert!(!package::has_macros(&plain_doc));
    let bytes = aw_docx::write_docx(&plain_doc).unwrap();
    check_package(&bytes).unwrap();
    let names: Vec<String> = unzip(&bytes).into_iter().map(|(n, _)| n).collect();
    assert!(!names.iter().any(|n| n.contains("vba")), "{names:?}");
    let ct = entry_text(&unzip(&bytes), "[Content_Types].xml");
    assert!(!ct.contains("macroEnabled"), "{ct}");
    assert!(
        !package::remove_macros(&mut plain_doc),
        "nothing left to remove"
    );
    assert_eq!(
        MainKind::from_extension("DOTM"),
        Some(MainKind::MacroTemplate)
    );
    assert_eq!(MainKind::from_extension("txt"), None);
}

#[test]
fn comment_bodies_move_between_documents() {
    let mut src = doc_with(vec![plain("a")]);
    package::add_comments(
        &mut src,
        &[CommentBody {
            id: 4,
            xml: r#"<w:comment xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" w:id="4" w:author="A &amp; B"><w:p w14:paraId="12345678" w14:textId="77777777"><w:r><w:t>hello</w:t></w:r></w:p></w:comment>"#.into(),
        }],
    );
    assert_eq!(package::comment_ids(&src), BTreeSet::from([4]));
    let body = package::comment_bodies(&src, None).remove(0);
    let copy = body.renumbered(9, true);
    assert!(copy.xml.contains(r#"w:id="9""#), "{}", copy.xml);
    assert!(!copy.xml.contains("paraId") && !copy.xml.contains("textId"));
    assert!(copy.xml.contains("A &amp; B"));
    package::add_comments(&mut src, &[copy]);
    assert_eq!(package::comment_ids(&src), BTreeSet::from([4, 9]));
    // Anchors on both survive a save.
    let p = PB::new()
        .marker(MarkerKind::CommentStart { id: 4 })
        .text("x", RunProps::default())
        .marker(MarkerKind::CommentEnd { id: 4 })
        .marker(MarkerKind::CommentRef { id: 4 })
        .marker(MarkerKind::CommentStart { id: 9 })
        .text("y", RunProps::default())
        .marker(MarkerKind::CommentEnd { id: 9 })
        .marker(MarkerKind::CommentRef { id: 9 })
        .build();
    src.body = Story::from_blocks(vec![Block::Paragraph(p)]);
    let bytes = aw_docx::write_docx(&src).unwrap();
    check_package(&bytes).unwrap();
    let xml = entry_text(&unzip(&bytes), "word/document.xml");
    assert_eq!(count(&xml, "<w:commentReference"), 2, "{xml}");
}

#[test]
fn track_changes_and_editing_restrictions_are_reported() {
    let mut d = doc_with(vec![plain("text")]);
    Arc::make_mut(&mut d.settings).track_revisions = true;
    let (_, report) = aw_docx::read_docx(&aw_docx::write_docx(&d).unwrap()).unwrap();
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("Track Changes is on")),
        "{:?}",
        report.warnings
    );
    let mut d = doc_with(vec![plain("text")]);
    {
        let s = Arc::make_mut(&mut d.settings);
        s.track_revisions = true;
        s.extra.push(op(
            r#"<w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
            &[("w", W)],
            None,
        ));
    }
    let bytes = aw_docx::write_docx(&d).unwrap();
    let (back, report) = aw_docx::read_docx(&bytes).unwrap();
    assert!(back.settings.track_revisions, "the setting is kept");
    assert_eq!(
        package::document_protection(&back),
        Some(package::Protection {
            edit: "trackedChanges".into(),
            enforced: true
        })
    );
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert!(report.warnings[0].contains("protected"));
    let settings = entry_text(&unzip(&bytes), "word/settings.xml");
    assert!(settings.contains("w:documentProtection"), "{settings}");
    let mut d = doc_with(vec![plain("text")]);
    Arc::make_mut(&mut d.settings).extra.push(op(
        r#"<w:documentProtection w:edit="readOnly" w:enforcement="true"/>"#,
        &[("w", W)],
        None,
    ));
    let (_, report) = aw_docx::read_docx(&aw_docx::write_docx(&d).unwrap()).unwrap();
    assert!(
        report.warnings.iter().any(|w| w.contains("read-only")),
        "{:?}",
        report.warnings
    );
}

#[test]
fn pictures_in_copied_comments_get_unique_ids() {
    let body = |id: i64| CommentBody {
        id,
        xml: format!(
            r#"<w:comment xmlns:w="{W}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" w:id="{id}" w:author="A"><w:p><w:r><w:drawing><wp:inline><wp:extent cx="1" cy="1"/><wp:docPr id="5" name="Pic"/></wp:inline></w:drawing></w:r></w:p></w:comment>"#
        ),
    };
    let p = PB::new()
        .marker(MarkerKind::CommentStart { id: 1 })
        .text("x", RunProps::default())
        .marker(MarkerKind::CommentEnd { id: 1 })
        .marker(MarkerKind::CommentRef { id: 1 })
        .marker(MarkerKind::CommentStart { id: 2 })
        .text("y", RunProps::default())
        .marker(MarkerKind::CommentEnd { id: 2 })
        .marker(MarkerKind::CommentRef { id: 2 })
        .build();
    let mut d = doc_with(vec![p]);
    package::add_comments(&mut d, &[body(1), body(2)]);
    let bytes = aw_docx::write_docx(&d).unwrap();
    check_package(&bytes).unwrap();
    let comments = entry_text(&unzip(&bytes), "word/comments.xml");
    let ids: Vec<&str> = comments
        .split("<wp:docPr id=\"")
        .skip(1)
        .map(|s| s.split('"').next().unwrap())
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1], "{comments}");
    assert_eq!(ids[0], "5", "the first keeps its id");
    // A plain save of a package whose ids are unique leaves the part byte for byte.
    let (back, _) = aw_docx::read_docx(&bytes).unwrap();
    let again = aw_docx::write_docx(&back).unwrap();
    assert_eq!(
        entry(&unzip(&again), "word/comments.xml"),
        entry(&unzip(&bytes), "word/comments.xml")
    );
}

#[test]
fn repeated_kept_markup_gets_unique_ids() {
    // A paragraph and a pasted copy of it: a content control, an editing-permission
    // range and a VML shape repeat their ids.
    let para = r##"<w:p><w:permStart w:id="200" w:edGrp="everyone"/><w:sdt><w:sdtPr><w:id w:val="-1001"/></w:sdtPr><w:sdtContent><w:r><w:t>ctl</w:t></w:r></w:sdtContent></w:sdt><w:r><w:pict><v:shapetype id="_x0000_t202" coordsize="21600,21600"/><v:shape id="_x0000_s1026" o:spid="_x0000_s1026" type="#_x0000_t202" style="width:10pt;height:10pt"/></w:pict></w:r><w:r><w:pict><v:shape id="_x0000_i1025" style="width:5pt;height:5pt"/></w:pict></w:r><w:r><w:t>free</w:t></w:r><w:permEnd w:id="200"/></w:p>"##;
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{W}" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office"><w:body>{para}{para}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let mut entries = unzip(&fixture("minimal-sample.docx"));
    set_entry(&mut entries, "word/document.xml", xml.into_bytes());
    let (doc, _) = aw_docx::read_docx(&rezip(&entries)).expect("read");
    let out = aw_docx::write_docx(&doc).expect("write");
    let written = entry_text(&unzip(&out), "word/document.xml");
    let vals = |re_start: &str| -> Vec<String> {
        written
            .match_indices(re_start)
            .map(|(i, _)| {
                let rest = &written[i + re_start.len()..];
                rest[..rest.find('"').unwrap()].to_owned()
            })
            .collect()
    };
    let sdt = vals(r#"<w:id w:val=""#);
    assert_eq!(sdt.len(), 2);
    assert_eq!(sdt[0], "-1001", "the first keeps its id");
    assert_ne!(sdt[0], sdt[1], "{sdt:?}");
    let starts = vals(r#"<w:permStart w:id=""#);
    let ends = vals(r#"<w:permEnd w:id=""#);
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[0], "200");
    assert_ne!(starts[0], starts[1]);
    assert_eq!(starts, ends, "each range keeps its start and end paired");
    let spids = vals(r#"o:spid=""#);
    assert_eq!(spids.len(), 2);
    assert_ne!(spids[0], spids[1], "{spids:?}");
    let shape_ids = vals(r#"<v:shape id=""#);
    assert_eq!(shape_ids.len(), 4);
    assert_eq!(
        [shape_ids[0].clone(), shape_ids[2].clone()],
        [spids[0].clone(), spids[1].clone()],
        "a shape's id follows its o:spid"
    );
    assert_eq!(shape_ids[1], "_x0000_i1025");
    assert!(
        shape_ids[3].starts_with("_x0000_i") && shape_ids[3] != shape_ids[1],
        "an inline picture's copy keeps its kind: {shape_ids:?}"
    );
    assert_eq!(
        count(&written, r#"<v:shapetype id="_x0000_t202""#),
        2,
        "shape types are shared definitions and keep their ids"
    );
    // Writing again changes nothing.
    let (again, _) = aw_docx::read_docx(&out).expect("read 2");
    assert_eq!(aw_docx::write_docx(&again).expect("write 2"), out);
}

#[test]
fn a_copied_ole_object_points_at_its_own_shape() {
    // An embedded object and a pasted copy of it: the copy's v:shape is renamed, and its
    // o:OLEObject (and an ActiveX control's w:shapeid) must name the renamed shape.
    let ole = r##"<w:p><w:r><w:object w:dxaOrig="1440" w:dyaOrig="1440"><v:shape id="_x0000_i1025" type="#_x0000_t75" style="width:72pt;height:72pt"/><o:OLEObject Type="Embed" ProgID="Package" ShapeID="_x0000_i1025" DrawAspect="Icon" ObjectID="_1700000000"/></w:object></w:r><w:r><w:object><v:shape id="_x0000_i1030" type="#_x0000_t75" style="width:20pt;height:20pt"/><w:control w:name="CheckBox1" w:shapeid="_x0000_i1030"/></w:object></w:r></w:p>"##;
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{W}" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office"><w:body>{ole}{ole}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let mut entries = unzip(&fixture("minimal-sample.docx"));
    set_entry(&mut entries, "word/document.xml", xml.into_bytes());
    let (doc, _) = aw_docx::read_docx(&rezip(&entries)).expect("read");
    let out = aw_docx::write_docx(&doc).expect("write");
    let written = entry_text(&unzip(&out), "word/document.xml");
    let vals = |start: &str| -> Vec<String> {
        written
            .match_indices(start)
            .map(|(i, _)| {
                let rest = &written[i + start.len()..];
                rest[..rest.find('"').unwrap()].to_owned()
            })
            .collect()
    };
    let shapes = vals(r#"<v:shape id=""#);
    assert_eq!(shapes.len(), 4, "{written}");
    let ole_refs = vals(r#"ShapeID=""#);
    let control_refs = vals(r#"w:shapeid=""#);
    assert_eq!(shapes[0], "_x0000_i1025", "the first keeps its id");
    assert_eq!(shapes[1], "_x0000_i1030");
    assert_ne!(shapes[2], shapes[0]);
    assert_ne!(shapes[3], shapes[1]);
    assert_eq!(ole_refs, vec![shapes[0].clone(), shapes[2].clone()]);
    assert_eq!(control_refs, vec![shapes[1].clone(), shapes[3].clone()]);
    // Writing again changes nothing.
    let (again, _) = aw_docx::read_docx(&out).expect("read 2");
    assert_eq!(aw_docx::write_docx(&again).expect("write 2"), out);
}

#[test]
fn a_note_whose_reference_was_deleted_is_not_written() {
    let note = |id: i32, text: &str, special: Option<&str>| Note {
        id: NoteId(id),
        kind: NoteKind::Footnote,
        special: special.map(str::to_owned),
        story: Story::from_blocks(vec![Block::Paragraph(plain(text))]),
    };
    let p = PB::new()
        .text("kept", RunProps::default())
        .obj(InlineObject::FootnoteRef(NoteId(2)), RunProps::default())
        .build();
    let mut d = doc_with(vec![p]);
    d.footnotes = vec![
        note(-1, "", Some("separator")),
        note(1, "orphan footnote cat", None),
        note(2, "kept footnote", None),
    ];
    d.endnotes = vec![Note {
        kind: NoteKind::Endnote,
        ..note(1, "orphan endnote cat", None)
    }];
    let bytes = aw_docx::write_docx(&d).unwrap();
    let entries = unzip(&bytes);
    let foot = entry_text(&entries, "word/footnotes.xml");
    assert!(!foot.contains("orphan"), "{foot}");
    assert!(foot.contains("kept footnote"));
    assert!(foot.contains(r#"w:type="separator""#), "separators stay");
    let end = entry_text(&entries, "word/endnotes.xml");
    assert!(!end.contains("orphan"), "{end}");
    // A note referenced only from verbatim XML (a text box) stays.
    let mut d2 = d.clone();
    let p = d2.body.blocks[0].as_paragraph().unwrap().clone();
    let mut p = p;
    p.markers.push(Marker {
        offset: 0,
        kind: MarkerKind::Opaque(OpaqueXml {
            xml: r#"<w:r><w:footnoteReference w:id="1"/></w:r>"#.into(),
            ns: vec![("w".into(), W.into())],
            after: None,
            rel_ids: Vec::new(),
        }),
    });
    d2.body = Story::from_blocks(vec![Block::Paragraph(p)]);
    let bytes = aw_docx::write_docx(&d2).unwrap();
    let foot = entry_text(&unzip(&bytes), "word/footnotes.xml");
    assert!(foot.contains("orphan footnote cat"), "{foot}");
}

#[test]
fn a_custom_mark_stays_in_the_run_of_its_note_reference() {
    // `<w:r><w:rPr>sup</w:rPr><w:footnoteReference w:customMarkFollows="1" w:id="1"/>
    // <w:t>*</w:t></w:r>`, as Word writes a footnote marked "*": the reader keeps the
    // reference verbatim and the mark as text in the same span.
    let sup = RunProps {
        vert_align: Some(VertAlign::Superscript),
        ..RunProps::default()
    };
    let reference = InlineObject::Opaque {
        xml: op(
            r#"<w:footnoteReference w:customMarkFollows="1" w:id="1"/>"#,
            &[("w", W)],
            None,
        ),
        fallback_image: None,
        anchored: false,
        drawing: Default::default(),
    };
    let p = PB::new()
        .text("custom mark ", RunProps::default())
        .obj(reference, sup.clone())
        .text("*", sup.clone())
        .text(" after", RunProps::default())
        .build();
    let mut d = doc_with(vec![p]);
    d.footnotes = vec![Note {
        id: NoteId(1),
        kind: NoteKind::Footnote,
        special: None,
        story: Story::from_blocks(vec![Block::Paragraph(plain("note"))]),
    }];
    let bytes = aw_docx::write_docx(&d).unwrap();
    check_package(&bytes).unwrap();
    let xml = entry_text(&unzip(&bytes), "word/document.xml");
    let reference = xml.find("<w:footnoteReference").unwrap();
    let run_start = xml[..reference].rfind("<w:r>").unwrap();
    let run_end = reference + xml[reference..].find("</w:r>").unwrap();
    let run = &xml[run_start..run_end];
    assert!(
        run.contains("<w:t>*</w:t>"),
        "the mark follows in the run: {run}"
    );
    assert!(run.contains("customMarkFollows"), "{run}");
    // No empty run in front of the reference.
    let body = &xml[xml.find("<w:body>").unwrap()..];
    let empty_runs = body
        .split("<w:r>")
        .skip(1)
        .filter(|r| {
            let r = &r[..r.find("</w:r>").unwrap()];
            let content = r.find("</w:rPr>").map_or(r, |i| &r[i + 8..]);
            content.is_empty()
        })
        .count();
    assert_eq!(empty_runs, 0, "{body}");
    // Read back and written again: the same run structure.
    let (back, _) = aw_docx::read_docx(&bytes).unwrap();
    let bp = back.body.blocks[0].as_paragraph().unwrap();
    assert_eq!(bp.text, "custom mark \u{FFFC}* after");
    let again = entry_text(
        &unzip(&aw_docx::write_docx(&back).unwrap()),
        "word/document.xml",
    );
    let i = again.find("<w:footnoteReference").unwrap();
    assert!(
        again[i..again[i..].find("</w:r>").unwrap() + i].contains("<w:t>*</w:t>"),
        "{again}"
    );
}

#[test]
fn pictures_and_references_get_no_empty_run_before_them() {
    let p = PB::new()
        .text(
            "bold ",
            RunProps {
                bold: Some(true),
                ..RunProps::default()
            },
        )
        .obj(InlineObject::FootnoteRef(NoteId(1)), RunProps::default())
        .build();
    let mut d = doc_with(vec![p]);
    d.footnotes = vec![Note {
        id: NoteId(1),
        kind: NoteKind::Footnote,
        special: None,
        story: Story::from_blocks(vec![Block::Paragraph(plain("note"))]),
    }];
    let xml = entry_text(
        &unzip(&aw_docx::write_docx(&d).unwrap()),
        "word/document.xml",
    );
    assert!(!xml.contains("<w:r></w:r>"), "{xml}");
    let body = &xml[xml.find("<w:body>").unwrap()..];
    assert_eq!(
        count(body, "<w:r>"),
        2,
        "text run and reference run: {body}"
    );
}

/// A document with one table per built-in gallery table style.
fn table_style_doc(dangling: bool) -> Document {
    use aw_model::testing::{doc_with_blocks, text_table};
    let styles = aw_model::template::BUILTIN_TABLE_STYLES;
    let mut blocks = Vec::new();
    for (_, name) in styles {
        blocks.push(text_table(&[&[name, "b"], &["c", "d"], &["e", "f"]]));
        blocks.push(Block::Paragraph(plain("")));
    }
    let mut d = doc_with_blocks(blocks);
    for (k, (id, _)) in styles.iter().enumerate() {
        let sid = if dangling {
            (*id).to_owned()
        } else {
            d.ensure_builtin_style(id)
        };
        if let Block::Table(t) = Arc::make_mut(&mut d.body.blocks[2 * k]) {
            t.props.style = Some(sid);
        }
    }
    d
}

#[test]
fn applied_built_in_table_styles_are_written_with_their_definitions() {
    let d = table_style_doc(false);
    let bytes = aw_docx::write_docx(&d).unwrap();
    check_package(&bytes).unwrap();
    let styles = entry_text(&unzip(&bytes), "word/styles.xml");
    for (id, _) in aw_model::template::BUILTIN_TABLE_STYLES {
        let start = styles
            .find(&format!("w:styleId=\"{id}\""))
            .unwrap_or_else(|| panic!("{id} is defined: {styles}"));
        let def = &styles[start..start + styles[start..].find("</w:style>").unwrap()];
        assert!(def.contains("<w:tblBorders>"), "{id}: {def}");
        if id != "TableGrid" {
            assert!(
                def.contains("<w:tblStylePr w:type=\"firstRow\">"),
                "{id}: {def}"
            );
            assert!(
                def.contains("<w:tblStyleRowBandSize w:val=\"1\"/>"),
                "{id}: {def}"
            );
        }
    }
    assert!(
        styles.contains(
            r#"<w:shd w:val="clear" w:color="auto" w:fill="156082" w:themeFill="accent1"/>"#
        ),
        "the Grid Table 4 header fill"
    );
    // Read back: the conditional formats come back as properties (and verbatim), and a
    // second save writes the same styles part.
    let (back, _) = aw_docx::read_docx(&bytes).unwrap();
    for (id, _) in aw_model::template::BUILTIN_TABLE_STYLES {
        let ours = d.styles.get(id).unwrap().table.as_ref().unwrap();
        let theirs = back.styles.get(id).unwrap().table.as_ref().unwrap();
        assert_eq!(ours.cond, theirs.cond, "{id}");
        assert_eq!(theirs.conditional.len(), theirs.cond.len(), "{id}");
        assert_eq!(ours.table.borders, theirs.table.borders, "{id}");
        assert_eq!(ours.cell, theirs.cell, "{id}");
    }
    let again = aw_docx::write_docx(&back).unwrap();
    assert_eq!(entry_text(&unzip(&again), "word/styles.xml"), styles);
}

#[test]
fn a_table_style_reference_is_never_written_dangling() {
    // The tables name the built-in styles, but the style sheet does not define them
    // (an older build applied the gallery's styles this way), and one names nothing.
    let mut d = table_style_doc(true);
    for (id, _) in aw_model::template::BUILTIN_TABLE_STYLES {
        Arc::make_mut(&mut d.styles).styles.retain(|s| s.id != id);
    }
    d.body
        .blocks
        .push(Arc::new(aw_model::testing::text_table(&[&["x"]])));
    if let Some(b) = d.body.blocks.last_mut()
        && let Block::Table(t) = Arc::make_mut(b)
    {
        t.props.style = Some("NotAStyle".into());
    }
    d.body.blocks.push(Arc::new(Block::Paragraph(plain("end"))));
    assert!(d.has_dangling_table_styles());
    let bytes = aw_docx::write_docx(&d).unwrap();
    check_package(&bytes).unwrap();
    let e = unzip(&bytes);
    let styles = entry_text(&e, "word/styles.xml");
    let document = entry_text(&e, "word/document.xml");
    for (id, _) in aw_model::template::BUILTIN_TABLE_STYLES {
        assert!(
            document.contains(&format!("<w:tblStyle w:val=\"{id}\"/>")),
            "{id}"
        );
        assert!(
            styles.contains(&format!("w:styleId=\"{id}\"")),
            "{id} added"
        );
    }
    assert!(
        !document.contains("NotAStyle"),
        "the unknown reference is dropped"
    );
    let (back, _) = aw_docx::read_docx(&bytes).unwrap();
    assert!(!back.has_dangling_table_styles());
}

#[test]
fn table_styles_saved_by_axentra_word_0_1_0_get_their_definitions() {
    // 0.1.0 wrote the hyphenated gallery ids without the hyphen ("GridTable4Accent1")
    // and no definition: saving maps them to the built-in they name, defined in full.
    let mut d = table_style_doc(true);
    for (id, _) in aw_model::template::BUILTIN_TABLE_STYLES {
        Arc::make_mut(&mut d.styles).styles.retain(|s| s.id != id);
    }
    for b in &mut d.body.blocks {
        if let Block::Table(t) = Arc::make_mut(b)
            && let Some(id) = t.props.style.as_mut()
        {
            *id = id.replace('-', "");
        }
    }
    assert!(d.has_dangling_table_styles());
    let bytes = aw_docx::write_docx(&d).unwrap();
    check_package(&bytes).unwrap();
    let e = unzip(&bytes);
    let styles = entry_text(&e, "word/styles.xml");
    let document = entry_text(&e, "word/document.xml");
    for (id, _) in aw_model::template::BUILTIN_TABLE_STYLES {
        assert!(
            document.contains(&format!("<w:tblStyle w:val=\"{id}\"/>")),
            "{id}: {document}"
        );
        assert!(
            styles.contains(&format!("w:styleId=\"{id}\"")),
            "{id} added"
        );
    }
    assert!(!document.contains("GridTable4Accent1"));
    let (back, _) = aw_docx::read_docx(&bytes).unwrap();
    assert!(!back.has_dangling_table_styles());
}

#[test]
fn dangling_table_styles_are_repaired_when_a_file_is_read() {
    // A file as 0.1.0 wrote it: tables name "GridTable4Accent1" and "ListTable3Accent2",
    // which styles.xml does not define, and a text box holds a table naming a style
    // nobody defines. Reading repairs them as a save would, so the open document (its
    // view, PDF and print) already has the look a save gives it.
    let d = table_style_doc(false);
    let bytes = aw_docx::write_docx(&d).unwrap();
    let mut e = unzip(&bytes);
    let mut styles = entry_text(&e, "word/styles.xml");
    for id in ["GridTable4-Accent1", "ListTable3-Accent2"] {
        let start = styles[..styles.find(&format!("w:styleId=\"{id}\"")).unwrap()]
            .rfind("<w:style ")
            .unwrap();
        let end = start + styles[start..].find("</w:style>").unwrap() + "</w:style>".len();
        styles.replace_range(start..end, "");
    }
    let text_box = r#"<w:p><w:r><w:pict><v:shape id="tb1" style="width:300pt;height:80pt"><v:textbox><w:txbxContent><w:tbl><w:tblPr><w:tblStyle w:val="TxbxMissingStyle"/><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>in box</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:tbl><w:tblPr><w:tblStyle w:val="GridTable4Accent1"/></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl><w:p/></w:txbxContent></v:textbox></v:shape></w:pict></w:r></w:p>"#;
    let document = entry_text(&e, "word/document.xml")
        .replace(
            "w:val=\"GridTable4-Accent1\"",
            "w:val=\"GridTable4Accent1\"",
        )
        .replace(
            "w:val=\"ListTable3-Accent2\"",
            "w:val=\"ListTable3Accent2\"",
        )
        .replacen("<w:body>", &format!("<w:body>{text_box}"), 1);
    let document = if document.contains("xmlns:v=") {
        document
    } else {
        document.replacen("<w:document ", &format!("<w:document xmlns:v=\"{V}\" "), 1)
    };
    set_entry(&mut e, "word/styles.xml", styles.into_bytes());
    set_entry(&mut e, "word/document.xml", document.into_bytes());
    let old = rezip(&e);

    let (doc, _) = aw_docx::read_docx(&old).unwrap();
    assert!(!doc.has_dangling_table_styles());
    let tables: Vec<&Table> = doc
        .body
        .blocks
        .iter()
        .filter_map(|b| match &**b {
            Block::Table(t) => Some(t),
            _ => None,
        })
        .collect();
    let styled = |id: &str| {
        tables
            .iter()
            .find(|t| t.props.style.as_deref() == Some(id))
            .unwrap_or_else(|| panic!("a table styled {id}"))
    };
    for id in ["GridTable4-Accent1", "ListTable3-Accent2"] {
        assert!(doc.styles.get(id).is_some(), "{id} is defined on open");
        // The header row is drawn with the style (Grid Table 4's dark fill).
        let header = doc.table_cell_style(styled(id), 0, 0);
        assert!(
            header.shading.is_some() || header.edges.iter().any(Option::is_some),
            "{id}: {header:?}"
        );
    }
    let box_xml = match &doc.body.blocks[0]
        .as_paragraph()
        .expect("the text box paragraph")
        .objects[0]
    {
        InlineObject::Opaque { xml, .. } => xml.xml.clone(),
        o => panic!("{o:?}"),
    };
    assert!(!box_xml.contains("TxbxMissingStyle"), "{box_xml}");
    assert!(
        box_xml.contains("<w:tblStyle w:val=\"GridTable4-Accent1\"/>"),
        "{box_xml}"
    );

    // Saving writes what was shown: the same styles, nothing left to repair.
    let saved = aw_docx::write_docx(&doc).unwrap();
    check_package(&saved).unwrap();
    let (back, _) = aw_docx::read_docx(&saved).unwrap();
    assert!(!back.has_dangling_table_styles());
    for id in ["GridTable4-Accent1", "ListTable3-Accent2"] {
        let theirs = back
            .body
            .blocks
            .iter()
            .find_map(|b| match &**b {
                Block::Table(t) if t.props.style.as_deref() == Some(id) => Some(t),
                _ => None,
            })
            .unwrap();
        for (r, c) in [(0, 0), (1, 0), (2, 1)] {
            assert_eq!(
                back.table_cell_style(theirs, r, c),
                doc.table_cell_style(styled(id), r, c),
                "{id} ({r}, {c}) looks the same after the save"
            );
        }
    }
    assert_eq!(aw_docx::write_docx(&back).unwrap(), saved);
}
