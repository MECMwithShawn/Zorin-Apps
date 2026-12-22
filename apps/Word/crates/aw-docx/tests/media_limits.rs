//! Pictures may compress any amount; XML may not, whatever its part is called (audit
//! 2026-11-29). The zip-bomb ratio check applied to pictures too, so a document holding a
//! large, mostly white BMP (which the writer deflates far past 200:1) could be saved but
//! not reopened.

mod common;

use aw_docx::DocxError;
use common::*;

const MIB: usize = 1024 * 1024;

/// A 24-bit BMP, white but for a dark band: a scanned page or a screenshot.
fn white_bmp(w: u32, h: u32) -> Vec<u8> {
    let row = (w * 3).div_ceil(4) * 4;
    let size = 54 + row * h;
    let mut b = Vec::with_capacity(size as usize);
    b.extend_from_slice(b"BM");
    b.extend_from_slice(&size.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&54u32.to_le_bytes());
    b.extend_from_slice(&40u32.to_le_bytes());
    b.extend_from_slice(&(w as i32).to_le_bytes());
    b.extend_from_slice(&(h as i32).to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&24u16.to_le_bytes());
    for _ in 0..6 {
        b.extend_from_slice(&0u32.to_le_bytes());
    }
    for y in 0..h {
        let shade = if (h / 3..h / 3 + 40).contains(&y) {
            0x20
        } else {
            0xFF
        };
        b.extend(std::iter::repeat_n(shade, row as usize));
    }
    b
}

fn refused(bytes: &[u8]) -> String {
    match aw_docx::read_docx(bytes) {
        Err(e @ DocxError::TooLarge(_)) => e.to_string(),
        Err(e) => panic!("expected a size error, got: {e}"),
        Ok(_) => panic!("expected a size error, but the document opened"),
    }
}

fn has_picture(doc: &aw_model::Document, ext: &str, bytes: &[u8]) -> bool {
    doc.images
        .images
        .iter()
        .any(|i| i.ext == ext && *i.bytes == *bytes)
}

/// Rename a part, and point every relationship and its own relationships part at the
/// new name.
fn rename(entries: &mut [(String, Vec<u8>)], from: &str, to: &str) {
    let (dir, file) = from.rsplit_once('/').unwrap_or(("", from));
    let new_file = to.rsplit_once('/').map_or(to, |(_, f)| f);
    for (name, data) in entries.iter_mut() {
        if name == from {
            *name = to.to_owned();
        } else if *name == format!("{dir}/_rels/{file}.rels") {
            *name = format!("{dir}/_rels/{new_file}.rels");
        } else if name.ends_with(".rels") {
            // Targets are "file", "dir/file" or "../dir/file".
            let text = String::from_utf8(data.clone()).unwrap();
            let text = text
                .replace(&format!("\"{file}\""), &format!("\"{new_file}\""))
                .replace(&format!("/{file}\""), &format!("/{new_file}\""));
            *data = text.into_bytes();
        }
    }
}

/// 2 MB of one letter: deflates far past 200:1.
fn padding() -> String {
    "a".repeat(2 * MIB)
}

#[test]
fn a_large_white_bmp_opens_and_reopens_after_saving() {
    let bmp = white_bmp(2480, 1754);
    assert!(bmp.len() > 12 * MIB, "{}", bmp.len());
    // The sample document with its picture swapped for the BMP.
    let mut entries = unzip(&fixture("minimal-sample.docx"));
    rename(
        &mut entries,
        "word/media/image1.png",
        "word/media/image1.bmp",
    );
    set_entry(&mut entries, "word/media/image1.bmp", bmp.clone());
    let ct = entry_text(&entries, "[Content_Types].xml").replacen(
        "<Default ",
        r#"<Default Extension="bmp" ContentType="image/bmp"/><Default "#,
        1,
    );
    set_entry(&mut entries, "[Content_Types].xml", ct.into_bytes());
    let bytes = rezip(&entries);
    assert!(
        bmp.len() / bytes.len() > 200,
        "{} from {}",
        bmp.len(),
        bytes.len()
    );
    let (doc, _) = aw_docx::read_docx(&bytes).unwrap_or_else(|e| panic!("refused: {e}"));
    assert!(has_picture(&doc, "bmp", &bmp));
    // Saved again (the writer deflates BMP too), it opens again.
    let saved = aw_docx::write_docx(&doc).expect("save");
    let (again, _) = aw_docx::read_docx(&saved).unwrap_or_else(|e| panic!("own save refused: {e}"));
    assert!(has_picture(&again, "bmp", &bmp));
}

#[test]
fn xml_under_a_picture_name_keeps_the_xml_limits() {
    let sample = unzip(&fixture("minimal-sample.docx"));
    let (plain, _) = aw_docx::read_docx(&fixture("minimal-sample.docx")).unwrap();

    // The main document as word/document.bmp: still the main document, so it opens...
    let mut e = sample.clone();
    rename(&mut e, "word/document.xml", "word/document.bmp");
    let (doc, _) = aw_docx::read_docx(&rezip(&e)).expect("a renamed main part opens");
    assert_eq!(doc.plain_text(), plain.plain_text());
    // ...and padded with 2 MB of one letter, it is refused like any XML part.
    let xml = entry_text(&e, "word/document.bmp").replacen(
        "<w:body>",
        &format!("<w:body><w:p><w:r><w:t>{}</w:t></w:r></w:p>", padding()),
        1,
    );
    set_entry(&mut e, "word/document.bmp", xml.into_bytes());
    let m = refused(&rezip(&e));
    assert!(
        m.contains("word/document.bmp") && m.contains("times its packed size"),
        "{m}"
    );

    // The styles as an EMF.
    let mut e = sample.clone();
    rename(&mut e, "word/styles.xml", "word/styles.emf");
    let xml = entry_text(&e, "word/styles.emf").replacen(
        "</w:styles>",
        &format!("<!--{}--></w:styles>", padding()),
        1,
    );
    set_entry(&mut e, "word/styles.emf", xml.into_bytes());
    let m = refused(&rezip(&e));
    assert!(m.contains("word/styles.emf"), "{m}");

    // A part typed as comments in [Content_Types].xml (the editor reads those for
    // table styles), named as a TIFF and linked from nowhere.
    let mut e = sample;
    let ct = entry_text(&e, "[Content_Types].xml").replacen(
        "</Types>",
        r#"<Override PartName="/word/notes.tif" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"/></Types>"#,
        1,
    );
    set_entry(&mut e, "[Content_Types].xml", ct.into_bytes());
    e.push((
        "word/notes.tif".to_owned(),
        format!(
            r#"<w:comments xmlns:w="{W}"><!--{}--></w:comments>"#,
            padding()
        )
        .into_bytes(),
    ));
    let m = refused(&rezip(&e));
    assert!(m.contains("word/notes.tif"), "{m}");
}
