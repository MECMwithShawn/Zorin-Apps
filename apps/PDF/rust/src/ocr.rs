//! OCR keeps original pages, images, annotations and forms. Tesseract creates
//! an invisible text-only PDF; Rust inserts it as one transactional edit.
use crate::document::{atomic_write, Document, Operation};
use anyhow::{ensure, Context, Result};
use mupdf::{
    pdf::{PdfDocument, PdfObject},
    Buffer, Matrix, TextExtractOptions,
};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const LIMIT: u64 = 512 * 1024 * 1024;
#[derive(Debug)]
pub struct Cancelled;
impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OCR cancelled")
    }
}
impl std::error::Error for Cancelled {}

pub struct Options {
    pub pages: Vec<usize>,
    pub language: String,
    pub data: PathBuf,
    pub dpi: u32,
    pub skip_text_pages: bool,
}
fn valid_language(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 48
        && code.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}
pub fn languages(data: &Path) -> Vec<String> {
    let mut languages: Vec<_> = fs::read_dir(data)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_file() || path.extension()?.to_str()? != "traineddata" {
                return None;
            }
            let code = path.file_stem()?.to_str()?;
            (valid_language(code) && code != "osd").then(|| code.to_owned())
        })
        .collect();
    languages.sort();
    languages
}
pub fn default_data() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = std::env::var_os("TESSDATA_PREFIX") {
        candidates.push(path.into());
    }
    if let Some(path) = std::env::var_os("XDG_DATA_HOME") {
        candidates.push(PathBuf::from(path).join("axentra-pdf/tessdata"));
    } else if let Some(path) = std::env::var_os("HOME") {
        candidates.push(PathBuf::from(path).join(".local/share/axentra-pdf/tessdata"));
    }
    for path in [
        "/usr/share/tesseract-ocr/5/tessdata",
        "/usr/share/tesseract-ocr/4.00/tessdata",
        "/usr/share/tessdata",
    ] {
        candidates.push(PathBuf::from(path));
    }
    candidates
        .into_iter()
        .find(|path| !languages(path).is_empty())
}
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn run(
    command: &mut Command,
    output: &Path,
    log: &Path,
    mut keep_going: impl FnMut() -> bool,
) -> Result<()> {
    let file = File::create(log)?;
    let mut child = Process(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::from(file.try_clone()?))
            .stderr(Stdio::from(file))
            .spawn()
            .context("Install Tesseract OCR to recognise text")?,
    );
    let start = Instant::now();
    loop {
        if !keep_going() {
            return Err(Cancelled.into());
        }
        ensure!(
            start.elapsed() < Duration::from_secs(600),
            "OCR processing timed out"
        );
        ensure!(
            !fs::metadata(output).is_ok_and(|m| m.len() > LIMIT)
                && fs::metadata(log)?.len() <= 1024 * 1024,
            "OCR exceeded its output limit"
        );
        if let Some(status) = child.0.try_wait()? {
            ensure!(
                status.success(),
                "The native OCR engine could not process this page"
            );
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
fn insert_layer(
    target: &mut PdfDocument,
    index: usize,
    path: &Path,
    placement: &Matrix,
) -> Result<()> {
    let mut source = PdfDocument::open(path.to_str().context("Invalid OCR temporary path")?)?;
    let source_page = source.load_pdf_page(0)?;
    let contents = source_page
        .contents()?
        .context("OCR page has no contents")?;
    let mut bytes = Vec::new();
    if contents.is_array()? {
        for stream in contents.array_iter()? {
            bytes.extend(stream?.read_stream()?);
            bytes.push(b'\n');
        }
    } else {
        bytes = contents.read_stream()?;
    }
    let mut form = source.new_dict()?;
    form.dict_put("Type", PdfObject::new_name("XObject")?)?;
    form.dict_put("Subtype", PdfObject::new_name("Form")?)?;
    form.dict_put(
        "BBox",
        source_page
            .object()
            .get_dict_inheritable("MediaBox")?
            .context("OCR page has no MediaBox")?,
    )?;
    form.dict_put("Resources", source_page.resources()?)?;
    let form = source.add_stream(&Buffer::from_bytes(&bytes)?, Some(&form), false)?;
    let graft = target.graft_object(&form)?;
    let mut page = target.load_pdf_page(index as i32)?;
    let mut resources = page.resources()?.copy_dict()?;
    let mut xobjects = if let Some(value) = resources.get_dict("XObject")? {
        value.copy_dict()?
    } else {
        target.new_dict()?
    };
    let mut number = 0;
    let name = loop {
        let name = format!("AxentraOCR{number}");
        if xobjects.get_dict(&*name)?.is_none() {
            break name;
        }
        number += 1;
        ensure!(number < 100_000, "Too many page resources");
    };
    xobjects.dict_put(&*name, graft)?;
    resources.dict_put("XObject", xobjects)?;
    page.object().dict_put("Resources", resources)?;
    // Existing streams are isolated, never rasterized, transformed or replaced.
    page.wrap_contents(target)?;
    let Matrix { a, b, c, d, e, f } = placement;
    page.insert_contents(
        target,
        format!("q\n{a} {b} {c} {d} {e} {f} cm\n/{name} Do\nQ\n").as_bytes(),
        true,
    )?;
    Ok(())
}
impl Document {
    /// Progress returns false to cancel. Cancellation never changes this model.
    pub fn ocr(
        &mut self,
        options: &Options,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<usize> {
        self.require(Operation::Modify)?;
        ensure!(!self.has_signature(), "This signed PDF is open read-only");
        ensure!(
            (150..=600).contains(&options.dpi),
            "Choose an OCR resolution between 150 and 600 dpi"
        );
        let langs: Vec<_> = options.language.split('+').collect();
        ensure!(
            !langs.is_empty()
                && langs.len() <= 2
                && langs.iter().all(|lang| valid_language(lang)
                    && options.data.join(format!("{lang}.traineddata")).is_file()),
            "The selected OCR language data is not installed"
        );
        let pages: Vec<_> = options
            .pages
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        ensure!(!pages.is_empty(), "Select at least one page");
        for &index in &pages {
            self.check_page(index)?;
            let bounds = self.page_bounds(index)?;
            let scale = f64::from(options.dpi) / 72.;
            ensure!(
                (f64::from(bounds.width()) * scale).ceil()
                    * (f64::from(bounds.height()) * scale).ceil()
                    <= 32_000_000.,
                "The selected resolution exceeds the 32 megapixel page limit"
            );
        }
        let dir = tempfile::Builder::new().prefix("axentra-ocr-").tempdir()?;
        let snapshot = self.snapshot()?;
        let rendering = Self::from_bytes(&snapshot, Some(self.password()))?;
        let image = dir.path().join("page.png");
        let log = dir.path().join("engine.log");
        let mut overlays = Vec::new();
        let mut total_size = 0;
        for (position, &index) in pages.iter().enumerate() {
            if !progress(position, pages.len()) {
                return Err(Cancelled.into());
            }
            let page = self.inner.load_pdf_page(index as i32)?;
            if options.skip_text_pages
                && page
                    .text(TextExtractOptions::default())?
                    .trim()
                    .chars()
                    .count()
                    > 20
            {
                continue;
            }
            if page.images()?.is_empty()
                && page.drawings()?.is_empty()
                && page.text(TextExtractOptions::default())?.trim().is_empty()
            {
                continue;
            }
            // A PDF's display rotation is known exactly. Recognise the original
            // upright content, then map the text layer into original PDF space.
            // This avoids asking the OCR engine to guess upside-down text.
            rendering
                .inner
                .load_pdf_page(index as i32)?
                .set_rotation(0)?;
            atomic_write(
                &image,
                &rendering.render_page(index, options.dpi as f32 / 72.)?,
            )?;
            let stem = dir.path().join(format!("layer-{index}"));
            let layer = stem.with_extension("pdf");
            let mut command = Command::new(if Path::new("/usr/bin/tesseract").is_file() {
                "/usr/bin/tesseract"
            } else {
                "tesseract"
            });
            command
                .arg(&image)
                .arg(&stem)
                .arg("--tessdata-dir")
                .arg(&options.data)
                .arg("-l")
                .arg(&options.language)
                .arg("--dpi")
                .arg(options.dpi.to_string())
                .args(["-c", "textonly_pdf=1", "pdf"]);
            run(&mut command, &layer, &log, || {
                progress(position, pages.len())
            })?;
            fs::remove_file(&image)?;
            total_size += fs::metadata(&layer)?.len();
            ensure!(total_size <= LIMIT, "OCR text exceeds the editing limit");
            let recognized = Self::open(&layer, None)?;
            ensure!(
                recognized.page_count()? == 1,
                "OCR returned an unexpected page count"
            );
            if !recognized.text(0)?.trim().is_empty() {
                let destination = rendering.inner.load_pdf_page(index as i32)?;
                let source = recognized.inner.load_pdf_page(0)?;
                let to = destination.bounds()?;
                let from = source.bounds()?;
                let mut placement = source.ctm()?;
                placement.concat(Matrix::new_scale(
                    to.width() / from.width(),
                    to.height() / from.height(),
                ));
                placement.concat(
                    destination
                        .ctm()?
                        .invert()
                        .context("Invalid page transform")?,
                );
                overlays.push((index, layer, placement));
            }
        }
        if !progress(pages.len(), pages.len()) {
            return Err(Cancelled.into());
        }
        if overlays.is_empty() {
            return Ok(0);
        }
        self.edit("OCR", Operation::Modify, |target| {
            for &(index, ref path, ref placement) in &overlays {
                if !progress(pages.len(), pages.len()) {
                    return Err(Cancelled.into());
                }
                insert_layer(target, index, path, placement)?;
            }
            Ok(())
        })?;
        Ok(overlays.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mupdf::pdf::{Encryption, PdfWriteOptions, Permission};
    fn scanned() -> Result<Document> {
        let mut text = Document::blank()?;
        text.add_text(
            0,
            70.,
            100.,
            24.,
            "SEARCHABLE SCANNED PAGE\nInvoice number 12345",
        )?;
        Document::from_convertible_bytes(&text.render_page(0, 2.)?, "png")
    }
    fn options() -> Options {
        Options {
            pages: vec![0],
            language: "eng".into(),
            data: default_data().unwrap(),
            dpi: 200,
            skip_text_pages: true,
        }
    }
    #[test]
    #[ignore = "requires native Tesseract, English language data and QPDF"]
    fn ocr_preserves_images_annotations_rotation_and_history() -> Result<()> {
        let mut original_position: Option<mupdf::Point> = None;
        for rotation in [0, 90, 180, 270] {
            let mut doc = scanned()?;
            if rotation == 270 {
                doc.inner
                    .load_pdf_page(0)?
                    .set_crop_box(mupdf::Rect::new(10., 10., 550., 500.))?;
                // This is a fixture mutation before the first snapshot.
                let mut bytes = Vec::new();
                doc.inner.write_to(&mut bytes)?;
                doc = Document::from_bytes(&bytes, None)?;
            }
            doc.add_note(0, 20., 20., "Keep this note")?;
            doc.rotate_page(0, rotation)?;
            let before = doc.snapshot()?;
            let appearance = doc.render_page(0, 1.)?;
            assert!(doc.text(0)?.trim().is_empty());
            assert_eq!(doc.ocr(&options(), |_, _| true)?, 1);
            assert!(
                doc.text(0)?.contains("12345"),
                "rotation {rotation}: {}",
                doc.text(0)?
            );
            let after_appearance = doc.render_page(0, 1.)?;
            if after_appearance != appearance {
                let evidence = tempfile::Builder::new()
                    .prefix("axentra-ocr-regression-")
                    .tempdir()?
                    .keep();
                fs::write(evidence.join("before.png"), &appearance)?;
                fs::write(evidence.join("after.png"), &after_appearance)?;
                fs::write(evidence.join("before.pdf"), &*before)?;
                fs::write(evidence.join("after.pdf"), &*doc.snapshot()?)?;
                anyhow::bail!(
                    "OCR changed visible page content at rotation {rotation}: {}",
                    evidence.display()
                );
            }
            assert_eq!(doc.inner.load_pdf_page(0)?.annotations().count(), 1);
            assert_eq!(doc.inner.load_pdf_page(0)?.rotation()?, rotation);
            let found = doc.inner.load_page(0)?.search("12345", 16)?;
            assert!(
                !found.is_empty(),
                "Recognised words have no searchable geometry"
            );
            let quad = &found[0];
            let center =
                mupdf::Point::new((quad.ul.x + quad.lr.x) / 2., (quad.ul.y + quad.lr.y) / 2.);
            let ctm = doc.inner.load_pdf_page(0)?.ctm()?;
            if let Some(original) = original_position {
                let expected = original.transform(&ctm);
                ensure!(
                    (center.x - expected.x).abs() < 5. && (center.y - expected.y).abs() < 5.,
                    "OCR selection moved on rotated/cropped page: {center:?} vs {expected:?}"
                );
            } else {
                original_position = Some(center.transform(&ctm.invert().unwrap()));
            }
            doc.undo()?;
            assert_eq!(&*doc.snapshot()?, &*before);
            doc.redo()?;
            assert!(doc.text(0)?.contains("12345"));
        }
        Ok(())
    }
    #[test]
    #[ignore = "requires native Tesseract, English language data and QPDF"]
    fn selected_pages_forms_and_partial_cancellation() -> Result<()> {
        use crate::forms::{FieldKind, NewField};
        let mut doc = scanned()?;
        doc.create_field(
            0,
            mupdf::Rect::new(20., 300., 40., 320.),
            NewField::new(FieldKind::Checkbox),
        )?;
        doc.duplicate_page(0)?;
        let original = doc.snapshot()?;
        let mut opts = options();
        opts.pages = vec![1];
        assert_eq!(doc.ocr(&opts, |_, _| true)?, 1);
        assert!(doc.text(0)?.trim().is_empty());
        assert!(doc.text(1)?.contains("12345"));
        assert_eq!(doc.fields()?.len(), 2);
        doc.undo()?;
        assert_eq!(&*doc.snapshot()?, &*original);
        opts.pages = vec![0, 1];
        let error = doc.ocr(&opts, |done, _| done < 1).unwrap_err();
        assert!(error.is::<Cancelled>());
        assert_eq!(
            &*doc.snapshot()?,
            &*original,
            "Partial OCR was committed on cancel"
        );
        Ok(())
    }
    #[test]
    #[ignore = "requires native Tesseract, English language data and QPDF"]
    fn ocr_cancellation_skip_and_permissions() -> Result<()> {
        let mut doc = scanned()?;
        let before = doc.snapshot()?;
        let mut polls = 0;
        let error = doc
            .ocr(&options(), |_, _| {
                polls += 1;
                polls < 4
            })
            .unwrap_err();
        assert!(error.is::<Cancelled>());
        assert_eq!(&*doc.snapshot()?, &*before);
        let mut opts = options();
        opts.language = "../eng".into();
        assert!(doc.ocr(&opts, |_, _| true).is_err());
        assert_eq!(&*doc.snapshot()?, &*before);
        let mut text = Document::blank()?;
        text.add_text(
            0,
            50.,
            80.,
            16.,
            "This page already contains searchable text",
        )?;
        let snapshot = text.snapshot()?;
        assert_eq!(text.ocr(&options(), |_, _| true)?, 0);
        assert_eq!(&*text.snapshot()?, &*snapshot);
        let mut settings = PdfWriteOptions::default();
        settings
            .set_encryption(Encryption::Aes256)
            .set_user_password("reader")
            .set_owner_password("owner")
            .set_permissions(Permission::PRINT);
        let mut bytes = Vec::new();
        doc.inner.write_to_with_options(&mut bytes, settings)?;
        let mut reader = Document::from_bytes(&bytes, Some("reader"))?;
        assert!(reader
            .ocr(&options(), |_, _| panic!("Permission checked too late"))
            .is_err());
        let mut owner = Document::from_bytes(&bytes, Some("owner"))?;
        owner.ocr(&options(), |_, _| true)?;
        assert!(owner.encrypted() && owner.text(0)?.contains("12345"));
        Ok(())
    }
}
