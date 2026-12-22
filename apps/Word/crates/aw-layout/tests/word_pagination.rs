//! Word's pagination rules for tables whose rows break across pages, and the line-height
//! rules that decide where those breaks fall, measured against Word for the web on a long
//! one-table document (a resume-style layout: a label column and a content column whose
//! single row runs over ten pages). Every document here is synthetic.
//!
//! - A row that continues on a new page starts with the space before of its next
//!   paragraph that the previous paragraph's space after did not absorb (HTML auto
//!   spacing), and the cell's last paragraph keeps its space after below it.
//! - Inside borders (`insideH`) are never drawn at a page break: the fragment on the
//!   earlier page ends with the table's bottom border, the next page starts with the
//!   table's top border (or the cells' own borders).
//! - Widow/orphan control and keep-lines apply to paragraphs in a row that breaks.
//! - A Symbol bullet makes its line taller than a Calibri/Aptos line; a `w14:shadow` text
//!   effect adds its vertical offset to the line's natural height (so multiple line
//!   spacing scales it); multiple line spacing puts the extra leading below the text.
//! - Bidirectional formatting characters take no room: they do not pull in a fallback font
//!   whose taller metrics would grow the line.

mod common;

use std::sync::Arc;

use aw_layout::{Item, LayoutDoc};
use aw_model::testing::*;
use aw_model::*;
use common::approx;

const RED: u32 = 0xC00000;
const GREEN: u32 = 0x00B050;
const BLUE: u32 = 0x0070C0;

fn border(color: u32) -> Border {
    Border {
        color: ColorRef::rgb(color),
        ..Border::single(4)
    }
}

/// A one-column table without a style and with the given borders.
fn bordered_table(rows: Vec<Vec<Cell>>, borders: TableBorders) -> Table {
    let mut t = table(rows);
    t.props.style = None;
    t.props.borders = Some(borders);
    t
}

/// A paragraph with exact spacing (before/after in twips, single line spacing).
fn spaced(text: &str, before: i32, after: i32) -> Paragraph {
    let mut p = para(text);
    p.props.space_before = Some(before);
    p.props.space_after = Some(after);
    p.props.line = Some(240);
    p.props.line_rule = Some(LineRule::Auto);
    p
}

/// A paragraph whose lines are exactly 12 pt (no spacing): `n` lines of text.
fn exact_lines(n: usize, widow: bool, keep_lines: bool) -> Paragraph {
    let text = (0..n)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\u{000B}");
    let mut p = para(&text);
    p.props.space_before = Some(0);
    p.props.space_after = Some(0);
    p.props.line = Some(240);
    p.props.line_rule = Some(LineRule::Exact);
    p.props.widow_control = Some(widow);
    p.props.keep_lines = Some(keep_lines);
    p
}

/// Horizontal border lines of a page: (y, x0, color).
fn h_lines(l: &LayoutDoc, page: usize) -> Vec<(f32, f32, u32)> {
    l.pages[page]
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Line {
                x0,
                y0,
                x1,
                y1,
                color,
                ..
            } if (y0 - y1).abs() < 0.01 && (x1 - x0).abs() > 1.0 => Some((*y0, *x0, *color)),
            _ => None,
        })
        .collect()
}

/// Body lines of a page that belong to table `top`'s cell (`[top, row, 0, para]`).
fn cell_lines(l: &LayoutDoc, page: usize, row: u32) -> Vec<aw_layout::LineBox> {
    common::body_lines(l, page)
        .into_iter()
        .filter(|x| x.path.0.len() == 4 && x.path.0[1] == row)
        .cloned()
        .collect()
}

/// A two-row table whose first row (paragraphs with `before`/`after` twips) runs onto
/// page 2, laid out; `add` sets `doNotUseHTMLParagraphAutoSpacing`.
fn continued_row_doc(before: i32, after: i32, add: bool) -> Document {
    let blocks: Vec<Block> = (0..60)
        .map(|i| Block::Paragraph(spaced(&format!("entry {i}"), before, after)))
        .collect();
    let rows = vec![
        vec![cell(blocks)],
        vec![cell(vec![Block::Paragraph(spaced("next row", 40, 40))])],
    ];
    let t = bordered_table(
        rows,
        TableBorders {
            inside_h: Some(border(BLUE)),
            ..TableBorders::default()
        },
    );
    let mut doc = doc_with_blocks(vec![Block::Table(t), Block::Paragraph(para(""))]);
    Arc::make_mut(&mut doc.settings).do_not_use_html_paragraph_auto_spacing = add;
    doc
}

#[test]
fn continued_row_starts_with_the_unabsorbed_space_before() {
    let fonts = fonts_or_skip!();
    // (before, after, add) -> space above the first continued line on page 2. With HTML
    // auto spacing the previous paragraph's space after absorbs as much of the space
    // before, and that part stays on page 1.
    for (before, after, add, want) in [
        (40, 40, false, 0.0),
        (40, 0, false, 2.0),
        (120, 40, false, 4.0),
        (40, 40, true, 2.0),
    ] {
        let doc = continued_row_doc(before, after, add);
        let l = common::layout(&doc, &fonts);
        assert!(l.pages.len() >= 2);
        let body2 = l.pages[1].body;
        let on2 = cell_lines(&l, 1, 0);
        assert!(!on2.is_empty());
        assert!(
            approx(on2[0].rect.y, body2.y + want, 0.01),
            "before {before} after {after} add {add}: {} want {}",
            on2[0].rect.y,
            body2.y + want
        );
    }
}

#[test]
fn continued_row_keeps_space_after() {
    let fonts = fonts_or_skip!();
    // Row 0: 2 pt before/after on every paragraph, enough of them to run onto page 2.
    let doc = continued_row_doc(40, 40, false);
    let l = common::layout(&doc, &fonts);
    assert!(l.pages.len() >= 2);
    let body2 = l.pages[1].body;
    let on2 = cell_lines(&l, 1, 0);
    assert!(!on2.is_empty());
    // The inside border under row 0 sits below the last paragraph's 2 pt space after.
    let last = on2.last().unwrap().rect.bottom();
    let lines2 = h_lines(&l, 1);
    assert!(
        lines2
            .iter()
            .any(|&(y, _, c)| c == BLUE && approx(y, last + 2.0, 0.01)),
        "{lines2:?} last {last}"
    );
    // No inside border at the break: neither at the bottom of page 1 nor the top of page 2.
    let lines1 = h_lines(&l, 0);
    assert!(lines1.is_empty(), "{lines1:?}");
    assert!(
        lines2.iter().all(|&(y, _, _)| y > body2.y + 1.0),
        "{lines2:?}"
    );
}

#[test]
fn table_breaks_draw_the_outer_borders_not_the_inside_ones() {
    let fonts = fonts_or_skip!();
    let rows: Vec<Vec<Cell>> = (0..80)
        .map(|i| {
            vec![cell(vec![Block::Paragraph(spaced(
                &format!("row {i}"),
                0,
                0,
            ))])]
        })
        .collect();
    let t = bordered_table(
        rows,
        TableBorders {
            top: Some(border(RED)),
            bottom: Some(border(GREEN)),
            inside_h: Some(border(BLUE)),
            ..TableBorders::default()
        },
    );
    let doc = doc_with_blocks(vec![Block::Table(t), Block::Paragraph(para(""))]);
    let l = common::layout(&doc, &fonts);
    assert!(l.pages.len() >= 2);
    let sorted = |page: usize| {
        let mut v = h_lines(&l, page);
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v
    };
    let p1 = sorted(0);
    let p2 = sorted(1);
    // Page 1: red table top, blue between rows, green where the table breaks.
    assert_eq!(p1.first().map(|x| x.2), Some(RED));
    assert_eq!(p1.last().map(|x| x.2), Some(GREEN), "{p1:?}");
    assert!(p1.iter().any(|x| x.2 == BLUE));
    let bottom1 = p1.last().unwrap().0;
    assert!(
        p1.iter().all(|x| x.2 != BLUE || x.0 < bottom1 - 1.0),
        "an inside border at the break: {p1:?}"
    );
    // Page 2 starts with the table's top border, not the inside border.
    assert_eq!(p2.first().map(|x| x.2), Some(RED), "{p2:?}");
    let top2 = p2.first().unwrap().0;
    assert!(approx(top2, l.pages[1].body.y, 0.01));
    assert!(p2.iter().all(|x| x.2 != BLUE || x.0 > top2 + 1.0));
    // The table's real end: green bottom border on the last page.
    let last = sorted(l.pages.len() - 1);
    assert_eq!(last.last().map(|x| x.2), Some(GREEN));

    // Only inside borders (Word's résumé tables): nothing at all at the break.
    let rows: Vec<Vec<Cell>> = (0..80)
        .map(|i| {
            vec![cell(vec![Block::Paragraph(spaced(
                &format!("row {i}"),
                0,
                0,
            ))])]
        })
        .collect();
    let t = bordered_table(
        rows,
        TableBorders {
            inside_h: Some(border(BLUE)),
            ..TableBorders::default()
        },
    );
    let doc = doc_with_blocks(vec![Block::Table(t), Block::Paragraph(para(""))]);
    let l = common::layout(&doc, &fonts);
    let p1 = sorted_lines(&l, 0);
    let p2 = sorted_lines(&l, 1);
    let last_text_1 = common::body_lines(&l, 0).last().unwrap().rect.bottom();
    assert!(p1.iter().all(|x| x.0 < last_text_1 - 1.0), "{p1:?}");
    assert!(p2.iter().all(|x| x.0 > l.pages[1].body.y + 1.0), "{p2:?}");
}

fn sorted_lines(l: &LayoutDoc, page: usize) -> Vec<(f32, f32, u32)> {
    let mut v = h_lines(l, page);
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v
}

#[test]
fn cell_borders_of_their_own_close_a_split_row() {
    let fonts = fonts_or_skip!();
    // Cells with explicit top/bottom borders keep them where the row breaks.
    let blocks: Vec<Block> = (0..70)
        .map(|i| Block::Paragraph(spaced(&format!("entry {i}"), 0, 0)))
        .collect();
    let mut c = cell(blocks);
    c.props.borders = Some(TableBorders {
        top: Some(border(RED)),
        bottom: Some(border(GREEN)),
        ..TableBorders::default()
    });
    let t = bordered_table(vec![vec![c]], TableBorders::default());
    let doc = doc_with_blocks(vec![Block::Table(t), Block::Paragraph(para(""))]);
    let l = common::layout(&doc, &fonts);
    assert!(l.pages.len() >= 2);
    let p1 = sorted_lines(&l, 0);
    let p2 = sorted_lines(&l, 1);
    assert_eq!(p1.iter().map(|x| x.2).collect::<Vec<_>>(), vec![RED, GREEN]);
    assert_eq!(p2.iter().map(|x| x.2).collect::<Vec<_>>(), vec![RED, GREEN]);
}

/// Lines of the single cell's paragraph `para` on page 0.
fn lines_of_para_on_page(l: &LayoutDoc, page: usize, para_idx: u32) -> usize {
    common::body_lines(l, page)
        .iter()
        .filter(|x| x.path.0.len() == 4 && x.path.0[3] == para_idx)
        .count()
}

/// A one-cell table: `filler` 12 pt lines, then a 4-line paragraph.
fn widow_doc(filler: usize, widow: bool, keep_lines: bool) -> Document {
    let mut blocks: Vec<Block> = (0..filler)
        .map(|_| Block::Paragraph(exact_lines(1, true, false)))
        .collect();
    blocks.push(Block::Paragraph(exact_lines(4, widow, keep_lines)));
    blocks.push(Block::Paragraph(exact_lines(1, true, false)));
    let mut t = bordered_table(vec![vec![cell(blocks)]], TableBorders::default());
    t.props.cell_margins = Some(CellMargins {
        top: Some(0),
        bottom: Some(0),
        ..CellMargins::default()
    });
    doc_with_blocks(vec![Block::Table(t), Block::Paragraph(para(""))])
}

#[test]
fn widow_orphan_and_keep_lines_inside_a_breaking_row() {
    let fonts = fonts_or_skip!();
    let l = common::layout(&widow_doc(0, true, false), &fonts);
    let per_page = (l.pages[0].body.h / 12.0 + 0.01).floor() as usize;
    assert!(per_page > 10, "{per_page}");
    // Orphan: only the first line would fit, so the whole paragraph moves.
    let doc = widow_doc(per_page - 1, true, false);
    let l = common::layout(&doc, &fonts);
    let k = (per_page - 1) as u32;
    assert_eq!(lines_of_para_on_page(&l, 0, k), 0);
    assert_eq!(lines_of_para_on_page(&l, 1, k), 4);
    // Widow: three lines would fit and leave one; one more line goes over.
    let doc = widow_doc(per_page - 3, true, false);
    let l = common::layout(&doc, &fonts);
    let k = (per_page - 3) as u32;
    assert_eq!(lines_of_para_on_page(&l, 0, k), 2);
    assert_eq!(lines_of_para_on_page(&l, 1, k), 2);
    // Without widow control the row breaks wherever the page ends.
    let doc = widow_doc(per_page - 3, false, false);
    let l = common::layout(&doc, &fonts);
    assert_eq!(lines_of_para_on_page(&l, 0, k), 3);
    assert_eq!(lines_of_para_on_page(&l, 1, k), 1);
    // Keep lines together: the paragraph moves as a whole.
    let doc = widow_doc(per_page - 3, true, true);
    let l = common::layout(&doc, &fonts);
    assert_eq!(lines_of_para_on_page(&l, 0, k), 0);
    assert_eq!(lines_of_para_on_page(&l, 1, k), 4);
    // A paragraph taller than the page still breaks (and the layout terminates).
    let doc = widow_doc(0, true, true);
    let mut doc = doc;
    if let Block::Table(t) = Arc::make_mut(&mut doc.body.blocks[0]) {
        let big = exact_lines(per_page * 2 + 3, true, true);
        t.rows[0].cells[0].blocks = vec![Block::Paragraph(big)];
    }
    let l = common::layout(&doc, &fonts);
    assert!(l.pages.len() >= 3);
    assert_eq!(lines_of_para_on_page(&l, 0, 0), per_page);
}

/// Paragraph `i` of the body with a run format and mark format applied.
fn format_para(doc: &mut Document, i: usize, run: RunProps) {
    let p = body_paragraph_mut(doc, i);
    for s in &mut p.spans {
        s.props = Arc::new(run.clone());
    }
    p.mark = Arc::new(run);
}

fn calibri_10() -> RunProps {
    RunProps {
        fonts: Some(FontSpec::family("Calibri")),
        size: Some(20),
        ..RunProps::default()
    }
}

#[test]
fn symbol_bullets_make_their_line_taller() {
    let fonts = fonts_or_skip!();
    // A bulleted paragraph (Word's default bullet: Symbol U+F0B7) of two lines at 1.2 line
    // spacing: the line with the bullet is taller than the line without it.
    let doc = doc_with_paragraphs(&["first line\u{000B}second line"]);
    let mut doc = with_list(doc, ListKind::Bullet, &[(0, 0)]);
    format_para(&mut doc, 0, calibri_10());
    let p = body_paragraph_mut(&mut doc, 0);
    p.props.line = Some(288);
    p.props.line_rule = Some(LineRule::Auto);
    let l = common::layout(&doc, &fonts);
    let lines = common::body_lines(&l, 0);
    assert_eq!(lines.len(), 2);
    let (bullet, plain) = (lines[0], lines[1]);
    // Calibri 10 pt at 1.2: 2500/2048 * 10 * 1.2.
    assert!(approx(plain.rect.h, 14.648, 0.01), "{}", plain.rect.h);
    // Word: Symbol's 0.992 em ascent over Calibri's 0.952 em, times 1.2 (0.48 pt).
    let plain_ascent = plain.baseline - plain.rect.y;
    let expected = plain.rect.h + (0.992 * 10.0 - plain_ascent) * 1.2;
    assert!(
        approx(bullet.rect.h, expected, 0.02),
        "{} vs {expected}",
        bullet.rect.h
    );
    assert!(bullet.rect.h > plain.rect.h + 0.4);
}

fn shadow(dist_emu: i64, dir: i64) -> OpaqueXml {
    OpaqueXml {
        xml: format!(
            "<w14:shadow w14:blurRad=\"50800\" w14:dist=\"{dist_emu}\" w14:dir=\"{dir}\" \
             w14:sx=\"100000\" w14:sy=\"100000\" w14:kx=\"0\" w14:ky=\"0\" w14:algn=\"tl\">\
             <w14:srgbClr w14:val=\"000000\"><w14:alpha w14:val=\"60000\"/></w14:srgbClr>\
             </w14:shadow>"
        ),
        ns: vec![(
            "w14".into(),
            "http://schemas.microsoft.com/office/word/2010/wordml".into(),
        )],
        after: None,
        rel_ids: Vec::new(),
    }
}

#[test]
fn shadow_text_effect_adds_its_offset_to_the_line() {
    let fonts = fonts_or_skip!();
    let layout_with = |extra: Vec<OpaqueXml>, line: i32| {
        let mut doc = doc_with_paragraphs(&["Job title", "plain text"]);
        let mut run = calibri_10();
        run.extra = extra;
        format_para(&mut doc, 0, run);
        format_para(&mut doc, 1, calibri_10());
        for i in 0..2 {
            let p = body_paragraph_mut(&mut doc, i);
            p.props.line = Some(line);
            p.props.line_rule = Some(LineRule::Auto);
            p.props.space_before = Some(0);
            p.props.space_after = Some(0);
        }
        let l = common::layout(&doc, &fonts);
        let lines = common::body_lines(&l, 0);
        (lines[0].clone(), lines[1].clone())
    };
    // 3 pt at 45° (Word's "Offset: Bottom Right" outer shadow): 2.12 pt below the text. It
    // is part of the line's natural height, so multiple line spacing scales it too.
    let off = 3.0 * std::f32::consts::FRAC_1_SQRT_2;
    for line in [240, 276, 288, 360] {
        let mult = line as f32 / 240.0;
        let (plain, _) = layout_with(Vec::new(), line);
        let (sh, next) = layout_with(vec![shadow(38100, 2_700_000)], line);
        assert!(
            approx(sh.rect.h, plain.rect.h + off * mult, 0.01),
            "{line}: {} vs {}",
            sh.rect.h,
            plain.rect.h
        );
        assert!(approx(
            sh.baseline - sh.rect.y,
            plain.baseline - plain.rect.y,
            0.01
        ));
        assert!(approx(next.rect.y, sh.rect.bottom(), 0.01));
    }
    // A shadow cast upwards (270°) adds its offset above the text.
    let (plain, _) = layout_with(Vec::new(), 240);
    let (up, _) = layout_with(vec![shadow(38100, 16_200_000)], 240);
    assert!(approx(up.rect.h, plain.rect.h + 3.0, 0.01));
    assert!(approx(
        up.baseline - up.rect.y,
        plain.baseline - plain.rect.y + 3.0,
        0.01
    ));
    // Malformed effects are ignored without panicking.
    for junk in [
        "<w14:shadow w14:dist=\"x\" w14:dir=\"1e400\"/><w14:shadowy/>",
        "<w14:shadow w14:dist=é1 w14:dir=\"2700000\">",
        "<w14:shadow w14:dist=\"1e30\" w14:dir=\"5400000\"",
        "<w14:shadowy w14:dist=\"38100\" w14:dir=\"5400000\"/>",
        "<w14:shadow",
    ] {
        let (j, _) = layout_with(vec![OpaqueXml::new(junk)], 240);
        assert!(
            j.rect.h.is_finite() && j.rect.h >= plain.rect.h - 0.01,
            "{junk}"
        );
        assert!(j.rect.h <= plain.rect.h + 100.0 + 0.01, "{junk}");
    }
}

#[test]
fn multiple_line_spacing_puts_the_extra_below_the_text() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_with_paragraphs(&["single", "one and a half"]);
    format_para(&mut doc, 0, calibri_10());
    format_para(&mut doc, 1, calibri_10());
    for (i, line) in [(0, 240), (1, 360)] {
        let p = body_paragraph_mut(&mut doc, i);
        p.props.line = Some(line);
        p.props.line_rule = Some(LineRule::Auto);
        p.props.space_before = Some(0);
        p.props.space_after = Some(0);
    }
    let l = common::layout(&doc, &fonts);
    let lines = common::body_lines(&l, 0);
    let single = lines[0].baseline - lines[0].rect.y;
    let wide = lines[1].baseline - lines[1].rect.y;
    assert!(approx(lines[1].rect.h, lines[0].rect.h * 1.5, 0.01));
    // The baseline stays at the ascent; the extra half line is below the text.
    assert!(approx(single, wide, 0.01), "{single} vs {wide}");
}

#[test]
fn bidi_formatting_characters_take_no_room() {
    let fonts = fonts_or_skip!();
    let controls = "\u{202A}\u{202B}\u{202C}\u{202D}\u{202E}\u{200E}\u{200F}\u{2066}\u{2067}\
                    \u{2068}\u{2069}\u{061C}";
    let plain_text = "(555) 010-0199";
    let marked = format!("\u{202A}{plain_text}{}", controls.repeat(4));
    let mut doc = doc_with_paragraphs(&[plain_text, &marked, controls]);
    for i in 0..3 {
        format_para(&mut doc, i, calibri_10());
    }
    let l = common::layout(&doc, &fonts);
    let lines = common::body_lines(&l, 0);
    assert_eq!(lines.len(), 3);
    // Same height and baseline as the line without them (a fallback face that has the
    // characters must not size the line); a paragraph of nothing but controls is as tall
    // as an empty one.
    for line in &lines[1..] {
        assert!(approx(line.rect.h, lines[0].rect.h, 0.01), "{line:?}");
        assert!(approx(
            line.baseline - line.rect.y,
            lines[0].baseline - lines[0].rect.y,
            0.01
        ));
    }
    // They have no width: the visible text ends where it does without them.
    let right = |idx: usize| -> f32 {
        let y = lines[idx].baseline;
        l.pages[0]
            .items
            .iter()
            .filter_map(|it| match it {
                Item::Glyphs(g) if (g.origin.1 - y).abs() < 0.01 => g
                    .glyphs
                    .iter()
                    .map(|gl| g.origin.0 + gl.x + gl.advance)
                    .reduce(f32::max),
                _ => None,
            })
            .fold(f32::MIN, f32::max)
    };
    assert!(
        approx(right(1), right(0), 0.01),
        "{} vs {}",
        right(1),
        right(0)
    );
}

#[test]
fn shared_row_borders_are_drawn_once() {
    let fonts = fonts_or_skip!();
    // Three rows of two cells with inside borders: the border between two rows is the
    // bottom edge of one and the top edge of the next, and must be drawn once.
    let rows: Vec<Vec<Cell>> = (0..3)
        .map(|i| {
            vec![
                cell(vec![Block::Paragraph(spaced(&format!("a{i}"), 0, 0))]),
                cell(vec![Block::Paragraph(spaced(&format!("b{i}"), 0, 0))]),
            ]
        })
        .collect();
    let t = bordered_table(
        rows,
        TableBorders {
            top: Some(border(RED)),
            bottom: Some(border(GREEN)),
            inside_h: Some(border(BLUE)),
            inside_v: Some(border(BLUE)),
            ..TableBorders::default()
        },
    );
    let doc = doc_with_blocks(vec![Block::Table(t), Block::Paragraph(para(""))]);
    let l = common::layout(&doc, &fonts);
    let mut seen = Vec::new();
    for it in &l.pages[0].items {
        if let Item::Line {
            x0,
            y0,
            x1,
            y1,
            width,
            color,
            ..
        } = it
        {
            let key = (
                x0.to_bits(),
                y0.to_bits(),
                x1.to_bits(),
                y1.to_bits(),
                width.to_bits(),
                *color,
            );
            assert!(!seen.contains(&key), "line drawn twice: {it:?}");
            seen.push(key);
        }
    }
    // Both inside horizontal borders are still there (two cells each).
    let blue_h = h_lines(&l, 0)
        .into_iter()
        .filter(|&(_, _, c)| c == BLUE)
        .count();
    assert_eq!(blue_h, 4);
}

#[test]
fn shared_row_borders_stay_above_the_next_rows_shading() {
    let fonts = fonts_or_skip!();
    // Shaded rows with inside borders: the shared border is kept once, and the copy that
    // is kept must paint after the next row's shading (PDF paints items in order), or the
    // shading covers the lower half of the border.
    let rows: Vec<Vec<Cell>> = (0..3)
        .map(|i| {
            let mut c = cell(vec![Block::Paragraph(spaced(&format!("row {i}"), 0, 0))]);
            c.props.shading = Some(Shading::fill(0xDDEBF7));
            vec![c]
        })
        .collect();
    let mut t = bordered_table(
        rows,
        TableBorders {
            inside_h: Some(border(BLUE)),
            ..TableBorders::default()
        },
    );
    if let Some(b) = t.props.borders.as_mut() {
        b.inside_h = Some(Border {
            color: ColorRef::rgb(BLUE),
            ..Border::single(18)
        });
    }
    let doc = doc_with_blocks(vec![Block::Table(t), Block::Paragraph(para(""))]);
    let l = common::layout(&doc, &fonts);
    let items = &l.pages[0].items;
    let mut checked = 0;
    for (i, it) in items.iter().enumerate() {
        let Item::Line {
            x0,
            y0,
            x1,
            y1,
            width,
            color: BLUE,
            ..
        } = it
        else {
            continue;
        };
        if (y0 - y1).abs() > 0.01 {
            continue;
        }
        checked += 1;
        let half = width / 2.0;
        let covered_later = items[i + 1..].iter().any(|later| match later {
            Item::Fill { rect, .. } => {
                rect.y < y0 + half - 0.01
                    && rect.bottom() > y0 - half + 0.01
                    && rect.x < x1.max(*x0)
                    && rect.right() > x0.min(*x1)
            }
            _ => false,
        });
        assert!(!covered_later, "shading painted over the border at y={y0}");
    }
    assert_eq!(checked, 2, "both inside borders drawn once");
}
