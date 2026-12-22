//! Robustness: every public command on unusual and malformed documents (empty stories,
//! empty and deeply nested tables, broken grids, missing styles, dangling numbering,
//! huge fonts, zero-size pages and pictures, hidden and deleted text, markers, fields)
//! and at garbage selections the app might set. Nothing may panic, every model invariant
//! must hold after each step, and undoing everything must restore the document.

mod common;

use std::sync::Arc;

use aw_edit::{
    AutoCorrectOptions, BreakKind, CaseChange, DeleteKind, Editor, FindOptions, Fragment, ListKind,
    Move, PasteMode, SelectUnit, TableEdit, Toggle,
};
use aw_model::testing::*;
use aw_model::{
    Affinity, Block, BlockPath, CellRange, DocPos, Document, FieldKind, HdrFtrKind, HfId,
    Highlight, InlineImage, InlineObject, Justify, Marker, MarkerKind, NoteId, NumRef, OpaqueXml,
    ParaProps, Paragraph, Revision, RevisionKind, RunProps, Selection, Span, StoryId,
    UnderlineStyle, VMerge,
};
use common::*;

/// xorshift64* (deterministic, no rand crate).
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }

    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len())]
    }
}

fn opaque(xml: &str) -> OpaqueXml {
    OpaqueXml::new(xml)
}

/// A paragraph with hidden text, a deleted revision, an inserted revision, markers
/// (bookmark, complex field, comment range, an opaque wrapper) and inline objects.
fn rich_paragraph() -> Paragraph {
    let mut p = para_with_runs(&[
        ("Visible ", RunProps::default()),
        (
            "hidden ",
            RunProps {
                hidden: Some(true),
                ..RunProps::default()
            },
        ),
        ("more ", bold()),
    ]);
    // Deleted and inserted revisions.
    let del = Arc::new(Revision {
        kind: RevisionKind::Delete,
        id: Some(1),
        author: Some("A".into()),
        date: None,
        is_move: false,
    });
    let ins = Arc::new(Revision {
        kind: RevisionKind::Insert,
        id: Some(2),
        author: None,
        date: None,
        is_move: false,
    });
    p.text.push_str("gone ");
    p.spans.push(Span {
        len: 5,
        props: Arc::new(RunProps::default()),
        link: None,
        rev: Some(del),
        raw: None,
    });
    p.text.push_str("new ");
    p.spans.push(Span {
        len: 4,
        props: Arc::new(RunProps::default()),
        link: None,
        rev: Some(ins),
        raw: None,
    });
    // Objects: a field, a footnote reference to a missing note, a symbol, an opaque
    // drawing, a zero-size picture with a dangling image id.
    let objs = [
        InlineObject::Field {
            kind: FieldKind::Page,
            instr: " PAGE ".into(),
            cached: "1".into(),
            simple: false,
        },
        InlineObject::FootnoteRef(NoteId(4242)),
        InlineObject::Symbol {
            font: "Wingdings".into(),
            code: 0xF0D8,
        },
        InlineObject::Opaque {
            xml: opaque("<w:pict/>"),
            fallback_image: None,
            anchored: true,
            drawing: Default::default(),
        },
        InlineObject::Image(InlineImage {
            image: aw_model::ImageId(9999),
            cx: 0,
            cy: 0,
            name: String::new(),
            descr: None,
            original: None,
        }),
    ];
    for o in objs {
        p.text.push(aw_model::CH_OBJECT);
        p.spans.push(Span::new(3, RunProps::default()));
        p.objects.push(o);
    }
    p.text.push_str(" tail\u{1F468}\u{200D}\u{1F469}e\u{301}.");
    let tail = " tail\u{1F468}\u{200D}\u{1F469}e\u{301}.".len() as u32;
    p.spans.push(Span::new(tail, italic()));
    p.markers = vec![
        Marker {
            offset: 0,
            kind: MarkerKind::BookmarkStart {
                id: 1,
                name: "bm".into(),
            },
        },
        Marker {
            offset: 3,
            kind: MarkerKind::FieldBegin {
                instr: " DATE ".into(),
                extra: None,
            },
        },
        Marker {
            offset: 4,
            kind: MarkerKind::FieldSeparate,
        },
        Marker {
            offset: 7,
            kind: MarkerKind::FieldEnd,
        },
        Marker {
            offset: 8,
            kind: MarkerKind::CommentStart { id: 3 },
        },
        Marker {
            offset: 12,
            kind: MarkerKind::CommentEnd { id: 3 },
        },
        Marker {
            offset: 12,
            kind: MarkerKind::Opaque(OpaqueXml {
                xml: "<w:sdt/>".into(),
                after: Some(aw_docx::conv::WRAP_INLINE.into()),
                ..OpaqueXml::default()
            }),
        },
        Marker {
            offset: 20,
            kind: MarkerKind::Opaque(OpaqueXml {
                after: Some(aw_docx::conv::WRAP_END.into()),
                ..OpaqueXml::default()
            }),
        },
        Marker {
            offset: 21,
            kind: MarkerKind::BookmarkEnd { id: 1 },
        },
    ];
    p.normalize();
    p.check().unwrap();
    p
}

/// A table nested `depth` levels deep.
fn nested_table(depth: usize) -> Block {
    if depth == 0 {
        return Block::Paragraph(para("deep"));
    }
    Block::Table(table(vec![vec![
        cell(vec![Block::Paragraph(para("n")), nested_table(depth - 1)]),
        cell(vec![Block::Paragraph(para(""))]),
    ]]))
}

/// A table with a malformed grid: gridBefore, wide gridSpan, a vMerge continuation with
/// nothing above, a row with fewer cells, an empty grid.
fn broken_table() -> Block {
    let mut t = match text_table(&[&["a", "b", "c"], &["d", "e"], &["f", "g", "h"]]) {
        Block::Table(t) => t,
        _ => unreachable!(),
    };
    t.grid.clear();
    t.rows[0].cells[0].props.v_merge = Some(VMerge::Continue);
    t.rows[1].props.grid_before = Some(2);
    t.rows[1].cells[1].props.grid_span = Some(40);
    t.rows[2].cells[2].props.v_merge = Some(VMerge::Restart);
    t.rows[2].props.grid_after = Some(3);
    t.rows[0].cells[1].props.extra.push(OpaqueXml {
        xml: "<w:sdt/>".into(),
        after: Some(aw_docx::conv::WRAP_CELL.into()),
        ..OpaqueXml::default()
    });
    Block::Table(t)
}

/// Unusual and malformed documents.
fn documents() -> Vec<(&'static str, Document)> {
    let mut out = Vec::new();

    let mut empty = doc_with_paragraphs(&["x"]);
    empty.body.blocks.clear();
    out.push(("empty body", empty));

    out.push((
        "only a table",
        doc_with_blocks(vec![text_table(&[&["a", "b"], &["", "d"]])]),
    ));

    out.push((
        "empty table cells",
        doc_with_blocks(vec![
            Block::Table({
                let mut t = table(vec![vec![cell(vec![]), cell(vec![])]]);
                t.rows.push(aw_model::Row {
                    props: Default::default(),
                    cells: vec![],
                    extra: vec![],
                    attrs: vec![],
                });
                t
            }),
            Block::Table(table(vec![])),
            Block::Paragraph(para("")),
        ]),
    ));

    out.push((
        "deeply nested tables",
        doc_with_blocks(vec![
            Block::Paragraph(para("before")),
            nested_table(7),
            Block::Paragraph(para("after")),
        ]),
    ));

    out.push((
        "broken grid",
        doc_with_blocks(vec![
            Block::Paragraph(para("x")),
            broken_table(),
            broken_table(),
        ]),
    ));

    let mut styles = doc_with_paragraphs(&["missing style", "missing char style", "ok"]);
    body_paragraph_mut(&mut styles, 0).props.style = Some("NoSuchStyle".into());
    body_paragraph_mut(&mut styles, 1).spans[0].props = Arc::new(char_style("NoSuchChar"));
    body_paragraph_mut(&mut styles, 2).props.numbering = Some(NumRef {
        num_id: 999,
        ilvl: 12,
    });
    out.push(("missing styles and numbering", styles));

    let mut fonts = doc_with_paragraphs(&["huge", "zero", "tiny", ""]);
    body_paragraph_mut(&mut fonts, 0).spans[0].props = Arc::new(RunProps {
        size: Some(u16::MAX),
        char_spacing: Some(i32::MAX),
        position: Some(i16::MIN),
        scale: Some(u16::MAX),
        ..RunProps::default()
    });
    body_paragraph_mut(&mut fonts, 1).spans[0].props = Arc::new(RunProps {
        size: Some(0),
        ..RunProps::default()
    });
    body_paragraph_mut(&mut fonts, 2).spans[0].props = Arc::new(RunProps {
        size: Some(1),
        ..RunProps::default()
    });
    body_paragraph_mut(&mut fonts, 3).mark = Arc::new(RunProps {
        size: Some(u16::MAX),
        ..RunProps::default()
    });
    out.push(("huge and zero fonts", fonts));

    let mut page = doc_with_paragraphs(&["zero page", "neg margins"]);
    page.final_section.page_width = 0;
    page.final_section.page_height = 0;
    page.final_section.margin_left = i32::MAX;
    page.final_section.margin_right = i32::MIN;
    page.final_section.columns.count = 0;
    body_paragraph_mut(&mut page, 0).props.section = Some(Box::new(aw_model::SectionProps {
        page_width: -5,
        margin_left: -1440,
        ..aw_model::SectionProps::letter()
    }));
    body_paragraph_mut(&mut page, 1).props = ParaProps {
        ind_left: Some(i32::MIN),
        ind_right: Some(i32::MAX),
        ind_first_line: Some(i32::MAX),
        ind_hanging: Some(i32::MAX),
        line: Some(i32::MIN),
        space_before: Some(i32::MAX),
        ..ParaProps::default()
    };
    out.push(("zero page and absurd indents", page));

    out.push((
        "markers, objects, hidden, revisions",
        doc_with_blocks(vec![
            Block::Paragraph(rich_paragraph()),
            Block::Paragraph(para_with_runs(&[(
                "all hidden",
                RunProps {
                    hidden: Some(true),
                    ..RunProps::default()
                },
            )])),
            Block::Paragraph(rich_paragraph()),
        ]),
    ));

    let mut sections = doc_with_paragraphs(&["one", "", "two", "three"]);
    for i in 0..3 {
        body_paragraph_mut(&mut sections, i).props.section =
            Some(Box::new(aw_model::SectionProps::letter()));
    }
    // A header reference to a header part that does not exist.
    sections.final_section.headers.push(aw_model::HdrFtrRef {
        kind: HdrFtrKind::Default,
        id: HfId(77),
    });
    out.push(("consecutive section breaks", sections));

    let mut lists = with_list(
        doc_with_paragraphs(&["a", "b", "", "c", "d"]),
        aw_model::testing::ListKind::Numbered,
        &[(0, 0), (1, 8), (2, 3), (3, 0)],
    );
    body_paragraph_mut(&mut lists, 4).props.numbering = Some(NumRef {
        num_id: 0,
        ilvl: 200,
    });
    out.push(("lists with odd levels", lists));

    let mut malformed = doc_with_paragraphs(&["abc", "def"]);
    {
        let p = body_paragraph_mut(&mut malformed, 0);
        p.spans[0].len = 99;
        p.text.push(aw_model::CH_OBJECT);
        p.markers.push(Marker {
            offset: 1000,
            kind: MarkerKind::FieldEnd,
        });
    }
    body_paragraph_mut(&mut malformed, 1).spans.clear();
    malformed
        .body
        .blocks
        .push(Arc::new(Block::Opaque(opaque("<w:altChunk/>"))));
    out.push(("malformed paragraphs and trailing opaque", malformed));

    let mut long = doc_with_paragraphs(&[]);
    let text = "word ".repeat(2000);
    long.body = aw_model::Story::from_blocks(vec![Block::Paragraph(para(&text))]);
    out.push(("one long paragraph", long));

    out
}

/// A position anywhere, valid or not.
fn garbage_pos(ed: &Editor, rng: &mut Rng) -> DocPos {
    let story = match rng.below(8) {
        0 => StoryId::HeaderFooter(HfId(rng.below(4) as u32)),
        1 => StoryId::Footnote(NoteId(rng.below(3) as i32)),
        _ => ed.sel.focus.story,
    };
    let path = match rng.below(6) {
        0 => BlockPath(vec![]),
        1 => BlockPath(vec![rng.below(20) as u32, rng.below(4) as u32]),
        2 => BlockPath(
            (0..rng.below(12))
                .map(|_| rng.below(5) as u32)
                .collect::<Vec<_>>(),
        ),
        _ => {
            let paths = ed
                .doc
                .story(ed.sel.focus.story)
                .map(|s| s.paragraph_paths())
                .unwrap_or_default();
            if paths.is_empty() {
                BlockPath::top(0)
            } else {
                rng.pick(&paths).clone()
            }
        }
    };
    let offset = match rng.below(4) {
        0 => u32::MAX,
        1 => rng.below(4000) as u32,
        _ => rng.below(30) as u32,
    };
    DocPos::new(story, path, offset)
}

fn garbage_cells(ed: &Editor, rng: &mut Rng) -> Option<CellRange> {
    // Mostly real tables of the current story (so the range survives validation), with
    // row and column numbers anywhere.
    let story = ed.sel.focus.story;
    let tables: Vec<BlockPath> = ed
        .doc
        .story(story)
        .map(|s| s.paragraph_paths())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.table_path())
        .collect();
    let table = if tables.is_empty() || rng.below(5) == 0 {
        BlockPath::top(rng.below(4))
    } else {
        rng.pick(&tables).clone()
    };
    let wide = rng.below(2) == 0;
    let (r0, c0) = (rng.below(3), rng.below(if wide { 70 } else { 4 }));
    let extra_cols = if rng.below(2) == 0 { 200 } else { 3 };
    Some(CellRange {
        story,
        table,
        first_row: r0,
        first_col: c0,
        last_row: r0 + rng.below(3),
        last_col: c0 + rng.below(extra_cols),
    })
}

const SNIPPETS: &[&str] = &[
    "a",
    " ",
    ".",
    "\"",
    "'",
    "(c) ",
    "teh ",
    "1. ",
    "* ",
    "-- ",
    "\u{1F600}",
    "e\u{301}",
    "www.x.com ",
    "Hi. you ",
    "\t",
    "tHE ",
    "a) ",
    "\r\n",
    "x\u{0}\u{7}y",
    "\u{FFFC}",
    "1/2 ",
    "1st ",
    "-->",
    "monday ",
    "TWo ",
];

/// One random command (every public entry point). Returns a description.
fn step(ed: &mut Editor, rng: &mut Rng, clip: &mut Option<Fragment>) -> String {
    let l = no_layout();
    match rng.below(56) {
        0..=5 => {
            let s = *rng.pick(SNIPPETS);
            ed.type_text(s);
            format!("type {s:?}")
        }
        6..=8 => {
            let k = *rng.pick(&[
                DeleteKind::Backward,
                DeleteKind::Forward,
                DeleteKind::WordBackward,
                DeleteKind::WordForward,
            ]);
            ed.delete(k);
            format!("delete {k:?}")
        }
        9 => {
            let k = *rng.pick(&[
                BreakKind::Paragraph,
                BreakKind::Line,
                BreakKind::Page,
                BreakKind::Column,
                BreakKind::SectionNextPage,
                BreakKind::SectionContinuous,
            ]);
            ed.insert_break(k);
            format!("break {k:?}")
        }
        10 => {
            let shift = rng.below(2) == 0;
            ed.tab(shift);
            format!("tab {shift}")
        }
        11..=13 => {
            let m = *rng.pick(&[
                Move::Left,
                Move::Right,
                Move::WordLeft,
                Move::WordRight,
                Move::Up,
                Move::Down,
                Move::LineStart,
                Move::LineEnd,
                Move::ParagraphUp,
                Move::ParagraphDown,
                Move::PageUp,
                Move::PageDown,
                Move::DocStart,
                Move::DocEnd,
            ]);
            let extend = rng.below(2) == 0;
            ed.move_caret(m, extend, &l);
            format!("move {m:?} {extend}")
        }
        14 => {
            let p = garbage_pos(ed, rng);
            let extend = rng.below(2) == 0;
            ed.set_caret(p.clone(), Affinity::Upstream, extend);
            format!("set_caret {p:?} {extend}")
        }
        15 => {
            // The app may write the selection directly.
            let a = garbage_pos(ed, rng);
            let b = garbage_pos(ed, rng);
            let cells = if rng.below(2) == 0 {
                garbage_cells(ed, rng)
            } else {
                None
            };
            ed.sel = Selection {
                anchor: a.clone(),
                focus: b.clone(),
                affinity: Affinity::Downstream,
                cells: cells.clone(),
            };
            format!("sel = {a:?}..{b:?} cells {cells:?}")
        }
        16 => {
            let p = garbage_pos(ed, rng);
            match rng.below(6) {
                0 => ed.select_word_at(&p),
                1 => ed.select_paragraph_at(&p),
                2 => ed.select_sentence_at(&p),
                3 => ed.extend_by_unit(&p, SelectUnit::Word),
                4 => ed.extend_by_unit(&p, SelectUnit::Paragraph),
                _ => ed.extend_by_unit(&p, SelectUnit::Line),
            }
            format!("select unit at {p:?}")
        }
        17 => {
            let t = *rng.pick(&[
                Toggle::Bold,
                Toggle::Italic,
                Toggle::Underline,
                Toggle::DoubleUnderline,
                Toggle::Strikethrough,
                Toggle::DoubleStrikethrough,
                Toggle::Subscript,
                Toggle::Superscript,
                Toggle::SmallCaps,
                Toggle::AllCaps,
                Toggle::Hidden,
            ]);
            ed.toggle(t);
            format!("toggle {t:?}")
        }
        18 => {
            match rng.below(9) {
                0 => ed.set_size(*rng.pick(&[0.0, -3.0, 0.4, 1.0, 1638.0, 5000.0, f32::NAN])),
                1 => ed.grow_font(rng.below(2) == 0, rng.below(2) == 0),
                2 => ed.set_font(rng.pick(&["Carlito", "", "  "])),
                3 => ed.set_highlight(Some(Highlight::Yellow)),
                4 => ed.set_color(None),
                5 => ed.set_underline(Some(UnderlineStyle::Wave)),
                6 => ed.set_underline(None),
                7 => ed.apply_run_props(&|r| r.size = Some(0)),
                _ => ed.set_highlight(None),
            }
            "font".into()
        }
        19 => {
            let c = *rng.pick(&[
                CaseChange::Cycle,
                CaseChange::Upper,
                CaseChange::Lower,
                CaseChange::Title,
                CaseChange::Toggle,
                CaseChange::Sentence,
            ]);
            ed.change_case(c);
            format!("case {c:?}")
        }
        20 => {
            let k = *rng.pick(&[ListKind::Bullet, ListKind::Numbered]);
            ed.toggle_list(k);
            format!("list {k:?}")
        }
        21 => {
            let s = *rng.pick(&[
                "heading 2",
                "Normal",
                "Strong",
                "Hyperlink",
                "NoSuchStyle",
                "",
                "List Bullet",
                "Table Grid",
            ]);
            ed.apply_style(s);
            format!("style {s:?}")
        }
        22 => {
            ed.select_all();
            "select all".into()
        }
        23 => {
            *clip = ed.copy();
            "copy".into()
        }
        24 => {
            if let Some(f) = ed.cut() {
                *clip = Some(f);
            }
            "cut".into()
        }
        25 => {
            if let Some(f) = clip.clone() {
                let m = *rng.pick(&[PasteMode::KeepSource, PasteMode::Merge, PasteMode::TextOnly]);
                ed.paste(&f, m);
                format!("paste {m:?}")
            } else {
                ed.paste_text("p\r\nq\rr\tz\u{0}\u{B}\u{C}");
                "paste text".into()
            }
        }
        26 => {
            ed.undo();
            "undo".into()
        }
        27 => {
            ed.redo();
            "redo".into()
        }
        28 => {
            ed.repeat();
            "repeat".into()
        }
        29 => {
            let op = *rng.pick(&[
                TableEdit::InsertRowAbove,
                TableEdit::InsertRowBelow,
                TableEdit::InsertColumnLeft,
                TableEdit::InsertColumnRight,
                TableEdit::DeleteRows,
                TableEdit::DeleteColumns,
                TableEdit::DeleteTable,
                TableEdit::MergeCells,
                TableEdit::SelectCell,
                TableEdit::SelectRow,
                TableEdit::SelectColumn,
                TableEdit::SelectTable,
                TableEdit::ToggleHeaderRow,
                TableEdit::DistributeColumns,
            ]);
            ed.table_edit(op);
            format!("table {op:?}")
        }
        30 => {
            let (r, c) = (rng.below(4), rng.below(4));
            ed.insert_table(r, c);
            format!("insert table {r}x{c}")
        }
        31 => {
            ed.clear_formatting(rng.below(2) == 0);
            "clear formatting".into()
        }
        32 => {
            match rng.below(4) {
                0 => ed.indent(rng.below(2) == 0),
                1 => ed.set_alignment(Justify::Center),
                2 => ed.apply_para_props(&|p| p.ind_left = Some(i32::MAX)),
                _ => ed.apply_para_props(&|p| p.space_after = Some(0)),
            }
            "paragraph".into()
        }
        33 => {
            let (q, w) = *rng.pick(&[
                ("o", "0"),
                ("", "x"),
                ("^p", " "),
                ("e", "^&^&"),
                ("^t", "^p"),
                ("^", "^^"),
                ("word", ""),
            ]);
            let opts = FindOptions {
                match_case: rng.below(2) == 0,
                whole_word: rng.below(2) == 0,
                all_stories: rng.below(2) == 0,
                match_prefix: rng.below(4) == 0,
                match_suffix: rng.below(4) == 0,
                ignore_punctuation: rng.below(4) == 0,
                ignore_white_space: rng.below(4) == 0,
                use_wildcards: rng.below(6) == 0,
            };
            let n = ed.replace_all(q, w, &opts);
            format!("replace all {q:?} {w:?} ({n})")
        }
        34 => {
            let (q, w) = *rng.pick(&[("e", "E"), ("^p", ""), ("", ""), ("a", "^p")]);
            ed.replace_next(q, w, &FindOptions::default());
            format!("replace next {q:?}")
        }
        35 => {
            ed.insert_hyperlink(
                rng.pick(&["https://example.org", "#bm", "", "mailto:x@y.z"]),
                *rng.pick(&[None, Some("link"), Some("")]),
            );
            "hyperlink".into()
        }
        36 => {
            match rng.below(4) {
                0 => ed.restart_numbering(true),
                1 => ed.restart_numbering(false),
                2 => ed.set_list_level(rng.below(20) as u8),
                _ => ed.remove_hyperlink(),
            }
            "list numbering".into()
        }
        37 => {
            ed.copy_format(rng.below(2) == 0);
            let p = garbage_pos(ed, rng);
            ed.select_word_at(&p);
            ed.paste_format();
            "format painter".into()
        }
        38 => {
            let size = *rng.pick(&[(20.0, 10.0), (0.0, 0.0), (-1.0, f32::NAN), (1e30, 1e30)]);
            ed.insert_image(vec![0x89, b'P', b'N', b'G'], "png", size, "");
            "image".into()
        }
        39 => {
            let p = garbage_pos(ed, rng);
            let size = *rng.pick(&[(5.0, 5.0), (0.0, 0.0), (f32::INFINITY, -2.0)]);
            ed.resize_image(&p, size);
            "resize image".into()
        }
        40 => {
            let kind = *rng.pick(&[HdrFtrKind::Default, HdrFtrKind::First, HdrFtrKind::Even]);
            let story = ed.edit_header_footer(rng.below(2) == 0, kind);
            format!("edit header/footer {story:?}")
        }
        41 => {
            ed.insert_page_number(rng.below(2) == 0, Justify::Right);
            "page number".into()
        }
        42 => {
            let s = match rng.below(3) {
                0 => StoryId::Body,
                1 => StoryId::HeaderFooter(HfId(rng.below(3) as u32)),
                _ => StoryId::Footnote(NoteId(rng.below(3) as i32)),
            };
            ed.enter_story(s);
            format!("enter story {s:?}")
        }
        43 => {
            ed.insert_field(*rng.pick(&[FieldKind::Page, FieldKind::NumPages]));
            "field".into()
        }
        44 => {
            ed.apply_section_props(&|s| {
                s.page_width = 0;
                s.margin_left = -100;
            });
            let _ = ed.current_section();
            "section props".into()
        }
        45 => {
            let _ = ed.selection_format();
            let _ = ed.counts(None, rng.below(2) == 0);
            let _ = ed.counts(Some(&l), true);
            let _ = ed.selected_text();
            let _ = ed.current_numbering();
            let _ = ed.hyperlink_at(&garbage_pos(ed, rng));
            let _ = ed.undo_label();
            let _ = ed.redo_label();
            let _ = ed.repeat_label();
            let _ = ed.undo_labels();
            "queries".into()
        }
        46 => {
            let hits = ed.find_all(
                rng.pick(&["e", "^p", "^t", "", "^"]),
                &FindOptions {
                    all_stories: true,
                    ..FindOptions::default()
                },
            );
            format!("find all ({})", hits.len())
        }
        47 => {
            ed.find_next(
                rng.pick(&["e", "word", "^p", "^m"]),
                &FindOptions::default(),
                rng.below(2) == 0,
            );
            "find next".into()
        }
        48 => {
            if let Some(f) = ed.copy()
                && let Ok(bytes) = f.to_docx_bytes()
            {
                let back = Fragment::from_docx_bytes(&bytes).expect("own fragment reads back");
                back.doc.check().unwrap();
                let _ = f.to_html();
                *clip = Some(back);
            }
            "fragment round trip".into()
        }
        49 => {
            let n = rng.below(5);
            ed.undo_many(n);
            format!("undo many {n}")
        }
        50 => {
            ed.mark_saved();
            "mark saved".into()
        }
        51 => {
            ed.insert_text(rng.pick(&["sym\u{B}x\u{C}", "\n\n", "\u{FFFC}", ""]));
            "insert text".into()
        }
        52 => {
            ed.clear_pending_format();
            ed.cancel_format_painter();
            "clear pending".into()
        }
        53 => {
            let f = Fragment::from_plain_text(rng.pick(&["a\nb", "", "\n", "x\ty\n"]));
            ed.paste(&f, PasteMode::KeepSource);
            "paste plain fragment".into()
        }
        54 => {
            ed.options.show_hidden_text = !ed.options.show_hidden_text;
            "toggle hidden text".into()
        }
        _ => {
            ed.paste_text(rng.pick(&["", "\n", "a\r\n\r\nb", "\u{FFFC}"]));
            "paste text".into()
        }
    }
}

fn run(name: &str, doc: &Document, seed: u64, steps: usize, autocorrect: bool) {
    let mut ed = Editor::new(doc.clone());
    if !autocorrect {
        ed.autocorrect = AutoCorrectOptions::none();
    }
    ed.doc.check().unwrap();
    let original = ed.doc.clone();
    let mut rng = Rng::new(seed);
    let mut clip = None;
    let mut log: Vec<String> = Vec::new();
    for _ in 0..steps {
        let sel_before = ed.sel.clone();
        let what = step(&mut ed, &mut rng, &mut clip);
        let app_set = what.starts_with("sel =");
        log.push(what);
        if let Err(e) = ed.doc.check() {
            panic!(
                "{name} seed {seed}: {e} after {:?}",
                &log[log.len().saturating_sub(8)..]
            );
        }
        // Every selection a command produces is valid (one the app wrote directly is
        // made valid by the next command that uses it).
        if !app_set
            && ed.sel != sel_before
            && let Err(e) = validate(&ed)
        {
            panic!(
                "{name} seed {seed}: {e} after {:?}",
                &log[log.len().saturating_sub(8)..]
            );
        }
    }
    while ed.redo() {}
    let mut n = 0;
    while ed.undo() {
        n += 1;
        assert!(n < 100_000);
    }
    assert!(
        ed.doc == original,
        "{name} seed {seed}: undo did not restore the original after {log:?}"
    );
}

#[test]
fn unusual_documents_survive_random_commands() {
    for (name, doc) in documents() {
        for seed in 1..=60 {
            run(name, &doc, seed, 60, seed % 2 == 0);
        }
    }
}

#[test]
fn every_command_at_every_position_of_unusual_documents() {
    // Deterministic sweep: each command once at each caret position (and with each
    // paragraph selected), on each unusual document.
    for (name, doc) in documents() {
        let base = Editor::new(doc.clone());
        let mut positions = Vec::new();
        for p in base.doc.body.paragraph_paths().into_iter().take(40) {
            let len = base.doc.body.paragraph(&p).map_or(0, Paragraph::len);
            for o in [0, 1, len / 2, len.saturating_sub(1), len] {
                positions.push(DocPos::new(StoryId::Body, p.clone(), o));
            }
        }
        for (i, pos) in positions.iter().enumerate() {
            for cmd in 0..56 {
                let mut ed = Editor::new(doc.clone());
                let original = ed.doc.clone();
                ed.set_caret(pos.clone(), Affinity::Downstream, false);
                if i % 3 == 1 {
                    let other = &positions[(i * 7) % positions.len()];
                    ed.set_caret(other.clone(), Affinity::Downstream, true);
                }
                // A seed that makes the first random choice `cmd`.
                let mut rng = Rng::new(cmd as u64 * 7919 + i as u64);
                let mut clip = None;
                let what = forced_step(&mut ed, &mut rng, &mut clip, cmd);
                if let Err(e) = ed.doc.check() {
                    panic!("{name}: {e} after {what} at {pos:?}");
                }
                while ed.undo() {}
                assert!(
                    ed.doc == original,
                    "{name}: undo did not restore after {what} at {pos:?}"
                );
            }
        }
    }
}

/// Run command number `cmd` of [`step`] (by retrying the choice with a fresh rng).
fn forced_step(ed: &mut Editor, rng: &mut Rng, clip: &mut Option<Fragment>, cmd: usize) -> String {
    // `step` draws its choice first; find a state whose first draw is `cmd`.
    let mut probe = Rng(rng.0);
    for _ in 0..100_000 {
        let mut test = Rng(probe.0);
        if test.below(56) == cmd {
            let mut r = Rng(probe.0);
            return step(ed, &mut r, clip);
        }
        probe.next();
    }
    unreachable!("no seed for command {cmd}");
}

/// Long exploratory run (cargo test -- --ignored explore): reports every failing
/// (document, seed) instead of stopping at the first.
#[test]
#[ignore = "exploratory; slow"]
fn explore() {
    let seeds: u64 = std::env::var("AW_SEEDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(300);
    let mut failures = Vec::new();
    static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    std::panic::set_hook(Box::new(|info| {
        if let Ok(mut l) = LAST.lock() {
            *l = info.location().map(|l| l.to_string()).unwrap_or_default();
        }
    }));
    for (name, doc) in documents() {
        for seed in 1..=seeds {
            let r = std::panic::catch_unwind(|| run(name, &doc, seed, 120, seed % 2 == 0));
            if let Err(e) = r {
                let msg = e
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default();
                let loc = LAST.lock().map(|l| l.clone()).unwrap_or_default();
                let cut = msg.char_indices().nth(600).map_or(msg.len(), |(i, _)| i);
                failures.push(format!("{name} seed {seed} at {loc}: {}", &msg[..cut]));
            }
        }
    }
    let _ = std::panic::take_hook();
    for f in &failures {
        eprintln!("{f}\n");
    }
    assert!(failures.is_empty(), "{} failures", failures.len());
}

/// Visual moves and line selection against real layouts, fresh and stale (the app may
/// pass the layout of an older revision), on every unusual document.
#[test]
fn visual_moves_on_real_and_stale_layouts() {
    use aw_layout::{LayoutOptions, Layouter, LineIdx};
    let fonts = aw_text::FontSystem::new();
    let opts = LayoutOptions::default();
    for (name, doc) in documents() {
        let mut layouter = Layouter::new();
        let seeds: u64 = std::env::var("AW_VISUAL_SEEDS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(6);
        for seed in 1..=seeds {
            let mut ed = Editor::new(doc.clone());
            let original = ed.doc.clone();
            let mut rng = Rng::new(seed * 31 + 7);
            let mut clip = None;
            let mut stale = layouter.layout(&ed.doc, &fonts, &opts);

            let mut fresh = stale.clone();
            let mut fresh_rev = ed.revision();
            for i in 0..50 {
                if ed.revision() != fresh_rev {
                    stale = fresh.clone();
                    fresh = layouter.layout(&ed.doc, &fonts, &opts);
                    fresh_rev = ed.revision();
                }
                let l = if rng.below(4) == 0 { &stale } else { &fresh };
                let sel_before = ed.sel.clone();
                let what = match rng.below(4) {
                    0 => step(&mut ed, &mut rng, &mut clip),
                    1 => {
                        let page = rng.below(l.pages.len() + 2) as u32;
                        let n = l.pages.get(page as usize).map_or(3, |p| p.lines.len() + 2);
                        let line = LineIdx {
                            page,
                            line: rng.below(n) as u32,
                        };
                        let extend = rng.below(3) == 0;
                        ed.select_line(l, line, extend);
                        format!("select line {line:?}")
                    }
                    _ => {
                        let m = *rng.pick(&[
                            Move::Up,
                            Move::Down,
                            Move::LineStart,
                            Move::LineEnd,
                            Move::PageUp,
                            Move::PageDown,
                        ]);
                        let extend = rng.below(3) == 0;
                        ed.move_caret(m, extend, l);
                        format!("move {m:?} {extend}")
                    }
                };
                // A selection the app wrote directly is only made valid by the next command
                // that uses it (a no-op such as Redo with nothing to redo leaves it).
                if !what.starts_with("sel =")
                    && ed.sel != sel_before
                    && let Err(e) = validate(&ed)
                {
                    panic!("{name} seed {seed} step {i}: {e} after {what}");
                }
                if let Err(e) = ed.doc.check() {
                    panic!("{name} seed {seed} step {i}: {e} after {what}");
                }
            }
            while ed.redo() {}
            while ed.undo() {}
            assert!(
                ed.doc == original,
                "{name} seed {seed}: undo did not restore"
            );
        }
    }
}
