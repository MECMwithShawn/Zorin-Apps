//! Shared helpers for the aw-docx integration tests.
#![allow(dead_code)]

pub mod feature_doc;

use std::io::{Cursor, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;

use aw_model::*;

pub const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub const M: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
pub const V: &str = "urn:schemas-microsoft-com:vml";

pub fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

pub fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(fixture_path(name)).unwrap_or_else(|e| panic!("fixture {name}: {e}"))
}

pub const FIXTURES: &[&str] = &[
    "minimal-sample.docx",
    "minimal-sample-readable.docx",
    "word365-sample.docx",
];

/// All zip entries in order.
pub fn unzip(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut ar = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
    let mut out = Vec::new();
    for i in 0..ar.len() {
        let mut f = ar.by_index(i).expect("entry");
        let mut b = Vec::new();
        f.read_to_end(&mut b).expect("read");
        out.push((f.name().expect("name").to_string(), b));
    }
    out
}

/// Build a zip from entries.
pub fn rezip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (n, b) in entries {
        w.start_file(
            n.as_str(),
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated),
        )
        .expect("start");
        w.write_all(b).expect("write");
    }
    w.finish().expect("finish").into_inner()
}

pub fn entry<'a>(entries: &'a [(String, Vec<u8>)], name: &str) -> &'a [u8] {
    entries
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, b)| b.as_slice())
        .unwrap_or_else(|| panic!("no entry {name}"))
}

pub fn entry_text(entries: &[(String, Vec<u8>)], name: &str) -> String {
    String::from_utf8(entry(entries, name).to_vec()).expect("utf8")
}

pub fn set_entry(entries: &mut Vec<(String, Vec<u8>)>, name: &str, data: Vec<u8>) {
    match entries.iter_mut().find(|(n, _)| n == name) {
        Some(e) => e.1 = data,
        None => entries.push((name.to_owned(), data)),
    }
}

/// read -> write -> read; asserts the two models are equal and the second write is
/// byte-identical to the first. Returns (first model, written bytes).
pub fn round_trip(bytes: &[u8]) -> (Document, Vec<u8>) {
    round_trip_checked(bytes, true)
}

/// [`round_trip`]; with `check` the written package must also pass
/// [`check_package`] (skip it only for sources that are inconsistent themselves).
pub fn round_trip_checked(bytes: &[u8], check: bool) -> (Document, Vec<u8>) {
    let (d1, _) = aw_docx::read_docx(bytes).expect("read 1");
    let out1 = aw_docx::write_docx(&d1).expect("write 1");
    if check && let Err(e) = check_package(&out1) {
        panic!("written package is inconsistent: {e}");
    }
    let (d2, _) = aw_docx::read_docx(&out1).expect("read 2");
    assert!(
        d1 == d2,
        "round trip changed the model:\n{}",
        first_difference(&d1, &d2)
    );
    let out2 = aw_docx::write_docx(&d2).expect("write 2");
    assert!(out1 == out2, "second write differs from the first");
    (d1, out1)
}

/// A readable pointer to the first difference between two documents.
pub fn first_difference(a: &Document, b: &Document) -> String {
    let fa = format!("{a:#?}");
    let fb = format!("{b:#?}");
    for (i, (la, lb)) in fa.lines().zip(fb.lines()).enumerate() {
        if la != lb {
            let start = i.saturating_sub(12);
            let ctx: Vec<&str> = fa.lines().skip(start).take(i - start).collect();
            return format!("line {i}:\n{}\n- {la}\n+ {lb}", ctx.join("\n"));
        }
    }
    format!(
        "lengths differ: {} vs {} lines",
        fa.lines().count(),
        fb.lines().count()
    )
}

/// Every paragraph of the body, tables included, in order.
pub fn all_paragraphs(doc: &Document) -> Vec<&Paragraph> {
    fn walk<'a>(blocks: &mut dyn Iterator<Item = &'a Block>, out: &mut Vec<&'a Paragraph>) {
        for b in blocks {
            match b {
                Block::Paragraph(p) => out.push(p),
                Block::Table(t) => {
                    for r in &t.rows {
                        for c in &r.cells {
                            walk(&mut c.blocks.iter(), out);
                        }
                    }
                }
                Block::Opaque(_) => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&mut doc.body.blocks.iter().map(|b| &**b), &mut out);
    out
}

pub fn top_paragraphs(doc: &Document) -> Vec<&Paragraph> {
    doc.body
        .blocks
        .iter()
        .filter_map(|b| b.as_paragraph())
        .collect()
}

/// A document without the template (tests must not depend on aw-model's template).
pub fn base_doc() -> Document {
    Document {
        body: Story::default(),
        final_section: SectionProps::letter(),
        headers_footers: Vec::new(),
        footnotes: Vec::new(),
        endnotes: Vec::new(),
        styles: Arc::new(StyleSheet::default()),
        numbering: Arc::new(Numbering::default()),
        settings: Arc::new(Settings::default()),
        theme: Arc::new(Theme::default()),
        images: Arc::new(ImageStore::default()),
        core: Arc::new(CoreProps::default()),
        package: Arc::new(Package::default()),
    }
}

pub fn op(xml: &str, ns: &[(&str, &str)], after: Option<&str>) -> OpaqueXml {
    OpaqueXml {
        xml: xml.to_owned(),
        ns: ns
            .iter()
            .map(|(p, u)| ((*p).to_owned(), (*u).to_owned()))
            .collect(),
        after: after.map(str::to_owned),
        rel_ids: Vec::new(),
    }
}

/// Paragraph builder.
pub struct PB {
    p: Paragraph,
    link: Option<Arc<Hyperlink>>,
    rev: Option<Arc<Revision>>,
}

impl PB {
    pub fn new() -> Self {
        Self {
            p: Paragraph::default(),
            link: None,
            rev: None,
        }
    }

    pub fn props(mut self, pp: ParaProps) -> Self {
        self.p.props = pp;
        self
    }

    pub fn mark(mut self, rp: RunProps, rev: Option<Revision>) -> Self {
        self.p.mark = Arc::new(rp);
        self.p.mark_rev = rev.map(Arc::new);
        self
    }

    pub fn attrs(mut self, a: &[(&str, &str)]) -> Self {
        self.p.attrs = a
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        self
    }

    pub fn in_link(mut self, l: Option<Hyperlink>) -> Self {
        self.link = l.map(Arc::new);
        self
    }

    pub fn in_rev(mut self, r: Option<Revision>) -> Self {
        self.rev = r.map(Arc::new);
        self
    }

    pub fn text(mut self, t: &str, rp: RunProps) -> Self {
        if t.is_empty() {
            return self;
        }
        self.p.text.push_str(t);
        self.p.spans.push(Span {
            len: t.len() as u32,
            props: Arc::new(rp),
            link: self.link.clone(),
            rev: self.rev.clone(),
            raw: None,
        });
        self
    }

    pub fn obj(mut self, o: InlineObject, rp: RunProps) -> Self {
        self = self.text("\u{FFFC}", rp);
        self.p.objects.push(o);
        self
    }

    pub fn marker(mut self, k: MarkerKind) -> Self {
        self.p.markers.push(Marker {
            offset: self.p.text.len() as u32,
            kind: k,
        });
        self
    }

    pub fn build(mut self) -> Paragraph {
        self.p.normalize();
        self.p.check().expect("paragraph invariants");
        self.p
    }
}

impl Default for PB {
    fn default() -> Self {
        Self::new()
    }
}

pub fn plain(t: &str) -> Paragraph {
    PB::new().text(t, RunProps::default()).build()
}

/// A 1x1 PNG.
pub const PNG_1X1: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0,
    0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

/// Directory for test output under the crate's target dir (never the source tree).
pub fn out_dir(sub: &str) -> PathBuf {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..");
    let base = match std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from) {
        Some(p) if p.is_absolute() => p,
        Some(p) => workspace.join(p),
        None => workspace.join("target"),
    };
    let d = base.join("aw-docx-test-output").join(sub);
    std::fs::create_dir_all(&d).expect("create test output dir");
    d.canonicalize().unwrap_or(d)
}

/// Package-level invariants of a written .docx that Word checks on open (a violation
/// triggers its "unreadable content" repair):
/// * every `r:*` attribute in an XML part names a relationship of that part;
/// * every internal relationship target exists;
/// * every part has a content type (Override or Default);
/// * every `w:tc` ends with a `w:p`, and `w:sectPr` is the last child of `w:body`;
/// * `wp:docPr/@id` values are unique positive 32-bit integers across the package and
///   `w:bookmarkStart/@w:id` values are unique.
pub fn check_package(bytes: &[u8]) -> Result<(), String> {
    check_package_opts(bytes, true)
}

/// [`check_package`]; `structure` false skips the `w:tc` / `w:body` shape checks (for
/// packages whose verbatim content was already malformed in the source).
pub fn check_package_opts(bytes: &[u8], structure: bool) -> Result<(), String> {
    use quick_xml::events::Event;
    use quick_xml::name::{QName, ResolveResult};
    use std::collections::{HashMap, HashSet};

    const R_URI: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const WP_URI: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";

    let entries = unzip(bytes);
    let names: HashSet<String> = entries
        .iter()
        .map(|(n, _)| n.to_ascii_lowercase())
        .collect();
    let text_of = |b: &[u8]| -> Result<String, String> {
        let b = b.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(b);
        String::from_utf8(b.to_vec()).map_err(|e| e.to_string())
    };
    let resolve = |from: &str, target: &str| -> String {
        let target = target.split('#').next().unwrap_or(target);
        let joined = match target.strip_prefix('/') {
            Some(abs) => abs.to_owned(),
            None => match from.rfind('/') {
                Some(i) => format!("{}{}", &from[..=i], target),
                None => target.to_owned(),
            },
        };
        let mut segs: Vec<&str> = Vec::new();
        for s in joined.split('/') {
            match s {
                "" | "." => {}
                ".." => {
                    segs.pop();
                }
                s => segs.push(s),
            }
        }
        segs.join("/")
    };
    // Relationships of every part (ids) and dangling targets.
    let mut rel_ids: HashMap<String, HashSet<String>> = HashMap::new();
    for (name, data) in &entries {
        let Some(src) = name
            .strip_suffix(".rels")
            .and_then(|f| f.rsplit_once("_rels/"))
            .map(|(d, f)| format!("{d}{f}"))
        else {
            continue;
        };
        let xml = text_of(data)?;
        let mut r = quick_xml::Reader::from_str(&xml);
        let mut ids = HashSet::new();
        loop {
            match r.read_event().map_err(|e| format!("{name}: {e}"))? {
                Event::Empty(e) | Event::Start(e) if e.local_name().as_ref() == "Relationship" => {
                    let mut id = None;
                    let mut target = None;
                    let mut external = false;
                    for a in e.attributes().flatten() {
                        let v = a
                            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                            .map_err(|e| e.to_string())?
                            .to_string();
                        match a.key.as_ref() {
                            "Id" => id = Some(v),
                            "Target" => target = Some(v),
                            "TargetMode" => external = v.eq_ignore_ascii_case("External"),
                            _ => {}
                        }
                    }
                    let id = id.ok_or(format!("{name}: relationship without Id"))?;
                    if !ids.insert(id.clone()) {
                        return Err(format!("{name}: duplicate relationship id {id}"));
                    }
                    if !external {
                        let t = resolve(&src, &target.unwrap_or_default());
                        if !names.contains(&t.to_ascii_lowercase()) {
                            return Err(format!("{name}: {id} targets missing part {t}"));
                        }
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
        rel_ids.insert(src, ids);
    }
    // Content types.
    let ct = text_of(entry(&entries, "[Content_Types].xml"))?;
    let mut defaults = HashSet::new();
    let mut overrides = HashSet::new();
    {
        let mut r = quick_xml::Reader::from_str(&ct);
        loop {
            match r.read_event().map_err(|e| e.to_string())? {
                Event::Empty(e) | Event::Start(e) => {
                    for a in e.attributes().flatten() {
                        let v = a
                            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                            .map_err(|e| e.to_string())?
                            .to_ascii_lowercase();
                        match a.key.as_ref() {
                            "Extension" => {
                                defaults.insert(v);
                            }
                            "PartName" => {
                                overrides.insert(v.trim_start_matches('/').to_owned());
                            }
                            _ => {}
                        }
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
    }
    let mut docpr: HashSet<u64> = HashSet::new();
    let mut bookmarks: HashSet<String> = HashSet::new();
    for (name, data) in &entries {
        let lower = name.to_ascii_lowercase();
        if lower != "[content_types].xml" {
            let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
            if !overrides.contains(&lower) && !defaults.contains(ext) {
                return Err(format!("{name} has no content type"));
            }
        }
        if !lower.ends_with(".xml") || lower.ends_with(".rels") || lower == "[content_types].xml" {
            continue;
        }
        let xml = text_of(data)?;
        let empty = HashSet::new();
        let ids = rel_ids.get(name.as_str()).unwrap_or(&empty);
        let mut r = quick_xml::NsReader::from_str(&xml);
        // Element stack: (is w:tc / w:body, last child local name).
        let mut stack: Vec<(String, Option<String>)> = Vec::new();
        loop {
            let ev = r.read_event().map_err(|e| format!("{name}: {e}"))?;
            let (start, empty_el) = match &ev {
                Event::Start(e) => (Some(e.clone()), false),
                Event::Empty(e) => (Some(e.clone()), true),
                _ => (None, false),
            };
            if let Some(e) = start {
                let qn = e.name().0.to_owned();
                let (res, local) = r.resolver().resolve_element(QName(&qn));
                let el_ns = match res {
                    ResolveResult::Bound(n) => n.0.to_owned(),
                    _ => String::new(),
                };
                let local = local.as_ref().to_owned();
                for a in e.attributes().with_checks(false).flatten() {
                    let key = a.key.0.to_owned();
                    if key.starts_with("xmlns") {
                        continue;
                    }
                    let (ares, alocal) = r.resolver().resolve_attribute(QName(&key));
                    let v = a
                        .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        .map_err(|e| e.to_string())?
                        .to_string();
                    if let ResolveResult::Bound(n) = ares
                        && n.0 == R_URI
                        && !v.is_empty()
                        && !ids.contains(&v)
                    {
                        return Err(format!(
                            "{name}: r:{} = {v} has no relationship",
                            alocal.as_ref()
                        ));
                    }
                    if el_ns == WP_URI && local == "docPr" && alocal.as_ref() == "id" && key == "id"
                    {
                        let id: u64 = v.parse().map_err(|_| format!("{name}: docPr id {v}"))?;
                        if id == 0 || id > u64::from(u32::MAX) || !docpr.insert(id) {
                            return Err(format!("{name}: bad or duplicate docPr id {id}"));
                        }
                    }
                    if el_ns == W
                        && local == "bookmarkStart"
                        && alocal.as_ref() == "id"
                        && !bookmarks.insert(v.clone())
                    {
                        return Err(format!("{name}: duplicate bookmark id {v}"));
                    }
                }
                let tag = if el_ns == W {
                    local.clone()
                } else {
                    format!("{{{el_ns}}}{local}")
                };
                if let Some(top) = stack.last_mut() {
                    top.1 = Some(tag.clone());
                }
                if !empty_el {
                    stack.push((tag.clone(), None));
                } else if structure && tag == "tc" {
                    return Err(format!("{name}: empty w:tc"));
                }
            }
            match ev {
                Event::End(_) => {
                    if let Some((tag, last)) = stack.pop()
                        && structure
                    {
                        if tag == "tc" && last.as_deref() != Some("p") {
                            return Err(format!("{name}: w:tc ends with {last:?}"));
                        }
                        if tag == "body" && last.as_deref().is_some_and(|l| l != "sectPr") {
                            return Err(format!("{name}: w:body ends with {last:?}"));
                        }
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
    }
    Ok(())
}
