//! Shared helpers for the layout integration tests: a font system over the system font
//! directories the tests rely on (Intos, Carlito, Liberation, DejaVu, Noto), skipping
//! cleanly when they are missing.

#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use aw_layout::{LayoutDoc, LayoutOptions, Layouter};
use aw_model::Document;
use aw_text::FontSystem;

const FONT_DIRS: &[&str] = &[
    "/usr/share/fonts/truetype/intos-zorin-os",
    "/usr/share/fonts/truetype/crosextra",
    "/usr/share/fonts/truetype/carlito26-light-zorin-os",
    "/usr/share/fonts/truetype/liberation",
    "/usr/share/fonts/truetype/dejavu",
    "/usr/share/fonts/truetype/noto",
    "/usr/share/fonts/opentype/noto",
];

/// The test font system, or `None` (with a message) when the fonts the tests measure
/// against are not installed.
pub fn fonts() -> Option<Arc<FontSystem>> {
    static FONTS: OnceLock<Option<Arc<FontSystem>>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let dirs: Vec<PathBuf> = FONT_DIRS
                .iter()
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .collect();
            let fs = FontSystem::with_font_dirs(&dirs);
            for (want, family) in [
                ("Aptos", "Intos"),
                ("Calibri", "Carlito"),
                ("Times New Roman", "Liberation Serif"),
            ] {
                let face = fs.resolve(want, false, false);
                if fs.face_info(face).family != family {
                    eprintln!("skipping: font {family} (for {want}) is not installed");
                    return None;
                }
            }
            Some(Arc::new(fs))
        })
        .clone()
}

/// Skip the test (return early) when the fonts are missing.
#[macro_export]
macro_rules! fonts_or_skip {
    () => {
        match common::fonts() {
            Some(f) => f,
            None => return,
        }
    };
}

/// Lay out with a fresh layouter.
pub fn layout(doc: &Document, fonts: &FontSystem) -> Arc<LayoutDoc> {
    Layouter::new().layout(doc, fonts, &LayoutOptions::default())
}

/// Body lines of a page.
pub fn body_lines(l: &LayoutDoc, page: usize) -> Vec<&aw_layout::LineBox> {
    l.pages[page]
        .lines
        .iter()
        .filter(|x| x.story == aw_model::StoryId::Body)
        .collect()
}

/// Concatenated text of all glyph runs on a page, in paint order.
pub fn page_text(l: &LayoutDoc, page: usize) -> String {
    let mut s = String::new();
    for it in &l.pages[page].items {
        if let aw_layout::Item::Glyphs(g) = it {
            s.push_str(&g.text);
        }
    }
    s
}

pub fn approx(a: f32, b: f32, tol: f32) -> bool {
    (a - b).abs() <= tol
}

/// Paths of the research fixtures.
pub fn research(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../research")
        .join(path)
}
