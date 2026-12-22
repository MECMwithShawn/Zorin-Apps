//! Document integrity across clipboard moves, deletions and Replace All: comments,
//! section breaks with their headers and footers, revision markup and pictures survive
//! the way they do in Word.

mod common;

use std::collections::BTreeSet;
use std::sync::Arc;

use aw_edit::{Editor, FindOptions, Fragment, PasteMode};
use aw_model::testing::*;
use aw_model::{
    Block, Document, HdrFtrKind, HdrFtrRef, HeaderFooter, HfId, HfType, Marker, MarkerKind, Note,
    NoteId, NoteKind, OpaqueXml, PassthroughPart, Relationship, Revision, RevisionKind, RunProps,
    SectionProps, Selection, Story, StoryId,
};
use common::*;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

/// A comments part with one comment per `(id, text)`, related from the document.
fn with_comments(mut doc: Document, comments: &[(i64, &str)]) -> Document {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml">"#,
    );
    for (id, text) in comments {
        xml.push_str(&format!(
            r#"<w:comment w:id="{id}" w:author="Reviewer" w:initials="R"><w:p w14:paraId="1000000{id}"><w:r><w:t>{text}</w:t></w:r></w:p></w:comment>"#
        ));
    }
    xml.push_str("</w:comments>");
    let pkg = Arc::make_mut(&mut doc.package);
    pkg.parts.push(PassthroughPart {
        name: "word/comments.xml".into(),
        content_type: aw_docx::package::CT_COMMENTS.into(),
        data: Arc::from(xml.into_bytes()),
    });
    pkg.doc_rels.push(Relationship {
        id: "rId90".into(),
        rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments"
            .into(),
        target: "comments.xml".into(),
        external: false,
    });
    doc
}

/// Anchor comment `id` on `start..end` of body paragraph `i`.
fn anchor(doc: &mut Document, i: usize, start: u32, end: u32, id: i64) {
    let p = body_paragraph_mut(doc, i);
    p.markers.push(Marker {
        offset: start,
        kind: MarkerKind::CommentStart { id },
    });
    p.markers.push(Marker {
        offset: end,
        kind: MarkerKind::CommentEnd { id },
    });
    p.markers.push(Marker {
        offset: end,
        kind: MarkerKind::CommentRef { id },
    });
    p.markers.sort_by_key(|m| m.offset);
}

fn header(kind: HfType, text: &str) -> HeaderFooter {
    HeaderFooter {
        kind,
        story: Story::from_blocks(vec![Block::Paragraph(para(text))]),
        part_name: None,
        root_attrs: Vec::new(),
    }
}

fn refs(id: u32) -> Vec<HdrFtrRef> {
    vec![HdrFtrRef {
        kind: HdrFtrKind::Default,
        id: HfId(id),
    }]
}

/// Comment anchors of the body: (paragraph index, offset, kind) in order.
fn comment_anchors(doc: &Document) -> Vec<(usize, u32, MarkerKind)> {
    let mut out = Vec::new();
    for (i, b) in doc.body.blocks.iter().enumerate() {
        if let Block::Paragraph(p) = &**b {
            for m in &p.markers {
                if matches!(
                    m.kind,
                    MarkerKind::CommentStart { .. }
                        | MarkerKind::CommentEnd { .. }
                        | MarkerKind::CommentRef { .. }
                ) {
                    out.push((i, m.offset, m.kind.clone()));
                }
            }
        }
    }
    out
}

/// Through the system clipboard (the .docx marker), as the app pastes it.
fn via_clipboard(frag: Fragment) -> Fragment {
    Fragment::from_docx_bytes(&frag.to_docx_bytes().unwrap()).unwrap()
}

/// Write and read back.
fn reopen(doc: &Document) -> Document {
    aw_docx::read_docx(&aw_docx::write_docx(doc).unwrap())
        .unwrap()
        .0
}

fn hf_text(doc: &Document, id: HfId) -> String {
    doc.header_footer(id)
        .map(|h| {
            h.story
                .blocks
                .iter()
                .filter_map(|b| b.as_paragraph())
                .map(|p| p.text.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// Three sections: "one" ends section 1 (header H1, footer F1); the final section has
/// header H2. A comment sits on "beta".
fn sectioned_doc() -> Document {
    let mut doc = doc_with_paragraphs(&["Title", "one", "alpha beta gamma", "last"]);
    doc.headers_footers = vec![
        header(HfType::Header, "H1"),
        header(HfType::Footer, "F1"),
        header(HfType::Header, "H2"),
    ];
    let mut s1 = SectionProps::letter();
    s1.headers = refs(0);
    s1.footers = refs(1);
    body_paragraph_mut(&mut doc, 1).props.section = Some(Box::new(s1));
    doc.final_section.headers = refs(2);
    let mut doc = with_comments(doc, &[(0, "Note on beta")]);
    anchor(&mut doc, 2, 6, 10, 0);
    doc
}

#[test]
fn select_all_cut_paste_keeps_headers_and_comments() {
    let original = sectioned_doc();
    let mut ed = Editor::new(original.clone());
    ed.select_all();
    let frag = via_clipboard(ed.cut().unwrap());
    // The cut removed the comment's anchors and the first section break.
    assert!(comment_anchors(&ed.doc).is_empty());
    assert_eq!(ed.doc.sections().len(), 1);
    ed.paste(&frag, PasteMode::KeepSource);
    check(&ed);
    assert_eq!(
        texts(&ed),
        vec!["Title", "one", "alpha beta gamma", "last"],
        "the pasted final paragraph mark takes the place of the empty one left by the cut"
    );
    assert_eq!(ed.sel.focus, at(3, 4));
    let secs = ed.doc.sections();
    assert_eq!(secs.len(), 2, "the section break is back");
    let s1 = secs[0].1;
    assert_eq!(
        ed.doc.final_section.headers.len(),
        1,
        "the last section has its own header"
    );
    assert!(
        ed.doc.final_section.footers.is_empty(),
        "and links its footer to section 1 again"
    );
    assert_eq!(s1.headers.len(), 1, "section 1 keeps its header reference");
    assert_eq!(s1.footers.len(), 1, "section 1 keeps its footer reference");
    assert_eq!(hf_text(&ed.doc, s1.headers[0].id), "H1");
    assert_eq!(hf_text(&ed.doc, s1.footers[0].id), "F1");
    assert_eq!(hf_text(&ed.doc, ed.doc.final_section.headers[0].id), "H2");
    // The cut headers were used again, not copied.
    assert_eq!(ed.doc.headers_footers.len(), 3);
    // The comment moved back with its text, under its own id.
    let anchors = comment_anchors(&ed.doc);
    assert_eq!(anchors.len(), 3, "{anchors:?}");
    assert!(anchors.iter().all(|(i, _, _)| *i == 2));
    assert_eq!(anchors[0].2, MarkerKind::CommentStart { id: 0 });
    assert_eq!(aw_docx::package::comment_ids(&ed.doc), BTreeSet::from([0]));
    // And the file says so too.
    let back = reopen(&ed.doc);
    assert_eq!(comment_anchors(&back).len(), 3);
    let bs = back.sections();
    assert_eq!(hf_text(&back, bs[0].1.headers[0].id), "H1");
    assert_eq!(hf_text(&back, bs[0].1.footers[0].id), "F1");
}

#[test]
fn cut_commented_paragraph_moves_its_comment() {
    let mut doc = doc_with_paragraphs(&["alpha beta gamma", "other", "end"]);
    doc = with_comments(doc, &[(0, "Note on beta")]);
    anchor(&mut doc, 0, 6, 10, 0);
    let mut ed = Editor::new(doc);
    // The whole first paragraph with its mark.
    ed.sel = Selection {
        anchor: at(0, 0),
        focus: at(1, 0),
        affinity: Default::default(),
        cells: None,
    };
    let frag = via_clipboard(ed.cut().unwrap());
    assert!(
        comment_anchors(&ed.doc).is_empty(),
        "no empty comment range is left behind"
    );
    assert_eq!(texts(&ed), vec!["other", "end"]);
    ed.sel = Selection::caret(at(1, 3));
    ed.paste(&frag, PasteMode::KeepSource);
    check(&ed);
    let anchors = comment_anchors(&ed.doc);
    assert_eq!(anchors.len(), 3);
    let i = anchors[0].0;
    assert!(bpara(&ed, i).text.contains("alpha beta gamma"));
    assert_eq!(
        anchors.iter().map(|a| a.2.clone()).collect::<Vec<_>>(),
        vec![
            MarkerKind::CommentStart { id: 0 },
            MarkerKind::CommentEnd { id: 0 },
            MarkerKind::CommentRef { id: 0 }
        ],
        "the comment keeps its id (its body, replies and state stay attached)"
    );
    assert_eq!(aw_docx::package::comment_ids(&ed.doc), BTreeSet::from([0]));
}

#[test]
fn copied_comment_is_duplicated_with_a_new_id() {
    let mut doc = doc_with_paragraphs(&["alpha beta gamma", "end"]);
    doc = with_comments(doc, &[(0, "Note on beta")]);
    anchor(&mut doc, 0, 6, 10, 0);
    let mut ed = Editor::new(doc);
    ed.sel = Selection {
        anchor: at(0, 0),
        focus: at(1, 0),
        affinity: Default::default(),
        cells: None,
    };
    let frag = via_clipboard(ed.copy().unwrap());
    ed.sel = Selection::caret(at(1, 3));
    ed.paste(&frag, PasteMode::KeepSource);
    check(&ed);
    let anchors = comment_anchors(&ed.doc);
    assert_eq!(anchors.len(), 6, "{anchors:?}");
    let ids: BTreeSet<i64> = anchors
        .iter()
        .filter_map(|a| match a.2 {
            MarkerKind::CommentStart { id } => Some(id),
            _ => None,
        })
        .collect();
    assert_eq!(ids, BTreeSet::from([0, 1]));
    assert_eq!(
        aw_docx::package::comment_ids(&ed.doc),
        BTreeSet::from([0, 1])
    );
    let bodies = aw_docx::package::comment_bodies(&ed.doc, None);
    assert!(bodies[1].xml.contains("Note on beta"));
    assert!(
        bodies[0].xml.contains(r#"w14:paraId="10000000""#)
            && !bodies[1].xml.contains(r#"w14:paraId="10000000""#)
            && bodies[1].xml.contains("w14:paraId="),
        "the copy gets paragraph ids of its own: {}",
        bodies[1].xml
    );
    // A copy that only covers part of a comment's range carries no half anchors.
    ed.sel = Selection {
        anchor: at(0, 0),
        focus: at(0, 8),
        affinity: Default::default(),
        cells: None,
    };
    let part = ed.copy().unwrap();
    assert!(comment_anchors(&part.doc).is_empty());
}

#[test]
fn deleting_commented_text_deletes_the_comment_anchors() {
    let mut doc = doc_with_paragraphs(&["alpha beta gamma"]);
    doc = with_comments(doc, &[(0, "Note")]);
    anchor(&mut doc, 0, 6, 10, 0);
    // Exactly the commented word.
    let mut ed = Editor::new(doc.clone());
    ed.sel = Selection {
        anchor: at(0, 6),
        focus: at(0, 10),
        affinity: Default::default(),
        cells: None,
    };
    ed.delete(aw_edit::DeleteKind::Backward);
    assert!(comment_anchors(&ed.doc).is_empty());
    assert!(ed.undo());
    assert_eq!(comment_anchors(&ed.doc).len(), 3);
    // Part of the range: the comment stays on what is left.
    let mut ed = Editor::new(doc);
    ed.sel = Selection {
        anchor: at(0, 2),
        focus: at(0, 8),
        affinity: Default::default(),
        cells: None,
    };
    ed.delete(aw_edit::DeleteKind::Backward);
    let a = comment_anchors(&ed.doc);
    assert_eq!(a.len(), 3);
    assert_eq!(bpara(&ed, 0).text, "alta gamma");
    assert_eq!((a[0].1, a[1].1), (2, 4));
    check(&ed);
}

#[test]
fn multi_paragraph_delete_keeps_anchors_that_reach_outside() {
    // A comment from "two" into "four"; the deletion takes "three" (a whole middle
    // paragraph holding nothing of it) and the comment's start paragraph tail.
    let mut doc = doc_with_paragraphs(&["one", "two x", "three", "four y"]);
    doc = with_comments(doc, &[(0, "Note")]);
    body_paragraph_mut(&mut doc, 2).markers.push(Marker {
        offset: 2,
        kind: MarkerKind::CommentStart { id: 0 },
    });
    {
        let p = body_paragraph_mut(&mut doc, 3);
        p.markers.push(Marker {
            offset: 4,
            kind: MarkerKind::CommentEnd { id: 0 },
        });
        p.markers.push(Marker {
            offset: 4,
            kind: MarkerKind::CommentRef { id: 0 },
        });
    }
    let mut ed = Editor::new(doc);
    ed.sel = Selection {
        anchor: at(1, 3),
        focus: at(3, 1),
        affinity: Default::default(),
        cells: None,
    };
    ed.delete(aw_edit::DeleteKind::Backward);
    check(&ed);
    let a = comment_anchors(&ed.doc);
    assert_eq!(
        a.len(),
        3,
        "the start anchor of the deleted paragraph survives: {a:?}"
    );
    assert_eq!(a[0].2, MarkerKind::CommentStart { id: 0 });
    assert_eq!(texts(&ed), vec!["one", "twoour y"]);
}

#[test]
fn cutting_a_section_end_paragraph_and_pasting_it_back_restores_the_layout() {
    let mut doc = doc_with_paragraphs(&["one", "End of section one.", "landscape", "last"]);
    doc.headers_footers = vec![header(HfType::Header, "H1")];
    let mut s1 = SectionProps::letter();
    s1.headers = refs(0);
    body_paragraph_mut(&mut doc, 1).props.section = Some(Box::new(s1.clone()));
    doc.final_section.landscape = true;
    doc.final_section.page_width = 15840;
    doc.final_section.page_height = 12240;
    let original_sections: Vec<(usize, SectionProps)> = doc
        .sections()
        .into_iter()
        .map(|(i, s)| (i, s.clone()))
        .collect();
    let mut ed = Editor::new(doc);
    // Home, Shift+Down: the paragraph and its mark (the section break).
    ed.sel = Selection {
        anchor: at(1, 0),
        focus: at(2, 0),
        affinity: Default::default(),
        cells: None,
    };
    let frag = via_clipboard(ed.cut().unwrap());
    // Deleting the break merged the sections; the next paragraph is untouched.
    assert_eq!(texts(&ed), vec!["one", "landscape", "last"]);
    assert_eq!(ed.doc.sections().len(), 1);
    assert!(bpara(&ed, 1).props.section.is_none());
    ed.paste(&frag, PasteMode::KeepSource);
    check(&ed);
    assert_eq!(
        texts(&ed),
        vec!["one", "End of section one.", "landscape", "last"]
    );
    let now: Vec<(usize, SectionProps)> = ed
        .doc
        .sections()
        .into_iter()
        .map(|(i, s)| (i, s.clone()))
        .collect();
    assert_eq!(now.len(), original_sections.len());
    assert_eq!(now[0].0, 1, "the break is on its own paragraph again");
    assert_eq!(hf_text(&ed.doc, now[0].1.headers[0].id), "H1");
    assert_eq!(ed.doc.headers_footers.len(), 1, "the header was used again");
    assert!(now[1].1.landscape);
}

#[test]
fn replace_all_skips_deleted_and_hidden_text_and_covers_other_stories() {
    let deleted = Revision {
        kind: RevisionKind::Delete,
        id: Some(5),
        author: Some("R".into()),
        date: None,
        is_move: false,
    };
    let mut p = para_with_runs(&[
        ("XWORD ", RunProps::default()),
        ("XWORD ", italic()),
        (
            "XWORD",
            RunProps {
                hidden: Some(true),
                ..RunProps::default()
            },
        ),
    ]);
    assert_eq!(p.spans.len(), 3);
    p.spans[1].rev = Some(Arc::new(deleted));
    let mut doc = doc_with_blocks(vec![Block::Paragraph(p)]);
    doc.headers_footers = vec![header(HfType::Header, "XWORD header")];
    doc.final_section.headers = refs(0);
    doc.footnotes.push(Note {
        id: NoteId(1),
        kind: NoteKind::Footnote,
        special: None,
        story: Story::from_blocks(vec![Block::Paragraph(para("XWORD note"))]),
    });
    let mut ed = editor_for(doc, (0, 0));
    let opts = FindOptions {
        match_case: false,
        whole_word: false,
        all_stories: false,
        ..FindOptions::default()
    };
    // Find (body only) sees only the visible word.
    assert_eq!(ed.find_all("XWORD", &opts).len(), 1);
    let n = ed.replace_all("XWORD", "Y", &opts);
    assert_eq!(n, 3, "body, header and footnote");
    assert_eq!(bpara(&ed, 0).text, "Y XWORD XWORD");
    assert_eq!(hf_text(&ed.doc, HfId(0)), "Y header");
    let note = ed
        .doc
        .story(StoryId::Footnote(NoteId(1)))
        .and_then(|s| s.blocks[0].as_paragraph())
        .unwrap();
    assert_eq!(note.text, "Y note");
    check(&ed);
}

#[test]
fn typing_over_text_with_a_tracked_format_change_drops_the_change() {
    let change = OpaqueXml {
        xml: r#"<w:rPrChange w:id="7" w:author="Earlier Reviewer"><w:rPr/></w:rPrChange>"#.into(),
        ns: vec![("w".into(), W.into())],
        after: None,
        rel_ids: Vec::new(),
    };
    let props = RunProps {
        bold: Some(true),
        extra: vec![change],
        ..RunProps::default()
    };
    let doc = doc_with_blocks(vec![Block::Paragraph(para_with_runs(&[(
        "old words",
        props,
    )]))]);
    let mut ed = editor_for(doc, (0, 0));
    ed.autocorrect = aw_edit::AutoCorrectOptions::none();
    ed.sel = Selection {
        anchor: at(0, 0),
        focus: at(0, 3),
        affinity: Default::default(),
        cells: None,
    };
    ed.type_text("new");
    assert_eq!(bpara(&ed, 0).text, "new words");
    let typed = run_at(&ed, 0, 0);
    assert_eq!(typed.bold, Some(true), "the formatting is inherited");
    assert!(
        typed.extra.is_empty(),
        "but not the earlier reviewer's change"
    );
    assert_eq!(run_at(&ed, 0, 4).extra.len(), 1, "untouched text keeps it");
    check(&ed);
}

#[test]
fn pasting_a_picture_the_document_has_shares_its_image() {
    let mut ed = plain_editor(&["pic |"]);
    let png: Vec<u8> = vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4];
    ed.insert_image(png, "png", (20.0, 10.0), "Picture 1");
    ed.select_all();
    let frag = via_clipboard(ed.copy().unwrap());
    ed.sel = Selection::caret(ed.doc.end_pos());
    ed.paste(&frag, PasteMode::KeepSource);
    check(&ed);
    let pictures = ed
        .doc
        .body
        .blocks
        .iter()
        .filter_map(|b| b.as_paragraph())
        .flat_map(|p| p.objects.iter())
        .filter(|o| matches!(o, aw_model::InlineObject::Image(_)))
        .count();
    assert_eq!(pictures, 2);
    assert_eq!(ed.doc.images.images.len(), 1, "one image, used twice");
}

#[test]
fn a_saved_file_drops_the_comment_whose_text_was_deleted() {
    let mut doc = doc_with_paragraphs(&["alpha beta gamma", "keep"]);
    doc = with_comments(doc, &[(0, "Gone with beta"), (1, "Never anchored")]);
    anchor(&mut doc, 0, 6, 10, 0);
    let bodies = |d: &Document| aw_docx::package::comment_ids(&reopen(d));
    let mut ed = Editor::new(doc);
    assert_eq!(bodies(&ed.doc), BTreeSet::from([0, 1]));
    ed.sel = Selection {
        anchor: at(0, 6),
        focus: at(0, 10),
        affinity: Default::default(),
        cells: None,
    };
    ed.delete(aw_edit::DeleteKind::Backward);
    // Comment 0 went with its text; comment 1 was unanchored in the file as read and is
    // kept as it was.
    assert_eq!(bodies(&ed.doc), BTreeSet::from([1]));
    assert!(ed.undo());
    assert_eq!(
        bodies(&ed.doc),
        BTreeSet::from([0, 1]),
        "undo brings it back"
    );
    // Cut and paste elsewhere: the comment moves and is saved.
    ed.sel = Selection {
        anchor: at(0, 0),
        focus: at(1, 0),
        affinity: Default::default(),
        cells: None,
    };
    let frag = via_clipboard(ed.cut().unwrap());
    assert_eq!(bodies(&ed.doc), BTreeSet::from([1]));
    ed.sel = Selection::caret(ed.doc.end_pos());
    ed.paste(&frag, PasteMode::KeepSource);
    assert_eq!(bodies(&ed.doc), BTreeSet::from([0, 1]));
    assert_eq!(comment_anchors(&reopen(&ed.doc)).len(), 3);
}

#[test]
fn pasting_a_verbatim_bookmark_does_not_repeat_its_name() {
    let mut doc = doc_with_paragraphs(&["cols here", "end"]);
    {
        let p = body_paragraph_mut(&mut doc, 0);
        p.markers.push(Marker {
            offset: 0,
            kind: MarkerKind::Opaque(OpaqueXml {
                xml: r#"<w:bookmarkStart w:id="13" w:name="Cols" w:colFirst="0" w:colLast="1"/>"#
                    .into(),
                ns: vec![("w".into(), W.into())],
                after: None,
                rel_ids: Vec::new(),
            }),
        });
        p.markers.push(Marker {
            offset: 4,
            kind: MarkerKind::BookmarkEnd { id: 13 },
        });
    }
    let mut ed = Editor::new(doc);
    ed.sel = Selection {
        anchor: at(0, 0),
        focus: at(1, 0),
        affinity: Default::default(),
        cells: None,
    };
    let frag = via_clipboard(ed.copy().unwrap());
    ed.sel = Selection::caret(ed.doc.end_pos());
    ed.paste(&frag, PasteMode::KeepSource);
    check(&ed);
    let named = ed
        .doc
        .body
        .blocks
        .iter()
        .filter_map(|b| b.as_paragraph())
        .flat_map(|p| p.markers.iter())
        .filter(|m| matches!(&m.kind, MarkerKind::Opaque(op) if op.xml.contains("Cols")))
        .count();
    assert_eq!(named, 1, "the pasted copy has no second \"Cols\" bookmark");
}

#[test]
fn whole_document_paste_elsewhere_keeps_the_destination_text() {
    let mut src = Editor::new(doc_with_paragraphs(&["one", "two"]));
    src.select_all();
    let frag = via_clipboard(src.copy().unwrap());
    // Into a document whose last paragraph has text: nothing is replaced.
    let mut ed = plain_editor(&["keep", "|"]);
    ed.sel = Selection::caret(at(1, 0));
    ed.paste(&frag, PasteMode::KeepSource);
    check(&ed);
    assert_eq!(texts(&ed), vec!["keep", "one", "two"]);
    // A copy of whole paragraphs that does not end with the final mark keeps the
    // destination's empty last paragraph (Word's paste of paragraphs).
    let mut src = Editor::new(doc_with_paragraphs(&["one", "two", "three"]));
    src.sel = Selection {
        anchor: at(0, 0),
        focus: at(2, 0),
        affinity: Default::default(),
        cells: None,
    };
    let frag = via_clipboard(src.copy().unwrap());
    let mut ed = plain_editor(&["keep", "|"]);
    ed.sel = Selection::caret(at(1, 0));
    ed.paste(&frag, PasteMode::KeepSource);
    assert_eq!(texts(&ed), vec!["keep", "one", "two", ""]);
    // Undo restores the empty paragraph.
    let mut ed = plain_editor(&["|"]);
    let mut src = Editor::new(doc_with_paragraphs(&["a", "b"]));
    src.select_all();
    let frag = via_clipboard(src.copy().unwrap());
    ed.paste(&frag, PasteMode::KeepSource);
    assert_eq!(texts(&ed), vec!["a", "b"]);
    assert!(ed.undo());
    assert_eq!(texts(&ed), vec![""]);
}

#[test]
fn select_all_cut_paste_keeps_an_empty_last_paragraph_after_a_table() {
    let mut last = para("");
    last.props.style = Some("Heading1".into());
    let doc = doc_with_blocks(vec![
        Block::Paragraph(para("intro")),
        text_table(&[&["a", "b"]]),
        Block::Paragraph(last),
    ]);
    let original = doc.body.clone();
    let mut ed = Editor::new(doc);
    ed.select_all();
    let frag = via_clipboard(ed.cut().unwrap());
    ed.paste(&frag, PasteMode::KeepSource);
    check(&ed);
    assert_eq!(texts(&ed), vec!["intro", "<table>", ""]);
    assert_eq!(
        bpara(&ed, 2).props.style.as_deref(),
        Some("Heading1"),
        "the last paragraph keeps its own formatting"
    );
    assert_eq!(ed.doc.body.blocks.len(), original.blocks.len());
}

#[test]
fn a_cut_table_keeps_its_row_content_control_and_column_bookmark() {
    let wrap = |after: &str, xml: &str| OpaqueXml {
        xml: xml.into(),
        ns: vec![("w".into(), W.into())],
        after: Some(after.into()),
        rel_ids: Vec::new(),
    };
    let mut table = text_table(&[&["a", "b"], &["c", "d"]]);
    if let Block::Table(t) = &mut table {
        t.rows[0].extra.push(wrap(
            aw_docx::conv::WRAP_ROW,
            r#"<w:sdt><w:sdtPr><w:id w:val="7"/></w:sdtPr></w:sdt>"#,
        ));
        t.rows[1].extra.push(wrap(aw_docx::conv::WRAP_ROW_END, ""));
        let first = &mut t.rows[0].cells[0].blocks[0];
        if let Block::Paragraph(p) = first {
            p.markers.push(Marker {
                offset: 0,
                kind: MarkerKind::Opaque(OpaqueXml {
                    xml:
                        r#"<w:bookmarkStart w:id="13" w:name="Cols" w:colFirst="0" w:colLast="1"/>"#
                            .into(),
                    ns: vec![("w".into(), W.into())],
                    after: None,
                    rel_ids: Vec::new(),
                }),
            });
        }
    }
    let doc = doc_with_blocks(vec![
        Block::Paragraph(para("before")),
        table,
        Block::Paragraph(para("end mark")),
    ]);
    body_paragraph(&doc, 0);
    let mut doc = doc;
    body_paragraph_mut(&mut doc, 2).markers.push(Marker {
        offset: 3,
        kind: MarkerKind::BookmarkEnd { id: 13 },
    });
    let original = doc.body.clone();
    let mut ed = Editor::new(doc);
    ed.select_all();
    let frag = via_clipboard(ed.cut().unwrap());
    let leftovers: usize = ed
        .doc
        .body
        .blocks
        .iter()
        .filter_map(|b| b.as_paragraph())
        .map(|p| p.markers.len())
        .sum();
    assert_eq!(leftovers, 0, "nothing of the cut bookmark is left behind");
    assert_eq!(texts(&ed), vec![""], "after the cut");
    ed.paste(&frag, PasteMode::KeepSource);
    check(&ed);
    assert_eq!(texts(&ed), vec!["before", "<table>", "end mark"]);
    assert_eq!(ed.doc.body.blocks.len(), original.blocks.len());
    let Some(Block::Table(t)) = ed.doc.body.blocks.get(1).map(|b| (**b).clone()) else {
        panic!("table expected");
    };
    assert_eq!(t.rows[0].extra.len(), 1, "the row content control travels");
    assert_eq!(t.rows[1].extra.len(), 1);
    let bookmark_marks: usize = ed
        .doc
        .body
        .paragraph_paths()
        .iter()
        .filter_map(|p| ed.doc.body.paragraph(p))
        .flat_map(|p| p.markers.iter())
        .filter(|m| {
            matches!(&m.kind, MarkerKind::BookmarkEnd { .. })
                || matches!(&m.kind, MarkerKind::Opaque(op) if op.xml.contains("bookmarkStart"))
        })
        .count();
    assert_eq!(bookmark_marks, 2, "one start and one end");
}

/// Section 1 ("End of section one.") has header H1 and footer F1; the final section
/// links to them (no references of its own), as Word writes "Link to Previous".
fn linked_sections_doc() -> Document {
    let mut doc = doc_with_paragraphs(&["one", "End of section one.", "two", "last"]);
    doc.headers_footers = vec![header(HfType::Header, "H1"), header(HfType::Footer, "F1")];
    let mut s1 = SectionProps::letter();
    s1.headers = refs(0);
    s1.footers = refs(1);
    body_paragraph_mut(&mut doc, 1).props.section = Some(Box::new(s1));
    doc
}

#[test]
fn deleting_a_section_break_keeps_the_linked_headers_and_footers() {
    // Only the paragraph mark holding the break (End, Shift+Right, Delete).
    let mut ed = Editor::new(linked_sections_doc());
    ed.sel = Selection {
        anchor: at(1, 19),
        focus: at(2, 0),
        affinity: Default::default(),
        cells: None,
    };
    ed.delete(aw_edit::DeleteKind::Forward);
    check(&ed);
    assert_eq!(texts(&ed), vec!["one", "End of section one.two", "last"]);
    assert_eq!(ed.doc.sections().len(), 1, "the break is gone");
    let fin = &ed.doc.final_section;
    assert_eq!(fin.headers.len(), 1, "the merged section keeps its header");
    assert_eq!(fin.footers.len(), 1, "and its footer");
    assert_eq!(hf_text(&ed.doc, fin.headers[0].id), "H1");
    assert_eq!(hf_text(&ed.doc, fin.footers[0].id), "F1");
    let back = reopen(&ed.doc);
    assert_eq!(hf_text(&back, back.final_section.headers[0].id), "H1");
    assert_eq!(hf_text(&back, back.final_section.footers[0].id), "F1");
    // Undo brings the original sections back.
    assert!(ed.undo());
    assert_eq!(ed.doc.sections().len(), 2);
    assert!(ed.doc.final_section.headers.is_empty());

    // A whole-paragraph selection (Home, Shift+Down) behaves the same, and a section
    // with a header of its own keeps that one.
    let mut doc = linked_sections_doc();
    doc.headers_footers.push(header(HfType::Header, "H2"));
    doc.final_section.headers = refs(2);
    let mut ed = Editor::new(doc);
    ed.sel = Selection {
        anchor: at(1, 0),
        focus: at(2, 0),
        affinity: Default::default(),
        cells: None,
    };
    ed.delete(aw_edit::DeleteKind::Forward);
    check(&ed);
    assert_eq!(texts(&ed), vec!["one", "two", "last"]);
    let fin = &ed.doc.final_section;
    assert_eq!(fin.headers.len(), 1);
    assert_eq!(
        hf_text(&ed.doc, fin.headers[0].id),
        "H2",
        "its own header wins"
    );
    assert_eq!(
        hf_text(&ed.doc, fin.footers[0].id),
        "F1",
        "the linked footer stays"
    );
}

#[test]
fn cutting_a_linked_section_break_and_pasting_it_back_relinks_the_section() {
    let original = linked_sections_doc();
    let mut ed = Editor::new(original.clone());
    ed.sel = Selection {
        anchor: at(1, 0),
        focus: at(2, 0),
        affinity: Default::default(),
        cells: None,
    };
    let frag = via_clipboard(ed.cut().unwrap());
    assert_eq!(hf_text(&ed.doc, ed.doc.final_section.headers[0].id), "H1");
    ed.paste(&frag, PasteMode::KeepSource);
    check(&ed);
    assert_eq!(
        texts(&ed),
        vec!["one", "End of section one.", "two", "last"]
    );
    assert_eq!(ed.doc.headers_footers.len(), 2, "no copies were added");
    let secs = ed.doc.sections();
    assert_eq!(secs.len(), 2);
    assert_eq!(hf_text(&ed.doc, secs[0].1.headers[0].id), "H1");
    assert_eq!(hf_text(&ed.doc, secs[0].1.footers[0].id), "F1");
    assert!(
        secs[1].1.headers.is_empty() && secs[1].1.footers.is_empty(),
        "the last section links to the previous one again"
    );
}

/// A body paragraph "Body with note" + footnote 1 reference, with a comment on "Body".
fn noted_doc() -> Document {
    let mut doc = doc_with_paragraphs(&["Body with note", "second"]);
    {
        let p = body_paragraph_mut(&mut doc, 0);
        let n = p.text.len() as u32;
        p.text.push(aw_model::CH_OBJECT);
        p.spans.push(aw_model::Span::new(3, RunProps::default()));
        p.objects
            .push(aw_model::InlineObject::FootnoteRef(NoteId(1)));
        p.normalize();
        assert_eq!(p.len(), n + 3);
    }
    doc.footnotes.push(Note {
        id: NoteId(1),
        kind: NoteKind::Footnote,
        special: None,
        story: Story::from_blocks(vec![Block::Paragraph(para("FN text"))]),
    });
    doc.headers_footers = vec![header(HfType::Header, "")];
    doc.final_section.headers = refs(0);
    let mut doc = with_comments(doc, &[(0, "Note on Body")]);
    anchor(&mut doc, 0, 0, 4, 0);
    doc
}

fn story_objects_and_markers(st: &Story) -> (usize, usize) {
    let paras: Vec<&aw_model::Paragraph> =
        st.blocks.iter().filter_map(|b| b.as_paragraph()).collect();
    let notes = paras
        .iter()
        .flat_map(|p| p.objects.iter())
        .filter(|o| {
            matches!(
                o,
                aw_model::InlineObject::FootnoteRef(_) | aw_model::InlineObject::EndnoteRef(_)
            )
        })
        .count();
    let comments = paras
        .iter()
        .flat_map(|p| p.markers.iter())
        .filter(|m| {
            matches!(
                m.kind,
                MarkerKind::CommentStart { .. }
                    | MarkerKind::CommentEnd { .. }
                    | MarkerKind::CommentRef { .. }
            )
        })
        .count();
    (notes, comments)
}

#[test]
fn pasting_into_a_header_drops_note_references_and_comments() {
    let mut ed = Editor::new(noted_doc());
    ed.select_all();
    let frag = via_clipboard(ed.copy().unwrap());
    let comments_before = aw_docx::package::comment_ids(&ed.doc);
    let notes_before = ed.doc.footnotes.len();
    ed.enter_story(StoryId::HeaderFooter(HfId(0)));
    ed.paste(&frag, PasteMode::KeepSource);
    let hf = &ed.doc.headers_footers[0].story;
    let texts: Vec<String> = hf
        .blocks
        .iter()
        .filter_map(|b| b.as_paragraph())
        .map(|p| p.text.clone())
        .collect();
    assert_eq!(
        texts,
        vec!["Body with note", "second"],
        "the text is pasted"
    );
    assert_eq!(story_objects_and_markers(hf), (0, 0), "no note or comment");
    assert_eq!(
        ed.doc.footnotes.len(),
        notes_before,
        "no note body was added"
    );
    assert_eq!(aw_docx::package::comment_ids(&ed.doc), comments_before);
    let bytes = aw_docx::write_docx(&ed.doc).unwrap();
    let back = aw_docx::read_docx(&bytes).unwrap().0;
    let h = back.final_section.headers[0].id;
    assert_eq!(
        story_objects_and_markers(&back.header_footer(h).unwrap().story),
        (0, 0)
    );
}

#[test]
fn pasting_a_note_reference_into_a_note_drops_it() {
    let mut ed = Editor::new(noted_doc());
    ed.select_all();
    let frag = via_clipboard(ed.copy().unwrap());
    let notes_before = ed.doc.footnotes.len();
    ed.enter_story(StoryId::Footnote(NoteId(1)));
    ed.move_caret(aw_edit::Move::DocEnd, false, &no_layout());
    ed.paste(&frag, PasteMode::KeepSource);
    let note = ed.doc.footnotes.iter().find(|n| n.id == NoteId(1)).unwrap();
    let (notes, comments) = story_objects_and_markers(&note.story);
    assert_eq!(notes, 0, "a note never holds another note's reference");
    assert_eq!(comments, 3, "comments are allowed in notes (Word)");
    assert_eq!(ed.doc.footnotes.len(), notes_before);
}

/// Comment 0 on "alpha beta" with reply 1 (a reference mark only, at the end of the
/// parent's range, as some programs write replies); commentsExtended links them.
fn threaded_doc(reply_at: u32) -> Document {
    let mut doc = doc_with_paragraphs(&["alpha beta gamma delta"]);
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:comments xmlns:w="{W}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml"><w:comment w:id="0" w:author="A"><w:p w14:paraId="10000001"><w:r><w:t>Parent</w:t></w:r></w:p></w:comment><w:comment w:id="1" w:author="B"><w:p w14:paraId="10000002"><w:r><w:t>Reply</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let ext = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w15:commentsEx xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"><w15:commentEx w15:paraId="10000001" w15:done="0"/><w15:commentEx w15:paraId="10000002" w15:paraIdParent="10000001" w15:done="1"/></w15:commentsEx>"#;
    let pkg = Arc::make_mut(&mut doc.package);
    for (name, ct, rel, target, data) in [
        (
            "word/comments.xml",
            aw_docx::package::CT_COMMENTS,
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments",
            "comments.xml",
            xml,
        ),
        (
            "word/commentsExtended.xml",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.commentsExtended+xml",
            "http://schemas.microsoft.com/office/2011/relationships/commentsExtended",
            "commentsExtended.xml",
            ext.to_owned(),
        ),
    ] {
        pkg.parts.push(PassthroughPart {
            name: name.into(),
            content_type: ct.into(),
            data: Arc::from(data.into_bytes()),
        });
        pkg.doc_rels.push(Relationship {
            id: format!("rId9{}", pkg.doc_rels.len()),
            rel_type: rel.into(),
            target: target.into(),
            external: false,
        });
    }
    anchor(&mut doc, 0, 0, 10, 0);
    let p = body_paragraph_mut(&mut doc, 0);
    p.markers.push(Marker {
        offset: reply_at,
        kind: MarkerKind::CommentRef { id: 1 },
    });
    p.markers.sort_by_key(|m| m.offset);
    doc
}

fn anchored_ids(doc: &Document) -> BTreeSet<i64> {
    comment_anchors(doc)
        .into_iter()
        .filter_map(|(_, _, k)| match k {
            MarkerKind::CommentStart { id }
            | MarkerKind::CommentEnd { id }
            | MarkerKind::CommentRef { id } => Some(id),
            _ => None,
        })
        .collect()
}

#[test]
fn a_reply_stays_with_its_thread_when_text_is_deleted() {
    assert_eq!(
        aw_docx::package::comment_parents(&threaded_doc(10)),
        std::collections::BTreeMap::from([(1, 0)])
    );
    // "ta gam" holds the reply's only mark and the end of the parent's range: the
    // parent stays (it starts outside), and so does its reply.
    let mut ed = editor_for(threaded_doc(10), (0, 0));
    ed.sel = Selection {
        anchor: at(0, 8),
        focus: at(0, 14),
        affinity: Default::default(),
        cells: None,
    };
    ed.delete(aw_edit::DeleteKind::Forward);
    check(&ed);
    assert_eq!(texts(&ed), vec!["alpha bema delta"]);
    assert_eq!(anchored_ids(&ed.doc), BTreeSet::from([0, 1]));
    let back = reopen(&ed.doc);
    assert_eq!(aw_docx::package::comment_ids(&back), BTreeSet::from([0, 1]));
    // Deleting the whole parent range deletes the thread, even a reply marked elsewhere.
    let mut ed = editor_for(threaded_doc(20), (0, 0));
    ed.sel = Selection {
        anchor: at(0, 0),
        focus: at(0, 11),
        affinity: Default::default(),
        cells: None,
    };
    ed.delete(aw_edit::DeleteKind::Forward);
    check(&ed);
    assert!(
        anchored_ids(&ed.doc).is_empty(),
        "{:?}",
        comment_anchors(&ed.doc)
    );
    let back = reopen(&ed.doc);
    assert!(aw_docx::package::comment_ids(&back).is_empty());
}

/// "Box: " + a VML text box whose text carries comment 9.
fn textbox_comment_doc() -> Document {
    let doc = doc_with_paragraphs(&["Box: ", "after"]);
    let mut doc = with_comments(doc, &[(9, "In the box")]);
    let p = body_paragraph_mut(&mut doc, 0);
    p.text.push(aw_model::CH_OBJECT);
    p.spans.push(aw_model::Span::new(3, RunProps::default()));
    p.objects.push(aw_model::InlineObject::Opaque {
        xml: OpaqueXml {
            xml: r#"<w:pict><v:shape id="_x0000_s1026" style="width:100pt;height:40pt"><v:textbox><w:txbxContent><w:p><w:commentRangeStart w:id="9"/><w:r><w:t>boxed</w:t></w:r><w:commentRangeEnd w:id="9"/><w:r><w:commentReference w:id="9"/></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict>"#.into(),
            ns: vec![
                ("w".into(), W.into()),
                ("v".into(), "urn:schemas-microsoft-com:vml".into()),
            ],
            after: None,
            rel_ids: Vec::new(),
        },
        fallback_image: None,
        anchored: false,
        drawing: Default::default(),
    });
    p.normalize();
    doc
}

fn object_comment_ids(doc: &Document) -> Vec<i64> {
    doc.body
        .blocks
        .iter()
        .filter_map(|b| b.as_paragraph())
        .flat_map(|p| p.objects.iter())
        .filter_map(|o| match o {
            aw_model::InlineObject::Opaque { xml, .. } => {
                Some(aw_docx::package::opaque_comment_ids(xml))
            }
            _ => None,
        })
        .flatten()
        .collect()
}

#[test]
fn a_copied_text_box_gets_its_own_comment() {
    let mut ed = Editor::new(textbox_comment_doc());
    assert_eq!(object_comment_ids(&ed.doc), vec![9, 9, 9]);
    ed.sel = Selection {
        anchor: at(0, 0),
        focus: at(1, 0),
        affinity: Default::default(),
        cells: None,
    };
    let frag = via_clipboard(ed.copy().unwrap());
    ed.sel = Selection::caret(at(1, 5));
    ed.paste(&frag, PasteMode::KeepSource);
    check(&ed);
    let ids = object_comment_ids(&ed.doc);
    assert_eq!(ids.len(), 6, "{ids:?}");
    assert_eq!(&ids[..3], &[9, 9, 9], "the original keeps its comment");
    let copy = ids[3];
    assert_ne!(copy, 9);
    assert!(ids[3..].iter().all(|&i| i == copy), "{ids:?}");
    assert_eq!(
        aw_docx::package::comment_ids(&ed.doc),
        BTreeSet::from([9, copy])
    );
    // Saved: one body per anchor set, no id twice.
    let back = reopen(&ed.doc);
    assert_eq!(
        aw_docx::package::comment_ids(&back),
        BTreeSet::from([9, copy])
    );
}

#[test]
fn deleting_a_text_box_deletes_its_comment() {
    let mut ed = Editor::new(textbox_comment_doc());
    ed.sel = Selection {
        anchor: at(0, 0),
        focus: at(1, 0),
        affinity: Default::default(),
        cells: None,
    };
    ed.delete(aw_edit::DeleteKind::Forward);
    check(&ed);
    assert_eq!(texts(&ed), vec!["after"]);
    let back = reopen(&ed.doc);
    assert!(
        aw_docx::package::comment_ids(&back).is_empty(),
        "no orphaned comment is saved"
    );
    // Cut and paste moves it under its own id.
    let mut ed = Editor::new(textbox_comment_doc());
    ed.sel = Selection {
        anchor: at(0, 0),
        focus: at(1, 0),
        affinity: Default::default(),
        cells: None,
    };
    let frag = via_clipboard(ed.cut().unwrap());
    ed.sel = Selection::caret(at(0, 5));
    ed.paste(&frag, PasteMode::KeepSource);
    assert_eq!(object_comment_ids(&ed.doc), vec![9, 9, 9]);
    assert_eq!(
        aw_docx::package::comment_ids(&reopen(&ed.doc)),
        BTreeSet::from([9])
    );
}

#[test]
fn a_copied_comment_thread_keeps_its_replies_and_resolved_state() {
    use aw_docx::package::{CommentState, comment_states};
    let mut ed = Editor::new(threaded_doc(10));
    let before = comment_states(&ed.doc);
    assert_eq!(
        before.get(&1),
        Some(&CommentState {
            parent: Some(0),
            done: true
        })
    );
    ed.sel = Selection {
        anchor: at(0, 0),
        focus: at(0, 22),
        affinity: Default::default(),
        cells: None,
    };
    // Through the system clipboard, as between windows.
    let frag = via_clipboard(ed.copy().unwrap());
    assert_eq!(
        comment_states(&frag.doc),
        before,
        "the fragment carries the thread"
    );
    ed.sel = Selection::caret(at(0, 22));
    ed.insert_break(aw_edit::BreakKind::Paragraph);
    ed.paste(&frag, PasteMode::KeepSource);
    check(&ed);
    let ids = aw_docx::package::comment_ids(&ed.doc);
    assert_eq!(ids, BTreeSet::from([0, 1, 2, 3]), "{ids:?}");
    let states = comment_states(&ed.doc);
    assert_eq!(
        states.get(&0),
        before.get(&0),
        "the original thread is unchanged"
    );
    assert_eq!(states.get(&1), before.get(&1));
    assert_eq!(states.get(&2), Some(&CommentState::default()));
    assert_eq!(
        states.get(&3),
        Some(&CommentState {
            parent: Some(2),
            done: true
        }),
        "the copied reply answers the copied parent"
    );
    // Paragraph ids stay unique, and the saved file says the same.
    let back = reopen(&ed.doc);
    assert_eq!(comment_states(&back), states);
}

#[test]
fn a_section_with_its_own_header_keeps_it_through_cut_and_paste() {
    // The last section refers to section 1's header part itself (not linked).
    let mut doc = linked_sections_doc();
    doc.final_section.headers = refs(0);
    let mut ed = Editor::new(doc);
    ed.select_all();
    let frag = via_clipboard(ed.cut().unwrap());
    ed.paste(&frag, PasteMode::KeepSource);
    check(&ed);
    let fin = &ed.doc.final_section;
    assert_eq!(fin.headers.len(), 1, "still a header of its own");
    assert_eq!(hf_text(&ed.doc, fin.headers[0].id), "H1");
    assert!(
        fin.footers.is_empty(),
        "the footer it took over is linked again"
    );
    let s1 = ed.doc.sections()[0].1.clone();
    assert_eq!(hf_text(&ed.doc, s1.headers[0].id), "H1");
    assert_eq!(hf_text(&ed.doc, s1.footers[0].id), "F1");
}

#[test]
fn cutting_a_reply_mark_without_its_parent_does_not_copy_the_reply() {
    // "ta gam" holds the end of the parent's range and the reply's only mark: the cut
    // keeps the thread where it is (the parent starts outside), so the pasted text
    // must not bring a second copy of the reply.
    let mut ed = editor_for(threaded_doc(10), (0, 0));
    ed.sel = Selection {
        anchor: at(0, 8),
        focus: at(0, 14),
        affinity: Default::default(),
        cells: None,
    };
    let frag = ed.cut().expect("cut");
    assert!(
        aw_docx::package::comment_ids(&frag.doc).is_empty(),
        "the fragment carries no comment"
    );
    let end = ed.doc.end_pos();
    ed.sel = Selection::caret(end);
    ed.paste(&via_clipboard(frag), PasteMode::KeepSource);
    check(&ed);
    assert_eq!(anchored_ids(&ed.doc), BTreeSet::from([0, 1]));
    let back = reopen(&ed.doc);
    assert_eq!(aw_docx::package::comment_ids(&back), BTreeSet::from([0, 1]));
    // A whole thread still travels with its text, replies included.
    let mut ed = editor_for(threaded_doc(5), (0, 0));
    ed.sel = Selection {
        anchor: at(0, 0),
        focus: at(0, 11),
        affinity: Default::default(),
        cells: None,
    };
    let frag = ed.copy().expect("copy");
    assert_eq!(
        aw_docx::package::comment_ids(&frag.doc),
        BTreeSet::from([0, 1])
    );
}

#[test]
fn text_clipboard_leaves_out_deleted_moved_and_hidden_text() {
    let rev = |is_move| Revision {
        kind: RevisionKind::Delete,
        id: Some(5),
        author: Some("R".into()),
        date: None,
        is_move,
    };
    let mut p = para_with_runs(&[
        ("P2 del: ", RunProps::default()),
        ("cat deleted ", italic()),
        (
            "moved ",
            RunProps {
                bold: Some(true),
                ..RunProps::default()
            },
        ),
        (
            "cat hidden ",
            RunProps {
                hidden: Some(true),
                ..RunProps::default()
            },
        ),
        ("end", RunProps::default()),
    ]);
    assert_eq!(p.spans.len(), 5);
    p.spans[1].rev = Some(Arc::new(rev(false)));
    p.spans[2].rev = Some(Arc::new(rev(true)));
    // A deleted paragraph mark joins the paragraph to the next one in the final view.
    let mut joined = para("first half ");
    joined.mark_rev = Some(Arc::new(rev(false)));
    let doc = doc_with_blocks(vec![
        Block::Paragraph(p),
        Block::Paragraph(joined),
        Block::Paragraph(para("second half")),
    ]);
    let mut ed = editor_for(doc, (0, 0));
    ed.select_all();
    let frag = ed.copy().expect("copy");
    assert_eq!(frag.plain_text, "P2 del: end\nfirst half second half\n");
    // Keep Text Only pastes what the text clipboard holds.
    let end = ed.doc.end_pos();
    ed.sel = Selection::caret(end);
    ed.paste(&frag, PasteMode::TextOnly);
    check(&ed);
    assert!(
        texts(&ed)
            .iter()
            .all(|t| !t.contains("cat deleted") || t.starts_with("P2"))
    );
    assert!(!texts(&ed).last().unwrap().contains("hidden"));
    // With hidden text shown, it is part of the copy.
    ed.options.show_hidden_text = true;
    ed.sel = Selection {
        anchor: at(0, 0),
        focus: at(0, bpara(&ed, 0).text.len() as u32),
        affinity: Default::default(),
        cells: None,
    };
    let frag = ed.copy().expect("copy");
    assert_eq!(frag.plain_text, "P2 del: cat hidden end");
}

#[test]
fn a_link_made_from_a_word_selection_leaves_the_trailing_space_out() {
    // Double-click selects "site " (the word and its space).
    let mut ed = editor_for(doc_with_paragraphs(&["Visit our site today"]), (0, 0));
    ed.sel = Selection {
        anchor: at(0, 10),
        focus: at(0, 15),
        affinity: Default::default(),
        cells: None,
    };
    ed.insert_hyperlink("https://example.com/", Some("home"));
    check(&ed);
    assert_eq!(texts(&ed), vec!["Visit our home today"]);
    let p = bpara(&ed, 0);
    let linked: String = p
        .spans_with_ranges()
        .filter(|(_, s)| s.link.is_some())
        .map(|(r, _)| p.text[r.start as usize..r.end as usize].to_owned())
        .collect();
    assert_eq!(linked, "home");
    // Unchanged text: the word becomes the link, its space stays plain.
    let mut ed = editor_for(doc_with_paragraphs(&["The grass grew tall"]), (0, 0));
    ed.sel = Selection {
        anchor: at(0, 10),
        focus: at(0, 15),
        affinity: Default::default(),
        cells: None,
    };
    ed.insert_hyperlink("https://example.com/", None);
    check(&ed);
    let p = bpara(&ed, 0);
    let linked: String = p
        .spans_with_ranges()
        .filter(|(_, s)| s.link.is_some())
        .map(|(r, _)| p.text[r.start as usize..r.end as usize].to_owned())
        .collect();
    assert_eq!(linked, "grew");
    assert_eq!(p.text, "The grass grew tall");
}

#[test]
fn typing_over_text_inside_a_link_keeps_it_in_the_link() {
    let text = "Recovery test text that must come back.";
    let mut ed = editor_for(doc_with_paragraphs(&[text]), (0, 0));
    ed.select_all();
    ed.insert_hyperlink("https://example.com/", None);
    ed.sel = Selection {
        anchor: at(0, 9),
        focus: at(0, 13),
        affinity: Default::default(),
        cells: None,
    };
    ed.type_text("Q");
    check(&ed);
    assert_eq!(texts(&ed), vec!["Recovery Q text that must come back."]);
    let p = bpara(&ed, 0);
    assert!(
        p.spans.iter().all(|s| s.link.is_some()),
        "one link: {:?}",
        p.spans
    );
    assert_eq!(
        ed.hyperlink_at(&at(0, 9)).and_then(|l| l.url),
        Some("https://example.com/".into())
    );
    // Replacing the whole link's text gives plain text, as before.
    let mut ed = editor_for(doc_with_paragraphs(&["a link b"]), (0, 0));
    ed.sel = Selection {
        anchor: at(0, 2),
        focus: at(0, 6),
        affinity: Default::default(),
        cells: None,
    };
    ed.insert_hyperlink("https://example.com/", None);
    ed.sel = Selection {
        anchor: at(0, 2),
        focus: at(0, 6),
        affinity: Default::default(),
        cells: None,
    };
    ed.type_text("Z");
    check(&ed);
    assert_eq!(texts(&ed), vec!["a Z b"]);
    assert!(bpara(&ed, 0).spans.iter().all(|s| s.link.is_none()));
}

#[test]
fn replace_all_leaves_a_selected_match_covering_its_replacement() {
    let mut ed = editor_for(doc_with_paragraphs(&["Step one and Step two"]), (0, 0));
    let opts = FindOptions::default();
    let hit = ed.find_next("Step", &opts, false).expect("found");
    assert_eq!(hit.range, 0..4);
    assert_eq!(ed.replace_all("Step", "Phase", &opts), 2);
    assert_eq!(texts(&ed), vec!["Phase one and Phase two"]);
    assert_eq!(ed.selected_text(), "Phase");
    ed.type_text("Go");
    assert_eq!(texts(&ed), vec!["Go one and Phase two"]);
    // A caret after the matches keeps its place in the text.
    let mut ed = editor_for(doc_with_paragraphs(&["cat cat dog"]), (0, 10));
    assert_eq!(ed.replace_all("cat", "tiger", &opts), 2);
    assert_eq!(ed.sel.focus.offset, 14);
    assert!(ed.sel.is_caret());
}

fn select(ed: &mut Editor, block: usize, from: u32, to: u32) {
    ed.sel = Selection {
        anchor: at(block, from),
        focus: at(block, to),
        affinity: Default::default(),
        cells: None,
    };
}

#[test]
fn replace_all_after_selecting_a_word_covers_the_whole_document() {
    // Double-click "quick" (the word and its space) and press Ctrl+H: Find what holds
    // the selection, and Replace All replaces it everywhere, not only the selected one.
    let mut ed = editor_for(
        doc_with_paragraphs(&["The quick brown fox", "The quick is quick."]),
        (0, 0),
    );
    let opts = FindOptions::default();
    select(&mut ed, 0, 4, 10);
    assert_eq!(ed.selected_text(), "quick ");
    let r = ed.replace_all_report("quick ", "slow ", &opts);
    assert_eq!(r.replaced, 2);
    assert!(!r.in_selection);
    assert_eq!(texts(&ed), vec!["The slow brown fox", "The slow is quick."]);
    // The selected match covers its replacement.
    assert_eq!(ed.selected_text(), "slow ");
}

#[test]
fn replace_all_in_a_selection_offers_the_rest_of_the_document() {
    let opts = FindOptions::default();
    // "brown " selected, "fox" typed over the seed: nothing in the selection, one match
    // in the rest; Replace All again replaces it (Word's "search the remainder").
    let mut ed = editor_for(
        doc_with_paragraphs(&["The quick brown fox", "a fox"]),
        (0, 0),
    );
    select(&mut ed, 0, 10, 16);
    let r = ed.replace_all_report("fox", "cat", &opts);
    assert_eq!(
        r,
        aw_edit::ReplaceAllReport {
            replaced: 0,
            in_selection: true,
            remaining: 2,
            remainder: false
        }
    );
    assert_eq!(texts(&ed), vec!["The quick brown fox", "a fox"]);
    let r = ed.replace_all_report("fox", "cat", &opts);
    assert_eq!((r.replaced, r.remainder, r.in_selection), (2, true, false));
    assert_eq!(texts(&ed), vec!["The quick brown cat", "a cat"]);
    assert_eq!(ed.selected_text(), "brown ");
    // Matches inside the selection go first, one undo step each time.
    let mut ed = editor_for(
        doc_with_paragraphs(&["one two one", "one more one"]),
        (0, 0),
    );
    select(&mut ed, 0, 0, 7);
    let r = ed.replace_all_report("one", "1", &opts);
    assert_eq!((r.replaced, r.remaining, r.in_selection), (1, 3, true));
    assert_eq!(texts(&ed), vec!["1 two one", "one more one"]);
    assert_eq!(ed.selected_text(), "1 two");
    let r = ed.replace_all_report("one", "1", &opts);
    assert_eq!((r.replaced, r.remainder), (3, true));
    assert_eq!(texts(&ed), vec!["1 two 1", "1 more 1"]);
    assert!(ed.undo());
    assert_eq!(texts(&ed), vec!["1 two one", "one more one"]);
    // Undo changed the document: the next Replace All is limited to the selection
    // again, as is one with a different search or after the selection moved.
    let r = ed.replace_all_report("one", "1", &opts);
    assert!(r.in_selection && !r.remainder);
    assert_eq!(r.replaced, 0);
    let r = ed.replace_all_report("more", "less", &opts);
    assert!(r.in_selection && !r.remainder);
    select(&mut ed, 1, 0, 3);
    let r = ed.replace_all_report("more", "less", &opts);
    assert!(r.in_selection && !r.remainder);
    assert_eq!(r.remaining, 1);
    assert_eq!(texts(&ed), vec!["1 two one", "one more one"]);
}

#[test]
fn answering_no_to_the_remainder_question_searches_the_selection_again() {
    let opts = FindOptions::default();
    let mut ed = editor_for(
        doc_with_paragraphs(&["a quick start", "quick quick", "the end quick"]),
        (0, 0),
    );
    select(&mut ed, 1, 0, 11);
    let r = ed.replace_all_report("quick", "slow", &opts);
    assert_eq!((r.replaced, r.remaining, r.in_selection), (2, 2, true));
    // No: the rest stays, and the same Replace All again searches the selection
    // (nothing left there) and asks again instead of replacing the rest.
    ed.decline_replace_remainder();
    let r = ed.replace_all_report("quick", "slow", &opts);
    assert_eq!(
        (r.replaced, r.remaining, r.in_selection, r.remainder),
        (0, 2, true, false)
    );
    assert_eq!(
        texts(&ed),
        vec!["a quick start", "slow slow", "the end quick"]
    );
    // Yes this time: the rest.
    let r = ed.replace_all_report("quick", "slow", &opts);
    assert_eq!((r.replaced, r.remainder), (2, true));
    assert_eq!(
        texts(&ed),
        vec!["a slow start", "slow slow", "the end slow"]
    );
}

#[test]
fn selected_table_cells_limit_replace_all() {
    let opts = FindOptions::default();
    let doc = doc_with_blocks(vec![
        text_table(&[
            &["Room booking", "Ana"],
            &["Catering", "Ben"],
            &["Projector", "Ana"],
        ]),
        Block::Paragraph(para("Ana again")),
    ]);
    let mut ed = editor_for(doc, (1, 0));
    // Both cells of the first row selected.
    let first = aw_model::DocPos::new(StoryId::Body, aw_model::BlockPath(vec![0, 0, 0, 0]), 0);
    let last = aw_model::DocPos::new(StoryId::Body, aw_model::BlockPath(vec![0, 0, 1, 0]), 3);
    ed.sel = Selection {
        anchor: first,
        focus: last,
        affinity: Default::default(),
        cells: Some(aw_model::CellRange {
            story: StoryId::Body,
            table: aw_model::BlockPath::top(0),
            first_row: 0,
            last_row: 0,
            first_col: 0,
            last_col: 1,
        }),
    };
    let r = ed.replace_all_report("Ana", "Anna", &opts);
    assert_eq!((r.replaced, r.remaining, r.in_selection), (1, 2, true));
    let cell = |r: usize, c: usize| {
        ed.doc.body.blocks[0].as_table().unwrap().rows[r].cells[c].blocks[0]
            .as_paragraph()
            .unwrap()
            .text
            .clone()
    };
    assert_eq!(
        (cell(0, 1), cell(2, 1)),
        ("Anna".to_owned(), "Ana".to_owned())
    );
    assert_eq!(texts(&ed)[1], "Ana again");
    // Yes to the remainder question: the rest of the document.
    let r = ed.replace_all_report("Ana", "Anna", &opts);
    assert_eq!((r.replaced, r.remainder), (2, true));
    let cell = |r: usize, c: usize| {
        ed.doc.body.blocks[0].as_table().unwrap().rows[r].cells[c].blocks[0]
            .as_paragraph()
            .unwrap()
            .text
            .clone()
    };
    assert_eq!(cell(2, 1), "Anna");
    assert_eq!(texts(&ed)[1], "Anna again");
}

#[test]
fn replace_all_with_paragraph_marks_keeps_the_selection_on_its_text() {
    // Select "Yy" in the second paragraph, then replace "aa" in the first with ^p: the
    // selection moves down with its paragraph, so typing replaces "Yy" (Word), not
    // text in the paragraph that now has its old index.
    let mut ed = editor_for(
        doc_with_paragraphs(&["xx aa one two three four", "second Yy end"]),
        (0, 0),
    );
    let opts = FindOptions::default();
    ed.find_next("Yy", &opts, false).expect("found");
    assert_eq!(ed.replace_all("aa", "^p", &opts), 1);
    assert_eq!(
        texts(&ed),
        vec!["xx ", " one two three four", "second Yy end"]
    );
    assert_eq!(ed.selected_text(), "Yy");
    ed.type_text("Z");
    check(&ed);
    assert_eq!(
        texts(&ed),
        vec!["xx ", " one two three four", "second Z end"]
    );
    // A caret after a match in the same paragraph follows it into the new paragraph,
    // and two ^p replacements in one paragraph add up.
    let mut ed = editor_for(doc_with_paragraphs(&["a-b-c tail", "next"]), (0, 7));
    assert_eq!(ed.replace_all("-", "^p", &opts), 2);
    assert_eq!(texts(&ed), vec!["a", "b", "c tail", "next"]);
    assert_eq!(ed.sel.focus.path, aw_model::BlockPath::top(2));
    assert_eq!(ed.sel.focus.offset, 3);
    ed.type_text("!");
    assert_eq!(texts(&ed), vec!["a", "b", "c t!ail", "next"]);
    // A selection in the last paragraph moves down by both added paragraphs.
    let mut ed = editor_for(doc_with_paragraphs(&["a-b-c", "pick me"]), (0, 0));
    ed.find_next("pick", &opts, false).expect("found");
    assert_eq!(ed.replace_all("-", "^p", &opts), 2);
    assert_eq!(ed.selected_text(), "pick");
    check(&ed);
}

#[test]
fn replace_all_reaches_text_boxes() {
    let doc = doc_with_paragraphs(&["Box: ", "AXW-WORD outside"]);
    let mut doc = doc;
    let p = body_paragraph_mut(&mut doc, 0);
    p.text.push(aw_model::CH_OBJECT);
    p.spans.push(aw_model::Span::new(3, RunProps::default()));
    // A DrawingML text box with its VML fallback, as Word writes it; a hidden run and
    // a tracked deletion inside it are not replaced.
    let body = |tag: &str| {
        format!(
            r#"<w:txbxContent><w:p><w:r><w:t xml:space="preserve">In AXW-WORD &amp; more </w:t></w:r><w:r><w:rPr><w:vanish/></w:rPr><w:t>AXW-WORD hidden</w:t></w:r><w:del w:id="3" w:author="R"><w:r><w:delText>AXW-WORD gone</w:delText></w:r></w:del><w:moveFromRangeStart w:id="4" w:name="move1"/><w:moveFrom w:id="5" w:author="R"><w:r><w:t>AXW-WORD moved away</w:t></w:r></w:moveFrom><w:moveFromRangeEnd w:id="4"/><w:r><w:t>{tag}</w:t></w:r></w:p></w:txbxContent>"#
        )
    };
    let xml = format!(
        r#"<mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wps:txbx>{}</wps:txbx></w:drawing></mc:Choice><mc:Fallback><w:pict><v:textbox>{}</v:textbox></w:pict></mc:Fallback></mc:AlternateContent>"#,
        body("axw-word"),
        body("axw-word")
    );
    p.objects.push(aw_model::InlineObject::Opaque {
        xml: OpaqueXml {
            xml,
            ns: vec![("w".into(), W.into())],
            after: None,
            rel_ids: Vec::new(),
        },
        fallback_image: None,
        anchored: true,
        drawing: Default::default(),
    });
    p.normalize();
    let mut ed = editor_for(doc, (1, 0));
    let n = ed.replace_all("AXW-WORD", "TBX<1>", &FindOptions::default());
    // The body word, and two in the text box (counted once for the box and its copy).
    assert_eq!(n, 3);
    assert_eq!(texts(&ed)[1], "TBX<1> outside");
    let aw_model::InlineObject::Opaque { xml, .. } = &bpara(&ed, 0).objects[0] else {
        panic!("object kept");
    };
    let xml = &xml.xml;
    assert_eq!(
        xml.matches("In TBX&lt;1&gt; &amp; more ").count(),
        2,
        "{xml}"
    );
    assert_eq!(xml.matches("<w:t>TBX&lt;1&gt;</w:t>").count(), 2, "{xml}");
    assert_eq!(
        xml.matches("AXW-WORD hidden").count(),
        2,
        "hidden text stays"
    );
    assert_eq!(
        xml.matches("AXW-WORD gone").count(),
        2,
        "deleted text stays"
    );
    assert_eq!(
        xml.matches("AXW-WORD moved away").count(),
        2,
        "moved-from text stays, as in the main text"
    );
    // One undo step brings everything back.
    ed.undo();
    assert_eq!(texts(&ed)[1], "AXW-WORD outside");
    let aw_model::InlineObject::Opaque { xml, .. } = &bpara(&ed, 0).objects[0] else {
        panic!("object kept");
    };
    assert_eq!(xml.xml.matches("In AXW-WORD &amp; more").count(), 2);
    check(&ed);
}
