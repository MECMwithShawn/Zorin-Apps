//! Builders for tests in this crate and in the crates that depend on it.
//!
//! Everything starts from [`new_blank_document`] (Letter), so styles, theme and settings
//! are Word 365's. The helpers panic with a clear message when given an index that does
//! not exist, which is what a test wants.
//!
//! ```
//! use aw_model::testing::*;
//!
//! let doc = doc_with_paragraphs(&["Title text", "Body"]);
//! let doc = styled(doc, 0, "Title");
//! let doc = with_list(doc, ListKind::Numbered, &[(1, 0)]);
//! assert_eq!(list_labels(&doc), vec![None, Some("1.".to_owned())]);
//! ```

use std::sync::Arc;

use crate::doc::{Block, Cell, Document, Paragraph, Row, Story, Table};
use crate::numbering::ListCounters;
use crate::pos::{BlockPath, StoryId};
use crate::props::{NumRef, ParaProps, RunProps, TableProps};
use crate::template::{Paper, add_bullet_list, add_numbered_list, new_blank_document};
use crate::units::Twips;

/// Which of Word's default lists [`with_list`] applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    /// The Bullets button list (•, o, ▪).
    Bullet,
    /// The Numbering button list (1., a., i.).
    Numbered,
}

/// A paragraph with no style (Normal) and one plain span holding `text`.
pub fn para(text: &str) -> Paragraph {
    Paragraph::with_text(ParaProps::default(), text, RunProps::default())
}

/// A paragraph with one span per `(text, props)` pair (empty texts are skipped).
pub fn para_with_runs(runs: &[(&str, RunProps)]) -> Paragraph {
    let mut p = Paragraph::new(ParaProps::default());
    for (text, props) in runs {
        if !text.is_empty() {
            p.text.push_str(text);
            p.spans
                .push(crate::doc::Span::new(text.len() as u32, props.clone()));
        }
    }
    p.normalize();
    p
}

/// Run properties with only bold set.
pub fn bold() -> RunProps {
    RunProps {
        bold: Some(true),
        ..RunProps::default()
    }
}

/// Run properties with only italic set.
pub fn italic() -> RunProps {
    RunProps {
        italic: Some(true),
        ..RunProps::default()
    }
}

/// Run properties with only a character style set.
pub fn char_style(id: &str) -> RunProps {
    RunProps {
        style: Some(id.to_owned()),
        ..RunProps::default()
    }
}

/// A blank Word 365 document (Letter) whose body is one Normal paragraph per text.
/// An empty slice gives the template's single empty paragraph.
pub fn doc_with_paragraphs(texts: &[&str]) -> Document {
    if texts.is_empty() {
        return new_blank_document(Paper::Letter);
    }
    doc_with_blocks(texts.iter().map(|t| Block::Paragraph(para(t))).collect())
}

/// A blank Word 365 document (Letter) whose body is `blocks` (an empty paragraph is used
/// when `blocks` is empty, so the document stays valid).
pub fn doc_with_blocks(blocks: Vec<Block>) -> Document {
    let mut doc = new_blank_document(Paper::Letter);
    if !blocks.is_empty() {
        doc.body = Story::from_blocks(blocks);
    }
    doc
}

/// A cell holding the given blocks (an empty paragraph is appended when the last block
/// is not a paragraph, as Word requires).
pub fn cell(mut blocks: Vec<Block>) -> Cell {
    if !matches!(blocks.last(), Some(Block::Paragraph(_))) {
        blocks.push(Block::Paragraph(Paragraph::default()));
    }
    Cell {
        props: Default::default(),
        blocks,
    }
}

/// A Table Grid table from rows of cells; the grid splits Letter's text width less
/// 10 twips (9350) evenly with the remainder going to the last columns, as Insert Table
/// does (research/GAPS.md A10: 2 columns 4675 + 4675, 3 columns 3116/3117/3117).
pub fn table(rows: Vec<Vec<Cell>>) -> Table {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0).max(1);
    Table {
        props: TableProps {
            style: Some("TableGrid".into()),
            ..TableProps::default()
        },
        grid: even_grid(9360 - 10, cols),
        rows: rows
            .into_iter()
            .map(|cells| Row {
                props: Default::default(),
                cells,
                extra: Vec::new(),
                attrs: Vec::new(),
            })
            .collect(),
    }
}

/// `total` twips (negative counts as 0) split into `cols` columns (at least one), the
/// remainder spread over the last columns.
pub fn even_grid(total: Twips, cols: usize) -> Vec<Twips> {
    let n = Twips::try_from(cols.max(1)).unwrap_or(Twips::MAX);
    let total = total.max(0);
    let (base, extra) = (total / n, total % n);
    (0..n).map(|i| base + Twips::from(i >= n - extra)).collect()
}

/// A Table Grid table block where each string becomes a cell with one paragraph.
pub fn text_table(rows: &[&[&str]]) -> Block {
    Block::Table(table(
        rows.iter()
            .map(|r| {
                r.iter()
                    .map(|t| cell(vec![Block::Paragraph(para(t))]))
                    .collect()
            })
            .collect(),
    ))
}

/// The top-level body paragraph `idx`.
///
/// # Panics
/// When block `idx` does not exist or is not a paragraph.
pub fn body_paragraph(doc: &Document, idx: usize) -> &Paragraph {
    doc.body
        .paragraph(&BlockPath::top(idx))
        .unwrap_or_else(|| panic!("body block {idx} is not a paragraph"))
}

/// Mutable top-level body paragraph `idx` (copy-on-write).
///
/// # Panics
/// When block `idx` does not exist or is not a paragraph.
pub fn body_paragraph_mut(doc: &mut Document, idx: usize) -> &mut Paragraph {
    doc.body
        .paragraph_mut(&BlockPath::top(idx))
        .unwrap_or_else(|| panic!("body block {idx} is not a paragraph"))
}

/// Apply the style named `style_name` (built-ins are added on first use) to top-level
/// body paragraph `idx`; returns the style id.
///
/// # Panics
/// When block `idx` is not a paragraph.
pub fn apply_style(doc: &mut Document, idx: usize, style_name: &str) -> String {
    let id = doc.ensure_builtin_style(style_name);
    body_paragraph_mut(doc, idx).props.style = Some(id.clone());
    id
}

/// By-value form of [`apply_style`] for chaining builders.
pub fn styled(mut doc: Document, idx: usize, style_name: &str) -> Document {
    apply_style(&mut doc, idx, style_name);
    doc
}

/// Make the given top-level body paragraphs `(index, ilvl)` items of one new list of
/// `kind`, the way Word's Bullets/Numbering buttons do (List Paragraph + `numPr`).
pub fn with_list(mut doc: Document, kind: ListKind, items: &[(usize, u8)]) -> Document {
    let numbering = Arc::make_mut(&mut doc.numbering);
    let num_id = match kind {
        ListKind::Bullet => add_bullet_list(numbering),
        ListKind::Numbered => add_numbered_list(numbering),
    };
    let style = doc.ensure_builtin_style("List Paragraph");
    for &(idx, ilvl) in items {
        let p = body_paragraph_mut(&mut doc, idx);
        p.props.style = Some(style.clone());
        p.props.numbering = Some(NumRef { num_id, ilvl });
    }
    doc
}

/// List label text of every body paragraph in document order (descending into tables),
/// `None` for paragraphs that are not numbered.
pub fn list_labels(doc: &Document) -> Vec<Option<String>> {
    story_list_labels(doc, StoryId::Body)
}

/// [`list_labels`] for any story.
pub fn story_list_labels(doc: &Document, story: StoryId) -> Vec<Option<String>> {
    let Some(s) = doc.story(story) else {
        return Vec::new();
    };
    let mut counters = ListCounters::new();
    s.paragraph_paths()
        .iter()
        .map(|path| {
            let p = s.paragraph(path)?;
            let table_style = path
                .table_path()
                .and_then(|tp| s.block(&tp)?.as_table()?.props.style.clone());
            let r = doc.resolve_para(&p.props, table_style.as_deref());
            let n = r.numbering?;
            counters
                .next_label(&doc.numbering, n.num_id, n.ilvl)
                .map(|l| l.text)
        })
        .collect()
}
