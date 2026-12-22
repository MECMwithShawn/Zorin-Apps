//! Malformed documents must lay out without panicking.

mod common;

use std::sync::Arc;

use aw_layout::{HitScope, LayoutOptions, Layouter};
use aw_model::testing::*;
use aw_model::*;

fn all_options(doc: &Document, fonts: &aw_text::FontSystem) {
    for (show_marks, show_hidden_text) in [(false, false), (true, true)] {
        let l = Layouter::new().layout(
            doc,
            fonts,
            &LayoutOptions {
                show_marks,
                show_hidden_text,
            },
        );
        assert!(!l.pages.is_empty());
        for (pi, p) in l.pages.iter().enumerate() {
            for it in &p.items {
                if let aw_layout::Item::Glyphs(g) = it {
                    assert!(g.origin.0.is_finite() && g.origin.1.is_finite());
                }
            }
            for line in &p.lines {
                assert!(line.rect.h.is_finite() && line.baseline.is_finite());
                assert!(!line.carets.is_empty());
                let _ = l.hit_test(pi, line.rect.x + 1.0, line.rect.y + 1.0, HitScope::Any);
                let pos = DocPos::new(line.story, line.path.clone(), line.start);
                let _ = l.caret(&pos, Affinity::Upstream);
            }
        }
        let sel = Selection {
            anchor: doc.start_pos(),
            focus: doc.end_pos(),
            affinity: Affinity::Downstream,
            cells: None,
        };
        let _ = l.selection_rects(doc, &sel);
    }
}

#[test]
fn malformed_paragraphs() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_with_paragraphs(&["a", "b", "c", "d", "e"]);
    // Spans shorter than the text, an object char with no object, markers past the end.
    let p = body_paragraph_mut(&mut doc, 0);
    p.text = format!("abc{CH_OBJECT}{CH_OBJECT}def\u{0007}\u{200B}\u{00AD}x");
    p.spans = vec![Span::new(2, RunProps::default())];
    p.markers.push(Marker {
        offset: 999,
        kind: MarkerKind::CommentEnd { id: 7 },
    });
    // Spans longer than the text and not on char boundaries.
    let p = body_paragraph_mut(&mut doc, 1);
    p.text = "héllo".into();
    p.spans = vec![
        Span::new(2, RunProps::default()),
        Span::new(40, RunProps::default()),
    ];
    // Absurd indents, spacing and font sizes.
    let p = body_paragraph_mut(&mut doc, 2);
    p.props.ind_left = Some(i32::MAX);
    p.props.ind_right = Some(i32::MIN);
    p.props.ind_hanging = Some(-50_000);
    p.props.space_before = Some(i32::MIN);
    p.props.line = Some(i32::MIN);
    p.props.line_rule = Some(LineRule::Exact);
    p.props.tabs = Some(vec![TabStop {
        pos: -999_999,
        kind: TabKind::Decimal,
        leader: TabLeader::Dot,
    }]);
    p.text = "\t\t\t1.5\t".into();
    p.spans = vec![Span::new(
        p.text.len() as u32,
        RunProps {
            size: Some(u16::MAX),
            char_spacing: Some(i32::MIN),
            position: Some(i16::MIN),
            ..RunProps::default()
        },
    )];
    // Undefined list, undefined style, huge image.
    let p = body_paragraph_mut(&mut doc, 3);
    p.props.numbering = Some(NumRef {
        num_id: 999,
        ilvl: 200,
    });
    p.props.style = Some("NoSuchStyle".into());
    p.text = CH_OBJECT.to_string();
    p.spans = vec![Span::new(3, RunProps::default())];
    p.objects = vec![InlineObject::Image(InlineImage {
        image: ImageId(42),
        cx: i64::MAX,
        cy: -5,
        name: String::new(),
        descr: None,
        original: None,
    })];
    // Empty everything.
    let p = body_paragraph_mut(&mut doc, 4);
    p.text.clear();
    p.spans.clear();
    all_options(&doc, &fonts);
}

#[test]
fn malformed_tables_and_sections() {
    let fonts = fonts_or_skip!();
    let mut t = table(vec![vec![cell(vec![Block::Paragraph(para("x"))])]]);
    // Spans past the grid, a continue merge with nothing above, empty rows.
    t.grid.clear();
    t.rows[0].cells[0].props.grid_span = Some(u16::MAX);
    t.rows[0].cells[0].props.v_merge = Some(VMerge::Continue);
    t.rows.push(Row {
        props: RowProps {
            height: Some((i32::MIN, HeightRule::Exact)),
            ..RowProps::default()
        },
        cells: Vec::new(),
        extra: Vec::new(),
        attrs: Vec::new(),
    });
    t.props.width = Some(TableWidth::Pct(i32::MAX));
    t.props.indent = Some(i32::MIN);
    let mut doc = doc_with_blocks(vec![
        Block::Table(t),
        Block::Opaque(OpaqueXml::new("<w:altChunk/>")),
        Block::Paragraph(para("after")),
    ]);
    doc.final_section.page_width = 0;
    doc.final_section.page_height = -10;
    doc.final_section.margin_top = i32::MAX;
    doc.final_section.margin_left = i32::MIN;
    doc.final_section.columns.count = u16::MAX;
    doc.final_section.headers.push(HdrFtrRef {
        kind: HdrFtrKind::Default,
        id: HfId(77),
    });
    all_options(&doc, &fonts);
    // An empty body.
    let mut empty = doc_with_paragraphs(&["x"]);
    empty.body.blocks.clear();
    let l = common::layout(&empty, &fonts);
    assert_eq!(l.pages.len(), 1);
    // A body made only of a huge paragraph taller than any page.
    let huge = "word ".repeat(30_000);
    let mut doc = doc_with_paragraphs(&[&huge]);
    Arc::make_mut(&mut doc.settings).default_tab_stop = 0;
    body_paragraph_mut(&mut doc, 0).props.keep_lines = Some(true);
    body_paragraph_mut(&mut doc, 0).props.keep_next = Some(true);
    let l = common::layout(&doc, &fonts);
    assert!(l.pages.len() > 30, "{}", l.pages.len());
}
