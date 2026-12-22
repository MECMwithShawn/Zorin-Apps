//! Structural fuzzing: well-formed but semantically odd WordprocessingML snippets are
//! inserted at random element boundaries. Reading must never panic, and once a package
//! has been written, read -> write must be idempotent.
//!
//! A short run is part of the normal suite; `cargo test -- --ignored fuzz_long` runs a
//! long one.

mod common;

use common::*;

const SNIPPETS: &[&str] = &[
    "<w:r><w:t>x</w:t></w:r>",
    "<w:p/>",
    "<w:tbl/>",
    "<w:tbl><w:tr/></w:tbl>",
    "<w:tc/>",
    "<w:tr><w:tc/></w:tr>",
    r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r>"#,
    r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r>"#,
    r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#,
    r#"<w:fldChar w:fldCharType="begin"/>"#,
    "<w:r><w:instrText> PAGE </w:instrText></w:r>",
    "<w:instrText>NUMPAGES</w:instrText>",
    r#"<w:hyperlink r:id="rIdMissing"><w:r><w:t>l</w:t></w:r></w:hyperlink>"#,
    r#"<w:hyperlink w:anchor="a"><w:hyperlink w:anchor="b"><w:r><w:t>n</w:t></w:r></w:hyperlink></w:hyperlink>"#,
    "<w:sdt><w:sdtContent><w:p/></w:sdtContent></w:sdt>",
    "<w:sdt/>",
    "<w:sdt><w:sdtPr/><w:sdtContent><w:r><w:t>s</w:t></w:r></w:sdtContent></w:sdt>",
    r#"<w:ins w:id="x"/>"#,
    r#"<w:ins w:id="5"><w:del w:id="5"><w:r><w:delText>d</w:delText></w:r></w:del></w:ins>"#,
    r#"<w:bookmarkStart w:id="9" w:name="b"/>"#,
    r#"<w:bookmarkEnd w:id="9"/>"#,
    r#"<w:bookmarkEnd w:id="-3"/>"#,
    "<w:sectPr/>",
    r#"<w:pPr><w:sectPr><w:headerReference w:type="first" r:id="rId9"/></w:sectPr></w:pPr>"#,
    r#"<w:drawing><wp:inline><wp:extent cx="-5" cy="abc"/></wp:inline></w:drawing>"#,
    r#"<w:drawing><wp:inline><wp:extent cx="5" cy="5"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rId7"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#,
    r#"<w:br w:type="page"/>"#,
    r#"<w:br w:clear="all"/>"#,
    r#"<w:sym w:char="zz"/>"#,
    "<w:tab/>",
    r#"<w:numPr><w:numId w:val="99999999999"/></w:numPr>"#,
    r#"<w:tcPr><w:gridSpan w:val="0"/><w:hMerge/></w:tcPr>"#,
    "<w:vMerge/>",
    "<w:customXml><w:p/></w:customXml>",
    r#"<mc:AlternateContent><mc:Choice Requires="wps"/></mc:AlternateContent>"#,
    r#"<w:fldSimple w:instr="PAGE"/>"#,
    r#"<w:fldSimple w:instr="PAGE"><w:r><w:tab/></w:r></w:fldSimple>"#,
    r#"<w:fldSimple w:instr=" IF "><w:fldSimple w:instr="PAGE"/></w:fldSimple>"#,
    r#"<w:r><w:footnoteReference w:id="7"/></w:r>"#,
    r#"<w:r><w:commentReference w:id="1"/></w:r>"#,
    "<w:smartTag><w:r><w:t>s</w:t></w:r></w:smartTag>",
    r#"<w:dir w:val="rtl"><w:r><w:t>r</w:t></w:r></w:dir>"#,
    r#"<w:rPr><w:sz w:val="-1"/><w:color w:val="nothex"/><w:u/></w:rPr>"#,
    r#"<w:pPr><w:spacing w:line="1e400"/><w:ind w:left="NaN"/><w:jc w:val="weird"/></w:pPr>"#,
    "<w:t>\u{FFFC}</w:t>",
    "<w:delText> d </w:delText>",
    r#"<w:permStart w:id="1"/>"#,
    "<m:oMath><m:r><m:t>x</m:t></m:r></m:oMath>",
    r#"<w:tblPr><w:tblW w:w="50%" w:type="pct"/><w:tblLook w:val="04A0"/></w:tblPr>"#,
    r#"<w:trPr><w:trHeight w:val="x"/></w:trPr>"#,
    "<w:tblGrid><w:gridCol/></w:tblGrid>",
    r#"<w:object><v:shape style="width:abc"/></w:object>"#,
    r#"<w:pict><v:shape style="position:absolute;width:10pt;height:10pt"><v:imagedata r:id="rId7"/></v:shape></w:pict>"#,
    "<w:sdt><w:sdtPr/><w:sdtContent><w:tr><w:tc><w:p/></w:tc></w:tr></w:sdtContent></w:sdt>",
    "<w:sdt><w:sdtPr/><w:sdtContent><w:tc><w:p/></w:tc></w:sdtContent></w:sdt>",
    "<w:sdt><w:sdtPr/><w:sdtContent><w:tbl><w:tblGrid/><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl></w:sdtContent></w:sdt>",
    r#"<w:customXml w:element="e"><w:tr><w:tc><w:p/></w:tc></w:tr></w:customXml>"#,
    r#"<w:tblGridChange w:id="3"><w:tblGrid/></w:tblGridChange>"#,
    r#"<w:moveToRangeStart w:id="3" w:name="m"/>"#,
    r#"<w:rPr><w:rPrChange w:id="4"><w:rPr/></w:rPrChange></w:rPr>"#,
];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn mutate(xml: &str, rng: &mut Rng) -> String {
    let body = xml
        .find("<w:body>")
        .map(|i| i + "<w:body>".len())
        .unwrap_or(0);
    let end = xml.rfind("</w:body>").unwrap_or(xml.len());
    let boundaries: Vec<usize> = xml[body..end]
        .match_indices('<')
        .map(|(i, _)| body + i)
        .collect();
    let mut out = xml.to_owned();
    if boundaries.is_empty() {
        return out;
    }
    // Insert from the back so earlier offsets stay valid.
    let mut at: Vec<usize> = (0..1 + rng.below(4))
        .map(|_| boundaries[rng.below(boundaries.len())])
        .collect();
    at.sort_unstable_by(|a, b| b.cmp(a));
    for pos in at {
        let snip = SNIPPETS[rng.below(SNIPPETS.len())];
        out.insert_str(pos, snip);
    }
    out
}

fn run(iterations: usize, seed: u64) {
    let sources = [fixture("minimal-sample.docx"), {
        let (d, _) = aw_docx::read_docx(&fixture("minimal-sample.docx")).unwrap();
        aw_docx::write_docx(&d).unwrap()
    }];
    let mut rng = Rng(seed);
    let mut read_ok = 0usize;
    for i in 0..iterations {
        let src = &sources[i % sources.len()];
        let mut entries = unzip(src);
        let part = if rng.below(5) == 0 {
            "word/footer1.xml"
        } else {
            "word/document.xml"
        };
        let xml = entry_text(&entries, part);
        let mutated = mutate(&xml, &mut rng);
        set_entry(&mut entries, part, mutated.clone().into_bytes());
        let bytes = rezip(&entries);
        let res = std::panic::catch_unwind(|| aw_docx::read_docx(&bytes));
        let Ok(res) = res else {
            panic!("read_docx panicked on:\n{mutated}")
        };
        let Ok((doc, _)) = res else { continue };
        read_ok += 1;
        let out1 = std::panic::catch_unwind(|| aw_docx::write_docx(&doc))
            .unwrap_or_else(|_| panic!("write panicked on:\n{mutated}"))
            .unwrap();
        // A consistent source must give a consistent package (relationships, content
        // types, unique ids, cell and body shape). Inconsistencies inside content we
        // keep verbatim (a snippet inside a drawing) are the source's own.
        if check_package(&bytes).is_ok()
            && let Err(e) = check_package(&out1)
        {
            panic!("written package is inconsistent ({e}) for:\n{mutated}");
        }
        let (doc2, _) = aw_docx::read_docx(&out1)
            .unwrap_or_else(|e| panic!("our own output did not read back ({e}) for:\n{mutated}"));
        let out2 = aw_docx::write_docx(&doc2).unwrap();
        let (doc3, _) = aw_docx::read_docx(&out2).unwrap();
        assert!(
            doc2 == doc3,
            "not a fixpoint after one write for:\n{mutated}\n{}",
            first_difference(&doc2, &doc3)
        );
        assert!(
            out2 == aw_docx::write_docx(&doc3).unwrap(),
            "write is not idempotent for:\n{mutated}"
        );
    }
    assert!(
        read_ok > iterations / 4,
        "most mutations should still be readable ({read_ok}/{iterations})"
    );
}

#[test]
fn fuzz_short() {
    run(150, 0x1234_5678_9ABC_DEF1);
}

#[test]
#[ignore = "long-running fuzz; run with --ignored"]
fn fuzz_long() {
    let seed = std::env::var("AW_FUZZ_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0xDEAD_BEEF_CAFE_F00D);
    let iters = std::env::var("AW_FUZZ_ITERS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5000);
    run(iters, seed);
}
