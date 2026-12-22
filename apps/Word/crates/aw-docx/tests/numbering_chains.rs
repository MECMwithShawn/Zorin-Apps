//! A crafted numbering part does not stall list paragraphs (audit 2026-11-29): 20,000
//! abstractNums chained by `numStyleLink` (about 2 MB of XML) made each numbered
//! paragraph cost over a second, so a few hundred of them froze the window.

mod common;

use std::time::{Duration, Instant};

use common::*;

#[test]
fn a_long_num_style_link_chain_opens_and_numbers_quickly() {
    const CHAIN: usize = 20_000;
    const PARAGRAPHS: usize = 500;
    let mut num = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:numbering xmlns:w="{W}">"#
    );
    for i in 0..CHAIN {
        num.push_str(&format!(
            r#"<w:abstractNum w:abstractNumId="{i}"><w:styleLink w:val="S{i}"/>"#
        ));
        if i + 1 < CHAIN {
            num.push_str(&format!(r#"<w:numStyleLink w:val="S{}"/>"#, i + 1));
        }
        if i == 0 {
            num.push_str(r#"<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>"#);
        }
        num.push_str("</w:abstractNum>");
    }
    num.push_str(r#"<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#);
    assert!(num.len() > 2_000_000, "{}", num.len());
    let mut entries = unzip(&fixture("minimal-sample.docx"));
    set_entry(&mut entries, "word/numbering.xml", num.into_bytes());
    let p = r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>x</w:t></w:r></w:p>"#;
    let xml = entry_text(&entries, "word/document.xml").replacen(
        "<w:body>",
        &format!("<w:body>{}", p.repeat(PARAGRAPHS)),
        1,
    );
    set_entry(&mut entries, "word/document.xml", xml.into_bytes());
    let (doc, _) = aw_docx::read_docx(&rezip(&entries)).expect("opens");
    assert_eq!(doc.numbering.abstracts.len(), CHAIN);

    // Resolve and number every paragraph, as layout does.
    let start = Instant::now();
    let labels = aw_model::testing::list_labels(&doc);
    let took = start.elapsed();
    assert!(
        took < Duration::from_secs(20),
        "{PARAGRAPHS} list paragraphs took {took:?}"
    );
    let expected: Vec<Option<String>> = (1..=PARAGRAPHS).map(|i| Some(format!("{i}."))).collect();
    assert_eq!(labels[..PARAGRAPHS], expected[..]);
}
