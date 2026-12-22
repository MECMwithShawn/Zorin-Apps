//! Paragraph-level layout against Word's numbers: line heights, spacing collapse, tabs,
//! lists, justification, super/subscript, hidden text.

mod common;

use std::sync::Arc;

use aw_layout::{Item, LayoutOptions, Layouter, MarkKind};
use aw_model::testing::*;
use aw_model::*;
use common::approx;

const INTOS_12_SINGLE: f32 = 2500.0 / 2048.0 * 12.0; // 14.648

fn set_props(doc: &mut Document, idx: usize, f: impl FnOnce(&mut ParaProps)) {
    f(&mut body_paragraph_mut(doc, idx).props);
}

#[test]
fn normal_paragraph_line_height_and_baseline() {
    let fonts = fonts_or_skip!();
    let doc = doc_with_paragraphs(&["Hello world"]);
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 1);
    let line = common::body_lines(&l, 0)[0];
    let expected_h = INTOS_12_SINGLE * 278.0 / 240.0;
    assert!(
        approx(line.rect.h, expected_h, 0.01),
        "{} vs {expected_h}",
        line.rect.h
    );
    assert!(approx(line.rect.y, 72.0, 0.001));
    assert!(approx(line.rect.x, 72.0, 0.001));
    assert!(approx(line.rect.w, 468.0, 0.001));
    // Word puts the extra leading of multiple spacing below the text (measured in Word
    // for the web): baseline = top + ascent.
    let ascent = 1923.0 / 2048.0 * 12.0;
    let expected_base = 72.0 + ascent;
    assert!(
        approx(line.baseline, expected_base, 0.02),
        "{} vs {expected_base}",
        line.baseline
    );
    assert!(approx(line.text_height, INTOS_12_SINGLE, 0.01));
    // Caret stops: one per grapheme boundary including the paragraph mark.
    assert_eq!(line.carets.len(), "Hello world".len() + 1);
    assert_eq!(line.carets.first().map(|c| c.0), Some(0));
    assert_eq!(line.carets.last().map(|c| c.0), Some(11));
    assert!(line.ends_paragraph);
    assert!(line.carets.windows(2).all(|w| w[1].1 > w[0].1));
}

#[test]
fn calibri_line_height() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_with_paragraphs(&["Calibri text"]);
    let p = body_paragraph_mut(&mut doc, 0);
    p.spans[0].props = Arc::new(RunProps {
        fonts: Some(FontSpec::family("Calibri")),
        size: Some(22),
        ..RunProps::default()
    });
    p.mark = Arc::new(RunProps {
        fonts: Some(FontSpec::family("Calibri")),
        size: Some(22),
        ..RunProps::default()
    });
    set_props(&mut doc, 0, |pp| {
        pp.line = Some(240);
        pp.line_rule = Some(LineRule::Auto);
    });
    let l = common::layout(&doc, &fonts);
    let line = common::body_lines(&l, 0)[0];
    assert!(approx(line.rect.h, 13.428, 0.01), "{}", line.rect.h);
}

fn gap_between(doc: &Document, fonts: &aw_text::FontSystem) -> f32 {
    let l = common::layout(doc, fonts);
    let lines = common::body_lines(&l, 0);
    lines[1].rect.y - lines[0].rect.bottom()
}

/// Two one-line paragraphs: (style, after, contextual) then (style, before, contextual).
fn spacing_doc(a: (&str, i32, bool), b: (&str, i32, bool)) -> Document {
    let mut doc = doc_with_paragraphs(&["First", "Second"]);
    let sa = doc.ensure_builtin_style(a.0);
    let sb = doc.ensure_builtin_style(b.0);
    set_props(&mut doc, 0, |p| {
        p.style = Some(sa);
        p.space_before = Some(0);
        p.space_after = Some(a.1);
        p.contextual_spacing = Some(a.2);
        p.line = Some(240);
    });
    set_props(&mut doc, 1, |p| {
        p.style = Some(sb);
        p.space_before = Some(b.1);
        p.space_after = Some(0);
        p.contextual_spacing = Some(b.2);
        p.line = Some(240);
    });
    doc
}

#[test]
fn spacing_collapse_probes() {
    let fonts = fonts_or_skip!();
    // research/GAPS.md A1 / editing-behaviours §14.3: gap = a + max(0, b - A.after).
    // P1d: contextual first paragraph, 400 after, 200 before (same style) -> 0.
    let d = spacing_doc(("Normal", 400, true), ("Normal", 200, false));
    assert!(approx(gap_between(&d, &fonts), 0.0, 0.01));
    // Q1a: first contextual, 200 after / 400 before -> 200 twips.
    let d = spacing_doc(("Normal", 200, true), ("Normal", 400, false));
    assert!(approx(gap_between(&d, &fonts), 10.0, 0.01));
    // Q1c: both contextual, same style -> 0.
    let d = spacing_doc(("Normal", 400, true), ("Normal", 400, true));
    assert!(approx(gap_between(&d, &fonts), 0.0, 0.01));
    // P1e: second contextual, 400 after / 200 before -> 400.
    let d = spacing_doc(("Normal", 400, false), ("Normal", 200, true));
    assert!(approx(gap_between(&d, &fonts), 20.0, 0.01));
    // Q1b: neither contextual, 200 after / 200 before -> 200 (the larger, not the sum).
    let d = spacing_doc(("Normal", 200, false), ("Normal", 200, false));
    assert!(approx(gap_between(&d, &fonts), 10.0, 0.01));
    // Both contextual, different styles -> 400.
    let d = spacing_doc(("Normal", 400, true), ("No Spacing", 400, true));
    assert!(approx(gap_between(&d, &fonts), 20.0, 0.01));
    // 400 after / 400 before -> 400.
    let d = spacing_doc(("Normal", 400, false), ("Normal", 400, false));
    assert!(approx(gap_between(&d, &fonts), 20.0, 0.01));
    // doNotUseHTMLParagraphAutoSpacing: the two add.
    let mut d = spacing_doc(("Normal", 200, false), ("Normal", 300, false));
    Arc::make_mut(&mut d.settings).do_not_use_html_paragraph_auto_spacing = true;
    assert!(approx(gap_between(&d, &fonts), 25.0, 0.01));
}

#[test]
fn list_items_have_no_space_between_them() {
    let fonts = fonts_or_skip!();
    let doc = doc_with_paragraphs(&["One", "Two", "Three", "After"]);
    let doc = with_list(doc, ListKind::Numbered, &[(0, 0), (1, 0), (2, 0)]);
    let l = common::layout(&doc, &fonts);
    let lines = common::body_lines(&l, 0);
    // ListParagraph is contextual: consecutive items touch.
    assert!(approx(lines[1].rect.y, lines[0].rect.bottom(), 0.01));
    // List followed by Normal: max(after, before) = 8pt (ListParagraph after 160).
    let gap = lines[3].rect.y - lines[2].rect.bottom();
    assert!(approx(gap, 8.0, 0.01), "{gap}");
}

fn label_texts(l: &aw_layout::LayoutDoc) -> Vec<String> {
    // The leftmost glyph run on each body line's baseline that ends before the text.
    let mut out = Vec::new();
    for line in common::body_lines(l, 0) {
        let text_x = line.carets[0].1;
        let label = l.pages[0]
            .items
            .iter()
            .filter_map(|it| match it {
                Item::Glyphs(g)
                    if (g.origin.1 - line.baseline).abs() < 0.01 && g.origin.0 < text_x - 0.5 =>
                {
                    Some(g)
                }
                _ => None,
            })
            .min_by(|a, b| a.origin.0.total_cmp(&b.origin.0))
            .map(|g| g.text.clone());
        out.push(label.unwrap_or_default());
    }
    out
}

#[test]
fn numbered_list_labels() {
    let fonts = fonts_or_skip!();
    let doc = doc_with_paragraphs(&["One", "Sub a", "Sub b", "Subsub", "Two"]);
    let doc = with_list(
        doc,
        ListKind::Numbered,
        &[(0, 0), (1, 1), (2, 1), (3, 2), (4, 0)],
    );
    let l = common::layout(&doc, &fonts);
    assert_eq!(label_texts(&l), vec!["1.", "a.", "b.", "i.", "2."]);
    let lines = common::body_lines(&l, 0);
    // Level 0: label at left 720 - hanging 360 = 18pt from the margin, text at 36pt.
    assert!(approx(lines[0].rect.x, 72.0 + 18.0, 0.01));
    let first_caret = lines[0].carets[0];
    assert_eq!(first_caret.0, 0);
    assert!(approx(first_caret.1, 72.0 + 36.0, 0.01), "{first_caret:?}");
    // Level 1: text at 1440.
    assert!(approx(lines[1].carets[0].1, 72.0 + 72.0, 0.01));
}

#[test]
fn bullets_map_to_unicode() {
    let fonts = fonts_or_skip!();
    let doc = doc_with_paragraphs(&["One", "Two", "Nested"]);
    let doc = with_list(doc, ListKind::Bullet, &[(0, 0), (1, 0), (2, 1)]);
    let l = common::layout(&doc, &fonts);
    let labels = label_texts(&l);
    assert_eq!(labels[0], "\u{2022}");
    assert_eq!(labels[1], "\u{2022}");
    assert_eq!(labels[2], "o");
    // The bullet glyph is a real glyph, not .notdef.
    let run = l.pages[0]
        .items
        .iter()
        .find_map(|it| match it {
            Item::Glyphs(g) if g.text == "\u{2022}" => Some(g.clone()),
            _ => None,
        })
        .expect("bullet run");
    assert_ne!(run.glyphs[0].gid, 0);
}

fn para_with_tabs(text: &str, tabs: Vec<TabStop>) -> Document {
    let mut doc = doc_with_paragraphs(&[text]);
    set_props(&mut doc, 0, |p| p.tabs = Some(tabs));
    doc
}

fn tab(pos: i32, kind: TabKind, leader: TabLeader) -> TabStop {
    TabStop { pos, kind, leader }
}

/// x of the caret before byte `off` on the first body line.
fn caret_x(l: &aw_layout::LayoutDoc, off: u32) -> f32 {
    let line = common::body_lines(l, 0)[0];
    line.carets.iter().find(|c| c.0 == off).expect("caret").1
}

#[test]
fn tabs_left_center_right_decimal() {
    let fonts = fonts_or_skip!();
    // Default stops every 0.5" from the margin.
    let l = common::layout(&doc_with_paragraphs(&["a\tb"]), &fonts);
    assert!(approx(caret_x(&l, 2), 72.0 + 36.0, 0.01));
    // Left stop at 2".
    let l = common::layout(
        &para_with_tabs("a\tb", vec![tab(2880, TabKind::Left, TabLeader::None)]),
        &fonts,
    );
    assert!(approx(caret_x(&l, 2), 72.0 + 144.0, 0.01));
    // Right stop at 4": the text after the tab ends there.
    let text = "a\tright";
    let l = common::layout(
        &para_with_tabs(text, vec![tab(5760, TabKind::Right, TabLeader::None)]),
        &fonts,
    );
    assert!(approx(caret_x(&l, text.len() as u32), 72.0 + 288.0, 0.02));
    // Centre stop at 3": the segment is centred on it.
    let text = "a\tcentre";
    let l = common::layout(
        &para_with_tabs(text, vec![tab(4320, TabKind::Center, TabLeader::None)]),
        &fonts,
    );
    let (s, e) = (caret_x(&l, 2), caret_x(&l, text.len() as u32));
    assert!(approx((s + e) / 2.0, 72.0 + 216.0, 0.02), "{s} {e}");
    // Decimal stop at 3": the '.' is at the stop.
    let text = "a\t123.45";
    let l = common::layout(
        &para_with_tabs(text, vec![tab(4320, TabKind::Decimal, TabLeader::None)]),
        &fonts,
    );
    assert!(approx(caret_x(&l, 5), 72.0 + 216.0, 0.02));
    // A custom stop clears default stops before it.
    let l = common::layout(
        &para_with_tabs("a\tb\tc", vec![tab(2880, TabKind::Left, TabLeader::None)]),
        &fonts,
    );
    assert!(approx(caret_x(&l, 2), 72.0 + 144.0, 0.01));
    assert!(approx(caret_x(&l, 4), 72.0 + 180.0, 0.01)); // next default stop: 2.5"
}

#[test]
fn tab_leader_dots() {
    let fonts = fonts_or_skip!();
    let text = "Chapter\t12";
    let doc = para_with_tabs(text, vec![tab(9350, TabKind::Right, TabLeader::Dot)]);
    let l = common::layout(&doc, &fonts);
    let dots = l.pages[0]
        .items
        .iter()
        .find_map(|it| match it {
            Item::Glyphs(g) if g.text.chars().all(|c| c == '.') && g.text.len() > 10 => {
                Some(g.clone())
            }
            _ => None,
        })
        .expect("leader run");
    let end = dots.origin.0 + dots.glyphs.last().map_or(0.0, |g| g.x + g.advance);
    assert!(end <= caret_x(&l, 8) + 0.01, "leader overlaps the text");
    assert!(dots.origin.0 >= caret_x(&l, 7) - 0.01);
    assert!(approx(caret_x(&l, text.len() as u32), 72.0 + 467.5, 0.02));
}

#[test]
fn hanging_indent_is_a_tab_stop() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_with_paragraphs(&["1.\tText"]);
    set_props(&mut doc, 0, |p| {
        p.ind_left = Some(720);
        p.ind_hanging = Some(360);
    });
    let l = common::layout(&doc, &fonts);
    assert!(approx(caret_x(&l, 3), 72.0 + 36.0, 0.01));
}

const LONG: &str = "The quick brown fox jumps over the lazy dog while the five boxing wizards jump quickly, and a wizard's job is to vex chumps quickly in fog. Pack my box with five dozen liquor jugs and sphinx of black quartz judge my vow.";

#[test]
fn justified_lines_fill_the_column() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_with_paragraphs(&[&format!("{LONG} {LONG}")]);
    set_props(&mut doc, 0, |p| p.jc = Some(Justify::Both));
    let l = common::layout(&doc, &fonts);
    let lines = common::body_lines(&l, 0);
    assert!(lines.len() >= 3);
    let para = body_paragraph(&doc, 0);
    for line in &lines[..lines.len() - 1] {
        // Last non-space caret on the line reaches the right margin.
        let text = &para.text[line.start as usize..line.end as usize];
        let trimmed = text.trim_end().len() as u32 + line.start;
        let x = line.carets.iter().find(|c| c.0 == trimmed).unwrap().1;
        assert!(approx(x, 540.0, 0.05), "line ends at {x}");
    }
    // The last line is not stretched.
    let last = lines.last().unwrap();
    assert!(last.carets.last().unwrap().1 < 539.0);
}

#[test]
fn shift_enter_line_is_justified_unless_compat() {
    let fonts = fonts_or_skip!();
    let text = format!("Short line here\u{000B}{LONG}");
    let mut doc = doc_with_paragraphs(&[&text]);
    set_props(&mut doc, 0, |p| p.jc = Some(Justify::Both));
    let l = common::layout(&doc, &fonts);
    let first = common::body_lines(&l, 0)[0];
    assert_eq!(first.end, 15, "line ends before the break");
    assert!(approx(first.carets.last().unwrap().1, 540.0, 0.05));
    Arc::make_mut(&mut doc.settings).do_not_expand_shift_return = true;
    let l = common::layout(&doc, &fonts);
    let first = common::body_lines(&l, 0)[0];
    assert!(first.carets.last().unwrap().1 < 300.0);
    // The next line starts after the break character.
    assert_eq!(common::body_lines(&l, 0)[1].start, 16);
}

#[test]
fn center_and_right_alignment() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_with_paragraphs(&["Centre", "Right"]);
    set_props(&mut doc, 0, |p| p.jc = Some(Justify::Center));
    set_props(&mut doc, 1, |p| p.jc = Some(Justify::Right));
    let l = common::layout(&doc, &fonts);
    let lines = common::body_lines(&l, 0);
    let (a, b) = (lines[0].carets[0].1, lines[0].carets.last().unwrap().1);
    assert!(approx((a + b) / 2.0, 306.0, 0.05));
    assert!(approx(lines[1].carets.last().unwrap().1, 540.0, 0.05));
}

#[test]
fn superscript_and_subscript() {
    let fonts = fonts_or_skip!();
    let sup = RunProps {
        vert_align: Some(VertAlign::Superscript),
        ..RunProps::default()
    };
    let sub = RunProps {
        vert_align: Some(VertAlign::Subscript),
        ..RunProps::default()
    };
    let doc = doc_with_blocks(vec![Block::Paragraph(para_with_runs(&[
        ("x", RunProps::default()),
        ("2", sup),
        ("H", RunProps::default()),
        ("2", sub),
    ]))]);
    let l = common::layout(&doc, &fonts);
    let runs: Vec<_> = l.pages[0]
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Glyphs(g) => Some(g.clone()),
            _ => None,
        })
        .collect();
    let two: Vec<_> = runs.iter().filter(|g| g.text == "2").collect();
    assert_eq!(two.len(), 2);
    assert!(approx(two[0].size, 12.0 * 0.58, 0.001));
    assert!(approx(two[0].glyphs[0].y, -12.0 * 0.33, 0.001));
    assert!(approx(two[1].glyphs[0].y, 12.0 * 0.08, 0.001));
}

#[test]
fn hidden_text_and_deletions_take_no_space() {
    let fonts = fonts_or_skip!();
    let hidden = RunProps {
        hidden: Some(true),
        ..RunProps::default()
    };
    let mut p = para_with_runs(&[
        ("ab", RunProps::default()),
        ("HIDDEN", hidden),
        ("cd", RunProps::default()),
    ]);
    p.normalize();
    let mut doc = doc_with_blocks(vec![Block::Paragraph(p), Block::Paragraph(para("abcd"))]);
    // A deleted revision in the second paragraph: "ab[XX]cd".
    let p2 = body_paragraph_mut(&mut doc, 1);
    p2.text = "abXXcd".into();
    p2.spans = vec![
        Span::new(2, RunProps::default()),
        Span {
            rev: Some(Arc::new(Revision {
                kind: RevisionKind::Delete,
                id: Some(1),
                author: None,
                date: None,
                is_move: false,
            })),
            ..Span::new(2, RunProps::default())
        },
        Span::new(2, RunProps::default()),
    ];
    doc.check().unwrap();
    let l = common::layout(&doc, &fonts);
    let lines = common::body_lines(&l, 0);
    let w0 = lines[0].carets.last().unwrap().1;
    let w1 = lines[1].carets.last().unwrap().1;
    let plain = common::layout(&doc_with_paragraphs(&["abcd"]), &fonts);
    let w = common::body_lines(&plain, 0)[0].carets.last().unwrap().1;
    assert!(approx(w0, w, 0.01), "{w0} vs {w}");
    assert!(approx(w1, w, 0.01), "{w1} vs {w}");
    assert!(!common::page_text(&l, 0).contains("HIDDEN"));
    assert!(!common::page_text(&l, 0).contains("XX"));
    // Carets still cover every grapheme boundary.
    assert_eq!(lines[0].carets.len(), "abHIDDENcd".len() + 1);
    // The revised line gets a change bar in the left margin.
    let bar = l.pages[0]
        .items
        .iter()
        .any(|it| matches!(it, Item::Line { x0, color, .. } if *x0 < 72.0 && *color == 0xC00000));
    assert!(bar);
    // Shown hidden text takes space.
    let shown = Layouter::new().layout(
        &doc,
        &fonts,
        &LayoutOptions {
            show_hidden_text: true,
            ..LayoutOptions::default()
        },
    );
    assert!(common::body_lines(&shown, 0)[0].carets.last().unwrap().1 > w + 10.0);
}

#[test]
fn long_word_breaks_anywhere_and_spaces_hang() {
    let fonts = fonts_or_skip!();
    let word = "x".repeat(200);
    let doc = doc_with_paragraphs(&[&word]);
    let l = common::layout(&doc, &fonts);
    let lines = common::body_lines(&l, 0);
    assert!(lines.len() >= 2);
    for line in &lines {
        assert!(line.carets.last().unwrap().1 <= 540.01);
    }
    // Trailing spaces hang into the margin instead of wrapping.
    let text = format!("{}{}", "word ".repeat(10), " ".repeat(200));
    let l = common::layout(&doc_with_paragraphs(&[&text]), &fonts);
    let lines = common::body_lines(&l, 0);
    assert_eq!(lines.len(), 1, "spaces never wrap");
    assert!(
        lines[0].carets.last().unwrap().1 > 540.0,
        "trailing spaces hang past the margin"
    );
}

#[test]
fn page_break_char_and_marks() {
    let fonts = fonts_or_skip!();
    let doc = doc_with_paragraphs(&["Before\u{000C}", "After"]);
    let l = Layouter::new().layout(
        &doc,
        &fonts,
        &LayoutOptions {
            show_marks: true,
            ..LayoutOptions::default()
        },
    );
    assert_eq!(l.pages.len(), 2);
    let first = common::body_lines(&l, 0);
    assert_eq!(first.len(), 1);
    // The paragraph mark stays on the page-break line (Word 2013+).
    assert!(first[0].ends_paragraph);
    assert_eq!(first[0].carets.last().unwrap().0, 7);
    let marks: Vec<MarkKind> = l.pages[0]
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Mark { kind, .. } => Some(*kind),
            _ => None,
        })
        .collect();
    assert!(marks.contains(&MarkKind::PageBreak));
    assert!(marks.contains(&MarkKind::Pilcrow));
    assert_eq!(common::body_lines(&l, 1)[0].path, BlockPath::top(1));
}

#[test]
fn empty_paragraph_has_one_line() {
    let fonts = fonts_or_skip!();
    let doc = doc_with_paragraphs(&[]);
    let l = common::layout(&doc, &fonts);
    let lines = common::body_lines(&l, 0);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].carets, vec![(0, 72.0)]);
    assert!(approx(
        lines[0].rect.h,
        INTOS_12_SINGLE * 278.0 / 240.0,
        0.01
    ));
}

#[test]
fn exact_and_at_least_line_spacing() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_with_paragraphs(&["Exact", "At least"]);
    set_props(&mut doc, 0, |p| {
        p.line = Some(480);
        p.line_rule = Some(LineRule::Exact);
    });
    set_props(&mut doc, 1, |p| {
        p.line = Some(100);
        p.line_rule = Some(LineRule::AtLeast);
    });
    let l = common::layout(&doc, &fonts);
    let lines = common::body_lines(&l, 0);
    assert!(approx(lines[0].rect.h, 24.0, 0.001));
    assert!(approx(lines[1].rect.h, INTOS_12_SINGLE, 0.01));
}

#[test]
fn kerning_follows_document_defaults() {
    let fonts = fonts_or_skip!();
    // New documents set w:kern=2: "AV" kerns, so it is narrower than with kerning off.
    let doc = doc_with_paragraphs(&["AVAVAVAV"]);
    let l = common::layout(&doc, &fonts);
    let kerned = common::body_lines(&l, 0)[0].carets.last().unwrap().1;
    let mut doc2 = doc.clone();
    Arc::make_mut(&mut doc2.styles).default_run.kern = None;
    let l2 = common::layout(&doc2, &fonts);
    let plain = common::body_lines(&l2, 0)[0].carets.last().unwrap().1;
    assert!(kerned < plain - 0.5, "kerned {kerned} plain {plain}");
}

#[test]
fn hyperlink_colour_comes_from_style() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_with_paragraphs(&["Visit example"]);
    doc.ensure_builtin_style("Hyperlink");
    let p = body_paragraph_mut(&mut doc, 0);
    p.spans = vec![
        Span::new(6, RunProps::default()),
        Span {
            link: Some(Arc::new(Hyperlink {
                url: Some("https://example.com".into()),
                ..Hyperlink::default()
            })),
            ..Span::new(7, char_style("Hyperlink"))
        },
    ];
    let l = common::layout(&doc, &fonts);
    let run = l.pages[0]
        .items
        .iter()
        .find_map(|it| match it {
            Item::Glyphs(g) if g.link.is_some() => Some(g.clone()),
            _ => None,
        })
        .expect("link run");
    assert_eq!(run.text, "example");
    assert_ne!(run.color, 0x000000);
    let underline = l.pages[0]
        .items
        .iter()
        .any(|it| matches!(it, Item::Line { color, .. } if *color == run.color));
    assert!(underline);
}

#[test]
fn comment_ranges_are_highlighted_across_paragraphs() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_with_paragraphs(&["before commented", "still commented end", "after"]);
    body_paragraph_mut(&mut doc, 0).markers.push(Marker {
        offset: 7,
        kind: MarkerKind::CommentStart { id: 3 },
    });
    body_paragraph_mut(&mut doc, 1).markers.push(Marker {
        offset: 15,
        kind: MarkerKind::CommentEnd { id: 3 },
    });
    let l = common::layout(&doc, &fonts);
    let fills: Vec<aw_layout::Rect> = l.pages[0]
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Fill {
                rect,
                color: 0xFFF2B3,
            } => Some(*rect),
            _ => None,
        })
        .collect();
    assert_eq!(fills.len(), 2);
    let lines = common::body_lines(&l, 0);
    let x7 = lines[0].carets.iter().find(|c| c.0 == 7).unwrap().1;
    assert!(approx(fills[0].x, x7, 0.01));
    assert!(approx(fills[1].x, 72.0, 0.01));
    let x15 = lines[1].carets.iter().find(|c| c.0 == 15).unwrap().1;
    assert!(approx(fills[1].right(), x15, 0.01));
}

#[test]
fn symbol_objects_and_small_caps() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_with_paragraphs(&["x"]);
    let p = body_paragraph_mut(&mut doc, 0);
    p.text = format!("a{CH_OBJECT}b");
    p.spans[0].len = p.text.len() as u32;
    p.objects.push(InlineObject::Symbol {
        font: "Wingdings".into(),
        code: 0xF0FC,
    });
    let small = RunProps {
        small_caps: Some(true),
        ..RunProps::default()
    };
    doc.body
        .blocks
        .push(Arc::new(Block::Paragraph(para_with_runs(&[(
            "Small Caps",
            small,
        )]))));
    let l = common::layout(&doc, &fonts);
    let runs: Vec<_> = l.pages[0]
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Glyphs(g) => Some(g.clone()),
            _ => None,
        })
        .collect();
    let check = runs
        .iter()
        .find(|g| g.text == "\u{2714}")
        .expect("Wingdings check mark recoded");
    assert_ne!(check.glyphs[0].gid, 0);
    // Small caps: capitals at full size, the rest as smaller capitals.
    let texts: Vec<(&str, f32)> = runs
        .iter()
        .filter(|g| g.origin.1 > common::body_lines(&l, 0)[0].baseline + 1.0)
        .map(|g| (g.text.as_str(), g.size))
        .collect();
    assert!(texts.contains(&("S", 12.0)));
    assert!(
        texts
            .iter()
            .any(|(t, s)| *t == "MALL" && approx(*s, 9.6, 0.001)),
        "{texts:?}"
    );
}

#[test]
fn paragraph_borders_and_shading_form_one_box() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_with_paragraphs(&["boxed one", "boxed two", "plain"]);
    for i in 0..2 {
        set_props(&mut doc, i, |p| {
            p.borders = Some(ParaBorders {
                top: Some(Border::single(8)),
                left: Some(Border::single(8)),
                bottom: Some(Border::single(8)),
                right: Some(Border::single(8)),
                ..ParaBorders::default()
            });
            p.shading = Some(Shading::fill(0xDDEEFF));
        });
    }
    let l = common::layout(&doc, &fonts);
    let horizontal: Vec<f32> = l.pages[0]
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Line { y0, y1, width, .. }
                if approx(*y0, *y1, 0.001) && approx(*width, 1.0, 0.001) =>
            {
                Some(*y0)
            }
            _ => None,
        })
        .collect();
    // One top and one bottom edge for the two-paragraph box.
    assert_eq!(horizontal.len(), 2, "{horizontal:?}");
    let lines = common::body_lines(&l, 0);
    assert!(horizontal[0] < lines[0].baseline && horizontal[1] > lines[1].baseline);
    assert!(horizontal[1] < lines[2].rect.y);
    let fills = l.pages[0]
        .items
        .iter()
        .filter(|it| {
            matches!(
                it,
                Item::Fill {
                    color: 0xDDEEFF,
                    ..
                }
            )
        })
        .count();
    assert_eq!(fills, 2);
}

#[test]
fn formatting_marks_do_not_change_layout() {
    let fonts = fonts_or_skip!();
    let doc = doc_with_paragraphs(&[&format!("tab\there {LONG}"), "line\u{000B}break"]);
    let plain = common::layout(&doc, &fonts);
    let marks = Layouter::new().layout(
        &doc,
        &fonts,
        &LayoutOptions {
            show_marks: true,
            ..LayoutOptions::default()
        },
    );
    assert_eq!(plain.pages[0].lines, marks.pages[0].lines);
    let kinds: Vec<MarkKind> = marks.pages[0]
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Mark { kind, .. } => Some(*kind),
            _ => None,
        })
        .collect();
    for k in [
        MarkKind::Tab,
        MarkKind::Space,
        MarkKind::Pilcrow,
        MarkKind::LineBreak,
    ] {
        assert!(kinds.contains(&k), "{k:?}");
    }
    assert!(
        !plain.pages[0]
            .items
            .iter()
            .any(|it| matches!(it, Item::Mark { .. }))
    );
}

#[test]
fn right_to_left_runs_are_drawn_in_visual_order() {
    let fonts = fonts_or_skip!();
    let text = "abc \u{5E9}\u{5DC}\u{5D5}\u{5DD} \u{5E2}\u{5D5}\u{5DC}\u{5DD} def";
    let doc = doc_with_paragraphs(&[text]);
    let l = common::layout(&doc, &fonts);
    let runs: Vec<_> = l.pages[0]
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Glyphs(g) => Some(g.clone()),
            _ => None,
        })
        .collect();
    // Every Hebrew glyph with its absolute x and source letter.
    let mut heb: Vec<(f32, char)> = Vec::new();
    for g in &runs {
        for pg in &g.glyphs {
            let ch = g.text[pg.text_start as usize..].chars().next().unwrap();
            if ('\u{5D0}'..='\u{5EA}').contains(&ch) {
                assert_ne!(pg.gid, 0, "Hebrew glyphs found by fallback");
                heb.push((g.origin.0 + pg.x, ch));
            }
        }
    }
    assert_eq!(heb.len(), 8);
    heb.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Visual order, left to right: the second word reversed, then the first word reversed.
    let visual: String = heb.iter().map(|h| h.1).collect();
    assert_eq!(
        visual,
        "\u{5DD}\u{5DC}\u{5D5}\u{5E2}\u{5DD}\u{5D5}\u{5DC}\u{5E9}"
    );
    let heb_run = runs.iter().find(|g| g.text.contains('\u{5E9}')).unwrap();
    // Latin text around it keeps its place.
    let line = common::body_lines(&l, 0)[0];
    let abc = runs.iter().find(|g| g.text.starts_with("abc")).unwrap();
    assert!(approx(abc.origin.0, 72.0, 0.01));
    assert!(heb_run.origin.0 > abc.origin.0);
    let def = runs.iter().find(|g| g.text.contains("def")).unwrap();
    assert!(def.origin.0 > heb.last().unwrap().0);
    assert!(line.carets.windows(2).all(|w| w[1].1 >= w[0].1));
}

#[test]
fn bar_tabs_draw_vertical_lines() {
    let fonts = fonts_or_skip!();
    let doc = para_with_tabs("a\tb", vec![tab(2880, TabKind::Bar, TabLeader::None)]);
    let l = common::layout(&doc, &fonts);
    let line = common::body_lines(&l, 0)[0];
    let bar = l.pages[0].items.iter().any(|it| {
        matches!(it, Item::Line { x0, x1, y0, y1, .. }
            if approx(*x0, 72.0 + 144.0, 0.01) && approx(*x1, *x0, 0.001) && approx(*y0, line.rect.y, 0.01) && approx(*y1, line.rect.bottom(), 0.01))
    });
    assert!(bar);
    // A bar tab is not a stop: the tab goes to the default 0.5" stop.
    assert!(approx(caret_x(&l, 2), 72.0 + 36.0, 0.01));
}
