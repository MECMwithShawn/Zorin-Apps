//! Regression tests from the independent review: overflow on extreme ids and margins,
//! `numStyleLink` precedence, tree-walk paragraph navigation (checked against
//! `paragraph_paths` on generated, partly malformed documents), field-switch number
//! formats and thread safety of the model types.

use aw_model::template::{Paper, add_bullet_list, add_numbered_list, new_blank_document};
use aw_model::testing::{cell, doc_with_blocks, para, table};
use aw_model::*;

// --- thread safety ------------------------------------------------------------------------

#[test]
fn model_types_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Document>();
    assert_send_sync::<Story>();
    assert_send_sync::<ListCounters>();
    assert_send_sync::<ResolvedRun>();
    assert_send_sync::<ResolvedPara>();
    assert_send_sync::<Selection>();
    // A document can be resolved from another thread (layout on a worker).
    let doc = new_blank_document(Paper::Letter);
    let handle = std::thread::spawn(move || doc.resolve_para(&ParaProps::default(), None).line);
    assert_eq!(handle.join().ok(), Some(278));
}

// --- ids and geometry from malformed files --------------------------------------------------

fn empty_abstract(id: u32) -> AbstractNum {
    AbstractNum {
        id,
        nsid: None,
        multi_level_type: None,
        tmpl: None,
        name: None,
        style_link: None,
        num_style_link: None,
        levels: Vec::new(),
        extra: Vec::new(),
    }
}

fn num(id: u32, abstract_id: u32) -> Num {
    Num {
        id,
        abstract_id,
        overrides: Vec::new(),
        extra: Vec::new(),
    }
}

#[test]
fn next_ids_never_overflow_or_collide() {
    let mut n = Numbering::default();
    assert_eq!((n.next_abstract_id(), n.next_num_id()), (0, 1));
    n.nums.push(num(0, 0));
    assert_eq!(n.next_num_id(), 1, "numId 0 is never handed out");

    let mut n = Numbering::default();
    n.abstracts.push(empty_abstract(u32::MAX));
    n.abstracts.push(empty_abstract(0));
    n.nums.push(num(u32::MAX, u32::MAX));
    n.nums.push(num(1, 0));
    assert_eq!(n.next_abstract_id(), 1);
    assert_eq!(n.next_num_id(), 2);

    // Adding lists to such a file still gives fresh, unique ids.
    let a = add_bullet_list(&mut n);
    let b = add_numbered_list(&mut n);
    assert_ne!(a, b);
    let mut ids: Vec<u32> = n.nums.iter().map(|x| x.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), n.nums.len(), "numIds stay unique");
    let mut abs: Vec<u32> = n.abstracts.iter().map(|x| x.id).collect();
    abs.sort_unstable();
    abs.dedup();
    assert_eq!(abs.len(), n.abstracts.len(), "abstractNumIds stay unique");
    let mut c = ListCounters::new();
    assert_eq!(c.next_label(&n, b, 0).map(|l| l.text), Some("1.".into()));
}

#[test]
fn text_width_saturates_on_absurd_margins() {
    let mut s = SectionProps::letter();
    s.margin_left = i32::MAX;
    s.margin_right = i32::MAX;
    assert_eq!(s.text_width(), i32::MIN);
    s.margin_left = i32::MIN;
    s.margin_right = 0;
    assert_eq!(s.text_width(), i32::MAX);

    // A document with such a section can still materialise Header (default tabs).
    let mut doc = new_blank_document(Paper::Letter);
    doc.final_section.margin_left = i32::MAX;
    doc.final_section.margin_right = i32::MAX;
    let mut styles = (*doc.styles).clone();
    styles
        .styles
        .retain(|s| s.id != "Header" && s.id != "HeaderChar");
    doc.styles = std::sync::Arc::new(styles);
    let id = doc.ensure_builtin_style("header");
    let tabs = doc.styles.get(&id).and_then(|s| s.para.tabs.clone());
    assert_eq!(
        tabs.map(|t| t.iter().map(|t| t.pos).collect::<Vec<_>>()),
        Some(vec![4680, 9360])
    );
}

// --- numStyleLink -------------------------------------------------------------------------

#[test]
fn num_style_link_wins_over_repeated_levels() {
    let mut n = Numbering::default();
    let base = add_numbered_list(&mut n);
    n.abstracts[0].style_link = Some("OutlineList".into());
    // A second abstractNum links to the list style but also repeats (different) levels,
    // as some producers write; the list style's definition is the one Word uses.
    let mut linked = empty_abstract(n.next_abstract_id());
    linked.num_style_link = Some("OutlineList".into());
    linked.levels = template::default_bullet_levels();
    let linked_id = linked.id;
    n.abstracts.push(linked);
    let via = n.next_num_id();
    n.nums.push(num(via, linked_id));

    assert_eq!(n.abstract_for_num(via).map(|a| a.id), Some(0));
    assert_eq!(
        n.level(via, 0).map(|l| l.num_fmt.clone()),
        Some(NumFmt::Decimal)
    );
    let mut c = ListCounters::new();
    let labels: Vec<String> = [(base, 0), (via, 0), (via, 1), (base, 0)]
        .iter()
        .filter_map(|&(id, l)| c.next_label(&n, id, l).map(|l| l.text))
        .collect();
    assert_eq!(labels, ["1.", "2.", "a.", "3."], "one shared counter set");
}

#[test]
fn num_style_link_chain_and_level_fallback() {
    let mut n = Numbering::default();
    add_numbered_list(&mut n);
    n.abstracts[0].style_link = Some("B".into());
    // 1 -> (A) -> 2 -> (B) -> 0
    let mut one = empty_abstract(1);
    one.num_style_link = Some("A".into());
    let mut two = empty_abstract(2);
    two.style_link = Some("A".into());
    two.num_style_link = Some("B".into());
    n.abstracts.push(one);
    n.abstracts.push(two);
    n.nums.push(num(7, 1));
    assert_eq!(n.abstract_for_num(7).map(|a| a.id), Some(0));

    // The linked definition lacks level 4; the num's own abstractNum supplies it.
    n.abstracts[0].levels.retain(|l| l.ilvl != 4);
    let mut own = template::default_bullet_levels();
    own.retain(|l| l.ilvl == 4);
    n.abstracts[1].levels = own;
    assert_eq!(
        n.level(7, 4).map(|l| l.num_fmt.clone()),
        Some(NumFmt::Bullet)
    );
    assert_eq!(n.level(7, 0).map(|l| l.text.as_str()), Some("%1."));
}

// --- navigation ---------------------------------------------------------------------------

/// Tiny deterministic generator (no external crates, same sequence on every run).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % n.max(1)
    }
}

fn gen_blocks(rng: &mut Lcg, depth: u32, count: u64) -> Vec<Block> {
    (0..count)
        .map(|i| match rng.next(10) {
            0..=4 => Block::Paragraph(para(&format!("p{depth}-{i}"))),
            5 => Block::Opaque(OpaqueXml::new("<w:altChunk/>")),
            _ if depth >= 3 => Block::Paragraph(para("leaf")),
            _ => {
                let rows = rng.next(4); // 0 rows is malformed but must not break walking
                let mut t = table(Vec::new());
                t.rows = (0..rows)
                    .map(|_| {
                        let cells = rng.next(4); // rows without cells, too
                        Row {
                            props: RowProps::default(),
                            cells: (0..cells)
                                .map(|_| {
                                    let n = rng.next(4); // empty cells: malformed
                                    Cell {
                                        props: CellProps::default(),
                                        blocks: gen_blocks(rng, depth + 1, n),
                                    }
                                })
                                .collect(),
                            extra: Vec::new(),
                            attrs: Vec::new(),
                        }
                    })
                    .collect();
                Block::Table(t)
            }
        })
        .collect()
}

#[test]
fn tree_walk_navigation_matches_paragraph_paths() {
    let mut rng = Lcg(0x5EED);
    let mut deepest = 0;
    let mut total = 0;
    for round in 0..300 {
        let count = rng.next(7);
        let story = Story::from_blocks(gen_blocks(&mut rng, 0, count));
        let all = story.paragraph_paths();
        total += all.len();
        deepest = all
            .iter()
            .map(BlockPath::table_depth)
            .fold(deepest, usize::max);

        assert_eq!(
            story.first_paragraph(),
            all.first().cloned(),
            "round {round}"
        );
        assert_eq!(story.last_paragraph(), all.last().cloned(), "round {round}");
        for (i, path) in all.iter().enumerate() {
            assert_eq!(
                story.next_paragraph(path),
                all.get(i + 1).cloned(),
                "round {round}: next of {path:?}"
            );
            assert_eq!(
                story.prev_paragraph(path),
                i.checked_sub(1).and_then(|j| all.get(j)).cloned(),
                "round {round}: prev of {path:?}"
            );
        }
        // Lexicographic path order is document order.
        for w in all.windows(2) {
            assert!(w[0] < w[1], "round {round}: {:?} !< {:?}", w[0], w[1]);
        }
    }
    // The generator really produced nested tables and plenty of paragraphs.
    assert!(deepest >= 2, "deepest nesting {deepest}");
    assert!(total > 500, "only {total} paragraphs generated");
}

#[test]
fn navigation_rejects_non_paragraph_and_malformed_paths() {
    let nested = table(vec![vec![cell(vec![Block::Paragraph(para("inner"))])]]);
    let story = Story::from_blocks(vec![
        Block::Table(nested),
        Block::Opaque(OpaqueXml::new("<x/>")),
    ]);
    let path = |v: &[u32]| BlockPath(v.to_vec());
    assert_eq!(story.first_paragraph(), Some(path(&[0, 0, 0, 0])));
    assert_eq!(story.last_paragraph(), Some(path(&[0, 0, 0, 0])));
    assert_eq!(story.next_paragraph(&path(&[0, 0, 0, 0])), None);
    assert_eq!(story.prev_paragraph(&path(&[0, 0, 0, 0])), None);
    let bad_paths: [&[u32]; 9] = [
        &[],
        &[0],
        &[1],
        &[9],
        &[0, 0],
        &[0, 0, 0],
        &[0, 5, 0, 0],
        &[0, 0, 0, 0, 0],
        &[u32::MAX],
    ];
    for bad in bad_paths {
        assert_eq!(story.next_paragraph(&path(bad)), None, "{bad:?}");
        assert_eq!(story.prev_paragraph(&path(bad)), None, "{bad:?}");
    }
    let empty = Story::default();
    assert_eq!(
        (empty.first_paragraph(), empty.last_paragraph()),
        (None, None)
    );
}

#[test]
fn cmp_pos_is_document_order_without_walking() {
    let doc = doc_with_blocks(vec![
        Block::Paragraph(para("a")),
        Block::Table(table(vec![
            vec![cell(vec![Block::Paragraph(para("b"))]), cell(Vec::new())],
            vec![cell(vec![Block::Paragraph(para("c"))])],
        ])),
        Block::Paragraph(para("d")),
    ]);
    let paths = doc.body.paragraph_paths();
    for (i, a) in paths.iter().enumerate() {
        for (j, b) in paths.iter().enumerate() {
            let pa = DocPos::new(StoryId::Body, a.clone(), 0);
            let pb = DocPos::new(StoryId::Body, b.clone(), 0);
            assert_eq!(doc.cmp_pos(&pa, &pb), i.cmp(&j), "{a:?} vs {b:?}");
        }
    }
    // Different stories order by story; same paragraph by offset.
    let body = DocPos::body(2, 0);
    let header = DocPos::new(StoryId::HeaderFooter(HfId(0)), BlockPath::top(0), 0);
    assert!(doc.cmp_pos(&body, &header).is_lt());
    assert!(doc.cmp_pos(&body.with_offset(1), &body).is_gt());
    // Positions whose paths are not in the story still order consistently.
    let ghost = DocPos::body(99, 0);
    assert!(doc.cmp_pos(&body, &ghost).is_lt());
    assert!(doc.cmp_pos(&ghost, &body).is_gt());
}

#[test]
fn start_and_end_positions_skip_leading_and_trailing_tables() {
    let doc = doc_with_blocks(vec![
        Block::Table(table(vec![vec![cell(vec![Block::Paragraph(para(
            "first",
        ))])]])),
        Block::Paragraph(para("middle")),
        Block::Table(table(vec![vec![cell(vec![Block::Paragraph(para(
            "last!",
        ))])]])),
    ]);
    assert_eq!(doc.start_pos().path, BlockPath(vec![0, 0, 0, 0]));
    let end = doc.end_pos();
    assert_eq!(end.path, BlockPath(vec![2, 0, 0, 0]));
    assert_eq!(end.offset, 5);
}

#[test]
fn navigation_is_linear_in_long_documents() {
    // 20 000 paragraphs: walking every paragraph forward must not rebuild the path list
    // per step (that would be ~4e8 path allocations and time out).
    let blocks: Vec<Block> = (0..20_000)
        .map(|i| Block::Paragraph(para(&i.to_string())))
        .collect();
    let story = Story::from_blocks(blocks);
    let start = std::time::Instant::now();
    let mut cur = story.first_paragraph();
    let mut steps = 0;
    while let Some(p) = cur {
        steps += 1;
        cur = story.next_paragraph(&p);
    }
    assert_eq!(steps, 20_000);
    assert!(
        start.elapsed() < std::time::Duration::from_secs(5),
        "took {:?}",
        start.elapsed()
    );
}

// --- number formats -----------------------------------------------------------------------

#[test]
fn known_formats_spelled_as_other_render_properly() {
    assert_eq!(format_number(4, &NumFmt::Other("lowerRoman".into())), "iv");
    assert_eq!(
        format_number(28, &NumFmt::Other("upperLetter".into())),
        "BB"
    );
    assert_eq!(format_number(3, &NumFmt::Other("bullet".into())), "");
    assert_eq!(format_number(3, &NumFmt::Other("hex".into())), "3");
    assert_eq!(
        format_number(12, &NumFmt::Other("japaneseCounting".into())),
        "12"
    );
}

#[test]
fn field_switches() {
    let f = format_field_number;
    assert_eq!(f(4, " PAGE   \\* MERGEFORMAT ", None), "4");
    assert_eq!(f(4, " PAGE \\* roman ", None), "iv");
    assert_eq!(f(4, " PAGE \\* ROMAN ", None), "IV");
    assert_eq!(f(4, " PAGE \\* Roman \\* MERGEFORMAT ", None), "IV");
    assert_eq!(f(28, " PAGE \\* alphabetic ", None), "bb");
    assert_eq!(f(28, " PAGE \\* ALPHABETIC ", None), "BB");
    assert_eq!(f(7, " PAGE \\* Arabic ", Some("lowerRoman")), "7");
    assert_eq!(f(7, " PAGE \\* ArabicDash ", None), "- 7 -");
    assert_eq!(f(21, " PAGE \\* Ordinal ", None), "21st");
    assert_eq!(f(21, " PAGE \\* CardText ", None), "twenty-one");
    assert_eq!(f(21, " PAGE \\* OrdText ", None), "twenty-first");
    assert_eq!(f(21, " PAGE \\* CardText \\* Caps ", None), "Twenty-One");
    assert_eq!(
        f(21, " PAGE \\* OrdText \\* FirstCap ", None),
        "Twenty-first"
    );
    assert_eq!(f(21, " PAGE \\* CardText \\* Upper ", None), "TWENTY-ONE");
    assert_eq!(f(4, " PAGE \\* ROMAN \\* Lower ", None), "iv");
    assert_eq!(f(458, " NUMPAGES \\* Hex ", None), "1CA");
    assert_eq!(f(3, " PAGE \\* DollarText ", None), "three and 00/100");
    assert_eq!(f(3, " PAGE \\*roman", None), "iii", "no space after \\*");
    // No numeric switch: the section's pgNumType format applies.
    assert_eq!(f(9, " PAGE ", Some("upperRoman")), "IX");
    assert_eq!(f(9, " PAGE ", Some("decimalZero")), "09");
    // Malformed codes never panic.
    for instr in [
        "",
        "\\*",
        " \\* ",
        "\\*\\*\\*",
        "PAGE \\* \"roman\"",
        "\u{FFFC}\\*é",
    ] {
        let _ = f(1, instr, None);
    }
    assert_eq!(f(2, "PAGE \\* \"roman\"", None), "ii");
}
