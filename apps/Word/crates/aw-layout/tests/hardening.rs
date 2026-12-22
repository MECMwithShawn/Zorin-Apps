//! Regression tests from the layout review: pathological documents (tall rows under
//! repeated header rows, keep-with-next on every paragraph, very long paragraphs, deep
//! table nesting), Word rules (page break before in a later column, kerning in
//! compatibility mode, footnote room for table rows, repeated header rows), the note
//! cache, and a randomized check that incremental layout always equals a fresh layout.

mod common;

use std::sync::Arc;

use aw_layout::{Item, LayoutOptions, Layouter};
use aw_model::testing::*;
use aw_model::*;
use common::approx;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn footer(doc: &mut Document) {
    let mut p = Paragraph::new(ParaProps {
        style: Some(doc.ensure_builtin_style("Footer")),
        ..ParaProps::default()
    });
    p.text = format!("Page {CH_OBJECT} of {CH_OBJECT}");
    p.spans = vec![Span::new(p.text.len() as u32, RunProps::default())];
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

/// Layout invariants every consumer relies on.
fn check_invariants(doc: &Document, l: &aw_layout::LayoutDoc) {
    let finite = |v: f32| v.is_finite();
    for (pi, page) in l.pages.iter().enumerate() {
        assert_eq!(page.index, pi);
        for line in &page.lines {
            assert!(line.start <= line.end, "{line:?}");
            assert!(!line.carets.is_empty());
            assert_eq!(line.carets.first().unwrap().0, line.start, "{line:?}");
            assert_eq!(line.carets.last().unwrap().0, line.end, "{line:?}");
            assert!(line.carets.windows(2).all(|w| w[0].0 <= w[1].0), "{line:?}");
            assert!(line.carets.iter().all(|c| finite(c.1)));
            assert!(finite(line.rect.y) && finite(line.rect.h) && finite(line.baseline));
        }
        for it in &page.items {
            match it {
                Item::Glyphs(g) => {
                    assert!(finite(g.origin.0) && finite(g.origin.1));
                    assert!(g.glyphs.iter().all(|x| finite(x.x) && finite(x.y)));
                    assert!(
                        g.glyphs
                            .iter()
                            .all(|x| x.text_start <= x.text_end
                                && x.text_end as usize <= g.text.len())
                    );
                }
                Item::Fill { rect, .. } | Item::Image { rect, .. } | Item::Mark { rect, .. } => {
                    assert!(finite(rect.x) && finite(rect.y) && finite(rect.w) && finite(rect.h));
                }
                Item::Line { x0, y0, x1, y1, .. } => {
                    assert!(finite(*x0) && finite(*y0) && finite(*x1) && finite(*y1));
                }
                Item::Picture { rect, clip, .. } => {
                    for r in [rect, clip] {
                        assert!(finite(r.x) && finite(r.y) && finite(r.w) && finite(r.h));
                    }
                }
                Item::Path(p) => {
                    assert!(p.bounds().is_some_and(|b| finite(b.x) && finite(b.y)));
                }
            }
        }
    }
    // Every top-level body paragraph ends on a line owning its paragraph mark.
    for (i, b) in doc.body.blocks.iter().enumerate() {
        if let Block::Paragraph(p) = &**b {
            let path = BlockPath::top(i);
            let owner = l
                .pages
                .iter()
                .flat_map(|pg| &pg.lines)
                .find(|x| x.story == StoryId::Body && x.path == path && x.ends_paragraph);
            let owner = owner.unwrap_or_else(|| panic!("paragraph {i} has no last line"));
            assert_eq!(owner.end as usize, p.text.len());
            let caret = l.caret(&DocPos::new(StoryId::Body, path, 0), Affinity::Downstream);
            assert!(caret.is_some());
        }
    }
}

fn para_indices(doc: &Document) -> Vec<usize> {
    doc.body
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| matches!(&***b, Block::Paragraph(_)))
        .map(|(i, _)| i)
        .collect()
}

fn push_object(p: &mut Paragraph, obj: InlineObject) {
    let at = p.text.len();
    p.text.push(CH_OBJECT);
    match p.spans.last_mut() {
        Some(s) => s.len += CH_OBJECT.len_utf8() as u32,
        None => p
            .spans
            .push(Span::new(CH_OBJECT.len_utf8() as u32, RunProps::default())),
    }
    let k = p.text[..at].matches(CH_OBJECT).count();
    p.objects.insert(k, obj);
}

/// Append `text` to a paragraph, in a new run when `props` is given.
fn append_text(p: &mut Paragraph, text: &str, props: Option<RunProps>) {
    p.text.push_str(text);
    let n = text.len() as u32;
    match (props, p.spans.last_mut()) {
        (None, Some(s)) => s.len += n,
        (props, _) => p.spans.push(Span::new(n, props.unwrap_or_default())),
    }
    p.normalize();
}

#[test]
fn incremental_layout_equals_fresh_layout_under_random_edits() {
    let fonts = fonts_or_skip!();
    let words = [
        "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa",
    ];
    for seed in 1..=8u64 {
        let mut rng = Rng(seed);
        let texts: Vec<String> = (0..50)
            .map(|i| {
                let n = 1 + rng.below(40);
                let mut s = format!("P{i}");
                for _ in 0..n {
                    s.push(' ');
                    s.push_str(words[rng.below(words.len())]);
                }
                s
            })
            .collect();
        let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
        let mut doc = doc_with_paragraphs(&refs);
        doc = with_list(doc, ListKind::Numbered, &[(3, 0), (4, 1), (5, 0), (9, 0)]);
        footer(&mut doc);
        let num_id = body_paragraph(&doc, 3).props.numbering.unwrap().num_id;
        let mut next_note = 1;
        let opts = LayoutOptions {
            show_marks: seed % 2 == 0,
            show_hidden_text: seed % 3 == 0,
        };
        let mut lay = Layouter::new();
        let _ = lay.layout(&doc, &fonts, &opts);
        for step in 0..40 {
            let op = rng.below(20);
            let paras = para_indices(&doc);
            let pi = paras[rng.below(paras.len())];
            match op {
                0 | 1 => {
                    let p = body_paragraph_mut(&mut doc, pi);
                    let w = words[rng.below(words.len())];
                    p.text.push(' ');
                    p.text.push_str(&w.repeat(1 + rng.below(6)));
                    let len = p.text.len() as u32;
                    let covered: u32 = p.spans.iter().map(|s| s.len).sum();
                    if let Some(s) = p.spans.last_mut() {
                        s.len += len - covered;
                    }
                }
                2 => {
                    let b = doc.body.blocks[pi].clone();
                    doc.body.blocks.insert(pi + 1, Arc::new((*b).clone()));
                }
                3 if doc.body.blocks.len() > 3 => {
                    doc.body.blocks.remove(pi);
                }
                4 => {
                    let p = body_paragraph_mut(&mut doc, pi);
                    p.props.keep_next = Some(!p.props.keep_next.unwrap_or(false));
                }
                5 => {
                    let p = body_paragraph_mut(&mut doc, pi);
                    p.props.page_break_before = Some(rng.below(4) == 0);
                    p.props.widow_control = Some(rng.below(2) == 0);
                }
                6 => {
                    let p = body_paragraph_mut(&mut doc, pi);
                    let at = p.text.find(' ').unwrap_or(p.text.len());
                    p.text.insert(at, CH_PAGE_BREAK);
                    if let Some(s) = p.spans.first_mut() {
                        s.len += 1;
                    }
                }
                7 => {
                    let p = body_paragraph_mut(&mut doc, pi);
                    p.props.numbering = if p.props.numbering.is_some() {
                        None
                    } else {
                        Some(NumRef {
                            num_id,
                            ilvl: rng.below(3) as u8,
                        })
                    };
                }
                8 => {
                    let t = text_table(&[&["a", "b b b"], &["c", "d"]]);
                    doc.body.blocks.insert(pi, Arc::new(t));
                }
                9 => {
                    let id = NoteId(next_note);
                    next_note += 1;
                    let p = body_paragraph_mut(&mut doc, pi);
                    push_object(p, InlineObject::FootnoteRef(id));
                    let mut note = Paragraph::with_text(
                        ParaProps::default(),
                        &format!("{CH_OBJECT} note {} text", id.0),
                        RunProps::default(),
                    );
                    note.objects.push(InlineObject::NoteNumber);
                    doc.footnotes.push(Note {
                        id,
                        kind: NoteKind::Footnote,
                        special: None,
                        story: Story::from_blocks(vec![Block::Paragraph(note)]),
                    });
                }
                10 => {
                    let p = body_paragraph_mut(&mut doc, pi);
                    push_object(
                        p,
                        InlineObject::Field {
                            kind: FieldKind::Page,
                            instr: " PAGE ".into(),
                            cached: "1".into(),
                            simple: true,
                        },
                    );
                }
                11 => {
                    let mut s = SectionProps::letter();
                    s.start = if rng.below(2) == 0 {
                        SectionStart::Continuous
                    } else {
                        SectionStart::NextPage
                    };
                    if rng.below(2) == 0 {
                        s.columns.count = 2;
                    }
                    if pi + 1 < doc.body.blocks.len() {
                        body_paragraph_mut(&mut doc, pi).props.section = Some(Box::new(s));
                    }
                }
                12 => {
                    let p = body_paragraph_mut(&mut doc, pi);
                    append_text(p, "\tright", None);
                    p.props.tabs = Some(vec![TabStop {
                        pos: 7200,
                        kind: TabKind::Right,
                        leader: TabLeader::Dot,
                    }]);
                }
                13 => append_text(
                    body_paragraph_mut(&mut doc, pi),
                    " \u{5E9}\u{5DC}\u{5D5}\u{5DD} \u{5E2}\u{5D5}\u{5DC}\u{5DD} 42",
                    None,
                ),
                14 => append_text(
                    body_paragraph_mut(&mut doc, pi),
                    " extra\u{AD}ordinarily\u{A0}long\u{AD}word",
                    None,
                ),
                15 => append_text(body_paragraph_mut(&mut doc, pi), "\u{B}after break", None),
                16 => append_text(
                    body_paragraph_mut(&mut doc, pi),
                    " hidden words",
                    Some(RunProps {
                        hidden: Some(true),
                        ..RunProps::default()
                    }),
                ),
                17 => {
                    let p = body_paragraph_mut(&mut doc, pi);
                    push_object(
                        p,
                        InlineObject::Image(InlineImage {
                            image: ImageId(0),
                            cx: 12700 * (20 + rng.below(300)) as i64,
                            cy: 12700 * (10 + rng.below(500)) as i64,
                            name: String::new(),
                            descr: None,
                            original: None,
                        }),
                    );
                }
                18 => {
                    let p = body_paragraph_mut(&mut doc, pi);
                    p.props.jc = Some(if p.props.jc == Some(Justify::Both) {
                        Justify::Center
                    } else {
                        Justify::Both
                    });
                }
                19 => {
                    let mut t = table(vec![
                        vec![
                            cell(vec![Block::Paragraph(para("merged top"))]),
                            cell(vec![Block::Paragraph(para("b"))]),
                        ],
                        vec![
                            cell(vec![Block::Paragraph(para(""))]),
                            cell(vec![Block::Paragraph(para(&"tall ".repeat(60)))]),
                        ],
                    ]);
                    t.rows[0].cells[0].props.v_merge = Some(VMerge::Restart);
                    t.rows[1].cells[0].props.v_merge = Some(VMerge::Continue);
                    t.rows[0].props.header = Some(rng.below(2) == 0);
                    doc.body.blocks.insert(pi, Arc::new(Block::Table(t)));
                }
                _ => {}
            }
            doc.check().unwrap();
            let inc = lay.layout(&doc, &fonts, &opts);
            let full = Layouter::new().layout(&doc, &fonts, &opts);
            check_invariants(&doc, &inc);
            if *inc != *full {
                let pages = (inc.pages.len(), full.pages.len());
                let first = inc.pages.iter().zip(&full.pages).position(|(a, b)| a != b);
                panic!("seed {seed} step {step} op {op}: pages {pages:?}, first diff {first:?}");
            }
        }
    }
}

// ---------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------

/// One-line paragraphs with no spacing and single line spacing.
fn tight(n: usize) -> Document {
    let texts: Vec<String> = (1..=n).map(|i| format!("Paragraph {i}")).collect();
    let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
    let mut doc = doc_with_paragraphs(&refs);
    for i in 0..n {
        let p = &mut body_paragraph_mut(&mut doc, i).props;
        p.space_after = Some(0);
        p.space_before = Some(0);
        p.line = Some(240);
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

fn image_para(w_pt: f32, h_pt: f32) -> Paragraph {
    let mut p = para("");
    push_object(
        &mut p,
        InlineObject::Image(InlineImage {
            image: ImageId(0),
            cx: (w_pt * 12700.0) as i64,
            cy: (h_pt * 12700.0) as i64,
            name: String::new(),
            descr: None,
            original: None,
        }),
    );
    p
}

fn add_footnote(doc: &mut Document, id: i32, text: &str) {
    let mut note = Paragraph::with_text(
        ParaProps {
            style: Some(doc.ensure_builtin_style("footnote text")),
            ..ParaProps::default()
        },
        &format!("{CH_OBJECT} {text}"),
        RunProps::default(),
    );
    note.objects.push(InlineObject::NoteNumber);
    doc.footnotes.push(Note {
        id: NoteId(id),
        kind: NoteKind::Footnote,
        special: None,
        story: Story::from_blocks(vec![Block::Paragraph(note)]),
    });
}

// ---------------------------------------------------------------------------------------
// Pathological documents
// ---------------------------------------------------------------------------------------

#[test]
fn tall_row_under_repeated_header_rows_is_placed_once() {
    let fonts = fonts_or_skip!();
    // A 260 pt header row and a row holding a 450 pt picture: the picture fits on a page,
    // but never below the header. It used to produce one header-only page per loop
    // iteration (1216 pages); now the row overflows the page below the header.
    let tall_table = || {
        let mut t = table(vec![
            vec![cell(vec![Block::Paragraph(para("Header"))])],
            vec![cell(vec![Block::Paragraph(image_para(100.0, 450.0))])],
            vec![cell(vec![Block::Paragraph(para("after"))])],
        ]);
        t.rows[0].props.header = Some(true);
        t.rows[0].props.height = Some((5200, HeightRule::Exact));
        Block::Table(t)
    };
    let pages_with_row = |l: &aw_layout::LayoutDoc, row: usize| -> Vec<usize> {
        (0..l.pages.len())
            .filter(|&p| l.pages[p].cells.iter().any(|c| c.row == row))
            .collect()
    };
    // Starting mid-page: the header row stays on page 1, the picture row goes to page 2
    // below the repeated header, the last row to page 3.
    let doc = doc_with_blocks(vec![
        Block::Paragraph(para("intro")),
        tall_table(),
        Block::Paragraph(para("end")),
    ]);
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 3);
    assert_eq!(pages_with_row(&l, 1), vec![1]);
    assert_eq!(pages_with_row(&l, 0), vec![0, 1, 2]);
    assert_eq!(l.pages[1].cells[0].row, 0);
    assert_eq!(l.pages[1].objects.len(), 1);
    assert_eq!(pages_with_row(&l, 2), vec![2]);
    // Starting a page: the header row and the picture row share page 1.
    let doc = doc_with_blocks(vec![tall_table(), Block::Paragraph(para("end"))]);
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 2);
    assert_eq!(pages_with_row(&l, 1), vec![0]);
    assert_eq!(pages_with_row(&l, 2), vec![1]);
}

#[test]
fn keep_with_next_on_every_paragraph() {
    let fonts = fonts_or_skip!();
    // Chains longer than a page are ignored, so pages fill as without the keeps (the walk
    // over each chain stops at a page's worth, keeping this linear).
    let plain = tight(1500);
    let mut doc = plain.clone();
    for i in 0..1500 {
        body_paragraph_mut(&mut doc, i).props.keep_next = Some(true);
    }
    let l0 = common::layout(&plain, &fonts);
    let l = common::layout(&doc, &fonts);
    assert_eq!(
        common::body_lines(&l, 0).len(),
        common::body_lines(&l0, 0).len()
    );
    assert!(l.pages.len() >= l0.pages.len() && l.pages.len() <= l0.pages.len() + 1);
    assert_eq!(first_page_of(&l, 1499), l.pages.len() - 1);
}

#[test]
fn long_single_run_paragraph_draws_every_glyph_once() {
    let fonts = fonts_or_skip!();
    let mut text = String::new();
    for i in 0..3000 {
        text.push_str(&format!("word{i} "));
    }
    let mut doc = doc_with_paragraphs(&[&text]);
    // A bold run in the middle: three text segments, the first and last long.
    let p = body_paragraph_mut(&mut doc, 0);
    let len = p.text.len() as u32;
    p.spans = vec![
        Span::new(len / 2, RunProps::default()),
        Span::new(10, bold()),
        Span::new(len - len / 2 - 10, RunProps::default()),
    ];
    p.normalize();
    let l = common::layout(&doc, &fonts);
    assert!(l.pages.len() > 3, "{}", l.pages.len());
    let mut drawn = String::new();
    for page in 0..l.pages.len() {
        drawn.push_str(&common::page_text(&l, page));
    }
    assert_eq!(drawn, text);
    for page in &l.pages {
        for it in &page.items {
            if let Item::Glyphs(g) = it {
                assert!(g.glyphs.windows(2).all(|w| w[0].x <= w[1].x + 0.01));
            }
        }
    }
}

#[test]
fn very_deep_table_nesting_does_not_overflow_the_stack() {
    let fonts = fonts_or_skip!();
    // Far deeper than any file can be (aw-docx bounds XML depth); runs on a test thread's
    // small stack in debug builds.
    let mut t = table(vec![vec![cell(vec![Block::Paragraph(para("core"))])]]);
    for _ in 0..400 {
        t = table(vec![vec![cell(vec![
            Block::Paragraph(para("level")),
            Block::Table(t),
            Block::Paragraph(para("")),
        ])]]);
    }
    let doc = doc_with_blocks(vec![Block::Table(t), Block::Paragraph(para("end"))]);
    let l = common::layout(&doc, &fonts);
    let end = l
        .pages
        .iter()
        .flat_map(|p| &p.lines)
        .any(|x| x.story == StoryId::Body && x.path == BlockPath::top(1));
    assert!(end, "the paragraph after the table is laid out");
    assert!(
        l.pages[0]
            .lines
            .iter()
            .any(|x| x.path == BlockPath(vec![0, 0, 0, 0]))
    );
}

// ---------------------------------------------------------------------------------------
// Word rules
// ---------------------------------------------------------------------------------------

#[test]
fn page_break_before_at_the_top_of_a_later_column_starts_a_new_page() {
    let fonts = fonts_or_skip!();
    let mut doc = tight(4);
    doc.final_section.columns = Columns {
        count: 2,
        space: 720,
        ..Columns::default()
    };
    // Paragraph 1 starts column 2 (column break at the end of paragraph 0).
    let p = body_paragraph_mut(&mut doc, 0);
    p.text.push(CH_COLUMN_BREAK);
    p.spans[0].len += 1;
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 1);
    assert!(common::body_lines(&l, 0)[1].rect.x > 300.0);
    // Page break before moves it on to the next page, column 1.
    body_paragraph_mut(&mut doc, 1).props.page_break_before = Some(true);
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 2);
    assert_eq!(first_page_of(&l, 1), 1);
    let line = common::body_lines(&l, 1)[0];
    assert!(approx(line.rect.x, 72.0, 0.01) && approx(line.rect.y, 72.0, 0.01));
}

#[test]
fn kerning_applies_in_compatibility_mode() {
    let fonts = fonts_or_skip!();
    // "Kerning for fonts" predates OpenType features: a Word 2007 (mode 12) document kerns
    // too; only ligatures and contextual alternates need mode 14+.
    let mut doc = doc_with_paragraphs(&["AVAVAVAV"]);
    Arc::make_mut(&mut doc.settings).compat_mode = 12;
    let l = common::layout(&doc, &fonts);
    let kerned = common::body_lines(&l, 0)[0].carets.last().unwrap().1;
    let mut plain = doc.clone();
    Arc::make_mut(&mut plain.styles).default_run.kern = None;
    let l = common::layout(&plain, &fonts);
    let unkerned = common::body_lines(&l, 0)[0].carets.last().unwrap().1;
    assert!(kerned < unkerned - 0.5, "kerned {kerned} plain {unkerned}");
}

#[test]
fn repeated_header_rows_add_no_headings_or_footnotes() {
    let fonts = fonts_or_skip!();
    let mut rows = vec![vec![cell(vec![Block::Paragraph(para("Results"))])]];
    for i in 0..80 {
        rows.push(vec![cell(vec![Block::Paragraph(para(&format!(
            "row {i}"
        )))])]);
    }
    let mut t = table(rows);
    t.rows[0].props.header = Some(true);
    let mut doc = doc_with_blocks(vec![Block::Table(t), Block::Paragraph(para("end"))]);
    let sid = doc.ensure_builtin_style("Heading 2");
    let p = doc
        .body
        .paragraph_mut(&BlockPath(vec![0, 0, 0, 0]))
        .unwrap();
    p.props.style = Some(sid);
    push_object(p, InlineObject::FootnoteRef(NoteId(1)));
    add_footnote(&mut doc, 1, "About the results.");
    doc.check().unwrap();
    let l = common::layout(&doc, &fonts);
    assert!(l.pages.len() >= 2);
    // The header row is drawn on every page...
    assert!(l.pages[1].cells.iter().any(|c| c.row == 0));
    // ...but the Navigation pane lists it once and its footnote is on page 1 only.
    let entries: Vec<_> = l.headings.iter().filter(|h| h.text == "Results").collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].page, 0);
    let note_pages: Vec<usize> = (0..l.pages.len())
        .filter(|&p| {
            l.pages[p]
                .lines
                .iter()
                .any(|x| x.story == StoryId::Footnote(NoteId(1)))
        })
        .collect();
    assert_eq!(note_pages, vec![0]);
}

#[test]
fn table_rows_leave_room_for_their_footnotes() {
    let fonts = fonts_or_skip!();
    // 42 single lines leave about 33 pt: room for the one-line row, not for the row plus
    // its two-line footnote and the separator.
    let mut doc = tight(42);
    let mut row_para = para("cell text");
    push_object(&mut row_para, InlineObject::FootnoteRef(NoteId(1)));
    let t = table(vec![vec![cell(vec![Block::Paragraph(row_para)])]]);
    doc.body.blocks.push(Arc::new(Block::Table(t)));
    doc.body
        .blocks
        .push(Arc::new(Block::Paragraph(para("end"))));
    add_footnote(&mut doc, 1, &"A footnote long enough to wrap. ".repeat(6));
    doc.check().unwrap();
    let l = common::layout(&doc, &fonts);
    for page in &l.pages {
        let Some(notes_top) = page
            .lines
            .iter()
            .filter(|x| matches!(x.story, StoryId::Footnote(_)))
            .map(|x| x.rect.y)
            .reduce(f32::min)
        else {
            continue;
        };
        for x in page.lines.iter().filter(|x| x.story == StoryId::Body) {
            assert!(
                x.rect.bottom() <= notes_top + 0.01,
                "{x:?} over notes at {notes_top}"
            );
        }
        for c in &page.cells {
            assert!(c.rect.bottom() <= notes_top + 0.01, "{c:?}");
        }
    }
    // The row moved to page 2 together with its note.
    assert_eq!(first_page_of(&l, 42), 1);
}

// ---------------------------------------------------------------------------------------
// Note cache
// ---------------------------------------------------------------------------------------

#[test]
fn notes_are_reused_while_their_text_is_unchanged() {
    let fonts = fonts_or_skip!();
    let mut doc = tight(30);
    for i in 0..30 {
        push_object(
            body_paragraph_mut(&mut doc, i),
            InlineObject::FootnoteRef(NoteId(i as i32 + 1)),
        );
        add_footnote(&mut doc, i as i32 + 1, &format!("Note {i}."));
    }
    // Two endnotes.
    for id in [100, 101] {
        push_object(
            body_paragraph_mut(&mut doc, 3),
            InlineObject::EndnoteRef(NoteId(id)),
        );
        doc.endnotes.push(Note {
            id: NoteId(id),
            kind: NoteKind::Endnote,
            special: None,
            story: Story::from_blocks(vec![Block::Paragraph(para("An endnote."))]),
        });
    }
    doc.check().unwrap();
    let opts = LayoutOptions::default();
    let mut lay = Layouter::new();
    let _ = lay.layout(&doc, &fonts, &opts);
    assert_eq!(lay.stats().notes_laid_out, 32);

    // Typing in the body lays out no note again.
    let p = body_paragraph_mut(&mut doc, 10);
    p.text.insert(0, 'x');
    p.spans[0].len += 1;
    let inc = lay.layout(&doc, &fonts, &opts);
    assert_eq!(lay.stats().notes_laid_out, 0, "{:?}", lay.stats());
    assert_eq!(*inc, *Layouter::new().layout(&doc, &fonts, &opts));

    // Editing one note lays out that note only.
    if let Block::Paragraph(p) = Arc::make_mut(&mut doc.footnotes[4].story.blocks[0]) {
        p.text.push_str(" More.");
        p.spans.last_mut().unwrap().len += 6;
    }
    let inc = lay.layout(&doc, &fonts, &opts);
    assert_eq!(lay.stats().notes_laid_out, 1, "{:?}", lay.stats());
    assert_eq!(*inc, *Layouter::new().layout(&doc, &fonts, &opts));

    // Renumbering (a new first reference) lays out the renumbered notes.
    let mut blocks = doc.body.blocks.clone();
    blocks.insert(0, blocks[5].clone());
    doc.body.blocks = blocks;
    let inc = lay.layout(&doc, &fonts, &opts);
    assert!(lay.stats().notes_laid_out > 1);
    assert_eq!(*inc, *Layouter::new().layout(&doc, &fonts, &opts));
}

#[test]
fn mirror_margins_keep_the_gutter_on_the_inside() {
    let fonts = fonts_or_skip!();
    let mut doc = tight(60);
    Arc::make_mut(&mut doc.settings).mirror_margins = true;
    doc.final_section.margin_left = 1440; // inside
    doc.final_section.margin_right = 720; // outside
    doc.final_section.gutter = 360;
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 2);
    let text_w = 612.0 - 72.0 - 36.0 - 18.0;
    // Page 1 (right-hand): inside margin and gutter on the left.
    assert_eq!(
        l.pages[0].body,
        aw_layout::Rect::new(90.0, 72.0, text_w, 648.0)
    );
    // Page 2 (left-hand): outside margin on the left, inside and gutter on the right.
    let b = l.pages[1].body;
    assert!(approx(b.x, 36.0, 0.01) && approx(b.w, text_w, 0.01));
    assert!(approx(612.0 - b.right(), 72.0 + 18.0, 0.01));
}

#[test]
fn tables_without_a_grid_use_the_cell_widths() {
    let fonts = fonts_or_skip!();
    let mut t = table(vec![
        vec![
            cell(vec![Block::Paragraph(para("narrow"))]),
            cell(vec![Block::Paragraph(para("wide"))]),
        ],
        vec![
            cell(vec![Block::Paragraph(para("x"))]),
            cell(vec![Block::Paragraph(para("y"))]),
        ],
    ]);
    // No w:tblGrid (some generators omit it); w:tcW only on the first row.
    t.grid.clear();
    t.rows[0].cells[0].props.width = Some(TableWidth::Dxa(2000));
    t.rows[0].cells[1].props.width = Some(TableWidth::Dxa(4000));
    let doc = doc_with_blocks(vec![Block::Table(t), Block::Paragraph(para(""))]);
    let l = common::layout(&doc, &fonts);
    let widths: Vec<f32> = l.pages[0].cells.iter().map(|c| c.rect.w).collect();
    assert_eq!(widths, vec![100.0, 200.0, 100.0, 200.0]);
    // A grid with a zero-width column takes that column from the cells too; columns no
    // cell describes share the rest of the text width.
    let mut t = table(vec![vec![
        cell(vec![Block::Paragraph(para("a"))]),
        cell(vec![Block::Paragraph(para("b"))]),
        cell(vec![Block::Paragraph(para("c"))]),
    ]]);
    t.grid = vec![1440, 0];
    t.rows[0].cells[1].props.width = Some(TableWidth::Dxa(2880));
    let doc = doc_with_blocks(vec![Block::Table(t), Block::Paragraph(para(""))]);
    let l = common::layout(&doc, &fonts);
    let widths: Vec<f32> = l.pages[0].cells.iter().map(|c| c.rect.w).collect();
    assert_eq!(widths, vec![72.0, 144.0, 468.0 - 216.0]);
}

#[test]
fn cell_selections_use_grid_columns() {
    let fonts = fonts_or_skip!();
    // Row 0: one cell spanning grid columns 0-1, then column 2.
    // Row 1: gridBefore 1, then cells in columns 1 and 2.
    let mut t = table(vec![
        vec![
            cell(vec![Block::Paragraph(para("wide"))]),
            cell(vec![Block::Paragraph(para("c"))]),
        ],
        vec![
            cell(vec![Block::Paragraph(para("b"))]),
            cell(vec![Block::Paragraph(para("c"))]),
        ],
    ]);
    t.grid = vec![2000, 2000, 2000];
    t.rows[0].cells[0].props.grid_span = Some(2);
    t.rows[1].props.grid_before = Some(1);
    let doc = doc_with_blocks(vec![Block::Table(t), Block::Paragraph(para(""))]);
    let l = common::layout(&doc, &fonts);
    let select = |first_col: usize, last_col: usize| {
        let sel = Selection {
            anchor: DocPos::new(StoryId::Body, BlockPath(vec![0, 0, 0, 0]), 0),
            focus: DocPos::new(StoryId::Body, BlockPath(vec![0, 1, 0, 0]), 0),
            affinity: Affinity::Downstream,
            cells: Some(CellRange {
                story: StoryId::Body,
                table: BlockPath::top(0),
                first_row: 0,
                first_col,
                last_row: 1,
                last_col,
            }),
        };
        let mut cells: Vec<(usize, usize)> = l
            .selection_rects(&doc, &sel)
            .iter()
            .filter_map(|(p, r)| l.pages[*p].cells.iter().find(|c| c.rect == *r))
            .map(|c| (c.row, c.cell))
            .collect();
        cells.sort_unstable();
        cells
    };
    // Grid column 1: the spanning cell of row 0 and the first cell of row 1.
    assert_eq!(select(1, 1), vec![(0, 0), (1, 0)]);
    // Grid column 0: only the spanning cell (row 1 starts at column 1).
    assert_eq!(select(0, 0), vec![(0, 0)]);
    // Grid column 2: the last cell of each row.
    assert_eq!(select(2, 2), vec![(0, 1), (1, 1)]);
}

#[test]
fn unusual_structures_lay_out_with_valid_geometry() {
    let fonts = fonts_or_skip!();
    // A table with no rows, and one whose 70 rows are all header rows.
    let mut empty = table(vec![vec![cell(vec![Block::Paragraph(para("x"))])]]);
    empty.rows.clear();
    let mut all_header = table(
        (0..70)
            .map(|i| vec![cell(vec![Block::Paragraph(para(&format!("h{i}")))])])
            .collect(),
    );
    for r in &mut all_header.rows {
        r.props.header = Some(true);
    }
    // A zero-size picture and a footnote taller than a page.
    let mut pic = image_para(0.0, 0.0);
    push_object(&mut pic, InlineObject::FootnoteRef(NoteId(9)));
    // Hidden paragraphs that keep with the next one.
    let mut hidden = para_with_runs(&[(
        "hidden",
        RunProps {
            hidden: Some(true),
            ..RunProps::default()
        },
    )]);
    hidden.props.keep_next = Some(true);
    let mut blocks = vec![
        Block::Table(empty),
        Block::Paragraph(para("after empty table")),
        Block::Table(all_header),
        Block::Paragraph(pic),
    ];
    for _ in 0..600 {
        blocks.push(Block::Paragraph(hidden.clone()));
    }
    blocks.push(Block::Paragraph(para("end")));
    let mut doc = doc_with_blocks(blocks);
    add_footnote(&mut doc, 9, &"A very long footnote. ".repeat(900));
    // Unequal columns with nonsense widths.
    doc.final_section.columns = Columns {
        count: 3,
        space: 720,
        equal_width: false,
        separator: true,
        cols: vec![(0, 0), (-500, 100), (i32::MAX, i32::MIN)],
    };
    // (A table without rows is malformed: `doc.check()` would reject it.)
    for opts in [
        LayoutOptions::default(),
        LayoutOptions {
            show_marks: true,
            show_hidden_text: true,
        },
    ] {
        let l = Layouter::new().layout(&doc, &fonts, &opts);
        check_invariants(&doc, &l);
        assert!(l.pages.len() < 200, "{} pages", l.pages.len());
    }
}
