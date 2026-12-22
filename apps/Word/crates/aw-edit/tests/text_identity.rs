//! What a document keeps of the plain-text file it came from goes with its characters:
//! the bytes a U+FFFD stands for ([`aw_model::RawBytes`]) and each paragraph's own line
//! end ([`aw_model::Paragraph::line_end`]). Edits carry them (cut, copy and paste, also
//! through the clipboard's .docx form, splitting and joining paragraphs, Undo and Redo,
//! formatting) and never hand them to other text (typing, pasted text, Format Painter).

use std::sync::Arc;

use aw_edit::{
    AutoCorrectOptions, BreakKind, CaseChange, DeleteKind, Editor, FindOptions, Fragment,
    PasteMode, Toggle,
};
use aw_model::{Block, DocPos, Document, Paragraph, RawBytes, RawEncoding, Selection, TextLineEnd};

fn raw(id: u64, b: u8) -> Arc<RawBytes> {
    Arc::new(RawBytes {
        id,
        bytes: vec![b],
        encoding: RawEncoding::Utf8,
    })
}

/// Paragraphs of text where each U+FFFD stands for the byte 0xE0 + its index, each
/// with its own line end (CRLF, LF, CR in turn).
fn editor(lines: &[&str]) -> Editor {
    let mut doc: Document = aw_model::testing::doc_with_paragraphs(lines);
    let mut k = 0u64;
    let ends = [TextLineEnd::CrLf, TextLineEnd::Lf, TextLineEnd::Cr];
    for (i, b) in doc.body.blocks.iter_mut().enumerate() {
        if let Block::Paragraph(p) = Arc::make_mut(b) {
            p.line_end = Some(ends[i % 3]);
            let at: Vec<u32> = p
                .text
                .match_indices('\u{FFFD}')
                .map(|(o, _)| o as u32)
                .collect();
            for o in at {
                assert!(p.set_raw(o, raw(k, 0xE0 + k as u8)));
                k += 1;
            }
        }
    }
    let mut ed = Editor::new(doc);
    ed.autocorrect = AutoCorrectOptions::none();
    ed.options.smart_cut_paste = false;
    ed
}

fn para(ed: &Editor, i: usize) -> &Paragraph {
    ed.doc.body.blocks[i].as_paragraph().unwrap()
}

/// Each paragraph: its text with each U+FFFD written as `<byte>` when it has bytes, and
/// its line end.
fn lines(ed: &Editor) -> Vec<(String, Option<TextLineEnd>)> {
    (0..ed.doc.body.blocks.len())
        .map(|i| {
            let p = para(ed, i);
            assert!(p.check().is_ok(), "{:?}", p.check());
            let mut s = String::new();
            for (r, span) in p.spans_with_ranges() {
                let t = &p.text[r.start as usize..r.end as usize];
                match &span.raw {
                    Some(b) => s.push_str(&format!("<{:02X}>", b.bytes[0])),
                    None => s.push_str(t),
                }
            }
            (s, p.line_end)
        })
        .collect()
}

fn caret(ed: &mut Editor, i: usize, off: u32) {
    ed.sel = Selection::caret(DocPos::body(i, off));
}

fn select(ed: &mut Editor, a: (usize, u32), b: (usize, u32)) {
    ed.sel = Selection {
        anchor: DocPos::body(a.0, a.1),
        ..Selection::caret(DocPos::body(b.0, b.1))
    };
}

/// A copy as the system clipboard carries it (its .docx form), read back.
fn through_clipboard(f: Fragment) -> Fragment {
    Fragment::from_docx_bytes(&f.to_docx_bytes().unwrap()).unwrap()
}

#[test]
fn typing_next_to_a_raw_character_does_not_take_its_bytes() {
    let mut ed = editor(&["a\u{FFFD}b"]);
    caret(&mut ed, 0, 4);
    ed.type_text("x");
    caret(&mut ed, 0, 1);
    ed.type_text("y\u{FFFD}");
    assert_eq!(lines(&ed)[0].0, "ay\u{FFFD}<E0>xb");
    // Pasted text (from another program) is new text too.
    caret(&mut ed, 0, 0);
    ed.paste_text("\u{FFFD}");
    assert_eq!(lines(&ed)[0].0, "\u{FFFD}ay\u{FFFD}<E0>xb");
}

#[test]
fn formatting_keeps_the_bytes_and_never_moves_them() {
    let mut ed = editor(&["a\u{FFFD}b \u{FFFD}"]);
    select(&mut ed, (0, 0), (0, 5));
    ed.toggle(Toggle::Bold);
    ed.clear_formatting(true);
    ed.change_case(CaseChange::Upper);
    assert_eq!(lines(&ed)[0].0, "A<E0>B <E1>");
    // Format Painter from one U+FFFD onto the other: formatting only.
    select(&mut ed, (0, 1), (0, 4));
    ed.toggle(Toggle::Italic);
    ed.copy_format(false);
    select(&mut ed, (0, 6), (0, 9));
    ed.paste_format();
    assert_eq!(lines(&ed)[0].0, "A<E0>B <E1>");
}

#[test]
fn cut_copy_paste_undo_and_redo_carry_the_bytes() {
    let mut ed = editor(&["one \u{FFFD}", "two \u{FFFD}", "three"]);
    let start = lines(&ed);
    // Cut line 1 (with its line end) and paste it before line 0, through the clipboard.
    select(&mut ed, (1, 0), (2, 0));
    let frag = through_clipboard(ed.cut().unwrap());
    caret(&mut ed, 0, 0);
    ed.paste(&frag, PasteMode::KeepSource);
    assert_eq!(
        lines(&ed),
        vec![
            ("two <E1>".to_owned(), Some(TextLineEnd::Lf)),
            ("one <E0>".to_owned(), Some(TextLineEnd::CrLf)),
            ("three".to_owned(), Some(TextLineEnd::Cr)),
        ]
    );
    // A copy pasted elsewhere is that character too.
    select(&mut ed, (1, 4), (1, 7));
    let frag = through_clipboard(ed.copy().unwrap());
    caret(&mut ed, 2, 5);
    ed.paste(&frag, PasteMode::KeepSource);
    caret(&mut ed, 2, 0);
    ed.paste(&frag, PasteMode::Merge);
    caret(&mut ed, 2, 0);
    ed.paste(&frag, PasteMode::TextOnly);
    assert_eq!(lines(&ed)[2].0, "<E0><E0>three<E0>");
    // Undo puts everything back, Redo does it again.
    let done = lines(&ed);
    while ed.undo() {}
    assert_eq!(lines(&ed), start);
    while ed.redo() {}
    assert_eq!(lines(&ed), done);
}

#[test]
fn split_and_joined_paragraphs_keep_their_line_ends() {
    // Enter (in the middle, at the end, at the start): both paragraphs end as the one
    // they were made from.
    let mut ed = editor(&["ab\u{FFFD}cd", "ef", "gh"]);
    caret(&mut ed, 0, 2);
    ed.insert_break(BreakKind::Paragraph);
    caret(&mut ed, 2, 2);
    ed.insert_break(BreakKind::Paragraph);
    caret(&mut ed, 4, 0);
    ed.insert_break(BreakKind::Paragraph);
    let crlf = Some(TextLineEnd::CrLf);
    let lf = Some(TextLineEnd::Lf);
    let cr = Some(TextLineEnd::Cr);
    assert_eq!(
        lines(&ed),
        vec![
            ("ab".to_owned(), crlf),
            ("<E0>cd".to_owned(), crlf),
            ("ef".to_owned(), lf),
            (String::new(), lf),
            (String::new(), cr),
            ("gh".to_owned(), cr),
        ]
    );
    // Joining keeps the line end that ended the second paragraph's text (Delete at the
    // end of the first, Backspace at the start of the second, a range over several).
    let mut ed = editor(&["a\u{FFFD}", "b", "c", "d", "e"]);
    caret(&mut ed, 0, 4);
    ed.delete(DeleteKind::Forward);
    caret(&mut ed, 1, 0);
    ed.delete(DeleteKind::Backward);
    assert_eq!(lines(&ed)[0], ("a<E0>bc".to_owned(), cr));
    // Now "a<E0>bc" (CR), "d" (CRLF), "e" (LF): from after "a" to after "e".
    select(&mut ed, (0, 1), (2, 1));
    ed.delete(DeleteKind::Forward);
    assert_eq!(lines(&ed), vec![("a".to_owned(), lf)]);
}

#[test]
fn replace_all_keeps_the_bytes_of_what_it_does_not_change() {
    let mut ed = editor(&["1,Jos\u{FFFD},M\u{FFFD}laga"]);
    caret(&mut ed, 0, 0);
    let opts = FindOptions::default();
    assert_eq!(ed.replace_all(",", ";", &opts), 2);
    assert_eq!(lines(&ed)[0].0, "1;Jos<E0>;M<E1>laga");
    // A replacement that keeps the U+FFFD it found (^&) keeps that very character.
    caret(&mut ed, 0, 0);
    assert_eq!(ed.replace_all("Jos\u{FFFD}", "^&e", &opts), 1);
    assert_eq!(lines(&ed)[0].0, "1;Jos<E0>e;M<E1>laga");
    // Replacing the U+FFFD itself drops its bytes: it is another character now.
    caret(&mut ed, 0, 0);
    assert_eq!(ed.replace_all("M\u{FFFD}", "Ma", &opts), 1);
    assert_eq!(lines(&ed)[0].0, "1;Jos<E0>e;Malaga");
}

#[test]
fn the_plain_text_says_which_characters_have_bytes() {
    let ed = editor(&["a\u{FFFD}", "typed \u{FFFD}"]);
    let m = aw_edit::document_plain_text_marked(&ed.doc, &Default::default());
    assert_eq!(m.text, "a\u{FFFD}\ntyped \u{FFFD}\n");
    assert_eq!(m.raw.len(), 2);
    assert_eq!(m.raw[0].as_ref().unwrap().bytes, [0xE0]);
    assert_eq!(m.raw[1].as_ref().unwrap().bytes, [0xE1]);
    assert_eq!(m.ends, [Some(TextLineEnd::CrLf), Some(TextLineEnd::Lf)]);
    assert_eq!(
        aw_edit::document_plain_text(&ed.doc, &Default::default()),
        m.text
    );
}

/// Replace All with these options.
fn replace_all(ed: &mut Editor, what: &str, with: &str, wildcards: bool) -> usize {
    caret(ed, 0, 0);
    let opts = FindOptions {
        use_wildcards: wildcards,
        match_case: true,
        ..FindOptions::default()
    };
    ed.replace_all(what, with, &opts)
}

#[test]
fn wildcard_groups_take_their_own_bytes_wherever_they_go() {
    // Swapped groups: each U+FFFD goes with its group, not by where it was.
    let mut ed = editor(&["[\u{FFFD}-\u{FFFD}]"]);
    assert_eq!(replace_all(&mut ed, "(?)-(?)", "\\2-\\1", true), 1);
    assert_eq!(lines(&ed)[0].0, "[<E1>-<E0>]");
    // Fields of CSV rows swapped (the round-1 repro): every byte with its field.
    let mut ed = editor(&["Jos\u{FFFD};M\u{FFFD}laga", "\u{FFFD}a;\u{FFFD}b"]);
    assert_eq!(replace_all(&mut ed, "([!;]@);([!;]@)", "\\2;\\1", true), 2);
    assert_eq!(lines(&ed)[0].0, "M<E1>laga;Jos<E0>");
    assert_eq!(lines(&ed)[1].0, "<E3>b;<E2>a");
    // A swap around a letter that stays: no byte stays at its old position.
    let mut ed = editor(&["x\u{FFFD}y\u{FFFD}z"]);
    assert_eq!(
        replace_all(&mut ed, "(\u{FFFD})y(\u{FFFD})", "\\2y\\1", true),
        1
    );
    assert_eq!(lines(&ed)[0].0, "x<E1>y<E0>z");
    // Undo puts every byte back where it was; Redo again.
    assert!(ed.undo());
    assert_eq!(lines(&ed)[0].0, "x<E0>y<E1>z");
    assert!(ed.redo());
    assert_eq!(lines(&ed)[0].0, "x<E1>y<E0>z");
    // A group used twice is that character twice (as a copy and paste of it).
    let mut ed = editor(&["a\u{FFFD}b"]);
    assert_eq!(replace_all(&mut ed, "(\u{FFFD})", "\\1\\1", true), 1);
    assert_eq!(lines(&ed)[0].0, "a<E0><E0>b");
    // A U+FFFD typed into the replacement has none, a dropped group none either.
    let mut ed = editor(&["a\u{FFFD}b"]);
    assert_eq!(replace_all(&mut ed, "a(\u{FFFD})b", "\u{FFFD}", true), 1);
    assert_eq!(lines(&ed)[0].0, "\u{FFFD}");
}

#[test]
fn the_found_text_keeps_its_bytes_however_often_it_is_used() {
    // ^&^& is the match twice.
    let mut ed = editor(&["a\u{FFFD}b"]);
    assert_eq!(replace_all(&mut ed, "\u{FFFD}", "^&^&", false), 1);
    assert_eq!(lines(&ed)[0].0, "a<E0><E0>b");
    // ^& before a new paragraph (^p): the byte stays with its character, in the first
    // of the two paragraphs.
    let mut ed = editor(&["x\u{FFFD},y"]);
    assert_eq!(replace_all(&mut ed, "\u{FFFD},", "^&^p", false), 1);
    assert_eq!(lines(&ed)[0].0, "x<E0>,");
    assert_eq!(lines(&ed)[1].0, "y");
    // A replacement the same as the match is still a replacement: the U+FFFDs it copies
    // keep their bytes, a typed one has none.
    let mut ed = editor(&["\u{FFFD}\u{FFFD}"]);
    assert_eq!(
        replace_all(&mut ed, "\u{FFFD}\u{FFFD}", "\u{FFFD}^&", false),
        1
    );
    assert_eq!(lines(&ed)[0].0, "\u{FFFD}<E0><E1>");
}

#[test]
fn keep_text_only_moves_whole_lines_with_their_own_line_ends() {
    // CRLF, LF, CR, CRLF, LF in turn.
    let mut ed = editor(&["one", "two", "three \u{FFFD}", "four", "five"]);
    select(&mut ed, (2, 0), (3, 0));
    let frag = through_clipboard(ed.cut().unwrap());
    caret(&mut ed, 0, 0);
    ed.paste(&frag, PasteMode::TextOnly);
    let l = lines(&ed);
    assert_eq!(l[0], ("three <E0>".to_owned(), Some(TextLineEnd::Cr)));
    assert_eq!(l[1], ("one".to_owned(), Some(TextLineEnd::CrLf)));
    assert_eq!(l[2], ("two".to_owned(), Some(TextLineEnd::Lf)));
    // Part of a line pasted into another: that line keeps its own end.
    select(&mut ed, (0, 0), (0, 5));
    let frag = through_clipboard(ed.copy().unwrap());
    caret(&mut ed, 2, 1);
    ed.paste(&frag, PasteMode::TextOnly);
    assert_eq!(
        lines(&ed)[2],
        ("tthreewo".to_owned(), Some(TextLineEnd::Lf))
    );
    // Text from outside has no line ends of its own: a new line ends as the line it
    // was split from.
    caret(&mut ed, 1, 0);
    ed.paste_text("new\n");
    assert_eq!(lines(&ed)[1], ("new".to_owned(), Some(TextLineEnd::CrLf)));
}

#[test]
fn pasting_a_long_line_of_raw_characters_takes_linear_time() {
    let n = 20_000usize;
    let line = "\u{FFFD}".repeat(n);
    let mut ed = editor(&["", "end"]);
    if let Some(Block::Paragraph(p)) = ed.doc.body.blocks.get_mut(0).map(Arc::make_mut) {
        *p = aw_model::Paragraph::with_text(p.props.clone(), &line, Default::default());
        let set = (0..n)
            .map(|k| ((k * 3) as u32, raw(k as u64, 0xFF)))
            .collect();
        assert_eq!(p.set_raws(set), n);
    }
    select(&mut ed, (0, 0), (1, 0));
    let frag = ed.copy().unwrap();
    caret(&mut ed, 1, 3);
    let t = std::time::Instant::now();
    ed.paste(&frag, PasteMode::TextOnly);
    let took = t.elapsed();
    assert!(took < std::time::Duration::from_secs(5), "{took:?}");
    let p = para(&ed, 1);
    assert_eq!(p.raw_chars().count(), n);
    assert!(p.check().is_ok());
}
