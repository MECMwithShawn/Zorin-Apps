//! Page organization. Rust owns permissions, selection, transactions and files.
//! QPDF is the native structural PDF engine: MuPDF's low-level graft_page omits
//! annotations and widgets, so it cannot implement the original copy behavior.
use crate::document::{atomic_write, Document, Operation};
use anyhow::{bail, Context, Result};
use mupdf::pdf::{Encryption, PdfDocument, PdfObject, PdfWriteOptions};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MAX_PAGES: usize = 100_000;
const MAX_DOCUMENT: u64 = 512 * 1024 * 1024;
struct Processor(Child);
impl Drop for Processor {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn parse_page_range(text: &str, count: usize) -> Result<Vec<usize>> {
    if count == 0 || count > MAX_PAGES {
        bail!("Invalid page count")
    }
    let text = text.trim().to_ascii_lowercase();
    match text.as_str() {
        "" | "all" => return Ok((0..count).collect()),
        "odd" => return Ok((0..count).step_by(2).collect()),
        "even" => return Ok((1..count).step_by(2).collect()),
        _ => {}
    }
    let number = |s: &str, default: usize| -> Result<usize> {
        Ok(match s.trim() {
            "" => default,
            "last" => count,
            n if n.bytes().all(|b| b.is_ascii_digit()) => n.parse()?,
            _ => bail!("Not a page number: {s}"),
        })
    };
    let mut pages = BTreeSet::new();
    for part in text.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (mut start, mut end) = if let Some((a, b)) = part.split_once('-') {
            (number(a, 1)?, number(b, count)?)
        } else {
            let n = number(part, 0)?;
            (n, n)
        };
        if start > end {
            std::mem::swap(&mut start, &mut end);
        }
        if start < 1 || end > count {
            bail!("Page range {part} is outside 1-{count}")
        }
        pages.extend(start - 1..end);
    }
    if pages.is_empty() {
        bail!("No pages selected")
    }
    Ok(pages.into_iter().collect())
}

pub fn format_page_range(pages: &[usize]) -> String {
    let pages: Vec<_> = pages
        .iter()
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut parts = Vec::new();
    let mut index = 0;
    while index < pages.len() {
        let start = pages[index];
        while index + 1 < pages.len() && pages[index + 1] == pages[index] + 1 {
            index += 1;
        }
        let end = pages[index];
        parts.push(if start == end {
            (start + 1).to_string()
        } else {
            format!("{}-{}", start + 1, end + 1)
        });
        index += 1;
    }
    parts.join(", ")
}
fn selection(doc: &Document, pages: &[usize]) -> Result<Vec<usize>> {
    if pages.is_empty() || pages.len() > MAX_PAGES {
        bail!("Select at least one page")
    }
    let unique: BTreeSet<_> = pages.iter().copied().collect();
    for page in &unique {
        doc.check_page(*page)?;
    }
    Ok(unique.into_iter().collect())
}

#[derive(Serialize)]
struct JobPage<'a> {
    file: &'a Path,
    password: &'a str,
    range: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Job<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    input_file: Option<&'a Path>,
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    empty: Option<&'a str>,
    output_file: &'a Path,
    pages: Vec<JobPage<'a>>,
}

fn source_snapshot(
    doc: &Document,
    used: &mut BTreeSet<String>,
    rename: bool,
) -> Result<Zeroizing<Vec<u8>>> {
    let snapshot = doc.snapshot()?;
    if !rename {
        used.extend(doc.fields()?.into_iter().map(|f| f.name));
        return Ok(snapshot);
    }
    let mut copy = PdfDocument::from_bytes(&snapshot)?;
    if copy.authenticate_result(doc.password())? == 0 {
        bail!("Could not authenticate copied document")
    }
    let fields = crate::forms::list_fields(&copy)?;
    let mut handled = BTreeSet::new();
    let mut changed = false;
    for field in fields {
        let mut named = copy.new_indirect(field.xref, 0)?;
        for depth in 0..64 {
            if named.get_dict("T")?.is_some() {
                break;
            }
            if depth == 63 {
                bail!("Invalid form field hierarchy")
            }
            named = named
                .get_dict("Parent")?
                .context("Form field has no name")?;
        }
        // Widgets in a shared field or radio group keep their shared name.
        if !handled.insert(named.as_indirect()?) {
            continue;
        }
        if used.insert(field.name.clone()) {
            continue;
        }
        let old = named
            .get_dict("T")?
            .context("Missing field name")?
            .as_string()?;
        let prefix = field.name.strip_suffix(&old).unwrap_or_default();
        let mut found = None;
        for number in 2..=MAX_PAGES {
            let name = format!("{old}_{number}");
            if used.insert(format!("{prefix}{name}")) {
                found = Some(name);
                break;
            }
        }
        named.dict_put(
            "T",
            PdfObject::new_string(&found.context("Too many colliding form names")?)?,
        )?;
        changed = true;
    }
    if !changed {
        return Ok(snapshot);
    }
    let mut options = PdfWriteOptions::default();
    options
        .set_encryption(if doc.encrypted() {
            Encryption::Keep
        } else {
            Encryption::None
        })
        .set_compress(true)
        .set_garbage_level(1);
    let mut bytes = Zeroizing::new(Vec::new());
    copy.write_to_with_options(&mut *bytes, options)?;
    Ok(bytes)
}

/// All inputs are authenticated snapshots, stored in a private temporary
/// directory. Passwords are in a 0600 job file, never process arguments.
fn assemble(
    inputs: &[&Document],
    groups: &[(usize, Vec<usize>)],
    primary: Option<usize>,
) -> Result<Zeroizing<Vec<u8>>> {
    let total: usize = groups.iter().map(|(_, p)| p.len()).sum();
    if total == 0 || total > MAX_PAGES {
        bail!("Invalid number of output pages")
    }
    let temporary = tempfile::Builder::new()
        .prefix("axentra-pdf-pages-")
        .tempdir()?;
    let mut paths = Vec::new();
    let mut used_names = BTreeSet::new();
    for (index, doc) in inputs.iter().enumerate() {
        let path = temporary.path().join(format!("source-{index}.pdf"));
        // atomic_write creates private files and refuses symlinks.
        atomic_write(&path, &source_snapshot(doc, &mut used_names, index != 0)?)?;
        paths.push(path);
    }
    let output = temporary.path().join("output.pdf");
    let pages = groups
        .iter()
        .filter(|(_, p)| !p.is_empty())
        .map(|(source, pages)| {
            let doc = inputs.get(*source).context("Invalid source document")?;
            for page in pages {
                doc.check_page(*page)?;
            }
            Ok(JobPage {
                file: paths[*source].as_path(),
                password: doc.password(),
                // Preserve order: format_page_range deliberately sorts selections.
                range: pages
                    .iter()
                    .map(|p| (p + 1).to_string())
                    .collect::<Vec<_>>()
                    .join(","),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let job = Job {
        input_file: primary.map(|i| paths[i].as_path()),
        password: primary.map(|i| inputs[i].password()),
        empty: primary.is_none().then_some(""),
        output_file: &output,
        pages,
    };
    let job_bytes = Zeroizing::new(serde_json::to_vec(&job)?);
    let job_path = temporary.path().join("job.json");
    atomic_write(&job_path, &job_bytes)?;
    let log_path = temporary.path().join("processor.log");
    let log = File::create(&log_path)?;
    let executable = if cfg!(windows) { "qpdf.exe" } else { "qpdf" };
    let mut child = Processor(
        Command::new(executable)
            .arg(format!("--job-json-file={}", job_path.display()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .context("The native QPDF page engine is missing. Install the qpdf package.")?,
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.0.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            bail!("Page processing timed out; the document is unchanged")
        }
        if fs::metadata(&output).is_ok_and(|m| m.len() > MAX_DOCUMENT)
            || fs::metadata(&log_path).is_ok_and(|m| m.len() > 8 * 1024 * 1024)
        {
            bail!("Page processing exceeded its output limit; the document is unchanged")
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    if !status.success() {
        // Warnings are also rejected: do not commit silently repaired/dropped
        // objects. Do not expose processor logs that may contain passwords.
        bail!("Page processing reported an error or damaged PDF data; the document is unchanged")
    }
    let mut bytes = Zeroizing::new(Vec::new());
    File::open(&output)?
        .take(MAX_DOCUMENT + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_DOCUMENT {
        bail!("Result exceeds the 512 MiB editing limit")
    }
    Ok(bytes)
}

impl Document {
    pub fn insert_blank_pages(
        &mut self,
        at: usize,
        count: usize,
        width: f32,
        height: f32,
    ) -> Result<()> {
        if at > self.page_count()?
            || count == 0
            || count > 999
            || self.page_count()?.saturating_add(count) > MAX_PAGES
            || !width.is_finite()
            || !height.is_finite()
            || !(1.0..=14400.0).contains(&width)
            || !(1.0..=14400.0).contains(&height)
        {
            bail!("Invalid page size, count or insertion position")
        }
        self.edit("Insert blank pages", Operation::Assemble, |doc| {
            for offset in 0..count {
                doc.new_page_at((at + offset) as i32, (width, height))?;
            }
            Ok(())
        })
    }
    pub fn rotate_pages(&mut self, pages: &[usize], degrees: i32) -> Result<()> {
        let pages = selection(self, pages)?;
        if degrees % 90 != 0 {
            bail!("Rotation must be a multiple of 90 degrees")
        }
        self.edit("Rotate pages", Operation::Assemble, |doc| {
            for index in pages {
                let mut page = doc.load_pdf_page(index as i32)?;
                page.set_rotation((page.rotation()? + degrees.rem_euclid(360)).rem_euclid(360))?;
            }
            Ok(())
        })
    }
    pub fn delete_pages(&mut self, pages: &[usize]) -> Result<()> {
        let pages = selection(self, pages)?;
        if pages.len() >= self.page_count()? {
            bail!("A document must keep at least one page")
        }
        let order: Vec<_> = (0..self.page_count()?)
            .filter(|p| !pages.contains(p))
            .collect();
        self.edit_output("Delete pages", Operation::Assemble, |doc| {
            assemble(&[doc], &[(0, order)], Some(0))
        })
    }
    pub fn move_pages(&mut self, pages: &[usize], to: usize) -> Result<Vec<usize>> {
        let moving = selection(self, pages)?;
        let count = self.page_count()?;
        if to > count {
            bail!("Invalid destination page")
        }
        let at = to.saturating_sub(moving.iter().filter(|p| **p < to).count());
        let mut order: Vec<_> = (0..count).filter(|p| !moving.contains(p)).collect();
        order.splice(at..at, moving.iter().copied());
        if order != (0..count).collect::<Vec<_>>() {
            // Moving page objects keeps their identity, links and field groups.
            self.edit("Move pages", Operation::Assemble, |doc| {
                let mut current: Vec<_> = (0..count).collect();
                for (target, original) in order.iter().enumerate() {
                    let source = current
                        .iter()
                        .position(|p| p == original)
                        .context("Missing page")?;
                    if source != target {
                        doc.move_page(source, target)?;
                        let page = current.remove(source);
                        current.insert(target, page);
                    }
                }
                Ok(())
            })?;
        }
        Ok((at..at + moving.len()).collect())
    }
    pub fn duplicate_pages(&mut self, pages: &[usize]) -> Result<()> {
        let selected = selection(self, pages)?;
        let mut groups = Vec::new();
        for page in 0..self.page_count()? {
            groups.push((0, vec![page]));
            if selected.contains(&page) {
                groups.push((1, vec![page]));
            }
        }
        // Separate source identity makes copied widgets independent, including
        // their appearances and values. source_snapshot disambiguates names.
        self.edit_output("Duplicate pages", Operation::Assemble, |doc| {
            assemble(&[doc, doc], &groups, Some(0))
        })
    }
    pub fn insert_pages(&mut self, source: &Document, pages: &[usize], at: usize) -> Result<()> {
        source.require(Operation::Copy)?;
        let pages = selection(source, pages)?;
        if at > self.page_count()? {
            bail!("Invalid insertion position")
        }
        let groups = vec![
            (0, (0..at).collect()),
            (1, pages),
            (0, (at..self.page_count()?).collect()),
        ];
        self.edit_output("Insert pages", Operation::Assemble, |doc| {
            assemble(&[doc, source], &groups, Some(0))
        })
    }
    pub fn extract_pages(&self, pages: &[usize]) -> Result<Document> {
        self.require(Operation::Copy)?;
        let pages = selection(self, pages)?;
        let bytes = assemble(&[self], &[(0, pages)], None)?;
        let mut result = Self::from_bytes(&bytes, None)?;
        result.mark_generated();
        Ok(result)
    }
    pub fn merge_documents(sources: &[&Document]) -> Result<Document> {
        if sources.is_empty() {
            bail!("Select at least one document")
        }
        let mut groups = Vec::new();
        for (index, doc) in sources.iter().enumerate() {
            doc.require(Operation::Copy)?;
            groups.push((index, (0..doc.page_count()?).collect()));
        }
        let bytes = assemble(sources, &groups, None)?;
        let mut result = Self::from_bytes(&bytes, None)?;
        result.mark_generated();
        Ok(result)
    }
    pub fn split_pages(&self, every: usize, directory: &Path, stem: &str) -> Result<Vec<PathBuf>> {
        self.require(Operation::Copy)?;
        if every == 0
            || stem.is_empty()
            || stem == "."
            || stem == ".."
            || stem.contains(['/', '\\', '\0'])
        {
            bail!("Invalid split settings")
        }
        let count = self.page_count()?;
        let output: Vec<_> = (0..count.div_ceil(every))
            .map(|part| directory.join(format!("{stem}_part{:03}.pdf", part + 1)))
            .collect();
        // Stage all results before publishing any. Never overwrite an existing
        // split file, including broken symlinks or a race with another writer.
        fs::create_dir_all(directory)?;
        if output.iter().any(|p| fs::symlink_metadata(p).is_ok()) {
            bail!("A split output already exists; choose a different folder or name")
        }
        let mut staged = Vec::new();
        for start in (0..count).step_by(every) {
            let part =
                self.extract_pages(&(start..(start + every).min(count)).collect::<Vec<_>>())?;
            let mut file = tempfile::NamedTempFile::new_in(directory)?;
            file.write_all(&part.snapshot()?)?;
            file.as_file().sync_all()?;
            staged.push(file);
        }
        for (file, path) in staged.into_iter().zip(&output) {
            file.persist_noclobber(path)
                .map_err(|e| e.error)
                .with_context(|| {
                    format!(
                        "Could not save {}. Earlier parts may already be saved.",
                        path.display()
                    )
                })?;
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forms::{FieldKind, NewField};
    use mupdf::{
        pdf::{Encryption, PdfWriteOptions, Permission},
        Rect,
    };
    use serde_json::json;

    fn sample() -> Result<Document> {
        let mut doc = Document::blank()?;
        doc.add_text(0, 40., 70., 12., "Page 1")?;
        doc.add_blank_page(595., 842.)?;
        doc.add_text(1, 40., 70., 12., "Page 2")?;
        doc.add_blank_page(595., 842.)?;
        doc.add_text(2, 40., 70., 12., "Page 3")?;
        Ok(doc)
    }
    #[test]
    fn ranges_match_original_page_selection() -> Result<()> {
        assert_eq!(parse_page_range("1-3, 5", 10)?, vec![0, 1, 2, 4]);
        assert_eq!(parse_page_range("8-", 10)?, vec![7, 8, 9]);
        assert_eq!(parse_page_range("-2", 10)?, vec![0, 1]);
        assert_eq!(parse_page_range("odd", 5)?, vec![0, 2, 4]);
        assert_eq!(parse_page_range("even", 5)?, vec![1, 3]);
        assert_eq!(parse_page_range("last, 3-1", 4)?, vec![0, 1, 2, 3]);
        for value in [
            "0",
            "2-9",
            "2--3",
            "0-0",
            ",",
            "nan",
            "99999999999999999999999",
        ] {
            assert!(parse_page_range(value, 3).is_err(), "{value}");
        }
        assert_eq!(format_page_range(&[7, 0, 1, 2, 4, 6, 7]), "1-3, 5, 7-8");
        Ok(())
    }
    #[test]
    fn organize_merge_extract_split_save_and_undo() -> Result<()> {
        let mut doc = sample()?;
        doc.delete_pages(&[1])?;
        assert_eq!(doc.page_count()?, 2);
        assert!(doc.delete_pages(&[0, 1]).is_err());
        let source = sample()?;
        doc.insert_pages(&source, &[0, 1], 1)?;
        assert_eq!(doc.page_count()?, 4);
        assert!(doc.text(1)?.contains("Page 1"));
        doc.insert_blank_pages(4, 1, 612., 792.)?;
        assert_eq!(doc.move_pages(&[0], 3)?, vec![2]);
        assert!(doc.text(2)?.contains("Page 1"));
        doc.duplicate_pages(&[2, 4])?;
        assert_eq!(doc.page_count()?, 7);
        doc.undo()?;
        assert_eq!(doc.page_count()?, 5);
        doc.redo()?;
        let extracted = doc.extract_pages(&[0, 2])?;
        assert_eq!(extracted.page_count()?, 2);
        let merged = Document::merge_documents(&[&extracted, &source])?;
        assert_eq!(merged.page_count()?, 5);
        let directory = tempfile::tempdir()?;
        let files = merged.split_pages(2, directory.path(), "pages")?;
        assert_eq!(files.len(), 3);
        assert_eq!(Document::open(&files[2], None)?.page_count()?, 1);
        let before = fs::read(&files[0])?;
        assert!(merged.split_pages(1, directory.path(), "pages").is_err());
        assert_eq!(fs::read(&files[0])?, before);
        assert!(merged
            .split_pages(1, directory.path(), "../escape")
            .is_err());
        Ok(())
    }
    #[test]
    fn copying_keeps_comments_and_independent_fields() -> Result<()> {
        let mut doc = Document::blank()?;
        doc.add_note(0, 30., 30., "Retain this comment")?;
        let field = doc.create_field(
            0,
            Rect::new(50., 80., 230., 110.),
            NewField::new(FieldKind::Text),
        )?;
        doc.set_field_value(0, field, json!("original value"))?;
        doc.duplicate_page(0)?;
        let fields = doc.fields()?;
        assert_eq!(fields.len(), 2);
        assert_ne!(fields[0].xref, fields[1].xref);
        assert_ne!(fields[0].name, fields[1].name);
        doc.set_field_value(1, fields[1].xref, json!("copy value"))?;
        assert_eq!(doc.fields()?[0].value, "original value");
        let extracted = doc.extract_pages(&[1])?;
        assert_eq!(extracted.fields()?.len(), 1);
        assert_eq!(extracted.fields()?[0].value, "copy value");
        let notes = extracted
            .inner
            .load_pdf_page(0)?
            .annotations()
            .map(|a| a.contents().map(|s| s.unwrap_or_default().to_owned()))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        assert!(notes.iter().any(|s| s == "Retain this comment"));
        let merged = Document::merge_documents(&[&extracted, &doc])?;
        assert_eq!(merged.fields()?.len(), 3);
        doc.move_pages(&[1], 0)?;
        assert_eq!(doc.fields()?[0].value, "copy value");
        doc.delete_pages(&[1])?;
        assert_eq!(doc.fields()?.len(), 1);
        Ok(())
    }
    #[test]
    fn assembly_preserves_security_and_refuses_copy_restrictions() -> Result<()> {
        let source = sample()?;
        let mut settings = PdfWriteOptions::default();
        settings
            .set_encryption(Encryption::Aes256)
            .set_permissions(Permission::ASSEMBLE | Permission::PRINT);
        settings.set_user_password("reader");
        settings.set_owner_password("owner");
        let mut encrypted = Vec::new();
        source
            .inner
            .write_to_with_options(&mut encrypted, settings)?;
        let mut restricted = Document::from_bytes(&encrypted, Some("reader"))?;
        let before = restricted.snapshot()?;
        assert!(restricted.extract_pages(&[0]).is_err());
        assert!(Document::merge_documents(&[&restricted]).is_err());
        let mut target = Document::blank()?;
        assert!(target.insert_pages(&restricted, &[0], 0).is_err());
        assert_eq!(*restricted.snapshot()?, *before);
        restricted.duplicate_page(0)?;
        restricted.delete_pages(&[2])?;
        let after = restricted.snapshot()?;
        assert!(Document::from_bytes(&after, None).is_err());
        let owner = Document::from_bytes(&after, Some("owner"))?;
        assert_eq!(owner.page_count()?, 3);
        assert!(owner.text(0)?.contains("Page 1"));
        assert!(!restricted.allows(Operation::Copy));
        restricted.undo()?;
        assert_eq!(restricted.page_count()?, 4);
        Ok(())
    }
}
