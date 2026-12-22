//! Inserted pictures survive Save and reopen (audit 2026-11-29): a large BMP that the
//! writer deflates far past 200:1, and five 60 MB photos that add up to more than the
//! 256 MB the XML parts may hold.

use aw_edit::Editor;
use aw_model::testing::doc_with_paragraphs;

const MIB: usize = 1024 * 1024;

/// A 24-bit BMP, white but for a dark band: a screenshot of a mostly empty window.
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

/// Save to .docx and open the result.
fn reopen(ed: &Editor) -> aw_model::Document {
    let bytes = aw_docx::write_docx(&ed.doc).expect("save");
    match aw_docx::read_docx(&bytes) {
        Ok((doc, _)) => doc,
        Err(e) => panic!(
            "the saved file ({} bytes) does not reopen: {e}",
            bytes.len()
        ),
    }
}

#[test]
fn an_inserted_bmp_that_deflates_well_reopens() {
    let bmp = white_bmp(1920, 1080);
    let mut ed = Editor::new(doc_with_paragraphs(&["one"]));
    ed.insert_image(bmp.clone(), "bmp", (400.0, 225.0), "shot");
    let doc = reopen(&ed);
    assert!(
        doc.images
            .images
            .iter()
            .any(|i| i.ext == "bmp" && *i.bytes == bmp[..])
    );
}

#[test]
fn five_60_mb_photos_reopen() {
    // Each is within the 64 MB Insert > Pictures limit; JPEG is stored, not deflated, so
    // what follows the signature does not matter.
    let mut ed = Editor::new(doc_with_paragraphs(&["album"]));
    for i in 0..5u8 {
        let mut photo = vec![0u8; 60 * MIB];
        photo[..5].copy_from_slice(&[0xFF, 0xD8, 0xFF, 0xE0, i]);
        ed.insert_image(photo, "jpeg", (400.0, 300.0), "photo");
        let end = ed.sel.focus.clone();
        ed.set_caret(end, aw_model::Affinity::Downstream, false);
    }
    let doc = reopen(&ed);
    let photos: Vec<_> = doc
        .images
        .images
        .iter()
        .filter(|i| i.ext == "jpeg")
        .collect();
    assert_eq!(photos.len(), 5);
    assert!(photos.iter().all(|p| p.bytes.len() == 60 * MIB));
}
