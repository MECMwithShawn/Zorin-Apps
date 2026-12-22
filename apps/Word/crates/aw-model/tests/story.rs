//! Story / BlockPath navigation, including nested tables and malformed paths.

use std::sync::Arc;

use aw_model::testing::{cell, doc_with_blocks, para, table};
use aw_model::*;

fn p(text: &str) -> Block {
    Block::Paragraph(para(text))
}

/// body:
///   0  "intro"
///   1  table
///        row 0: cell 0 = ["r0c0", nested table [["n00", "n01"], ["n10", "n11"]], "after nested"]
///               cell 1 = ["r0c1"]
///        row 1: cell 0 = ["r1c0a", "r1c0b"], cell 1 = ["r1c1"]
///   2  "outro"
fn nested_doc() -> Document {
    let nested = table(vec![
        vec![cell(vec![p("n00")]), cell(vec![p("n01")])],
        vec![cell(vec![p("n10")]), cell(vec![p("n11")])],
    ]);
    let outer = table(vec![
        vec![
            cell(vec![p("r0c0"), Block::Table(nested), p("after nested")]),
            cell(vec![p("r0c1")]),
        ],
        vec![cell(vec![p("r1c0a"), p("r1c0b")]), cell(vec![p("r1c1")])],
    ]);
    doc_with_blocks(vec![p("intro"), Block::Table(outer), p("outro")])
}

fn text_at(story: &Story, path: &[u32]) -> Option<String> {
    story
        .paragraph(&BlockPath(path.to_vec()))
        .map(|p| p.text.clone())
}

#[test]
fn paragraph_paths_in_document_order() {
    let doc = nested_doc();
    doc.check().unwrap();
    let texts: Vec<String> = doc
        .body
        .paragraph_paths()
        .iter()
        .map(|path| doc.body.paragraph(path).unwrap().text.clone())
        .collect();
    assert_eq!(
        texts,
        [
            "intro",
            "r0c0",
            "n00",
            "n01",
            "n10",
            "n11",
            "after nested",
            "r0c1",
            "r1c0a",
            "r1c0b",
            "r1c1",
            "outro"
        ]
    );
    let paths = doc.body.paragraph_paths();
    assert_eq!(paths[0], BlockPath(vec![0]));
    assert_eq!(paths[3], BlockPath(vec![1, 0, 0, 1, 0, 1, 0]));
    assert_eq!(paths[11], BlockPath(vec![2]));
}

#[test]
fn block_lookup() {
    let doc = nested_doc();
    let s = &doc.body;
    assert_eq!(text_at(s, &[1, 0, 0, 1, 1, 0, 0]).as_deref(), Some("n10"));
    assert_eq!(text_at(s, &[1, 1, 0, 1]).as_deref(), Some("r1c0b"));
    assert!(
        s.block(&BlockPath(vec![1, 0, 0, 1]))
            .unwrap()
            .as_table()
            .is_some(),
        "path ending at a table"
    );
    assert!(s.paragraph(&BlockPath(vec![1, 0, 0, 1])).is_none());
    assert!(s.block(&BlockPath(vec![1])).unwrap().as_table().is_some());
}

#[test]
fn malformed_paths_give_none() {
    let mut doc = nested_doc();
    let bad: [&[u32]; 9] = [
        &[],
        &[9],
        &[1, 0],
        &[1, 0, 0],
        &[1, 0, 0, 0, 0],
        &[1, 5, 0, 0],
        &[1, 0, 7, 0],
        &[1, 0, 0, 9],
        &[0, 0, 0, 0],
    ];
    let before = Arc::clone(&doc.body.blocks[1]);
    for path in bad {
        let path = BlockPath(path.to_vec());
        assert!(doc.body.block(&path).is_none(), "{path:?}");
        assert!(doc.body.block_mut(&path).is_none(), "{path:?}");
        assert!(doc.body.paragraph_mut(&path).is_none(), "{path:?}");
    }
    assert!(
        Arc::ptr_eq(&before, &doc.body.blocks[1]),
        "a bad path never clones"
    );
}

#[test]
fn copy_on_write_through_nested_paths() {
    let doc = nested_doc();
    let mut edited = doc.clone();
    let path = BlockPath(vec![1, 0, 0, 1, 0, 1, 0]);
    let para = edited.body.paragraph_mut(&path).unwrap();
    para.text.push('!');
    para.spans[0].len += 1;
    assert_eq!(text_at(&edited.body, &path.0).as_deref(), Some("n01!"));
    assert_eq!(
        text_at(&doc.body, &path.0).as_deref(),
        Some("n01"),
        "the snapshot is untouched"
    );
    assert!(
        !Arc::ptr_eq(&doc.body.blocks[1], &edited.body.blocks[1]),
        "edited block was cloned"
    );
    assert!(
        Arc::ptr_eq(&doc.body.blocks[0], &edited.body.blocks[0]),
        "other blocks stay shared"
    );
    assert!(Arc::ptr_eq(&doc.body.blocks[2], &edited.body.blocks[2]));
    edited.check().unwrap();
}

#[test]
fn next_and_previous_paragraph_cross_table_boundaries() {
    let doc = nested_doc();
    let s = &doc.body;
    let path = |v: &[u32]| BlockPath(v.to_vec());
    assert_eq!(s.next_paragraph(&path(&[0])), Some(path(&[1, 0, 0, 0])));
    assert_eq!(
        s.next_paragraph(&path(&[1, 0, 0, 0])),
        Some(path(&[1, 0, 0, 1, 0, 0, 0]))
    );
    assert_eq!(
        s.next_paragraph(&path(&[1, 0, 0, 1, 1, 1, 0])),
        Some(path(&[1, 0, 0, 2]))
    );
    assert_eq!(s.prev_paragraph(&path(&[2])), Some(path(&[1, 1, 1, 0])));
    assert_eq!(s.prev_paragraph(&path(&[0])), None);
    assert_eq!(s.next_paragraph(&path(&[2])), None);
    assert_eq!(
        s.next_paragraph(&path(&[1])),
        None,
        "a table path is not a paragraph"
    );
}

#[test]
fn block_path_helpers() {
    let top = BlockPath::top(3);
    assert_eq!((top.top_index(), top.last(), top.table_depth()), (3, 3, 0));
    assert_eq!(top.table_path(), None);
    assert_eq!(top.cell(), None);
    let inner = BlockPath(vec![1, 0, 0, 1, 1, 0, 0]);
    assert_eq!(
        (inner.top_index(), inner.last(), inner.table_depth()),
        (1, 0, 2)
    );
    assert_eq!(inner.table_path(), Some(BlockPath(vec![1, 0, 0, 1])));
    assert_eq!(inner.cell(), Some((1, 0)));
    assert_eq!(
        inner.table_path().unwrap().table_path(),
        Some(BlockPath(vec![1]))
    );
    assert_eq!(inner.with_last(5), BlockPath(vec![1, 0, 0, 1, 1, 0, 5]));
    assert_eq!(
        BlockPath(vec![1]).child(0, 1, 2),
        BlockPath(vec![1, 0, 1, 2])
    );
    // Empty paths are handled without panicking.
    let empty = BlockPath::default();
    assert_eq!(
        (empty.top_index(), empty.last(), empty.table_depth()),
        (0, 0, 0)
    );
    assert_eq!(empty.with_last(4), BlockPath::top(4));
    assert_eq!(empty.table_path(), None);
}

#[test]
fn document_positions() {
    let doc = nested_doc();
    let start = doc.start_pos();
    assert_eq!(start, DocPos::body(0, 0));
    let end = doc.end_pos();
    assert_eq!(end, DocPos::body(2, 5));
    let inside = DocPos::new(StoryId::Body, BlockPath(vec![1, 0, 0, 1, 0, 0, 0]), 1);
    assert_eq!(
        doc.paragraph_at(&inside).map(|p| p.text.as_str()),
        Some("n00")
    );
    assert!(doc.cmp_pos(&start, &inside).is_lt());
    assert!(doc.cmp_pos(&end, &inside).is_gt());
    assert!(doc.cmp_pos(&inside, &inside.with_offset(3)).is_lt());
    let sel = Selection {
        anchor: end.clone(),
        focus: start.clone(),
        affinity: Affinity::Downstream,
        cells: None,
    };
    assert_eq!(doc.ordered(&sel), (start.clone(), end.clone()));
    assert!(!sel.is_caret());
    assert!(Selection::caret(start).is_caret());
}

#[test]
fn other_stories() {
    let mut doc = nested_doc();
    doc.headers_footers.push(HeaderFooter {
        kind: HfType::Header,
        story: Story::from_blocks(vec![p("header text")]),
        part_name: None,
        root_attrs: Vec::new(),
    });
    doc.footnotes.push(Note {
        id: NoteId(1),
        kind: NoteKind::Footnote,
        special: None,
        story: Story::from_blocks(vec![p("note")]),
    });
    let hf = StoryId::HeaderFooter(HfId(0));
    assert_eq!(
        doc.paragraph(hf, &BlockPath::top(0))
            .map(|p| p.text.as_str()),
        Some("header text")
    );
    assert_eq!(
        doc.paragraph(StoryId::Footnote(NoteId(1)), &BlockPath::top(0))
            .map(|p| p.text.as_str()),
        Some("note")
    );
    assert!(doc.story(StoryId::HeaderFooter(HfId(7))).is_none());
    assert!(doc.story(StoryId::Endnote(NoteId(1))).is_none());
    doc.paragraph_mut(hf, &BlockPath::top(0))
        .unwrap()
        .props
        .style = Some("Header".into());
    assert_eq!(
        doc.header_footer(HfId(0)).unwrap().story.blocks[0]
            .as_paragraph()
            .unwrap()
            .props
            .style
            .as_deref(),
        Some("Header")
    );
    doc.check().unwrap();
}

#[test]
fn plain_text_and_sections() {
    let doc = nested_doc();
    let text = doc.plain_text();
    assert!(text.starts_with("intro\n"));
    assert!(text.ends_with("outro\n"));
    let sections = doc.sections();
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].0, 2);
}

#[test]
fn check_finds_structural_problems() {
    let mut doc = nested_doc();
    doc.body.blocks.clear();
    assert!(doc.check().unwrap_err().contains("no blocks"));
    let mut bad_cell = cell(vec![p("x")]);
    bad_cell.blocks.clear();
    let doc = doc_with_blocks(vec![Block::Table(table(vec![vec![bad_cell]]))]);
    assert!(
        doc.check()
            .unwrap_err()
            .contains("cell does not end with a paragraph")
    );
    let mut broken = para("abc");
    broken.spans[0].len = 1;
    let doc = doc_with_blocks(vec![Block::Table(table(vec![vec![cell(vec![
        Block::Paragraph(broken),
    ])]]))]);
    let err = doc.check().unwrap_err();
    assert!(err.contains("[0, 0, 0, 0]"), "{err}");
}
