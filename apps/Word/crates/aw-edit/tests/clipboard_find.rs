//! Clipboard fragments and paste modes (§10), find/replace (§13), headers/footers and
//! notes, word counts.

mod common;

use std::sync::Arc;

use aw_edit::{AutoCorrectOptions, Editor, FindOptions, Fragment, PasteMode, TableEdit, Toggle};
use aw_model::testing::*;
use aw_model::{
    Affinity, Block, BlockPath, DocPos, HdrFtrKind, Highlight, InlineObject, Justify, Note, NoteId,
    NoteKind, RunProps, Story, StoryId,
};
use common::*;

fn opts(match_case: bool, whole_word: bool, all_stories: bool) -> FindOptions {
    FindOptions {
        match_case,
        whole_word,
        all_stories,
        ..FindOptions::default()
    }
}

// --- copy -----------------------------------------------------------------------------------

#[test]
fn copy_partial_paragraph_is_open() {
    let ed = plain_editor(&["He[llo wo]rld"]);
    let f = ed.copy().unwrap();
    assert!(f.open_end);
    assert_eq!(f.plain_text, "llo wo");
    assert_eq!(f.doc.body.blocks.len(), 1);
    f.doc.check().unwrap();
    assert!(plain_editor(&["caret|"]).copy().is_none());
}

#[test]
fn copy_whole_paragraphs_carries_marks_and_labels() {
    let doc = with_list(
        doc_with_paragraphs(&["intro", "one", "two", "three"]),
        ListKind::Numbered,
        &[(1, 0), (2, 0), (3, 0)],
    );
    let mut ed = editor_for(doc, (2, 0));
    ed.set_caret(at(3, 5), Affinity::Downstream, true);
    let f = ed.copy().unwrap();
    // The list labels are the source's ("2.", "3."), not restarted. A drag over the
    // text does not include the final paragraph mark.
    assert_eq!(f.plain_text, "2.\ttwo\n3.\tthree");
    assert!(f.open_end);
    // The fragment is self-contained: its numbering and List Paragraph style travel.
    assert!(!f.doc.numbering.nums.is_empty());
    assert!(f.doc.styles.by_name("List Paragraph").is_some());
    assert!(f.doc.styles.by_name("Normal").is_some());
    f.doc.check().unwrap();
    // A paragraph selection (mark included) is closed.
    let mut ed = plain_editor(&["a", "b"]);
    ed.select_paragraph_at(&at(0, 0));
    let f = ed.copy().unwrap();
    assert!(!f.open_end);
    assert_eq!(f.plain_text, "a\n");
    // So is Select All, and the last paragraph's selection.
    ed.select_all();
    let f = ed.copy().unwrap();
    assert!(!f.open_end);
    assert_eq!(f.plain_text, "a\nb\n");
    ed.select_paragraph_at(&at(1, 0));
    assert!(!ed.copy().unwrap().open_end);
}

#[test]
fn copy_tables_and_cells() {
    let doc = doc_with_blocks(vec![
        Block::Paragraph(para("before")),
        text_table(&[&["a", "b", "c"], &["d", "e", "f"]]),
        Block::Paragraph(para("after")),
    ]);
    let mut ed = Editor::new(doc.clone());
    ed.select_all();
    let f = ed.copy().unwrap();
    assert_eq!(f.plain_text, "before\na\tb\tc\nd\te\tf\nafter\n");
    // A cell range copies as a sub-table.
    let mut ed = Editor::new(doc);
    ed.set_caret(
        DocPos::new(BODY, BlockPath(vec![1, 0, 1, 0]), 0),
        Affinity::Downstream,
        false,
    );
    ed.set_caret(
        DocPos::new(BODY, BlockPath(vec![1, 1, 2, 0]), 0),
        Affinity::Downstream,
        true,
    );
    let f = ed.copy().unwrap();
    assert_eq!(f.plain_text, "b\tc\ne\tf\n");
    let t = f.doc.body.blocks[0].as_table().unwrap();
    assert_eq!(t.grid.len(), 2);
    f.doc.check().unwrap();
}

// --- paste ----------------------------------------------------------------------------------

#[test]
fn paste_inline_and_smart_spacing() {
    let src = plain_editor(&["[word]"]);
    let f = src.copy().unwrap();
    let mut ed = plain_editor(&["one|two"]);
    ed.paste(&f, PasteMode::KeepSource);
    assert_eq!(texts(&ed), vec!["one word two"]);
    assert_eq!(caret(&ed), (0, 9));
    assert_eq!(ed.undo_label().as_deref(), Some("Undo Paste"));
    let mut ed = plain_editor(&["one |"]);
    ed.options.smart_cut_paste = false;
    ed.paste(&f, PasteMode::KeepSource);
    assert_eq!(texts(&ed), vec!["one word"]);
    // Cut fixes the double space at the seam.
    let mut ed = plain_editor(&["one [two] three"]);
    let cut = ed.cut().unwrap();
    assert_eq!(cut.plain_text, "two");
    assert_eq!(texts(&ed), vec!["one three"]);
    check(&ed);
}

#[test]
fn paste_paragraphs_splits_and_merges() {
    let mut src = plain_editor(&["fi[rst", "sec]ond"]);
    src.apply_style("heading 1");
    let f = src.copy().unwrap();
    assert!(f.open_end);
    let mut ed = plain_editor(&["AB|CD"]);
    ed.paste(&f, PasteMode::KeepSource);
    assert_eq!(texts(&ed), vec!["ABrst", "secCD"]);
    assert_eq!(
        style_name(&ed, 0),
        "Heading 1",
        "the first pasted paragraph's mark comes along"
    );
    assert_eq!(
        style_name(&ed, 1),
        "Normal",
        "the destination mark stays on the tail"
    );
    assert_eq!(caret(&ed), (1, 3));
    check(&ed);
    // Closed fragment at a paragraph start goes before it.
    let mut src = plain_editor(&["x", "y"]);
    src.select_paragraph_at(&at(0, 0));
    let f = src.copy().unwrap();
    let mut ed = plain_editor(&["|dest"]);
    ed.paste(&f, PasteMode::KeepSource);
    assert_eq!(texts(&ed), vec!["x", "dest"]);
    assert_eq!(caret(&ed), (1, 0));
    // Tables paste as tables.
    let mut src = Editor::new(doc_with_blocks(vec![
        text_table(&[&["a", "b"]]),
        Block::Paragraph(para("")),
    ]));
    src.set_caret(
        DocPos::new(BODY, BlockPath(vec![0, 0, 0, 0]), 0),
        Affinity::Downstream,
        false,
    );
    src.table_edit(TableEdit::SelectTable);
    let f = src.copy().unwrap();
    let mut ed = plain_editor(&["text|"]);
    ed.paste(&f, PasteMode::KeepSource);
    assert_eq!(texts(&ed), vec!["text", "<table>", ""]);
    check(&ed);
}

#[test]
fn pasted_drawings_draw_their_own_pictures() {
    use aw_model::drawing::{Drawing, DrawingSlot, Placement, Shape, ShapeKind, Xfrm};
    // Source: an unrelated picture first, then a drawing (group of two pictures) whose
    // fallback is its first picture. The destination already has other pictures, so the
    // ids change on the way.
    let mut sdoc = doc_with_paragraphs(&["floating \u{FFFC} here"]);
    let images = Arc::make_mut(&mut sdoc.images);
    let _unrelated = images.add(Arc::from(vec![9u8, 9, 9]), "png");
    let a = images.add(Arc::from(vec![1u8, 1]), "png");
    let b = images.add(Arc::from(vec![2u8, 2]), "png");
    let pic = |id| {
        Shape::new(
            ShapeKind::Picture {
                image: Some(id),
                crop: [0; 4],
            },
            Xfrm::default(),
        )
    };
    let drawing = Drawing {
        placement: Placement::Inline,
        cx: 12700,
        cy: 12700,
        effect: [0; 4],
        hidden: false,
        root: Shape::new(
            ShapeKind::Group {
                ch_off: (0, 0),
                ch_ext: (1, 1),
                children: vec![pic(a), pic(b)],
            },
            Xfrm::default(),
        ),
        complete: true,
    };
    body_paragraph_mut(&mut sdoc, 0)
        .objects
        .push(InlineObject::Opaque {
            xml: aw_model::OpaqueXml::default(),
            fallback_image: Some((a, 12700, 12700)),
            anchored: false,
            drawing: DrawingSlot::new(drawing),
        });
    let mut src = Editor::new(sdoc);
    src.select_all();
    let f = src.copy().unwrap();
    f.doc.check().unwrap();
    let bytes_of = |doc: &aw_model::Document, id: aw_model::ImageId| {
        doc.images.get(id).map(|e| e.bytes.to_vec())
    };
    let drawn = |doc: &aw_model::Document| -> Vec<Option<Vec<u8>>> {
        let paths = doc.body.paragraph_paths();
        let p = paths
            .iter()
            .filter_map(|x| doc.body.paragraph(x))
            .find(|p| p.text.starts_with("floating"))
            .expect("pasted paragraph");
        let Some(InlineObject::Opaque {
            drawing,
            fallback_image,
            ..
        }) = p.objects.first()
        else {
            panic!("object");
        };
        let mut out: Vec<Option<Vec<u8>>> = drawing
            .images()
            .into_iter()
            .map(|id| bytes_of(doc, id))
            .collect();
        out.push(fallback_image.and_then(|(id, _, _)| bytes_of(doc, id)));
        out
    };
    let want = vec![Some(vec![1u8, 1]), Some(vec![2u8, 2]), Some(vec![1u8, 1])];
    // In the fragment (images renumbered densely) ...
    assert_eq!(drawn(&f.doc), want);
    // ... and in a document that has pictures of its own.
    let mut ddoc = doc_with_paragraphs(&["existing", ""]);
    for k in 0..4u8 {
        Arc::make_mut(&mut ddoc.images).add(Arc::from(vec![50 + k; 3]), "png");
    }
    let mut dest = editor_for(ddoc, (1, 0));
    dest.paste(&f, PasteMode::KeepSource);
    check(&dest);
    assert_eq!(drawn(&dest.doc), want);
}

#[test]
fn paste_between_documents_maps_styles_lists_and_images() {
    // Source: a custom style, a list, an image and a footnote reference.
    let mut sdoc = doc_with_paragraphs(&["item", "styled \u{FFFC}"]);
    let mut custom = aw_model::Style::new("Fancy", "Fancy", aw_model::StyleKind::Paragraph);
    custom.based_on = Some("Normal".into());
    custom.para.jc = Some(Justify::Center);
    Arc::make_mut(&mut sdoc.styles).styles.push(custom);
    body_paragraph_mut(&mut sdoc, 1).props.style = Some("Fancy".into());
    let img = Arc::make_mut(&mut sdoc.images).add(Arc::from(vec![1u8, 2, 3]), "png");
    {
        let p = body_paragraph_mut(&mut sdoc, 1);
        p.objects.push(InlineObject::Image(aw_model::InlineImage {
            image: img,
            cx: 12700,
            cy: 12700,
            name: "Picture 1".into(),
            descr: None,
            original: None,
        }));
    }
    let sdoc = with_list(sdoc, ListKind::Bullet, &[(0, 0)]);
    let mut src = Editor::new(sdoc);
    src.select_all();
    let f = src.copy().unwrap();
    f.doc.check().unwrap();
    assert_eq!(f.doc.images.images.len(), 1);

    let mut dest = editor(&["existing", "|"]);
    let before_images = dest.doc.images.images.len();
    dest.paste(&f, PasteMode::KeepSource);
    check(&dest);
    assert_eq!(dest.doc.images.images.len(), before_images + 1);
    let fancy = dest
        .doc
        .styles
        .by_name("Fancy")
        .expect("style imported")
        .id
        .clone();
    let paths = dest.doc.body.paragraph_paths();
    let styled = paths
        .iter()
        .filter_map(|p| dest.doc.body.paragraph(p))
        .find(|p| p.text.starts_with("styled"))
        .unwrap();
    assert_eq!(styled.props.style.as_deref(), Some(fancy.as_str()));
    let Some(InlineObject::Image(i)) = styled.objects.first() else {
        panic!()
    };
    assert_eq!(
        dest.doc.images.get(i.image).unwrap().bytes.as_ref(),
        &[1, 2, 3]
    );
    let item = paths
        .iter()
        .filter_map(|p| dest.doc.body.paragraph(p))
        .find(|p| p.text == "item")
        .unwrap();
    let n = item.props.numbering.unwrap();
    assert!(
        dest.doc.numbering.level(n.num_id, 0).is_some(),
        "numbering copied"
    );
    // Pasting the same list twice into one document reuses the copied definition.
    let nums = dest.doc.numbering.nums.len();
    dest.paste(&f, PasteMode::KeepSource);
    assert_eq!(dest.doc.numbering.nums.len(), nums);
    check(&dest);
}

#[test]
fn same_document_copy_continues_the_list() {
    let doc = with_list(
        doc_with_paragraphs(&["one", "two", "after"]),
        ListKind::Numbered,
        &[(0, 0), (1, 0)],
    );
    let mut ed = editor_for(doc, (1, 0));
    ed.select_paragraph_at(&at(1, 0));
    let f = ed.copy().unwrap();
    ed.set_caret(at(2, 5), Affinity::Downstream, false);
    ed.paste(&f, PasteMode::KeepSource);
    let labels = list_labels(&ed.doc);
    assert_eq!(
        labels.iter().flatten().cloned().collect::<Vec<_>>(),
        vec!["1.", "2.", "3."]
    );
    check(&ed);
}

#[test]
fn merge_formatting_and_text_only() {
    let doc = doc_with_blocks(vec![Block::Paragraph(para_with_runs(&[
        ("bold", bold()),
        (
            " plain ",
            RunProps {
                highlight: Some(Highlight::Yellow),
                size: Some(40),
                ..RunProps::default()
            },
        ),
        ("tail", RunProps::default()),
    ]))]);
    let mut src = Editor::new(doc);
    src.apply_style("heading 1");
    src.select_all();
    let f = src.copy().unwrap();
    let mut ed = plain_editor(&["dest |"]);
    ed.paste(&f, PasteMode::Merge);
    // Select All included the final mark, so the paste ends with a paragraph break.
    assert_eq!(texts(&ed), vec!["dest bold plain tail", ""]);
    assert!(resolved_at(&ed, 0, 5).bold, "partial bold kept");
    let r = resolved_at(&ed, 0, 11);
    assert_eq!(
        (r.highlight, r.size),
        (None, 24),
        "other formatting dropped"
    );
    assert_eq!(style_name(&ed, 0), "Normal");
    // Keep Text Only: plain text with the destination formatting.
    let mut ed = plain_editor(&["dest |"]);
    ed.paste(&f, PasteMode::TextOnly);
    // Select All included the final mark: its line break comes along.
    assert_eq!(texts(&ed), vec!["dest bold plain tail", ""]);
    assert!(!resolved_at(&ed, 0, 5).bold);
    check(&ed);
}

#[test]
fn paste_text_lines_become_paragraphs() {
    let doc = styled(doc_with_paragraphs(&["ab"]), 0, "heading 2");
    let mut ed = editor_for(doc, (0, 1));
    ed.paste_text("x\r\ny\tz\u{1}\nlast");
    assert_eq!(texts(&ed), vec!["ax", "y\tz", "lastb"]);
    assert_eq!(style_name(&ed, 1), "Heading 2");
    assert_eq!(caret(&ed), (2, 4));
    assert!(ed.undo());
    assert_eq!(texts(&ed), vec!["ab"]);
    let f = Fragment::from_plain_text("p\nq");
    assert!(f.open_end);
    let mut ed = plain_editor(&["|"]);
    ed.paste(&f, PasteMode::KeepSource);
    assert_eq!(texts(&ed), vec!["p", "q"]);
}

#[test]
fn fragment_html_is_semantic() {
    let doc = doc_with_blocks(vec![
        Block::Paragraph(para_with_runs(&[
            ("Bold", bold()),
            (" <&> ", RunProps::default()),
        ])),
        text_table(&[&["c1", "c2"]]),
        Block::Paragraph(para("item")),
    ]);
    let doc = with_list(styled(doc, 0, "heading 2"), ListKind::Bullet, &[(2, 0)]);
    let mut ed = Editor::new(doc);
    ed.select_all();
    ed.set_caret(at(2, 4), Affinity::Downstream, true);
    let f = ed.copy().unwrap();
    let html = f.to_html();
    assert!(html.contains("<h2"), "{html}");
    assert!(html.contains("<b>"));
    assert!(html.contains("&lt;&amp;&gt;"));
    assert!(html.contains("<table"));
    assert!(html.contains("<ul><li"));
    assert!(html.contains("<!--StartFragment-->"));
}

#[test]
fn fragment_docx_round_trip() {
    let doc = with_list(
        doc_with_paragraphs(&["one", "two"]),
        ListKind::Numbered,
        &[(0, 0), (1, 0)],
    );
    let mut ed = Editor::new(doc);
    ed.set_caret(at(0, 0), Affinity::Downstream, false);
    ed.set_caret(at(1, 2), Affinity::Downstream, true);
    let f = ed.copy().unwrap();
    assert!(f.open_end);
    let bytes = f.to_docx_bytes().expect("writes");
    let back = Fragment::from_docx_bytes(&bytes).expect("reads");
    assert!(back.open_end);
    assert_eq!(back.plain_text, "1.\tone\n2.\ttw");
    let mut dest = plain_editor(&["X|Y"]);
    dest.paste(&back, PasteMode::KeepSource);
    assert_eq!(texts(&dest), vec!["Xone", "twY"]);
    check(&dest);
    // Closed fragments stay closed.
    ed.select_paragraph_at(&at(0, 0));
    let f = ed.copy().unwrap();
    let back = Fragment::from_docx_bytes(&f.to_docx_bytes().unwrap()).unwrap();
    assert!(!back.open_end);
    assert!(Fragment::from_docx_bytes(b"not a zip").is_err());
}

// --- find / replace ---------------------------------------------------------------------------

#[test]
fn find_all_options() {
    let ed = plain_editor(&["The cat. Concatenate CAT", "cat"]);
    assert_eq!(ed.find_all("cat", &FindOptions::default()).len(), 4);
    assert_eq!(ed.find_all("cat", &opts(true, false, false)).len(), 3);
    assert_eq!(ed.find_all("cat", &opts(false, true, false)).len(), 3);
    assert!(ed.find_all("", &FindOptions::default()).is_empty());
    assert!(ed.find_all("^p", &FindOptions::default()).is_empty());
    let h = &ed.find_all("cat", &FindOptions::default())[3];
    assert_eq!((h.path.clone(), h.range.clone()), (BlockPath::top(1), 0..3));
}

#[test]
fn find_next_wraps_and_goes_backwards() {
    let mut ed = plain_editor(&["a x b", "x c |x"]);
    let o = FindOptions::default();
    let h = ed.find_next("x", &o, false).unwrap();
    assert_eq!((h.path.top_index(), h.range.start), (1, 4));
    assert_eq!(ed.selected_text(), "x");
    let h = ed.find_next("x", &o, false).unwrap();
    assert_eq!((h.path.top_index(), h.range.start), (0, 2), "wrapped");
    let h = ed.find_next("x", &o, true).unwrap();
    assert_eq!(
        (h.path.top_index(), h.range.start),
        (1, 4),
        "backwards wraps to the end"
    );
    let h = ed.find_next("x", &o, true).unwrap();
    assert_eq!((h.path.top_index(), h.range.start), (1, 0));
    assert!(ed.find_next("zzz", &o, false).is_none());
}

#[test]
fn replace_next_and_all() {
    let doc = doc_with_blocks(vec![Block::Paragraph(para_with_runs(&[
        ("cat ", bold()),
        ("Cat CAT", RunProps::default()),
    ]))]);
    let mut ed = editor_for(doc, (0, 0));
    let o = FindOptions::default();
    // Not on a match: just finds.
    ed.replace_next("cat", "dog", &o);
    assert_eq!(texts(&ed), vec!["cat Cat CAT"]);
    ed.replace_next("cat", "dog", &o);
    assert_eq!(texts(&ed), vec!["dog Cat CAT"]);
    assert!(
        resolved_at(&ed, 0, 0).bold,
        "replacement keeps the match's formatting"
    );
    assert_eq!(ed.selected_text(), "Cat");
    let n = ed.replace_all("cat", "dog", &o);
    assert_eq!(n, 2);
    assert_eq!(texts(&ed), vec!["dog Dog DOG"], "case adapted");
    assert_eq!(ed.undo_label().as_deref(), Some("Undo Replace All"));
    assert!(ed.undo());
    assert_eq!(texts(&ed), vec!["dog Cat CAT"]);
    // Special codes and paragraph breaks.
    let mut ed = plain_editor(&["a,b,c"]);
    assert_eq!(ed.replace_all(",", "^p", &o), 2);
    assert_eq!(texts(&ed), vec!["a", "b", "c"]);
    let mut ed = plain_editor(&["x y"]);
    ed.replace_all("x", "[^&]^t", &o);
    assert_eq!(texts(&ed), vec!["[x]\t y"]);
    // In a selection only.
    let mut ed = plain_editor(&["[a a] a"]);
    assert_eq!(ed.replace_all("a", "b", &o), 2);
    assert_eq!(texts(&ed), vec!["b b a"]);
    check(&ed);
}

// --- stories ----------------------------------------------------------------------------------

#[test]
fn header_and_footer_editing() {
    let mut ed = plain_editor(&["bo|dy"]);
    let story = ed.edit_header_footer(false, HdrFtrKind::Default);
    assert_eq!(ed.sel.focus.story, story);
    assert!(ed.selection_format().in_header_footer);
    assert_eq!(ed.doc.headers_footers.len(), 1);
    assert_eq!(
        ed.doc.final_section.header_ref(HdrFtrKind::Default),
        Some(aw_model::HfId(0))
    );
    let StoryId::HeaderFooter(id) = story else {
        panic!()
    };
    let hp = ed.doc.headers_footers[id.0 as usize]
        .story
        .paragraph(&BlockPath::top(0))
        .unwrap();
    assert_eq!(
        ed.doc
            .paragraph_style_name(hp.props.style.as_deref().unwrap()),
        "Header"
    );
    ed.type_text("Head");
    ed.select_all();
    assert_eq!(ed.selected_text(), "Head", "Ctrl+A stays in the story");
    // Opening it again reuses the part; leaving restores the body caret.
    ed.enter_story(BODY);
    assert_eq!(caret(&ed), (0, 2));
    assert_eq!(ed.edit_header_footer(false, HdrFtrKind::Default), story);
    assert_eq!(ed.doc.headers_footers.len(), 1);
    // First-page footer turns on Different First Page.
    ed.enter_story(BODY);
    ed.edit_header_footer(true, HdrFtrKind::First);
    assert!(ed.doc.final_section.title_page);
    ed.enter_story(BODY);
    ed.edit_header_footer(true, HdrFtrKind::Even);
    assert!(ed.doc.settings.even_and_odd_headers);
    check(&ed);
    // Find with all stories sees the header.
    ed.enter_story(BODY);
    assert_eq!(ed.find_all("Head", &opts(false, false, true)).len(), 1);
    assert_eq!(ed.find_all("Head", &opts(false, false, false)).len(), 0);
    let hit = ed
        .find_next("Head", &opts(false, false, true), false)
        .unwrap();
    assert_eq!(hit.story, story);
    assert_eq!(ed.sel.focus.story, story);
}

#[test]
fn page_numbers_in_footer() {
    let mut ed = plain_editor(&["body"]);
    ed.insert_page_number(true, Justify::Center);
    let StoryId::HeaderFooter(id) = ed.sel.focus.story else {
        panic!("in the footer")
    };
    let hf = &ed.doc.headers_footers[id.0 as usize];
    assert_eq!(hf.kind, aw_model::HfType::Footer);
    let p = hf.story.paragraph(&BlockPath::top(0)).unwrap();
    assert_eq!(p.props.jc, Some(Justify::Center));
    assert!(
        matches!(&p.objects[0], InlineObject::Field { kind: aw_model::FieldKind::Page, instr, .. } if instr.contains("PAGE"))
    );
    assert_eq!(
        ed.doc.final_section.footer_ref(HdrFtrKind::Default),
        Some(id)
    );
    // Again: a second paragraph, not a second footer.
    ed.enter_story(BODY);
    ed.insert_page_number(true, Justify::Right);
    assert_eq!(ed.doc.headers_footers.len(), 1);
    assert_eq!(ed.doc.headers_footers[0].story.blocks.len(), 2);
    check(&ed);
    // All of it is one undo step per command.
    while ed.undo() {}
    assert!(ed.doc.headers_footers.is_empty());
}

#[test]
fn editing_notes() {
    let mut doc = doc_with_paragraphs(&["text"]);
    doc.footnotes.push(Note {
        id: NoteId(1),
        kind: NoteKind::Footnote,
        special: None,
        story: Story::from_blocks(vec![Block::Paragraph(para("note text"))]),
    });
    let mut ed = Editor::new(doc);
    ed.autocorrect = AutoCorrectOptions::none();
    ed.enter_story(StoryId::Footnote(NoteId(1)));
    ed.move_caret(aw_edit::Move::DocEnd, false, &no_layout());
    ed.type_text("!");
    ed.toggle(Toggle::Bold);
    assert_eq!(
        ed.doc.footnotes[0]
            .story
            .paragraph(&BlockPath::top(0))
            .unwrap()
            .text,
        "note text!"
    );
    ed.enter_story(StoryId::Footnote(NoteId(42)));
    assert_eq!(
        ed.sel.focus.story,
        StoryId::Footnote(NoteId(1)),
        "unknown stories are ignored"
    );
    check(&ed);
}

// --- counts -----------------------------------------------------------------------------------

#[test]
fn word_and_character_counts() {
    let doc = doc_with_blocks(vec![
        Block::Paragraph(para("Hello, world. One\ttwo")),
        Block::Paragraph(para("")),
        Block::Paragraph(para_with_runs(&[
            ("visible ", RunProps::default()),
            (
                "hidden",
                RunProps {
                    hidden: Some(true),
                    ..RunProps::default()
                },
            ),
        ])),
        text_table(&[&["cell words", "x"]]),
    ]);
    let mut ed = Editor::new(doc);
    let c = ed.counts(None, false);
    assert_eq!(c.words, 4 + 1 + 3);
    assert_eq!(c.paragraphs, 4, "empty paragraphs do not count");
    assert_eq!(c.chars_no_spaces, 18 + 7 + 10);
    assert_eq!(c.chars_with_spaces, 21 + 8 + 11);
    assert_eq!((c.pages, c.lines), (0, 0));
    ed.select_word_at(&at(0, 0));
    let c = ed.counts(None, true);
    assert_eq!(c.words, 1);
    let layout = {
        let fonts = aw_text::FontSystem::new();
        aw_layout::Layouter::new().layout(&ed.doc, &fonts, &aw_layout::LayoutOptions::default())
    };
    let c = ed.counts(Some(&layout), false);
    assert_eq!(c.pages, 1);
    assert!(c.lines >= 4);
}

#[test]
fn replace_all_honours_the_search_options() {
    // Match prefix: only the word that starts with "cat" (Word makes 1 replacement).
    let mut ed = editor(&["concat cat scatter|"]);
    let prefix = FindOptions {
        match_prefix: true,
        ..FindOptions::default()
    };
    assert_eq!(ed.replace_all("cat", "dog", &prefix), 1);
    assert_eq!(texts(&ed), vec!["concat dog scatter"]);
    // Match suffix.
    let mut ed = editor(&["concat cat scatter|"]);
    let suffix = FindOptions {
        match_suffix: true,
        ..FindOptions::default()
    };
    assert_eq!(ed.replace_all("cat", "dog", &suffix), 2);
    assert_eq!(texts(&ed), vec!["condog dog scatter"]);
    // Ignore punctuation / white space.
    let mut ed = editor(&["Ice, cream and ice cream.|"]);
    let loose = FindOptions {
        ignore_punctuation: true,
        ignore_white_space: true,
        ..FindOptions::default()
    };
    assert_eq!(ed.replace_all("icecream", "sorbet", &loose), 2);
    assert_eq!(texts(&ed), vec!["Sorbet and sorbet."]);
    // Wildcards, with groups in the replacement.
    let mut ed = editor(&["Smith John; Doe Jane|"]);
    let wild = FindOptions {
        use_wildcards: true,
        ..FindOptions::default()
    };
    assert_eq!(
        ed.replace_all("(<[A-Z][a-z]@>) (<[A-Z][a-z]@>)", "\\2 \\1", &wild),
        2
    );
    assert_eq!(texts(&ed), vec!["John Smith; Jane Doe"]);
    // Replace (one at a time) uses the same rules.
    let mut ed = editor(&["|cat concat"]);
    ed.find_next("cat", &suffix, false);
    ed.replace_next("cat", "dog", &suffix);
    ed.replace_next("cat", "dog", &suffix);
    assert_eq!(texts(&ed), vec!["dog condog"]);
}
