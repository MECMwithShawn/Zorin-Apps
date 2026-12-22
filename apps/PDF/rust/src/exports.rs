//! Permission-aware conversion with staged output: cancellation never leaves partial files.
use crate::document::{atomic_write, Document, Operation};
use anyhow::{ensure, Context, Result};
use mupdf::{ImageFormat, TextBlockContent, TextPageFlags};
use std::{
    fs,
    io::{Seek, Write},
    path::{Path, PathBuf},
};
use tiff::encoder::{colortype::RGB8, Rational, TiffEncoder};

const MAX_OUTPUT: u64 = 512 * 1024 * 1024;
#[derive(Debug)]
pub struct Cancelled;
impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Conversion cancelled")
    }
}
impl std::error::Error for Cancelled {}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TextFormat {
    Text { layout: bool },
    Html,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum RasterFormat {
    Png,
    Jpeg,
    Tiff,
}
impl RasterFormat {
    fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Tiff => "tiff",
        }
    }
}
pub struct ImageOptions {
    pub pages: Vec<usize>,
    pub dpi: u32,
    pub format: RasterFormat,
    pub single_tiff: bool,
}
pub(crate) fn tick(progress: &mut impl FnMut(usize, usize) -> bool, done: usize, total: usize) -> Result<()> {
    if !progress(done, total) {
        return Err(Cancelled.into());
    }
    Ok(())
}
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn write_tiff<W: Write + Seek>(
    encoder: &mut TiffEncoder<W>,
    pix: &mupdf::Pixmap,
    dpi: u32,
) -> Result<()> {
    ensure!(
        pix.stride() as usize == pix.width() as usize * 3,
        "Unexpected RGB row stride"
    );
    let mut frame = encoder.new_image::<RGB8>(pix.width(), pix.height())?;
    frame.resolution(tiff::tags::ResolutionUnit::Inch, Rational { n: dpi, d: 1 });
    frame.write_data(pix.samples())?;
    Ok(())
}
impl Document {
    pub(crate) fn export_selection(&self, pages: &[usize]) -> Result<()> {
        self.require(Operation::Copy)?;
        ensure!(!pages.is_empty(), "Select at least one page");
        ensure!(pages.len() <= 10_000, "Export exceeds 10,000 pages");
        let mut seen = std::collections::BTreeSet::new();
        for &page in pages {
            self.check_page(page)?;
            ensure!(seen.insert(page), "Duplicate selected page");
        }
        Ok(())
    }
    /// Reject aliases of the input, including symlinks and hard links. An export
    /// must never replace the PDF currently open in the editor.
    pub fn validate_export_path(&self, target: &Path) -> Result<()> {
        ensure!(!target.as_os_str().is_empty(), "Choose an output path");
        if let Ok(meta) = fs::symlink_metadata(target) {
            ensure!(
                meta.is_file() && !meta.file_type().is_symlink(),
                "Choose a regular output file, not a directory or link"
            );
        }
        if let Some(source) = self.path() {
            if let (Ok(a), Ok(b)) = (fs::canonicalize(source), fs::canonicalize(target)) {
                ensure!(a != b, "Export cannot replace the open PDF");
            }
            #[cfg(unix)]
            if let (Ok(a), Ok(b)) = (fs::metadata(source), fs::metadata(target)) {
                use std::os::unix::fs::MetadataExt;
                ensure!(
                    a.dev() != b.dev() || a.ino() != b.ino(),
                    "Export cannot replace a link to the open PDF"
                );
            }
        }
        Ok(())
    }
    pub fn export_text_file(
        &self,
        pages: &[usize],
        format: TextFormat,
        title: &str,
        target: &Path,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<()> {
        self.export_selection(pages)?;
        self.validate_export_path(target)?;
        let mut result = match format {
            TextFormat::Html => format!("<!DOCTYPE html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data:; style-src 'unsafe-inline'\"><title>{}</title><style>body{{background:#eee;margin:0;padding:16px}}div{{position:relative;background:white;margin:0 auto 16px;box-shadow:0 1px 4px #888}}p{{position:absolute;white-space:pre;margin:0}}</style></head><body>\n", escape(title)),
            _ => String::new(),
        };
        for (position, &index) in pages.iter().enumerate() {
            tick(&mut progress, position, pages.len())?;
            let page = self.inner.load_page(self.check_page(index)?)?;
            match format {
                TextFormat::Html => {
                    let text = page.to_text_page(
                        TextPageFlags::PRESERVE_IMAGES | TextPageFlags::PRESERVE_WHITESPACE,
                    )?;
                    result.push_str(&text.to_html(index as i32 + 1, false)?);
                }
                TextFormat::Text { layout } => {
                    if position > 0 {
                        result.push('\x0c');
                    }
                    let text = page.to_text_page(if layout {
                        TextPageFlags::PRESERVE_WHITESPACE
                    } else {
                        TextPageFlags::empty()
                    })?;
                    let mut lines = text
                        .structured()
                        .blocks
                        .into_iter()
                        .flat_map(|b| match b.content {
                            TextBlockContent::Text { lines } => lines,
                            _ => Vec::new(),
                        })
                        .collect::<Vec<_>>();
                    lines.sort_by(|a, b| {
                        a.bounds
                            .y0
                            .total_cmp(&b.bounds.y0)
                            .then(a.bounds.x0.total_cmp(&b.bounds.x0))
                    });
                    // Preserve horizontal positions on a monospaced grid. Bound
                    // padding for malformed coordinates and unusually wide pages.
                    let origin = lines
                        .iter()
                        .map(|l| l.bounds.x0)
                        .fold(f32::INFINITY, f32::min);
                    let mut advances = lines
                        .iter()
                        .flat_map(|l| l.chars.iter())
                        .filter_map(|c| {
                            let width = c.quad.lr.x - c.quad.ll.x;
                            (width.is_finite() && width > 0.5 && !c.ch.is_whitespace())
                                .then_some(width)
                        })
                        .collect::<Vec<_>>();
                    advances.sort_by(f32::total_cmp);
                    let cell = advances.get(advances.len() / 2).copied().unwrap_or(6.);
                    for line in lines {
                        if layout {
                            let spaces = ((line.bounds.x0 - origin) / cell).round().clamp(0., 1000.)
                                as usize;
                            result.extend(std::iter::repeat_n(' ', spaces));
                        }
                        result.push_str(&line.text);
                        result.push('\n');
                    }
                }
            }
            ensure!(result.len() as u64 <= MAX_OUTPUT, "Export exceeds 512 MiB");
        }
        if format == TextFormat::Html {
            result.push_str("</body></html>\n");
        }
        tick(&mut progress, pages.len(), pages.len())?;
        // Recheck after the progress callback, which may run the GUI event loop.
        self.validate_export_path(target)?;
        atomic_write(target, result.as_bytes())
    }
    /// Images use a private staging folder on the output filesystem. Existing
    /// files are never overwritten; publication uses exclusive renames and
    /// rolls back files already created if a later filename conflicts.
    pub fn export_images(
        &self,
        options: &ImageOptions,
        folder: &Path,
        stem: &str,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Vec<PathBuf>> {
        self.export_selection(&options.pages)?;
        ensure!(
            (36..=1200).contains(&options.dpi),
            "Resolution must be between 36 and 1200 dpi"
        );
        ensure!(
            !options.single_tiff || options.format == RasterFormat::Tiff,
            "Multi-page output requires TIFF"
        );
        ensure!(
            !stem.is_empty() && stem != "." && stem != ".." && !stem.contains(['/', '\\', '\0']),
            "Invalid image filename"
        );
        fs::create_dir_all(folder)?;
        let stage = tempfile::Builder::new()
            .prefix(".axentra-export-")
            .tempdir_in(folder)?;
        let names: Vec<String> = if options.single_tiff {
            vec![format!("{stem}.tiff")]
        } else {
            options
                .pages
                .iter()
                .map(|i| format!("{stem}_{:03}.{}", i + 1, options.format.extension()))
                .collect()
        };
        for name in &names {
            ensure!(
                !folder.join(name).try_exists()?,
                "{} already exists; choose another folder",
                name
            );
        }
        let mut combined = if options.single_tiff {
            Some(
                TiffEncoder::new(fs::File::create(stage.path().join(&names[0]))?)?
                    .with_compression(tiff::encoder::Compression::Lzw),
            )
        } else {
            None
        };
        let mut total_bytes = 0u64;
        for (position, &index) in options.pages.iter().enumerate() {
            tick(&mut progress, position, options.pages.len())?;
            let pix = self.render_rgb(index, options.dpi as f32 / 72.)?;
            ensure!(
                pix.stride() as usize == pix.width() as usize * 3,
                "Unexpected RGB row stride"
            );
            if let Some(encoder) = combined.as_mut() {
                write_tiff(encoder, &pix, options.dpi)?;
            } else {
                let path = stage.path().join(&names[position]);
                let mut file = fs::File::create(&path)?;
                match options.format {
                    RasterFormat::Png => {
                        pix.write_to(&mut file, ImageFormat::PNG)?;
                    }
                    RasterFormat::Jpeg => {
                        let mut encoder =
                            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, 90);
                        encoder.set_pixel_density(image::codecs::jpeg::PixelDensity::dpi(
                            options.dpi as u16,
                        ));
                        encoder.encode(
                            pix.samples(),
                            pix.width(),
                            pix.height(),
                            image::ExtendedColorType::Rgb8,
                        )?;
                    }
                    RasterFormat::Tiff => {
                        let mut encoder = TiffEncoder::new(&mut file)?
                            .with_compression(tiff::encoder::Compression::Lzw);
                        write_tiff(&mut encoder, &pix, options.dpi)?;
                    }
                }
                file.sync_all()?;
                total_bytes += file.metadata()?.len();
            }
            let size = if combined.is_some() {
                fs::metadata(stage.path().join(&names[0]))?.len()
            } else {
                total_bytes
            };
            ensure!(size <= MAX_OUTPUT, "Image export exceeds 512 MiB");
        }
        drop(combined);
        tick(&mut progress, options.pages.len(), options.pages.len())?;
        let mut published = Vec::new();
        for name in names {
            let staged = stage.path().join(&name);
            fs::File::open(&staged)?.sync_all()?;
            let target = folder.join(name);
            if let Err(error) =
                tempfile::TempPath::try_from_path(staged)?.persist_noclobber(&target)
            {
                for prior in &published {
                    let _ = fs::remove_file(prior);
                }
                return Err(error)
                    .context("Could not publish images; an existing file was left unchanged");
            }
            published.push(target);
        }
        Ok(published)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::{SecurityMethod, SecuritySettings};
    use mupdf::pdf::Permission;
    use std::io::BufReader;
    fn fixture() -> Result<Document> {
        let mut doc = Document::blank()?;
        doc.add_text(0, 25., 50., 16., "FIRST page <literal> & value")?;
        doc.add_blank_page(200., 100.)?;
        doc.add_text(1, 20., 40., 14., "SECOND page")?;
        doc.rotate_page(1, 90)?;
        Ok(doc)
    }
    #[test]
    fn text_html_selection_unicode_images_and_source_preservation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let doc = fixture()?;
        let original = doc.snapshot()?;
        let output = dir.path().join("chosen.txt");
        doc.export_text_file(
            &[1, 0],
            TextFormat::Text { layout: false },
            "ignored",
            &output,
            |_, _| true,
        )?;
        let text = fs::read_to_string(&output)?;
        assert!(text.starts_with("SECOND") && text.contains('\x0c'));
        assert!(text.find("SECOND") < text.find("FIRST"));
        doc.export_text_file(&[0], TextFormat::Html, "<script>&\"", &output, |_, _| true)?;
        let html = fs::read_to_string(&output)?;
        assert!(html.contains("&lt;script&gt;&amp;&quot;"));
        assert!(html.contains("&lt;literal&gt;") && !html.contains("<script>"));
        assert!(!html.contains("SECOND") && html.contains("default-src 'none'"));
        let unicode = Document::from_plain_text("Résumé 文書 & <literal>")?;
        unicode.export_text_file(
            &[0],
            TextFormat::Text { layout: true },
            "Unicode",
            &output,
            |_, _| true,
        )?;
        assert!(fs::read_to_string(&output)?.contains("文書"));
        let image = Document::from_convertible_bytes(&doc.render_page(0, 0.5)?, "png")?;
        image.export_text_file(&[0], TextFormat::Html, "Image", &output, |_, _| true)?;
        assert!(fs::read_to_string(&output)?.contains("data:image/png;base64,"));
        assert_eq!(&*original, &*doc.snapshot()?);
        Ok(())
    }
    #[test]
    fn raster_encoders_selection_rotation_resolution_and_multipage_tiff() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let doc = fixture()?;
        for format in [RasterFormat::Png, RasterFormat::Jpeg, RasterFormat::Tiff] {
            let options = ImageOptions {
                pages: vec![1],
                dpi: 144,
                format,
                single_tiff: false,
            };
            let files = doc.export_images(&options, dir.path(), "page", |_, _| true)?;
            assert_eq!(files.len(), 1);
            assert!(files[0]
                .file_name()
                .unwrap()
                .to_string_lossy()
                .contains("002"));
            if format == RasterFormat::Tiff {
                let mut decoder =
                    tiff::decoder::Decoder::new(BufReader::new(fs::File::open(&files[0])?))?;
                assert_eq!(decoder.dimensions()?, (200, 400));
                assert_eq!(decoder.get_tag_u32(tiff::tags::Tag::ResolutionUnit)?, 2);
                assert!(!decoder.more_images());
                decoder.read_image()?;
            } else if format == RasterFormat::Jpeg {
                let decoded = image::load_from_memory_with_format(
                    &fs::read(&files[0])?,
                    image::ImageFormat::Jpeg,
                )?;
                assert_eq!((decoded.width(), decoded.height()), (200, 400));
            } else {
                let decoded = mupdf::Image::from_bytes(&fs::read(&files[0])?)?;
                assert_eq!((decoded.width(), decoded.height()), (200, 400));
            }
        }
        let options = ImageOptions {
            pages: vec![1, 0],
            dpi: 72,
            format: RasterFormat::Tiff,
            single_tiff: true,
        };
        let files = doc.export_images(&options, dir.path(), "combined", |_, _| true)?;
        let mut decoder = tiff::decoder::Decoder::new(BufReader::new(fs::File::open(&files[0])?))?;
        assert_eq!(decoder.dimensions()?, (100, 200));
        decoder.read_image()?;
        assert!(decoder.more_images());
        decoder.next_image()?;
        assert_eq!(decoder.dimensions()?, (595, 842));
        decoder.read_image()?;
        assert!(!decoder.more_images());
        Ok(())
    }
    #[test]
    fn export_cancellation_conflicts_and_invalid_inputs_leave_files_intact() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let doc = fixture()?;
        let text = dir.path().join("existing.txt");
        fs::write(&text, b"untouched")?;
        let result = doc.export_text_file(
            &[0, 1],
            TextFormat::Text { layout: false },
            "",
            &text,
            |done, _| done < 1,
        );
        assert!(result.unwrap_err().is::<Cancelled>());
        assert_eq!(fs::read(&text)?, b"untouched");
        let folder = dir.path().join("images");
        let options = ImageOptions {
            pages: vec![0, 1],
            dpi: 72,
            format: RasterFormat::Png,
            single_tiff: false,
        };
        assert!(doc
            .export_images(&options, &folder, "page", |done, _| done < 1)
            .unwrap_err()
            .is::<Cancelled>());
        assert_eq!(fs::read_dir(&folder)?.count(), 0);
        fs::write(folder.join("page_002.png"), b"untouched")?;
        assert!(doc
            .export_images(&options, &folder, "page", |_, _| true)
            .is_err());
        assert!(!folder.join("page_001.png").exists());
        assert_eq!(fs::read(folder.join("page_002.png"))?, b"untouched");
        fs::remove_file(folder.join("page_002.png"))?;
        // A late collision, after preflight but before publication, must roll back page 1.
        assert!(doc
            .export_images(&options, &folder, "page", |done, total| {
                if done == total {
                    fs::write(folder.join("page_002.png"), b"late collision").unwrap();
                }
                true
            })
            .is_err());
        assert!(!folder.join("page_001.png").exists());
        assert_eq!(fs::read(folder.join("page_002.png"))?, b"late collision");
        assert!(doc
            .export_text_file(&[], TextFormat::Html, "", &text, |_, _| true)
            .is_err());
        assert!(doc
            .export_text_file(&[0, 0], TextFormat::Html, "", &text, |_, _| true)
            .is_err());
        assert!(doc
            .export_text_file(&[99], TextFormat::Html, "", &text, |_, _| true)
            .is_err());
        assert!(doc
            .export_images(&options, &folder, "../escape", |_, _| true)
            .is_err());
        let options = ImageOptions {
            dpi: 1200,
            pages: vec![0],
            ..options
        };
        assert!(doc
            .export_images(&options, &folder, "large", |_, _| true)
            .is_err());
        assert!(!folder.join("large_001.png").exists());
        Ok(())
    }
    #[test]
    fn exports_enforce_copy_permissions_and_protect_source_aliases() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut doc = fixture()?;
        let source = dir.path().join("source.pdf");
        doc.save(&source)?;
        let before = fs::read(&source)?;
        assert!(doc
            .export_text_file(&[0], TextFormat::Html, "", &source, |_, _| true)
            .is_err());
        #[cfg(unix)]
        {
            let alias = dir.path().join("hard.txt");
            fs::hard_link(&source, &alias)?;
            assert!(doc.validate_export_path(&alias).is_err());
            let symbolic = dir.path().join("symbolic.txt");
            std::os::unix::fs::symlink(&source, &symbolic)?;
            assert!(doc.validate_export_path(&symbolic).is_err());
        }
        assert_eq!(fs::read(&source)?, before);
        doc.set_security(&SecuritySettings {
            method: SecurityMethod::Aes256,
            open_password: zeroize::Zeroizing::new("reader".into()),
            permissions_password: zeroize::Zeroizing::new("owner".into()),
            permissions: Permission::PRINT,
        })?;
        let restricted = Document::from_bytes(&doc.snapshot()?, Some("reader"))?;
        let output = dir.path().join("denied.txt");
        assert!(restricted
            .export_text_file(
                &[0],
                TextFormat::Text { layout: false },
                "",
                &output,
                |_, _| true
            )
            .is_err());
        assert!(restricted
            .export_text_file(&[0], TextFormat::Html, "", &output, |_, _| true)
            .is_err());
        let folder = dir.path().join("denied-images");
        for format in [RasterFormat::Png, RasterFormat::Jpeg, RasterFormat::Tiff] {
            let options = ImageOptions {
                pages: vec![0],
                dpi: 72,
                format,
                single_tiff: format == RasterFormat::Tiff,
            };
            assert!(restricted
                .export_images(&options, &folder, "page", |_, _| true)
                .is_err());
        }
        assert!(!output.exists() && !folder.exists());
        Ok(())
    }
}
