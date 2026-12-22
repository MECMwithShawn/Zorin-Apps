//! Pagination: page tops, widow/orphan control, keeps, breaks, sections, columns,
//! headers/footers with page fields, footnotes, incremental relayout, real documents.

mod common;

use std::sync::Arc;
use std::time::Instant;

use aw_layout::{Item, LayoutOptions, Layouter};
use aw_model::testing::*;
use aw_model::*;
use common::approx;

const LINE_NORMAL: f32 = 2500.0 / 2048.0 * 12.0 * 278.0 / 240.0; // 16.968
const LINE_SINGLE: f32 = 2500.0 / 2048.0 * 12.0; // 14.648

fn set_props(doc: &mut Document, idx: usize, f: impl FnOnce(&mut ParaProps)) {
    f(&mut body_paragraph_mut(doc, idx).props);
}

fn numbered(n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("Paragraph {i}")).collect()
}

fn doc_of(texts: &[String]) -> Document {
    let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
    doc_with_paragraphs(&refs)
}

/// One-line paragraphs with no spacing and single line spacing.
fn tight(texts: &[String]) -> Document {
    let mut doc = doc_of(texts);
    for i in 0..texts.len() {
        set_props(&mut doc, i, |p| {
            p.space_after = Some(0);
            p.space_before = Some(0);
            p.line = Some(240);
        });
    }
    doc
}

fn first_page_of(l: &aw_layout::LayoutDoc, block: usize) -> usize {
    l.pages
        .iter()
        .position(|p| {
            p.lines
                .iter()
                .any(|x| x.story == StoryId::Body && x.path.top_index() == block)
        })
        .expect("block placed")
}

fn lines_of_block(l: &aw_layout::LayoutDoc, page: usize, block: usize) -> usize {
    common::body_lines(l, page)
        .iter()
        .filter(|x| x.path.top_index() == block)
        .count()
}

#[test]
fn three_pages_match_analytic_line_counts() {
    let fonts = fonts_or_skip!();
    // Normal paragraphs: 16.968pt lines + 8pt after; 648pt of text height per Letter page.
    let per_page = ((648.0 + 8.0) / (LINE_NORMAL + 8.0)).floor() as usize;
    assert_eq!(per_page, 26);
    let doc = doc_of(&numbered(70));
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 3);
    assert_eq!(common::body_lines(&l, 0).len(), per_page);
    assert_eq!(common::body_lines(&l, 1).len(), per_page);
    assert_eq!(common::body_lines(&l, 2).len(), 70 - 2 * per_page);
    for p in &l.pages {
        assert!(approx(p.width, 612.0, 0.001) && approx(p.height, 792.0, 0.001));
        assert_eq!(p.body, aw_layout::Rect::new(72.0, 72.0, 468.0, 648.0));
        for line in &p.lines {
            assert!(line.rect.bottom() <= p.body.bottom() + 0.01);
        }
    }
    // One long paragraph: 38 single-spaced Normal lines (16.968pt) per page.
    let long = "lorem ipsum dolor sit amet ".repeat(400);
    let doc = doc_with_paragraphs(&[&long]);
    let l = common::layout(&doc, &fonts);
    let per = (648.0 / LINE_NORMAL).floor() as usize;
    assert_eq!(per, 38);
    assert!(l.pages.len() >= 3);
    assert_eq!(common::body_lines(&l, 0).len(), per);
    assert_eq!(common::body_lines(&l, 1).len(), per);
    assert_eq!(l.pages[1].number, 2);
    assert_eq!(l.pages[1].number_text, "2");
}

#[test]
fn space_before_is_suppressed_at_page_tops() {
    let fonts = fonts_or_skip!();
    let mut doc = tight(&numbered(80));
    for i in 0..80 {
        set_props(&mut doc, i, |p| p.space_before = Some(240));
    }
    let l = common::layout(&doc, &fonts);
    // Page 1 keeps the first paragraph's 12pt.
    assert!(approx(common::body_lines(&l, 0)[0].rect.y, 84.0, 0.01));
    // Page 2 (soft break): suppressed.
    assert!(approx(common::body_lines(&l, 1)[0].rect.y, 72.0, 0.01));

    // After a manual page break too (compatibility mode 15).
    let mut doc = tight(&numbered(3));
    body_paragraph_mut(&mut doc, 0).text.push(CH_PAGE_BREAK);
    body_paragraph_mut(&mut doc, 0).spans[0].len += 1;
    for i in 0..3 {
        set_props(&mut doc, i, |p| p.space_before = Some(240));
    }
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 2);
    assert!(approx(common::body_lines(&l, 1)[0].rect.y, 72.0, 0.01));

    // A section starting a new page keeps it.
    let mut doc = tight(&numbered(3));
    for i in 0..3 {
        set_props(&mut doc, i, |p| p.space_before = Some(240));
    }
    set_props(&mut doc, 0, |p| {
        p.section = Some(Box::new(SectionProps::letter()))
    });
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 2);
    assert!(approx(common::body_lines(&l, 1)[0].rect.y, 84.0, 0.01));
    assert_eq!(l.pages[1].section, 1);
}

/// `filler` one-line paragraphs, then a 5-line paragraph (manual line breaks).
fn widow_doc(filler: usize, widow_control: bool) -> Document {
    let mut texts = numbered(filler);
    texts.push("one\u{000B}two\u{000B}three\u{000B}four\u{000B}five".into());
    let mut doc = tight(&texts);
    set_props(&mut doc, filler, |p| p.widow_control = Some(widow_control));
    doc
}

#[test]
fn widow_and_orphan_control() {
    let fonts = fonts_or_skip!();
    let per = (648.0 / LINE_SINGLE).floor() as usize; // 44
    assert_eq!(per, 44);
    // Four lines would fit: one more moves so two lines carry over.
    let l = common::layout(&widow_doc(per - 4, true), &fonts);
    assert_eq!(lines_of_block(&l, 0, per - 4), 3);
    assert_eq!(lines_of_block(&l, 1, per - 4), 2);
    // Without widow control the paragraph splits 4 + 1.
    let l = common::layout(&widow_doc(per - 4, false), &fonts);
    assert_eq!(lines_of_block(&l, 0, per - 4), 4);
    assert_eq!(lines_of_block(&l, 1, per - 4), 1);
    // One line would fit: the whole paragraph moves (orphan).
    let l = common::layout(&widow_doc(per - 1, true), &fonts);
    assert_eq!(lines_of_block(&l, 0, per - 1), 0);
    assert_eq!(lines_of_block(&l, 1, per - 1), 5);
    // Two lines fit: they stay, three carry over.
    let l = common::layout(&widow_doc(per - 2, true), &fonts);
    assert_eq!(lines_of_block(&l, 0, per - 2), 2);
    assert_eq!(lines_of_block(&l, 1, per - 2), 3);
}

#[test]
fn keep_lines_moves_the_paragraph() {
    let fonts = fonts_or_skip!();
    let per = (648.0 / LINE_SINGLE).floor() as usize;
    let mut doc = widow_doc(per - 4, true);
    set_props(&mut doc, per - 4, |p| p.keep_lines = Some(true));
    let l = common::layout(&doc, &fonts);
    assert_eq!(lines_of_block(&l, 0, per - 4), 0);
    assert_eq!(lines_of_block(&l, 1, per - 4), 5);
}

#[test]
fn heading_is_never_last_on_a_page() {
    let fonts = fonts_or_skip!();
    // Height of a Heading 1 line (no spacing) in this document.
    let heading_h = {
        let mut doc = tight(&["A heading".to_owned()]);
        apply_style(&mut doc, 0, "Heading 1");
        set_props(&mut doc, 0, |p| {
            p.space_before = Some(0);
            p.space_after = Some(0);
        });
        common::body_lines(&common::layout(&doc, &fonts), 0)[0]
            .rect
            .h
    };
    // Fill the page so the heading fits at the bottom but the next line does not.
    let n = ((648.0 - heading_h) / LINE_SINGLE).floor() as usize;
    let room = 648.0 - n as f32 * LINE_SINGLE;
    assert!(
        room >= heading_h && room < heading_h + LINE_SINGLE,
        "{room} {heading_h}"
    );
    let mut texts = numbered(n);
    texts.push("A heading".into());
    texts.push("Body text after the heading".into());
    texts.push("More body".into());
    let mut doc = tight(&texts);
    let h = n;
    apply_style(&mut doc, h, "Heading 1");
    set_props(&mut doc, h, |p| {
        p.space_before = Some(240);
        p.space_after = Some(0);
    });
    let l = common::layout(&doc, &fonts);
    let hp = first_page_of(&l, h);
    let bp = first_page_of(&l, h + 1);
    assert_eq!(hp, bp, "heading stays with the next paragraph");
    assert_eq!(hp, 1);
    // The heading moved to the top of page 2 with its space before suppressed.
    assert!(approx(common::body_lines(&l, 1)[0].rect.y, 72.0, 0.01));
    // Without keep-with-next it would have stayed on page 1.
    set_props(&mut doc, h, |p| {
        p.keep_next = Some(false);
        p.space_before = Some(0);
    });
    let l2 = common::layout(&doc, &fonts);
    assert_eq!(first_page_of(&l2, h), 0);
    // Navigation pane entry.
    let entry = l
        .headings
        .iter()
        .find(|e| e.text == "A heading")
        .expect("heading");
    assert_eq!(entry.level, 0);
    assert_eq!(entry.page, 1);
    assert_eq!(entry.path, BlockPath::top(h));
}

#[test]
fn keep_chain_longer_than_a_page_is_ignored() {
    let fonts = fonts_or_skip!();
    let mut doc = tight(&numbered(120));
    for i in 0..120 {
        set_props(&mut doc, i, |p| p.keep_next = Some(true));
    }
    let l = common::layout(&doc, &fonts);
    // Every page is filled as if there were no keeps.
    assert_eq!(common::body_lines(&l, 0).len(), 44);
    assert_eq!(l.pages.len(), 3);
}

#[test]
fn page_break_before_and_break_characters() {
    let fonts = fonts_or_skip!();
    let mut doc = tight(&numbered(4));
    set_props(&mut doc, 2, |p| p.page_break_before = Some(true));
    // Already at the top of a page: no blank page.
    set_props(&mut doc, 0, |p| p.page_break_before = Some(true));
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 2);
    assert_eq!(first_page_of(&l, 2), 1);
    assert_eq!(first_page_of(&l, 0), 0);

    // A page break in the middle of a paragraph continues it on the next page.
    let mut doc = tight(&["before\u{000C}after".to_owned(), "next".to_owned()]);
    let p = body_paragraph_mut(&mut doc, 0);
    p.spans[0].len = p.text.len() as u32;
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 2);
    let second = common::body_lines(&l, 1);
    assert_eq!(second[0].path, BlockPath::top(0));
    assert_eq!(second[0].start, 7);
    assert_eq!(common::body_lines(&l, 0)[0].end, 6);
}

#[test]
fn even_and_odd_section_starts_insert_blank_pages() {
    let fonts = fonts_or_skip!();
    let mut doc = tight(&numbered(2));
    let mut odd = SectionProps::letter();
    odd.start = SectionStart::NextPage;
    set_props(&mut doc, 0, |p| p.section = Some(Box::new(odd)));
    doc.final_section.start = SectionStart::OddPage;
    let l = common::layout(&doc, &fonts);
    // Page 1 = section 1; page 2 would be even, so a blank page 2 and section 2 on page 3.
    assert_eq!(l.pages.len(), 3);
    assert!(common::body_lines(&l, 1).is_empty());
    assert_eq!(first_page_of(&l, 1), 2);
    // Continuous: same page.
    doc.final_section.start = SectionStart::Continuous;
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 1);
}

#[test]
fn two_columns() {
    let fonts = fonts_or_skip!();
    let mut doc = tight(&numbered(60));
    doc.final_section.columns = Columns {
        count: 2,
        space: 720,
        ..Columns::default()
    };
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 1);
    let lines = common::body_lines(&l, 0);
    let col_w = (468.0 - 36.0) / 2.0;
    assert!(approx(lines[0].rect.w, col_w, 0.01));
    assert!(approx(lines[44].rect.x, 72.0 + col_w + 36.0, 0.01));
    assert!(approx(lines[44].rect.y, 72.0, 0.01));
    // Column break.
    let mut doc = tight(&numbered(3));
    doc.final_section.columns = Columns {
        count: 2,
        space: 720,
        ..Columns::default()
    };
    let p = body_paragraph_mut(&mut doc, 0);
    p.text.push(CH_COLUMN_BREAK);
    p.spans[0].len += 1;
    let l = common::layout(&doc, &fonts);
    let lines = common::body_lines(&l, 0);
    assert!(lines[1].rect.x > 300.0);
}

#[test]
fn continuous_break_balances_the_columns_above_it() {
    let fonts = fonts_or_skip!();
    // Ten one-line paragraphs in two columns, then a continuous break and a paragraph.
    let mut texts = numbered(10);
    texts.push("After the columns".into());
    let mut doc = tight(&texts);
    let mut two = SectionProps::letter();
    two.start = SectionStart::Continuous;
    two.columns = Columns {
        count: 2,
        space: 720,
        ..Columns::default()
    };
    set_props(&mut doc, 9, |p| p.section = Some(Box::new(two)));
    doc.final_section.start = SectionStart::Continuous;
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 1);
    let lines = common::body_lines(&l, 0);
    let left: Vec<_> = lines
        .iter()
        .filter(|x| x.path.top_index() < 10 && x.rect.x < 200.0)
        .collect();
    let right: Vec<_> = lines
        .iter()
        .filter(|x| x.path.top_index() < 10 && x.rect.x > 200.0)
        .collect();
    assert_eq!(left.len(), 5, "left column");
    assert_eq!(right.len(), 5, "right column");
    assert!(approx(right[0].rect.y, 72.0, 0.01));
    // The next section starts below the balanced columns, not at the page bottom.
    let after = lines.iter().find(|x| x.path.top_index() == 10).unwrap();
    assert!(
        approx(after.rect.y, 72.0 + 5.0 * LINE_SINGLE, 0.05),
        "{}",
        after.rect.y
    );
    assert!(after.rect.x < 100.0);
    // Without the continuous break (the last section), Word does not balance.
    let mut doc = tight(&numbered(10));
    doc.final_section.columns = Columns {
        count: 2,
        space: 720,
        ..Columns::default()
    };
    let l = common::layout(&doc, &fonts);
    let lines = common::body_lines(&l, 0);
    assert!(lines.iter().all(|x| x.rect.x < 200.0));
}

#[test]
fn balanced_columns_that_overflow_the_page_are_placed_as_is() {
    let fonts = fonts_or_skip!();
    let mut texts = numbered(120);
    texts.push("After".into());
    let mut doc = tight(&texts);
    let mut two = SectionProps::letter();
    two.columns = Columns {
        count: 2,
        space: 720,
        ..Columns::default()
    };
    set_props(&mut doc, 119, |p| p.section = Some(Box::new(two)));
    doc.final_section.start = SectionStart::Continuous;
    let l = common::layout(&doc, &fonts);
    // 120 lines at 44 per column: page 1 full (88), page 2 holds the rest.
    assert_eq!(l.pages.len(), 2);
    assert_eq!(common::body_lines(&l, 0).len(), 88);
}

fn add_footer(doc: &mut Document) {
    let mut p = Paragraph::new(ParaProps {
        style: Some(doc.ensure_builtin_style("Footer")),
        jc: Some(Justify::Center),
        ..ParaProps::default()
    });
    p.text = format!("Page {CH_OBJECT} of {CH_OBJECT}");
    p.spans = vec![Span::new(p.text.len() as u32, RunProps::default())];
    p.objects = vec![
        InlineObject::Field {
            kind: FieldKind::Page,
            instr: " PAGE   \\* MERGEFORMAT ".into(),
            cached: "1".into(),
            simple: false,
        },
        InlineObject::Field {
            kind: FieldKind::NumPages,
            instr: " NUMPAGES ".into(),
            cached: "1".into(),
            simple: true,
        },
    ];
    p.check().unwrap();
    doc.headers_footers.push(HeaderFooter {
        kind: HfType::Footer,
        story: Story::from_blocks(vec![Block::Paragraph(p)]),
        part_name: None,
        root_attrs: Vec::new(),
    });
    let id = HfId(doc.headers_footers.len() as u32 - 1);
    doc.final_section.footers.push(HdrFtrRef {
        kind: HdrFtrKind::Default,
        id,
    });
}

fn add_header(doc: &mut Document, text: &str, kind: HdrFtrKind) {
    let p = Paragraph::with_text(
        ParaProps {
            style: Some(doc.ensure_builtin_style("Header")),
            ..ParaProps::default()
        },
        text,
        RunProps::default(),
    );
    doc.headers_footers.push(HeaderFooter {
        kind: HfType::Header,
        story: Story::from_blocks(vec![Block::Paragraph(p)]),
        part_name: None,
        root_attrs: Vec::new(),
    });
    let id = HfId(doc.headers_footers.len() as u32 - 1);
    doc.final_section.headers.push(HdrFtrRef { kind, id });
}

fn story_text(l: &aw_layout::LayoutDoc, page: usize, story: StoryId) -> String {
    let mut s = String::new();
    for it in &l.pages[page].items {
        if let Item::Glyphs(g) = it
            && g.story == story
        {
            s.push_str(&g.text);
        }
    }
    s
}

#[test]
fn footer_page_of_numpages() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_of(&numbered(70));
    add_footer(&mut doc);
    add_header(&mut doc, "Running head", HdrFtrKind::Default);
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 3);
    let footer = StoryId::HeaderFooter(HfId(0));
    for (i, _) in l.pages.iter().enumerate() {
        assert_eq!(story_text(&l, i, footer), format!("Page {} of 3", i + 1));
        assert_eq!(
            story_text(&l, i, StoryId::HeaderFooter(HfId(1))),
            "Running head"
        );
    }
    // Footer sits above the 0.5" footer distance; header at 0.5".
    let p = &l.pages[0];
    let fl = p.lines.iter().find(|x| x.story == footer).unwrap();
    assert!(approx(fl.rect.bottom(), 792.0 - 36.0, 0.01));
    let hl = p
        .lines
        .iter()
        .find(|x| x.story == StoryId::HeaderFooter(HfId(1)))
        .unwrap();
    assert!(approx(hl.rect.y, 36.0, 0.01));
    // Body lines come before header/footer lines.
    assert_eq!(p.lines[0].story, StoryId::Body);

    // Page number format and start.
    doc.final_section.page_numbering = PageNumbering {
        fmt: Some("lowerRoman".into()),
        start: Some(4),
    };
    let l = common::layout(&doc, &fonts);
    assert_eq!(story_text(&l, 0, footer), "Page iv of 3");
    assert_eq!(l.pages[1].number, 5);
    assert_eq!(l.pages[1].number_text, "v");
}

#[test]
fn page_fields_in_body_text_use_the_real_page() {
    let fonts = fonts_or_skip!();
    let mut texts = numbered(40);
    texts.push(format!("This is page {CH_OBJECT} of {CH_OBJECT}"));
    let mut doc = doc_of(&texts);
    let p = body_paragraph_mut(&mut doc, 40);
    p.objects = vec![
        InlineObject::Field {
            kind: FieldKind::Page,
            instr: " PAGE ".into(),
            cached: "1".into(),
            simple: true,
        },
        InlineObject::Field {
            kind: FieldKind::NumPages,
            instr: " NUMPAGES ".into(),
            cached: "1".into(),
            simple: true,
        },
    ];
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 2);
    assert!(
        common::page_text(&l, 1).contains("This is page 2 of 2"),
        "{}",
        common::page_text(&l, 1)
    );
}

#[test]
fn first_page_and_even_headers() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_of(&numbered(70));
    add_header(&mut doc, "Default", HdrFtrKind::Default);
    add_header(&mut doc, "First", HdrFtrKind::First);
    add_header(&mut doc, "Even", HdrFtrKind::Even);
    doc.final_section.title_page = true;
    Arc::make_mut(&mut doc.settings).even_and_odd_headers = true;
    let l = common::layout(&doc, &fonts);
    let all = |i: usize| -> String {
        (0..3)
            .map(|k| story_text(&l, i, StoryId::HeaderFooter(HfId(k))))
            .collect()
    };
    assert_eq!(all(0), "First");
    assert_eq!(all(1), "Even");
    assert_eq!(all(2), "Default");
}

#[test]
fn tall_header_pushes_the_body_down() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_of(&numbered(3));
    add_header(
        &mut doc,
        "1\u{000B}2\u{000B}3\u{000B}4\u{000B}5\u{000B}6",
        HdrFtrKind::Default,
    );
    let l = common::layout(&doc, &fonts);
    let header_bottom = l.pages[0]
        .lines
        .iter()
        .filter(|x| x.story != StoryId::Body)
        .map(|x| x.rect.bottom())
        .fold(0.0f32, f32::max);
    assert!(header_bottom > 72.0);
    assert!(approx(l.pages[0].body.y, header_bottom, 0.01));
    assert!(approx(
        common::body_lines(&l, 0)[0].rect.y,
        header_bottom,
        0.01
    ));
}

#[test]
fn footnotes_at_the_page_bottom() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_of(&numbered(3));
    let p = body_paragraph_mut(&mut doc, 1);
    p.text.push(CH_OBJECT);
    p.spans[0].len += CH_OBJECT.len_utf8() as u32;
    p.objects.push(InlineObject::FootnoteRef(NoteId(1)));
    let mut note = Paragraph::with_text(
        ParaProps {
            style: Some(doc.ensure_builtin_style("footnote text")),
            ..ParaProps::default()
        },
        &format!("{CH_OBJECT} The note text."),
        RunProps::default(),
    );
    note.objects.push(InlineObject::NoteNumber);
    doc.footnotes.push(Note {
        id: NoteId(1),
        kind: NoteKind::Footnote,
        special: None,
        story: Story::from_blocks(vec![Block::Paragraph(note)]),
    });
    doc.check().unwrap();
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 1);
    let page = &l.pages[0];
    let note_line = page
        .lines
        .iter()
        .find(|x| x.story == StoryId::Footnote(NoteId(1)))
        .expect("note laid out");
    assert!(note_line.rect.bottom() <= page.body.bottom() + 0.01);
    assert!(note_line.rect.y > 600.0);
    // Separator: a third of the text width.
    let sep = page.items.iter().any(|it| {
        matches!(it, Item::Line { x0, x1, y0, .. } if approx(*x0, 72.0, 0.01) && approx(*x1 - *x0, 156.0, 0.01) && *y0 < note_line.rect.y)
    });
    assert!(sep);
    // Reference mark "1" superscripted in the body, number "1" in the note.
    assert!(story_text(&l, 0, StoryId::Footnote(NoteId(1))).starts_with("1 The note"));
    let mark = page.items.iter().any(|it| matches!(it, Item::Glyphs(g) if g.story == StoryId::Body && g.text == "1" && g.size < 8.0));
    assert!(mark);
}

#[test]
fn incremental_relayout_matches_full_layout() {
    let fonts = fonts_or_skip!();
    let mut texts = numbered(120);
    texts[10] = "A longer paragraph that wraps over more than one line so that edits change line breaks and then the pagination of everything that follows it in the document.".into();
    let mut doc = doc_of(&texts);
    doc = with_list(
        doc,
        ListKind::Numbered,
        &[(20, 0), (21, 0), (22, 1), (23, 0)],
    );
    let mut blocks: Vec<Arc<Block>> = doc.body.blocks.clone();
    blocks.insert(30, Arc::new(text_table(&[&["a", "b"], &["c", "d"]])));
    doc.body.blocks = blocks;
    add_footer(&mut doc);
    let opts = LayoutOptions::default();
    let mut lay = Layouter::new();
    let first = lay.layout(&doc, &fonts, &opts);
    assert_eq!(*first, *Layouter::new().layout(&doc, &fonts, &opts));

    // Typing in one paragraph re-lays-out only that block.
    let p = body_paragraph_mut(&mut doc, 10);
    p.text
        .push_str(" Typed more words here to push the paragraph onto another line or two of text.");
    p.spans[0].len = p.text.len() as u32;
    let inc = lay.layout(&doc, &fonts, &opts);
    assert_eq!(lay.stats().blocks_laid_out, 1, "{:?}", lay.stats());
    let full = Layouter::new().layout(&doc, &fonts, &opts);
    assert_eq!(*inc, *full);

    // Inserting a list item renumbers the items after it.
    let mut blocks = doc.body.blocks.clone();
    blocks.insert(21, blocks[20].clone());
    doc.body.blocks = blocks;
    let inc = lay.layout(&doc, &fonts, &opts);
    let full = Layouter::new().layout(&doc, &fonts, &opts);
    assert_eq!(*inc, *full);
    assert!(lay.stats().blocks_laid_out <= 6, "{:?}", lay.stats());

    // A style change invalidates everything.
    Arc::make_mut(&mut doc.styles).default_run.size = Some(22);
    let inc = lay.layout(&doc, &fonts, &opts);
    assert_eq!(*inc, *Layouter::new().layout(&doc, &fonts, &opts));
}

fn read_fixture(rel: &str) -> Option<Document> {
    let path = common::research(rel);
    let bytes = std::fs::read(&path).ok()?;
    match aw_docx::read_docx(&bytes) {
        Ok((doc, _)) => Some(doc),
        Err(e) => panic!("{}: {e}", path.display()),
    }
}

#[test]
fn word365_sample_is_one_page() {
    let fonts = fonts_or_skip!();
    let Some(doc) = read_fixture("reference/word365-sample.docx") else {
        eprintln!("skipping: fixture missing");
        return;
    };
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 1);
    assert_eq!(l.headings.len(), 1);
    assert_eq!(l.headings[0].text, "Axentra Word study");
    let text = common::page_text(&l, 0);
    assert!(text.contains("Axentra Word study"));
}

#[test]
fn minimal_fixture_is_two_letter_pages() {
    let fonts = fonts_or_skip!();
    let Some(doc) = read_fixture("docx-fixtures/minimal-sample.docx") else {
        eprintln!("skipping: fixture missing");
        return;
    };
    let l = common::layout(&doc, &fonts);
    assert_eq!(
        l.pages.len(),
        2,
        "LibreOffice renders this fixture on 2 Letter pages"
    );
    // Footer "Page N of 2" on both pages.
    for i in 0..2 {
        let footer: String = l.pages[i]
            .items
            .iter()
            .filter_map(|it| match it {
                Item::Glyphs(g) if matches!(g.story, StoryId::HeaderFooter(_)) => {
                    Some(g.text.clone())
                }
                _ => None,
            })
            .collect();
        assert!(footer.contains(&format!("Page {} of 2", i + 1)), "{footer}");
    }
    // Page 2 starts with the "Page two" heading at the top margin.
    let first = common::body_lines(&l, 1)[0];
    assert!(approx(first.rect.y, 72.0, 0.01));
    assert!(common::page_text(&l, 1).contains("Page two"));
    // The inline picture is on page 1, 1" square.
    let img = l.pages[0]
        .items
        .iter()
        .find_map(|it| match it {
            Item::Image { rect, .. } => Some(*rect),
            _ => None,
        })
        .expect("image");
    assert!(approx(img.w, 72.0, 0.01) && approx(img.h, 72.0, 0.01));
    // Inserted text shows, deleted text does not.
    let all: String = (0..2).map(|i| common::page_text(&l, i)).collect();
    assert!(all.contains("inserted."));
    assert!(!all.contains("inserted deleted"));
    // Table: merged and spanned cells laid out.
    assert!(l.pages[0].cells.len() >= 5);
}

/// Benchmark: a 50-page document. Run with
/// `cargo test --release -p aw-layout --test pagination -- --ignored --nocapture`.
#[test]
#[ignore]
fn bench_fifty_pages() {
    let fonts = fonts_or_skip!();
    let para_text = "Pagination performance matters because every keystroke re-lays-out the paragraph being edited and then repaginates the whole document, so both costs must stay small. ";
    let n_paras: usize = std::env::var("AW_BENCH_PARAS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(440);
    let texts: Vec<String> = (0..n_paras)
        .map(|i| format!("{i}. {}", para_text.repeat(2)))
        .collect();
    let mut doc = doc_of(&texts);
    add_footer(&mut doc);
    let opts = LayoutOptions::default();
    // The first layout in a process also loads faces and fills the shaping cache.
    let t = Instant::now();
    let _ = Layouter::new().layout(&doc, &fonts, &opts);
    println!("first layout (cold font caches): {:?}", t.elapsed());
    let mut lay = Layouter::new();
    let t = Instant::now();
    let l = lay.layout(&doc, &fonts, &opts);
    let full = t.elapsed();
    println!("pages: {}", l.pages.len());
    println!("full layout: {:?}", full);
    let mut worst = std::time::Duration::ZERO;
    for k in 0..20 {
        let p = body_paragraph_mut(&mut doc, 100 + k);
        p.text.push('x');
        p.spans[0].len += 1;
        let t = Instant::now();
        let _ = lay.layout(&doc, &fonts, &opts);
        worst = worst.max(t.elapsed());
    }
    println!("single-paragraph edit (worst of 20): {:?}", worst);
    let cold = Instant::now();
    let _ = Layouter::new().layout(&doc, &fonts, &opts);
    println!("full layout, fresh layouter: {:?}", cold.elapsed());
    assert!(l.pages.len() >= 50);
    assert!(full.as_millis() < 150, "full layout {full:?}");
    assert!(worst.as_millis() < 15, "edit {worst:?}");
}

#[test]
fn page_vertical_alignment() {
    let fonts = fonts_or_skip!();
    let mut doc = tight(&["Centred title".to_owned()]);
    apply_style(&mut doc, 0, "Heading 1");
    doc.final_section.v_align = Some("center".into());
    let l = common::layout(&doc, &fonts);
    let line = common::body_lines(&l, 0)[0];
    let free_above = line.rect.y - 72.0;
    let free_below = 720.0 - line.rect.bottom();
    assert!(
        approx(free_above, free_below, 0.05),
        "{free_above} {free_below}"
    );
    assert!(approx(l.headings[0].y, line.rect.y, 0.01));
    doc.final_section.v_align = Some("bottom".into());
    let l = common::layout(&doc, &fonts);
    assert!(approx(
        common::body_lines(&l, 0)[0].rect.bottom(),
        720.0,
        0.05
    ));
}
