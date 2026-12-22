//! Hit-testing, carets, Up/Down navigation, selection rectangles and range geometry.

mod common;

use aw_layout::{HitScope, LineIdx};
use aw_model::testing::*;
use aw_model::*;
use common::approx;

const TEXT: &str = "The quick brown fox jumps over the lazy dog while the five boxing wizards jump quickly, and a wizard's job is to vex chumps quickly in fog. Pack my box with five dozen liquor jugs.";

fn sample_doc() -> Document {
    let mut blocks: Vec<Block> = Vec::new();
    for i in 0..6 {
        blocks.push(Block::Paragraph(para(&format!("{i}: {TEXT}"))));
        if i == 2 {
            blocks.push(text_table(&[
                &["cell a1", "cell b1 with more text"],
                &["a2", "b2"],
            ]));
        }
    }
    blocks.push(Block::Paragraph(para("café naïve 👍🏽 e\u{301} 🇬🇧 end")));
    doc_with_blocks(blocks)
}

#[test]
fn every_caret_stop_round_trips_through_hit_test() {
    let fonts = fonts_or_skip!();
    let doc = sample_doc();
    let l = common::layout(&doc, &fonts);
    let mut checked = 0;
    for (pi, page) in l.pages.iter().enumerate() {
        for (li, line) in page.lines.iter().enumerate() {
            let mid = line.rect.y + line.rect.h / 2.0;
            for (k, &(off, x)) in line.carets.iter().enumerate() {
                if let Some(next) = line.carets.get(k + 1)
                    && next.1 - x < 0.25
                {
                    continue;
                }
                let hit = l.hit_test(pi, x + 0.1, mid, HitScope::Body).expect("hit");
                assert_eq!(
                    hit.line,
                    LineIdx {
                        page: pi as u32,
                        line: li as u32
                    }
                );
                assert_eq!(hit.pos.path, line.path);
                assert_eq!(hit.pos.offset, off, "line {li} stop {k}");
                // And the caret is drawn back at that x.
                let c = l.caret(&hit.pos, hit.affinity).unwrap();
                assert_eq!(c.line, hit.line);
                assert!(approx(c.x, x, 0.001));
                checked += 1;
            }
        }
    }
    assert!(checked > 300, "{checked}");
}

#[test]
fn caret_stops_are_grapheme_boundaries() {
    let fonts = fonts_or_skip!();
    let doc = sample_doc();
    let l = common::layout(&doc, &fonts);
    let last = doc.body.blocks.len() - 1;
    let p = body_paragraph(&doc, last);
    let lines: Vec<_> = common::body_lines(&l, 0)
        .into_iter()
        .filter(|x| x.path == BlockPath::top(last))
        .collect();
    use unicode_segmentation::UnicodeSegmentation;
    let mut expected: Vec<u32> = p
        .text
        .grapheme_indices(true)
        .map(|(i, _)| i as u32)
        .collect();
    expected.push(p.len());
    let got: Vec<u32> = lines
        .iter()
        .flat_map(|x| x.carets.iter().map(|c| c.0))
        .collect();
    assert_eq!(got, expected);
}

#[test]
fn soft_wrap_affinity() {
    let fonts = fonts_or_skip!();
    let doc = doc_with_paragraphs(&[TEXT]);
    let l = common::layout(&doc, &fonts);
    let lines = common::body_lines(&l, 0);
    assert!(lines.len() >= 2);
    let wrap = lines[0].end;
    assert_eq!(lines[1].start, wrap);
    let pos = DocPos::body(0, wrap);
    let down = l.caret(&pos, Affinity::Downstream).unwrap();
    let up = l.caret(&pos, Affinity::Upstream).unwrap();
    assert_eq!(down.line.line, 1);
    assert_eq!(up.line.line, 0);
    assert!(approx(down.x, 72.0, 0.01));
    assert!(up.x > 400.0);
    // Clicking right of the first line's end: the line end, upstream.
    let hit = l
        .hit_test(0, 600.0, lines[0].rect.y + 2.0, HitScope::Body)
        .unwrap();
    assert_eq!(hit.pos.offset, wrap);
    assert_eq!(hit.affinity, Affinity::Upstream);
    // Right of the last line: before the paragraph mark, downstream.
    let last = lines.last().unwrap();
    let hit = l
        .hit_test(0, 600.0, last.rect.y + 2.0, HitScope::Body)
        .unwrap();
    assert_eq!(hit.pos.offset, TEXT.len() as u32);
    assert_eq!(hit.affinity, Affinity::Downstream);
}

#[test]
fn clicks_between_lines_margins_and_outside() {
    let fonts = fonts_or_skip!();
    let doc = doc_with_paragraphs(&["First paragraph", "Second paragraph"]);
    let l = common::layout(&doc, &fonts);
    let lines = common::body_lines(&l, 0);
    // In the 8pt gap below the first paragraph: nearest line.
    let y = lines[0].rect.bottom() + 2.0;
    let hit = l.hit_test(0, 100.0, y, HitScope::Body).unwrap();
    assert_eq!(hit.pos.path, BlockPath::top(0));
    let y = lines[1].rect.y - 1.0;
    assert_eq!(
        l.hit_test(0, 100.0, y, HitScope::Body).unwrap().pos.path,
        BlockPath::top(1)
    );
    // Left margin: selection bar, start of the line.
    let hit = l
        .hit_test(0, 30.0, lines[1].rect.y + 5.0, HitScope::Body)
        .unwrap();
    assert!(hit.in_selection_bar);
    assert_eq!(hit.pos.offset, 0);
    // Far below the text: the last line.
    let hit = l.hit_test(0, 100.0, 700.0, HitScope::Body).unwrap();
    assert_eq!(hit.pos.path, BlockPath::top(1));
    // Unknown page.
    assert!(l.hit_test(5, 0.0, 0.0, HitScope::Body).is_none());
    // Page lookups.
    assert_eq!(l.page_of(&DocPos::body(1, 3)), Some(0));
    assert!(l.caret(&DocPos::body(9, 0), Affinity::Downstream).is_none());
}

#[test]
fn header_scope() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_with_paragraphs(&["Body"]);
    let p = Paragraph::with_text(ParaProps::default(), "Header text", RunProps::default());
    doc.headers_footers.push(HeaderFooter {
        kind: HfType::Header,
        story: Story::from_blocks(vec![Block::Paragraph(p)]),
        part_name: None,
        root_attrs: Vec::new(),
    });
    doc.final_section.headers.push(HdrFtrRef {
        kind: HdrFtrKind::Default,
        id: HfId(0),
    });
    let l = common::layout(&doc, &fonts);
    let story = StoryId::HeaderFooter(HfId(0));
    // Body scope maps a header click to the body.
    let hit = l.hit_test(0, 100.0, 40.0, HitScope::Body).unwrap();
    assert_eq!(hit.pos.story, StoryId::Body);
    // Header editing scope.
    let hit = l.hit_test(0, 100.0, 40.0, HitScope::Story(story)).unwrap();
    assert_eq!(hit.pos.story, story);
    // Any: whatever is under the point.
    assert_eq!(
        l.hit_test(0, 100.0, 40.0, HitScope::Any).unwrap().pos.story,
        story
    );
    assert_eq!(
        l.hit_test(0, 100.0, 80.0, HitScope::Any).unwrap().pos.story,
        StoryId::Body
    );
    assert!(l.pages[0].header.contains(100.0, 40.0));
    let c = l
        .caret(
            &DocPos::new(story, BlockPath::top(0), 2),
            Affinity::Downstream,
        )
        .unwrap();
    assert_eq!(c.page, 0);
    // Up/Down never leave the header.
    let li = l
        .line_of(
            &DocPos::new(story, BlockPath::top(0), 0),
            Affinity::Downstream,
        )
        .unwrap();
    assert!(l.line_below(li, 100.0).is_none());
}

#[test]
fn up_down_through_paragraphs_tables_and_pages() {
    let fonts = fonts_or_skip!();
    let mut blocks: Vec<Block> = (0..40)
        .map(|i| Block::Paragraph(para(&format!("Line {i}"))))
        .collect();
    blocks.insert(
        3,
        text_table(&[&["r0c0", "r0c1 two\u{000B}lines"], &["r1c0", "r1c1"]]),
    );
    let doc = doc_with_blocks(blocks);
    let l = common::layout(&doc, &fonts);
    let start = l
        .line_of(&DocPos::body(2, 0), Affinity::Downstream)
        .unwrap();
    // Down from paragraph 2 at the right column's x: into row 0, cell 1.
    let goal = 72.0 + 300.0;
    let a = l.line_below(start, goal).unwrap();
    assert_eq!(l.line(a).path, BlockPath(vec![3, 0, 1, 0]));
    // Next line in the same cell (after the manual break).
    let b = l.line_below(a, goal).unwrap();
    assert_eq!(l.line(b).path, BlockPath(vec![3, 0, 1, 0]));
    assert!(l.line(b).start > 0);
    // Then the cell below.
    let c = l.line_below(b, goal).unwrap();
    assert_eq!(l.line(c).path, BlockPath(vec![3, 1, 1, 0]));
    // Then out of the table.
    let d = l.line_below(c, goal).unwrap();
    assert_eq!(l.line(d).path, BlockPath::top(4));
    // And back up: into the last row under goal_x, last line of that cell.
    let e = l.line_above(d, 80.0).unwrap();
    assert_eq!(l.line(e).path, BlockPath(vec![3, 1, 0, 0]));
    let f = l.line_above(e, 80.0).unwrap();
    assert_eq!(l.line(f).path, BlockPath(vec![3, 0, 0, 0]));
    let g = l.line_above(f, 80.0).unwrap();
    assert_eq!(l.line(g).path, BlockPath::top(2));
    // Up from row 0, cell 1's second line goes to its first line.
    assert_eq!(l.line_above(b, goal), Some(a));

    // Across a page boundary.
    let mut texts: Vec<String> = (0..60).map(|i| format!("Paragraph {i}")).collect();
    texts.push("end".into());
    let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
    let doc = doc_with_paragraphs(&refs);
    let l = common::layout(&doc, &fonts);
    let last_on_1 = LineIdx {
        page: 0,
        line: (common::body_lines(&l, 0).len() - 1) as u32,
    };
    let next = l.line_below(last_on_1, 100.0).unwrap();
    assert_eq!(next, LineIdx { page: 1, line: 0 });
    assert_eq!(l.line_above(next, 100.0), Some(last_on_1));
    // Ends of the story.
    let first = LineIdx { page: 0, line: 0 };
    assert!(l.line_above(first, 100.0).is_none());
    let pos = l.pos_at_x(next, 1000.0);
    assert_eq!(pos.0.path, l.line(next).path);
    assert_eq!(pos.0.offset, l.line(next).end);
}

#[test]
fn selection_rectangles() {
    let fonts = fonts_or_skip!();
    let doc = doc_with_paragraphs(&[TEXT, "Second"]);
    let l = common::layout(&doc, &fonts);
    let lines = common::body_lines(&l, 0);
    // Within one line.
    let sel = Selection {
        anchor: DocPos::body(0, 4),
        focus: DocPos::body(0, 9),
        affinity: Affinity::Downstream,
        cells: None,
    };
    let rects = l.selection_rects(&doc, &sel);
    assert_eq!(rects.len(), 1);
    let x4 = lines[0].carets.iter().find(|c| c.0 == 4).unwrap().1;
    let x9 = lines[0].carets.iter().find(|c| c.0 == 9).unwrap().1;
    assert!(approx(rects[0].1.x, x4, 0.001) && approx(rects[0].1.right(), x9, 0.001));
    assert!(approx(rects[0].1.y, lines[0].rect.y, 0.001));
    // Backwards selections give the same result.
    let rev = Selection {
        anchor: sel.focus.clone(),
        focus: sel.anchor.clone(),
        ..sel.clone()
    };
    assert_eq!(l.selection_rects(&doc, &rev), rects);
    // Across the paragraph mark: the mark's line extends to the right of the column.
    let sel = Selection {
        anchor: DocPos::body(0, 4),
        focus: DocPos::body(1, 3),
        affinity: Affinity::Downstream,
        cells: None,
    };
    let rects = l.selection_rects(&doc, &sel);
    assert_eq!(rects.len(), lines.len());
    let last_of_first = rects[rects.len() - 2].1;
    assert!(approx(last_of_first.right(), 540.0, 0.01));
    assert!(approx(rects.last().unwrap().1.x, 72.0, 0.01));
    // Collapsed selection: nothing.
    assert!(
        l.selection_rects(&doc, &Selection::caret(DocPos::body(0, 3)))
            .is_empty()
    );
}

#[test]
fn cell_selection_rectangles() {
    let fonts = fonts_or_skip!();
    let doc = doc_with_blocks(vec![
        text_table(&[&["a", "b", "c"], &["d", "e", "f"]]),
        Block::Paragraph(para("")),
    ]);
    let l = common::layout(&doc, &fonts);
    let sel = Selection {
        anchor: DocPos::new(StoryId::Body, BlockPath(vec![0, 0, 1, 0]), 0),
        focus: DocPos::new(StoryId::Body, BlockPath(vec![0, 1, 2, 0]), 0),
        affinity: Affinity::Downstream,
        cells: Some(CellRange {
            story: StoryId::Body,
            table: BlockPath::top(0),
            first_row: 0,
            first_col: 1,
            last_row: 1,
            last_col: 2,
        }),
    };
    let rects = l.selection_rects(&doc, &sel);
    assert_eq!(rects.len(), 4);
    let expected: Vec<_> = l.pages[0]
        .cells
        .iter()
        .filter(|c| c.cell >= 1)
        .map(|c| (0usize, c.rect))
        .collect();
    assert_eq!(rects, expected);
    // A click inside a cell maps to that cell.
    let c = &l.pages[0].cells[4];
    let hit = l
        .hit_test(0, c.rect.x + 20.0, c.rect.y + 2.0, HitScope::Body)
        .unwrap();
    assert_eq!(hit.pos.path, BlockPath(vec![0, 1, 1, 0]));
    // Near the cell's left edge: the cell selection zone.
    let hit = l
        .hit_test(0, c.rect.x + 1.0, c.rect.y + 2.0, HitScope::Body)
        .unwrap();
    assert!(hit.in_selection_bar);
}

#[test]
fn range_geometry_for_squiggles() {
    let fonts = fonts_or_skip!();
    let doc = doc_with_paragraphs(&[TEXT]);
    let l = common::layout(&doc, &fonts);
    let lines = common::body_lines(&l, 0);
    let wrap = lines[0].end;
    let g = l.range_geometry(StoryId::Body, &BlockPath::top(0), wrap - 4, wrap + 5);
    assert_eq!(g.len(), 2);
    assert!(approx(g[0].3, lines[0].baseline, 0.001));
    assert!(approx(g[1].1, 72.0, 0.01));
    assert!(
        l.range_geometry(StoryId::Body, &BlockPath::top(3), 0, 4)
            .is_empty()
    );
}

#[test]
fn image_hit_reports_object() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_with_paragraphs(&["x"]);
    let id =
        std::sync::Arc::make_mut(&mut doc.images).add(std::sync::Arc::from(vec![0u8; 4]), "png");
    let p = body_paragraph_mut(&mut doc, 0);
    p.text = format!("ab{CH_OBJECT}cd");
    p.spans[0].len = p.text.len() as u32;
    p.objects.push(InlineObject::Image(InlineImage {
        image: id,
        cx: 914_400,
        cy: 457_200,
        name: "Picture 1".into(),
        descr: None,
        original: None,
    }));
    doc.check().unwrap();
    let l = common::layout(&doc, &fonts);
    let ob = &l.pages[0].objects[0];
    assert!(approx(ob.rect.w, 72.0, 0.01) && approx(ob.rect.h, 36.0, 0.01));
    // The picture sits on the baseline and raises the line.
    let line = common::body_lines(&l, 0)[0];
    assert!(approx(ob.rect.bottom(), line.baseline, 0.01));
    assert!(line.rect.h > 36.0);
    let hit = l
        .hit_test(0, ob.rect.x + 10.0, ob.rect.y + 10.0, HitScope::Body)
        .unwrap();
    assert_eq!(hit.object, Some(2));
}
