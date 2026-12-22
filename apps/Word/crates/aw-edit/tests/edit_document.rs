//! `Editor::edit_document`: app-defined property edits as one undo record.

use std::sync::Arc;

use aw_edit::Editor;
use aw_model::testing::doc_with_paragraphs;
use aw_model::{BlockPath, DocPos, Selection, StoryId};

#[test]
fn edit_document_is_one_undoable_record() {
    let mut ed = Editor::new(doc_with_paragraphs(&["one", "two"]));
    let rev = ed.revision();
    assert!(!ed.is_dirty());
    ed.edit_document("Different Odd & Even Pages", &mut |doc, _sel| {
        Arc::make_mut(&mut doc.settings).even_and_odd_headers = true;
    });
    assert!(ed.doc.settings.even_and_odd_headers);
    assert_ne!(ed.revision(), rev);
    assert!(ed.is_dirty());
    assert_eq!(
        ed.undo_label().as_deref(),
        Some("Undo Different Odd & Even Pages")
    );
    assert!(ed.undo());
    assert!(!ed.doc.settings.even_and_odd_headers);
    assert!(!ed.is_dirty());
    assert!(ed.redo());
    assert!(ed.doc.settings.even_and_odd_headers);
}

#[test]
fn edit_document_without_change_records_nothing() {
    let mut ed = Editor::new(doc_with_paragraphs(&["one"]));
    let rev = ed.revision();
    ed.edit_document("Nothing", &mut |_doc, _sel| {});
    assert_eq!(ed.revision(), rev);
    assert!(!ed.can_undo());
}

#[test]
fn edit_document_clamps_a_bad_selection() {
    let mut ed = Editor::new(doc_with_paragraphs(&["one"]));
    ed.edit_document("Move", &mut |_doc, sel| {
        *sel = Selection::caret(DocPos::new(StoryId::Body, BlockPath(vec![42, 7]), 999));
    });
    let p = &ed.sel.focus;
    assert_eq!(p.path, BlockPath::top(0));
    assert!(p.offset <= 3);
}
