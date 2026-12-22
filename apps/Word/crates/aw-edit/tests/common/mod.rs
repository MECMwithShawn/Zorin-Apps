//! Shared helpers for aw-edit's integration tests.
//!
//! Documents are written as paragraph strings where `|` marks the caret and `[` / `]`
//! the anchor and focus of a selection (they may sit in different paragraphs).

#![allow(dead_code)]

use aw_edit::{AutoCorrectOptions, Editor};
use aw_layout::LayoutDoc;
use aw_model::testing::doc_with_paragraphs;
use aw_model::{Block, BlockPath, DocPos, Document, Paragraph, RunProps, Selection, StoryId};

/// A marker position: (paragraph index, byte offset).
pub type Mark = Option<(usize, u32)>;

/// Strip the markers from paragraph texts, returning the clean texts and the positions
/// of `|`, `[` and `]`.
pub fn parse(paras: &[&str]) -> (Vec<String>, Mark, Mark, Mark) {
    let mut out = Vec::new();
    let (mut caret, mut open, mut close) = (None, None, None);
    for (i, p) in paras.iter().enumerate() {
        let mut s = String::new();
        for c in p.chars() {
            match c {
                '|' => caret = Some((i, s.len() as u32)),
                '[' => open = Some((i, s.len() as u32)),
                ']' => close = Some((i, s.len() as u32)),
                c => s.push(c),
            }
        }
        out.push(s);
    }
    (out, caret, open, close)
}

/// Set the selection of an editor from parsed marker positions.
pub fn select_markers(
    ed: &mut Editor,
    caret: Option<(usize, u32)>,
    open: Option<(usize, u32)>,
    close: Option<(usize, u32)>,
) {
    if let (Some(a), Some(b)) = (open, close) {
        ed.sel = Selection {
            anchor: DocPos::body(a.0, a.1),
            focus: DocPos::body(b.0, b.1),
            affinity: Default::default(),
            cells: None,
        };
    } else if let Some(c) = caret {
        ed.sel = Selection::caret(DocPos::body(c.0, c.1));
    }
}

/// An editor over Normal paragraphs with the caret/selection markers applied.
/// AutoCorrect is on (Word's defaults).
pub fn editor(paras: &[&str]) -> Editor {
    let (texts, caret, open, close) = parse(paras);
    let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
    let mut ed = Editor::new(doc_with_paragraphs(&refs));
    select_markers(&mut ed, caret, open, close);
    ed
}

/// Like [`editor`] with every AutoCorrect/AutoFormat rule off.
pub fn plain_editor(paras: &[&str]) -> Editor {
    let mut ed = editor(paras);
    ed.autocorrect = AutoCorrectOptions::none();
    ed
}

/// An editor over an existing document with the markers' selection.
pub fn editor_for(doc: Document, caret: (usize, u32)) -> Editor {
    let mut ed = Editor::new(doc);
    ed.sel = Selection::caret(DocPos::body(caret.0, caret.1));
    ed
}

/// Top-level body paragraph texts (tables show as "<table>").
pub fn texts(ed: &Editor) -> Vec<String> {
    ed.doc
        .body
        .blocks
        .iter()
        .map(|b| match &**b {
            Block::Paragraph(p) => p.text.clone(),
            Block::Table(_) => "<table>".to_owned(),
            Block::Opaque(_) => "<opaque>".to_owned(),
        })
        .collect()
}

/// The body paragraph at top-level index `i`.
pub fn bpara(ed: &Editor, i: usize) -> &Paragraph {
    ed.doc
        .body
        .paragraph(&BlockPath::top(i))
        .unwrap_or_else(|| panic!("block {i} is not a paragraph"))
}

/// (top-level block, offset) of the caret focus.
pub fn caret(ed: &Editor) -> (usize, u32) {
    (ed.sel.focus.path.top_index(), ed.sel.focus.offset)
}

/// Effective run properties of the character starting at `offset` of body paragraph `i`.
pub fn run_at(ed: &Editor, i: usize, offset: u32) -> RunProps {
    let p = bpara(ed, i);
    let idx = p.span_index_at(offset).expect("paragraph has spans");
    (*p.spans[idx].props).clone()
}

/// Resolved formatting of the character at `offset` of body paragraph `i`.
pub fn resolved_at(ed: &Editor, i: usize, offset: u32) -> aw_model::ResolvedRun {
    let p = bpara(ed, i);
    ed.doc
        .resolve_run(p.props.style.as_deref(), &run_at(ed, i, offset), None)
}

/// Every model invariant and a valid selection, as a `Result`.
pub fn validate(ed: &Editor) -> Result<(), String> {
    ed.doc
        .check()
        .map_err(|e| format!("model invariant broken: {e}"))?;
    for pos in [&ed.sel.anchor, &ed.sel.focus] {
        let p = ed
            .doc
            .paragraph(pos.story, &pos.path)
            .ok_or_else(|| format!("selection end {pos:?} is not a paragraph"))?;
        if pos.offset > p.len() || !p.text.is_char_boundary(pos.offset as usize) {
            return Err(format!("selection end {pos:?} is not a valid offset"));
        }
    }
    if ed.sel.anchor.story != ed.sel.focus.story {
        return Err("selection spans two stories".into());
    }
    Ok(())
}

/// Assert every model invariant and that the selection is valid.
#[track_caller]
pub fn check(ed: &Editor) {
    if let Err(e) = validate(ed) {
        panic!("{e}");
    }
}

/// An empty layout (headless: visual moves fall back to paragraphs).
pub fn no_layout() -> LayoutDoc {
    LayoutDoc::default()
}

/// The paragraph style name of body paragraph `i` ("Normal" when unset).
pub fn style_name(ed: &Editor, i: usize) -> String {
    match &bpara(ed, i).props.style {
        Some(id) => ed.doc.paragraph_style_name(id),
        None => "Normal".to_owned(),
    }
}

/// A position in the body.
pub fn at(block: usize, offset: u32) -> DocPos {
    DocPos::body(block, offset)
}

/// The body story id.
pub const BODY: StoryId = StoryId::Body;
