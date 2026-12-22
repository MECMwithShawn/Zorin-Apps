//! A large, mostly white BMP (audit 2026-11-29): the writer deflates it far past 200:1,
//! and the zip-bomb ratio check then refused the file. Save and AutoRecover write the
//! same package, and Recover opens its snapshot with `files::read_document`.

use std::sync::Arc;

use axentra_word::command::{AppCommand, SaveFormat};
use axentra_word::engine::files;
use axentra_word::engine::{EditorHost, HostConfig};
use axentra_word::host::{CommandOutcome, DocumentHost};

// Scratch folders in the build's target folder (never the source tree), removed when the
// tests end: the app's own test helpers.
#[path = "../src/test_support.rs"]
mod test_support;
use test_support::temp_dir;

fn host(dir: &std::path::Path) -> EditorHost {
    static F: std::sync::OnceLock<Arc<aw_text::FontSystem>> = std::sync::OnceLock::new();
    let fonts = F
        .get_or_init(|| Arc::new(aw_text::FontSystem::new()))
        .clone();
    let mut cfg = HostConfig::headless(dir.join("run"));
    cfg.user_name = "Test User".into();
    EditorHost::with_fonts(cfg, fonts)
}

/// A 24-bit BMP, white but for a dark band: a scanned page.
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

fn has_bmp(doc: &aw_model::Document, bmp: &[u8]) -> bool {
    doc.images
        .images
        .iter()
        .any(|i| i.ext == "bmp" && *i.bytes == *bmp)
}

#[test]
fn a_large_white_bmp_reopens_after_save_and_autorecover() {
    let dir = temp_dir("bmp-reopen");
    let bmp = white_bmp(2480, 1754);
    let picture = dir.join("scan.bmp");
    std::fs::write(&picture, &bmp).unwrap();
    let mut h = host(&dir);
    assert_eq!(
        h.apply(&AppCommand::InsertPictureFile(picture)),
        CommandOutcome::Done
    );
    h.refresh();
    assert!(has_bmp(&h.editor().doc, &bmp));

    // The AutoRecover snapshot opens, picture and all (what Recover reads).
    let snapshot = h
        .autorecover(&dir.join("autorecover"))
        .unwrap()
        .expect("snapshot");
    let recovered = files::read_document(&snapshot)
        .unwrap_or_else(|e| panic!("the AutoRecover copy does not open: {e}"));
    assert!(has_bmp(&recovered.doc, &bmp));

    // Saved, it opens in another window.
    let path = dir.join("scan.docx");
    h.save(&path, SaveFormat::Docx).unwrap();
    let mut h2 = host(&dir);
    h2.open(&path)
        .unwrap_or_else(|e| panic!("the saved file does not open: {e}"));
    assert!(has_bmp(&h2.editor().doc, &bmp));
}
