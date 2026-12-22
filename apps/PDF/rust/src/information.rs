//! Document properties and embedded attachments.
use crate::document::{Document, Operation};
use anyhow::{ensure, Context, Result};
use mupdf::{
    pdf::{EmbeddedFileOptions, PdfDocument, PdfObject},
    MetadataName,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    ops::Range,
    path::Path,
};
use zeroize::Zeroizing;

pub const SUMMARY_FIELDS: [(&str, &str); 6] = [
    ("Title", "Title"),
    ("Author", "Author"),
    ("Subject", "Subject"),
    ("Keywords", "Keywords"),
    ("Creator", "Creator"),
    ("Producer", "Producer"),
];
const MAX_ATTACHMENT: u64 = 64 * 1024 * 1024;

#[derive(Debug, Serialize)]
pub struct DocumentInfo {
    pub summary: BTreeMap<String, String>,
    pub format: String,
    pub encryption: String,
    pub created: String,
    pub modified: String,
    pub tagged: bool,
    pub fonts: Vec<FontInfo>,
}
#[derive(Debug, Serialize)]
pub struct FontInfo {
    pub name: String,
    pub kind: String,
    pub encoding: String,
    pub embedded: String,
}
#[derive(Debug, Serialize)]
pub struct Attachment {
    pub name: String,
    pub filename: String,
    pub description: String,
    pub size: usize,
}

fn text(object: Option<PdfObject>) -> Result<String> {
    Ok(match object {
        Some(o) if o.is_string()? => o.as_string()?,
        Some(o) if o.is_name()? => String::from_utf8_lossy(&o.as_name()?).into_owned(),
        _ => String::new(),
    })
}
/// What Document Properties did with the XMP metadata stream, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XmpSync {
    /// The file has no XMP metadata stream.
    Absent,
    /// The matching XMP properties were rewritten to the new values.
    Updated,
    /// The XMP could not be updated safely, so it was removed. Other viewers
    /// would otherwise keep showing (and the file keep holding) old values.
    Removed,
}

const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
const PDF_NS: &str = "http://ns.adobe.com/pdf/1.3/";
const XMP_NS: &str = "http://ns.adobe.com/xap/1.0/";

#[derive(Clone, Copy, PartialEq)]
enum XmpShape {
    Simple,
    Alt,
    Seq,
    Bag,
}
/// (namespace, preferred prefix, local name, shape, add when missing)
fn xmp_targets(key: &str) -> &'static [(&'static str, &'static str, &'static str, XmpShape, bool)] {
    match key {
        "Title" => &[(DC_NS, "dc", "title", XmpShape::Alt, true)],
        "Author" => &[(DC_NS, "dc", "creator", XmpShape::Seq, true)],
        "Subject" => &[(DC_NS, "dc", "description", XmpShape::Alt, true)],
        "Keywords" => &[
            (PDF_NS, "pdf", "Keywords", XmpShape::Simple, true),
            (DC_NS, "dc", "subject", XmpShape::Bag, false),
        ],
        "Creator" => &[(XMP_NS, "xmp", "CreatorTool", XmpShape::Simple, true)],
        "Producer" => &[(PDF_NS, "pdf", "Producer", XmpShape::Simple, true)],
        _ => &[],
    }
}
fn xml_text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
fn qname(prefix: &str, local: &str) -> String {
    if prefix.is_empty() {
        local.into()
    } else {
        format!("{prefix}:{local}")
    }
}
fn xmp_element(prefix: &str, local: &str, rdf: &str, shape: XmpShape, value: &str) -> String {
    let name = qname(prefix, local);
    let li = qname(rdf, "li");
    let inner = match shape {
        XmpShape::Simple => xml_text(value),
        XmpShape::Alt => format!(
            "<{alt}><{li} xml:lang=\"x-default\">{}</{li}></{alt}>",
            xml_text(value),
            alt = qname(rdf, "Alt")
        ),
        XmpShape::Seq => format!(
            "<{seq}><{li}>{}</{li}></{seq}>",
            xml_text(value),
            seq = qname(rdf, "Seq")
        ),
        XmpShape::Bag => {
            let items: String = value
                .split([',', ';'])
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(|v| format!("<{li}>{}</{li}>", xml_text(v)))
                .collect();
            format!("<{bag}>{items}</{bag}>", bag = qname(rdf, "Bag"))
        }
    };
    format!("<{name}>{inner}</{name}>")
}
/// Rewrites the XMP properties that mirror the /Info keys in `changes`.
/// Returns None when the packet cannot be edited safely.
fn update_xmp(xmp: &str, changes: &BTreeMap<String, String>) -> Option<String> {
    let doc = roxmltree::Document::parse(xmp).ok()?;
    let rdf = doc
        .descendants()
        .find(|n| n.has_tag_name((RDF_NS, "RDF")))?;
    let descriptions: Vec<_> = rdf
        .children()
        .filter(|n| n.has_tag_name((RDF_NS, "Description")))
        .collect();
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut additions: Vec<(&str, &str, String)> = Vec::new();
    for (key, value) in changes {
        for &(ns, prefix, local, shape, add) in xmp_targets(key) {
            let mut found = false;
            for description in &descriptions {
                for attribute in description.attributes() {
                    if attribute.namespace() == Some(ns) && attribute.name() == local {
                        found = true;
                        if shape != XmpShape::Simple {
                            return None;
                        }
                        if value.is_empty() {
                            edits.push((attribute.range(), String::new()));
                        } else {
                            edits.push((attribute.range_value(), xml_text(value)));
                        }
                    }
                }
                for child in description.children() {
                    if !child.has_tag_name((ns, local)) {
                        continue;
                    }
                    found = true;
                    if value.is_empty() {
                        edits.push((child.range(), String::new()));
                    } else {
                        let own = child.lookup_prefix(ns)?;
                        let rdf_prefix = child.lookup_prefix(RDF_NS)?;
                        edits.push((child.range(), xmp_element(own, local, rdf_prefix, shape, value)));
                    }
                }
            }
            if !found && add && !value.is_empty() {
                additions.push((ns, prefix, xmp_element(prefix, local, "rdf", shape, value)));
            }
        }
    }
    if !additions.is_empty() {
        let end = rdf.range().end;
        let close = xmp[..end].rfind("</")?;
        let mut namespaces = BTreeMap::new();
        let mut body = String::new();
        for (ns, prefix, element) in additions {
            namespaces.insert(prefix, ns);
            body.push_str(&element);
        }
        let declarations: String = namespaces
            .iter()
            .map(|(prefix, ns)| format!(" xmlns:{prefix}=\"{ns}\""))
            .collect();
        edits.push((
            close..close,
            format!("<rdf:Description rdf:about=\"\" xmlns:rdf=\"{RDF_NS}\"{declarations}>{body}</rdf:Description>"),
        ));
    }
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    let mut output = xmp.to_owned();
    let mut limit = usize::MAX;
    for (range, text) in edits {
        if range.end > limit || range.start > range.end {
            return None;
        }
        output.replace_range(range.clone(), &text);
        limit = range.start;
    }
    roxmltree::Document::parse(&output).ok()?;
    Some(output)
}
/// Keeps /Root/Metadata in step with the /Info edit: update it when possible,
/// otherwise remove it so stale names and titles do not stay in the file.
fn sync_xmp(pdf: &mut PdfDocument, changes: &BTreeMap<String, String>) -> Result<XmpSync> {
    let mut root = catalog(pdf)?;
    let Some(mut metadata) = root
        .get_dict("Metadata")?
        .filter(|m| !m.is_null().unwrap_or(true))
    else {
        return Ok(XmpSync::Absent);
    };
    let updated = if metadata.is_stream()? {
        metadata
            .read_stream()
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .and_then(|xmp| update_xmp(xmp.trim_start_matches('\u{feff}'), changes))
    } else {
        None
    };
    match updated {
        Some(xmp) => {
            metadata.write_stream_string(&xmp)?;
            Ok(XmpSync::Updated)
        }
        None => {
            root.dict_delete("Metadata")?;
            Ok(XmpSync::Removed)
        }
    }
}
fn catalog(pdf: &PdfDocument) -> Result<PdfObject> {
    pdf.trailer()?
        .get_dict("Root")?
        .context("PDF catalog missing")
}
fn named_files(pdf: &PdfDocument) -> Result<BTreeMap<String, PdfObject>> {
    fn walk(
        node: PdfObject,
        depth: usize,
        seen: &mut BTreeSet<i32>,
        out: &mut BTreeMap<String, PdfObject>,
    ) -> Result<()> {
        ensure!(
            depth <= 64 && out.len() <= 10_000,
            "Attachment tree exceeds its safe size"
        );
        if node.is_indirect()? {
            ensure!(seen.insert(node.as_indirect()?), "Cyclic attachment tree");
        }
        if let Some(names) = node.get_dict("Names")? {
            ensure!(
                names.is_array()? && names.len()? % 2 == 0 && names.len()? <= 20_000,
                "Invalid attachment names"
            );
            for index in (0..names.len()?).step_by(2) {
                let name = names
                    .get_array(index as i32)?
                    .context("Missing attachment name")?
                    .as_string()?;
                let file = names
                    .get_array(index as i32 + 1)?
                    .context("Missing attachment file")?;
                ensure!(
                    out.insert(name, file).is_none(),
                    "Duplicate attachment name"
                );
            }
        }
        if let Some(kids) = node.get_dict("Kids")? {
            ensure!(
                kids.is_array()? && kids.len()? <= 10_000,
                "Invalid attachment tree"
            );
            for kid in kids.array_iter()? {
                walk(kid?, depth + 1, seen, out)?;
            }
        }
        Ok(())
    }
    let mut output = BTreeMap::new();
    if let Some(names) = catalog(pdf)?.get_dict("Names")? {
        if let Some(files) = names.get_dict("EmbeddedFiles")? {
            walk(files, 0, &mut BTreeSet::new(), &mut output)?;
        }
    }
    Ok(output)
}
fn install_files(pdf: &mut PdfDocument, files: BTreeMap<String, PdfObject>) -> Result<()> {
    let mut root = catalog(pdf)?;
    if root.get_dict("Names")?.is_none() {
        root.dict_put("Names", pdf.new_dict()?)?;
    }
    let mut names = root.get_dict("Names")?.context("Names tree missing")?;
    let mut node = pdf.new_dict()?;
    let mut array = pdf.new_array()?;
    for (name, file) in files {
        array.array_push(PdfObject::new_string(&name)?)?;
        array.array_push(file)?;
    }
    node.dict_put("Names", array)?;
    names.dict_put("EmbeddedFiles", node)?;
    Ok(())
}
fn file_stream(file: &PdfObject) -> Result<PdfObject> {
    let embedded = file
        .get_dict("EF")?
        .context("Attachment contains no embedded data")?;
    embedded
        .get_dict("UF")?
        .or(embedded.get_dict("F")?)
        .context("Attachment data missing")
}
fn attachment(name: String, file: &PdfObject) -> Result<Attachment> {
    let filename = text(file.get_dict("UF")?.or(file.get_dict("F")?))?;
    let stream = file_stream(file)?;
    let size = stream
        .get_dict("Params")?
        .map(|p| p.get_dict("Size"))
        .transpose()?
        .flatten()
        .map(|s| s.as_int())
        .transpose()?
        .unwrap_or(0)
        .max(0) as usize;
    Ok(Attachment {
        filename: if filename.is_empty() {
            name.clone()
        } else {
            filename
        },
        name,
        description: text(file.get_dict("Desc")?)?,
        size,
    })
}
fn fonts_from_resources(
    resources: PdfObject,
    depth: usize,
    seen: &mut BTreeSet<i32>,
    fonts: &mut BTreeMap<(String, String), FontInfo>,
) -> Result<()> {
    ensure!(
        depth <= 32 && fonts.len() < 10_000,
        "Font resources exceed safe size"
    );
    if resources.is_indirect()? && !seen.insert(resources.as_indirect()?) {
        return Ok(());
    }
    if let Some(dictionary) = resources.get_dict("Font")? {
        for item in dictionary.dict_iter()? {
            let (_, font) = item?;
            let name = text(font.get_dict("BaseFont")?)?;
            let kind = text(font.get_dict("Subtype")?)?;
            let descendant = font
                .get_dict("DescendantFonts")?
                .map(|a| a.get_array(0))
                .transpose()?
                .flatten();
            let target = descendant.as_ref().unwrap_or(&font);
            let embedded = if let Some(descriptor) = target.get_dict("FontDescriptor")? {
                ["FontFile", "FontFile2", "FontFile3"]
                    .into_iter()
                    .map(|key| descriptor.get_dict(key).map(|o| o.is_some()))
                    .collect::<std::result::Result<Vec<_>, _>>()?
                    .into_iter()
                    .any(|b| b)
            } else {
                false
            };
            let subset = name.len() > 7
                && name.as_bytes()[6] == b'+'
                && name.as_bytes()[..6].iter().all(u8::is_ascii_uppercase);
            fonts
                .entry((name.clone(), kind.clone()))
                .or_insert(FontInfo {
                    name: if subset { name[7..].into() } else { name },
                    kind,
                    encoding: text(font.get_dict("Encoding")?)?,
                    embedded: if embedded {
                        if subset {
                            "Embedded subset"
                        } else {
                            "Embedded"
                        }
                    } else {
                        "No"
                    }
                    .into(),
                });
        }
    }
    if let Some(objects) = resources.get_dict("XObject")? {
        for item in objects.dict_iter()? {
            let (_, object) = item?;
            if let Some(resources) = object.get_dict("Resources")? {
                fonts_from_resources(resources, depth + 1, seen, fonts)?;
            }
        }
    }
    Ok(())
}
impl Document {
    pub fn information(&self) -> Result<DocumentInfo> {
        let mut fonts = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for page in 0..self.page_count()?.min(500) {
            let object = self.inner.load_pdf_page(page as i32)?.object();
            if let Some(resources) = object.get_dict_inheritable("Resources")? {
                fonts_from_resources(resources, 0, &mut seen, &mut fonts)?;
            }
        }
        let root = catalog(&self.inner)?;
        if let Some(form) = root.get_dict("AcroForm")? {
            if let Some(resources) = form.get_dict("DR")? {
                fonts_from_resources(resources, 0, &mut seen, &mut fonts)?;
            }
        }
        let info = self
            .inner
            .trailer()?
            .get_dict("Info")?
            .or(root.get_dict("Info")?);
        let mut summary = BTreeMap::new();
        for (key, _) in SUMMARY_FIELDS {
            summary.insert(
                key.into(),
                text(
                    info.as_ref()
                        .map(|i| i.get_dict(key))
                        .transpose()?
                        .flatten(),
                )?,
            );
        }
        Ok(DocumentInfo {
            summary,
            fonts: fonts.into_values().collect(),
            format: self
                .inner
                .metadata(MetadataName::Format)
                .unwrap_or_default(),
            encryption: self
                .inner
                .metadata(MetadataName::Encryption)
                .unwrap_or_default(),
            created: self
                .inner
                .metadata(MetadataName::CreationDate)
                .unwrap_or_default(),
            modified: self
                .inner
                .metadata(MetadataName::ModDate)
                .unwrap_or_default(),
            tagged: root
                .get_dict("MarkInfo")?
                .and_then(|m| m.get_dict("Marked").ok().flatten())
                .is_some_and(|v| v.as_bool().unwrap_or(false)),
        })
    }
    pub fn set_metadata(&mut self, changes: BTreeMap<String, String>) -> Result<XmpSync> {
        for (key, value) in &changes {
            ensure!(
                SUMMARY_FIELDS.iter().any(|(name, _)| *name == key),
                "Unsupported metadata field"
            );
            ensure!(
                value.len() <= 64 * 1024 && !value.contains('\0'),
                "Metadata text is too large or contains NUL"
            );
        }
        if changes.is_empty() {
            return Ok(XmpSync::Absent);
        }
        self.edit("Document properties", Operation::Modify, |pdf| {
            let mut info = match pdf.trailer()?.get_dict("Info")? {
                Some(info) => info,
                None => {
                    let existing = catalog(pdf)?.get_dict("Info")?.unwrap_or(pdf.new_dict()?);
                    let info = pdf.add_object(&existing)?;
                    // Allocating an object can create a new xref section and
                    // replace the trailer. Fetch the current trailer after it.
                    pdf.trailer()?.dict_put("Info", info.try_clone()?)?;
                    catalog(pdf)?.dict_delete("Info")?;
                    info
                }
            };
            for (key, value) in &changes {
                info.dict_put(key.as_str(), PdfObject::new_string(value)?)?;
            }
            sync_xmp(pdf, &changes)
        })
    }
    pub fn attachments(&self) -> Result<Vec<Attachment>> {
        named_files(&self.inner)?
            .into_iter()
            .map(|(name, file)| attachment(name, &file))
            .collect()
    }
    pub fn add_attachment(&mut self, path: &Path, description: &str) -> Result<String> {
        self.require(Operation::Modify)?;
        let file = crate::document::open_regular_file(path)?;
        let mut bytes = Zeroizing::new(Vec::new());
        file.take(MAX_ATTACHMENT + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_ATTACHMENT,
            "Attachment exceeds the 64 MiB limit"
        );
        let filename = path
            .file_name()
            .context("Attachment needs a filename")?
            .to_string_lossy()
            .into_owned();
        ensure!(
            !filename.contains('\0')
                && filename.len() <= 4096
                && description.len() <= 64 * 1024
                && !description.contains('\0'),
            "Invalid attachment name or description"
        );
        let mut name = filename.clone();
        let existing = named_files(&self.inner)?;
        ensure!(existing.len() < 10_000, "Too many attachments");
        let mut number = 2;
        while existing.contains_key(&name) {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let suffix = path
                .extension()
                .map(|s| format!(".{}", s.to_string_lossy()))
                .unwrap_or_default();
            name = format!("{stem} ({number}){suffix}");
            number += 1;
        }
        self.edit("Add attachment", Operation::Modify, |pdf| {
            // Normalize any existing name-tree children before the low-level
            // library's flat-array API is used, retaining every original file.
            install_files(pdf, named_files(pdf)?)?;
            let info = pdf.add_embedded_file(&name, &bytes, EmbeddedFileOptions::new(&filename))?;
            let mut object = pdf.new_indirect(info.xref, 0)?;
            object.dict_put(
                "Desc",
                PdfObject::new_string(if description.is_empty() {
                    &filename
                } else {
                    description
                })?,
            )?;
            // Name-tree entries are sorted; some readers rely on that order.
            install_files(pdf, named_files(pdf)?)?;
            Ok(())
        })?;
        Ok(name)
    }
    pub fn attachment_bytes(&self, name: &str) -> Result<Zeroizing<Vec<u8>>> {
        self.require(Operation::Copy)?;
        let mut files = named_files(&self.inner)?;
        let file = files.remove(name).context("Attachment no longer exists")?;
        let info = attachment(name.into(), &file)?;
        ensure!(
            info.size as u64 <= MAX_ATTACHMENT,
            "Attachment exceeds the 64 MiB limit"
        );
        let stream = file_stream(&file)?;
        let bytes = Zeroizing::new(stream.read_stream()?);
        ensure!(
            bytes.len() as u64 <= MAX_ATTACHMENT,
            "Attachment exceeds the 64 MiB limit"
        );
        Ok(bytes)
    }
    pub fn delete_attachment(&mut self, name: &str) -> Result<()> {
        self.edit("Delete attachment", Operation::Modify, |pdf| {
            let mut files = named_files(pdf)?;
            ensure!(files.remove(name).is_some(), "Attachment no longer exists");
            install_files(pdf, files)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mupdf::pdf::{Encryption, PdfWriteOptions, Permission};
    #[test]
    fn metadata_unicode_preserves_other_keys_save_undo_and_permissions() -> Result<()> {
        let mut doc = Document::blank()?;
        doc.add_text(0, 30., 50., 12., "Font fixture")?;
        doc.set_metadata(BTreeMap::from([
            ("Title".into(), "Résumé — 文書".into()),
            ("Author".into(), "Axentra".into()),
        ]))?;
        let info = doc.information()?;
        assert_eq!(info.summary["Title"], "Résumé — 文書");
        assert_eq!(doc.inner.metadata(MetadataName::Title)?, "Résumé — 文書");
        assert!(doc.inner.trailer()?.get_dict("Info")?.is_some());
        assert!(catalog(&doc.inner)?.get_dict("Info")?.is_none());
        assert!(info.fonts.iter().any(|f| f.name == "Helvetica"));
        doc.set_metadata(BTreeMap::from([("Title".into(), "Changed".into())]))?;
        doc.undo()?;
        assert_eq!(doc.information()?.summary["Title"], "Résumé — 文書");
        let directory = tempfile::tempdir()?;
        doc.save(&directory.path().join("properties.pdf"))?;
        let reopened = Document::open(&directory.path().join("properties.pdf"), None)?;
        assert_eq!(reopened.information()?.summary["Author"], "Axentra");
        assert_eq!(reopened.inner.metadata(MetadataName::Author)?, "Axentra");
        let mut settings = PdfWriteOptions::default();
        settings
            .set_encryption(Encryption::Aes256)
            .set_user_password("reader")
            .set_owner_password("owner")
            .set_permissions(Permission::PRINT);
        let mut bytes = vec![];
        doc.inner.write_to_with_options(&mut bytes, settings)?;
        let mut limited = Document::from_bytes(&bytes, Some("reader"))?;
        assert!(limited
            .set_metadata(BTreeMap::from([("Title".into(), "Forbidden".into())]))
            .is_err());
        Ok(())
    }
    fn with_xmp(xmp: &str) -> Result<Document> {
        let doc = Document::blank()?;
        let mut inner = doc.inner;
        let mut dict = inner.new_dict()?;
        dict.dict_put("Type", PdfObject::new_name("Metadata")?)?;
        dict.dict_put("Subtype", PdfObject::new_name("XML")?)?;
        let buffer = mupdf::Buffer::from_bytes(xmp.as_bytes())?;
        let stream = inner.add_stream(&buffer, Some(&dict), false)?;
        catalog(&inner)?.dict_put("Metadata", stream)?;
        let mut bytes = Vec::new();
        inner.write_to(&mut bytes)?;
        Document::from_bytes(&bytes, None)
    }
    fn xmp_of(doc: &Document) -> Option<String> {
        let metadata = catalog(&doc.inner).ok()?.get_dict("Metadata").ok()??;
        String::from_utf8(metadata.read_stream().ok()?).ok()
    }
    #[test]
    fn document_properties_update_or_remove_xmp() -> Result<()> {
        let packet = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:pdf="http://ns.adobe.com/pdf/1.3/" pdf:Producer="Old Producer">
<dc:title><rdf:Alt><rdf:li xml:lang="x-default">Old Title</rdf:li></rdf:Alt></dc:title>
<dc:creator><rdf:Seq><rdf:li>Jane Old-Author</rdf:li></rdf:Seq></dc:creator>
</rdf:Description></rdf:RDF></x:xmpmeta>
<?xpacket end="w"?>"#;
        let mut doc = with_xmp(packet)?;
        let outcome = doc.set_metadata(BTreeMap::from([
            ("Author".into(), String::new()),
            ("Title".into(), "New <Title> & more".into()),
            ("Producer".into(), "Axentra".into()),
            ("Subject".into(), "Added subject".into()),
        ]))?;
        assert_eq!(outcome, XmpSync::Updated);
        let saved = Document::from_bytes(&doc.snapshot()?, None)?;
        let xmp = xmp_of(&saved).expect("XMP kept");
        assert!(!xmp.contains("Jane Old-Author") && !xmp.contains("Old Title"));
        assert!(!xmp.contains("Old Producer"));
        let parsed = roxmltree::Document::parse(&xmp)?;
        let text_of = |ns: &str, local: &str| {
            parsed
                .descendants()
                .find(|n| n.has_tag_name((ns, local)))
                .map(|n| n.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect::<String>())
        };
        assert_eq!(text_of(DC_NS, "title").as_deref(), Some("New <Title> & more"));
        assert_eq!(text_of(DC_NS, "description").as_deref(), Some("Added subject"));
        assert!(text_of(DC_NS, "creator").is_none());
        assert!(parsed.descendants().any(|n| n
            .attribute((PDF_NS, "Producer"))
            .is_some_and(|v| v == "Axentra")));
        assert_eq!(saved.information()?.summary["Title"], "New <Title> & more");
        // A packet that cannot be parsed is removed rather than left stale.
        let mut broken = with_xmp("<x:xmpmeta><dc:creator>Jane Old-Author")?;
        assert_eq!(
            broken.set_metadata(BTreeMap::from([("Author".into(), String::new())]))?,
            XmpSync::Removed
        );
        assert!(xmp_of(&broken).is_none());
        assert!(!String::from_utf8_lossy(&broken.snapshot()?).contains("Jane Old-Author"));
        assert_eq!(
            Document::blank()?.set_metadata(BTreeMap::from([("Title".into(), "x".into())]))?,
            XmpSync::Absent
        );
        Ok(())
    }
    #[test]
    fn attachments_preserve_nested_tree_duplicate_names_binary_and_history() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("data.bin");
        let data = b"binary\0attachment\xff";
        std::fs::write(&path, data)?;
        let mut doc = Document::blank()?;
        assert_eq!(doc.add_attachment(&path, "Description")?, "data.bin");
        let files = named_files(&doc.inner)?;
        assert_eq!(files.len(), 1);
        doc.edit("Nested tree fixture", Operation::Modify, |pdf| {
            let mut root = catalog(pdf)?;
            let mut names = root.get_dict("Names")?.unwrap();
            let original = names.get_dict("EmbeddedFiles")?.unwrap();
            let mut kids = pdf.new_array()?;
            kids.array_push(original)?;
            let mut parent = pdf.new_dict()?;
            parent.dict_put("Kids", kids)?;
            names.dict_put("EmbeddedFiles", parent)?;
            root.dict_put("Names", names)?;
            Ok(())
        })?;
        assert_eq!(doc.attachments()?[0].description, "Description");
        assert_eq!(&**doc.attachment_bytes("data.bin")?, data);
        assert_eq!(doc.add_attachment(&path, "Other")?, "data (2).bin");
        assert_eq!(doc.attachments()?.len(), 2);
        doc.delete_attachment("data.bin")?;
        assert_eq!(doc.attachments()?.len(), 1);
        doc.undo()?;
        doc.save(&directory.path().join("attached.pdf"))?;
        let reopened = Document::open(&directory.path().join("attached.pdf"), None)?;
        assert_eq!(&**reopened.attachment_bytes("data.bin")?, data);
        assert_eq!(&**reopened.attachment_bytes("data (2).bin")?, data);
        let mut options = PdfWriteOptions::default();
        options
            .set_encryption(Encryption::Aes256)
            .set_user_password("reader")
            .set_owner_password("owner")
            .set_permissions(Permission::PRINT);
        let mut bytes = vec![];
        doc.inner.write_to_with_options(&mut bytes, options)?;
        let mut restricted = Document::from_bytes(&bytes, Some("reader"))?;
        assert!(restricted.attachment_bytes("data.bin").is_err());
        assert!(restricted.add_attachment(&path, "").is_err());
        assert!(restricted.delete_attachment("data.bin").is_err());
        assert_eq!(restricted.attachments()?.len(), 2);
        Ok(())
    }
}
