//! Visual caret movement and line selection against a real aw-layout layout.

mod common;

use std::sync::Arc;

use aw_edit::{BreakKind, Editor, Move, SelectUnit};
use aw_layout::{LayoutDoc, LayoutOptions, Layouter, LineIdx};
use aw_model::testing::*;
use aw_model::{Affinity, BlockPath, Document, StoryId};
use common::*;

fn layout(doc: &Document) -> Arc<LayoutDoc> {
    let fonts = aw_text::FontSystem::new();
    Layouter::new().layout(doc, &fonts, &LayoutOptions::default())
}

/// Body lines of a page with their indices.
fn body_lines(l: &LayoutDoc, page: usize) -> Vec<(LineIdx, &aw_layout::LineBox)> {
    l.pages[page]
        .lines
        .iter()
        .enumerate()
        .filter(|(_, x)| x.story == StoryId::Body)
        .map(|(i, x)| {
            (
                LineIdx {
                    page: page as u32,
                    line: i as u32,
                },
                x,
            )
        })
        .collect()
}

fn narrow(texts: &[&str]) -> Document {
    let mut doc = doc_with_paragraphs(texts);
    doc.final_section.page_width = 1440 * 4;
    doc
}

#[test]
fn up_down_within_a_wrapped_paragraph() {
    let doc = narrow(&["The quick brown fox jumps over the lazy dog again and again and again"]);
    let l = layout(&doc);
    let lines = body_lines(&l, 0);
    assert!(lines.len() >= 3);
    let mut ed = editor_for(doc, (0, 2));
    ed.move_caret(Move::Down, false, &l);
    let (_, second) = lines[1];
    assert!(ed.sel.focus.offset >= second.start && ed.sel.focus.offset <= second.end);
    ed.move_caret(Move::Down, true, &l);
    ed.move_caret(Move::Up, true, &l);
    ed.move_caret(Move::Up, true, &l);
    assert_eq!(caret(&ed), (0, 2), "back where it started (goal x kept)");
    // Down on the last line does nothing; with Shift it extends to the end.
    ed.move_caret(Move::DocEnd, false, &l);
    ed.move_caret(Move::Down, false, &l);
    assert_eq!(caret(&ed).1, bpara(&ed, 0).len());
    check(&ed);
}

#[test]
fn end_stops_before_a_manual_line_break() {
    let mut ed = plain_editor(&["first|second"]);
    ed.insert_break(BreakKind::Line);
    let l = layout(&ed.doc);
    ed.set_caret(at(0, 1), Affinity::Downstream, false);
    ed.move_caret(Move::LineEnd, false, &l);
    assert_eq!(caret(&ed), (0, 5), "before the break character");
    ed.move_caret(Move::Down, false, &l);
    ed.move_caret(Move::LineStart, false, &l);
    assert_eq!(caret(&ed), (0, 6), "the second line starts after the break");
    ed.move_caret(Move::LineEnd, false, &l);
    assert_eq!(caret(&ed), (0, 12));
}

#[test]
fn page_down_moves_a_page() {
    let texts: Vec<String> = (0..120).map(|i| format!("Paragraph number {i}")).collect();
    let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
    let doc = doc_with_paragraphs(&refs);
    let l = layout(&doc);
    assert!(l.pages.len() >= 2);
    let mut ed = editor_for(doc, (0, 3));
    ed.move_caret(Move::PageDown, false, &l);
    let page = l.page_of(&ed.sel.focus).expect("on a page");
    assert_eq!(page, 1);
    ed.move_caret(Move::PageUp, false, &l);
    assert_eq!(l.page_of(&ed.sel.focus), Some(0));
    // PageDown on the last page goes to the end of the story.
    for _ in 0..l.pages.len() + 1 {
        ed.move_caret(Move::PageDown, false, &l);
    }
    assert_eq!(ed.sel.focus, ed.doc.end_pos());
    check(&ed);
}

#[test]
fn selection_bar_selects_lines() {
    let doc = narrow(&[
        "The quick brown fox jumps over the lazy dog again and again",
        "next",
    ]);
    let l = layout(&doc);
    let lines = body_lines(&l, 0);
    let mut ed = Editor::new(doc);
    let (first, lb) = lines[0];
    ed.select_line(&l, first, false);
    assert_eq!((ed.sel.anchor.offset, ed.sel.focus.offset), (0, lb.end));
    // The last line of a paragraph includes its mark.
    let (last_idx, _) = *lines
        .iter()
        .rfind(|(_, x)| x.path == BlockPath::top(0))
        .unwrap();
    ed.select_line(&l, last_idx, false);
    assert_eq!(ed.sel.focus, at(1, 0));
    // Extending by lines from the first one.
    ed.select_line(&l, first, false);
    ed.select_line(&l, last_idx, true);
    assert_eq!(ed.sel.anchor, at(0, 0));
    assert_eq!(ed.sel.focus, at(1, 0));
    ed.extend_by_unit(&at(1, 2), SelectUnit::Word);
    assert_eq!(ed.sel.focus, at(1, 4));
    // Out-of-range line indices are ignored.
    let before = ed.sel.clone();
    ed.select_line(&l, LineIdx { page: 99, line: 0 }, false);
    assert_eq!(ed.sel, before);
    check(&ed);
}

#[test]
fn stale_layout_falls_back_safely() {
    let doc = narrow(&["a long paragraph that wraps over several lines in the narrow page"]);
    let l = layout(&doc);
    // The document changes completely; the old layout must not cause bad positions.
    let mut ed = plain_editor(&["x|", "y"]);
    for m in [
        Move::Up,
        Move::Down,
        Move::LineStart,
        Move::LineEnd,
        Move::PageDown,
        Move::PageUp,
    ] {
        ed.move_caret(m, false, &l);
        check(&ed);
    }
    let counts = ed.counts(Some(&l), false);
    assert_eq!(counts.words, 2);
}

#[test]
fn shift_click_in_the_selection_bar_extends_from_the_caret() {
    let doc = narrow(&[
        "The quick brown fox jumps over the lazy dog again and again",
        "next line here",
    ]);
    let l = layout(&doc);
    let lines = body_lines(&l, 0);
    let mut ed = Editor::new(doc);
    // A plain click put the caret in the first line; Shift+click on the last line.
    ed.set_caret(at(0, 4), Affinity::Downstream, false);
    let (last, _) = *lines.last().unwrap();
    ed.select_line(&l, last, true);
    assert_eq!(
        ed.sel.anchor,
        at(0, 4),
        "the anchor stays where the caret was"
    );
    let len = bpara(&ed, 1).len();
    assert_eq!(ed.sel.focus, at(1, len));
    check(&ed);
}
