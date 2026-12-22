//! Transactional PDF state. Unchanged saves preserve the original bytes; edits
//! are prepared on a separate document before they replace the current state.
use anyhow::{bail, Context, Result};
use mupdf::{
    pdf::{
        Encryption, PdfAnnotationType, PdfDocument, PdfObject, PdfRedactOptions, PdfWriteOptions,
        Permission,
    },
    shape::{Shape, TextboxOptions},
    Colorspace, Font, ImageFormat, Matrix, Rect, TextExtractOptions,
};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const MAX_DOCUMENT: usize = 512 * 1024 * 1024;
const HISTORY_BUDGET: usize = 256 * 1024 * 1024;
const MAX_PIXELS: f64 = 32_000_000.0;

#[derive(Clone, Copy, Debug)]
pub enum Operation {
    Modify,
    Annotate,
    FillForms,
    EditForms,
    Assemble,
    Copy,
    Print,
    PrintHighQuality,
    Accessibility,
    ChangeSecurity,
}
struct Snapshot {
    label: String,
    bytes: Zeroizing<Vec<u8>>,
    password: Zeroizing<String>,
    revision: u64,
}
pub struct Document {
    pub(crate) inner: PdfDocument,
    path: Option<PathBuf>,
    password: Zeroizing<String>,
    encrypted: bool,
    owner_authenticated: bool,
    encryption_revision: i32,
    signed: bool,
    signature_uncertain: bool,
    exact_bytes: Option<Zeroizing<Vec<u8>>>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    revision: u64,
    saved_revision: u64,
    next_revision: u64,
}

impl Document {
    pub fn blank() -> Result<Self> {
        let mut inner = PdfDocument::new();
        inner.new_page((595.0, 842.0))?;
        Ok(Self {
            inner,
            path: None,
            password: Zeroizing::new(String::new()),
            encrypted: false,
            owner_authenticated: true,
            encryption_revision: 0,
            signed: false,
            signature_uncertain: false,
            exact_bytes: None,
            undo: vec![],
            redo: vec![],
            revision: 0,
            saved_revision: 0,
            next_revision: 1,
        })
    }

    pub fn open(path: &Path, password: Option<&str>) -> Result<Self> {
        let file = open_regular_file(path)
            .with_context(|| format!("Could not read {}", path.display()))?;
        let mut bytes = Zeroizing::new(Vec::new());
        file.take(MAX_DOCUMENT as u64 + 1).read_to_end(&mut bytes)?;
        let mut doc = Self::from_bytes(&bytes, password)?;
        doc.path = Some(path.to_owned());
        Ok(doc)
    }

    pub fn from_bytes(bytes: &[u8], password: Option<&str>) -> Result<Self> {
        if bytes.len() > MAX_DOCUMENT {
            bail!("This document exceeds the 512 MiB editing limit")
        }
        let mut inner = PdfDocument::from_bytes(bytes)?;
        let encryption = inner
            .trailer()?
            .get_dict("Encrypt")?
            .filter(|v| !v.is_null().unwrap_or(false));
        let encrypted = encryption.is_some();
        let encryption_revision = match encryption {
            Some(value) => value
                .get_dict("R")?
                .context("Missing PDF encryption revision")?
                .as_int()?,
            None => 0,
        };
        // Do not call needs_password after authentication: it may reset role state.
        let auth = inner.authenticate_result(password.unwrap_or_default())?;
        if auth == 0 {
            bail!(if password.is_some() {
                "Incorrect document password"
            } else {
                "Document password required"
            });
        }
        let signature = contains_signature(&inner)?;
        Ok(Self {
            inner,
            path: None,
            password: Zeroizing::new(password.unwrap_or_default().into()),
            encrypted,
            owner_authenticated: !encrypted || auth & 4 != 0,
            encryption_revision,
            signed: signature != SignatureState::None,
            signature_uncertain: signature == SignatureState::Uncertain,
            exact_bytes: Some(Zeroizing::new(bytes.to_vec())),
            undo: vec![],
            redo: vec![],
            revision: 0,
            saved_revision: 0,
            next_revision: 1,
        })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
    pub(crate) fn password(&self) -> &str {
        &self.password
    }
    pub fn page_count(&self) -> Result<usize> {
        Ok(usize::try_from(self.inner.page_count()?)?)
    }
    pub fn page_bounds(&self, index: usize) -> Result<Rect> {
        Ok(self.inner.load_page(self.check_page(index)?)?.bounds()?)
    }
    pub fn is_modified(&self) -> bool {
        self.revision != self.saved_revision
    }
    pub(crate) fn mark_generated(&mut self) {
        self.revision = self.next_revision;
        self.next_revision += 1;
    }
    pub fn encrypted(&self) -> bool {
        self.encrypted
    }
    /// Presence only; this does not validate the signature or certificate.
    pub fn has_signature(&self) -> bool {
        self.signed
    }
    /// True when the form field tree could not be fully inspected, so the
    /// document is treated as signed (read-only) to keep its bytes intact.
    pub fn signature_uncertain(&self) -> bool {
        self.signature_uncertain
    }
    pub fn allows(&self, operation: Operation) -> bool {
        if matches!(operation, Operation::ChangeSecurity) {
            return self.owner_authenticated;
        }
        let p = self.inner.permissions();
        match operation {
            Operation::Modify => p.contains(Permission::MODIFY),
            Operation::Annotate => p.contains(Permission::ANNOTATE),
            Operation::FillForms if self.encryption_revision == 2 => {
                p.contains(Permission::ANNOTATE)
            }
            Operation::FillForms => p.intersects(Permission::FORM | Permission::ANNOTATE),
            Operation::EditForms => p.contains(Permission::MODIFY | Permission::ANNOTATE),
            Operation::Assemble if self.encryption_revision == 2 => p.contains(Permission::MODIFY),
            Operation::Assemble => p.contains(Permission::ASSEMBLE),
            Operation::Copy => p.contains(Permission::COPY),
            Operation::Print => p.contains(Permission::PRINT),
            Operation::PrintHighQuality if self.encryption_revision == 2 => {
                p.contains(Permission::PRINT)
            }
            Operation::PrintHighQuality => p.contains(Permission::PRINT | Permission::PRINT_HQ),
            Operation::Accessibility => p.contains(Permission::ACCESSIBILITY),
            Operation::ChangeSecurity => unreachable!(),
        }
    }
    pub fn require(&self, operation: Operation) -> Result<()> {
        if !self.allows(operation) {
            bail!("The document owner has not permitted {operation:?}")
        }
        Ok(())
    }
    pub(crate) fn check_page(&self, index: usize) -> Result<i32> {
        if index >= self.page_count()? {
            bail!("Page index out of range")
        }
        Ok(i32::try_from(index)?)
    }
    pub fn text(&self, index: usize) -> Result<String> {
        self.require(Operation::Copy)?;
        Ok(self
            .inner
            .load_page(self.check_page(index)?)?
            .text(TextExtractOptions::default())?)
    }
    /// Display only. Export callers must additionally require Copy permission.
    pub fn render_page(&self, index: usize, scale: f32) -> Result<Vec<u8>> {
        let pixmap = self.render_rgb(index, scale)?;
        let mut bytes = Vec::new();
        pixmap.write_to(&mut bytes, ImageFormat::PNG)?;
        Ok(bytes)
    }
    pub(crate) fn render_rgb(&self, index: usize, scale: f32) -> Result<mupdf::Pixmap> {
        if !scale.is_finite() || !(0.05..=1200.0 / 72.0).contains(&scale) {
            bail!("Invalid rendering scale")
        }
        let page = self.inner.load_page(self.check_page(index)?)?;
        let bounds = page.bounds()?;
        let width = f64::from(bounds.x1 - bounds.x0) * f64::from(scale);
        let height = f64::from(bounds.y1 - bounds.y0) * f64::from(scale);
        if !width.is_finite()
            || !height.is_finite()
            || width <= 0.0
            || height <= 0.0
            || width.ceil() * height.ceil() > MAX_PIXELS
        {
            bail!("Page exceeds the safe rendering size")
        }
        let mut pixmap = page.to_pixmap(
            &Matrix::new_scale(scale, scale),
            &Colorspace::device_rgb(),
            false,
            true,
        )?;
        pixmap.set_resolution((scale * 72.).round() as i32, (scale * 72.).round() as i32);
        Ok(pixmap)
    }
    pub fn export_png(&self, index: usize, scale: f32) -> Result<Vec<u8>> {
        self.require(Operation::Copy)?;
        self.render_page(index, scale)
    }
    pub fn snapshot(&self) -> Result<Zeroizing<Vec<u8>>> {
        if let Some(bytes) = &self.exact_bytes {
            return Ok(Zeroizing::new(bytes.to_vec()));
        }
        let mut bytes = Zeroizing::new(Vec::new());
        let mut options = PdfWriteOptions::default();
        options
            .set_encryption(if self.encrypted {
                Encryption::Keep
            } else {
                Encryption::None
            })
            .set_compress(true)
            // Remove unreachable objects without renumbering live widget IDs
            // used by the editor between edits and undo/redo.
            .set_garbage_level(1);
        self.inner.write_to_with_options(&mut *bytes, options)?;
        if bytes.len() > MAX_DOCUMENT {
            bail!("Edited document exceeds the 512 MiB limit")
        }
        Ok(bytes)
    }
    fn replace_content(&mut self, restored: Self) {
        self.inner = restored.inner;
        self.password = restored.password;
        self.encrypted = restored.encrypted;
        self.owner_authenticated = restored.owner_authenticated;
        self.encryption_revision = restored.encryption_revision;
        self.signed = restored.signed;
        self.signature_uncertain = restored.signature_uncertain;
        self.exact_bytes = restored.exact_bytes;
    }
    pub fn edit<T>(
        &mut self,
        label: &str,
        operation: Operation,
        work: impl FnOnce(&mut PdfDocument) -> Result<T>,
    ) -> Result<T> {
        self.require(operation)?;
        if self.signed {
            bail!("This PDF contains a signature. Editing is read-only until signature-preserving changes are supported; Save As preserves the original bytes.")
        }
        let before = self.snapshot()?;
        let mut candidate = Self::from_bytes(&before, Some(&self.password))?;
        let result = work(&mut candidate.inner)?;
        candidate.exact_bytes = None;
        // Validate serialization/reopen before committing any change to the live model.
        let after = candidate.snapshot()?;
        let restored = Self::from_bytes(&after, Some(&self.password))?;
        self.commit_edit(label, before, restored);
        Ok(result)
    }
    /// Native document processors must pass the same permission, signature,
    /// serialization and history checks as edits performed directly by MuPDF.
    pub(crate) fn edit_output(
        &mut self,
        label: &str,
        operation: Operation,
        work: impl FnOnce(&Self) -> Result<Zeroizing<Vec<u8>>>,
    ) -> Result<()> {
        self.require(operation)?;
        if self.signed {
            bail!("This PDF contains a signature and is open read-only")
        }
        let before = self.snapshot()?;
        let bytes = work(self)?;
        let restored = Self::from_bytes(&bytes, Some(&self.password))?;
        if restored.encrypted != self.encrypted
            || restored.owner_authenticated != self.owner_authenticated
            || restored.encryption_revision != self.encryption_revision
            || restored.inner.permissions().bits() != self.inner.permissions().bits()
        {
            bail!(
                "Page processing changed the document's security settings; no changes were applied"
            )
        }
        self.commit_edit(label, before, restored);
        Ok(())
    }
    fn commit_edit(&mut self, label: &str, before: Zeroizing<Vec<u8>>, restored: Self) {
        let password = self.password.clone();
        self.replace_content(restored);
        self.undo.push(Snapshot {
            label: label.into(),
            bytes: before,
            password,
            revision: self.revision,
        });
        while self.undo.iter().map(|s| s.bytes.len()).sum::<usize>() > HISTORY_BUDGET
            && self.undo.len() > 1
        {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.revision = self.next_revision;
        self.next_revision += 1;
    }
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|s| s.label.as_str())
    }
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|s| s.label.as_str())
    }
    pub fn undo(&mut self) -> Result<()> {
        let Some(snapshot) = self.undo.last() else {
            return Ok(());
        };
        let current = self.snapshot()?;
        let restored = Self::from_bytes(&snapshot.bytes, Some(&snapshot.password))?;
        let password = self.password.clone();
        let snapshot = self.undo.pop().expect("history checked");
        self.replace_content(restored);
        self.redo.push(Snapshot {
            label: snapshot.label,
            bytes: current,
            password,
            revision: self.revision,
        });
        self.revision = snapshot.revision;
        Ok(())
    }
    pub fn redo(&mut self) -> Result<()> {
        let Some(snapshot) = self.redo.last() else {
            return Ok(());
        };
        let current = self.snapshot()?;
        let restored = Self::from_bytes(&snapshot.bytes, Some(&snapshot.password))?;
        let password = self.password.clone();
        let snapshot = self.redo.pop().expect("history checked");
        self.replace_content(restored);
        self.undo.push(Snapshot {
            label: snapshot.label,
            bytes: current,
            password,
            revision: self.revision,
        });
        self.revision = snapshot.revision;
        Ok(())
    }
    /// Authenticate a separate document, so a failed attempt cannot change the
    /// live document's role or invalidate its decrypted object cache.
    pub fn unlock_owner(&mut self, password: &str) -> Result<()> {
        if !self.encrypted {
            return Ok(());
        }
        let bytes = self.snapshot()?;
        let restored = Self::from_bytes(&bytes, Some(password))?;
        if !restored.owner_authenticated {
            bail!("Enter the permissions (owner) password, not the open password")
        }
        self.replace_content(restored);
        Ok(())
    }
    pub fn set_security(&mut self, settings: &crate::security::SecuritySettings) -> Result<()> {
        settings.validate()?;
        let mut options = PdfWriteOptions::default();
        options
            .set_encryption(settings.method.encryption())
            .set_user_password(&settings.open_password)
            .set_owner_password(settings.owner_password())
            .set_permissions(Permission::from_bits_truncate(settings.permissions.bits()));
        self.rewrite_security("Change security", options, settings.owner_password())
    }
    pub fn remove_security(&mut self) -> Result<()> {
        if !self.encrypted {
            return Ok(());
        }
        let mut options = PdfWriteOptions::default();
        options.set_encryption(Encryption::None);
        self.rewrite_security("Remove security", options, "")
    }
    fn rewrite_security(
        &mut self,
        label: &str,
        mut options: PdfWriteOptions,
        password: &str,
    ) -> Result<()> {
        self.require(Operation::ChangeSecurity)?;
        if self.signed {
            bail!("This PDF contains a signature and is open read-only")
        }
        let before = self.snapshot()?;
        let candidate = Self::from_bytes(&before, Some(&self.password))?;
        options.set_compress(true).set_garbage_level(1);
        let mut after = Zeroizing::new(Vec::new());
        candidate
            .inner
            .write_to_with_options(&mut *after, options)?;
        let restored = Self::from_bytes(&after, Some(password))?;
        if !restored.owner_authenticated || restored.page_count()? != self.page_count()? {
            bail!("Could not validate the changed security settings")
        }
        self.commit_edit(label, before, restored);
        Ok(())
    }
    pub fn add_blank_page(&mut self, width: f32, height: f32) -> Result<()> {
        if !width.is_finite()
            || !height.is_finite()
            || width <= 0.0
            || height <= 0.0
            || width > 14400.0
            || height > 14400.0
        {
            bail!("Invalid page dimensions")
        }
        self.edit("Insert blank page", Operation::Assemble, |doc| {
            doc.new_page((width, height))?;
            Ok(())
        })
    }
    pub fn delete_page(&mut self, index: usize) -> Result<()> {
        self.delete_pages(&[index])
    }
    pub fn rotate_page(&mut self, index: usize, degrees: i32) -> Result<()> {
        let index = self.check_page(index)?;
        if degrees % 90 != 0 {
            bail!("Page rotation must be a multiple of 90 degrees")
        }
        self.edit("Rotate page", Operation::Assemble, |doc| {
            let mut page = doc.load_pdf_page(index)?;
            page.set_rotation((page.rotation()? + degrees.rem_euclid(360)).rem_euclid(360))?;
            Ok(())
        })
    }
    pub fn duplicate_page(&mut self, index: usize) -> Result<()> {
        self.duplicate_pages(&[index])
    }
    pub fn add_text(&mut self, index: usize, x: f32, y: f32, size: f32, text: &str) -> Result<()> {
        let index = self.check_page(index)?;
        if text.len() > 256 * 1024
            || text.contains('\0')
            || !x.is_finite()
            || !y.is_finite()
            || !size.is_finite()
            || !(1.0..=500.0).contains(&size)
        {
            bail!("Invalid text or text dimensions")
        }
        // The base-14 font supports Latin text. Unicode font embedding is separate
        // migration work; never replace unsupported characters silently.
        if text.chars().any(|c| c as u32 > 255) {
            bail!("This text requires an embedded Unicode font, which is still being migrated")
        }
        if text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
        {
            bail!("The text contains unsupported control characters")
        }
        let text = text.replace('\t', "    ");
        let font = Font::new("Helvetica")?;
        for c in text.chars().filter(|c| !c.is_whitespace()) {
            if font.encode_character(c as i32)? == 0 {
                bail!("The selected font cannot display {c:?}")
            }
        }
        self.edit("Add text", Operation::Modify, |doc| {
            let mut page = doc.load_pdf_page(index)?;
            if page.rotation()? != 0 {
                bail!("Adding text to rotated pages is still being migrated; rotate the page back before inserting text")
            }
            let bounds = page.bounds()?;
            let top = y - font.ascender() * size;
            if x < 0.0 || top < 0.0 || x >= bounds.x1 - bounds.x0 || y > bounds.y1 - bounds.y0 {
                bail!("Text position is outside the page")
            }
            let mut shape = Shape::new(&mut page)?;
            let remaining = shape.insert_textbox(
                Rect::new(x, top, bounds.x1 - bounds.x0, bounds.y1 - bounds.y0),
                &text,
                &TextboxOptions {
                    fontsize: size,
                    ..Default::default()
                },
            )?;
            if remaining < 0.0 {
                bail!("The complete text does not fit on the page; choose a smaller size or a different position")
            }
            shape.commit(doc, true)?;
            Ok(())
        })
    }
    pub fn add_note(&mut self, index: usize, x: f32, y: f32, text: &str) -> Result<()> {
        let index = self.check_page(index)?;
        if !x.is_finite() || !y.is_finite() || text.len() > 256 * 1024 || text.contains('\0') {
            bail!("Invalid note position or contents")
        }
        self.edit("Add note", Operation::Annotate, |doc| {
            let mut page = doc.load_pdf_page(index)?;
            let bounds = page.bounds()?;
            if x < bounds.x0 || y < bounds.y0 || x + 24.0 > bounds.x1 || y + 24.0 > bounds.y1 {
                bail!("Note position is outside the page")
            }
            page.add_text_annotation(Rect::new(x, y, x + 24.0, y + 24.0), text)?
                .update()?;
            Ok(())
        })
    }
    /// Returns the number of marked quadrilaterals. Applying redactions is a
    /// separate operation so the user can review the marks first.
    pub fn mark_text(&mut self, needle: &str, redaction: bool) -> Result<usize> {
        if needle.trim().is_empty() || needle.len() > 4096 || needle.contains('\0') {
            bail!("Enter a nonempty search phrase of at most 4096 bytes")
        }
        self.edit(
            if redaction {
                "Mark for redaction"
            } else {
                "Highlight text"
            },
            Operation::Annotate,
            |doc| {
                let mut total = 0;
                for index in 0..doc.page_count()? {
                    let mut page = doc.load_pdf_page(index)?;
                    let quads: Vec<_> = page.search(needle, 10_001)?.iter().cloned().collect();
                    if quads.len() > 10_000 {
                        bail!("Too many matches; narrow the search phrase")
                    }
                    for quad in quads {
                        let mut annotation = if redaction {
                            page.add_redact_annotation(quad)?
                        } else {
                            page.add_highlight_annotation(quad)?
                        };
                        annotation.update()?;
                        total += 1;
                    }
                }
                if total == 0 {
                    bail!("Text was not found")
                }
                Ok(total)
            },
        )
    }
    pub fn pending_redactions(&self) -> Result<usize> {
        let mut total = 0;
        for index in 0..self.inner.page_count()? {
            for annotation in self.inner.load_pdf_page(index)?.annotations() {
                if annotation.r#type()? == PdfAnnotationType::Redact {
                    total += 1;
                }
            }
        }
        Ok(total)
    }
    pub fn clear_redactions(&mut self) -> Result<()> {
        self.edit("Remove redaction marks", Operation::Annotate, |doc| {
            for index in 0..doc.page_count()? {
                let mut page = doc.load_pdf_page(index)?;
                let annotations: Vec<_> = page.annotations().collect();
                for annotation in annotations {
                    if annotation.r#type()? == PdfAnnotationType::Redact {
                        page.delete_annotation(annotation)?;
                    }
                }
            }
            Ok(())
        })
    }
    pub fn apply_redactions(&mut self) -> Result<usize> {
        if self.pending_redactions()? == 0 {
            bail!("There are no redaction marks to apply")
        }
        self.edit("Apply redactions", Operation::Modify, |doc| {
            let mut changed = 0;
            for index in 0..doc.page_count()? {
                let mut page = doc.load_pdf_page(index)?;
                // MuPDF only removes Link and FreeText annotations. Form fields,
                // comments and stamps over a mark would stay visible above the
                // black box and keep their values, so remove them first.
                let areas = redaction_areas(&page)?;
                if !areas.is_empty() {
                    remove_covered_annotations(doc, &mut page, &areas)?;
                }
                if page.apply_redactions_with_options(PdfRedactOptions {
                    black_boxes: true,
                    ..PdfRedactOptions::pymupdf_default()
                })? {
                    changed += 1;
                }
            }
            // snapshot() performs a full rewrite and garbage collection: obsolete
            // content streams must not survive in the file being saved.
            Ok(changed)
        })
    }
    pub fn save(&mut self, path: &Path) -> Result<()> {
        let bytes = self.snapshot()?;
        atomic_write(path, &bytes)?;
        self.exact_bytes = Some(bytes);
        self.path = Some(path.to_owned());
        self.saved_revision = self.revision;
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum SignatureState {
    None,
    Signed,
    /// The field tree could not be inspected safely. Treat it as signed so the
    /// file still opens (read-only) with its original bytes preserved.
    Uncertain,
}

/// Check both visible widgets and invisible signature fields, with bounded
/// field-tree traversal. No certificate-validity claim is made.
fn contains_signature(doc: &PdfDocument) -> Result<SignatureState> {
    let root = doc
        .trailer()?
        .get_dict("Root")?
        .context("Missing PDF catalog")?;
    if let Some(perms) = root.get_dict("Perms")? {
        if perms
            .get_dict("DocMDP")?
            .is_some_and(|v| !v.is_null().unwrap_or(false))
        {
            return Ok(SignatureState::Signed);
        }
    }
    if let Some(form) = root.get_dict("AcroForm")? {
        if let Some(fields) = form.get_dict("Fields")? {
            let mut remaining = MAX_FIELD_ENTRIES;
            match signed_fields(&fields, false, 0, &mut remaining) {
                Ok(true) => return Ok(SignatureState::Signed),
                Ok(false) => {}
                Err(_) => return Ok(SignatureState::Uncertain),
            }
        }
    }
    for index in 0..doc.page_count()? {
        for widget in doc.load_pdf_page(index)?.widgets() {
            match widget.is_signed() {
                Ok(true) => return Ok(SignatureState::Signed),
                Ok(false) => {}
                Err(_) => return Ok(SignatureState::Uncertain),
            }
        }
    }
    Ok(SignatureState::None)
}
const MAX_FIELD_ENTRIES: usize = 200_000;
fn signed_fields(
    fields: &PdfObject,
    inherited_sig: bool,
    depth: usize,
    remaining: &mut usize,
) -> Result<bool> {
    if depth > 32 {
        bail!("Cannot safely inspect the PDF signature field tree")
    }
    // Repaired files can carry a non-array /Fields or /Kids (for example a
    // reference to a deleted object). There are no fields to inspect there.
    if !fields.is_array()? {
        return Ok(false);
    }
    for index in 0..fields.len()? {
        if *remaining == 0 {
            bail!("PDF field tree is too large to inspect safely")
        }
        *remaining -= 1;
        let Some(field) = fields.get_array(i32::try_from(index)?)? else {
            continue;
        };
        if !field.is_dict()? {
            continue;
        }
        let is_sig = match field.get_dict("FT")? {
            Some(v) => v.as_name()? == b"Sig",
            None => inherited_sig,
        };
        if is_sig
            && field
                .get_dict("V")?
                .is_some_and(|v| !v.is_null().unwrap_or(false))
        {
            return Ok(true);
        }
        if let Some(kids) = field.get_dict("Kids")? {
            if signed_fields(&kids, is_sig, depth + 1, remaining)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Opens `path` for reading only when it is a regular file. On Unix the open is
/// non-blocking, so a FIFO or device chosen by mistake cannot hang the caller.
pub fn open_regular_file(path: &Path) -> Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        bail!("Choose a regular file")
    }
    Ok(file)
}

/// Reads the process umask without changing it (Linux /proc), falling back to
/// the common 022.
#[cfg(unix)]
fn process_umask() -> u32 {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find_map(|line| line.strip_prefix("Umask:"))
                .and_then(|v| u32::from_str_radix(v.trim(), 8).ok())
        })
        .map(|mask| mask & 0o777)
        .unwrap_or(0o022)
}

fn rects_overlap(a: &Rect, b: &Rect) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

/// Page-space rectangles of every pending Redact annotation on the page.
fn redaction_areas(page: &mupdf::pdf::PdfPage) -> Result<Vec<Rect>> {
    let mut areas = Vec::new();
    for annotation in page.annotations() {
        if annotation.r#type()? != PdfAnnotationType::Redact {
            continue;
        }
        let quads = if annotation.has_quads()? {
            annotation.quad_points()?
        } else {
            vec![]
        };
        if quads.is_empty() {
            areas.push(annotation.rect()?);
        }
        for q in quads {
            let xs = [q.ul.x, q.ur.x, q.ll.x, q.lr.x];
            let ys = [q.ul.y, q.ur.y, q.ll.y, q.lr.y];
            areas.push(Rect::new(
                xs.iter().copied().fold(f32::INFINITY, f32::min),
                ys.iter().copied().fold(f32::INFINITY, f32::min),
                xs.iter().copied().fold(f32::NEG_INFINITY, f32::max),
                ys.iter().copied().fold(f32::NEG_INFINITY, f32::max),
            ));
        }
    }
    Ok(areas)
}

/// Deletes comments, stamps and form-field widgets that overlap a redaction
/// mark. Fields left without any widget are removed from the AcroForm tree so
/// their values do not survive in the saved file.
fn remove_covered_annotations(
    doc: &PdfDocument,
    page: &mut mupdf::pdf::PdfPage,
    areas: &[Rect],
) -> Result<()> {
    let covered = |rect: Rect| areas.iter().any(|area| rects_overlap(&rect, area));
    let annotations: Vec<_> = page.annotations().collect();
    for annotation in annotations {
        if annotation.r#type()? != PdfAnnotationType::Redact && covered(annotation.rect()?) {
            page.delete_annotation(annotation)?;
        }
    }
    let widgets: Vec<_> = page.widgets().collect();
    for widget in widgets {
        if !covered(widget.annotation().rect()?) {
            continue;
        }
        let parent = widget.annotation().object().get_dict("Parent")?;
        page.delete_widget(widget)?;
        prune_empty_fields(doc, parent)?;
    }
    Ok(())
}

/// Walks up from a field whose widget was deleted and removes every ancestor
/// whose /Kids became empty, so no orphaned /V value stays in the form tree.
fn prune_empty_fields(doc: &PdfDocument, mut field: Option<PdfObject>) -> Result<()> {
    for _ in 0..32 {
        let Some(current) = field.take() else {
            return Ok(());
        };
        let empty = match current.get_dict("Kids")? {
            Some(kids) => kids.is_array()? && kids.len()? == 0,
            None => false,
        };
        if !empty {
            return Ok(());
        }
        let number = current.as_indirect().unwrap_or(0);
        let grand = current.get_dict("Parent")?;
        let container = match &grand {
            Some(parent) => parent.get_dict("Kids")?,
            None => doc
                .trailer()?
                .get_dict("Root")?
                .and_then(|root| root.get_dict("AcroForm").ok().flatten())
                .and_then(|form| form.get_dict("Fields").ok().flatten()),
        };
        if let Some(mut array) = container.filter(|a| a.is_array().unwrap_or(false)) {
            for index in (0..array.len()?).rev() {
                let item = array.get_array(i32::try_from(index)?)?;
                if number != 0 && item.is_some_and(|i| i.as_indirect().unwrap_or(0) == number) {
                    array.array_delete(i32::try_from(index)?)?;
                }
            }
        }
        field = grand;
    }
    Ok(())
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let existing = match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.is_file() || meta.file_type().is_symlink() {
                bail!("The save destination must be a regular file")
            }
            Some(meta)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    // Preserve ordinary permission bits, without copying special set-id bits.
    // A new file gets the usual 0666 & !umask instead of the temp file's 0600.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = match existing {
            Some(meta) => meta.permissions().mode() & 0o777,
            None => 0o666 & !process_umask(),
        };
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = existing;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn encrypted(permissions: Permission) -> Vec<u8> {
        let mut pdf = PdfDocument::new();
        pdf.new_page((100.0, 100.0)).unwrap();
        let mut options = PdfWriteOptions::default();
        options
            .set_encryption(Encryption::Aes256)
            .set_owner_password("owner-fixture")
            .set_user_password("reader-fixture")
            .set_permissions(permissions);
        let mut bytes = Vec::new();
        pdf.write_to_with_options(&mut bytes, options).unwrap();
        bytes
    }
    #[test]
    fn page_edits_undo_redo_and_atomic_save() {
        let mut doc = Document::blank().unwrap();
        doc.add_blank_page(612.0, 792.0).unwrap();
        assert_eq!(doc.page_count().unwrap(), 2);
        doc.undo().unwrap();
        assert_eq!(doc.page_count().unwrap(), 1);
        assert!(!doc.is_modified());
        doc.redo().unwrap();
        assert_eq!(doc.page_count().unwrap(), 2);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("saved.pdf");
        doc.save(&path).unwrap();
        assert!(!doc.is_modified());
        doc.undo().unwrap();
        assert!(doc.is_modified());
        doc.redo().unwrap();
        assert!(!doc.is_modified());
        assert_eq!(
            Document::open(&path, None).unwrap().page_count().unwrap(),
            2
        );
    }
    #[test]
    fn failed_edit_preserves_bytes_and_history() {
        let mut doc = Document::blank().unwrap();
        let before = doc.snapshot().unwrap();
        let result: Result<()> = doc.edit("Failed fixture", Operation::Modify, |inner| {
            inner.new_page((100.0, 100.0))?;
            bail!("fixture failure")
        });
        assert!(result.is_err());
        assert_eq!(*doc.snapshot().unwrap(), *before);
        assert_eq!(doc.page_count().unwrap(), 1);
        assert!(doc.undo_label().is_none());
    }
    #[test]
    fn encrypted_permissions_survive_save() {
        let bytes = encrypted(Permission::PRINT);
        assert!(Document::from_bytes(&bytes, None).is_err());
        assert!(Document::from_bytes(&bytes, Some("wrong")).is_err());
        let mut reader = Document::from_bytes(&bytes, Some("reader-fixture")).unwrap();
        assert!(reader.encrypted());
        assert!(reader.allows(Operation::Print));
        assert!(!reader.allows(Operation::Modify));
        assert!(!reader.allows(Operation::Copy));
        assert!(!reader.allows(Operation::ChangeSecurity));
        assert!(reader.add_blank_page(100.0, 100.0).is_err());
        let saved = reader.snapshot().unwrap();
        assert_eq!(*saved, bytes);
        let owner = Document::from_bytes(&bytes, Some("owner-fixture")).unwrap();
        assert!(owner.allows(Operation::Modify));
        assert!(owner.allows(Operation::ChangeSecurity));
    }
    #[test]
    fn all_permissions_do_not_make_user_password_an_owner_password() {
        let bytes = encrypted(Permission::all());
        let reader = Document::from_bytes(&bytes, Some("reader-fixture")).unwrap();
        assert!(reader.allows(Operation::Modify));
        assert!(!reader.allows(Operation::ChangeSecurity));
    }
    #[test]
    fn annotate_permission_allows_fill_but_not_form_design() {
        let bytes = encrypted(Permission::ANNOTATE);
        let reader = Document::from_bytes(&bytes, Some("reader-fixture")).unwrap();
        assert!(reader.allows(Operation::FillForms));
        assert!(!reader.allows(Operation::EditForms));
    }
    #[test]
    fn signature_fields_preserve_original_bytes_and_reject_edits() {
        let pdf = Document::blank().unwrap();
        let inner = pdf.inner;
        let mut root = inner.trailer().unwrap().get_dict("Root").unwrap().unwrap();
        let mut field = inner.new_dict().unwrap();
        field
            .dict_put("FT", inner.new_name("Sig").unwrap())
            .unwrap();
        field.dict_put("V", inner.new_dict().unwrap()).unwrap();
        let mut fields = inner.new_array().unwrap();
        fields.array_push(field).unwrap();
        let mut form = inner.new_dict().unwrap();
        form.dict_put("Fields", fields).unwrap();
        root.dict_put("AcroForm", form).unwrap();
        let mut bytes = Vec::new();
        inner.write_to(&mut bytes).unwrap();
        let mut doc = Document::from_bytes(&bytes, None).unwrap();
        assert!(doc.has_signature());
        assert!(doc.add_blank_page(100.0, 100.0).is_err());
        let security = crate::security::SecuritySettings {
            method: crate::security::SecurityMethod::Aes256,
            open_password: Zeroizing::new("reader".into()),
            permissions_password: Zeroizing::new("owner".into()),
            permissions: Permission::PRINT,
        };
        assert!(doc.set_security(&security).is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preserved.pdf");
        doc.save(&path).unwrap();
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
    #[test]
    fn text_rotation_duplication_render_and_reopen() {
        let mut doc = Document::blank().unwrap();
        doc.add_text(0, 50.0, 70.0, 16.0, "Axentra Rust fixture")
            .unwrap();
        assert!(doc.text(0).unwrap().contains("Axentra Rust fixture"));
        doc.duplicate_page(0).unwrap();
        doc.rotate_page(1, 90).unwrap();
        let png = doc.render_page(1, 1.0).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let saved = doc.snapshot().unwrap();
        let reopened = Document::from_bytes(&saved, None).unwrap();
        assert!(reopened.text(1).unwrap().contains("Axentra Rust fixture"));
        assert_eq!(
            reopened.inner.load_pdf_page(1).unwrap().rotation().unwrap(),
            90
        );
        assert!(reopened.render_page(99, 1.0).is_err());
        assert!(reopened.render_page(0, f32::NAN).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn save_refuses_symlink_and_preserves_file_mode() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("actual.pdf");
        let mut doc = Document::blank().unwrap();
        doc.save(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        let link = dir.path().join("link.pdf");
        symlink(&path, &link).unwrap();
        assert!(doc.save(&link).is_err());
        doc.save(&path).unwrap();
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
    #[test]
    fn annotations_survive_save_and_redaction_removes_obsolete_streams() {
        let mut doc = Document::blank().unwrap();
        doc.add_text(0, 50.0, 80.0, 12.0, "Contact jane@example.com about Falcon")
            .unwrap();
        doc.add_note(0, 40.0, 150.0, "Review this document")
            .unwrap();
        assert!(doc.mark_text("Contact", false).unwrap() > 0);
        assert!(doc.mark_text("jane@example.com", true).unwrap() > 0);
        assert!(doc.pending_redactions().unwrap() > 0);
        assert_eq!(doc.apply_redactions().unwrap(), 1);
        assert_eq!(doc.pending_redactions().unwrap(), 0);
        let text = doc.text(0).unwrap();
        assert!(!text.contains("jane@example.com"));
        assert!(text.contains("Contact") && text.contains("Falcon"));
        let saved = doc.snapshot().unwrap();
        let reopened = Document::from_bytes(&saved, None).unwrap();
        // Inspect every decoded stream, not only page text/rendered black boxes.
        for xref in 1..reopened.inner.xref_len().unwrap() {
            // Garbage collection leaves free xref slots so live form field IDs
            // remain stable; inspect every surviving object.
            let Some(object) = reopened.inner.xref_object(xref as i32).unwrap() else {
                continue;
            };
            if object.is_stream().unwrap() {
                let stream = reopened.inner.xref_stream(xref as i32).unwrap();
                let encoded = String::from_utf8_lossy(&stream);
                assert!(
                    !encoded.contains("jane@example.com"),
                    "sensitive text survived in xref {xref}"
                );
                assert!(
                    !encoded
                        .to_ascii_lowercase()
                        .contains("6a616e65406578616d706c652e636f6d"),
                    "hex text survived"
                );
            }
        }
        assert!(reopened
            .inner
            .load_pdf_page(0)
            .unwrap()
            .annotations()
            .any(|a| a.contents().unwrap() == Some("Review this document")));
        doc.undo().unwrap();
        assert!(doc.text(0).unwrap().contains("jane@example.com"));
        doc.redo().unwrap();
        assert!(!doc.text(0).unwrap().contains("jane@example.com"));
    }
    #[test]
    fn redaction_removes_fields_and_comments_under_marks() -> Result<()> {
        use crate::forms::{FieldKind, NewField};
        use serde_json::Value;
        let mut doc = Document::blank()?;
        let email = doc.create_field(0, Rect::new(72., 100., 300., 125.), NewField::new(FieldKind::Text))?;
        doc.set_field_value(0, email, Value::String("jane@example.com".into()))?;
        let mut radio = NewField::new(FieldKind::Radio);
        radio.name = Some("SecretChoice".into());
        let first = doc.create_field(0, Rect::new(72., 140., 90., 158.), radio.clone())?;
        doc.create_field(0, Rect::new(120., 140., 138., 158.), radio)?;
        doc.set_field_value(0, first, Value::Bool(true))?;
        doc.add_note(0, 200., 135., "Secret comment")?;
        let keep = doc.create_field(0, Rect::new(72., 400., 300., 425.), NewField::new(FieldKind::Text))?;
        doc.set_field_value(0, keep, Value::String("keep me".into()))?;
        doc.add_note(0, 400., 600., "Unrelated comment")?;
        doc.edit("Mark fixture", Operation::Annotate, |pdf| {
            let mut page = pdf.load_pdf_page(0)?;
            page.add_redact_annotation(Rect::new(60., 90., 320., 170.))?.update()?;
            Ok(())
        })?;
        assert_eq!(doc.apply_redactions()?, 1);
        let saved = doc.snapshot()?;
        let reopened = Document::from_bytes(&saved, None)?;
        let fields = reopened.fields()?;
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].value, "keep me");
        let root = reopened.inner.trailer()?.get_dict("Root")?.unwrap();
        let tree = root.get_dict("AcroForm")?.unwrap().get_dict("Fields")?.unwrap();
        assert_eq!(tree.len()?, 1, "orphaned radio group left in the form tree");
        let notes: Vec<_> = reopened
            .inner
            .load_pdf_page(0)?
            .annotations()
            .map(|a| a.contents().unwrap().map(str::to_owned))
            .collect();
        assert_eq!(notes, vec![Some("Unrelated comment".to_owned())]);
        let raw = String::from_utf8_lossy(&saved);
        for secret in ["jane@example.com", "Secret comment", "SecretChoice"] {
            assert!(!raw.contains(secret), "{secret} survived in the file");
        }
        for xref in 1..reopened.inner.xref_len()? {
            if let Some(object) = reopened.inner.xref_object(xref as i32)? {
                if object.is_stream()? {
                    let stream = reopened.inner.xref_stream(xref as i32)?;
                    assert!(!String::from_utf8_lossy(&stream).contains("jane@example.com"));
                }
            }
        }
        doc.undo()?;
        assert_eq!(doc.fields()?.len(), 4);
        Ok(())
    }
    #[test]
    fn damaged_or_deep_field_trees_still_open() -> Result<()> {
        // A /Kids that is not an array: nothing to inspect, still editable.
        let pdf = Document::blank()?;
        let inner = pdf.inner;
        let mut root = inner.trailer()?.get_dict("Root")?.unwrap();
        let mut field = inner.new_dict()?;
        field.dict_put("T", PdfObject::new_string("Broken")?)?;
        field.dict_put("Kids", PdfObject::new_int(5)?)?;
        let mut fields = inner.new_array()?;
        fields.array_push(field)?;
        fields.array_push(PdfObject::new_null())?;
        let mut form = inner.new_dict()?;
        form.dict_put("Fields", fields)?;
        root.dict_put("AcroForm", form)?;
        let mut bytes = Vec::new();
        inner.write_to(&mut bytes)?;
        let mut doc = Document::from_bytes(&bytes, None)?;
        assert!(!doc.has_signature() && !doc.signature_uncertain());
        doc.add_blank_page(100., 100.)?;
        // A tree deeper than the inspection limit opens read-only instead of failing.
        let pdf = Document::blank()?;
        let inner = pdf.inner;
        let mut root = inner.trailer()?.get_dict("Root")?.unwrap();
        let mut node = inner.new_dict()?;
        node.dict_put("T", PdfObject::new_string("Leaf")?)?;
        for _ in 0..40 {
            let mut kids = inner.new_array()?;
            kids.array_push(node)?;
            let mut parent = inner.new_dict()?;
            parent.dict_put("Kids", kids)?;
            node = parent;
        }
        let mut fields = inner.new_array()?;
        fields.array_push(node)?;
        let mut form = inner.new_dict()?;
        form.dict_put("Fields", fields)?;
        root.dict_put("AcroForm", form)?;
        let mut bytes = Vec::new();
        inner.write_to(&mut bytes)?;
        let mut doc = Document::from_bytes(&bytes, None)?;
        assert!(doc.has_signature() && doc.signature_uncertain());
        assert!(doc.add_blank_page(100., 100.).is_err());
        let dir = tempfile::tempdir()?;
        doc.save(&dir.path().join("kept.pdf"))?;
        assert_eq!(fs::read(dir.path().join("kept.pdf"))?, bytes);
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn fifo_is_refused_and_new_files_follow_umask() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir()?;
        let fifo = dir.path().join("pipe.pdf");
        let name = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes())?;
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        // Must return at once instead of blocking for a writer.
        assert!(Document::open(&fifo, None).is_err());
        assert!(open_regular_file(dir.path()).is_err());
        let path = dir.path().join("new.pdf");
        Document::blank()?.save(&path)?;
        assert_eq!(
            fs::metadata(&path)?.permissions().mode() & 0o777,
            0o666 & !process_umask()
        );
        Ok(())
    }
    #[test]
    fn marking_does_not_grant_permission_to_remove_content() {
        let mut source = Document::blank().unwrap();
        source.add_text(0, 50.0, 80.0, 12.0, "Sensitive").unwrap();
        let mut options = PdfWriteOptions::default();
        options
            .set_encryption(Encryption::Aes256)
            .set_owner_password("owner")
            .set_user_password("reader")
            .set_permissions(Permission::ANNOTATE);
        let mut bytes = Vec::new();
        source
            .inner
            .write_to_with_options(&mut bytes, options)
            .unwrap();
        let mut reader = Document::from_bytes(&bytes, Some("reader")).unwrap();
        reader.mark_text("Sensitive", true).unwrap();
        assert!(reader.apply_redactions().is_err());
        assert!(reader.text(0).is_err());
        reader.clear_redactions().unwrap();
        assert_eq!(reader.pending_redactions().unwrap(), 0);
    }
    #[test]
    fn text_that_does_not_fit_leaves_original_and_history_untouched() {
        let mut doc = Document::blank().unwrap();
        let before = doc.snapshot().unwrap();
        assert!(doc
            .add_text(0, 580.0, 835.0, 20.0, &"Long text ".repeat(100))
            .is_err());
        assert_eq!(*doc.snapshot().unwrap(), *before);
        assert!(doc.undo_label().is_none());
        assert!(!doc.is_modified());
    }
}
