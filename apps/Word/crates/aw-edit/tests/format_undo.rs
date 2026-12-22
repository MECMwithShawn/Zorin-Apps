//! Character/paragraph formatting (§4.2, §11), undo grouping (§8) and caret rules (§2).

mod common;

use aw_edit::{AutoCorrectOptions, BreakKind, CaseChange, DeleteKind, Editor, Move, Toggle};
use aw_model::testing::*;
use aw_model::{
    Affinity, Block, ColorRef, DocPos, Highlight, Justify, LineRule, RunProps, Selection,
    UnderlineStyle, VertAlign,
};
use common::*;

// --- character formatting ------------------------------------------------------------------

#[test]
fn toggle_on_mixed_selection_turns_on_then_off() {
    let doc = doc_with_blocks(vec![Block::Paragraph(para_with_runs(&[
        ("bold", bold()),
        (" plain", RunProps::default()),
    ]))]);
    let mut ed = editor_for(doc, (0, 0));
    ed.set_caret(at(0, 10), Affinity::Downstream, true);
    assert_eq!(ed.selection_format().bold, None, "mixed");
    ed.toggle(Toggle::Bold);
    assert!(resolved_at(&ed, 0, 6).bold);
    assert_eq!(bpara(&ed, 0).spans.len(), 1, "runs merge after the change");
    assert_eq!(ed.selection_format().bold, Some(true));
    ed.toggle(Toggle::Bold);
    assert!(!resolved_at(&ed, 0, 0).bold);
    assert_eq!(
        run_at(&ed, 0, 0).bold,
        None,
        "no redundant w:b val=0 against a plain style"
    );
    assert_eq!(ed.undo_label().as_deref(), Some("Undo Bold"));
    check(&ed);
}

#[test]
fn toggles_against_style_formatting() {
    // Heading 1 is not bold in Word 365, Title neither; use Strong (bold char style).
    let mut ed = plain_editor(&["[strong] text"]);
    ed.apply_style("Strong");
    assert!(resolved_at(&ed, 0, 0).bold);
    ed.toggle(Toggle::Bold);
    assert!(!resolved_at(&ed, 0, 0).bold);
    assert_eq!(
        run_at(&ed, 0, 0).bold,
        Some(false),
        "explicit off over a bold style"
    );
}

#[test]
fn exclusive_toggles() {
    let mut ed = plain_editor(&["[text]"]);
    ed.toggle(Toggle::Superscript);
    ed.toggle(Toggle::Subscript);
    assert_eq!(resolved_at(&ed, 0, 0).vert_align, VertAlign::Subscript);
    ed.toggle(Toggle::Strikethrough);
    ed.toggle(Toggle::DoubleStrikethrough);
    let r = resolved_at(&ed, 0, 0);
    assert!(r.dstrike && !r.strike);
    ed.toggle(Toggle::SmallCaps);
    ed.toggle(Toggle::AllCaps);
    let r = resolved_at(&ed, 0, 0);
    assert!(r.caps && !r.small_caps);
    ed.toggle(Toggle::DoubleUnderline);
    assert_eq!(resolved_at(&ed, 0, 0).underline, UnderlineStyle::Double);
    ed.toggle(Toggle::Underline);
    assert_eq!(
        resolved_at(&ed, 0, 0).underline,
        UnderlineStyle::None,
        "already underlined: off"
    );
    ed.toggle(Toggle::Hidden);
    assert!(resolved_at(&ed, 0, 0).hidden);
    let f = ed.selection_format();
    assert_eq!(
        (f.all_caps, f.hidden, f.subscript),
        (Some(true), Some(true), Some(true))
    );
}

#[test]
fn font_size_color_highlight_underline() {
    let mut ed = plain_editor(&["[abc]"]);
    ed.set_font("Caladea");
    ed.set_size(13.3);
    ed.set_color(Some(ColorRef::rgb(0xFF0000)));
    ed.set_highlight(Some(Highlight::Yellow));
    ed.set_underline(Some(UnderlineStyle::Wave));
    let r = resolved_at(&ed, 0, 1);
    assert_eq!(r.font_ascii, "Caladea");
    assert_eq!(r.size_pt(), 13.5);
    assert_eq!(r.color, Some(0xFF0000));
    assert_eq!(r.highlight, Some(Highlight::Yellow));
    assert_eq!(r.underline, UnderlineStyle::Wave);
    let f = ed.selection_format();
    assert_eq!(f.font.as_deref(), Some("Caladea"));
    assert_eq!(f.size, Some(13.5));
    assert_eq!(f.color, Some(0xFF0000));
    assert_eq!(f.highlight, Some(Highlight::Yellow));
    ed.set_color(None);
    ed.set_highlight(None);
    ed.set_underline(None);
    let r = resolved_at(&ed, 0, 1);
    assert_eq!(
        (r.color, r.highlight, r.underline),
        (None, None, UnderlineStyle::None)
    );
    // Theme fonts.
    ed.set_font("+Headings");
    assert_eq!(resolved_at(&ed, 0, 1).font_ascii, "Aptos Display");
    ed.set_size(5000.0);
    assert_eq!(resolved_at(&ed, 0, 1).size_pt(), 1638.0);
    check(&ed);
}

#[test]
fn grow_shrink_mixed_sizes_step_individually() {
    let doc = doc_with_blocks(vec![Block::Paragraph(para_with_runs(&[
        (
            "a",
            RunProps {
                size: Some(22),
                ..RunProps::default()
            },
        ),
        (
            "b",
            RunProps {
                size: Some(144),
                ..RunProps::default()
            },
        ),
    ]))]);
    let mut ed = editor_for(doc, (0, 0));
    ed.set_caret(at(0, 2), Affinity::Downstream, true);
    assert_eq!(ed.selection_format().size, None);
    ed.grow_font(true, false);
    assert_eq!(resolved_at(&ed, 0, 0).size_pt(), 12.0);
    assert_eq!(resolved_at(&ed, 0, 1).size_pt(), 80.0);
    ed.grow_font(false, false);
    assert_eq!(resolved_at(&ed, 0, 1).size_pt(), 72.0);
}

#[test]
fn apply_run_props_and_repeat() {
    let mut ed = plain_editor(&["[one] two"]);
    ed.apply_run_props(&|p| {
        p.char_spacing = Some(40);
        p.italic = Some(true);
    });
    assert_eq!(run_at(&ed, 0, 0).char_spacing, Some(40));
    ed.set_caret(at(0, 4), Affinity::Downstream, false);
    ed.set_caret(at(0, 7), Affinity::Downstream, true);
    assert!(ed.repeat());
    let r = run_at(&ed, 0, 5);
    assert_eq!((r.char_spacing, r.italic), (Some(40), Some(true)));
}

#[test]
fn clear_formatting_variants() {
    let doc = doc_with_blocks(vec![Block::Paragraph(para_with_runs(&[(
        "text",
        RunProps {
            bold: Some(true),
            highlight: Some(Highlight::Yellow),
            style: Some("Strong".into()),
            ..RunProps::default()
        },
    )]))]);
    let mut doc = styled(doc, 0, "heading 2");
    body_paragraph_mut(&mut doc, 0).props.jc = Some(Justify::Center);
    doc.ensure_builtin_style("Strong");
    let mut ed = editor_for(doc.clone(), (0, 0));
    ed.set_caret(at(0, 4), Affinity::Downstream, true);
    ed.clear_formatting(false);
    let r = run_at(&ed, 0, 0);
    assert_eq!(
        (r.bold, r.style.as_deref(), r.highlight),
        (None, None, None)
    );
    assert_eq!(
        style_name(&ed, 0),
        "Heading 2",
        "Ctrl+Space keeps the paragraph"
    );
    let mut ed = editor_for(doc, (0, 0));
    ed.set_caret(at(0, 4), Affinity::Downstream, true);
    ed.clear_formatting(true);
    let r = run_at(&ed, 0, 0);
    assert_eq!(
        r.highlight,
        Some(Highlight::Yellow),
        "Clear All Formatting keeps highlight"
    );
    assert_eq!(r.bold, None);
    assert_eq!(style_name(&ed, 0), "Normal");
    assert_eq!(bpara(&ed, 0).props.jc, None);
    check(&ed);
}

#[test]
fn case_changes() {
    let mut ed = plain_editor(&["[hello WORLD. second one]"]);
    ed.change_case(CaseChange::Title);
    assert_eq!(texts(&ed), vec!["Hello World. Second One"]);
    ed.change_case(CaseChange::Sentence);
    assert_eq!(texts(&ed), vec!["Hello world. Second one"]);
    ed.change_case(CaseChange::Toggle);
    assert_eq!(texts(&ed), vec!["hELLO WORLD. sECOND ONE"]);
    ed.change_case(CaseChange::Upper);
    assert_eq!(texts(&ed), vec!["HELLO WORLD. SECOND ONE"]);
    ed.change_case(CaseChange::Lower);
    assert_eq!(texts(&ed), vec!["hello world. second one"]);
    // Collapsed caret: the word at the caret.
    let mut ed = plain_editor(&["one tw|o three"]);
    ed.change_case(CaseChange::Upper);
    assert_eq!(texts(&ed), vec!["one TWO three"]);
    let mut ed = plain_editor(&["one two| three"]);
    ed.change_case(CaseChange::Upper);
    assert_eq!(texts(&ed), vec!["one TWO three"]);
    // Sentence case mid-sentence keeps the first letter lower.
    let mut ed = plain_editor(&["Some [WORDS here]"]);
    ed.change_case(CaseChange::Sentence);
    assert_eq!(texts(&ed), vec!["Some words here"]);
    // Length-changing mappings keep the selection on the text.
    let mut ed = plain_editor(&["[straße]"]);
    ed.change_case(CaseChange::Upper);
    assert_eq!(texts(&ed), vec!["STRASSE"]);
    assert_eq!(ed.selected_text(), "STRASSE");
    check(&ed);
}

#[test]
fn format_painter_single_and_sticky() {
    let doc = doc_with_blocks(vec![
        Block::Paragraph(para_with_runs(&[
            ("source", bold()),
            (" x", RunProps::default()),
        ])),
        Block::Paragraph(para("one two three")),
    ]);
    let mut ed = editor_for(doc, (0, 2));
    ed.copy_format(false);
    assert!(ed.format_painter_armed());
    ed.select_word_at(&at(1, 1));
    assert!(!ed.paste_format(), "single use: disarmed afterwards");
    assert!(resolved_at(&ed, 1, 0).bold);
    assert!(!resolved_at(&ed, 1, 4).bold);
    assert!(!ed.paste_format(), "not armed");
    ed.set_caret(at(0, 2), Affinity::Downstream, false);
    ed.copy_format(true);
    ed.select_word_at(&at(1, 5));
    assert!(ed.paste_format());
    ed.select_word_at(&at(1, 9));
    assert!(ed.paste_format());
    assert!(resolved_at(&ed, 1, 9).bold);
    ed.cancel_format_painter();
    assert!(!ed.format_painter_armed());
    // Whole paragraphs carry paragraph formatting.
    let mut doc = doc_with_paragraphs(&["centred", "plain"]);
    body_paragraph_mut(&mut doc, 0).props.jc = Some(Justify::Center);
    let mut ed = editor_for(doc, (0, 0));
    ed.select_paragraph_at(&at(0, 0));
    ed.copy_format(false);
    ed.select_paragraph_at(&at(1, 0));
    ed.paste_format();
    assert_eq!(bpara(&ed, 1).props.jc, Some(Justify::Center));
    check(&ed);
}

#[test]
fn styles_paragraph_character_and_linked() {
    let mut ed = plain_editor(&["[a", "b]", "c"]);
    ed.apply_style("heading 1");
    assert_eq!(
        (style_name(&ed, 0), style_name(&ed, 1), style_name(&ed, 2)),
        ("Heading 1".into(), "Heading 1".into(), "Normal".into())
    );
    assert_eq!(
        ed.selection_format().style_name.as_deref(),
        Some("Heading 1")
    );
    ed.apply_style("Normal");
    assert_eq!(
        bpara(&ed, 0).props.style,
        None,
        "Normal is written as no pStyle"
    );
    // A partial selection gets the linked character style.
    let mut ed = plain_editor(&["one [two] three"]);
    ed.apply_style("heading 1");
    assert_eq!(style_name(&ed, 0), "Normal");
    let cs = run_at(&ed, 0, 4).style.unwrap();
    assert_eq!(ed.doc.paragraph_style_name(&cs), "Heading 1 Char");
    // Character style at a caret inside a word applies to the word.
    let mut ed = plain_editor(&["one t|wo"]);
    ed.apply_style("Emphasis");
    assert!(resolved_at(&ed, 0, 4).italic);
    assert!(!resolved_at(&ed, 0, 0).italic);
    // Unknown names do nothing.
    let before = ed.doc.clone();
    ed.apply_style("No Such Style");
    assert!(ed.doc == before);
    check(&ed);
}

#[test]
fn paragraph_formatting_commands() {
    let mut ed = plain_editor(&["[a", "b]"]);
    ed.set_alignment(Justify::Center);
    assert_eq!(bpara(&ed, 0).props.jc, Some(Justify::Center));
    assert_eq!(ed.selection_format().jc, Some(Justify::Center));
    ed.set_alignment(Justify::Left);
    assert_eq!(bpara(&ed, 1).props.jc, None, "Left is the style's value");
    ed.apply_para_props(&|p| {
        p.line = Some(480);
        p.line_rule = Some(LineRule::Auto);
        p.section = Some(Box::new(aw_model::SectionProps::letter())); // ignored
    });
    assert_eq!(
        ed.selection_format().line_spacing,
        Some((480, LineRule::Auto))
    );
    assert!(
        bpara(&ed, 0).props.section.is_none(),
        "section breaks are not paragraph formatting"
    );
    ed.indent(true);
    ed.indent(true);
    assert_eq!(bpara(&ed, 0).props.ind_left, Some(1440));
    ed.indent(false);
    assert_eq!(bpara(&ed, 0).props.ind_left, Some(720));
    // A selection ending at the start of a paragraph does not touch it.
    let mut ed = plain_editor(&["[a", "]b"]);
    ed.set_alignment(Justify::Right);
    assert_eq!(bpara(&ed, 1).props.jc, None);
    check(&ed);
}

// --- undo ------------------------------------------------------------------------------------

#[test]
fn backspace_absorbed_by_typing_and_direction_changes() {
    let mut ed = plain_editor(&["start |"]);
    ed.type_text("abc");
    ed.delete(DeleteKind::Backward);
    ed.type_text("d");
    assert_eq!(texts(&ed), vec!["start abd"]);
    assert_eq!(ed.undo_labels(), vec!["Typing"], "one record");
    assert!(ed.undo());
    assert_eq!(texts(&ed), vec!["start "]);
    // Backspace beyond the typed text starts a delete record.
    let mut ed = plain_editor(&["start |"]);
    ed.type_text("ab");
    ed.delete(DeleteKind::Backward);
    ed.delete(DeleteKind::Backward);
    ed.delete(DeleteKind::Backward);
    ed.delete(DeleteKind::Backward);
    assert_eq!(texts(&ed), vec!["star"]);
    assert_eq!(ed.undo_labels().len(), 2);
    assert!(ed.undo());
    assert_eq!(texts(&ed), vec!["start "]);
    // Delete after typing is a new record (direction change).
    let mut ed = plain_editor(&["ab|cd"]);
    ed.type_text("x");
    ed.delete(DeleteKind::Forward);
    ed.delete(DeleteKind::Forward);
    assert_eq!(texts(&ed), vec!["abx"]);
    assert_eq!(ed.undo_labels().len(), 2);
    assert!(ed.undo());
    assert_eq!(texts(&ed), vec!["abxcd"]);
}

#[test]
fn typing_over_a_selection_is_one_record() {
    let doc = doc_with_blocks(vec![Block::Paragraph(para_with_runs(&[
        ("ab", RunProps::default()),
        ("cd", bold()),
    ]))]);
    let mut ed = editor_for(doc, (0, 0));
    ed.autocorrect = AutoCorrectOptions::none();
    ed.set_caret(at(0, 2), Affinity::Downstream, false);
    ed.set_caret(at(0, 4), Affinity::Downstream, true);
    ed.type_text("XY");
    assert_eq!(texts(&ed), vec!["abXY"]);
    assert!(
        resolved_at(&ed, 0, 2).bold,
        "inherits the first selected character"
    );
    assert!(ed.undo());
    assert_eq!(texts(&ed), vec!["abcd"]);
    assert_eq!(
        ed.selected_text(),
        "cd",
        "the deleted text is selected again"
    );
    assert!(ed.redo());
    assert_eq!(texts(&ed), vec!["abXY"]);
}

#[test]
fn enter_closes_typing_and_formatting_never_merges() {
    let mut ed = plain_editor(&["|"]);
    ed.type_text("one");
    ed.insert_break(BreakKind::Paragraph);
    ed.type_text("two");
    assert_eq!(ed.undo_labels(), vec!["Typing", "Typing", "Typing"]);
    ed.select_all();
    ed.toggle(Toggle::Bold);
    ed.toggle(Toggle::Bold);
    assert_eq!(
        ed.undo_labels()[..2],
        ["Bold".to_owned(), "Bold".to_owned()]
    );
    assert_eq!(ed.undo_many(2), 2);
    assert_eq!(ed.undo_many(10), 3);
    assert!(!ed.can_undo());
    assert_eq!(texts(&ed), vec![""]);
    assert_eq!(ed.redo_label().as_deref(), Some("Redo Typing"));
}

#[test]
fn dirty_tracking_follows_the_saved_state() {
    let mut ed = plain_editor(&["|"]);
    assert!(!ed.is_dirty());
    let r0 = ed.revision();
    ed.type_text("abc");
    assert!(ed.is_dirty());
    assert!(ed.revision() > r0);
    ed.mark_saved();
    assert!(!ed.is_dirty());
    ed.type_text("d");
    assert!(ed.is_dirty());
    assert!(ed.undo());
    assert!(!ed.is_dirty(), "back at the saved state");
    assert!(ed.undo());
    assert!(ed.is_dirty());
    assert!(ed.redo());
    assert!(!ed.is_dirty());
    // Pure selection changes neither dirty the document nor change the revision.
    let r = ed.revision();
    ed.move_caret(Move::DocStart, false, &no_layout());
    ed.select_all();
    assert_eq!(ed.revision(), r);
}

#[test]
fn undo_depth_is_bounded() {
    let mut ed = plain_editor(&["|"]);
    for i in 0..1100 {
        ed.insert_text(&format!("{}", i % 10));
    }
    assert_eq!(ed.undo_labels().len(), 1000);
}

// --- caret -------------------------------------------------------------------------------------

#[test]
fn left_right_cross_paragraphs_and_collapse() {
    let mut ed = plain_editor(&["ab", "|cd"]);
    let l = no_layout();
    ed.move_caret(Move::Left, false, &l);
    assert_eq!(caret(&ed), (0, 2));
    ed.move_caret(Move::Right, false, &l);
    assert_eq!(caret(&ed), (1, 0));
    ed.move_caret(Move::Right, true, &l);
    ed.move_caret(Move::Right, true, &l);
    assert_eq!(ed.selected_text(), "cd");
    ed.move_caret(Move::Left, false, &l);
    assert_eq!(caret(&ed), (1, 0), "Left collapses to the start");
    ed.move_caret(Move::DocEnd, true, &l);
    ed.move_caret(Move::Right, false, &l);
    assert_eq!(caret(&ed), (1, 2), "Right collapses to the end");
    ed.move_caret(Move::Right, false, &l);
    assert_eq!(caret(&ed), (1, 2), "end of story");
    ed.move_caret(Move::DocStart, false, &l);
    ed.move_caret(Move::Left, false, &l);
    assert_eq!(caret(&ed), (0, 0));
}

#[test]
fn graphemes_and_hidden_text() {
    let mut ed = plain_editor(&["|e\u{301}x\u{1F468}\u{200D}\u{1F469}y"]);
    let l = no_layout();
    ed.move_caret(Move::Right, false, &l);
    assert_eq!(caret(&ed), (0, 3));
    ed.move_caret(Move::Right, false, &l);
    ed.move_caret(Move::Right, false, &l);
    assert_eq!(caret(&ed), (0, 15));
    ed.delete(DeleteKind::Backward);
    assert_eq!(texts(&ed), vec!["e\u{301}xy"]);
    // Hidden text is skipped by caret movement.
    let doc = doc_with_blocks(vec![Block::Paragraph(para_with_runs(&[
        ("ab", RunProps::default()),
        (
            "HID",
            RunProps {
                hidden: Some(true),
                ..RunProps::default()
            },
        ),
        ("cd", RunProps::default()),
    ]))]);
    let mut ed = editor_for(doc, (0, 1));
    ed.move_caret(Move::Right, false, &l);
    assert_eq!(caret(&ed), (0, 2));
    ed.move_caret(Move::Right, false, &l);
    assert_eq!(
        caret(&ed),
        (0, 6),
        "jumped over the hidden run and one visible char"
    );
    ed.move_caret(Move::Left, false, &l);
    assert_eq!(caret(&ed), (0, 2), "lands before the hidden text");
    ed.options.show_hidden_text = true;
    ed.move_caret(Move::Right, false, &l);
    assert_eq!(caret(&ed), (0, 3));
}

#[test]
fn paragraph_and_story_moves() {
    let mut ed = plain_editor(&["one", "tw|o", "three"]);
    let l = no_layout();
    ed.move_caret(Move::ParagraphUp, false, &l);
    assert_eq!(caret(&ed), (1, 0));
    ed.move_caret(Move::ParagraphUp, false, &l);
    assert_eq!(caret(&ed), (0, 0));
    ed.move_caret(Move::ParagraphDown, false, &l);
    ed.move_caret(Move::ParagraphDown, false, &l);
    ed.move_caret(Move::ParagraphDown, false, &l);
    assert_eq!(caret(&ed), (2, 5), "last paragraph: to its end");
    ed.move_caret(Move::DocStart, true, &l);
    assert_eq!(ed.selected_text(), "one\ntwo\nthree");
    // Headless Up/Down step paragraphs keeping the offset.
    let mut ed = plain_editor(&["abcdef", "ab", "abcdef|"]);
    ed.move_caret(Move::Up, false, &l);
    assert_eq!(caret(&ed), (1, 2));
    ed.move_caret(Move::Up, false, &l);
    assert_eq!(caret(&ed), (0, 6));
    ed.move_caret(Move::Up, false, &l);
    assert_eq!(caret(&ed), (0, 6), "Up on the first line does nothing");
    ed.move_caret(Move::Up, true, &l);
    assert_eq!(
        caret(&ed),
        (0, 0),
        "Shift+Up on the first line extends to the start"
    );
}

#[test]
fn malformed_positions_are_clamped() {
    let mut ed = plain_editor(&["abc", "de"]);
    ed.sel = Selection::caret(DocPos::new(BODY, aw_model::BlockPath(vec![9, 9, 9]), 999));
    ed.type_text("x");
    check(&ed);
    assert_eq!(
        texts(&ed),
        vec!["abc", "dex"],
        "clamped to the nearest paragraph's end"
    );
    ed.set_caret(DocPos::body(1, 777), Affinity::Downstream, false);
    assert_eq!(caret(&ed), (1, 3));
    ed.sel.anchor = DocPos::new(
        aw_model::StoryId::Footnote(aw_model::NoteId(5)),
        aw_model::BlockPath(vec![0]),
        0,
    );
    ed.delete(DeleteKind::Backward);
    check(&ed);
    // A position inside a grapheme snaps to its start.
    let mut ed = plain_editor(&["e\u{301}z"]);
    ed.set_caret(at(0, 2), Affinity::Downstream, false);
    assert_eq!(caret(&ed), (0, 0));
}

#[test]
fn typing_after_a_link_does_not_extend_it() {
    let mut ed = editor(&["see |"]);
    ed.autocorrect = AutoCorrectOptions::none();
    ed.insert_hyperlink("https://example.org", Some("site"));
    ed.type_text("!");
    let p = bpara(&ed, 0);
    let i = p.span_index_at(8).unwrap();
    assert!(p.spans[i].link.is_none());
    assert!(
        p.spans[i].props.style.is_none(),
        "no Hyperlink style on the new text"
    );
    // Inside a link typing extends it.
    ed.set_caret(at(0, 5), Affinity::Downstream, false);
    ed.type_text("X");
    assert!(ed.hyperlink_at(&at(0, 5)).is_some());
    check(&ed);
}

#[test]
fn autocorrect_runs_on_enter_and_each_is_undoable() {
    let mut ed = editor(&["see teh|"]);
    ed.insert_break(BreakKind::Paragraph);
    // Enter completes "teh" only; "see" was never completed by a delimiter.
    assert_eq!(texts(&ed), vec!["see the", ""]);
    assert!(ed.undo()); // the Enter
    assert_eq!(texts(&ed), vec!["see the"]);
    assert!(ed.undo()); // the correction
    assert_eq!(texts(&ed), vec!["see teh"]);
    // Options switch rules off.
    let mut ed = editor(&["|"]);
    ed.autocorrect.smart_quotes = false;
    ed.autocorrect.capitalize_sentences = false;
    ed.type_text("\"x\" (c) ");
    assert_eq!(texts(&ed), vec!["\"x\" \u{A9} "]);
    ed.autocorrect.symbols = false;
    ed.type_text("(r) ");
    assert_eq!(texts(&ed), vec!["\"x\" \u{A9} (r) "]);
    // Ordinals through the editor.
    let mut ed = editor(&["the 2nd|"]);
    ed.type_text(" ");
    assert_eq!(resolved_at(&ed, 0, 5).vert_align, VertAlign::Superscript);
    assert_eq!(resolved_at(&ed, 0, 4).vert_align, VertAlign::Baseline);
}

#[test]
fn selection_format_reports_context() {
    let mut ed = editor(&["see |"]);
    ed.insert_hyperlink("https://e.org", Some("x"));
    ed.set_caret(at(0, 4), Affinity::Downstream, false);
    assert!(ed.selection_format().has_link);
    let png = vec![0x89u8, b'P', b'N', b'G'];
    ed.set_caret(at(0, 0), Affinity::Downstream, false);
    ed.insert_image(png, "PNG", (100.0, 50.0), "");
    let f = ed.selection_format();
    assert!(f.image_selected);
    assert!(!f.in_header_footer);
    let Some(aw_model::InlineObject::Image(img)) = bpara(&ed, 0).objects.first().cloned() else {
        panic!()
    };
    assert_eq!(img.name, "Picture 1");
    assert_eq!(ed.doc.images.get(img.image).unwrap().ext, "png");
    ed.resize_image(&at(0, 0), (50.0, 25.0));
    let Some(aw_model::InlineObject::Image(img)) = bpara(&ed, 0).objects.first().cloned() else {
        panic!()
    };
    assert_eq!(img.cx, aw_model::pt_to_emu(50.0));
    check(&ed);
}

#[test]
fn hyperlink_commands() {
    let mut ed = plain_editor(&["click [here] now"]);
    ed.insert_hyperlink("https://example.org/a", None);
    let l = ed.hyperlink_at(&at(0, 7)).unwrap();
    assert_eq!(l.url.as_deref(), Some("https://example.org/a"));
    assert!(ed.hyperlink_at(&at(0, 2)).is_none());
    // Editing at a caret inside the link changes the whole link.
    ed.set_caret(at(0, 8), Affinity::Downstream, false);
    ed.insert_hyperlink("#Bookmark1", None);
    let l = ed.hyperlink_at(&at(0, 6)).unwrap();
    assert_eq!(l.anchor.as_deref(), Some("Bookmark1"));
    ed.insert_hyperlink("https://x.org", Some("there"));
    assert_eq!(texts(&ed), vec!["click there now"]);
    ed.set_caret(at(0, 7), Affinity::Downstream, false);
    ed.remove_hyperlink();
    assert!(ed.hyperlink_at(&at(0, 7)).is_none());
    assert!(run_at(&ed, 0, 7).style.is_none());
    check(&ed);
}

#[test]
fn fields_and_breaks() {
    let mut ed = plain_editor(&["Page |"]);
    ed.insert_field(aw_model::FieldKind::Page);
    let p = bpara(&ed, 0);
    assert!(matches!(
        p.objects[0],
        aw_model::InlineObject::Field {
            kind: aw_model::FieldKind::Page,
            ..
        }
    ));
    ed.insert_break(BreakKind::Line);
    ed.insert_break(BreakKind::Page);
    assert_eq!(texts(&ed), vec!["Page \u{FFFC}\u{B}\u{C}", ""]);
    ed.insert_break(BreakKind::SectionContinuous);
    let secs = ed.doc.sections();
    assert_eq!(secs.len(), 2);
    assert_eq!(
        ed.doc.final_section.start,
        aw_model::SectionStart::Continuous
    );
    assert_eq!(secs[0].1.start, aw_model::SectionStart::NextPage);
    check(&ed);
    // Backspace at the start of the section's next paragraph keeps the break.
    let n = ed.doc.body.blocks.len();
    ed.set_caret(at(n - 1, 0), Affinity::Downstream, false);
    ed.type_text("z");
    ed.set_caret(at(n - 1, 0), Affinity::Downstream, false);
    ed.delete(DeleteKind::Backward);
    assert_eq!(
        ed.doc.sections().len(),
        2,
        "the section break mark survives the merge"
    );
    check(&ed);
}

#[test]
fn section_props_apply_to_the_caret_section() {
    let mut ed = plain_editor(&["one|", "two"]);
    ed.insert_break(BreakKind::SectionNextPage);
    ed.apply_section_props(&|s| s.landscape = true);
    assert!(ed.current_section().landscape);
    ed.set_caret(at(0, 0), Affinity::Downstream, false);
    assert!(!ed.current_section().landscape);
    ed.select_all();
    ed.apply_section_props(&|s| s.margin_left = 720);
    assert!(ed.doc.sections().iter().all(|(_, s)| s.margin_left == 720));
    check(&ed);
}

#[test]
fn editor_new_with_odd_input_is_valid() {
    let mut doc = doc_with_paragraphs(&["x"]);
    doc.body.blocks.clear();
    let ed = Editor::new(doc);
    check(&ed);
    let ed = Editor::new(aw_docx::import_plain_text("a\tb\nc"));
    check(&ed);
}

#[test]
fn garbage_selections_never_panic() {
    let doc = doc_with_blocks(vec![
        Block::Paragraph(para("text")),
        text_table(&[&["a", "b"]]),
        Block::Paragraph(para("")),
    ]);
    let mut ed = Editor::new(doc);
    let garbage = || Selection {
        anchor: DocPos::new(BODY, aw_model::BlockPath(vec![]), 55),
        focus: DocPos::new(BODY, aw_model::BlockPath(vec![1, 7]), 9),
        affinity: Affinity::Upstream,
        cells: Some(aw_model::CellRange {
            story: BODY,
            table: aw_model::BlockPath(vec![0]),
            first_row: 3,
            last_row: 1,
            first_col: 9,
            last_col: 2,
        }),
    };
    ed.sel = garbage();
    let _ = ed.copy();
    let _ = ed.selected_text();
    let _ = ed.selection_format();
    let _ = ed.counts(None, true);
    let _ = ed.current_numbering();
    let _ = ed.current_section();
    let _ = ed.find_all("a", &aw_edit::FindOptions::default());
    let _ = ed.hyperlink_at(&DocPos::new(BODY, aw_model::BlockPath(vec![]), 3));
    for op in [
        aw_edit::TableEdit::MergeCells,
        aw_edit::TableEdit::InsertColumnLeft,
        aw_edit::TableEdit::DeleteRows,
    ] {
        ed.sel = garbage();
        ed.table_edit(op);
        check(&ed);
    }
    ed.sel = garbage();
    ed.toggle(Toggle::Bold);
    ed.sel = garbage();
    ed.type_text("x");
    ed.sel = garbage();
    ed.paste_text("p\nq");
    ed.sel = garbage();
    ed.delete(DeleteKind::Backward);
    check(&ed);
}

#[test]
fn page_number_is_one_undo_step() {
    let mut ed = plain_editor(&["body|"]);
    ed.insert_page_number(false, Justify::Right);
    assert_eq!(ed.undo_labels(), vec!["Page Number"]);
    assert!(matches!(
        ed.sel.focus.story,
        aw_model::StoryId::HeaderFooter(_)
    ));
    assert!(ed.undo());
    assert!(ed.doc.headers_footers.is_empty());
    assert_eq!(caret(&ed), (0, 4), "back in the body");
}
