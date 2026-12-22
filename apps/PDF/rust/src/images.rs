//! Image placement and XObject editing. Shared image replacements affect every
//! reference, matching the original application; insertion isolates resources.
use crate::document::{atomic_write, Document, Operation};
use anyhow::{ensure, Context, Result};
use mupdf::{
    pdf::{PdfDocument, PdfObject},
    Buffer, Image, Matrix, Rect, TextPageFlags,
};
use std::{collections::BTreeSet, io::Read, path::Path};

const MAX_BYTES: u64 = 128 * 1024 * 1024;
const MAX_PIXELS: u64 = 32_000_000;
#[derive(Clone, Debug)]
pub struct PageImage {
    pub page: usize,
    pub xref: i32,
    pub rect: Rect,
    pub width: u32,
    pub height: u32,
}
pub fn read_image(path: &Path) -> Result<Vec<u8>> {
    let file = crate::document::open_regular_file(path).context("Could not open image")?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    image(&bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(name: &str) -> Document {
        Document::open(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/images")
                .join(name),
            None,
        )
        .unwrap()
    }
    const QUADRANTS: &[u8] = include_bytes!("../../tests/fixtures/images/quadrants.png");
    const REPLACEMENT: &[u8] = include_bytes!("../../tests/fixtures/images/replacement.png");
    fn pixel(doc: &Document, page: usize, x: usize, y: usize) -> Vec<u8> {
        let pix = doc.render_rgb(page, 1.).unwrap();
        let start = y * pix.stride() as usize + x * pix.n() as usize;
        pix.samples()[start..start + 3].to_vec()
    }
    #[test]
    fn image_insertion_respects_crop_rotation_and_orientation() {
        for rotation in [0, 90, 180, 270] {
            let mut doc = Document::blank().unwrap();
            doc.edit("Fixture crop", Operation::Modify, |inner| {
                let mut p = inner.load_pdf_page(0)?;
                p.set_crop_box(Rect::new(20., 20., 575., 822.))?;
                p.set_rotation(rotation)?;
                Ok(())
            })
            .unwrap();
            let before = doc.snapshot().unwrap();
            let rect = Rect::new(20., 40., 180., 120.);
            doc.add_page_image(0, rect, QUADRANTS, true, true).unwrap();
            let images = doc.page_images(0).unwrap();
            assert_eq!(images.len(), 1);
            let r = images[0].rect;
            assert!(
                (r.x0 - rect.x0).abs() < 0.1
                    && (r.y0 - rect.y0).abs() < 0.1
                    && (r.x1 - rect.x1).abs() < 0.1
                    && (r.y1 - rect.y1).abs() < 0.1,
                "{rotation}: {r:?}"
            );
            assert_eq!(pixel(&doc, 0, 40, 60), vec![255, 0, 0]);
            assert_eq!(pixel(&doc, 0, 160, 60), vec![0, 255, 0]);
            assert_eq!(pixel(&doc, 0, 40, 100), vec![0, 0, 255]);
            doc.undo().unwrap();
            assert_eq!(*doc.snapshot().unwrap(), *before);
            doc.redo().unwrap();
            assert_eq!(doc.page_images(0).unwrap().len(), 1);
        }
    }
    #[test]
    fn shared_image_replacement_deletion_and_undo_retain_other_content() {
        let mut doc = fixture("shared.pdf");
        let before = doc.snapshot().unwrap();
        let before_render = doc.render_rgb(0, 1.).unwrap();
        let unchanged_text =
            before_render.samples()[..95 * before_render.stride() as usize].to_vec();
        let first = doc.page_images(0).unwrap()[0].clone();
        assert_eq!(doc.page_images(1).unwrap()[0].xref, first.xref);
        doc.replace_page_image(0, first.xref, REPLACEMENT).unwrap();
        assert_eq!(pixel(&doc, 0, 100, 120), vec![25, 170, 220]);
        assert_eq!(pixel(&doc, 1, 120, 170), vec![25, 170, 220]);
        assert!(doc.text(0).unwrap().contains("Shared image fixture"));
        assert!(doc.text(1).unwrap().contains("Second occurrence"));
        doc.delete_page_image(0, first.xref).unwrap();
        assert!(doc.page_images(0).unwrap().is_empty());
        assert!(doc.page_images(1).unwrap().is_empty());
        assert_eq!(pixel(&doc, 0, 100, 120), vec![255, 255, 255]);
        assert_eq!(pixel(&doc, 1, 120, 170), vec![255, 255, 255]);
        let after_render = doc.render_rgb(0, 1.).unwrap();
        assert_eq!(
            &after_render.samples()[..95 * after_render.stride() as usize],
            unchanged_text
        );
        doc.undo().unwrap();
        assert_eq!(pixel(&doc, 0, 100, 120), vec![25, 170, 220]);
        doc.undo().unwrap();
        assert_eq!(*doc.snapshot().unwrap(), *before);
        let mut nested = fixture("nested.pdf");
        let im = nested.page_images(0).unwrap()[0].clone();
        nested.replace_page_image(0, im.xref, REPLACEMENT).unwrap();
        assert_eq!(pixel(&nested, 0, 100, 120), vec![25, 170, 220]);
    }
    #[test]
    fn image_extraction_cmyk_and_invalid_inputs() {
        let mut doc = fixture("shared.pdf");
        let im = doc.page_images(0).unwrap()[0].clone();
        let (data, ext) = doc.extract_page_image(0, im.xref).unwrap();
        assert_eq!(ext, "png");
        let extracted = Image::from_bytes(&data).unwrap();
        assert_eq!((extracted.width(), extracted.height()), (16, 8));
        let before = doc.snapshot().unwrap();
        assert!(doc.replace_page_image(0, im.xref, b"broken").is_err());
        assert!(doc
            .add_page_image(0, Rect::new(-10., 0., 10., 20.), QUADRANTS, true, true)
            .is_err());
        assert_eq!(*doc.snapshot().unwrap(), *before);
        assert!(doc
            .save_page_image(0, im.xref, doc.path().unwrap())
            .is_err());
        let cmyk = fixture("cmyk.pdf");
        let im = cmyk.page_images(0).unwrap()[0].clone();
        let (bytes, ext) = cmyk.extract_page_image(0, im.xref).unwrap();
        assert_eq!(ext, "jpg");
        assert_eq!(
            bytes,
            include_bytes!("../../tests/fixtures/images/cmyk.jpg")
        );
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("cmyk.docx");
        cmyk.export_office(
            &[0],
            crate::office_exports::OfficeFormat::Word,
            &path,
            |_, _| true,
        )
        .unwrap();
        assert!(path.metadata().unwrap().len() > 1000);
    }
    #[test]
    fn image_commands_enforce_modification_and_copy_permissions() {
        use crate::security::{SecurityMethod, SecuritySettings};
        use mupdf::pdf::Permission;
        let mut doc = fixture("shared.pdf");
        let im = doc.page_images(0).unwrap()[0].clone();
        doc.set_security(&SecuritySettings {
            method: SecurityMethod::Aes256,
            open_password: zeroize::Zeroizing::new("reader".into()),
            permissions_password: zeroize::Zeroizing::new("owner".into()),
            permissions: Permission::PRINT,
        })
        .unwrap();
        let mut reader = Document::from_bytes(&doc.snapshot().unwrap(), Some("reader")).unwrap();
        let before = reader.snapshot().unwrap();
        assert!(reader.extract_page_image(0, im.xref).is_err());
        assert!(reader.replace_page_image(0, im.xref, REPLACEMENT).is_err());
        assert!(reader.delete_page_image(0, im.xref).is_err());
        assert!(reader
            .add_page_image(0, Rect::new(20., 20., 100., 100.), QUADRANTS, true, true)
            .is_err());
        assert_eq!(*reader.snapshot().unwrap(), *before);
    }
}
pub(crate) fn image(bytes: &[u8]) -> Result<Image> {
    ensure!(
        !bytes.is_empty() && bytes.len() as u64 <= MAX_BYTES,
        "Image exceeds the 128 MiB input limit"
    );
    let image = Image::from_bytes(bytes)?;
    ensure!(
        image.width() > 0
            && image.height() > 0
            && u64::from(image.width()) * u64::from(image.height()) <= MAX_PIXELS,
        "Image exceeds 32 megapixels"
    );
    // Decode before starting an edit, so malformed inputs cannot become a PDF resource.
    let _ = image.to_pixmap()?;
    Ok(image)
}
fn resource_images(
    resources: PdfObject,
    depth: usize,
    seen: &mut BTreeSet<i32>,
    out: &mut BTreeSet<i32>,
) -> Result<()> {
    ensure!(depth < 32, "Image resources are nested too deeply");
    if let Some(objects) = resources.get_dict("XObject")? {
        for entry in objects.dict_iter()? {
            let (_, object) = entry?;
            let xref = object.as_indirect()?;
            if xref > 0 && !seen.insert(xref) {
                continue;
            }
            ensure!(seen.len() <= 10_000, "Too many page image resources");
            let subtype = object
                .get_dict("Subtype")?
                .map(|v| v.as_name())
                .transpose()?
                .unwrap_or_default();
            if subtype == b"Image"
                && xref > 0
                && !object
                    .get_dict("AxentraDeletedImage")?
                    .is_some_and(|v| v.as_bool().unwrap_or(false))
            {
                out.insert(xref);
            }
            if subtype == b"Form" {
                if let Some(nested) = object.get_dict("Resources")? {
                    resource_images(nested, depth + 1, seen, out)?
                }
            }
        }
    }
    Ok(())
}
fn replace_object(doc: &mut PdfDocument, xref: i32, replacement: PdfObject) -> Result<()> {
    let mut target = doc.new_indirect(xref, 0)?;
    let mut dictionary = replacement
        .resolve()?
        .context("Replacement image is missing")?
        .copy_dict()?;
    for name in ["OC", "StructParent"] {
        if let Some(value) = target.get_dict(name)? {
            dictionary.dict_put(name, value)?
        }
    }
    let bytes = replacement.read_stream()?;
    target.write_object(&dictionary)?;
    target.write_stream_buffer(&Buffer::from_bytes(&bytes)?)?;
    Ok(())
}
impl Document {
    /// Display/hit testing does not require copying the image to the clipboard.
    pub fn page_images(&self, index: usize) -> Result<Vec<PageImage>> {
        let page = self.inner.load_pdf_page(self.check_page(index)?)?;
        let mut xrefs = BTreeSet::new();
        resource_images(page.resources()?, 0, &mut BTreeSet::new(), &mut xrefs)?;
        let mut images = Vec::new();
        for xref in xrefs {
            let loaded = self.inner.load_image(xref)?;
            ensure!(
                u64::from(loaded.width()) * u64::from(loaded.height()) <= MAX_PIXELS,
                "Page image exceeds 32 megapixels"
            );
            images.push((xref, loaded));
        }
        let text = page.to_text_page(TextPageFlags::PRESERVE_IMAGES)?;
        let mut found = Vec::new();
        for block in text.blocks() {
            if let Some(image) = block.image() {
                if let Some((xref, _)) = images
                    .iter()
                    .find(|(_, loaded)| loaded.is_same_image(&image))
                {
                    found.push(PageImage {
                        page: index,
                        xref: *xref,
                        rect: block.bounds(),
                        width: image.width(),
                        height: image.height(),
                    });
                }
            }
        }
        Ok(found)
    }
    pub fn add_page_image(
        &mut self,
        index: usize,
        rect: Rect,
        bytes: &[u8],
        keep_proportion: bool,
        overlay: bool,
    ) -> Result<i32> {
        self.require(Operation::Modify)?;
        self.check_page(index)?;
        let source = image(bytes)?;
        let bounds = self.page_bounds(index)?;
        ensure!(
            [rect.x0, rect.y0, rect.x1, rect.y1]
                .iter()
                .all(|v| v.is_finite())
                && rect.width() > 0.
                && rect.height() > 0.
                && rect.x0 >= bounds.x0
                && rect.y0 >= bounds.y0
                && rect.x1 <= bounds.x1
                && rect.y1 <= bounds.y1,
            "Place the image inside the page"
        );
        let mut rect = rect;
        if keep_proportion {
            let scale =
                (rect.width() / source.width() as f32).min(rect.height() / source.height() as f32);
            let (w, h) = (
                source.width() as f32 * scale,
                source.height() as f32 * scale,
            );
            let (x, y) = ((rect.x0 + rect.x1 - w) / 2., (rect.y0 + rect.y1 - h) / 2.);
            rect = Rect::new(x, y, x + w, y + h);
        }
        self.edit("Add image", Operation::Modify, |doc| {
            let mut page = doc.load_pdf_page(index as i32)?;
            let mut placement = Matrix::new(rect.width(), 0., 0., -rect.height(), rect.x0, rect.y1);
            placement.concat(
                page.ctm()?
                    .invert()
                    .context("Invalid page transformation")?,
            );
            let object = doc.add_image(&source)?;
            let xref = object.as_indirect()?;
            let mut resources = page.resources()?.copy_dict()?;
            let mut objects = resources
                .get_dict("XObject")?
                .map(|o| o.copy_dict())
                .transpose()?
                .unwrap_or(doc.new_dict()?);
            let mut number = 0;
            let name = loop {
                let name = format!("AxentraImage{number}");
                if objects.get_dict(&*name)?.is_none() {
                    break name;
                }
                number += 1;
                ensure!(number < 100_000, "Too many page resources");
            };
            objects.dict_put(&*name, object)?;
            resources.dict_put("XObject", objects)?;
            page.object().dict_put("Resources", resources)?;
            page.wrap_contents(doc)?;
            let Matrix { a, b, c, d, e, f } = placement;
            page.insert_contents(
                doc,
                format!("q\n{a} {b} {c} {d} {e} {f} cm\n/{name} Do\nQ\n").as_bytes(),
                overlay,
            )?;
            Ok(xref)
        })
    }
    fn require_page_image(&self, index: usize, xref: i32) -> Result<()> {
        ensure!(
            self.page_images(index)?.iter().any(|im| im.xref == xref),
            "That image is no longer on this page"
        );
        Ok(())
    }
    pub fn replace_page_image(&mut self, index: usize, xref: i32, bytes: &[u8]) -> Result<()> {
        self.require(Operation::Modify)?;
        self.require_page_image(index, xref)?;
        let source = image(bytes)?;
        self.edit("Replace image", Operation::Modify, |doc| {
            let object = doc.add_image(&source)?;
            replace_object(doc, xref, object)
        })
    }
    pub fn delete_page_image(&mut self, index: usize, xref: i32) -> Result<()> {
        self.require(Operation::Modify)?;
        self.require_page_image(index, xref)?;
        self.edit("Delete image", Operation::Modify, |doc| {
            // Every existing Do remains valid, including references in nested forms.
            // A transparent image would introduce page-wide compositing and can
            // change the antialiasing of unrelated text. An empty form paints nothing.
            let mut form = doc.new_dict()?;
            form.dict_put("Type", PdfObject::new_name("XObject")?)?;
            form.dict_put("Subtype", PdfObject::new_name("Form")?)?;
            form.dict_put("Resources", doc.new_dict()?)?;
            let mut bounds = doc.new_array()?;
            for value in [0, 0, 1, 1] {
                bounds.array_push(PdfObject::new_int(value)?)?;
            }
            form.dict_put("BBox", bounds)?;
            let empty = doc.add_stream(&Buffer::from_bytes(b"")?, Some(&form), false)?;
            replace_object(doc, xref, empty)
        })
    }
    pub fn extract_page_image(&self, index: usize, xref: i32) -> Result<(Vec<u8>, &'static str)> {
        self.require(Operation::Copy)?;
        self.require_page_image(index, xref)?;
        let object = self.inner.new_indirect(xref, 0)?;
        if object
            .get_dict("Filter")?
            .is_some_and(|f| f.as_name().is_ok_and(|n| n == b"DCTDecode"))
        {
            let bytes = object.read_raw_stream()?;
            ensure!(
                bytes.len() as u64 <= MAX_BYTES,
                "Image exceeds export limit"
            );
            return Ok((bytes, "jpg"));
        }
        let image = self.inner.load_image(xref)?;
        let mut png = Vec::new();
        image
            .to_png_buffer()?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut png)?;
        ensure!(png.len() as u64 <= MAX_BYTES, "Image exceeds export limit");
        Ok((png, "png"))
    }
    pub fn save_page_image(&self, index: usize, xref: i32, path: &Path) -> Result<()> {
        self.validate_export_path(path)?;
        let (bytes, _) = self.extract_page_image(index, xref)?;
        atomic_write(path, &bytes)
    }
}
