//! Timings on a large document (cargo test --release -p aw-edit --test perf --
//! --ignored --nocapture). Not run by default; the numbers are printed, and the bounds
//! are loose enough to catch only quadratic behaviour.

mod common;

use std::time::{Duration, Instant};

use aw_edit::{CaseChange, DeleteKind, Editor, FindOptions, Move, Toggle};
use aw_model::testing::*;
use aw_model::{Affinity, Block, RunProps};
use common::*;

/// About 200 pages: 5000 paragraphs of mixed runs, a table every 100 paragraphs.
fn big_document() -> aw_model::Document {
    let mut blocks = Vec::new();
    for i in 0..5000 {
        if i % 100 == 99 {
            blocks.push(text_table(&[&["a", "b", "c"], &["d", "e", "f"]]));
        }
        blocks.push(Block::Paragraph(para_with_runs(&[
            ("The quick brown fox ", RunProps::default()),
            ("jumps over ", bold()),
            ("the lazy dog. ", italic()),
            ("Again and again and again.", RunProps::default()),
        ])));
    }
    doc_with_blocks(blocks)
}

fn time<R>(what: &str, limit: Duration, f: impl FnOnce() -> R) -> R {
    let t = Instant::now();
    let r = f();
    let d = t.elapsed();
    eprintln!("{what}: {d:?}");
    assert!(d < limit, "{what} took {d:?}");
    r
}

#[test]
#[ignore = "timing; run in release"]
fn large_document_commands_scale() {
    let mut ed = time("open", Duration::from_secs(2), || {
        Editor::new(big_document())
    });
    let l = no_layout();
    ed.move_caret(Move::DocEnd, false, &l);
    time("type 500 characters", Duration::from_secs(5), || {
        for _ in 0..100 {
            ed.type_text("word ");
        }
    });
    time("500 backspaces", Duration::from_secs(5), || {
        for _ in 0..500 {
            ed.delete(DeleteKind::Backward);
        }
    });
    ed.set_caret(at(2500, 3), Affinity::Downstream, false);
    time("type in the middle", Duration::from_secs(5), || {
        for _ in 0..100 {
            ed.type_text("x");
        }
    });
    ed.select_all();
    time(
        "selection format of everything",
        Duration::from_secs(2),
        || ed.selection_format(),
    );
    time("counts of everything", Duration::from_secs(2), || {
        ed.counts(None, true)
    });
    time("bold everything", Duration::from_secs(5), || {
        ed.toggle(Toggle::Bold)
    });
    time("change case of everything", Duration::from_secs(5), || {
        ed.change_case(CaseChange::Title)
    });
    let frag = time("copy everything", Duration::from_secs(5), || ed.copy()).unwrap();
    ed.set_caret(at(2500, 3), Affinity::Downstream, false);
    time(
        "paste everything in the middle",
        Duration::from_secs(5),
        || ed.paste(&frag, aw_edit::PasteMode::KeepSource),
    );
    time("plain text of the fragment", Duration::from_secs(5), || {
        aw_edit::Fragment::from_plain_text(&frag.plain_text)
    });
    ed.select_all();
    time(
        "section props of everything",
        Duration::from_secs(2),
        || ed.apply_section_props(&|s| s.margin_left = 1000),
    );
    time("replace all", Duration::from_secs(5), || {
        ed.replace_all("fox", "cat", &FindOptions::default())
    });
    time("undo all", Duration::from_secs(5), || while ed.undo() {});
    // A single huge paragraph.
    let text = "word ".repeat(40_000);
    let mut ed = Editor::new(doc_with_paragraphs(&[&text]));
    ed.select_all();
    time(
        "title case of a 200k paragraph",
        Duration::from_secs(5),
        || ed.change_case(CaseChange::Title),
    );
    ed.move_caret(Move::DocEnd, false, &l);
    time(
        "type at the end of a 200k paragraph",
        Duration::from_secs(5),
        || {
            for _ in 0..50 {
                ed.type_text("ab ");
            }
        },
    );
}
