//! Native document/image import and literal clipboard text creation.
use crate::document::Document;
use anyhow::{ensure, Context, Result};
use mupdf::{Document as Input, Image};
use std::{io::Read, path::Path};
use zeroize::Zeroizing;

const MAX_INPUT: usize = 256 * 1024 * 1024;
const IMAGE_KINDS: &[&str] = &[
    "png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "pnm", "pgm", "pbm", "ppm", "jxr", "jpx",
    "psd",
];
pub const INPUT_KINDS: &[&str] = &[
    "xps", "oxps", "epub", "mobi", "fb2", "cbz", "svg", "txt", "png", "jpg", "jpeg", "bmp", "gif",
    "tif", "tiff", "pnm", "pgm", "pbm", "ppm", "jxr", "jpx", "psd",
];

fn finish(mut input: Input) -> Result<Document> {
    if input.is_reflowable()? {
        input.layout(595., 842., 11.)?;
    }
    let count = input.page_count()?;
    ensure!(
        (1..=10_000).contains(&count),
        "Input has no pages or exceeds 10,000 pages"
    );
    for index in 0..count {
        let bounds = input.load_page(index)?.bounds()?;
        ensure!(
            [bounds.x0, bounds.y0, bounds.x1, bounds.y1]
                .iter()
                .all(|v| v.is_finite())
                && bounds.width() > 0.
                && bounds.height() > 0.
                && f64::from(bounds.width()) * f64::from(bounds.height()) <= 32_000_000.,
            "Input page exceeds the safe page size"
        );
    }
    let pdf = input.convert_to_pdf(0, count - 1, 0)?;
    let mut bytes = Zeroizing::new(Vec::new());
    pdf.write_to(&mut *bytes)?;
    let mut doc = Document::from_bytes(&bytes, None)?;
    ensure!(
        doc.page_count()? == count as usize,
        "Conversion changed the page count"
    );
    doc.mark_generated();
    Ok(doc)
}
impl Document {
    pub fn from_convertible_bytes(bytes: &[u8], kind: &str) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_INPUT,
            "Input exceeds the 256 MiB conversion limit"
        );
        let kind = kind.to_ascii_lowercase();
        ensure!(
            INPUT_KINDS.contains(&kind.as_str()),
            "This input format is not supported yet"
        );
        if kind == "txt" {
            return Self::from_plain_text(
                std::str::from_utf8(bytes).context("Text files must use UTF-8")?,
            );
        }
        if IMAGE_KINDS.contains(&kind.as_str()) {
            let image = Image::from_bytes(bytes)?;
            ensure!(
                image.width() > 0
                    && image.height() > 0
                    && u64::from(image.width()) * u64::from(image.height()) <= 32_000_000,
                "Image exceeds the 32 megapixel conversion limit"
            );
        }
        finish(Input::from_bytes(bytes, &kind)?)
    }
    pub fn from_convertible_file(path: &Path) -> Result<Self> {
        let kind = path
            .extension()
            .and_then(|e| e.to_str())
            .context("Input needs a file extension")?;
        let file = crate::document::open_regular_file(path)
            .context("Choose a regular document or image file")?;
        let mut bytes = Zeroizing::new(Vec::new());
        file.take(MAX_INPUT as u64 + 1).read_to_end(&mut bytes)?;
        Self::from_convertible_bytes(&bytes, kind)
    }
    pub fn from_plain_text(text: &str) -> Result<Self> {
        ensure!(
            !text.trim().is_empty(),
            "The clipboard has no image or text"
        );
        ensure!(
            text.len() <= 4 * 1024 * 1024,
            "Text exceeds the 4 MiB layout limit"
        );
        ensure!(!text.contains('\0'), "Text contains a NUL character");
        // Only literal text enters this document; clipboard HTML and URLs are
        // never executed or fetched.
        let escaped = text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let html = format!("<!DOCTYPE html><html><head><meta charset=\"utf-8\"><style>body{{margin:36pt}}pre{{font-family:monospace;font-size:11pt;white-space:pre-wrap;overflow-wrap:anywhere}}</style></head><body><pre>{escaped}</pre></body></html>");
        finish(Input::from_bytes(html.as_bytes(), "text/html")?)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_text_is_literal_paginated_and_requires_save() -> Result<()> {
        let input = format!(
            "Résumé 文書 & <script>alert(1)</script>\n{}",
            "Another line of text\n".repeat(140)
        );
        let mut doc = Document::from_plain_text(&input)?;
        ensure!(doc.page_count()? >= 2, "Long text was not paginated");
        assert!(doc.is_modified());
        assert!(doc.path().is_none());
        let text = doc.text(0)?;
        assert!(text.contains("Résumé") && text.contains("文書"), "{text:?}");
        assert!(text.contains("<script>alert(1)</script>") && text.contains('&'));
        assert!(text.matches("Another line").count() < 100);
        let total = (0..doc.page_count()?)
            .map(|i| doc.text(i).unwrap().matches("Another line").count())
            .sum::<usize>();
        assert_eq!(
            total, 140,
            "Imported page content was lost or duplicated across pages"
        );
        let dir = tempfile::tempdir()?;
        doc.save(&dir.path().join("text.pdf"))?;
        assert!(!doc.is_modified());
        Ok(())
    }
    #[test]
    fn png_and_vector_svg_import_preserve_content() -> Result<()> {
        let mut original = Document::blank()?;
        original.add_text(0, 50., 70., 18., "Image import fixture")?;
        let png = original.render_page(0, 0.5)?;
        let image = Document::from_convertible_bytes(&png, "png")?;
        assert_eq!(image.page_count()?, 1);
        assert!(image.is_modified());
        assert!(image.text(0)?.trim().is_empty());
        assert!(!image.render_page(0, 1.)?.is_empty());
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100" fill="red"/><text x="10" y="40" font-size="18">Vector import</text></svg>"#;
        let vector = Document::from_convertible_bytes(svg, "svg")?;
        assert!(vector.text(0)?.contains("Vector import"));
        assert_eq!(vector.page_count()?, 1);
        assert!(Document::from_convertible_bytes(b"bad", "png").is_err());
        assert!(Document::from_convertible_bytes(b"file", "exe").is_err());
        assert!(Document::from_plain_text(" ").is_err());
        Ok(())
    }
}
