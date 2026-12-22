//! Open Packaging Conventions: the zip container, `[Content_Types].xml`,
//! relationships and part-name arithmetic.

use std::collections::HashMap;
use std::io::{Cursor, Read, Write};

use aw_model::Relationship;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

use crate::DocxError;
use crate::dom;
use crate::ns::{self, NsId};
use crate::xml::{self, X};

const MIB: u64 = 1024 * 1024;

/// Zip-bomb guards for opening a package. Each limit is checked against the bytes
/// actually inflated (reading stops one byte past what an entry may hold), never only
/// against the sizes the zip headers declare.
///
/// XML and media have separate budgets. XML is parsed into a tree, so XML parts keep
/// tight caps and the compression-ratio check. Media is kept as bytes and never parsed
/// here, so it may compress any amount (a mostly white BMP deflates far past 200:1, and
/// the writer deflates BMP, TIFF and EMF) and its total matches the 512 MB file the app
/// opens (`MAX_OPEN_BYTES`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct ZipLimits {
    /// Most entries the archive may list.
    pub entries: usize,
    /// Largest XML part (and any other part that is not media).
    pub xml_part: u64,
    /// Largest media part: pictures, sound, video, fonts and embedded files.
    pub media_part: u64,
    /// Largest total of the XML (non-media) parts.
    pub xml_total: u64,
    /// Largest total of the media parts.
    pub media_total: u64,
    /// XML parts up to this size may have any compression ratio; larger ones must not
    /// inflate to more than `max_ratio` times their compressed size. Media is exempt.
    pub ratio_allowance: u64,
    pub max_ratio: u64,
}

pub(crate) const LIMITS: ZipLimits = ZipLimits {
    entries: 10_000,
    xml_part: 64 * MIB,
    media_part: 256 * MIB,
    xml_total: 256 * MIB,
    media_total: 512 * MIB,
    ratio_allowance: MIB,
    max_ratio: 200,
};

/// Parts named as media rather than XML (by extension). They get the media limits
/// unless the package types or links them as XML (see [`held_as_xml`]).
fn is_media(name: &str) -> bool {
    ns::is_precompressed(name)
        || matches!(
            extension(name).as_str(),
            "bmp"
                | "dib"
                | "tif"
                | "tiff"
                | "emf"
                | "wmf"
                | "emz"
                | "wmz"
                | "svg"
                | "ico"
                | "jfif"
                | "jxr"
                | "hdp"
                | "wav"
                | "wma"
                | "avi"
                | "mov"
                | "mpg"
                | "mpeg"
                | "wmv"
                | "m4v"
                | "ttf"
                | "otf"
                | "fntdata"
                | "bin"
                | "pdf"
                | "xls"
                | "xlsx"
                | "xlsm"
                | "xlsb"
                | "doc"
                | "docx"
                | "docm"
                | "ppt"
                | "pptx"
                | "pptm"
                | "vsdx"
        )
}

/// The OLE compound-file signature used by encrypted OOXML (and legacy .doc).
pub(crate) const CFB_SIGNATURE: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// All entries of the zip, in archive order, with case-insensitive lookup.
pub(crate) struct PartMap {
    entries: Vec<(String, Vec<u8>)>,
    index: HashMap<String, usize>,
    /// Per entry: its compressed size and whether it was let in as media.
    meta: Vec<EntryMeta>,
    lim: ZipLimits,
}

#[derive(Clone, Copy, Debug)]
struct EntryMeta {
    packed: u64,
    media: bool,
}

impl PartMap {
    /// Bytes of a part (name without leading slash, case-insensitive).
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.index_of(name).map(|i| self.entries[i].1.as_slice())
    }

    /// Bytes of a part about to be parsed as XML. A part let in under the media limits
    /// must meet the XML limits too, whatever it is called.
    pub fn xml(&self, name: &str) -> Result<Option<&[u8]>, DocxError> {
        let Some(i) = self.index_of(name) else {
            return Ok(None);
        };
        let (n, data) = &self.entries[i];
        if self.meta[i].media {
            check_xml_part(n, data.len() as u64, self.meta[i].packed, &self.lim)?;
        }
        Ok(Some(data))
    }

    /// The entries a name may refer to: as written, and percent-decoded.
    fn matches(&self, name: &str) -> impl Iterator<Item = usize> {
        let key = name.trim_start_matches('/').to_ascii_lowercase();
        let decoded = percent_decode(&key);
        let raw = self.index.get(&key).copied();
        let dec = if decoded == key {
            None
        } else {
            self.index.get(&decoded).copied()
        };
        raw.into_iter().chain(dec)
    }

    /// The name as stored in the archive.
    pub fn actual_name(&self, name: &str) -> Option<&str> {
        self.index_of(name).map(|i| self.entries[i].0.as_str())
    }

    fn index_of(&self, name: &str) -> Option<usize> {
        let key = name.trim_start_matches('/').to_ascii_lowercase();
        if let Some(i) = self.index.get(&key) {
            return Some(*i);
        }
        let decoded = percent_decode(&key);
        if decoded != key {
            self.index.get(&decoded).copied()
        } else {
            None
        }
    }

    /// All entry names in archive order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(n, _)| n.as_str())
    }
}

fn zip_err(e: zip::result::ZipError) -> DocxError {
    DocxError::NotDocx(format!("damaged or unsupported zip archive: {e}"))
}

/// Classify a non-zip input: encrypted OOXML (or legacy binary .doc) lives in an OLE
/// compound file.
pub(crate) fn sniff(bytes: &[u8]) -> Result<(), DocxError> {
    if bytes.starts_with(&CFB_SIGNATURE) || bytes.starts_with(&CFB_SIGNATURE[..4]) {
        let utf16 =
            |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect() };
        let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
        if has(&utf16("WordDocument")) && !has(&utf16("EncryptedPackage")) {
            return Err(DocxError::NotDocx(
                "this is a Word 97-2003 document (.doc), not a .docx".into(),
            ));
        }
        return Err(DocxError::Encrypted);
    }
    if bytes.len() < 4 || !(bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")) {
        return Err(DocxError::NotDocx("not a zip package".into()));
    }
    Ok(())
}

/// Read every entry into memory with size and ratio guards. Never extracts to disk.
pub(crate) fn read_zip(bytes: &[u8]) -> Result<PartMap, DocxError> {
    read_zip_limited(bytes, &LIMITS)
}

fn read_zip_limited(bytes: &[u8], lim: &ZipLimits) -> Result<PartMap, DocxError> {
    let mut ar = ZipArchive::new(Cursor::new(bytes)).map_err(zip_err)?;
    if ar.len() > lim.entries {
        return Err(DocxError::TooLarge(format!(
            "the package lists {} parts; at most {} are allowed",
            ar.len(),
            lim.entries
        )));
    }
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut index = HashMap::new();
    let mut meta = Vec::new();
    let (mut xml_total, mut media_total) = (0u64, 0u64);
    for i in 0..ar.len() {
        if ar.by_index_raw(i).map(|f| f.encrypted()).unwrap_or(false) {
            return Err(DocxError::Encrypted);
        }
        let mut f = ar.by_index(i).map_err(zip_err)?;
        if f.is_dir() {
            continue;
        }
        if f.encrypted() {
            return Err(DocxError::Encrypted);
        }
        let name = f.name().map_err(zip_err)?.replace('\\', "/");
        let name = name.trim_start_matches('/').to_owned();
        let size = f.size();
        let csize = f.compressed_size();
        let media = is_media(&name);
        if !media {
            check_xml_part(&name, size, csize, lim)?;
            check_total(false, xml_total, size, lim)?;
        } else if size > lim.media_part {
            return Err(part_too_large(&name, size, lim.media_part));
        } else {
            check_total(true, media_total, size, lim)?;
        }
        // `size` is now within every limit. Inflate at most one byte past it, so an
        // entry whose data holds more than its header says stops there.
        let mut buf = Vec::with_capacity(size.min(lim.xml_part) as usize);
        (&mut f)
            .take(size.saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|e| DocxError::NotDocx(format!("damaged zip entry {name}: {e}")))?;
        if buf.len() as u64 > size {
            return Err(DocxError::TooLarge(format!(
                "{name} is larger than its header says"
            )));
        }
        if media {
            media_total += buf.len() as u64;
        } else {
            xml_total += buf.len() as u64;
        }
        let key = name.to_ascii_lowercase();
        if index.contains_key(&key) {
            continue;
        }
        index.insert(key, entries.len());
        entries.push((name, buf));
        meta.push(EntryMeta {
            packed: csize,
            media,
        });
    }
    let mut parts = PartMap {
        entries,
        index,
        meta,
        lim: *lim,
    };
    // A media name does not exempt a part the package types or links as XML.
    for i in held_as_xml(&parts) {
        let (name, data) = &parts.entries[i];
        let size = data.len() as u64;
        check_xml_part(name, size, parts.meta[i].packed, lim)?;
        check_total(false, xml_total, size, lim)?;
        xml_total += size;
        parts.meta[i].media = false;
    }
    Ok(parts)
}

fn part_too_large(name: &str, size: u64, cap: u64) -> DocxError {
    DocxError::TooLarge(format!(
        "{name} unpacks to {size} bytes; a part may hold at most {} MB",
        cap / MIB
    ))
}

/// The limits on a part that is parsed as XML: its size, and (above the allowance) how
/// far it may inflate.
fn check_xml_part(name: &str, size: u64, csize: u64, lim: &ZipLimits) -> Result<(), DocxError> {
    if size > lim.xml_part {
        return Err(part_too_large(name, size, lim.xml_part));
    }
    let ratio_cap = csize.saturating_mul(lim.max_ratio).max(lim.ratio_allowance);
    if size > ratio_cap {
        return Err(DocxError::TooLarge(format!(
            "{name} unpacks to {size} bytes from {csize}, more than {} times its packed size",
            lim.max_ratio
        )));
    }
    Ok(())
}

/// Refuse `size` more bytes when they would take the media (or XML) parts past their
/// total.
fn check_total(media: bool, sum: u64, size: u64, lim: &ZipLimits) -> Result<(), DocxError> {
    let (cap, what) = if media {
        (lim.media_total, "pictures and other media")
    } else {
        (lim.xml_total, "XML parts")
    };
    if size > cap.saturating_sub(sum) {
        return Err(DocxError::TooLarge(format!(
            "the {what} unpack to more than {} MB in total",
            cap / MIB
        )));
    }
    Ok(())
}

/// The entries let in as media (by name) that the package types or links as XML: an
/// XML content type, or a relationship of any type but a picture, sound, video, font,
/// embedded-file, macro or printer-settings link. The reader and the editor parse such a
/// part as XML whatever it is called (it may be the main document, the styles or the
/// comments), so it keeps the XML limits: renaming an XML part to .bmp lifts nothing.
fn held_as_xml(parts: &PartMap) -> Vec<usize> {
    if !parts.meta.iter().any(|m| m.media) {
        return Vec::new();
    }
    let mut held = vec![false; parts.entries.len()];
    if let Some(ct) = parts
        .get("[Content_Types].xml")
        .and_then(|b| ContentTypes::parse(b).ok())
    {
        for (i, (name, _)) in parts.entries.iter().enumerate() {
            held[i] |= ct.lookup(name).is_some_and(is_xml_type);
        }
    }
    for (name, data) in &parts.entries {
        let Some(source) = rels_source(&name.to_ascii_lowercase()) else {
            continue;
        };
        let Ok(rels) = parse_rels(data) else {
            continue;
        };
        for r in rels
            .iter()
            .filter(|r| !r.external && !is_binary_rel(&r.rel_type))
        {
            for i in parts.matches(&resolve_target(&source, &r.target)) {
                held[i] = true;
            }
        }
    }
    (0..held.len())
        .filter(|&i| held[i] && parts.meta[i].media)
        .collect()
}

/// An XML content type (`…/xml` or `…+xml`; parameters ignored).
fn is_xml_type(t: &str) -> bool {
    let t = t.split(';').next().unwrap_or(t).trim().to_ascii_lowercase();
    t.ends_with("/xml") || t.ends_with("+xml")
}

/// Relationship types (Transitional) whose targets are kept as bytes, never parsed.
fn is_binary_rel(t: &str) -> bool {
    match t.strip_prefix(ns::REL_BASE) {
        Some(kind) => matches!(
            kind,
            "image" | "audio" | "video" | "oleObject" | "package" | "font" | "printerSettings"
        ),
        None => matches!(
            t,
            "http://schemas.microsoft.com/office/2007/relationships/media"
                | "http://schemas.microsoft.com/office/2007/relationships/hdphoto"
                | "http://schemas.microsoft.com/office/2006/relationships/vbaProject"
                | "http://schemas.microsoft.com/office/2006/relationships/activeXControlBinary"
                | "http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail"
        ),
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(v) = hex {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

// ---------------------------------------------------------------------------
// Content types
// ---------------------------------------------------------------------------

/// `[Content_Types].xml`.
#[derive(Debug, Default, Clone)]
pub(crate) struct ContentTypes {
    /// (lower-case extension, content type), in file order.
    pub defaults: Vec<(String, String)>,
    /// (lower-case part name without leading slash, content type).
    pub overrides: Vec<(String, String)>,
}

impl ContentTypes {
    pub fn parse(bytes: &[u8]) -> Result<Self, DocxError> {
        let text = dom::decode_part(bytes)?;
        let d = dom::parse(&text)?;
        let mut ct = ContentTypes::default();
        for e in d.root.elems() {
            if e.is(NsId::CT, "Default") {
                if let (Some(ext), Some(t)) = (
                    e.attr(NsId::NONE, "Extension"),
                    e.attr(NsId::NONE, "ContentType"),
                ) {
                    ct.defaults.push((ext.to_ascii_lowercase(), t.to_owned()));
                }
            } else if e.is(NsId::CT, "Override")
                && let (Some(p), Some(t)) = (
                    e.attr(NsId::NONE, "PartName"),
                    e.attr(NsId::NONE, "ContentType"),
                )
            {
                ct.overrides
                    .push((p.trim_start_matches('/').to_ascii_lowercase(), t.to_owned()));
            }
        }
        Ok(ct)
    }

    /// Content type of a part: Override first, then Default by extension.
    pub fn lookup(&self, part: &str) -> Option<&str> {
        let key = part.trim_start_matches('/').to_ascii_lowercase();
        if let Some((_, t)) = self.overrides.iter().find(|(p, _)| *p == key) {
            return Some(t);
        }
        let ext = extension(&key);
        self.defaults
            .iter()
            .find(|(e, _)| *e == ext)
            .map(|(_, t)| t.as_str())
    }
}

/// Lower-case extension of a part name ("" when none).
pub(crate) fn extension(name: &str) -> String {
    let file = name.rsplit('/').next().unwrap_or(name);
    match file.rsplit_once('.') {
        Some((_, e)) => e.to_ascii_lowercase(),
        None => String::new(),
    }
}

// ---------------------------------------------------------------------------
// Relationships
// ---------------------------------------------------------------------------

/// A parsed relationship.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Rel {
    pub id: String,
    /// Transitional relationship type.
    pub rel_type: String,
    /// Target as written.
    pub target: String,
    pub external: bool,
}

/// Parse a `.rels` part.
pub(crate) fn parse_rels(bytes: &[u8]) -> Result<Vec<Rel>, DocxError> {
    let text = dom::decode_part(bytes)?;
    let d = dom::parse(&text)?;
    let mut out = Vec::new();
    for e in d.root.elems() {
        if !e.is(NsId::PKG_REL, "Relationship") {
            continue;
        }
        let (Some(id), Some(t)) = (e.attr(NsId::NONE, "Id"), e.attr(NsId::NONE, "Type")) else {
            continue;
        };
        let target = e.attr(NsId::NONE, "Target").unwrap_or("").to_owned();
        let external = e
            .attr(NsId::NONE, "TargetMode")
            .is_some_and(|m| m.eq_ignore_ascii_case("External"));
        out.push(Rel {
            id: id.to_owned(),
            rel_type: ns::normalize_rel_type(t),
            target,
            external,
        });
    }
    Ok(out)
}

/// Name of the `.rels` part for `part` ("" = the package itself).
pub(crate) fn rels_name(part: &str) -> String {
    let part = part.trim_start_matches('/');
    if part.is_empty() {
        return "_rels/.rels".to_owned();
    }
    match part.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
        None => format!("_rels/{part}.rels"),
    }
}

/// The source part of a `.rels` part name, if it is one ("" for the package rels).
pub(crate) fn rels_source(rels: &str) -> Option<String> {
    let rels = rels.trim_start_matches('/');
    let file = rels.strip_suffix(".rels")?;
    let (dir, name) = match file.rsplit_once('/') {
        Some((d, n)) => (d, n),
        None => return None,
    };
    let parent = dir.strip_suffix("_rels")?;
    if !(parent.is_empty() || parent.ends_with('/')) {
        return None;
    }
    Some(format!("{parent}{name}"))
}

fn normalize_path(path: &str) -> String {
    let mut segs: Vec<&str> = Vec::new();
    for s in path.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                segs.pop();
            }
            s => segs.push(s),
        }
    }
    segs.join("/")
}

fn dir_of(part: &str) -> &str {
    match part.rfind('/') {
        Some(i) => &part[..i + 1],
        None => "",
    }
}

/// Resolve a relationship target relative to its source part.
pub(crate) fn resolve_target(source_part: &str, target: &str) -> String {
    let target = target.split('#').next().unwrap_or(target);
    if let Some(abs) = target.strip_prefix('/') {
        return normalize_path(abs);
    }
    normalize_path(&format!(
        "{}{}",
        dir_of(source_part.trim_start_matches('/')),
        target
    ))
}

/// A relative reference from `from_part` to `to_part` (both package-relative).
pub(crate) fn relative_target(from_part: &str, to_part: &str) -> String {
    let from_dir: Vec<&str> = dir_of(from_part)
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let to: Vec<&str> = to_part.split('/').filter(|s| !s.is_empty()).collect();
    let mut common = 0;
    while common < from_dir.len() && common + 1 < to.len() && from_dir[common] == to[common] {
        common += 1;
    }
    let mut out = String::new();
    for _ in common..from_dir.len() {
        out.push_str("../");
    }
    out.push_str(&to[common..].join("/"));
    out
}

/// Serialise a relationships part.
pub(crate) fn write_rels(rels: &[Relationship]) -> String {
    let mut x = X::new();
    x.raw(xml::DECL);
    x.open("Relationships").a("xmlns", ns::PKG_REL).gt();
    for r in rels {
        x.open("Relationship")
            .a("Id", &r.id)
            .a("Type", &r.rel_type)
            .a("Target", &r.target);
        if r.external {
            x.a("TargetMode", "External");
        }
        x.empty();
    }
    x.end("Relationships");
    x.s
}

/// Serialise `[Content_Types].xml`.
pub(crate) fn write_content_types(
    defaults: &[(String, String)],
    overrides: &[(String, String)],
) -> String {
    let mut x = X::new();
    x.raw(xml::DECL);
    x.open("Types").a("xmlns", ns::CT).gt();
    for (e, t) in defaults {
        x.open("Default")
            .a("Extension", e)
            .a("ContentType", t)
            .empty();
    }
    for (p, t) in overrides {
        x.open("Override")
            .a("PartName", &format!("/{p}"))
            .a("ContentType", t)
            .empty();
    }
    x.end("Types");
    x.s
}

// ---------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------

/// A deterministic zip writer: fixed timestamps, XML deflated, media stored.
pub(crate) struct ZipOut {
    w: ZipWriter<Cursor<Vec<u8>>>,
}

impl ZipOut {
    pub fn new() -> Self {
        Self {
            w: ZipWriter::new(Cursor::new(Vec::new())),
        }
    }

    pub fn add(&mut self, name: &str, data: &[u8]) -> Result<(), DocxError> {
        let method = if ns::is_precompressed(name) {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        };
        let opts = SimpleFileOptions::default()
            .compression_method(method)
            .last_modified_time(DateTime::default())
            .unix_permissions(0o644)
            .large_file(data.len() as u64 >= u32::MAX as u64);
        self.w
            .start_file(name, opts)
            .map_err(|e| DocxError::Io(std::io::Error::other(e.to_string())))?;
        self.w.write_all(data).map_err(DocxError::Io)?;
        Ok(())
    }

    pub fn finish(self) -> Result<Vec<u8>, DocxError> {
        let c = self
            .w
            .finish()
            .map_err(|e| DocxError::Io(std::io::Error::other(e.to_string())))?;
        Ok(c.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_targets() {
        assert_eq!(
            resolve_target("word/document.xml", "media/image1.png"),
            "word/media/image1.png"
        );
        assert_eq!(
            resolve_target("word/document.xml", "../customXml/item1.xml"),
            "customXml/item1.xml"
        );
        assert_eq!(
            resolve_target("word/document.xml", "/word/styles.xml"),
            "word/styles.xml"
        );
        assert_eq!(resolve_target("", "word/document.xml"), "word/document.xml");
        assert_eq!(
            resolve_target("word/header1.xml", "./media/a.png"),
            "word/media/a.png"
        );
    }

    #[test]
    fn relative_targets() {
        assert_eq!(
            relative_target("word/document.xml", "word/media/image1.png"),
            "media/image1.png"
        );
        assert_eq!(
            relative_target("word/document.xml", "customXml/item1.xml"),
            "../customXml/item1.xml"
        );
        assert_eq!(
            relative_target("", "word/document.xml"),
            "word/document.xml"
        );
        assert_eq!(
            relative_target("word/glossary/document.xml", "word/media/x.png"),
            "../media/x.png"
        );
    }

    #[test]
    fn rels_names() {
        assert_eq!(rels_name(""), "_rels/.rels");
        assert_eq!(
            rels_name("word/document.xml"),
            "word/_rels/document.xml.rels"
        );
        assert_eq!(
            rels_source("word/_rels/document.xml.rels").as_deref(),
            Some("word/document.xml")
        );
        assert_eq!(rels_source("_rels/.rels").as_deref(), Some(""));
        assert_eq!(rels_source("word/document.xml"), None);
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("media/image%201.png"), "media/image 1.png");
        assert_eq!(percent_decode("a%2"), "a%2");
        assert_eq!(percent_decode("%"), "%");
    }

    #[test]
    fn sniffs_inputs() {
        assert!(matches!(sniff(&CFB_SIGNATURE), Err(DocxError::Encrypted)));
        assert!(matches!(sniff(b"hello"), Err(DocxError::NotDocx(_))));
        assert!(matches!(sniff(b""), Err(DocxError::NotDocx(_))));
        assert!(sniff(b"PK\x03\x04rest").is_ok());
    }

    #[test]
    fn content_type_lookup() {
        let ct = ContentTypes::parse(
            br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="PNG" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="x/main"/></Types>"#,
        )
        .unwrap();
        assert_eq!(ct.lookup("word/document.xml"), Some("x/main"));
        assert_eq!(ct.lookup("/WORD/Document.xml"), Some("x/main"));
        assert_eq!(ct.lookup("word/media/a.png"), Some("image/png"));
        assert_eq!(ct.lookup("word/media/a.gif"), None);
    }

    #[test]
    fn zip_round_trip_is_deterministic() {
        let make = || {
            let mut z = ZipOut::new();
            z.add("a.xml", b"<a/>").unwrap();
            z.add("m/b.png", b"\x89PNG").unwrap();
            z.finish().unwrap()
        };
        let a = make();
        assert_eq!(a, make());
        let parts = read_zip(&a).unwrap();
        assert_eq!(parts.get("A.XML"), Some(&b"<a/>"[..]));
        assert_eq!(parts.get("m/b.png"), Some(&b"\x89PNG"[..]));
    }

    /// Small limits, so every guard trips on small inputs.
    const SMALL: ZipLimits = ZipLimits {
        entries: 4,
        xml_part: 1000,
        media_part: 3000,
        xml_total: 1500,
        media_total: 4000,
        ratio_allowance: 500,
        max_ratio: 10,
    };

    fn zip_of(entries: &[(&str, Vec<u8>, CompressionMethod)]) -> Vec<u8> {
        let mut w = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data, method) in entries {
            let opts = SimpleFileOptions::default().compression_method(*method);
            w.start_file(*name, opts).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    /// Bytes that don't compress (xorshift64*).
    fn noise(n: usize, mut seed: u64) -> Vec<u8> {
        let mut out = Vec::with_capacity(n + 8);
        while out.len() < n {
            seed ^= seed >> 12;
            seed ^= seed << 25;
            seed ^= seed >> 27;
            out.extend_from_slice(&seed.wrapping_mul(0x2545_F491_4F6C_DD1D).to_le_bytes());
        }
        out.truncate(n);
        out
    }

    fn refused(bytes: &[u8]) -> String {
        match read_zip_limited(bytes, &SMALL) {
            Err(DocxError::TooLarge(m)) => m,
            Err(e) => panic!("expected TooLarge, got {e}"),
            Ok(_) => panic!("expected TooLarge, got a package"),
        }
    }

    #[test]
    fn zip_limits_apply_to_every_entry() {
        use CompressionMethod::{Deflated, Stored};
        let ok = |bytes: &[u8]| read_zip_limited(bytes, &SMALL).map(|_| ()).unwrap();
        // Within every limit.
        ok(&zip_of(&[
            ("a.xml", noise(1000, 1), Stored),
            ("m/p.png", noise(2900, 2), Stored),
        ]));
        // Too many entries.
        let five: Vec<_> = (0..5)
            .map(|i| (["0", "1", "2", "3", "4"][i], vec![b'x'], Stored))
            .collect();
        assert!(refused(&zip_of(&five)).contains("5 parts"));
        // An XML part over its own limit; the same bytes as a picture are fine.
        let m = refused(&zip_of(&[("word/big.xml", noise(1001, 3), Stored)]));
        assert!(m.contains("word/big.xml"), "{m}");
        ok(&zip_of(&[("word/media/big.png", noise(1001, 3), Stored)]));
        // A picture over the media limit.
        let m = refused(&zip_of(&[("word/media/big.png", noise(3001, 4), Stored)]));
        assert!(m.contains("word/media/big.png"), "{m}");
        // Media has a total: two pictures that each fit, but not together.
        let m = refused(&zip_of(&[
            ("m/1.png", noise(2500, 5), Stored),
            ("m/2.png", noise(2500, 6), Stored),
        ]));
        assert!(
            m.contains("pictures and other media") && m.contains("in total"),
            "{m}"
        );
        // The ratio is checked on every XML entry above the allowance, whatever its size...
        let m = refused(&zip_of(&[("zeros.xml", vec![0; 600], Deflated)]));
        assert!(m.contains("times its packed size"), "{m}");
        // ...small entries may compress as well as they like...
        ok(&zip_of(&[("zeros.xml", vec![0; 500], Deflated)]));
        // ...and so may media of any size (audit 2026-11-29: a mostly white BMP).
        ok(&zip_of(&[("m/zeros.bin", vec![0; 600], Deflated)]));
        ok(&zip_of(&[(
            "word/media/white.bmp",
            vec![0xFF; 3000],
            Deflated,
        )]));
    }

    #[test]
    fn xml_and_media_have_separate_totals() {
        use CompressionMethod::Stored;
        // XML parts that each fit, but not together.
        let m = refused(&zip_of(&[
            ("a.xml", noise(900, 1), Stored),
            ("b.xml", noise(900, 2), Stored),
        ]));
        assert!(m.contains("XML parts") && m.contains("in total"), "{m}");
        // Media does not use up the XML budget, nor XML the media budget: 4,900 bytes
        // in all, more than either total.
        let parts = read_zip_limited(
            &zip_of(&[
                ("a.xml", noise(1000, 3), Stored),
                ("m/1.png", noise(2000, 4), Stored),
                ("m/2.jpeg", noise(1900, 5), Stored),
            ]),
            &SMALL,
        )
        .expect("each budget holds");
        assert_eq!(parts.get("m/2.jpeg").map(<[u8]>::len), Some(1900));
    }

    fn rels(target: &str, rel_type: &str, mode: &str) -> Vec<u8> {
        format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{rel_type}" Target="{target}"{mode}/></Relationships>"#,
            ns::PKG_REL
        )
        .into_bytes()
    }

    fn types(entry: &str) -> Vec<u8> {
        format!(r#"<Types xmlns="{}">{entry}</Types>"#, ns::CT).into_bytes()
    }

    #[test]
    fn a_part_read_as_xml_keeps_the_xml_limits_whatever_its_name() {
        use CompressionMethod::{Deflated, Stored};
        let ok = |bytes: &[u8]| read_zip_limited(bytes, &SMALL).map(|_| ()).unwrap();
        let ratio = |bytes: &[u8]| {
            let m = refused(bytes);
            assert!(m.contains("times its packed size"), "{m}");
            m
        };
        // 900 compressible bytes: fine as a picture, too compressed for XML.
        let blob = || vec![b' '; 900];
        let office = ns::REL_OFFICE_DOCUMENT;
        let pkg = |target: &str, rel_type: &str, mode: &str| {
            ("_rels/.rels", rels(target, rel_type, mode), Stored)
        };
        // The main document, renamed, is still the main document.
        let m = ratio(&zip_of(&[
            pkg("word/document.bmp", office, ""),
            ("word/document.bmp", blob(), Deflated),
        ]));
        assert!(m.contains("word/document.bmp"), "{m}");
        // Case, percent-encoding and relative paths change nothing.
        ratio(&zip_of(&[
            pkg("/WORD/Docu%6Dent.BMP", office, ""),
            ("word/document.bmp", blob(), Deflated),
        ]));
        let styles = format!("{}styles", ns::REL_BASE);
        ratio(&zip_of(&[
            (
                "word/_rels/document.xml.rels",
                rels("media/../styles.wmf", &styles, ""),
                Stored,
            ),
            ("word/styles.wmf", blob(), Deflated),
        ]));
        // An XML content type, by override or by extension.
        ratio(&zip_of(&[
            (
                "[Content_Types].xml",
                types(r#"<Override PartName="/m/notes.tif" ContentType="application/xml"/>"#),
                Stored,
            ),
            ("m/notes.tif", blob(), Deflated),
        ]));
        ratio(&zip_of(&[
            (
                "[Content_Types].xml",
                types(
                    r#"<Default Extension="emf" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"/>"#,
                ),
                Stored,
            ),
            ("m/c.emf", blob(), Deflated),
        ]));
        // Over the XML part size too, stored (ratio 1).
        let m = refused(&zip_of(&[
            pkg("word/document.png", office, ""),
            ("word/document.png", noise(1001, 7), Stored),
        ]));
        assert!(m.contains("at most"), "{m}");
        // Pictures, embeddings, fonts and external links leave media alone.
        for rel_type in [
            format!("{}image", ns::REL_BASE),
            format!("{}oleObject", ns::REL_BASE),
            format!("{}font", ns::REL_BASE),
            "http://purl.oclc.org/ooxml/officeDocument/relationships/image".to_owned(),
        ] {
            ok(&zip_of(&[
                (
                    "word/_rels/document.xml.rels",
                    rels("media/image1.bmp", &rel_type, ""),
                    Stored,
                ),
                (
                    "[Content_Types].xml",
                    types(r#"<Default Extension="bmp" ContentType="image/bmp"/>"#),
                    Stored,
                ),
                ("word/media/image1.bmp", blob(), Deflated),
            ]));
        }
        ok(&zip_of(&[
            pkg("word/document.bmp", office, r#" TargetMode="External""#),
            ("word/document.bmp", blob(), Deflated),
        ]));
        // Moved to the XML budget: 900 + 900 stored bytes pass the 1,500-byte XML total.
        let m = refused(&zip_of(&[
            pkg("word/document.bin", office, ""),
            ("word/document.bin", noise(900, 8), Stored),
            ("word/styles.xml", noise(900, 9), Stored),
        ]));
        assert!(m.contains("XML parts") && m.contains("in total"), "{m}");
    }

    #[test]
    fn parsing_a_media_part_as_xml_applies_the_xml_limits() {
        use CompressionMethod::Deflated;
        // Nothing types or links m/x.bmp as XML, so it is let in as media...
        let parts = read_zip_limited(
            &zip_of(&[
                ("m/x.bmp", vec![b' '; 900], Deflated),
                ("m/small.bmp", vec![b' '; 400], Deflated),
            ]),
            &SMALL,
        )
        .expect("media may compress any amount");
        assert_eq!(parts.get("m/x.bmp").map(<[u8]>::len), Some(900));
        // ...but whatever parses it as XML gets the XML limits.
        match parts.xml("M/X.BMP") {
            Err(DocxError::TooLarge(m)) => assert!(m.contains("times its packed size"), "{m}"),
            Err(e) => panic!("expected TooLarge, got {e}"),
            Ok(_) => panic!("expected TooLarge"),
        }
        assert_eq!(
            parts.xml("m/small.bmp").unwrap().map(<[u8]>::len),
            Some(400)
        );
        assert!(parts.xml("m/missing.bmp").unwrap().is_none());
    }

    #[test]
    fn content_and_relationship_types_are_classified() {
        for t in [
            "application/xml",
            "text/xml",
            "image/svg+xml",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml; charset=utf-8",
            "Application/XML",
        ] {
            assert!(is_xml_type(t), "{t}");
        }
        for t in [
            "image/bmp",
            "image/x-emf",
            "application/vnd.ms-office.vbaProject",
            "",
        ] {
            assert!(!is_xml_type(t), "{t}");
        }
        for t in [
            ns::REL_IMAGE,
            "http://schemas.microsoft.com/office/2007/relationships/media",
        ] {
            assert!(is_binary_rel(t), "{t}");
        }
        for t in [
            ns::REL_OFFICE_DOCUMENT,
            ns::REL_STYLES,
            ns::REL_COMMENTS,
            ns::REL_HEADER,
            "http://schemas.microsoft.com/office/2011/relationships/commentsExtended",
            "urn:unknown",
        ] {
            assert!(!is_binary_rel(t), "{t}");
        }
    }

    #[test]
    fn limits_hold_against_headers_that_understate_the_size() {
        // A stored entry whose headers claim 10 bytes but whose data holds 900: reading
        // stops after 11 bytes instead of trusting either number.
        let data = noise(900, 9);
        let mut bytes = zip_of(&[("a.xml", data.clone(), CompressionMethod::Stored)]);
        let patch = |bytes: &mut Vec<u8>, at: usize| {
            bytes[at..at + 4].copy_from_slice(&10u32.to_le_bytes());
        };
        // Local header: uncompressed size at offset 22.
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        patch(&mut bytes, 22);
        // Central directory header: uncompressed size at offset 24.
        let cd = bytes
            .windows(4)
            .rposition(|w| w == b"PK\x01\x02")
            .expect("central directory");
        patch(&mut bytes, cd + 24);
        match read_zip_limited(&bytes, &SMALL) {
            Err(DocxError::TooLarge(m)) => {
                assert!(m.contains("larger than its header says"), "{m}")
            }
            Err(DocxError::NotDocx(_)) => {}
            Err(e) => panic!("unexpected error {e}"),
            Ok(parts) => panic!("read {} bytes", parts.get("a.xml").unwrap().len()),
        }
    }

    #[test]
    fn media_is_told_apart_from_xml() {
        for media in [
            "word/media/image1.PNG",
            "word/media/image2.jpeg",
            "word/media/image3.emf",
            "word/embeddings/oleObject1.bin",
            "word/embeddings/Microsoft_Excel_Worksheet.xlsx",
            "word/fonts/font1.odttf",
        ] {
            assert!(is_media(media), "{media}");
        }
        for xml in [
            "word/document.xml",
            "word/_rels/document.xml.rels",
            "customXml/item1.xml",
            "[Content_Types].xml",
            "word/media/noextension",
        ] {
            assert!(!is_media(xml), "{xml}");
        }
        assert_eq!(LIMITS.xml_part, 64 * MIB);
        assert_eq!(LIMITS.xml_total, 256 * MIB);
        // The app opens files up to 512 MB (`MAX_OPEN_BYTES`); stored pictures that fill
        // one must not be refused for their total.
        assert_eq!(LIMITS.media_total, 512 * MIB);
        const {
            assert!(LIMITS.xml_part <= LIMITS.xml_total);
            assert!(LIMITS.media_part <= LIMITS.media_total);
        };
    }
}
