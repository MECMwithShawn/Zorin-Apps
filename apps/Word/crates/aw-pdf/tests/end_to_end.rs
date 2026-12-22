//! Model -> aw-layout -> PDF, checked with poppler-utils.

mod common;

use aw_layout::{LayoutOptions, Layouter};
use aw_model::ImageId;
use aw_pdf::{PdfDateTime, PdfOptions, export_pdf};
use common::*;

fn normalise(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn model_paragraphs_lay_out_and_export() {
    if carlito().is_none() {
        return;
    }
    let mut doc = aw_model::testing::doc_with_paragraphs(&[
        "Axentra Word end-to-end export.",
        "A second paragraph that is long enough to wrap onto another line when it is laid out on a Letter page with one-inch margins, so the PDF shows wrapped text.",
        "Heading",
    ]);
    aw_model::testing::apply_style(&mut doc, 2, "Heading 1");
    let fonts = fonts();
    let layout = Layouter::new().layout(&doc, fonts, &LayoutOptions::default());
    assert!(!layout.pages.is_empty());
    let opts = PdfOptions {
        bookmarks: true,
        creation_date: Some(PdfDateTime::new(2026, 10, 21)),
        ..PdfOptions::default()
    };
    let bytes = export_pdf(&layout, &doc, fonts, &opts).expect("export");
    let path = write_pdf("e2e-model", &bytes);
    let Some(text) = tool("pdftotext", &[s(&path), "-"]) else {
        return;
    };
    let text = normalise(&text);
    for p in [
        "Axentra Word end-to-end export.",
        "A second paragraph that is long enough",
        "with one-inch margins, so the PDF shows wrapped text.",
        "Heading",
    ] {
        assert!(text.contains(p), "{p:?} missing from {text:?}");
    }
    let info = tool("pdfinfo", &[s(&path)]).unwrap();
    assert!(info.contains("612 x 792 pts (letter)"), "{info}");
    let fonts_out = tool("pdffonts", &[s(&path)]).unwrap();
    assert!(
        fonts_out
            .lines()
            .skip(2)
            .all(|l| l.trim().is_empty() || l.contains(" yes yes yes ")),
        "{fonts_out}"
    );
    if !layout.headings.is_empty() {
        assert!(
            count(&bytes, b"/Outlines") >= 1,
            "headings become bookmarks"
        );
    }
}

#[test]
fn docx_fixture_lays_out_and_exports() {
    if carlito().is_none() {
        return;
    }
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../research/docx-fixtures/minimal-sample.docx"
    );
    let bytes = std::fs::read(path).expect("fixture");
    let (doc, _report) = aw_docx::read_docx(&bytes).expect("read fixture");
    let fonts = fonts();
    let layout = Layouter::new().layout(&doc, fonts, &LayoutOptions::default());
    let opts = PdfOptions {
        bookmarks: true,
        creation_date: Some(PdfDateTime::new(2026, 10, 21)),
        ..PdfOptions::default()
    };
    let pdf = export_pdf(&layout, &doc, fonts, &opts).expect("export");
    let out = write_pdf("e2e-docx", &pdf);
    let Some(text) = tool("pdftotext", &[s(&out), "-"]) else {
        return;
    };
    let text = normalise(&text);
    for p in [
        "Axentra Word sample",
        "Heading one",
        "Bullet level 0",
        "Numbered two",
        "B1",
    ] {
        assert!(text.contains(p), "{p:?} missing from {text:?}");
    }
    // The fixture has an external hyperlink, an internal one (w:anchor="_Ref1" to a
    // bookmark, resolved through aw-layout's body LineBoxes) and a picture.
    let urls = tool("pdfinfo", &["-url", s(&out)]).unwrap();
    assert!(urls.contains("example.com"), "{urls}");
    assert_eq!(count(&pdf, b"/Subtype/Link"), 2, "{urls}");
    let internal = String::from_utf8_lossy(&pdf)
        .split("/Subtype/Link")
        .skip(1)
        .filter(|annot| {
            annot
                .split(">>")
                .next()
                .is_some_and(|d| d.contains("/Dest "))
        })
        .count();
    assert_eq!(internal, 1, "internal link resolved to a destination");
    // "Heading one" is a Heading 1: it becomes a bookmark.
    assert!(!layout.headings.is_empty(), "aw-layout reports headings");
    let outline = tool("pdftohtml", &["-xml", "-stdout", "-i", s(&out)]).unwrap();
    assert!(
        outline.contains("<outline>") && outline.contains("Heading one"),
        "{outline}"
    );
    let images = tool("pdfimages", &["-list", s(&out)]).unwrap();
    assert!(
        images.lines().skip(2).any(|l| l.contains(" image ")),
        "{images}"
    );
    // PDF/A of the same document.
    let opts = PdfOptions { pdfa: true, ..opts };
    let pdfa = export_pdf(&layout, &doc, fonts, &opts).expect("PDF/A export");
    assert!(String::from_utf8_lossy(&pdfa).contains("<pdfaid:part>2</pdfaid:part>"));
}

fn fixture() -> aw_model::Document {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../research/docx-fixtures/minimal-sample.docx"
    );
    let bytes = std::fs::read(path).expect("fixture");
    aw_docx::read_docx(&bytes).expect("read fixture").0
}

/// Runs straight from aw-docx's model (real hyperlinks, bookmarks, images and document
/// properties) placed one paragraph per line by hand, so this does not need aw-layout.
#[test]
fn docx_fixture_model_exports_with_a_hand_made_layout() {
    let Some(f) = carlito() else { return };
    let doc = fixture();
    let mut items = Vec::new();
    let mut page = letter(0, Vec::new());
    let mut y = 72.0;
    for path in doc.body.paragraph_paths() {
        let p = doc.body.paragraph(&path).expect("paragraph");
        let (mut x, mut at) = (72.0, 0usize);
        for span in &p.spans {
            let end = (at + span.len as usize).min(p.text.len());
            let text: String = p
                .text
                .get(at..end)
                .unwrap_or_default()
                .chars()
                .filter(|c| !c.is_control() && *c != '\u{FFFC}')
                .collect();
            at = end;
            if text.is_empty() {
                continue;
            }
            let mut r = run(f, 11.0, &text, x, y + 11.0);
            r.link = span.link.clone();
            x += width(&r);
            items.push(glyphs(r));
        }
        page.lines
            .push(line_box(path.clone(), 0, p.text.len() as u32, y));
        y += 14.0;
    }
    for i in 0..doc.images.images.len() {
        items.push(image_item(
            400.0,
            72.0 + 90.0 * i as f32,
            120.0,
            80.0,
            ImageId(i as u32),
        ));
    }
    page.items = items;
    let layout = layout(vec![page]);
    let (bytes, path) = {
        let bytes = export_pdf(&layout, &doc, fonts(), &PdfOptions::default()).expect("export");
        let path = write_pdf("e2e-docx-hand", &bytes);
        (bytes, path)
    };
    let Some(info) = tool("pdfinfo", &[s(&path)]) else {
        return;
    };
    assert!(
        info.contains("Title:           Axentra Word sample"),
        "{info}"
    );
    assert!(info.contains("Author:          Axentra Word"), "{info}");
    let text = normalise(&tool("pdftotext", &[s(&path), "-"]).unwrap());
    for p in [
        "Axentra Word sample",
        "Heading one",
        "Visit example.com or jump to Heading one.",
    ] {
        assert!(text.contains(p), "{p:?} missing from {text:?}");
    }
    // The external link and the internal one (w:anchor="_Ref1" -> bookmark on a body line).
    let urls = tool("pdfinfo", &["-url", s(&path)]).unwrap();
    assert!(urls.contains("example.com"), "{urls}");
    assert_eq!(count(&bytes, b"/Subtype/Link"), 2, "{urls}");
    assert_eq!(
        count(&bytes, b"/Dest "),
        1,
        "internal link resolved to a destination"
    );
    let images = tool("pdfimages", &["-list", s(&path)]).unwrap();
    assert_eq!(
        images
            .lines()
            .skip(2)
            .filter(|l| l.contains(" image "))
            .count(),
        doc.images.images.len(),
        "{images}"
    );
    assert!(!doc.images.images.is_empty());
}

/// Unusual documents laid out by the real aw-layout (empty paragraphs, special characters,
/// nested and empty tables, lists, a 1638 pt run, formatting marks on, a degenerate page
/// size) export in both modes and keep their text.
#[test]
fn unusual_documents_lay_out_and_export() {
    use aw_model::testing::{ListKind, cell, para, para_with_runs, table, text_table, with_list};
    use aw_model::{Block, RunProps};

    if carlito().is_none() {
        return;
    }
    let nested = Block::Table(table(vec![vec![
        cell(vec![
            Block::Paragraph(para("Outer cell")),
            text_table(&[&["Inner A", "Inner B"]]),
        ]),
        cell(Vec::new()),
    ]]));
    let huge = RunProps {
        size: Some(3276),
        ..RunProps::default()
    };
    let blocks = vec![
        Block::Paragraph(para("")),
        Block::Paragraph(para("Tabs\tand\u{B}line breaks")),
        Block::Paragraph(para("First item")),
        Block::Paragraph(para("Second item")),
        text_table(&[&["A1", "B1"], &["", ""]]),
        nested,
        Block::Paragraph(para("Before break\u{C}After break")),
        Block::Paragraph(para_with_runs(&[("Big", huge)])),
        Block::Paragraph(para("")),
    ];
    let mut doc = aw_model::testing::doc_with_blocks(blocks);
    doc = with_list(doc, ListKind::Numbered, &[(2, 0), (3, 0)]);
    let fonts = fonts();
    for (marks, tiny_page) in [(false, false), (true, false), (false, true)] {
        let mut doc = doc.clone();
        if tiny_page {
            doc.final_section.page_width = 1;
            doc.final_section.page_height = 1;
        }
        let opts = LayoutOptions {
            show_marks: marks,
            ..LayoutOptions::default()
        };
        let layout = Layouter::new().layout(&doc, fonts, &opts);
        for pdfa in [false, true] {
            let pdf_opts = PdfOptions {
                pdfa,
                bookmarks: true,
                creation_date: Some(PdfDateTime::new(2026, 10, 21)),
                ..PdfOptions::default()
            };
            let pdf = export_pdf(&layout, &doc, fonts, &pdf_opts)
                .unwrap_or_else(|e| panic!("marks {marks} tiny {tiny_page} pdfa {pdfa}: {e}"));
            if tiny_page {
                continue;
            }
            let path = write_pdf(&format!("e2e-unusual-{marks}-{pdfa}"), &pdf);
            let Some(text) = tool("pdftotext", &[s(&path), "-"]) else {
                return;
            };
            let text = normalise(&text);
            for p in [
                "Tabs",
                "line breaks",
                "First item",
                "A1",
                "Inner A",
                "Inner B",
                "Before break",
                "After break",
            ] {
                assert!(
                    text.contains(p),
                    "{p:?} missing (marks {marks}) from {text:?}"
                );
            }
            // One PDF page per layout page (the 1638 pt letters wrap one per page, their
            // baselines below the page bottom as layout places a line taller than the page).
            let info = tool("pdfinfo", &[s(&path)]).unwrap();
            let pages = format!("Pages:           {}", layout.pages.len());
            assert!(info.contains(&pages), "{pages} in {info}");
            // Formatting marks are screen-only: no pilcrow or middle dot in the PDF.
            assert!(!text.contains('¶') && !text.contains('·'), "{text:?}");
        }
    }
}
