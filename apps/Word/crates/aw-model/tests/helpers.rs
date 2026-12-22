//! Document helpers: built-in styles on demand, style names, heading levels, tab stop,
//! and the `testing` builders.

use std::sync::Arc;

use aw_model::template::{Paper, new_blank_document};
use aw_model::testing::*;
use aw_model::*;

#[test]
fn ensure_returns_existing_styles_without_copying() {
    let mut doc = new_blank_document(Paper::Letter);
    let before = Arc::clone(&doc.styles);
    assert_eq!(doc.ensure_builtin_style("heading 1"), "Heading1");
    assert_eq!(doc.ensure_builtin_style("Heading 1"), "Heading1");
    assert_eq!(doc.ensure_builtin_style("Normal"), "Normal");
    assert!(
        Arc::ptr_eq(&before, &doc.styles),
        "nothing added, nothing cloned"
    );
}

#[test]
fn ensure_adds_a_builtin_and_its_linked_style_copy_on_write() {
    let doc = new_blank_document(Paper::Letter);
    let mut edited = doc.clone();
    let count = edited.styles.styles.len();
    let id = edited.ensure_builtin_style("heading 4");
    assert_eq!(id, "Heading4");
    let h4 = edited.styles.get("Heading4").unwrap();
    assert_eq!(h4.link.as_deref(), Some("Heading4Char"));
    assert_eq!(
        (h4.based_on.as_deref(), h4.next.as_deref()),
        (Some("Normal"), Some("Normal"))
    );
    let h4c = edited.styles.get("Heading4Char").unwrap();
    assert_eq!(h4c.link.as_deref(), Some("Heading4"));
    assert_eq!(h4c.based_on.as_deref(), Some("DefaultParagraphFont"));
    assert_eq!(edited.styles.styles.len(), count + 2);
    assert!(
        doc.styles.get("Heading4").is_none(),
        "the snapshot is untouched"
    );
    // Idempotent.
    assert_eq!(edited.ensure_builtin_style("Heading4"), "Heading4");
    assert_eq!(edited.styles.styles.len(), count + 2);
}

#[test]
fn ensure_reuses_localised_styles() {
    let mut doc = new_blank_document(Paper::Letter);
    {
        let sheet = Arc::make_mut(&mut doc.styles);
        let h1 = sheet.get_mut("Heading1").unwrap();
        h1.id = "berschrift1".into();
        let n = sheet.get_mut("Normal").unwrap();
        n.id = "Standard".into();
        for s in &mut sheet.styles {
            if s.based_on.as_deref() == Some("Normal") {
                s.based_on = Some("Standard".into());
            }
        }
    }
    assert_eq!(doc.ensure_builtin_style("heading 1"), "berschrift1");
    let id = doc.ensure_builtin_style("Quote");
    assert_eq!(
        doc.styles.get(&id).unwrap().based_on.as_deref(),
        Some("Standard"),
        "references map to the file's own ids"
    );
    // TOC Heading is based on Heading 1: the localised one is reused.
    let id = doc.ensure_builtin_style("TOC Heading");
    assert_eq!(
        doc.styles.get(&id).unwrap().based_on.as_deref(),
        Some("berschrift1")
    );
}

#[test]
fn ensure_adds_dependencies_into_an_empty_sheet() {
    let mut doc = new_blank_document(Paper::Letter);
    *Arc::make_mut(&mut doc.styles) = StyleSheet::default();
    let id = doc.ensure_builtin_style("TOC Heading");
    assert_eq!(id, "TOCHeading");
    for dep in ["Heading1", "Heading1Char", "Normal", "DefaultParagraphFont"] {
        assert!(doc.styles.get(dep).is_some(), "{dep} added");
    }
    assert_eq!(doc.styles.normal_id(), Some("Normal"));
    let r = doc.resolve_run(Some(&id), &RunProps::default(), None);
    assert_eq!(r.font_ascii, "Aptos Display");
}

#[test]
fn ensure_avoids_id_collisions() {
    let mut doc = new_blank_document(Paper::Letter);
    let mut custom = Style::new("Heading4", "My Heading", StyleKind::Paragraph);
    custom.custom = true;
    Arc::make_mut(&mut doc.styles).styles.push(custom);
    let id = doc.ensure_builtin_style("heading 4");
    assert_eq!(id, "Heading41");
    assert_eq!(doc.styles.get(&id).unwrap().name, "heading 4");
    let link = doc.styles.get(&id).unwrap().link.clone().unwrap();
    assert_eq!(
        doc.styles.get(&link).unwrap().link.as_deref(),
        Some(id.as_str()),
        "link points back at the renamed id"
    );
    assert_eq!(
        doc.styles.get("Heading4").unwrap().name,
        "My Heading",
        "user style untouched"
    );
}

#[test]
fn ensure_keeps_one_default_per_kind() {
    let mut doc = new_blank_document(Paper::Letter);
    {
        let sheet = Arc::make_mut(&mut doc.styles);
        let n = sheet.get_mut("Normal").unwrap();
        n.name = "Body".into();
    }
    let id = doc.ensure_builtin_style("Normal");
    assert_eq!(id, "Normal1");
    assert!(!doc.styles.get(&id).unwrap().is_default);
    assert_eq!(doc.styles.normal_id(), Some("Normal"));
}

#[test]
fn ensure_header_uses_the_document_text_width() {
    let mut doc = new_blank_document(Paper::A4);
    Arc::make_mut(&mut doc.styles)
        .styles
        .retain(|s| s.id != "Header" && s.id != "HeaderChar");
    let id = doc.ensure_builtin_style("header");
    let tabs: Vec<Twips> = doc
        .styles
        .get(&id)
        .unwrap()
        .para
        .tabs
        .iter()
        .flatten()
        .map(|t| t.pos)
        .collect();
    assert_eq!(tabs, vec![4513, 9026]);
    assert!(doc.styles.get("HeaderChar").is_some());
}

#[test]
fn ensure_unknown_name_adds_nothing() {
    let mut doc = new_blank_document(Paper::Letter);
    let count = doc.styles.styles.len();
    assert_eq!(doc.ensure_builtin_style("My Fancy Style!"), "MyFancyStyle");
    assert_eq!(doc.ensure_builtin_style("?!"), "Style");
    assert_eq!(doc.styles.styles.len(), count);
}

#[test]
fn style_display_names() {
    let mut doc = new_blank_document(Paper::Letter);
    assert_eq!(doc.paragraph_style_name("Heading1"), "Heading 1");
    assert_eq!(doc.paragraph_style_name("Normal"), "Normal");
    assert_eq!(doc.paragraph_style_name("Header"), "Header");
    assert_eq!(doc.paragraph_style_name("ListParagraph"), "List Paragraph");
    let toc = doc.ensure_builtin_style("toc 2");
    assert_eq!(doc.paragraph_style_name(&toc), "TOC 2");
    let ct = doc.ensure_builtin_style("annotation text");
    assert_eq!(doc.paragraph_style_name(&ct), "Comment Text");
    let cap = doc.ensure_builtin_style("caption");
    assert_eq!(doc.paragraph_style_name(&cap), "Caption");
    Arc::make_mut(&mut doc.styles).styles.push(Style::new(
        "mine",
        "my style",
        StyleKind::Paragraph,
    ));
    assert_eq!(doc.paragraph_style_name("mine"), "My style");
    assert_eq!(doc.paragraph_style_name("Missing"), "Missing");
}

#[test]
fn heading_levels() {
    let doc = doc_with_paragraphs(&["h1", "h2", "body", "direct", "demoted"]);
    let doc = styled(doc, 0, "Heading 1");
    let mut doc = styled(doc, 1, "heading 2");
    body_paragraph_mut(&mut doc, 3).props.outline_lvl = Some(2);
    let p = body_paragraph_mut(&mut doc, 4);
    p.props.style = Some("Heading1".into());
    p.props.outline_lvl = Some(9);
    let levels: Vec<Option<u8>> = (0..5)
        .map(|i| doc.heading_level(body_paragraph(&doc, i)))
        .collect();
    assert_eq!(levels, vec![Some(1), Some(2), None, Some(3), None]);
    let mut doc = styled(doc, 2, "TOC Heading");
    assert_eq!(
        doc.heading_level(body_paragraph(&doc, 2)),
        None,
        "outline level 9 in TOC Heading wins over Heading 1"
    );
    let h9 = apply_style(&mut doc, 2, "heading 9");
    assert_eq!(h9, "Heading9");
    assert_eq!(doc.heading_level(body_paragraph(&doc, 2)), Some(9));
}

#[test]
fn default_tab_stop() {
    let mut doc = new_blank_document(Paper::Letter);
    assert_eq!(doc.default_tab_stop(), 720);
    Arc::make_mut(&mut doc.settings).default_tab_stop = 0;
    assert_eq!(doc.default_tab_stop(), 720);
    Arc::make_mut(&mut doc.settings).default_tab_stop = -5;
    assert_eq!(doc.default_tab_stop(), 720);
    Arc::make_mut(&mut doc.settings).default_tab_stop = 360;
    assert_eq!(doc.default_tab_stop(), 360);
}

#[test]
fn testing_builders() {
    let doc = doc_with_paragraphs(&[]);
    assert_eq!(doc.body.blocks.len(), 1);
    let doc = doc_with_paragraphs(&["a", "", "c"]);
    assert_eq!(doc.body.blocks.len(), 3);
    assert!(body_paragraph(&doc, 1).is_empty());
    doc.check().unwrap();
    let doc = styled(doc, 2, "Title");
    assert_eq!(
        body_paragraph(&doc, 2).props.style.as_deref(),
        Some("Title")
    );
    let doc = with_list(doc, ListKind::Bullet, &[(0, 0), (1, 2)]);
    let item = body_paragraph(&doc, 1);
    assert_eq!(item.props.style.as_deref(), Some("ListParagraph"));
    assert_eq!(item.props.numbering.map(|n| n.ilvl), Some(2));
    assert_eq!(
        list_labels(&doc),
        [Some("\u{F0B7}".into()), Some("\u{F0A7}".into()), None]
    );

    let t = text_table(&[&["a", "b", "c"], &["d"]]);
    let table = t.as_table().unwrap();
    // Insert Table's split (research/GAPS.md A10): remainder to the last columns.
    assert_eq!(table.grid, vec![3116, 3117, 3117]);
    assert_eq!(aw_model::testing::even_grid(9350, 2), vec![4675, 4675]);
    assert_eq!(aw_model::testing::even_grid(9350, 5), vec![1870; 5]);
    assert_eq!(aw_model::testing::even_grid(9350, 0), vec![9350]);
    assert_eq!(aw_model::testing::even_grid(-1, 2), vec![0, 0]);
    assert_eq!(table.props.style.as_deref(), Some("TableGrid"));
    let doc = doc_with_blocks(vec![t]);
    doc.check().unwrap();
    assert_eq!(
        cell(Vec::new()).blocks.len(),
        1,
        "a cell always ends with a paragraph"
    );

    let p = para_with_runs(&[("x", bold()), ("y", bold()), ("z", char_style("Strong"))]);
    assert_eq!(p.spans.len(), 2);
    assert_eq!(p.text, "xyz");
}

#[test]
#[should_panic(expected = "not a paragraph")]
fn testing_builders_report_bad_indices() {
    let doc = doc_with_paragraphs(&["only"]);
    let _ = styled(doc, 3, "Title");
}
