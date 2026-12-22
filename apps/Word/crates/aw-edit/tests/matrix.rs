//! research/editing-behaviours.md §16: the unit-test matrix, one test per row.
//! Rows 7, 8 and 33–36 need real layout (aw-layout + system fonts).

mod common;

use aw_edit::{
    AutoCorrectOptions, BreakKind, CaseChange, DeleteKind, Editor, Move, SelectUnit, TableEdit,
    Toggle,
};
use aw_layout::{LayoutDoc, LayoutOptions, Layouter};
use aw_model::testing::*;
use aw_model::{
    Affinity, Block, BlockPath, DocPos, LineRule, NumFmt, ParaProps, Paragraph, RunProps, Selection,
};
use common::*;

fn no_caps() -> AutoCorrectOptions {
    AutoCorrectOptions {
        capitalize_sentences: false,
        ..AutoCorrectOptions::default()
    }
}

#[test]
fn m01_ctrl_right_stops() {
    let mut ed = plain_editor(&["|Hello, world.", "Next"]);
    let l = no_layout();
    let mut stops = Vec::new();
    for _ in 0..5 {
        ed.move_caret(Move::WordRight, false, &l);
        stops.push(caret(&ed));
    }
    assert_eq!(stops, vec![(0, 5), (0, 7), (0, 12), (0, 13), (1, 0)]);
    check(&ed);
}

#[test]
fn m02_ctrl_left_to_word_start() {
    let mut ed = plain_editor(&["Hel|lo world"]);
    ed.move_caret(Move::WordLeft, false, &no_layout());
    assert_eq!(caret(&ed), (0, 0));
}

#[test]
fn m03_ctrl_backspace_word_and_spaces() {
    let mut ed = plain_editor(&["Hello  |world"]);
    ed.delete(DeleteKind::WordBackward);
    assert_eq!(texts(&ed), vec!["world"]);
    assert_eq!(caret(&ed), (0, 0));
    check(&ed);
}

#[test]
fn m04_double_click_word() {
    let mut ed = plain_editor(&["Hello world"]);
    ed.select_word_at(&at(0, 4));
    assert_eq!(ed.selected_text(), "Hello ");
    assert_eq!((ed.sel.anchor.offset, ed.sel.focus.offset), (0, 6));
}

#[test]
fn m05_double_click_space_selects_preceding_unit() {
    let mut ed = plain_editor(&["Hello world"]);
    ed.select_word_at(&at(0, 5));
    assert_eq!((ed.sel.anchor.offset, ed.sel.focus.offset), (0, 6));
}

#[test]
fn m06_ctrl_click_sentence() {
    let mut ed = plain_editor(&["One. Two three. Four"]);
    ed.select_sentence_at(&at(0, 10));
    assert_eq!(ed.selected_text(), "Two three. ");
    // Dragging extends by whole words from the sentence.
    ed.extend_by_unit(&at(0, 18), SelectUnit::Word);
    assert_eq!(ed.selected_text(), "Two three. Four");
}

/// Lay out a document with the system fonts (Carlito/Liberation are on the target).
fn layout(doc: &aw_model::Document) -> std::sync::Arc<LayoutDoc> {
    let fonts = aw_text::FontSystem::new();
    let mut l = Layouter::new();
    l.layout(doc, &fonts, &LayoutOptions::default())
}

/// A document whose first paragraph wraps: a narrow page makes "The quick brown fox..."
/// break after a word.
fn wrapping_doc() -> aw_model::Document {
    let mut doc =
        doc_with_paragraphs(&["The quick brown fox jumps over the lazy dog again and again"]);
    doc.final_section.page_width = 1440 * 4;
    doc
}

#[test]
fn m07_end_on_soft_wrapped_line_is_upstream() {
    let doc = wrapping_doc();
    let l = layout(&doc);
    let lines: Vec<_> = l.pages[0]
        .lines
        .iter()
        .filter(|x| x.story == aw_model::StoryId::Body)
        .collect();
    assert!(lines.len() >= 2, "the paragraph must wrap");
    let wrap = lines[0].end;
    assert_eq!(lines[1].start, wrap);
    let mut ed = editor_for(doc, (0, 0));
    ed.move_caret(Move::LineEnd, false, &l);
    assert_eq!(caret(&ed), (0, wrap));
    assert_eq!(ed.sel.affinity, Affinity::Upstream);
    // Home goes back to the line start, downstream.
    ed.move_caret(Move::LineStart, false, &l);
    assert_eq!(caret(&ed), (0, 0));
    assert_eq!(ed.sel.affinity, Affinity::Downstream);
}

#[test]
fn m08_goal_x_survives_a_short_line() {
    let line = "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx";
    let doc = doc_with_paragraphs(&[line, "xx", line]);
    let l = layout(&doc);
    let mut ed = editor_for(doc, (0, 20));
    ed.move_caret(Move::Down, false, &l);
    assert_eq!(caret(&ed), (1, 2), "short line: its end");
    ed.move_caret(Move::Down, false, &l);
    assert_eq!(caret(&ed), (2, 20), "back at the original x");
    ed.move_caret(Move::Up, false, &l);
    ed.move_caret(Move::Up, false, &l);
    assert_eq!(caret(&ed), (0, 20));
}

#[test]
fn m09_typing_inherits_from_the_left() {
    let mut ed = Editor::new(doc_with_blocks(vec![Block::Paragraph(para_with_runs(&[
        ("Bold", bold()),
    ]))]));
    ed.autocorrect = AutoCorrectOptions::none();
    ed.set_caret(at(0, 4), Affinity::Downstream, false);
    ed.type_text("x");
    assert_eq!(texts(&ed), vec!["Boldx"]);
    assert_eq!(run_at(&ed, 0, 4).bold, Some(true));
    check(&ed);
}

#[test]
fn m10_typing_at_paragraph_start_inherits_from_the_right() {
    let mut ed = Editor::new(doc_with_blocks(vec![Block::Paragraph(para_with_runs(&[
        ("Bold", bold()),
        (" plain", RunProps::default()),
    ]))]));
    ed.autocorrect = AutoCorrectOptions::none();
    ed.set_caret(at(0, 0), Affinity::Downstream, false);
    ed.type_text("x");
    assert_eq!(run_at(&ed, 0, 0).bold, Some(true));
}

#[test]
fn m11_toggle_inside_word_formats_the_word() {
    let mut ed = plain_editor(&["pla|in text"]);
    ed.toggle(Toggle::Bold);
    assert!(resolved_at(&ed, 0, 0).bold);
    assert!(resolved_at(&ed, 0, 4).bold);
    assert!(!resolved_at(&ed, 0, 6).bold);
    assert_eq!(caret(&ed), (0, 3));
    assert!(ed.sel.is_caret());
    check(&ed);
}

#[test]
fn m12a_pending_format_is_consumed_by_typing() {
    let mut ed = plain_editor(&["plain |"]);
    let rev = ed.revision();
    ed.toggle(Toggle::Bold);
    assert_eq!(
        ed.revision(),
        rev,
        "a pending toggle does not change the document"
    );
    assert_eq!(ed.selection_format().bold, Some(true));
    ed.type_text("x");
    assert!(resolved_at(&ed, 0, 6).bold);
    assert!(!resolved_at(&ed, 0, 0).bold);
}

#[test]
fn m12b_caret_move_discards_pending_format() {
    let mut ed = plain_editor(&["plain |"]);
    ed.toggle(Toggle::Bold);
    ed.move_caret(Move::Left, false, &no_layout());
    ed.type_text("y");
    assert_eq!(texts(&ed), vec!["plainy "]);
    assert!(!resolved_at(&ed, 0, 5).bold);
}

#[test]
fn m13_enter_at_heading_end_uses_next_style() {
    let doc = styled(doc_with_paragraphs(&["Heading"]), 0, "heading 1");
    let mut ed = editor_for(doc, (0, 7));
    ed.insert_break(BreakKind::Paragraph);
    assert_eq!(texts(&ed), vec!["Heading", ""]);
    assert_eq!(style_name(&ed, 0), "Heading 1");
    assert_eq!(style_name(&ed, 1), "Normal");
    assert_eq!(caret(&ed), (1, 0));
    check(&ed);
}

#[test]
fn m14_enter_mid_heading_splits_keeping_style() {
    let doc = styled(doc_with_paragraphs(&["Heading"]), 0, "heading 1");
    let mut ed = editor_for(doc, (0, 4));
    ed.insert_break(BreakKind::Paragraph);
    assert_eq!(texts(&ed), vec!["Head", "ing"]);
    assert_eq!(style_name(&ed, 0), "Heading 1");
    assert_eq!(style_name(&ed, 1), "Heading 1");
    assert_eq!(caret(&ed), (1, 0));
}

#[test]
fn m15_backspace_removes_empty_paragraph_before_heading() {
    let doc = styled(doc_with_paragraphs(&["", "Title"]), 1, "heading 1");
    let mut ed = editor_for(doc, (1, 0));
    ed.delete(DeleteKind::Backward);
    assert_eq!(texts(&ed), vec!["Title"]);
    assert_eq!(style_name(&ed, 0), "Heading 1");
    assert_eq!(caret(&ed), (0, 0));
    check(&ed);
}

#[test]
fn m16_backspace_merges_into_previous_style() {
    let doc = styled(doc_with_paragraphs(&["Title", "Body"]), 0, "heading 1");
    let mut ed = editor_for(doc, (1, 0));
    ed.delete(DeleteKind::Backward);
    assert_eq!(texts(&ed), vec!["TitleBody"]);
    assert_eq!(style_name(&ed, 0), "Heading 1");
    assert_eq!(caret(&ed), (0, 5));
    check(&ed);
}

#[test]
fn m17_autoformat_numbered_list_and_undo() {
    let mut ed = editor(&["|"]);
    ed.type_text("1.");
    ed.type_text(" ");
    assert_eq!(texts(&ed), vec![""]);
    let p = bpara(&ed, 0);
    assert_eq!(style_name(&ed, 0), "List Paragraph");
    let n = p.props.numbering.expect("numbered");
    assert_eq!(n.ilvl, 0);
    let lvl = ed.doc.numbering.level(n.num_id, 0).unwrap();
    assert_eq!(lvl.num_fmt, NumFmt::Decimal);
    assert_eq!(lvl.text, "%1.");
    assert_eq!(
        (lvl.para.ind_left, lvl.para.ind_hanging),
        (Some(720), Some(360))
    );
    assert_eq!(list_labels(&ed.doc), vec![Some("1.".to_owned())]);
    assert_eq!(ed.undo_label().as_deref(), Some("Undo AutoFormat"));
    assert!(ed.undo());
    assert_eq!(texts(&ed), vec!["1. "]);
    assert!(bpara(&ed, 0).props.numbering.is_none());
    check(&ed);
}

#[test]
fn m18_tab_at_item_start_demotes() {
    let doc = with_list(
        doc_with_paragraphs(&["First", "Text"]),
        ListKind::Numbered,
        &[(0, 0), (1, 0)],
    );
    let mut ed = editor_for(doc, (1, 0));
    ed.tab(false);
    let n = bpara(&ed, 1).props.numbering.unwrap();
    assert_eq!(n.ilvl, 1);
    let lvl = ed.doc.numbering.level(n.num_id, 1).unwrap();
    assert_eq!(lvl.num_fmt, NumFmt::LowerLetter);
    assert_eq!(
        (lvl.para.ind_left, lvl.para.ind_hanging),
        (Some(1440), Some(360))
    );
    assert_eq!(
        list_labels(&ed.doc),
        vec![Some("1.".into()), Some("a.".into())]
    );
    ed.tab(true);
    assert_eq!(bpara(&ed, 1).props.numbering.unwrap().ilvl, 0);
    check(&ed);
}

#[test]
fn m19_enter_on_empty_item_ends_the_list() {
    let doc = with_list(
        doc_with_paragraphs(&["Item", ""]),
        ListKind::Bullet,
        &[(0, 0), (1, 0)],
    );
    let mut ed = editor_for(doc, (1, 0));
    ed.insert_break(BreakKind::Paragraph);
    assert_eq!(texts(&ed), vec!["Item", ""]);
    let p = bpara(&ed, 1);
    assert!(p.props.numbering.is_none());
    assert_eq!(style_name(&ed, 1), "Normal");
    let r = ed.doc.resolve_para(&p.props, None);
    assert_eq!((r.ind_left, r.ind_first), (0, 0));
    check(&ed);
}

#[test]
fn m20_backspace_steps_at_item_start() {
    let doc = with_list(
        doc_with_paragraphs(&["Before", "Text"]),
        ListKind::Numbered,
        &[(1, 0)],
    );
    let mut ed = editor_for(doc, (1, 0));
    ed.delete(DeleteKind::Backward);
    let r = ed.doc.resolve_para(&bpara(&ed, 1).props, None);
    assert!(r.numbering.is_none(), "number removed");
    assert_eq!((r.ind_left, r.ind_first), (720, 0));
    ed.delete(DeleteKind::Backward);
    let r = ed.doc.resolve_para(&bpara(&ed, 1).props, None);
    assert_eq!(r.ind_left, 0, "indent removed");
    ed.delete(DeleteKind::Backward);
    assert_eq!(texts(&ed), vec!["BeforeText"]);
    // Undo restores each step separately.
    assert!(ed.undo());
    assert_eq!(texts(&ed), vec!["Before", "Text"]);
    assert!(ed.undo());
    assert_eq!(
        ed.doc.resolve_para(&bpara(&ed, 1).props, None).ind_left,
        720
    );
    assert!(ed.undo());
    assert!(
        ed.doc
            .resolve_para(&bpara(&ed, 1).props, None)
            .numbering
            .is_some()
    );
    check(&ed);
}

#[test]
fn m21_smart_quotes() {
    let mut ed = editor(&["|"]);
    ed.autocorrect = no_caps();
    ed.type_text("\"hello\" don't");
    assert_eq!(texts(&ed), vec!["\u{201C}hello\u{201D} don\u{2019}t"]);
    check(&ed);
}

#[test]
fn m22_double_hyphen_between_words_is_em_dash() {
    let mut ed = editor(&["word--word|"]);
    // Word would also capitalise the first word of the sentence; this row checks dashes.
    ed.autocorrect = no_caps();
    ed.type_text(" ");
    assert_eq!(texts(&ed), vec!["word\u{2014}word "]);
    assert_eq!(caret(&ed), (0, "word\u{2014}word ".len() as u32));
}

#[test]
fn m23_spaced_hyphen_is_en_dash() {
    let mut ed = editor(&["a - b|"]);
    ed.type_text(" ");
    assert_eq!(texts(&ed), vec!["a \u{2013} b "]);
}

#[test]
fn m24_autocorrect_is_its_own_undo_step() {
    let mut ed = editor(&["teh|"]);
    ed.autocorrect = no_caps();
    ed.type_text(" ");
    assert_eq!(texts(&ed), vec!["the "]);
    assert_eq!(ed.undo_label().as_deref(), Some("Undo AutoCorrect"));
    assert!(ed.undo());
    assert_eq!(texts(&ed), vec!["teh "]);
    assert_eq!(caret(&ed), (0, 4));
    check(&ed);
}

#[test]
fn m25_typed_url_becomes_hyperlink() {
    let mut ed = editor(&["www.example.com|"]);
    ed.type_text(".");
    ed.type_text(" ");
    assert_eq!(texts(&ed), vec!["www.example.com. "]);
    let p = bpara(&ed, 0);
    let link = ed.hyperlink_at(&at(0, 3)).expect("linked");
    assert_eq!(link.url.as_deref(), Some("http://www.example.com"));
    assert!(link.history);
    assert!(ed.hyperlink_at(&at(0, 15)).is_none() || ed.hyperlink_at(&at(0, 16)).is_none());
    let i = p.span_index_at(0).unwrap();
    let style = p.spans[i].props.style.clone().unwrap();
    assert_eq!(ed.doc.paragraph_style_name(&style), "Hyperlink");
    // The trailing period is not part of the link.
    let dot = p.span_index_at(15).unwrap();
    assert!(p.spans[dot].link.is_none());
    check(&ed);
}

#[test]
fn m26_click_breaks_the_typing_record() {
    let mut ed = plain_editor(&["|", "other"]);
    ed.type_text("abc");
    ed.set_caret(at(1, 5), Affinity::Downstream, false);
    ed.type_text("d");
    assert!(ed.undo());
    assert_eq!(texts(&ed), vec!["abc", "other"]);
    assert!(ed.undo());
    assert_eq!(texts(&ed), vec!["", "other"]);
}

#[test]
fn m27_pending_toggle_closes_typing() {
    let mut ed = plain_editor(&["|"]);
    ed.type_text("abc");
    ed.toggle(Toggle::Bold);
    ed.type_text("d");
    assert!(resolved_at(&ed, 0, 3).bold);
    assert!(ed.undo());
    assert_eq!(texts(&ed), vec!["abc"]);
    assert!(ed.undo());
    assert_eq!(texts(&ed), vec![""]);
}

#[test]
fn m28_ctrl_y_repeats_when_nothing_to_redo() {
    let mut ed = plain_editor(&["|"]);
    ed.type_text("x");
    assert!(ed.undo());
    ed.type_text("y");
    assert!(!ed.can_redo());
    assert_eq!(ed.repeat_label().as_deref(), Some("Repeat Typing"));
    assert!(ed.repeat());
    assert_eq!(texts(&ed), vec!["yy"]);
    // Formatting repeats as its absolute result.
    let mut ed = plain_editor(&["[one] two"]);
    ed.toggle(Toggle::Bold);
    ed.set_caret(at(0, 4), Affinity::Downstream, false);
    ed.set_caret(at(0, 7), Affinity::Downstream, true);
    assert!(ed.repeat());
    assert!(resolved_at(&ed, 0, 5).bold);
    assert!(
        ed.repeat(),
        "Repeat Bold sets bold, it does not toggle it off"
    );
    assert!(resolved_at(&ed, 0, 5).bold);
}

#[test]
fn m29_tab_in_last_cell_adds_a_row() {
    let mut doc = doc_with_blocks(vec![
        text_table(&[&["a", "b"], &["c", "d"]]),
        Block::Paragraph(para("")),
    ]);
    if let Block::Table(t) = std::sync::Arc::make_mut(&mut doc.body.blocks[0]) {
        t.rows[1].props.cant_split = Some(true);
        if let Block::Paragraph(p) = &mut t.rows[1].cells[1].blocks[0] {
            p.props.jc = Some(aw_model::Justify::Center);
        }
    }
    let mut ed = Editor::new(doc);
    ed.set_caret(
        DocPos::new(BODY, BlockPath(vec![0, 1, 1, 0]), 1),
        Affinity::Downstream,
        false,
    );
    ed.tab(false);
    let t = ed.doc.body.blocks[0].as_table().unwrap();
    assert_eq!(t.rows.len(), 3);
    assert_eq!(t.rows[2].props.cant_split, Some(true));
    let Block::Paragraph(p) = &t.rows[2].cells[1].blocks[0] else {
        panic!()
    };
    assert!(p.is_empty());
    assert_eq!(p.props.jc, Some(aw_model::Justify::Center));
    assert_eq!(ed.sel.focus.path, BlockPath(vec![0, 2, 0, 0]));
    assert!(ed.sel.is_caret());
    // Tab elsewhere selects the next cell's content.
    ed.set_caret(
        DocPos::new(BODY, BlockPath(vec![0, 0, 0, 0]), 0),
        Affinity::Downstream,
        false,
    );
    ed.tab(false);
    assert_eq!(ed.selected_text(), "b");
    ed.tab(true);
    assert_eq!(ed.selected_text(), "a");
    check(&ed);
}

#[test]
fn m30_delete_and_backspace_with_whole_table_selected() {
    let doc = doc_with_blocks(vec![
        Block::Paragraph(para("before")),
        text_table(&[&["a", "b"], &["c", "d"]]),
        Block::Paragraph(para("after")),
    ]);
    let mut ed = Editor::new(doc);
    ed.set_caret(
        DocPos::new(BODY, BlockPath(vec![1, 0, 0, 0]), 0),
        Affinity::Downstream,
        false,
    );
    ed.table_edit(TableEdit::SelectTable);
    assert!(ed.sel.cells.is_some());
    ed.delete(DeleteKind::Forward);
    assert_eq!(texts(&ed), vec!["before", "<table>", "after"]);
    assert_eq!(ed.doc.plain_text(), "before\n\t\n\t\nafter\n");
    check(&ed);
    ed.table_edit(TableEdit::SelectTable);
    ed.delete(DeleteKind::Backward);
    assert_eq!(texts(&ed), vec!["before", "after"]);
    check(&ed);
}

#[test]
fn m31_shift_f3_cycle() {
    let mut ed = plain_editor(&["[hello world]"]);
    ed.change_case(CaseChange::Cycle);
    assert_eq!(texts(&ed), vec!["Hello World"]);
    ed.change_case(CaseChange::Cycle);
    assert_eq!(texts(&ed), vec!["HELLO WORLD"]);
    ed.change_case(CaseChange::Cycle);
    assert_eq!(texts(&ed), vec!["hello world"]);
    assert_eq!(ed.selected_text(), "hello world", "the selection is kept");
    // Sentence case when the text has sentences.
    let mut ed = plain_editor(&["[one. two]"]);
    ed.change_case(CaseChange::Cycle);
    assert_eq!(texts(&ed), vec!["One. Two"]);
}

#[test]
fn m32_grow_font_steps() {
    let mut ed = plain_editor(&["[eleven]"]);
    ed.set_size(11.0);
    ed.grow_font(true, false);
    assert_eq!(resolved_at(&ed, 0, 0).size_pt(), 12.0);
    ed.grow_font(true, false);
    assert_eq!(resolved_at(&ed, 0, 0).size_pt(), 14.0);
    ed.grow_font(false, true);
    assert_eq!(resolved_at(&ed, 0, 0).size_pt(), 13.0);
}

/// Body lines of page `page` in order.
fn body_lines(l: &LayoutDoc, page: usize) -> Vec<&aw_layout::LineBox> {
    l.pages[page]
        .lines
        .iter()
        .filter(|x| x.story == aw_model::StoryId::Body)
        .collect()
}

/// The vertical gap between the last line of block 0 and the first of block 1.
fn gap_pt(doc: &aw_model::Document) -> f32 {
    let l = layout(doc);
    let lines = body_lines(&l, 0);
    let a = lines
        .iter()
        .rev()
        .find(|x| x.path == BlockPath::top(0))
        .unwrap();
    let b = lines.iter().find(|x| x.path == BlockPath::top(1)).unwrap();
    b.rect.y - (a.rect.y + a.rect.h)
}

#[test]
fn m33_spacing_collapses_to_the_larger() {
    let mut doc = doc_with_paragraphs(&["A", "B"]);
    body_paragraph_mut(&mut doc, 0).props.space_after = Some(200);
    body_paragraph_mut(&mut doc, 1).props.space_before = Some(400);
    let g = gap_pt(&doc);
    assert!(
        (g - 20.0).abs() < 0.05,
        "gap {g} pt, expected 20 pt (400 twips)"
    );
}

#[test]
fn m34_list_paragraphs_have_contextual_spacing() {
    let doc = with_list(
        doc_with_paragraphs(&["A", "B"]),
        ListKind::Bullet,
        &[(0, 0), (1, 0)],
    );
    let g = gap_pt(&doc);
    assert!(g.abs() < 0.05, "gap {g} pt, expected 0");
}

#[test]
fn m35_space_before_suppressed_after_page_break() {
    let mut ed = plain_editor(&["One|", "Two"]);
    ed.insert_break(BreakKind::Page);
    ed.apply_para_props(&|p| p.space_before = Some(240));
    let l = layout(&ed.doc);
    assert!(l.pages.len() >= 2);
    let first = body_lines(&l, 1)[0];
    assert!(
        (first.rect.y - l.pages[1].body.y).abs() < 0.05,
        "line at {} body top {}",
        first.rect.y,
        l.pages[1].body.y
    );
}

#[test]
fn m36_orphan_control_moves_the_whole_paragraph() {
    // 20 pt exact lines, no paragraph spacing: a Letter page body (648 pt) holds 32.
    let exact = ParaProps {
        line: Some(400),
        line_rule: Some(LineRule::Exact),
        space_after: Some(0),
        space_before: Some(0),
        ..ParaProps::default()
    };
    let mut blocks: Vec<Block> = (0..31)
        .map(|i| {
            Block::Paragraph(Paragraph::with_text(
                exact.clone(),
                &format!("line {i}"),
                RunProps::default(),
            ))
        })
        .collect();
    let long = "word ".repeat(60);
    blocks.push(Block::Paragraph(Paragraph::with_text(
        exact.clone(),
        long.trim_end(),
        RunProps::default(),
    )));
    let doc = doc_with_blocks(blocks);
    let l = layout(&doc);
    let last = BlockPath::top(31);
    let on_page = |p: usize| body_lines(&l, p).iter().filter(|x| x.path == last).count();
    assert!(
        on_page(1) >= 3,
        "the long paragraph is at least three lines, all on page 2"
    );
    assert_eq!(on_page(0), 0, "no orphan line left on page 1");
}

#[test]
fn extra_selection_change_and_check_every_step() {
    // Not a matrix row: the same gestures keep the model valid throughout.
    let mut ed = editor(&["Hello world. Second sentence|"]);
    let l = no_layout();
    for m in [
        Move::WordLeft,
        Move::Left,
        Move::LineStart,
        Move::LineEnd,
        Move::DocStart,
        Move::DocEnd,
    ] {
        ed.move_caret(m, true, &l);
        check(&ed);
    }
    ed.sel = Selection::caret(at(0, 0));
    ed.select_paragraph_at(&at(0, 3));
    assert_eq!(ed.selected_text(), "Hello world. Second sentence");
}

#[test]
fn m90_border_lines_autoformat() {
    for (typed, style, size) in [
        ("---", "single", 6),
        ("___", "single", 12),
        ("===", "double", 6),
        ("***", "dotted", 18),
        ("~~~", "wave", 6),
        ("#####", "thinThickThinSmallGap", 18),
    ] {
        let mut ed = editor(&["Title", "|"]);
        ed.type_text(typed);
        ed.insert_break(BreakKind::Paragraph);
        assert_eq!(texts(&ed), vec!["Title", "", ""], "{typed}");
        let b = bpara(&ed, 1).props.borders.clone().expect("a border");
        let bottom = b.bottom.expect("bottom");
        assert_eq!(
            (bottom.style.as_str(), bottom.size),
            (style, size),
            "{typed}"
        );
        assert!(
            bpara(&ed, 2).props.borders.is_none(),
            "the next paragraph has none"
        );
        assert_eq!(caret(&ed), (2, 0));
        // Undo brings the characters back (the paragraph break stays).
        assert!(ed.undo());
        assert_eq!(texts(&ed), vec!["Title", typed, ""]);
        assert!(bpara(&ed, 1).props.borders.is_none());
    }
    // Not a border: other text, too few characters, mixed characters, option off.
    for typed in ["--", "-=-", "a---", "--- x"] {
        let mut ed = editor(&["|"]);
        ed.type_text(typed);
        ed.insert_break(BreakKind::Paragraph);
        assert!(bpara(&ed, 0).props.borders.is_none(), "{typed}");
    }
    let mut ed = editor(&["|"]);
    ed.autocorrect.border_lines = false;
    ed.type_text("---");
    ed.insert_break(BreakKind::Paragraph);
    assert_eq!(texts(&ed), vec!["---", ""]);
}
