//! Lists (§6) and tables (§9, GAPS A10).

mod common;

use aw_edit::{BreakKind, DeleteKind, Editor, ListKind, Move, TableEdit};
use aw_model::testing::*;
use aw_model::{Affinity, Block, BlockPath, DocPos, NumFmt, Table, TableWidth, VMerge};
use common::*;

fn table0(ed: &Editor) -> &Table {
    ed.doc
        .body
        .blocks
        .iter()
        .find_map(|b| b.as_table())
        .expect("a table")
}

fn cell_pos(t: usize, r: u32, c: u32, off: u32) -> DocPos {
    DocPos::new(BODY, BlockPath(vec![t as u32, r, c, 0]), off)
}

// --- lists ---------------------------------------------------------------------------------

#[test]
fn bullets_button_toggles_on_and_off() {
    let mut ed = plain_editor(&["[one", "two]"]);
    ed.toggle_list(ListKind::Bullet);
    assert_eq!(style_name(&ed, 0), "List Paragraph");
    let n0 = bpara(&ed, 0).props.numbering.unwrap();
    let n1 = bpara(&ed, 1).props.numbering.unwrap();
    assert_eq!(n0.num_id, n1.num_id);
    assert_eq!(
        ed.doc.numbering.level(n0.num_id, 0).unwrap().num_fmt,
        NumFmt::Bullet
    );
    assert_eq!(ed.selection_format().list, Some(ListKind::Bullet));
    assert_eq!(ed.undo_label().as_deref(), Some("Undo Bullets"));
    // Numbering converts, keeping the items.
    ed.toggle_list(ListKind::Numbered);
    assert_eq!(
        list_labels(&ed.doc),
        vec![Some("1.".into()), Some("2.".into())]
    );
    ed.toggle_list(ListKind::Numbered);
    assert!(bpara(&ed, 0).props.numbering.is_none());
    assert_eq!(style_name(&ed, 0), "Normal");
    check(&ed);
}

#[test]
fn numbering_button_continues_the_previous_list() {
    let doc = with_list(
        doc_with_paragraphs(&["a", "b", "between", "c"]),
        aw_model::testing::ListKind::Numbered,
        &[(0, 0), (1, 0)],
    );
    let mut ed = editor_for(doc, (3, 0));
    ed.toggle_list(ListKind::Numbered);
    assert_eq!(
        list_labels(&ed.doc),
        vec![
            Some("1.".into()),
            Some("2.".into()),
            None,
            Some("3.".into())
        ]
    );
    // Restart at 1, then continue again.
    ed.restart_numbering(true);
    assert_eq!(list_labels(&ed.doc)[3].as_deref(), Some("1."));
    ed.restart_numbering(false);
    assert_eq!(list_labels(&ed.doc)[3].as_deref(), Some("3."));
    assert_eq!(ed.current_numbering().map(|n| n.ilvl), Some(0));
    check(&ed);
}

#[test]
fn enter_in_a_list_item_makes_a_new_item() {
    let doc = with_list(
        doc_with_paragraphs(&["first"]),
        aw_model::testing::ListKind::Numbered,
        &[(0, 0)],
    );
    let mut ed = editor_for(doc, (0, 5));
    ed.insert_break(BreakKind::Paragraph);
    ed.type_text("second");
    assert_eq!(
        list_labels(&ed.doc),
        vec![Some("1.".into()), Some("2.".into())]
    );
    // Enter at the start of an item puts an empty item above.
    ed.set_caret(at(1, 0), Affinity::Downstream, false);
    ed.insert_break(BreakKind::Paragraph);
    // AutoCorrect capitalised the first word when Enter completed it.
    assert_eq!(texts(&ed), vec!["First", "", "second"]);
    assert_eq!(caret(&ed), (2, 0));
    assert_eq!(list_labels(&ed.doc).len(), 3);
    check(&ed);
}

#[test]
fn autoformat_bullet_triggers() {
    for (typed, text, font) in [
        ("* ", "\u{F0B7}", Some("Symbol")),
        ("- ", "\u{2013}", None),
        ("> ", "\u{F0D8}", Some("Wingdings")),
    ] {
        let mut ed = editor(&["|"]);
        ed.type_text(typed);
        ed.type_text("Item");
        assert_eq!(texts(&ed), vec!["Item"], "{typed:?}");
        let n = bpara(&ed, 0).props.numbering.expect("bulleted");
        let lvl = ed.doc.numbering.level(n.num_id, 0).unwrap();
        assert_eq!(lvl.num_fmt, NumFmt::Bullet);
        assert_eq!(lvl.text, text);
        assert_eq!(
            lvl.run.fonts.as_ref().and_then(|f| f.ascii.as_deref()),
            font
        );
        check(&ed);
    }
}

#[test]
fn autoformat_number_formats_and_continuation() {
    let mut ed = editor(&["|"]);
    ed.type_text("a) Apples\nBananas");
    assert_eq!(
        list_labels(&ed.doc),
        vec![Some("a)".into()), Some("b)".into())]
    );
    let mut ed = editor(&["|"]);
    ed.type_text("3. Three");
    assert_eq!(list_labels(&ed.doc), vec![Some("3.".into())]);
    // "4. " typed right after the list (Enter, Enter ends it) continues it.
    ed.type_text("\n");
    ed.insert_break(BreakKind::Paragraph); // the empty item leaves the list
    ed.type_text("4. Four");
    let labels = list_labels(&ed.doc);
    assert_eq!(labels.last().unwrap().as_deref(), Some("4."));
    let ids: Vec<u32> = ed
        .doc
        .body
        .paragraph_paths()
        .iter()
        .filter_map(|p| ed.doc.body.paragraph(p)?.props.numbering.map(|n| n.num_id))
        .collect();
    assert_eq!(ids.first(), ids.last(), "same list continued");
    // Roman numerals and parentheses.
    let mut ed = editor(&["|"]);
    ed.type_text("iv. x");
    let n = bpara(&ed, 0).props.numbering.unwrap();
    assert_eq!(
        ed.doc.numbering.level(n.num_id, 0).unwrap().num_fmt,
        NumFmt::LowerRoman
    );
    assert_eq!(list_labels(&ed.doc), vec![Some("iv.".into())]);
    let mut ed = editor(&["|"]);
    ed.type_text("(1) x");
    assert_eq!(list_labels(&ed.doc), vec![Some("(1)".into())]);
    check(&ed);
}

#[test]
fn autoformat_respects_options_and_existing_lists() {
    let mut ed = editor(&["|"]);
    ed.autocorrect.auto_numbering = false;
    ed.type_text("1. x");
    assert_eq!(texts(&ed), vec!["1. x"]);
    assert!(bpara(&ed, 0).props.numbering.is_none());
    // Only at the paragraph start.
    let mut ed = editor(&["see |"]);
    ed.type_text("1. x");
    assert!(bpara(&ed, 0).props.numbering.is_none());
}

#[test]
fn list_levels_and_indent_buttons() {
    let doc = with_list(
        doc_with_paragraphs(&["a", "b", "c"]),
        aw_model::testing::ListKind::Numbered,
        &[(0, 0), (1, 0), (2, 0)],
    );
    let mut ed = editor_for(doc, (1, 0));
    ed.set_caret(at(2, 1), Affinity::Downstream, true);
    ed.tab(false);
    let lv: Vec<u8> = (0..3)
        .map(|i| bpara(&ed, i).props.numbering.unwrap().ilvl)
        .collect();
    assert_eq!(lv, vec![0, 1, 1]);
    ed.indent(true);
    assert_eq!(bpara(&ed, 2).props.numbering.unwrap().ilvl, 2);
    ed.set_list_level(0);
    assert_eq!(bpara(&ed, 2).props.numbering.unwrap().ilvl, 0);
    ed.indent(false); // level 0 stays 0
    assert_eq!(bpara(&ed, 2).props.numbering.unwrap().ilvl, 0);
    // Tab inside an item inserts a tab character.
    let mut ed = plain_editor(&["text"]);
    ed.toggle_list(ListKind::Bullet);
    ed.set_caret(at(0, 2), Affinity::Downstream, false);
    ed.tab(false);
    assert_eq!(texts(&ed), vec!["te\txt"]);
    check(&ed);
}

#[test]
fn style_numbering_is_removed_with_num_id_zero() {
    let mut doc = doc_with_paragraphs(&["styled"]);
    let num_id = aw_model::template::add_bullet_list(std::sync::Arc::make_mut(&mut doc.numbering));
    let mut st = aw_model::Style::new("MyList", "My List", aw_model::StyleKind::Paragraph);
    st.para.numbering = Some(aw_model::NumRef { num_id, ilvl: 0 });
    std::sync::Arc::make_mut(&mut doc.styles).styles.push(st);
    let mut ed = editor_for(doc, (0, 6));
    ed.apply_style("MyList");
    assert!(
        ed.current_numbering().is_some(),
        "List Bullet numbers through its style"
    );
    ed.set_caret(at(0, 0), Affinity::Downstream, false);
    ed.delete(DeleteKind::Backward);
    assert!(ed.current_numbering().is_none());
    assert_eq!(bpara(&ed, 0).props.numbering.map(|n| n.num_id), Some(0));
    check(&ed);
}

#[test]
fn non_list_tab_and_backspace_indents() {
    let mut ed = editor(&["|Paragraph text"]);
    ed.tab(false);
    assert_eq!(bpara(&ed, 0).props.ind_first_line, Some(720));
    ed.tab(false);
    assert_eq!(bpara(&ed, 0).props.ind_left, Some(720));
    ed.delete(DeleteKind::Backward);
    assert_eq!(ed.doc.resolve_para(&bpara(&ed, 0).props, None).ind_first, 0);
    ed.delete(DeleteKind::Backward);
    assert_eq!(ed.doc.resolve_para(&bpara(&ed, 0).props, None).ind_left, 0);
    assert_eq!(texts(&ed), vec!["Paragraph text"]);
    // With the option off a tab is just a tab.
    let mut ed = plain_editor(&["|x"]);
    ed.tab(false);
    assert_eq!(texts(&ed), vec!["\tx"]);
}

// --- tables --------------------------------------------------------------------------------

#[test]
fn insert_table_uses_word_widths() {
    for (cols, expect) in [
        (2usize, vec![4675, 4675]),
        (3, vec![3116, 3117, 3117]),
        (5, vec![1870; 5]),
    ] {
        let mut ed = plain_editor(&["|"]);
        ed.insert_table(2, cols);
        let t = table0(&ed);
        assert_eq!(t.grid, expect);
        assert_eq!(t.rows.len(), 2);
        assert_eq!(
            t.rows[0].cells[0].props.width,
            Some(TableWidth::Dxa(expect[0]))
        );
        assert_eq!(t.props.width, Some(TableWidth::Auto));
        let style = t.props.style.clone().unwrap();
        assert_eq!(ed.doc.paragraph_style_name(&style), "Table Grid");
        let look = t.props.look.clone().unwrap();
        assert!(look.contains(&("w:val".into(), "04A0".into())));
        assert_eq!(
            texts(&ed),
            vec!["<table>", ""],
            "the table goes before the empty paragraph"
        );
        assert_eq!(ed.sel.focus.path, BlockPath(vec![0, 0, 0, 0]));
        assert!(ed.selection_format().in_table);
        check(&ed);
    }
    // A4 with 2.54 cm margins: 2 columns of 4508.
    let mut doc = doc_with_paragraphs(&[""]);
    doc.final_section = aw_model::SectionProps::a4();
    let mut ed = editor_for(doc, (0, 0));
    ed.insert_table(1, 2);
    assert_eq!(table0(&ed).grid, vec![4508, 4508]);
}

#[test]
fn insert_table_mid_paragraph_splits_it() {
    let mut ed = plain_editor(&["before| after", "next"]);
    ed.insert_table(1, 1);
    assert_eq!(texts(&ed), vec!["before", "<table>", " after", "next"]);
    let mut ed = plain_editor(&["end|", "next"]);
    ed.insert_table(1, 1);
    assert_eq!(texts(&ed), vec!["end", "<table>", "next"]);
    // Nested in a cell: narrower than the cell.
    let mut ed = plain_editor(&["|"]);
    ed.insert_table(1, 2);
    ed.insert_table(1, 2);
    let outer = table0(&ed);
    let Block::Table(inner) = &outer.rows[0].cells[0].blocks[0] else {
        panic!("nested table")
    };
    assert!(inner.grid.iter().sum::<i32>() < 4675);
    check(&ed);
}

#[test]
fn row_and_column_commands() {
    let doc = doc_with_blocks(vec![
        text_table(&[&["a", "b"], &["c", "d"]]),
        Block::Paragraph(para("")),
    ]);
    let mut ed = Editor::new(doc);
    ed.set_caret(cell_pos(0, 0, 1, 0), Affinity::Downstream, false);
    ed.table_edit(TableEdit::InsertRowBelow);
    assert_eq!(table0(&ed).rows.len(), 3);
    assert_eq!(
        ed.sel.focus.path,
        BlockPath(vec![0, 1, 1, 0]),
        "caret in the new row, same column"
    );
    ed.table_edit(TableEdit::InsertColumnRight);
    let t = table0(&ed);
    assert_eq!(t.grid.len(), 3);
    assert!(t.rows.iter().all(|r| r.cells.len() == 3));
    assert!(
        t.grid.iter().sum::<i32>() <= 9360,
        "kept within the text width"
    );
    ed.table_edit(TableEdit::DeleteColumns);
    assert!(table0(&ed).rows.iter().all(|r| r.cells.len() == 2));
    ed.table_edit(TableEdit::DeleteRows);
    assert_eq!(table0(&ed).rows.len(), 2);
    assert_eq!(ed.doc.plain_text(), "a\tb\nc\td\n\n");
    ed.table_edit(TableEdit::InsertRowAbove);
    assert_eq!(table0(&ed).rows.len(), 3);
    ed.table_edit(TableEdit::ToggleHeaderRow);
    assert!(
        table0(&ed)
            .rows
            .iter()
            .any(|r| r.props.header == Some(true))
    );
    ed.table_edit(TableEdit::DeleteTable);
    assert_eq!(texts(&ed), vec![""]);
    check(&ed);
}

#[test]
fn merge_cells_horizontally_and_vertically() {
    let doc = doc_with_blocks(vec![
        text_table(&[&["a", "b", "c"], &["d", "", "f"]]),
        Block::Paragraph(para("")),
    ]);
    let mut ed = Editor::new(doc);
    ed.set_caret(cell_pos(0, 0, 0, 0), Affinity::Downstream, false);
    ed.set_caret(cell_pos(0, 0, 1, 1), Affinity::Downstream, true);
    assert!(
        ed.sel.cells.is_some(),
        "crossing cells makes a cell selection"
    );
    ed.table_edit(TableEdit::MergeCells);
    let t = table0(&ed);
    assert_eq!(t.rows[0].cells.len(), 2);
    assert_eq!(t.rows[0].cells[0].props.grid_span, Some(2));
    let texts: Vec<String> = t.rows[0].cells[0]
        .blocks
        .iter()
        .filter_map(|b| b.as_paragraph().map(|p| p.text.clone()))
        .collect();
    assert_eq!(
        texts,
        vec!["a", "b"],
        "contents concatenated, paragraphs kept"
    );
    check(&ed);
    // Vertical merge of the last column.
    ed.set_caret(cell_pos(0, 0, 1, 0), Affinity::Downstream, false);
    ed.set_caret(cell_pos(0, 1, 2, 0), Affinity::Downstream, true);
    ed.table_edit(TableEdit::MergeCells);
    let t = table0(&ed);
    assert_eq!(t.rows[0].cells[1].props.v_merge, Some(VMerge::Restart));
    assert_eq!(t.rows[1].cells[2].props.v_merge, Some(VMerge::Continue));
    check(&ed);
    ed.table_edit(TableEdit::DistributeColumns);
    check(&ed);
}

#[test]
fn cell_edges_never_merge_cells() {
    let doc = doc_with_blocks(vec![text_table(&[&["a", "b"]]), Block::Paragraph(para(""))]);
    let mut ed = Editor::new(doc);
    ed.set_caret(cell_pos(0, 0, 1, 0), Affinity::Downstream, false);
    ed.delete(DeleteKind::Backward);
    ed.set_caret(cell_pos(0, 0, 0, 1), Affinity::Downstream, false);
    ed.delete(DeleteKind::Forward);
    assert_eq!(ed.doc.plain_text(), "a\tb\n\n");
    // Left at a cell start goes to the end of the previous cell.
    ed.set_caret(cell_pos(0, 0, 1, 0), Affinity::Downstream, false);
    ed.move_caret(Move::Left, false, &no_layout());
    assert_eq!(ed.sel.focus, cell_pos(0, 0, 0, 1));
    check(&ed);
}

#[test]
fn enter_at_start_of_leading_table_inserts_a_paragraph() {
    let doc = doc_with_blocks(vec![text_table(&[&["a"]]), Block::Paragraph(para("after"))]);
    let mut ed = Editor::new(doc);
    ed.set_caret(cell_pos(0, 0, 0, 0), Affinity::Downstream, false);
    ed.insert_break(BreakKind::Paragraph);
    assert_eq!(texts(&ed), vec!["", "<table>", "after"]);
    assert_eq!(caret(&ed), (0, 0));
    check(&ed);
}

#[test]
fn delete_around_tables() {
    // Delete in an empty paragraph before a table removes it.
    let doc = doc_with_blocks(vec![
        Block::Paragraph(para("")),
        text_table(&[&["a"]]),
        Block::Paragraph(para("z")),
    ]);
    let mut ed = editor_for(doc, (0, 0));
    ed.delete(DeleteKind::Forward);
    assert_eq!(texts(&ed), vec!["<table>", "z"]);
    // Backspace in an empty paragraph after a table (not the last) removes it.
    let doc = doc_with_blocks(vec![
        text_table(&[&["a"]]),
        Block::Paragraph(para("")),
        Block::Paragraph(para("z")),
    ]);
    let mut ed = editor_for(doc, (1, 0));
    ed.delete(DeleteKind::Backward);
    assert_eq!(texts(&ed), vec!["<table>", "z"]);
    // ... but never the story's last paragraph.
    let doc = doc_with_blocks(vec![text_table(&[&["a"]]), Block::Paragraph(para(""))]);
    let mut ed = editor_for(doc, (1, 0));
    ed.delete(DeleteKind::Backward);
    assert_eq!(texts(&ed), vec!["<table>", ""]);
    check(&ed);
}

#[test]
fn text_selection_into_a_table_deletes_whole_rows() {
    let doc = doc_with_blocks(vec![
        Block::Paragraph(para("before")),
        text_table(&[&["a", "b"], &["c", "d"], &["e", "f"]]),
        Block::Paragraph(para("after")),
    ]);
    let mut ed = editor_for(doc, (0, 3));
    ed.set_caret(cell_pos(1, 1, 0, 1), Affinity::Downstream, true);
    assert!(ed.sel.cells.is_none());
    ed.delete(DeleteKind::Backward);
    assert_eq!(texts(&ed), vec!["bef", "<table>", "after"]);
    assert_eq!(table0(&ed).rows.len(), 1);
    assert_eq!(ed.doc.plain_text(), "bef\ne\tf\nafter\n");
    check(&ed);
    // From inside the table to after it: the rows from the anchor row on go.
    let doc = doc_with_blocks(vec![
        text_table(&[&["a"], &["b"]]),
        Block::Paragraph(para("after")),
    ]);
    let mut ed = Editor::new(doc);
    ed.set_caret(cell_pos(0, 1, 0, 0), Affinity::Downstream, false);
    ed.set_caret(at(1, 2), Affinity::Downstream, true);
    ed.delete(DeleteKind::Forward);
    assert_eq!(ed.doc.plain_text(), "a\nter\n");
    check(&ed);
}

#[test]
fn cell_selection_delete_variants() {
    let make = || {
        let doc = doc_with_blocks(vec![
            text_table(&[&["a", "b"], &["c", "d"]]),
            Block::Paragraph(para("")),
        ]);
        let mut ed = Editor::new(doc);
        ed.set_caret(cell_pos(0, 0, 0, 0), Affinity::Downstream, false);
        ed
    };
    let mut ed = make();
    ed.table_edit(TableEdit::SelectRow);
    ed.delete(DeleteKind::Backward);
    assert_eq!(ed.doc.plain_text(), "c\td\n\n");
    let mut ed = make();
    ed.table_edit(TableEdit::SelectColumn);
    ed.delete(DeleteKind::Backward);
    assert_eq!(ed.doc.plain_text(), "b\nd\n\n");
    let mut ed = make();
    ed.table_edit(TableEdit::SelectCell);
    ed.delete(DeleteKind::Backward);
    assert_eq!(ed.doc.plain_text(), "\tb\nc\td\n\n");
    // Typing over a cell selection clears it and types in the first cell.
    let mut ed = make();
    ed.table_edit(TableEdit::SelectRow);
    ed.type_text("X");
    assert_eq!(ed.doc.plain_text(), "X\t\nc\td\n\n");
    check(&ed);
}

#[test]
fn column_break_in_a_table_splits_it() {
    let doc = doc_with_blocks(vec![
        text_table(&[&["a"], &["b"], &["c"]]),
        Block::Paragraph(para("")),
    ]);
    let mut ed = Editor::new(doc);
    ed.set_caret(cell_pos(0, 1, 0, 0), Affinity::Downstream, false);
    ed.insert_break(BreakKind::Column);
    assert_eq!(texts(&ed), vec!["<table>", "", "<table>", ""]);
    assert_eq!(caret(&ed), (1, 0));
    check(&ed);
}

#[test]
fn a_table_styles_header_bold_shows_and_toggles_like_word() {
    let mut doc = doc_with_blocks(vec![
        text_table(&[&["Head", "Top"], &["a", "b"]]),
        Block::Paragraph(para("")),
    ]);
    let id = doc.ensure_builtin_style("Grid Table 4 - Accent 1");
    if let Block::Table(t) = std::sync::Arc::make_mut(&mut doc.body.blocks[0]) {
        t.props.style = Some(id);
    }
    let mut ed = Editor::new(doc);
    // The header row's text is bold through the table style: the Bold button is on.
    ed.set_caret(cell_pos(0, 0, 1, 1), Affinity::Downstream, false);
    assert_eq!(ed.selection_format().bold, Some(true));
    ed.set_caret(cell_pos(0, 1, 1, 1), Affinity::Downstream, false);
    assert_eq!(ed.selection_format().bold, Some(false));
    // Ctrl+B in the header turns it off (direct "not bold"), as in Word.
    ed.set_caret(cell_pos(0, 0, 1, 1), Affinity::Downstream, false);
    ed.toggle(aw_edit::Toggle::Bold);
    assert_eq!(ed.selection_format().bold, Some(false));
    check(&ed);
}
