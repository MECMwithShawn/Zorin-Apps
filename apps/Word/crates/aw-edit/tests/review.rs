//! Regression tests for the problems found by the independent review: panics on
//! app-set cell ranges and absurd values, invalid structure from fragments, content
//! controls duplicated by new rows/cells, AutoCorrect losing formatting, typed text
//! landing in field results, and the Backspace indent rule.

mod common;

use std::sync::Arc;

use aw_edit::{BreakKind, DeleteKind, Editor, Fragment, Move, PasteMode, TableEdit};
use aw_model::testing::*;
use aw_model::{
    Affinity, Block, BlockPath, CellRange, DocPos, ImageId, InlineObject, Marker, MarkerKind, Note,
    NoteId, NoteKind, OpaqueXml, ParaProps, RunProps, Selection, StoryId, Table,
};
use common::*;

fn table0(ed: &Editor) -> &Table {
    ed.doc
        .body
        .blocks
        .iter()
        .find_map(|b| b.as_table())
        .expect("a table")
}

fn cells(table: usize, r: (usize, usize), c: (usize, usize)) -> CellRange {
    CellRange {
        story: StoryId::Body,
        table: BlockPath::top(table),
        first_row: r.0,
        last_row: r.1,
        first_col: c.0,
        last_col: c.1,
    }
}

fn cell_pos(t: u32, r: u32, c: u32, off: u32) -> DocPos {
    DocPos::new(StoryId::Body, BlockPath(vec![t, r, c, 0]), off)
}

fn wrap(after: &str) -> OpaqueXml {
    OpaqueXml {
        xml: "<w:sdt/>".into(),
        after: Some(after.into()),
        ..OpaqueXml::default()
    }
}

#[test]
fn app_set_cell_range_beyond_the_grid_is_clamped() {
    let doc = doc_with_blocks(vec![text_table(&[&["a", "b", "c"]])]);
    for op in [
        TableEdit::DistributeColumns,
        TableEdit::InsertColumnRight,
        TableEdit::InsertColumnLeft,
        TableEdit::DeleteColumns,
        TableEdit::MergeCells,
        TableEdit::SelectColumn,
    ] {
        let mut ed = Editor::new(doc.clone());
        ed.sel = Selection {
            anchor: cell_pos(0, 0, 0, 0),
            focus: cell_pos(0, 0, 0, 0),
            affinity: Affinity::Downstream,
            cells: Some(cells(0, (0, 0), (100, usize::MAX))),
        };
        ed.table_edit(op);
        check(&ed);
        let _ = ed.copy();
        let _ = ed.selection_format();
    }
    // The clamped range is the last grid column: Insert Right adds exactly one column.
    let mut ed = Editor::new(doc);
    ed.sel = Selection {
        anchor: cell_pos(0, 0, 0, 0),
        focus: cell_pos(0, 0, 0, 0),
        affinity: Affinity::Downstream,
        cells: Some(cells(0, (0, 0), (100, 200))),
    };
    ed.table_edit(TableEdit::InsertColumnRight);
    assert_eq!(table0(&ed).grid.len(), 4);
    assert_eq!(table0(&ed).rows[0].cells.len(), 4);
    check(&ed);
}

#[test]
fn indent_commands_never_overflow() {
    let mut doc = doc_with_paragraphs(&["text", "more"]);
    body_paragraph_mut(&mut doc, 0).props.ind_left = Some(i32::MAX);
    body_paragraph_mut(&mut doc, 1).props = ParaProps {
        ind_left: Some(i32::MAX - 5),
        ind_first_line: Some(i32::MAX),
        ..ParaProps::default()
    };
    let mut ed = Editor::new(doc);
    ed.set_caret(at(0, 0), Affinity::Downstream, false);
    ed.indent(true);
    let left = bpara(&ed, 0).props.ind_left.unwrap();
    assert!((0..=31680).contains(&left), "capped at 22 inches: {left}");
    ed.indent(false);
    assert!(bpara(&ed, 0).props.ind_left.unwrap() < left);
    // Tab at the start of a paragraph whose first line is already indented.
    ed.set_caret(at(1, 0), Affinity::Downstream, false);
    ed.tab(false);
    ed.tab(true);
    check(&ed);
}

#[test]
fn table_commands_with_huge_grid_widths() {
    let mut doc = doc_with_blocks(vec![text_table(&[&["a", "b"]])]);
    if let Block::Table(t) = Arc::make_mut(&mut doc.body.blocks[0]) {
        t.grid = vec![i32::MAX, i32::MAX];
    }
    let mut ed = Editor::new(doc);
    ed.set_caret(cell_pos(0, 0, 1, 0), Affinity::Downstream, false);
    for op in [
        TableEdit::InsertColumnRight,
        TableEdit::DistributeColumns,
        TableEdit::SelectRow,
        TableEdit::DistributeColumns,
    ] {
        ed.table_edit(op);
        check(&ed);
    }
    assert!(table0(&ed).grid.iter().all(|&w| w > 0));
    // A nested table in such a cell gets a sane width.
    ed.set_caret(cell_pos(0, 0, 0, 0), Affinity::Downstream, false);
    ed.insert_table(1, 2);
    check(&ed);
}

#[test]
fn paste_repairs_malformed_fragments() {
    let mut frag_doc = doc_with_blocks(vec![
        Block::Paragraph(para("before")),
        Block::Table(table(vec![])),
        Block::Table(table(vec![vec![cell(vec![]), cell(vec![])]])),
        Block::Paragraph(para("after")),
    ]);
    if let Block::Table(t) = Arc::make_mut(&mut frag_doc.body.blocks[2]) {
        t.rows[0].cells[0].blocks.clear();
    }
    let frag = Fragment {
        doc: frag_doc,
        open_end: false,
        plain_text: "before\nafter\n".into(),
    };
    for mode in [PasteMode::KeepSource, PasteMode::Merge] {
        let mut ed = plain_editor(&["x|y"]);
        ed.paste(&frag, mode);
        ed.doc.check().unwrap();
        check(&ed);
        assert!(
            ed.doc
                .body
                .blocks
                .iter()
                .filter_map(|b| b.as_table())
                .all(|t| !t.rows.is_empty())
        );
        assert!(ed.undo());
    }
}

#[test]
fn copying_a_cell_range_that_covers_no_cell_gives_nothing() {
    // One cell placed at grid column 2 (gridBefore 2): columns 0..=1 hold no cell.
    let mut t = table(vec![vec![cell(vec![Block::Paragraph(para("x"))])]]);
    t.grid = vec![1000, 1000, 1000];
    t.rows[0].props.grid_before = Some(2);
    let mut ed = Editor::new(doc_with_blocks(vec![Block::Table(t)]));
    let before = ed.doc.clone();
    ed.sel = Selection {
        anchor: cell_pos(0, 0, 0, 0),
        focus: cell_pos(0, 0, 0, 1),
        affinity: Affinity::Downstream,
        cells: Some(cells(0, (0, 0), (0, 1))),
    };
    assert!(ed.copy().is_none());
    assert!(ed.cut().is_none());
    assert!(ed.doc == before);
}

#[test]
fn new_rows_and_cells_do_not_copy_content_control_marks() {
    let mut doc = doc_with_blocks(vec![text_table(&[&["a", "b"]])]);
    if let Block::Table(t) = Arc::make_mut(&mut doc.body.blocks[0]) {
        t.rows[0].cells[1]
            .props
            .extra
            .push(wrap(aw_docx::conv::WRAP_CELL));
        t.rows[0].cells[1]
            .props
            .extra
            .push(OpaqueXml::new("<w:cnfStyle w:val=\"1\"/>"));
    }
    let wraps = |c: &aw_model::Cell| {
        c.props
            .extra
            .iter()
            .filter(|x| {
                x.after
                    .as_deref()
                    .is_some_and(|a| a.starts_with(aw_docx::conv::WRAP_PREFIX))
            })
            .count()
    };
    let mut ed = Editor::new(doc);
    // Tab in the last cell appends a row like the last one.
    ed.set_caret(cell_pos(0, 0, 1, 1), Affinity::Downstream, false);
    ed.tab(false);
    let t = table0(&ed);
    assert_eq!(t.rows.len(), 2);
    assert_eq!(
        wraps(&t.rows[1].cells[1]),
        0,
        "the control is not duplicated"
    );
    assert_eq!(
        t.rows[1].cells[1].props.extra.len(),
        1,
        "other cell properties are copied"
    );
    // Insert Column Right of the wrapped cell.
    ed.set_caret(cell_pos(0, 0, 1, 0), Affinity::Downstream, false);
    ed.table_edit(TableEdit::InsertColumnRight);
    let t = table0(&ed);
    assert_eq!(wraps(&t.rows[0].cells[1]), 1);
    assert_eq!(wraps(&t.rows[0].cells[2]), 0);
    let total: usize = t.rows.iter().flat_map(|r| r.cells.iter()).map(wraps).sum();
    assert_eq!(total, 1);
    check(&ed);
}

#[test]
fn splitting_a_wrapped_table_splits_its_content_control() {
    let mut doc = doc_with_blocks(vec![
        text_table(&[&["a"], &["b"], &["c"]]),
        Block::Paragraph(para("")),
    ]);
    if let Block::Table(t) = Arc::make_mut(&mut doc.body.blocks[0]) {
        t.props.extra.push(wrap(aw_docx::conv::WRAP_BLOCK));
        t.props.extra.push(wrap(aw_docx::conv::WRAP_BLOCK_END));
    }
    let mut ed = Editor::new(doc);
    ed.set_caret(cell_pos(0, 1, 0, 0), Affinity::Downstream, false);
    ed.insert_break(BreakKind::Column);
    let tables: Vec<&Table> = ed
        .doc
        .body
        .blocks
        .iter()
        .filter_map(|b| b.as_table())
        .collect();
    assert_eq!(tables.len(), 2);
    let marks = |t: &Table| -> Vec<String> {
        t.props
            .extra
            .iter()
            .filter_map(|x| x.after.clone())
            .collect()
    };
    assert_eq!(marks(tables[0]), vec![aw_docx::conv::WRAP_BLOCK.to_owned()]);
    assert_eq!(
        marks(tables[1]),
        vec![aw_docx::conv::WRAP_BLOCK_END.to_owned()]
    );
    check(&ed);
}

#[test]
fn autocorrect_keeps_the_formatting_of_unchanged_characters() {
    // "h" plain + "ello" bold: capitalising the sentence start changes only the "h".
    let doc = doc_with_blocks(vec![Block::Paragraph(para_with_runs(&[
        ("h", RunProps::default()),
        ("ello", bold()),
    ]))]);
    let mut ed = editor_for(doc, (0, 5));
    ed.type_text(" ");
    assert_eq!(bpara(&ed, 0).text, "Hello ");
    assert_eq!(run_at(&ed, 0, 0).bold, None);
    assert_eq!(run_at(&ed, 0, 1).bold, Some(true));
    assert_eq!(run_at(&ed, 0, 4).bold, Some(true));
    // A bookmark around the word survives a misspelling fix.
    let mut p = para("Say teh");
    p.markers = vec![
        Marker {
            offset: 4,
            kind: MarkerKind::BookmarkStart {
                id: 1,
                name: "w".into(),
            },
        },
        Marker {
            offset: 7,
            kind: MarkerKind::BookmarkEnd { id: 1 },
        },
    ];
    let mut ed = editor_for(doc_with_blocks(vec![Block::Paragraph(p)]), (0, 7));
    ed.type_text(" ");
    assert_eq!(bpara(&ed, 0).text, "Say the ");
    let m = &bpara(&ed, 0).markers;
    assert_eq!(
        (m[0].offset, m[1].offset),
        (4, 7),
        "bookmark still covers the word"
    );
    assert!(ed.undo());
    assert_eq!(bpara(&ed, 0).text, "Say teh ");
}

#[test]
fn typing_before_a_field_stays_outside_its_result() {
    let mut p = para("result tail");
    p.markers = vec![
        Marker {
            offset: 0,
            kind: MarkerKind::FieldBegin {
                instr: " DATE ".into(),
                extra: None,
            },
        },
        Marker {
            offset: 0,
            kind: MarkerKind::FieldSeparate,
        },
        Marker {
            offset: 6,
            kind: MarkerKind::FieldEnd,
        },
    ];
    let doc = doc_with_blocks(vec![Block::Paragraph(p)]);
    let mut ed = editor_for(doc.clone(), (0, 0));
    ed.autocorrect = aw_edit::AutoCorrectOptions::none();
    ed.type_text("On ");
    let p = bpara(&ed, 0);
    assert_eq!(p.text, "On result tail");
    let offsets: Vec<u32> = p.markers.iter().map(|m| m.offset).collect();
    assert_eq!(
        offsets,
        vec![3, 3, 9],
        "the field still holds exactly \"result\""
    );
    check(&ed);
    // Typing at the end of the result goes after the field end, too.
    ed.set_caret(at(0, 9), Affinity::Downstream, false);
    ed.type_text("!");
    let offsets: Vec<u32> = bpara(&ed, 0).markers.iter().map(|m| m.offset).collect();
    assert_eq!(offsets, vec![3, 3, 9]);
    // Typing over a selection that starts the result replaces text inside the field.
    let mut ed = editor_for(doc, (0, 0));
    ed.autocorrect = aw_edit::AutoCorrectOptions::none();
    ed.set_caret(at(0, 6), Affinity::Downstream, true);
    ed.type_text("x");
    let p = bpara(&ed, 0);
    assert_eq!(p.text, "x tail");
    check(&ed);
}

#[test]
fn backspace_steps_a_tab_indent_back_one_stop_at_a_time() {
    let mut doc = doc_with_paragraphs(&["first", "indented"]);
    body_paragraph_mut(&mut doc, 1).props.ind_left = Some(1440);
    let mut ed = editor_for(doc, (1, 0));
    ed.delete(DeleteKind::Backward);
    assert_eq!(bpara(&ed, 1).props.ind_left, Some(720));
    ed.delete(DeleteKind::Backward);
    assert_eq!(ed.doc.resolve_para(&bpara(&ed, 1).props, None).ind_left, 0);
    ed.delete(DeleteKind::Backward);
    assert_eq!(texts(&ed), vec!["firstindented"]);
    // Each step is its own undo record.
    assert!(ed.undo());
    assert!(ed.undo());
    assert_eq!(bpara(&ed, 1).props.ind_left, Some(720));
}

#[test]
fn pasted_note_ids_never_overflow() {
    // The destination already uses the largest footnote id.
    let mut dest = doc_with_paragraphs(&["x"]);
    dest.footnotes.push(Note {
        id: NoteId(i32::MAX),
        kind: NoteKind::Footnote,
        special: None,
        story: aw_model::Story::from_blocks(vec![Block::Paragraph(para("old note"))]),
    });
    let mut src = doc_with_paragraphs(&["ref"]);
    {
        let p = body_paragraph_mut(&mut src, 0);
        p.text.push(aw_model::CH_OBJECT);
        p.spans.push(aw_model::Span::new(3, RunProps::default()));
        p.objects.push(InlineObject::FootnoteRef(NoteId(1)));
    }
    src.footnotes.push(Note {
        id: NoteId(1),
        kind: NoteKind::Footnote,
        special: None,
        story: aw_model::Story::from_blocks(vec![Block::Paragraph(para("new note"))]),
    });
    let src_ed = {
        let mut e = Editor::new(src);
        e.select_all();
        e
    };
    let frag = src_ed.copy().expect("fragment");
    let mut ed = editor_for(dest, (0, 1));
    ed.paste(&frag, PasteMode::KeepSource);
    check(&ed);
    let ids: Vec<i32> = ed.doc.footnotes.iter().map(|n| n.id.0).collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert!(ids.iter().all(|&i| i > 0));
}

#[test]
fn html_uses_standard_image_mime_types() {
    let mut ed = plain_editor(&["|"]);
    ed.insert_image(b"<svg/>".to_vec(), "svg", (10.0, 10.0), "pic");
    ed.select_all();
    let html = ed.copy().unwrap().to_html();
    assert!(html.contains("data:image/svg+xml;base64,"), "{html}");
    let mut ed = plain_editor(&["|"]);
    ed.insert_image(vec![0xFF, 0xD8], "JPG", (10.0, 10.0), "pic");
    assert_eq!(ed.doc.images.get(ImageId(0)).unwrap().ext, "jpeg");
}

#[test]
fn select_line_validates_an_app_set_selection() {
    let mut ed = plain_editor(&["one", "two"]);
    ed.sel = Selection::caret(DocPos::new(
        StoryId::HeaderFooter(aw_model::HfId(9)),
        BlockPath(vec![7, 7]),
        u32::MAX,
    ));
    ed.select_line(&no_layout(), aw_layout::LineIdx { page: 3, line: 9 }, true);
    check(&ed);
}

#[test]
fn page_and_column_breaks_only_in_the_body() {
    let mut ed = plain_editor(&["body"]);
    let story = ed.edit_header_footer(false, aw_model::HdrFtrKind::Default);
    ed.type_text("Header");
    let before = ed.doc.clone();
    ed.insert_break(BreakKind::Page);
    ed.insert_break(BreakKind::Column);
    ed.insert_break(BreakKind::SectionNextPage);
    assert!(
        ed.doc == before,
        "Word allows no page/column/section break here"
    );
    assert_eq!(ed.sel.focus.story, story);
    // Line breaks and paragraphs are fine.
    ed.insert_break(BreakKind::Line);
    ed.insert_break(BreakKind::Paragraph);
    check(&ed);
}

#[test]
fn section_props_reach_every_selected_section_only() {
    let mut doc = doc_with_paragraphs(&["s1", "s2", "s3", "s4"]);
    for i in 0..3 {
        body_paragraph_mut(&mut doc, i).props.section =
            Some(Box::new(aw_model::SectionProps::letter()));
    }
    let mut ed = editor_for(doc, (1, 0));
    ed.set_caret(at(2, 1), Affinity::Downstream, true);
    ed.apply_section_props(&|s| s.margin_left = 777);
    let lefts: Vec<i32> = ed
        .doc
        .sections()
        .iter()
        .map(|(_, s)| s.margin_left)
        .collect();
    assert_eq!(lefts, vec![1440, 777, 777, 1440]);
    ed.set_caret(at(3, 0), Affinity::Downstream, false);
    ed.apply_section_props(&|s| s.margin_left = 1000);
    let lefts: Vec<i32> = ed
        .doc
        .sections()
        .iter()
        .map(|(_, s)| s.margin_left)
        .collect();
    assert_eq!(lefts, vec![1440, 777, 777, 1000]);
}

#[test]
fn title_and_sentence_case_across_runs() {
    let doc = doc_with_blocks(vec![Block::Paragraph(para_with_runs(&[
        ("the qu", bold()),
        ("ick fox. a dog", RunProps::default()),
    ]))]);
    let mut ed = editor_for(doc.clone(), (0, 0));
    ed.select_all();
    ed.change_case(aw_edit::CaseChange::Title);
    assert_eq!(bpara(&ed, 0).text, "The Quick Fox. A Dog");
    assert_eq!(run_at(&ed, 0, 5).bold, Some(true));
    assert_eq!(run_at(&ed, 0, 6).bold, None);
    let mut ed = editor_for(doc, (0, 0));
    ed.select_all();
    ed.change_case(aw_edit::CaseChange::Sentence);
    assert_eq!(bpara(&ed, 0).text, "The quick fox. A dog");
    check(&ed);
}

#[test]
fn typing_after_a_hyperlink_field_drops_the_link_style() {
    let mut doc = doc_with_paragraphs(&["link"]);
    let style = doc.ensure_builtin_style("Hyperlink");
    {
        let p = body_paragraph_mut(&mut doc, 0);
        p.spans[0].props = Arc::new(char_style(&style));
        p.markers = vec![
            Marker {
                offset: 0,
                kind: MarkerKind::FieldBegin {
                    instr: " HYPERLINK \"https://example.org\" ".into(),
                    extra: None,
                },
            },
            Marker {
                offset: 0,
                kind: MarkerKind::FieldSeparate,
            },
            Marker {
                offset: 4,
                kind: MarkerKind::FieldEnd,
            },
        ];
    }
    let mut ed = editor_for(doc, (0, 4));
    ed.autocorrect = aw_edit::AutoCorrectOptions::none();
    ed.type_text("x");
    assert_eq!(bpara(&ed, 0).text, "linkx");
    assert_eq!(run_at(&ed, 0, 4).style, None);
    assert_eq!(run_at(&ed, 0, 0).style.as_deref(), Some(style.as_str()));
    let end: Vec<u32> = bpara(&ed, 0).markers.iter().map(|m| m.offset).collect();
    assert_eq!(end, vec![0, 0, 4], "the field is not extended");
}

#[test]
fn paste_text_inside_a_link_is_plain() {
    let mut ed = plain_editor(&["see here"]);
    ed.set_caret(at(0, 4), Affinity::Downstream, false);
    ed.set_caret(at(0, 8), Affinity::Downstream, true);
    ed.insert_hyperlink("https://example.org", None);
    ed.set_caret(at(0, 6), Affinity::Downstream, false);
    ed.paste_text("XY");
    assert_eq!(bpara(&ed, 0).text, "see heXYre");
    let p = bpara(&ed, 0);
    let i = p.span_index_at(6).unwrap();
    assert!(p.spans[i].link.is_none());
    assert_eq!(p.spans[i].props.style, None);
}

#[test]
fn replace_keeps_a_bookmark_around_the_replaced_word() {
    let mut p = para("say teh word");
    p.markers = vec![
        Marker {
            offset: 4,
            kind: MarkerKind::BookmarkStart {
                id: 1,
                name: "w".into(),
            },
        },
        Marker {
            offset: 7,
            kind: MarkerKind::BookmarkEnd { id: 1 },
        },
    ];
    let mut ed = editor_for(doc_with_blocks(vec![Block::Paragraph(p)]), (0, 0));
    let n = ed.replace_all("teh", "these", &aw_edit::FindOptions::default());
    assert_eq!(n, 1);
    let p = bpara(&ed, 0);
    assert_eq!(p.text, "say these word");
    let m: Vec<u32> = p.markers.iter().map(|m| m.offset).collect();
    assert_eq!(m, vec![4, 9]);
    assert!(ed.undo());
    assert_eq!(bpara(&ed, 0).text, "say teh word");
}

#[test]
fn empty_section_break_paragraphs_next_to_tables_are_kept() {
    let mut doc = doc_with_blocks(vec![
        Block::Paragraph(para("")),
        text_table(&[&["a"]]),
        Block::Paragraph(para("")),
        Block::Paragraph(para("end")),
    ]);
    for i in [0, 2] {
        if let Block::Paragraph(p) = Arc::make_mut(&mut doc.body.blocks[i]) {
            p.props.section = Some(Box::new(aw_model::SectionProps::letter()));
        }
    }
    let mut ed = editor_for(doc.clone(), (0, 0));
    ed.delete(DeleteKind::Forward);
    assert_eq!(ed.doc.sections().len(), 3, "Delete keeps the section break");
    let mut ed = editor_for(doc, (2, 0));
    ed.delete(DeleteKind::Backward);
    assert_eq!(
        ed.doc.sections().len(),
        3,
        "Backspace keeps the section break"
    );
    check(&ed);
}

/// What the editor writes into the model survives a .docx save and reload: tables with
/// Word's widths, typed-URL hyperlinks, lists, a header with a PAGE field, a section
/// break, a picture and a page break.
#[test]
fn edited_documents_round_trip_through_docx() {
    let mut ed = editor(&["|"]);
    ed.type_text("Visit www.example.com today.\n");
    ed.type_text("1. first item\nsecond item\n\n");
    ed.insert_table(2, 3);
    ed.type_text("cell");
    ed.move_caret(Move::DocEnd, false, &no_layout());
    ed.insert_break(BreakKind::Page);
    ed.type_text("after the break");
    ed.insert_break(BreakKind::SectionNextPage);
    ed.type_text("new section");
    ed.insert_image(
        vec![0x89, b'P', b'N', b'G', 0, 0],
        "png",
        (36.0, 18.0),
        "pic",
    );
    ed.insert_page_number(true, aw_model::Justify::Center);
    ed.enter_story(StoryId::Body);
    check(&ed);
    let bytes = aw_docx::write_docx(&ed.doc).expect("writes");
    let (back, _) = aw_docx::read_docx(&bytes).expect("reads");
    back.check().unwrap();
    // Body text survives.
    assert_eq!(back.plain_text(), ed.doc.plain_text());
    // The typed URL is a w:hyperlink with history.
    let link = back
        .body
        .paragraph(&BlockPath::top(0))
        .and_then(|p| p.spans.iter().find_map(|s| s.link.clone()))
        .expect("hyperlink");
    assert_eq!(link.url.as_deref(), Some("http://www.example.com"));
    assert!(link.history);
    // Lists: two numbered items.
    let labels = list_labels(&back);
    assert_eq!(labels.iter().flatten().count(), 2, "{labels:?}");
    // The table keeps Word's grid and cell widths.
    let t = back
        .body
        .blocks
        .iter()
        .find_map(|b| b.as_table())
        .expect("table");
    assert_eq!(t.grid, vec![3116, 3117, 3117]);
    assert_eq!(
        t.rows[0].cells[0].props.width,
        Some(aw_model::TableWidth::Dxa(3116))
    );
    // Two sections; the footer with its PAGE field is referenced.
    assert_eq!(back.sections().len(), 2);
    let footer = back
        .headers_footers
        .iter()
        .find(|h| h.kind == aw_model::HfType::Footer)
        .expect("footer");
    let has_page = footer.story.blocks.iter().any(|b| {
        b.as_paragraph().is_some_and(|p| {
            p.objects.iter().any(|o| {
                matches!(
                    o,
                    InlineObject::Field {
                        kind: aw_model::FieldKind::Page,
                        ..
                    }
                )
            })
        })
    });
    assert!(has_page, "PAGE field in the footer");
    // The picture is still there.
    assert_eq!(back.images.images.len(), 1);
    // And the reloaded document is editable.
    let mut again = Editor::new(back);
    again.select_all();
    again.toggle(aw_edit::Toggle::Bold);
    check(&again);
}

/// A table nested `depth` levels deep with text in the innermost cell.
fn nest(depth: usize) -> Block {
    if depth == 0 {
        return Block::Paragraph(para("deep"));
    }
    Block::Table(table(vec![vec![cell(vec![nest(depth - 1)])]]))
}

/// .docx files cannot nest tables this deep (aw-docx stops at 256 XML levels, about 84
/// tables), so 120 levels covers every document that can be opened.
#[test]
fn very_deeply_nested_tables_do_not_overflow_the_stack() {
    let doc = doc_with_blocks(vec![nest(120), Block::Paragraph(para("after"))]);
    let mut ed = Editor::new(doc);
    let deepest = ed
        .doc
        .body
        .paragraph_paths()
        .into_iter()
        .max_by_key(|p| p.0.len())
        .unwrap();
    ed.set_caret(
        DocPos::new(StoryId::Body, deepest.clone(), 4),
        Affinity::Downstream,
        false,
    );
    ed.type_text("er");
    ed.select_all();
    let frag = ed.copy().expect("fragment");
    let _ = frag.to_html();
    ed.move_caret(Move::DocEnd, false, &no_layout());
    ed.paste(&frag, PasteMode::KeepSource);
    let _ = ed.counts(None, false);
    let _ = ed.find_all("deeper", &aw_edit::FindOptions::default());
    ed.table_edit(TableEdit::SelectTable);
    while ed.undo() {}
    check(&ed);
}
