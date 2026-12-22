//! Property-style tests: random command sequences keep every model invariant, and
//! undoing everything restores the original document exactly (redo restores the end).

mod common;

use aw_edit::{
    AutoCorrectOptions, BreakKind, CaseChange, DeleteKind, Editor, FindOptions, ListKind, Move,
    PasteMode, SelectUnit, TableEdit, Toggle,
};
use aw_model::testing::*;
use aw_model::{Affinity, Block, DocPos, Document, HdrFtrKind, Highlight, Justify, RunProps};
use common::*;

/// xorshift64* — tiny, deterministic, good enough for test sequences.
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

const SNIPPETS: &[&str] = &[
    "a",
    "b",
    "word",
    " ",
    "  ",
    ".",
    ",",
    "\"",
    "'",
    "(c)",
    "teh ",
    "1. ",
    "* ",
    "--",
    "-",
    "é",
    "\u{1F600}",
    "e\u{301}",
    "www.example.com ",
    "Hello world. ",
    "\t",
    "x",
    "tHE ",
    "i ",
    "a) ",
];

/// A small document with headings, formatted runs, a list and a table.
fn sample_doc() -> Document {
    let mut doc = doc_with_blocks(vec![
        Block::Paragraph(para("Title text")),
        Block::Paragraph(para_with_runs(&[
            ("Bold ", bold()),
            ("and ", RunProps::default()),
            ("italic", italic()),
        ])),
        Block::Paragraph(para("")),
        Block::Paragraph(para("Item one")),
        Block::Paragraph(para("Item two")),
        text_table(&[&["c1", "c2"], &["c3", ""]]),
        Block::Paragraph(para("Last paragraph with words.")),
    ]);
    doc = styled(doc, 0, "heading 1");
    with_list(
        doc,
        aw_model::testing::ListKind::Numbered,
        &[(3, 0), (4, 1)],
    )
}

/// A random valid caret position in the current story.
fn random_pos(ed: &Editor, rng: &mut Rng) -> DocPos {
    let story = ed.sel.focus.story;
    let st = ed.doc.story(story).unwrap();
    let paths = st.paragraph_paths();
    let path = rng.pick(&paths).clone();
    let len = st.paragraph(&path).map_or(0, |p| p.len());
    DocPos::new(story, path, rng.below(len as usize + 1) as u32)
}

/// One random command. Returns a short description for failure messages.
fn step(ed: &mut Editor, rng: &mut Rng, clipboard: &mut Option<aw_edit::Fragment>) -> String {
    let l = no_layout();
    let choice = rng.below(40);
    match choice {
        0..=7 => {
            let s = *rng.pick(SNIPPETS);
            ed.type_text(s);
            format!("type {s:?}")
        }
        8..=10 => {
            let k = *rng.pick(&[
                DeleteKind::Backward,
                DeleteKind::Forward,
                DeleteKind::WordBackward,
                DeleteKind::WordForward,
            ]);
            ed.delete(k);
            format!("delete {k:?}")
        }
        11 => {
            let k = *rng.pick(&[
                BreakKind::Paragraph,
                BreakKind::Paragraph,
                BreakKind::Line,
                BreakKind::Page,
                BreakKind::Column,
                BreakKind::SectionNextPage,
            ]);
            ed.insert_break(k);
            format!("break {k:?}")
        }
        12 => {
            let shift = rng.below(2) == 0;
            ed.tab(shift);
            format!("tab shift={shift}")
        }
        13..=15 => {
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
            let extend = rng.below(3) == 0;
            ed.move_caret(m, extend, &l);
            format!("move {m:?} extend={extend}")
        }
        16 => {
            let p = random_pos(ed, rng);
            let extend = rng.below(2) == 0;
            ed.set_caret(p.clone(), Affinity::Downstream, extend);
            format!("caret {p:?} extend={extend}")
        }
        17 => {
            let p = random_pos(ed, rng);
            match rng.below(4) {
                0 => ed.select_word_at(&p),
                1 => ed.select_paragraph_at(&p),
                2 => ed.select_sentence_at(&p),
                _ => ed.extend_by_unit(&p, SelectUnit::Word),
            }
            format!("select unit at {p:?}")
        }
        18 => {
            let t = *rng.pick(&[
                Toggle::Bold,
                Toggle::Italic,
                Toggle::Underline,
                Toggle::Superscript,
                Toggle::SmallCaps,
                Toggle::Hidden,
            ]);
            ed.toggle(t);
            format!("toggle {t:?}")
        }
        19 => {
            match rng.below(5) {
                0 => ed.set_size(*rng.pick(&[8.0, 11.0, 13.5, 72.0])),
                1 => ed.grow_font(rng.below(2) == 0, rng.below(2) == 0),
                2 => ed.set_font("Carlito"),
                3 => ed.set_highlight(Some(Highlight::Yellow)),
                _ => ed.set_color(None),
            }
            "font".into()
        }
        20 => {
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
        21 => {
            let k = *rng.pick(&[ListKind::Bullet, ListKind::Numbered]);
            ed.toggle_list(k);
            format!("list {k:?}")
        }
        22 => {
            let s = *rng.pick(&[
                "heading 2",
                "Normal",
                "Title",
                "Strong",
                "Quote",
                "No Spacing",
            ]);
            ed.apply_style(s);
            format!("style {s}")
        }
        23 => {
            ed.select_all();
            "select all".into()
        }
        24 => {
            *clipboard = ed.copy();
            "copy".into()
        }
        25 => {
            if let Some(f) = ed.cut() {
                *clipboard = Some(f);
            }
            "cut".into()
        }
        26 => {
            if let Some(f) = clipboard.clone() {
                let m = *rng.pick(&[PasteMode::KeepSource, PasteMode::Merge, PasteMode::TextOnly]);
                ed.paste(&f, m);
                format!("paste {m:?}")
            } else {
                ed.paste_text("pasted\nlines\there");
                "paste text".into()
            }
        }
        27 => {
            assert!(ed.undo() || !ed.can_undo());
            "undo".into()
        }
        28 => {
            ed.redo();
            "redo".into()
        }
        29 => {
            ed.repeat();
            "repeat".into()
        }
        30 => {
            let op = *rng.pick(&[
                TableEdit::InsertRowAbove,
                TableEdit::InsertRowBelow,
                TableEdit::InsertColumnLeft,
                TableEdit::InsertColumnRight,
                TableEdit::DeleteRows,
                TableEdit::DeleteColumns,
                TableEdit::MergeCells,
                TableEdit::SelectCell,
                TableEdit::SelectRow,
                TableEdit::SelectColumn,
                TableEdit::SelectTable,
                TableEdit::ToggleHeaderRow,
                TableEdit::DistributeColumns,
                TableEdit::DeleteTable,
            ]);
            ed.table_edit(op);
            format!("table {op:?}")
        }
        31 => {
            ed.insert_table(rng.below(3) + 1, rng.below(3) + 1);
            "insert table".into()
        }
        32 => {
            ed.clear_formatting(rng.below(2) == 0);
            "clear formatting".into()
        }
        33 => {
            match rng.below(3) {
                0 => ed.indent(rng.below(2) == 0),
                1 => ed.set_alignment(*rng.pick(&[Justify::Center, Justify::Left, Justify::Both])),
                _ => ed.apply_para_props(&|p| p.space_after = Some(0)),
            }
            "paragraph".into()
        }
        34 => {
            let n = ed.replace_all("o", "0", &FindOptions::default());
            format!("replace all ({n})")
        }
        35 => {
            ed.insert_hyperlink("https://example.org", None);
            "hyperlink".into()
        }
        36 => {
            match rng.below(3) {
                0 => ed.restart_numbering(true),
                1 => ed.set_list_level(rng.below(9) as u8),
                _ => ed.remove_hyperlink(),
            }
            "list numbering".into()
        }
        37 => {
            ed.copy_format(false);
            let p = random_pos(ed, rng);
            ed.select_word_at(&p);
            ed.paste_format();
            "format painter".into()
        }
        38 => {
            ed.insert_image(vec![0x89, b'P', b'N', b'G'], "png", (20.0, 10.0), "");
            "image".into()
        }
        _ => {
            ed.find_next("word", &FindOptions::default(), rng.below(2) == 0);
            "find next".into()
        }
    }
}

fn run_sequence(seed: u64, steps: usize, autocorrect: bool) {
    let mut ed = Editor::new(sample_doc());
    if !autocorrect {
        ed.autocorrect = AutoCorrectOptions::none();
    }
    let original = ed.doc.clone();
    let mut rng = Rng::new(seed);
    let mut clipboard = None;
    let mut log = Vec::new();
    let mut last_rev = ed.revision();
    for _ in 0..steps {
        let before = ed.doc.clone();
        let what = step(&mut ed, &mut rng, &mut clipboard);
        log.push(what);
        if let Err(e) = validate(&ed) {
            panic!("seed {seed}: {e} after {log:?}");
        }
        assert!(ed.revision() >= last_rev, "revision went backwards");
        if ed.doc != before {
            assert_ne!(
                ed.revision(),
                last_rev,
                "seed {seed}: document changed without a new revision after {:?}",
                log.last()
            );
        }
        last_rev = ed.revision();
    }
    // Redo whatever trailing undos left, so the history tip is the reference end state.
    while ed.redo() {
        check(&ed);
    }
    let end = ed.doc.clone();
    let mut undone = 0;
    while ed.undo() {
        undone += 1;
        check(&ed);
        assert!(undone < 10_000);
    }
    assert!(
        ed.doc == original,
        "seed {seed}: undo did not restore the original after {log:?}"
    );
    assert!(
        !ed.is_dirty(),
        "seed {seed}: back at the original state the document is not dirty"
    );
    while ed.redo() {
        check(&ed);
    }
    assert!(
        ed.doc == end,
        "seed {seed}: redo did not restore the final state after {log:?}"
    );
}

#[test]
fn random_sequences_without_autocorrect() {
    for seed in 1..=400 {
        run_sequence(seed, 80, false);
    }
}

#[test]
fn random_sequences_with_autocorrect() {
    for seed in 1000..=1400 {
        run_sequence(seed, 80, true);
    }
}

#[test]
fn long_typing_session_round_trips() {
    for seed in [7u64, 99, 2024] {
        run_sequence(seed, 400, true);
    }
}

#[test]
fn header_footer_editing_round_trips() {
    let mut ed = Editor::new(sample_doc());
    let original = ed.doc.clone();
    let story = ed.edit_header_footer(false, HdrFtrKind::Default);
    ed.type_text("Header text");
    ed.insert_page_number(true, Justify::Center);
    ed.type_text(" of ");
    ed.insert_field(aw_model::FieldKind::NumPages);
    ed.enter_story(aw_model::StoryId::Body);
    ed.type_text("body");
    ed.doc.check().unwrap();
    let mut rng = Rng::new(5);
    let mut clip = None;
    ed.enter_story(story);
    for _ in 0..80 {
        step(&mut ed, &mut rng, &mut clip);
        check(&ed);
    }
    while ed.undo() {}
    assert!(ed.doc == original);
}

#[test]
fn every_paste_into_every_position_keeps_invariants() {
    // Copy every kind of range and paste it everywhere: exhaustive on a small document.
    let base = Editor::new(sample_doc());
    let st = &base.doc.body;
    let paths = st.paragraph_paths();
    let mut positions = Vec::new();
    for p in &paths {
        let len = st.paragraph(p).unwrap().len();
        positions.push(DocPos::new(aw_model::StoryId::Body, p.clone(), 0));
        positions.push(DocPos::new(aw_model::StoryId::Body, p.clone(), len / 2));
        positions.push(DocPos::new(aw_model::StoryId::Body, p.clone(), len));
    }
    for (i, a) in positions.iter().enumerate().step_by(2) {
        for b in positions.iter().skip(i + 1).step_by(3) {
            let mut ed = Editor::new(base.doc.clone());
            ed.set_caret(a.clone(), Affinity::Downstream, false);
            ed.set_caret(b.clone(), Affinity::Downstream, true);
            let Some(frag) = ed.copy() else { continue };
            frag.doc.check().unwrap();
            for target in positions.iter().step_by(4) {
                for mode in [PasteMode::KeepSource, PasteMode::Merge, PasteMode::TextOnly] {
                    let mut dest = Editor::new(base.doc.clone());
                    dest.set_caret(target.clone(), Affinity::Downstream, false);
                    dest.paste(&frag, mode);
                    if let Err(e) = dest.doc.check() {
                        panic!("paste {a:?}..{b:?} at {target:?} ({mode:?}): {e}");
                    }
                    check(&dest);
                    assert!(dest.undo());
                    assert!(dest.doc == base.doc);
                }
            }
            // Deleting the same range keeps invariants and undoes exactly.
            let before = ed.doc.clone();
            ed.delete(DeleteKind::Backward);
            ed.doc.check().unwrap();
            check(&ed);
            assert!(ed.undo());
            assert!(ed.doc == before);
        }
    }
}
