//! List labels: Word's counter semantics (shared per abstractNum, startOverride on first
//! use, deeper levels reset, lvlRestart, isLgl, %N substitution, bullets).

use aw_model::template::{add_bullet_list, add_numbered_list};
use aw_model::testing::{
    ListKind, doc_with_blocks, doc_with_paragraphs, list_labels, para, text_table, with_list,
};
use aw_model::*;

/// Labels for a sequence of (num_id, ilvl) paragraphs, one counter set.
fn run(numbering: &Numbering, items: &[(u32, u8)]) -> Vec<String> {
    let mut c = ListCounters::new();
    items
        .iter()
        .map(|&(n, l)| {
            c.next_label(numbering, n, l)
                .map(|l| l.text)
                .unwrap_or_else(|| "-".into())
        })
        .collect()
}

fn numbered() -> (Numbering, u32) {
    let mut n = Numbering::default();
    let id = add_numbered_list(&mut n);
    (n, id)
}

fn level_mut(n: &mut Numbering, abstract_id: u32, ilvl: u8) -> &mut Level {
    n.abstracts
        .iter_mut()
        .find(|a| a.id == abstract_id)
        .and_then(|a| a.levels.iter_mut().find(|l| l.ilvl == ilvl))
        .unwrap()
}

#[test]
fn simple_numbered_list() {
    let (n, id) = numbered();
    assert_eq!(run(&n, &[(id, 0), (id, 0), (id, 0)]), ["1.", "2.", "3."]);
}

#[test]
fn nested_levels_use_their_own_formats_and_reset() {
    let (n, id) = numbered();
    let got = run(
        &n,
        &[
            (id, 0),
            (id, 1),
            (id, 1),
            (id, 2),
            (id, 2),
            (id, 1),
            (id, 2),
            (id, 0),
            (id, 1),
            (id, 3),
            (id, 4),
            (id, 5),
        ],
    );
    assert_eq!(
        got,
        [
            "1.", "a.", "b.", "i.", "ii.", "c.", "i.", "2.", "a.", "1.", "a.", "i."
        ]
    );
}

#[test]
fn label_metadata() {
    let (n, id) = numbered();
    let mut c = ListCounters::new();
    let l0 = c.next_label(&n, id, 0).unwrap();
    assert_eq!((l0.jc, l0.suffix), (Justify::Left, LevelSuffix::Tab));
    let l2 = c.next_label(&n, id, 2).unwrap();
    assert_eq!(l2.jc, Justify::Right, "roman levels are right-aligned");
    assert!(l2.run.is_empty());
}

#[test]
fn bullets_return_lvl_text_verbatim() {
    let mut n = Numbering::default();
    let id = add_bullet_list(&mut n);
    let got = run(&n, &(0..9).map(|l| (id, l)).collect::<Vec<_>>());
    assert_eq!(
        got,
        [
            "\u{F0B7}", "o", "\u{F0A7}", "\u{F0B7}", "o", "\u{F0A7}", "\u{F0B7}", "o", "\u{F0A7}"
        ]
    );
    let mut c = ListCounters::new();
    let l = c.next_label(&n, id, 0).unwrap();
    assert_eq!(l.run.fonts.unwrap().ascii.as_deref(), Some("Symbol"));
}

#[test]
fn bullet_with_percent_text_is_not_substituted() {
    let mut n = Numbering::default();
    let id = add_bullet_list(&mut n);
    level_mut(&mut n, 0, 0).text = "%1".into();
    assert_eq!(run(&n, &[(id, 0)]), ["%1"]);
}

#[test]
fn restart_numbering_with_start_override() {
    let (mut n, id) = numbered();
    let abstract_id = n.num(id).unwrap().abstract_id;
    // Word's Restart Numbering: a new num on the same abstractNum with startOverride 1.
    let restart = n.next_num_id();
    n.nums.push(Num {
        id: restart,
        abstract_id,
        overrides: vec![LevelOverride {
            ilvl: 0,
            start_override: Some(1),
            level: None,
        }],
        extra: Vec::new(),
    });
    let got = run(
        &n,
        &[
            (id, 0),
            (id, 0),
            (id, 0),
            (restart, 0),
            (restart, 1),
            (restart, 0),
            (restart, 0),
        ],
    );
    assert_eq!(got, ["1.", "2.", "3.", "1.", "a.", "2.", "3."]);
    // Counters are shared per abstractNum: the old num continues the restarted count.
    let got = run(&n, &[(id, 0), (id, 0), (restart, 0), (id, 0)]);
    assert_eq!(got, ["1.", "2.", "1.", "2."]);
}

#[test]
fn start_override_sets_the_first_value_and_restarts() {
    let (mut n, id) = numbered();
    let abstract_id = n.num(id).unwrap().abstract_id;
    let five = n.next_num_id();
    n.nums.push(Num {
        id: five,
        abstract_id,
        overrides: vec![
            LevelOverride {
                ilvl: 0,
                start_override: Some(5),
                level: None,
            },
            LevelOverride {
                ilvl: 1,
                start_override: Some(3),
                level: None,
            },
        ],
        extra: Vec::new(),
    });
    let got = run(&n, &[(five, 0), (five, 1), (five, 1), (five, 0), (five, 1)]);
    assert_eq!(
        got,
        ["5.", "c.", "d.", "6.", "c."],
        "the overridden start is used on every restart"
    );
}

#[test]
fn level_start_values() {
    let (mut n, id) = numbered();
    level_mut(&mut n, 0, 0).start = Some(0);
    level_mut(&mut n, 0, 1).start = None;
    assert_eq!(
        run(&n, &[(id, 0), (id, 0), (id, 1)]),
        ["0.", "1.", "0."],
        "lowerLetter 0 falls back to decimal"
    );
}

#[test]
fn separate_lists_count_separately() {
    let mut n = Numbering::default();
    let a = add_numbered_list(&mut n);
    let b = add_numbered_list(&mut n);
    assert_eq!(
        run(&n, &[(a, 0), (a, 0), (b, 0), (a, 0), (b, 0)]),
        ["1.", "2.", "1.", "3.", "2."]
    );
}

#[test]
fn lvl_restart_never() {
    let (mut n, id) = numbered();
    level_mut(&mut n, 0, 1).restart = Some(0);
    assert_eq!(
        run(&n, &[(id, 0), (id, 1), (id, 0), (id, 1)]),
        ["1.", "a.", "2.", "b."]
    );
}

#[test]
fn lvl_restart_after_a_higher_level_only() {
    let (mut n, id) = numbered();
    // Level 3 (ilvl 2) restarts only after level 1 (ilvl 0), not after level 2 (ilvl 1).
    level_mut(&mut n, 0, 2).restart = Some(1);
    let got = run(
        &n,
        &[
            (id, 0),
            (id, 1),
            (id, 2),
            (id, 1),
            (id, 2),
            (id, 0),
            (id, 1),
            (id, 2),
        ],
    );
    assert_eq!(got, ["1.", "a.", "i.", "b.", "ii.", "2.", "a.", "i."]);
}

fn outline(n: &mut Numbering, abstract_id: u32) {
    for l in 0..9u8 {
        let lvl = level_mut(n, abstract_id, l);
        lvl.num_fmt = NumFmt::Decimal;
        lvl.text = (1..=l + 1).map(|k| format!("%{k}.")).collect();
    }
}

#[test]
fn multi_level_text() {
    let (mut n, id) = numbered();
    outline(&mut n, 0);
    let got = run(&n, &[(id, 0), (id, 1), (id, 1), (id, 2), (id, 0), (id, 1)]);
    assert_eq!(got, ["1.", "1.1.", "1.2.", "1.2.1.", "2.", "2.1."]);
}

#[test]
fn skipped_levels_show_their_start_value() {
    let (mut n, id) = numbered();
    outline(&mut n, 0);
    assert_eq!(
        run(&n, &[(id, 2), (id, 1), (id, 0)]),
        ["1.1.1.", "1.1.", "1."]
    );
}

#[test]
fn referenced_levels_use_their_own_format_unless_legal() {
    let (mut n, id) = numbered();
    level_mut(&mut n, 0, 0).num_fmt = NumFmt::UpperRoman;
    level_mut(&mut n, 0, 1).text = "%1.%2".into();
    level_mut(&mut n, 0, 1).num_fmt = NumFmt::LowerLetter;
    assert_eq!(run(&n, &[(id, 0), (id, 0), (id, 1)]), ["I.", "II.", "II.a"]);
    level_mut(&mut n, 0, 1).is_legal = true;
    assert_eq!(
        run(&n, &[(id, 0), (id, 0), (id, 1)]),
        ["I.", "II.", "2.1"],
        "isLgl: all decimal"
    );
}

#[test]
fn none_format_still_counts() {
    let (mut n, id) = numbered();
    level_mut(&mut n, 0, 0).num_fmt = NumFmt::None;
    level_mut(&mut n, 0, 1).text = "%1-%2".into();
    level_mut(&mut n, 0, 1).num_fmt = NumFmt::Decimal;
    assert_eq!(run(&n, &[(id, 0), (id, 0), (id, 1)]), [".", ".", "-1"]);
    level_mut(&mut n, 0, 0).num_fmt = NumFmt::Decimal;
    level_mut(&mut n, 0, 0).text = String::new();
    assert_eq!(
        run(&n, &[(id, 0), (id, 0), (id, 1)]),
        ["", "", "2-1"],
        "empty lvlText: no label, still counts"
    );
}

#[test]
fn literal_percent_and_odd_text() {
    let (mut n, id) = numbered();
    level_mut(&mut n, 0, 0).text = "%0 %% 100% (%1) %x".into();
    assert_eq!(run(&n, &[(id, 0)]), ["%0 %% 100% (1) %x"]);
    level_mut(&mut n, 0, 0).text = "Article %1\u{00A0}—".into();
    assert_eq!(run(&n, &[(id, 0)]), ["Article 1\u{00A0}—"]);
}

#[test]
fn level_override_replaces_the_definition() {
    let (mut n, _) = numbered();
    let mut lvl = n.abstracts[0].levels[0].clone();
    lvl.num_fmt = NumFmt::UpperLetter;
    lvl.text = "(%1)".into();
    let custom = n.next_num_id();
    n.nums.push(Num {
        id: custom,
        abstract_id: 0,
        overrides: vec![LevelOverride {
            ilvl: 0,
            start_override: None,
            level: Some(lvl),
        }],
        extra: Vec::new(),
    });
    assert_eq!(
        run(&n, &[(custom, 0), (custom, 0), (custom, 1)]),
        ["(A)", "(B)", "a."]
    );
    assert_eq!(n.level(custom, 0).map(|l| l.text.as_str()), Some("(%1)"));
}

#[test]
fn num_style_link_shares_the_linked_definition() {
    let (mut n, id) = numbered();
    n.abstracts[0].style_link = Some("MyList".into());
    let linked_abstract = n.next_abstract_id();
    n.abstracts.push(AbstractNum {
        id: linked_abstract,
        nsid: None,
        multi_level_type: Some("multilevel".into()),
        tmpl: None,
        name: None,
        style_link: None,
        num_style_link: Some("MyList".into()),
        levels: Vec::new(),
        extra: Vec::new(),
    });
    let via_style = n.next_num_id();
    n.nums.push(Num {
        id: via_style,
        abstract_id: linked_abstract,
        overrides: Vec::new(),
        extra: Vec::new(),
    });
    assert_eq!(
        n.level(via_style, 1).map(|l| l.num_fmt.clone()),
        Some(NumFmt::LowerLetter)
    );
    assert_eq!(n.abstract_for_num(via_style).map(|a| a.id), Some(0));
    assert_eq!(
        run(&n, &[(id, 0), (via_style, 0), (via_style, 1), (id, 0)]),
        ["1.", "2.", "a.", "3."]
    );
}

#[test]
fn num_style_link_cycles_and_dangling_links_terminate() {
    let mut n = Numbering::default();
    for (id, link, style) in [(0, Some("A"), Some("B")), (1, Some("B"), Some("A"))] {
        n.abstracts.push(AbstractNum {
            id,
            nsid: None,
            multi_level_type: None,
            tmpl: None,
            name: None,
            style_link: style.map(Into::into),
            num_style_link: link.map(Into::into),
            levels: Vec::new(),
            extra: Vec::new(),
        });
    }
    n.nums.push(Num {
        id: 1,
        abstract_id: 0,
        overrides: Vec::new(),
        extra: Vec::new(),
    });
    assert!(n.resolve_abstract(0).is_some());
    assert_eq!(run(&n, &[(1, 0)]), ["-"], "no levels anywhere: no label");
}

#[test]
fn invalid_references_give_no_label() {
    let (n, id) = numbered();
    let mut c = ListCounters::new();
    assert!(c.next_label(&n, 0, 0).is_none());
    assert!(c.next_label(&n, 999, 0).is_none());
    assert!(c.next_label(&n, id, 9).is_none());
    assert!(c.next_label(&n, id, 255).is_none());
    let mut broken = n.clone();
    broken.nums[0].abstract_id = 42;
    assert!(c.next_label(&broken, id, 0).is_none());
    // A counter at the maximum saturates instead of overflowing.
    let mut c = ListCounters::new();
    c.counters.insert(
        0,
        [
            Some(u32::MAX),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        ],
    );
    c.started_nums.insert(id);
    assert_eq!(
        c.next_label(&n, id, 0).unwrap().text,
        format!("{}.", u32::MAX)
    );
}

#[test]
fn document_walk_with_style_paragraphs_and_tables() {
    let doc = doc_with_paragraphs(&["one", "two", "not a list", "three", "sub"]);
    let doc = with_list(doc, ListKind::Numbered, &[(0, 0), (1, 0), (3, 0), (4, 1)]);
    assert_eq!(
        list_labels(&doc),
        [
            Some("1.".into()),
            Some("2.".into()),
            None,
            Some("3.".into()),
            Some("a.".into())
        ]
    );

    // Items inside a table cell count in document order.
    let mut doc = doc_with_blocks(vec![
        aw_model::Block::Paragraph(para("before")),
        text_table(&[&["cell a", "cell b"]]),
        aw_model::Block::Paragraph(para("after")),
    ]);
    let num_id = add_numbered_list(std::sync::Arc::make_mut(&mut doc.numbering));
    for path in doc.body.paragraph_paths() {
        let p = doc.body.paragraph_mut(&path).unwrap();
        p.props.numbering = Some(NumRef { num_id, ilvl: 0 });
    }
    assert_eq!(
        list_labels(&doc),
        [
            Some("1.".into()),
            Some("2.".into()),
            Some("3.".into()),
            Some("4.".into())
        ]
    );
}

#[test]
fn bullets_in_a_document() {
    let doc = doc_with_paragraphs(&["a", "b"]);
    let doc = with_list(doc, ListKind::Bullet, &[(0, 0), (1, 1)]);
    assert_eq!(
        list_labels(&doc),
        [Some("\u{F0B7}".into()), Some("o".into())]
    );
    let p = doc.resolve_para(&doc.body.blocks[1].as_paragraph().unwrap().props, None);
    assert_eq!((p.ind_left, p.ind_first), (1440, -360));
}
