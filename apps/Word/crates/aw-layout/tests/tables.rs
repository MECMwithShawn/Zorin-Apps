//! Tables: grid widths, cell margins, borders, merges, row heights, splitting rows across
//! pages, repeated header rows, nested tables.

mod common;

use aw_layout::{CellBox, Item, LineStyle};
use aw_model::testing::*;
use aw_model::*;
use common::approx;

fn table_doc(t: Table, after: &[&str]) -> Document {
    let mut blocks = vec![Block::Table(t)];
    blocks.extend(after.iter().map(|s| Block::Paragraph(para(s))));
    if after.is_empty() {
        blocks.push(Block::Paragraph(para("")));
    }
    doc_with_blocks(blocks)
}

fn text_cells(rows: &[&[&str]]) -> Vec<Vec<Cell>> {
    rows.iter()
        .map(|r| {
            r.iter()
                .map(|t| cell(vec![Block::Paragraph(para(t))]))
                .collect()
        })
        .collect()
}

fn cells_of(l: &aw_layout::LayoutDoc, page: usize) -> Vec<CellBox> {
    l.pages[page].cells.clone()
}

#[test]
fn grid_widths_margins_and_borders() {
    let fonts = fonts_or_skip!();
    let doc = table_doc(
        table(text_cells(&[&["a", "b", "c"], &["d", "e", "f"]])),
        &["after"],
    );
    let l = common::layout(&doc, &fonts);
    let cells = cells_of(&l, 0);
    assert_eq!(cells.len(), 6);
    // Insert Table grid: 3116/3117/3117 twips.
    let w: Vec<f32> = cells[..3].iter().map(|c| c.rect.w).collect();
    assert!(approx(w[0], 155.8, 0.01) && approx(w[1], 155.85, 0.01) && approx(w[2], 155.85, 0.01));
    assert!(approx(cells[0].rect.x, 72.0, 0.01));
    assert!(approx(cells[1].rect.x, 72.0 + 155.8, 0.01));
    assert_eq!((cells[4].row, cells[4].cell), (1, 1));
    assert_eq!(cells[0].table, BlockPath::top(0));
    // Text starts after the 0.075" (108 twip) cell margin.
    let line = common::body_lines(&l, 0)[0];
    assert_eq!(line.path, BlockPath(vec![0, 0, 0, 0]));
    assert!(approx(line.carets[0].1, 72.0 + 5.4, 0.01));
    assert_eq!(line.cell, Some(cells[0].rect));
    // Table Grid: single 1/2pt borders.
    let borders = l.pages[0]
        .items
        .iter()
        .filter(|it| matches!(it, Item::Line { width, style: LineStyle::Solid, .. } if approx(*width, 0.5, 0.001)))
        .count();
    assert!(borders >= 12, "{borders}");
    // Row height: cell paragraph (Table Grid: no spacing, single) = 14.648.
    assert!(
        approx(cells[0].rect.h, 2500.0 / 2048.0 * 12.0, 0.02),
        "{}",
        cells[0].rect.h
    );
    // The paragraph after the table starts right below it.
    let after = (*common::body_lines(&l, 0).last().unwrap()).clone();
    assert!(approx(after.rect.y, cells[3].rect.bottom(), 0.01));
}

#[test]
fn merged_cells() {
    let fonts = fonts_or_skip!();
    let mut rows = text_cells(&[&["merged", "b1"], &["", "b2"], &["span", ""]]);
    rows[0][0].props.v_merge = Some(VMerge::Restart);
    rows[1][0].props.v_merge = Some(VMerge::Continue);
    rows[2].pop();
    rows[2][0].props.grid_span = Some(2);
    let mut t = table(rows);
    t.grid = vec![4675, 4675];
    let doc = table_doc(t, &[]);
    let l = common::layout(&doc, &fonts);
    let cells = cells_of(&l, 0);
    let span = cells.iter().find(|c| c.row == 2).unwrap();
    assert!(approx(span.rect.w, 467.5, 0.01));
    // The covered cell has no lines of its own; the merged text is in row 0.
    let lines = common::body_lines(&l, 0);
    assert!(
        lines
            .iter()
            .all(|x| x.path.0.get(1..3) != Some(&[1, 0][..]))
    );
    let top = cells.iter().find(|c| c.row == 0 && c.cell == 0).unwrap();
    let below = cells.iter().find(|c| c.row == 1 && c.cell == 0).unwrap();
    assert!(approx(below.rect.y, top.rect.bottom(), 0.01));
    // No border between the merged rows.
    let y = below.rect.y;
    let inner = l.pages[0].items.iter().any(|it| {
        matches!(it, Item::Line { x0, x1, y0, y1, .. } if approx(*y0, y, 0.01) && approx(*y1, y, 0.01) && *x0 < top.rect.right() - 1.0 && *x1 > top.rect.x + 1.0 && *x1 <= top.rect.right() + 0.01)
    });
    assert!(!inner, "merged cells draw no border between them");
}

#[test]
fn vertical_merge_content_taller_than_rows() {
    let fonts = fonts_or_skip!();
    let mut rows = text_cells(&[&["l1\u{000B}l2\u{000B}l3\u{000B}l4", "b1"], &["", "b2"]]);
    rows[0][0].props.v_merge = Some(VMerge::Restart);
    rows[1][0].props.v_merge = Some(VMerge::Continue);
    let doc = table_doc(table(rows), &[]);
    let l = common::layout(&doc, &fonts);
    let cells = cells_of(&l, 0);
    let total: f32 = cells.iter().filter(|c| c.cell == 1).map(|c| c.rect.h).sum();
    let single = 2500.0 / 2048.0 * 12.0;
    assert!(total >= 4.0 * single - 0.05, "{total}");
}

#[test]
fn row_heights() {
    let fonts = fonts_or_skip!();
    let mut rows = text_cells(&[&["at least"], &["exact"]]);
    let mut t = table(std::mem::take(&mut rows));
    t.rows[0].props.height = Some((1440, HeightRule::AtLeast));
    t.rows[1].props.height = Some((200, HeightRule::Exact));
    let l = common::layout(&table_doc(t, &[]), &fonts);
    let cells = cells_of(&l, 0);
    assert!(approx(cells[0].rect.h, 72.0, 0.01));
    assert!(approx(cells[1].rect.h, 10.0, 0.01));
}

#[test]
fn rows_split_across_pages_and_headers_repeat() {
    let fonts = fonts_or_skip!();
    // A header row and 60 body rows.
    let mut texts: Vec<Vec<String>> = vec![vec!["Header A".into(), "Header B".into()]];
    for i in 0..60 {
        texts.push(vec![format!("row {i}"), "x".into()]);
    }
    let rows: Vec<Vec<Cell>> = texts
        .iter()
        .map(|r| {
            r.iter()
                .map(|t| cell(vec![Block::Paragraph(para(t))]))
                .collect()
        })
        .collect();
    let mut t = table(rows);
    t.rows[0].props.header = Some(true);
    let doc = table_doc(t, &["after"]);
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 2);
    // Page 2 starts with the repeated header row.
    let first = common::body_lines(&l, 1)[0];
    assert_eq!(first.path, BlockPath(vec![0, 0, 0, 0]));
    assert!(approx(first.rect.y, 72.0, 0.01));
    let page2_rows: Vec<usize> = l.pages[1].cells.iter().map(|c| c.row).collect();
    assert_eq!(page2_rows[0], 0);
    assert!(page2_rows[2] > 1);
    // Every row appears exactly once outside the repeats.
    let mut seen: Vec<usize> = l
        .pages
        .iter()
        .flat_map(|p| p.cells.iter().filter(|c| c.cell == 0).map(|c| c.row))
        .collect();
    seen.dedup();
    assert!(seen.contains(&60));
    // Caret lookups use the first occurrence of the header row.
    let caret = l
        .caret(
            &DocPos::new(StoryId::Body, BlockPath(vec![0, 0, 0, 0]), 0),
            Affinity::Downstream,
        )
        .unwrap();
    assert_eq!(caret.page, 0);
}

#[test]
fn tall_row_splits_line_by_line() {
    let fonts = fonts_or_skip!();
    let many = (0..70)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\u{000B}");
    let rows = vec![vec![
        cell(vec![Block::Paragraph(para(&many))]),
        cell(vec![Block::Paragraph(para("short"))]),
    ]];
    let doc = table_doc(table(rows), &[]);
    let l = common::layout(&doc, &fonts);
    assert_eq!(l.pages.len(), 2);
    let on1 = common::body_lines(&l, 0).len();
    let on2 = common::body_lines(&l, 1)
        .iter()
        .filter(|x| x.path.0.len() == 4)
        .count();
    assert_eq!(on1 + on2, 71);
    assert!(on1 > 40);
    // The split fragment ends within the body area and continues at the top of page 2.
    let frag = &l.pages[0].cells[0];
    assert!(frag.rect.bottom() <= l.pages[0].body.bottom() + 0.01);
    assert!(approx(l.pages[1].cells[0].rect.y, 72.0, 0.01));
    // cantSplit: a row that fits on a page moves whole instead.
    let mut texts: Vec<String> = (0..40).map(|i| format!("p{i}")).collect();
    texts.push(String::new());
    let mut blocks: Vec<Block> = texts.iter().map(|t| Block::Paragraph(para(t))).collect();
    let rows = vec![vec![cell(vec![Block::Paragraph(para(
        "a\u{000B}b\u{000B}c\u{000B}d\u{000B}e\u{000B}f",
    ))])]];
    let mut t = table(rows);
    t.rows[0].props.cant_split = Some(true);
    blocks.insert(25, Block::Table(t));
    let doc = doc_with_blocks(blocks);
    let l = common::layout(&doc, &fonts);
    let pages_with_table: Vec<usize> = l
        .pages
        .iter()
        .enumerate()
        .filter(|(_, p)| p.cells.iter().any(|c| c.table == BlockPath::top(25)))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(pages_with_table.len(), 1);
}

#[test]
fn nested_table_and_cell_shading() {
    let fonts = fonts_or_skip!();
    let inner = table(text_cells(&[&["i1", "i2"]]));
    let mut outer = table(vec![vec![
        cell(vec![Block::Paragraph(para("outer")), Block::Table(inner)]),
        cell(vec![Block::Paragraph(para("right"))]),
    ]]);
    outer.rows[0].cells[1].props.shading = Some(Shading::fill(0x000080));
    let doc = table_doc(outer, &[]);
    let l = common::layout(&doc, &fonts);
    let paths: Vec<Vec<u32>> = common::body_lines(&l, 0)
        .iter()
        .map(|x| x.path.0.clone())
        .collect();
    assert!(paths.contains(&vec![0, 0, 0, 1, 0, 0, 0]));
    assert!(paths.contains(&vec![0, 0, 0, 1, 0, 1, 0]));
    // Nested cells report the nested table path.
    assert!(
        l.pages[0]
            .cells
            .iter()
            .any(|c| c.table == BlockPath(vec![0, 0, 0, 1]))
    );
    // Dark shading: auto text turns white.
    let fill = l.pages[0].items.iter().any(|it| {
        matches!(
            it,
            Item::Fill {
                color: 0x000080,
                ..
            }
        )
    });
    assert!(fill);
    let right = l.pages[0]
        .items
        .iter()
        .find_map(|it| match it {
            Item::Glyphs(g) if g.text == "right" => Some(g.color),
            _ => None,
        })
        .unwrap();
    assert_eq!(right, 0xFFFFFF);
    // The inner line's cell is the inner cell, inside the outer one.
    let inner_line = common::body_lines(&l, 0)
        .into_iter()
        .find(|x| x.path.0 == vec![0, 0, 0, 1, 0, 0, 0])
        .unwrap();
    let outer_cell = l.pages[0]
        .cells
        .iter()
        .find(|c| c.table == BlockPath::top(0) && c.cell == 0)
        .unwrap();
    let ic = inner_line.cell.unwrap();
    assert!(ic.x >= outer_cell.rect.x && ic.right() <= outer_cell.rect.right() + 0.01);
}

#[test]
fn table_alignment_and_percent_width() {
    let fonts = fonts_or_skip!();
    let mut t = table(text_cells(&[&["a", "b"]]));
    t.grid = vec![1440, 1440];
    t.props.jc = Some("center".into());
    let l = common::layout(&table_doc(t, &[]), &fonts);
    let c = &l.pages[0].cells[0];
    assert!(approx(c.rect.x, 72.0 + (468.0 - 144.0) / 2.0, 0.01));
    let mut t = table(text_cells(&[&["a", "b"]]));
    t.grid = vec![1440, 1440];
    t.props.width = Some(TableWidth::Pct(2500));
    let l = common::layout(&table_doc(t, &[]), &fonts);
    let total: f32 = l.pages[0].cells.iter().map(|c| c.rect.w).sum();
    assert!(approx(total, 234.0, 0.01));
}

#[test]
fn built_in_table_styles_draw_their_header_bands_and_borders() {
    let fonts = fonts_or_skip!();
    // Grid Table 4 - Accent 1 from the Table Design gallery on a 3 x 2 table.
    let mut doc = table_doc(
        table(text_cells(&[
            &["Head", "Top"],
            &["band", "x"],
            &["plain", "y"],
        ])),
        &["after"],
    );
    let id = doc.ensure_builtin_style("Grid Table 4 - Accent 1");
    if let Block::Table(t) = std::sync::Arc::make_mut(&mut doc.body.blocks[0]) {
        t.props.style = Some(id);
    }
    // A body font with a real bold face, so the header's bold shows in the face.
    std::sync::Arc::make_mut(&mut doc.theme).minor_latin = "Carlito".into();
    let l = common::layout(&doc, &fonts);
    let items = &l.pages[0].items;
    let fills: Vec<Rgb> = items
        .iter()
        .filter_map(|it| match it {
            Item::Fill { color, .. } => Some(*color),
            _ => None,
        })
        .collect();
    assert_eq!(
        fills.iter().filter(|c| **c == 0x156082).count(),
        2,
        "dark blue header cells: {fills:06X?}"
    );
    assert_eq!(
        fills.iter().filter(|c| **c == 0xC1E4F5).count(),
        2,
        "the first band row: {fills:06X?}"
    );
    let glyph = |text: &str| {
        items
            .iter()
            .find_map(|it| match it {
                Item::Glyphs(g) if g.text == text => Some(g.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{text} drawn"))
    };
    // Header text is white and bold; the first column (on by default) is bold; other
    // body text is black (auto) and regular.
    let head = glyph("Head");
    let body = glyph("x");
    assert_eq!(head.color, 0xFFFFFF);
    assert_ne!(head.face, body.face, "the header is bold");
    assert_eq!(glyph("band").face, head.face, "the first column is bold");
    assert_eq!(body.color, 0x000000);
    // The grid lines are the style's light blue, not Table Grid's black.
    let lines: Vec<Rgb> = items
        .iter()
        .filter_map(|it| match it {
            Item::Line { color, .. } => Some(*color),
            _ => None,
        })
        .collect();
    assert!(lines.contains(&0x45B0E1), "{lines:06X?}");
    assert!(!lines.contains(&0x000000), "{lines:06X?}");
    // The style's paragraphs have no space after: the rows are a line high.
    let cells = cells_of(&l, 0);
    assert!(cells[2].rect.h < 20.0, "row height {}", cells[2].rect.h);
}
