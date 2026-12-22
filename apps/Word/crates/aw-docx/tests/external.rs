//! Validation of written packages by independent consumers. Slow and dependent on
//! system tools, so ignored by default:
//!
//! ```text
//! AW_LO_PROFILE=/path/to/private/lo-profile cargo test -p aw-docx --test external -- --ignored
//! AW_XSD_DIR=/path/to/ooxml-schemas cargo test -p aw-docx --test external -- --ignored
//! ```
//!
//! * LibreOffice (`soffice --headless --convert-to pdf`, private profile) must open
//!   every written document, and `pdfinfo` must report the expected page counts.
//! * `research/docx-fixtures/xsdcheck.py` validates every part against the ISO 29500
//!   Transitional + OPC XSDs (schemas from github.com/dolanmiu/docx/ooxml-schemas).
//!
//! Each test skips with a message when its tools are not installed.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use aw_model::*;
use common::feature_doc::feature_doc;
use common::*;

fn tool(name: &str) -> bool {
    Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {name}"))
        .output()
        .is_ok_and(|o| o.status.success())
}

/// The documents we validate: (file stem, bytes, expected page count or None).
fn documents() -> Vec<(&'static str, Vec<u8>, Option<u32>)> {
    let fixture_rt = {
        let (d, _) = aw_docx::read_docx(&fixture("minimal-sample.docx")).unwrap();
        aw_docx::write_docx(&d).unwrap()
    };
    let reference_rt = {
        let (d, _) = aw_docx::read_docx(&fixture("word365-sample.docx")).unwrap();
        aw_docx::write_docx(&d).unwrap()
    };
    let features = aw_docx::write_docx(&feature_doc()).unwrap();
    let pages = {
        let mut doc = base_doc();
        let mut images = ImageStore::default();
        let png = {
            let e = unzip(&fixture("minimal-sample.docx"));
            Arc::from(entry(&e, "word/media/image1.png"))
        };
        let img = images.add(png, "png");
        doc.images = Arc::new(images);
        doc.body = Story::from_blocks(vec![
            Block::Paragraph(plain("Page one")),
            Block::Paragraph(
                PB::new()
                    .props(ParaProps {
                        page_break_before: Some(true),
                        ..ParaProps::default()
                    })
                    .text("Page two", RunProps::default())
                    .build(),
            ),
            Block::Paragraph(
                PB::new()
                    .props(ParaProps {
                        page_break_before: Some(true),
                        ..ParaProps::default()
                    })
                    .text("Page three", RunProps::default())
                    .obj(
                        InlineObject::Image(InlineImage {
                            image: img,
                            cx: 914_400,
                            cy: 914_400,
                            name: "Picture 1".into(),
                            descr: None,
                            original: None,
                        }),
                        RunProps::default(),
                    )
                    .text("\u{000C}Page four", RunProps::default())
                    .build(),
            ),
        ]);
        aw_docx::write_docx(&doc).unwrap()
    };
    vec![
        ("fixture-roundtrip", fixture_rt, Some(2)),
        ("reference-roundtrip", reference_rt, Some(1)),
        ("features", features, None),
        ("four-pages", pages, Some(4)),
        ("preserved", preserved(), None),
        ("table-controls", table_controls(), None),
        (
            "template",
            aw_docx::write_docx(&aw_docx::import_plain_text(
                "Hello\tworld\nSecond paragraph",
            ))
            .unwrap(),
            Some(1),
        ),
    ]
}

/// The fixture with constructs we keep but do not model: complex and nested fields,
/// a form field, content controls, a smart tag, a text box in mc:AlternateContent,
/// moves and formatting revisions, and a comment.
fn preserved() -> Vec<u8> {
    let mut entries = unzip(&fixture("minimal-sample.docx"));
    let body = concat!(
        r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/><w:docPartUnique/></w:docPartObj></w:sdtPr><w:sdtContent>"#,
        r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o "1-3" \h \z \u </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>"#,
        r#"<w:hyperlink w:anchor="_Ref1" w:history="1"><w:r><w:t>Heading one</w:t></w:r><w:r><w:tab/></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGEREF _Ref1 \h </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:hyperlink></w:p>"#,
        r#"<w:p><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent></w:sdt>"#,
        r#"<w:p><w:r><w:t xml:space="preserve">Dear </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> IF </w:instrText></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> MERGEFIELD Gender </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>«Gender»</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:instrText xml:space="preserve"> = "F" "Ms" "Mr" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Mr</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#,
        r#"<w:r><w:t xml:space="preserve"> </w:t></w:r><w:sdt><w:sdtPr><w:alias w:val="Name"/><w:tag w:val="name"/></w:sdtPr><w:sdtContent><w:r><w:t>Ada</w:t></w:r></w:sdtContent></w:sdt>"#,
        r#"<w:smartTag w:uri="urn:schemas-microsoft-com:office:smarttags" w:element="place"><w:r><w:t xml:space="preserve"> of Paris</w:t></w:r></w:smartTag>"#,
        r#"<w:commentRangeStart w:id="0"/><w:r><w:t xml:space="preserve"> (see note)</w:t></w:r><w:commentRangeEnd w:id="0"/><w:r><w:commentReference w:id="0"/></w:r>"#,
        r#"<w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="Check1"/><w:enabled/><w:checkBox><w:sizeAuto/><w:default w:val="1"/></w:checkBox></w:ffData></w:fldChar></w:r><w:r><w:instrText xml:space="preserve"> FORMCHECKBOX </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#,
        r#"<w:p><w:moveFrom w:id="40" w:author="B"><w:r><w:t xml:space="preserve">Moved away </w:t></w:r></w:moveFrom><w:r><w:rPr><w:b/><w:rPrChange w:id="41" w:author="B"><w:rPr/></w:rPrChange></w:rPr><w:t>Formatting changed</w:t></w:r><w:moveTo w:id="42" w:author="B"><w:r><w:t xml:space="preserve"> moved here</w:t></w:r></w:moveTo>"#,
        r#"<w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="251659264" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV><wp:extent cx="1828800" cy="457200"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapSquare wrapText="bothSides"/><wp:docPr id="100" name="Text Box 1"/><wp:cNvGraphicFramePr/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>Text box</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice>"#,
        r#"<mc:Fallback><w:pict><v:shape style="position:absolute;width:144pt;height:36pt" coordsize="21600,21600"><v:textbox><w:txbxContent><w:p><w:r><w:t>Text box</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p>"#,
    );
    let xml = entry_text(&entries, "word/document.xml").replacen(
        "<w:body>",
        &format!("<w:body>{body}"),
        1,
    );
    set_entry(&mut entries, "word/document.xml", xml.into_bytes());
    set_entry(
        &mut entries,
        "word/comments.xml",
        common::feature_doc::COMMENTS_XML.as_bytes().to_vec(),
    );
    let rels = entry_text(&entries, "word/_rels/document.xml.rels").replace(
        "</Relationships>",
        r#"<Relationship Id="rId99" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="comments.xml"/></Relationships>"#,
    );
    set_entry(
        &mut entries,
        "word/_rels/document.xml.rels",
        rels.into_bytes(),
    );
    let ct = entry_text(&entries, "[Content_Types].xml").replace(
        "</Types>",
        r#"<Override PartName="/word/comments.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"/></Types>"#,
    );
    set_entry(&mut entries, "[Content_Types].xml", ct.into_bytes());
    let (doc, report) = aw_docx::read_docx(&rezip(&entries)).unwrap();
    assert!(report.has_comments && report.has_tracked_changes && report.has_unsupported_objects);
    let out = aw_docx::write_docx(&doc).unwrap();
    round_trip(&out);
    out
}

/// The fixture with content controls and custom XML around a whole table, around
/// rows and around a cell, and a control whose content starts with a table.
fn table_controls() -> Vec<u8> {
    let tbl = r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="4675"/><w:gridCol w:w="4675"/></w:tblGrid>"#;
    let body = format!(
        concat!(
            r#"<w:sdt><w:sdtPr><w:alias w:val="OnlyTable"/><w:id w:val="11"/></w:sdtPr><w:sdtContent>{tbl}<w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl></w:sdtContent></w:sdt>"#,
            r#"<w:sdt><w:sdtPr><w:alias w:val="TableFirst"/><w:id w:val="12"/></w:sdtPr><w:sdtContent>{tbl}<w:tr><w:tc><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl><w:p><w:r><w:t>b</w:t></w:r></w:p></w:sdtContent></w:sdt>"#,
            r#"{tbl}<w:sdt><w:sdtPr><w:alias w:val="Rows"/><w:id w:val="13"/><w15:repeatingSection/></w:sdtPr><w:sdtContent><w:tr><w:tc><w:p><w:r><w:t>r1</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>r2</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr></w:sdtContent></w:sdt>"#,
            r#"<w:tr><w:tc><w:p/></w:tc><w:sdt><w:sdtPr><w:alias w:val="Cell"/><w:id w:val="14"/></w:sdtPr><w:sdtContent><w:tc><w:p><w:r><w:t>c</w:t></w:r></w:p></w:tc></w:sdtContent></w:sdt></w:tr>"#,
            r#"<w:customXml w:uri="urn:x" w:element="item"><w:tr><w:tc><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr></w:customXml></w:tbl><w:p/>"#,
        ),
        tbl = tbl
    );
    let mut entries = unzip(&fixture("minimal-sample.docx"));
    let xml = entry_text(&entries, "word/document.xml").replacen(
        "<w:body>",
        &format!("<w:body>{body}"),
        1,
    );
    set_entry(&mut entries, "word/document.xml", xml.into_bytes());
    let (doc, _) = aw_docx::read_docx(&rezip(&entries)).unwrap();
    let out = aw_docx::write_docx(&doc).unwrap();
    round_trip(&out);
    out
}

fn write_all(dir: &Path) -> Vec<(PathBuf, Option<u32>)> {
    documents()
        .into_iter()
        .map(|(stem, bytes, pages)| {
            let p = dir.join(format!("{stem}.docx"));
            std::fs::write(&p, bytes).unwrap();
            (p, pages)
        })
        .collect()
}

#[test]
#[ignore = "needs LibreOffice and poppler-utils; slow"]
fn libreoffice_opens_written_documents() {
    if !tool("soffice") || !tool("pdfinfo") {
        eprintln!("skipping: soffice or pdfinfo not installed");
        return;
    }
    let dir = out_dir("libreoffice");
    let docs = write_all(&dir);
    let profile = std::env::var("AW_LO_PROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| dir.join("lo-profile"));
    let mut cmd = Command::new("soffice");
    cmd.arg(format!(
        "-env:UserInstallation=file://{}",
        profile.display()
    ))
    .arg("--headless")
    .arg("--convert-to")
    .arg("pdf")
    .arg("--outdir")
    .arg(&dir);
    for (p, _) in &docs {
        cmd.arg(p);
    }
    let out = cmd.output().expect("run soffice");
    assert!(
        out.status.success(),
        "soffice failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    for (p, expected) in &docs {
        let pdf = p.with_extension("pdf");
        assert!(pdf.exists(), "LibreOffice did not convert {}", p.display());
        let info = Command::new("pdfinfo").arg(&pdf).output().expect("pdfinfo");
        let text = String::from_utf8_lossy(&info.stdout);
        let pages: u32 = text
            .lines()
            .find_map(|l| l.strip_prefix("Pages:"))
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or_else(|| panic!("no page count for {}: {text}", pdf.display()));
        eprintln!("{}: {pages} page(s)", pdf.display());
        match expected {
            Some(n) => assert_eq!(pages, *n, "{}", pdf.display()),
            None => assert!(pages >= 2, "{}", pdf.display()),
        }
        if tool("pdftotext") {
            let t = Command::new("pdftotext")
                .arg("-layout")
                .arg(&pdf)
                .arg("-")
                .output()
                .expect("pdftotext");
            let t = String::from_utf8_lossy(&t.stdout).into_owned();
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let must: &[&str] = match stem {
                "fixture-roundtrip" => &[
                    "Axentra Word sample",
                    "Header (right)",
                    "Page 1 of 2",
                    "A1:A2 merged",
                    "Numbered one.a",
                ],
                "reference-roundtrip" => &["Axentra Word study", "Numbered two"],
                "template" => &["Hello", "world", "Second paragraph"],
                "table-controls" => &["r1", "r2", "Axentra Word sample"],
                "preserved" => &[
                    "Heading one",
                    "Dear Mr Ada of Paris (see note)",
                    "Formatting changed",
                    "Text box",
                    "Axentra Word sample",
                ],
                "features" => &[
                    "RICH spaced",
                    "Visit example and the top.",
                    "Contents line",
                    "End of section one",
                    "The end",
                    "First header",
                    "A footnote.",
                    "An endnote.",
                    "Name: Ada.",
                ],
                _ => &["Page one", "Page four"],
            };
            for m in must {
                assert!(t.contains(m), "{stem}: '{m}' not in the PDF text:\n{t}");
            }
        }
    }
}

#[test]
#[ignore = "needs python3-lxml and the OOXML XSDs (AW_XSD_DIR)"]
fn written_documents_pass_the_transitional_schemas() {
    let Ok(schemas) = std::env::var("AW_XSD_DIR") else {
        eprintln!("skipping: set AW_XSD_DIR to the ooxml-schemas directory");
        return;
    };
    if !tool("python3") {
        eprintln!("skipping: python3 not installed");
        return;
    }
    let script =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../research/docx-fixtures/xsdcheck.py");
    if !script.exists() {
        eprintln!("skipping: {} not found", script.display());
        return;
    }
    let dir = out_dir("xsd");
    for (p, _) in write_all(&dir) {
        let out = Command::new("python3")
            .arg("-I")
            .arg(&script)
            .arg(&schemas)
            .arg(&p)
            .output()
            .expect("run xsdcheck");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        eprintln!("{}:\n{text}", p.display());
        assert!(
            text.contains("total schema errors: 0"),
            "{}:\n{text}{}",
            p.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// One table per built-in gallery table style (header row, two bands), added the way the
/// Table Design gallery applies them; and a footnote marked with a custom "*".
fn styled_tables_and_custom_mark() -> (Vec<u8>, Vec<u8>) {
    use aw_model::testing::{doc_with_blocks, text_table};
    let styles = aw_model::template::BUILTIN_TABLE_STYLES;
    let mut blocks = Vec::new();
    for (_, name) in styles {
        blocks.push(text_table(&[
            &[name, "Head"],
            &["Band one", "x"],
            &["Band two", "y"],
        ]));
        blocks.push(Block::Paragraph(plain("")));
    }
    let mut d = doc_with_blocks(blocks);
    for (k, (id, _)) in styles.iter().enumerate() {
        let sid = d.ensure_builtin_style(id);
        if let Block::Table(t) = Arc::make_mut(&mut d.body.blocks[2 * k]) {
            t.props.style = Some(sid);
        }
    }
    let tables = aw_docx::write_docx(&d).unwrap();
    let sup = RunProps {
        vert_align: Some(VertAlign::Superscript),
        ..RunProps::default()
    };
    let mut m = doc_with_blocks(vec![Block::Paragraph(
        PB::new()
            .text("Footnote ref i custom mark ", RunProps::default())
            .obj(
                InlineObject::Opaque {
                    xml: op(
                        r#"<w:footnoteReference w:customMarkFollows="1" w:id="1"/>"#,
                        &[("w", aw_model::template::W_NS)],
                        None,
                    ),
                    fallback_image: None,
                    anchored: false,
                    drawing: Default::default(),
                },
                sup.clone(),
            )
            .text("*", sup)
            .build(),
    )]);
    m.footnotes = vec![Note {
        id: NoteId(1),
        kind: NoteKind::Footnote,
        special: None,
        story: Story::from_blocks(vec![Block::Paragraph(plain("The note."))]),
    }];
    (tables, aw_docx::write_docx(&m).unwrap())
}

#[test]
#[ignore = "needs LibreOffice; slow"]
fn libreoffice_shows_built_in_table_styles_and_custom_marks() {
    if !tool("soffice") {
        eprintln!("skipping: soffice not installed");
        return;
    }
    let dir = out_dir("libreoffice-styles");
    let (tables, mark) = styled_tables_and_custom_mark();
    let tables_path = dir.join("table-styles.docx");
    let mark_path = dir.join("custom-mark.docx");
    std::fs::write(&tables_path, tables).unwrap();
    std::fs::write(&mark_path, mark).unwrap();
    let profile = std::env::var("AW_LO_PROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| dir.join("lo-profile"));
    let convert = |to: &str, file: &Path| {
        let out = Command::new("soffice")
            .arg(format!(
                "-env:UserInstallation=file://{}",
                profile.display()
            ))
            .arg("--headless")
            .arg("--convert-to")
            .arg(to)
            .arg("--outdir")
            .arg(&dir)
            .arg(file)
            .output()
            .expect("run soffice");
        assert!(
            out.status.success(),
            "soffice failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    // LibreOffice applies the styles' definitions: the header fills and the bands.
    convert("html", &tables_path);
    let html = std::fs::read_to_string(dir.join("table-styles.html"))
        .expect("LibreOffice wrote HTML")
        .to_ascii_lowercase();
    for fill in ["156082", "c1e4f5", "83caeb", "e97132", "f2f2f2"] {
        assert!(
            html.contains(fill),
            "#{fill} not in LibreOffice's HTML:\n{html}"
        );
    }
    // The custom mark is the reference's mark, not an extra number before it.
    convert("txt:Text (encoded):UTF8", &mark_path);
    let txt = std::fs::read_to_string(dir.join("custom-mark.txt")).expect("text");
    assert!(txt.contains("custom mark *"), "{txt}");
    for wrong in ["mark i*", "mark ii*", "mark 1*", "mark 2*"] {
        assert!(!txt.contains(wrong), "{txt}");
    }
}
