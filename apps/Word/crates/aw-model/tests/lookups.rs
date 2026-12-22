//! Style and numbering lookups stay cheap however large the style sheet or numbering is
//! (audit 2026-11-29): 20,000 abstractNums chained by `numStyleLink` made each numbered
//! paragraph cost over a second, and 100,000 styles about 9 ms per paragraph.

use std::sync::Arc;
use std::time::{Duration, Instant};

use aw_model::template::add_numbered_list;
use aw_model::testing::{doc_with_blocks, para};
use aw_model::*;

/// Far more than these take now (well under a second, even unoptimised), and far less
/// than the old linear searches took.
const BUDGET: Duration = Duration::from_secs(20);

/// An abstractNum with no levels, linked by `styleLink`/`numStyleLink`.
fn linked(id: u32, style_link: String, num_style_link: Option<String>) -> AbstractNum {
    AbstractNum {
        id,
        nsid: None,
        multi_level_type: None,
        tmpl: None,
        name: None,
        style_link: Some(style_link),
        num_style_link,
        levels: Vec::new(),
        extra: Vec::new(),
    }
}

/// Word's numbered list as num 1, its abstractNum 0 the head of a `numStyleLink` chain
/// through `chain` more abstractNums (`S{i}` links abstractNum i to i + 1).
fn chained_numbering(chain: u32) -> Numbering {
    let mut n = Numbering::default();
    let num_id = add_numbered_list(&mut n);
    assert_eq!((num_id, n.abstracts[0].id), (1, 0));
    n.abstracts[0].style_link = Some("S0".into());
    n.abstracts[0].num_style_link = Some("S1".into());
    for i in 1..=chain {
        let next = (i < chain).then(|| format!("S{}", i + 1));
        n.abstracts.push(linked(i, format!("S{i}"), next));
    }
    n
}

fn numbered_paragraphs(count: usize) -> Vec<Block> {
    (0..count)
        .map(|i| {
            let mut p = para(&format!("item {i}"));
            p.props.numbering = Some(NumRef { num_id: 1, ilvl: 0 });
            Block::Paragraph(p)
        })
        .collect()
}

#[test]
fn a_long_num_style_link_chain_does_not_slow_list_paragraphs() {
    const PARAGRAPHS: usize = 2_000;
    let mut doc = doc_with_blocks(numbered_paragraphs(PARAGRAPHS));
    doc.numbering = Arc::new(chained_numbering(20_000));
    let start = Instant::now();
    let mut counters = ListCounters::new();
    for (i, b) in doc.body.blocks.iter().enumerate() {
        let p = b.as_paragraph().unwrap();
        // What layout does for each paragraph: resolve it, then count its label.
        let r = doc.resolve_para(&p.props, None);
        assert_eq!(r.ind_left, 720, "the level's indent applies");
        let n = r.numbering.expect("numbered");
        let label = counters.next_label(&doc.numbering, n.num_id, n.ilvl);
        assert_eq!(label.map(|l| l.text), Some(format!("{}.", i + 1)));
        assert!(
            start.elapsed() < BUDGET,
            "{} of {PARAGRAPHS} paragraphs took {:?}",
            i + 1,
            start.elapsed()
        );
    }
}

#[test]
fn many_styles_do_not_slow_paragraphs() {
    const STYLES: usize = 100_000;
    const PARAGRAPHS: usize = 2_000;
    let mut doc = doc_with_blocks(Vec::new());
    let sheet = Arc::make_mut(&mut doc.styles);
    // The last 32 form a basedOn chain; the paragraphs use its deepest style.
    for i in 0..STYLES {
        let mut s = Style::new(
            &format!("s{i}"),
            &format!("style {i}"),
            StyleKind::Paragraph,
        );
        if i + 32 >= STYLES && i + 1 < STYLES {
            s.based_on = Some(format!("s{}", i + 1));
        }
        if i + 1 == STYLES {
            s.para.ind_left = Some(360);
        }
        sheet.styles.push(s);
    }
    let style = format!("s{}", STYLES - 32);
    let start = Instant::now();
    for i in 0..PARAGRAPHS {
        let props = ParaProps {
            style: Some(style.clone()),
            ..Default::default()
        };
        let r = doc.resolve_para(&props, None);
        assert_eq!((r.style.as_str(), r.ind_left), (style.as_str(), 360));
        let run = doc.resolve_run(Some(&style), &RunProps::default(), None);
        assert!(!run.font_ascii.is_empty());
        assert!(
            start.elapsed() < BUDGET,
            "{} of {PARAGRAPHS} paragraphs took {:?}",
            i + 1,
            start.elapsed()
        );
    }
}

#[test]
fn num_style_link_chains_stop_after_8_hops() {
    // abstractNum 0 -> 1 -> ... -> 12: resolved after 8 hops, at abstractNum 8.
    let n = chained_numbering(12);
    assert_eq!(n.resolve_abstract(0).map(|a| a.id), Some(8));
    assert_eq!(n.resolve_abstract(5).map(|a| a.id), Some(12));
    // The levels still come from the num's own abstractNum.
    assert_eq!(n.level(1, 0).map(|l| l.text.as_str()), Some("%1."));
    // One hop, as Word writes it, and a cycle: unchanged.
    let mut n = chained_numbering(1);
    assert_eq!(n.resolve_abstract(0).map(|a| a.id), Some(1));
    n.abstracts[1].num_style_link = Some("S0".into());
    assert_eq!(n.resolve_abstract(0).map(|a| a.id), Some(1));
    assert_eq!(n.resolve_abstract(1).map(|a| a.id), Some(0));
    // The same through the index that property resolution builds.
    let mut doc = doc_with_blocks(numbered_paragraphs(1));
    doc.numbering = Arc::new(chained_numbering(12));
    let p = doc.body.blocks[0].as_paragraph().unwrap();
    assert_eq!(doc.resolve_para(&p.props, None).ind_left, 720);
    assert_eq!(doc.numbering.resolve_abstract(0).map(|a| a.id), Some(8));
    assert_eq!(doc.numbering.resolve_abstract(5).map(|a| a.id), Some(12));
}
