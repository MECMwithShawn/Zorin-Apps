//! The writer: a [`Document`] becomes a .docx package.
//!
//! Output is deterministic: part order, relationship ids, docPr/bookmark/revision ids
//! and zip timestamps depend only on the document. Parts we model are regenerated in
//! Word 365's form; passthrough parts and their relationships are copied byte for byte
//! and keep their original relationship ids.

mod parts;
mod props;
mod story;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use aw_model::*;

use crate::DocxError;
use crate::conv;
use crate::dom;
use crate::ns::{self, NsId, RootNs};
use crate::opc::{self, ZipOut};
use crate::xml::NsTracker;

/// Relationships of one part being written: preserved ones keep their ids, new ones
/// get ids `rIdAx<n>` that collide with nothing.
pub(crate) struct RelsOut {
    list: Vec<Relationship>,
    used: HashSet<String>,
    index: HashMap<(String, String, bool), String>,
    next: u32,
}

impl RelsOut {
    fn new(preserved: Vec<Relationship>) -> Self {
        let mut r = Self {
            list: Vec::new(),
            used: HashSet::new(),
            index: HashMap::new(),
            next: 1,
        };
        for rel in preserved {
            if !r.used.insert(rel.id.clone()) {
                continue;
            }
            r.index
                .entry((rel.rel_type.clone(), rel.target.clone(), rel.external))
                .or_insert_with(|| rel.id.clone());
            r.list.push(rel);
        }
        r
    }

    /// Id of a relationship (type, target, external), added on first use.
    pub fn add(&mut self, rel_type: &str, target: &str, external: bool) -> String {
        let key = (rel_type.to_owned(), target.to_owned(), external);
        if let Some(id) = self.index.get(&key) {
            return id.clone();
        }
        let id = loop {
            let c = format!("rIdAx{}", self.next);
            self.next += 1;
            if self.used.insert(c.clone()) {
                break c;
            }
        };
        self.index.insert(key, id.clone());
        self.list.push(Relationship {
            id: id.clone(),
            rel_type: rel_type.to_owned(),
            target: target.to_owned(),
            external,
        });
        id
    }
}

/// A part being written.
pub(crate) struct PartOut {
    pub name: String,
    pub rels: RelsOut,
    pub ns: NsTracker,
}

impl PartOut {
    fn new(name: &str, root: &'static RootNs, preserved: Vec<Relationship>) -> Self {
        Self {
            name: name.to_owned(),
            rels: RelsOut::new(preserved),
            ns: NsTracker::new(root),
        }
    }
}

/// Unique ids within `[min, max]`: ids from the model are kept while free, fresh ones
/// count up from above the largest id seen and wrap around to the smallest free one,
/// so allocation never overflows and never leaves the valid range.
struct IdPool {
    used: HashSet<i64>,
    next: i64,
    min: i64,
    max: i64,
}

impl IdPool {
    /// A pool for `[min, max]` whose fresh ids start at `start` or above every id in
    /// `seen`, whichever is larger.
    fn new(min: i64, max: i64, start: i64, seen: impl IntoIterator<Item = i64>) -> Self {
        let next = seen
            .into_iter()
            .filter(|i| (min..=max).contains(i))
            .max()
            .map_or(start, |top| top.saturating_add(1).max(start));
        Self {
            used: HashSet::new(),
            next,
            min,
            max,
        }
    }

    /// Take `id` when it is in range and not used yet.
    fn claim(&mut self, id: i64) -> bool {
        (self.min..=self.max).contains(&id) && self.used.insert(id)
    }

    /// The next free id.
    fn fresh(&mut self) -> i64 {
        let span = u64::try_from(self.max - self.min)
            .unwrap_or(0)
            .saturating_add(1);
        let mut v = self.next;
        let mut tries: u64 = 0;
        loop {
            if v > self.max || v < self.min {
                v = self.min;
            }
            if self.used.insert(v) || tries >= span {
                self.next = v.saturating_add(1);
                return v;
            }
            v += 1;
            tries += 1;
        }
    }
}

/// `ST_DrawingElementId` is an unsignedInt.
const MAX_DOCPR_ID: i64 = u32::MAX as i64;
/// Word keeps bookmark and revision ids in 32-bit integers.
const MAX_MARKUP_ID: i64 = i32::MAX as i64;

/// Document-wide writing state: id allocators and part names.
pub(crate) struct Shared<'d> {
    pub doc: &'d Document,
    pub empty_props: Arc<RunProps>,
    pub rpr_cache: HashMap<usize, String>,
    reserved: HashSet<String>,
    image_names: HashMap<u32, String>,
    images_written: Vec<(u32, String)>,
    docpr: IdPool,
    revs: IdPool,
    para_ids: HashSet<String>,
    bookmarks: IdPool,
    hf_names: Vec<String>,
    /// Ids of the comments in the kept comments part; comment anchors pointing at
    /// anything else (or with no comments part at all) are dropped so the package never
    /// references a missing comment.
    comment_ids: HashSet<i64>,
}

impl<'d> Shared<'d> {
    /// Keep an existing docPr id if it is valid (`ST_DrawingElementId`, 1..=u32::MAX)
    /// and still free.
    pub fn claim_docpr(&mut self, id: u64) -> bool {
        i64::try_from(id).is_ok_and(|i| self.docpr.claim(i))
    }

    /// A fresh docPr id.
    pub fn fresh_docpr(&mut self) -> u64 {
        u64::try_from(self.docpr.fresh()).unwrap_or(1)
    }

    /// A revision id: the model's when still free, otherwise a fresh one.
    pub fn rev_id(&mut self, id: Option<i64>) -> i64 {
        match id {
            Some(i) if self.revs.claim(i) => i,
            _ => self.revs.fresh(),
        }
    }

    /// `w14:paraId` values must be unique 8-digit hex below 0x80000000.
    pub fn claim_para_id(&mut self, v: &str) -> bool {
        let ok = v.len() == 8 && u32::from_str_radix(v, 16).is_ok_and(|n| n < 0x8000_0000);
        ok && self.para_ids.insert(v.to_ascii_uppercase())
    }

    /// True when a comment anchor with this id refers to an existing comment.
    pub fn has_comment(&self, id: i64) -> bool {
        self.comment_ids.contains(&id)
    }

    /// A bookmark id: the model's when still free (and in range), else a fresh one.
    pub fn bookmark_id(&mut self, id: i64) -> i64 {
        if self.bookmarks.claim(id) {
            id
        } else {
            self.bookmarks.fresh()
        }
    }

    /// Part name of a header/footer.
    pub fn hf_part(&self, id: HfId) -> Option<String> {
        self.hf_names.get(id.0 as usize).cloned()
    }

    /// Part name for an image, assigned on first use.
    pub fn image_part(&mut self, id: ImageId) -> Option<String> {
        if let Some(n) = self.image_names.get(&id.0) {
            return Some(n.clone());
        }
        let entry = self.doc.images.get(id)?;
        let ext: String = entry
            .ext
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        let ext = if ext.is_empty() {
            "bin".to_owned()
        } else {
            ext
        };
        // The same image part may also be kept as a passthrough part (verbatim XML
        // refers to it too): share that part instead of writing a second copy.
        let shared = entry.part_name.as_deref().and_then(|n| {
            self.doc
                .package
                .parts
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case(n) && p.data[..] == entry.bytes[..])
                .filter(|p| safe_part_name(&p.name))
                .map(|p| p.name.clone())
        });
        if let Some(name) = shared {
            self.image_names.insert(id.0, name.clone());
            return Some(name);
        }
        // A picture whose bytes another image already wrote (pasted or inserted twice)
        // shares that media part.
        let same = self
            .images_written
            .iter()
            .find(|(other, name)| {
                opc::extension(name) == ext
                    && self.doc.images.get(ImageId(*other)).is_some_and(|o| {
                        o.bytes.len() == entry.bytes.len() && o.bytes == entry.bytes
                    })
            })
            .map(|(_, name)| name.clone());
        if let Some(name) = same {
            self.image_names.insert(id.0, name.clone());
            return Some(name);
        }
        let keep = entry.part_name.as_deref().filter(|n| {
            safe_part_name(n)
                && opc::extension(n) == ext
                && !self.reserved.contains(&n.to_ascii_lowercase())
        });
        let name = match keep {
            Some(n) => n.to_owned(),
            None => (1..)
                .map(|i| format!("word/media/image{i}.{ext}"))
                .find(|n| !self.reserved.contains(&n.to_ascii_lowercase()))
                .unwrap_or_default(),
        };
        self.reserved.insert(name.to_ascii_lowercase());
        self.image_names.insert(id.0, name.clone());
        self.images_written.push((id.0, name.clone()));
        Some(name)
    }
}

fn safe_part_name(n: &str) -> bool {
    !n.is_empty()
        && !n.starts_with('/')
        && !n.contains("..")
        && !n.contains('\\')
        && !n.ends_with(".rels")
        && !n.eq_ignore_ascii_case("[Content_Types].xml")
}

/// Parse a kept `.rels` (from `Package::part_rels`) and re-target it from `from` to `to`.
fn kept_rels(doc: &Document, key: &str, from: &str, to: &str) -> Vec<Relationship> {
    let Some(b) = doc.package.part_rels.get(key) else {
        return Vec::new();
    };
    let Ok(rels) = opc::parse_rels(b) else {
        return Vec::new();
    };
    rels.into_iter()
        .map(|r| {
            let target = if r.external || from == to {
                r.target
            } else {
                opc::relative_target(to, &opc::resolve_target(from, &r.target))
            };
            Relationship {
                id: r.id,
                rel_type: r.rel_type,
                target,
                external: r.external,
            }
        })
        .collect()
}

/// Comment ids defined in the comments part the document relationships point at.
fn comment_ids(doc: &Document) -> HashSet<i64> {
    let mut ids = HashSet::new();
    for rel in doc
        .package
        .doc_rels
        .iter()
        .filter(|r| r.rel_type == ns::REL_COMMENTS && !r.external)
    {
        let name = opc::resolve_target("word/document.xml", &rel.target);
        let Some(part) = doc
            .package
            .parts
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(&name))
        else {
            continue;
        };
        let Ok(text) = dom::decode_part(&part.data) else {
            continue;
        };
        let Ok(d) = dom::parse(&text) else { continue };
        for c in d.root.elems().filter(|e| e.is(NsId::W, "comment")) {
            if let Some(id) = c.wattr("id").and_then(|v| v.trim().parse::<i64>().ok()) {
                ids.insert(id);
            }
        }
    }
    ids
}

/// Walk every paragraph of every story (body, headers/footers, notes).
fn for_each_paragraph(doc: &Document, f: &mut dyn FnMut(&Paragraph)) {
    fn walk(blocks: &mut dyn Iterator<Item = &Block>, f: &mut dyn FnMut(&Paragraph)) {
        for b in blocks {
            match b {
                Block::Paragraph(p) => f(p),
                Block::Table(t) => {
                    for r in &t.rows {
                        for c in &r.cells {
                            walk(&mut c.blocks.iter(), f);
                        }
                    }
                }
                Block::Opaque(_) => {}
            }
        }
    }
    walk(&mut doc.body.blocks.iter().map(|b| &**b), f);
    for hf in &doc.headers_footers {
        walk(&mut hf.story.blocks.iter().map(|b| &**b), f);
    }
    for n in doc.footnotes.iter().chain(doc.endnotes.iter()) {
        walk(&mut n.story.blocks.iter().map(|b| &**b), f);
    }
}

/// Comment ids anchored inside verbatim XML (a comment in a text box, say).
fn opaque_comment_ids(doc: &Document) -> HashSet<i64> {
    fn scan(xml: &str, out: &mut HashSet<i64>) {
        if !xml.contains("comment") {
            return;
        }
        for needle in ["commentRangeStart", "commentRangeEnd", "commentReference"] {
            let mut rest = xml;
            while let Some(i) = rest.find(needle) {
                rest = &rest[i + needle.len()..];
                let tag = &rest[..rest.find('>').unwrap_or(rest.len())];
                if let Some(j) = tag.find("id=") {
                    let v = tag[j + 3..].trim_start_matches(['"', '\'']);
                    let end = v.find(['"', '\'']).unwrap_or(v.len());
                    if let Ok(id) = v[..end].trim().parse::<i64>() {
                        out.insert(id);
                    }
                }
            }
        }
    }
    fn blocks(bs: &mut dyn Iterator<Item = &Block>, out: &mut HashSet<i64>) {
        for b in bs {
            match b {
                Block::Opaque(op) => scan(&op.xml, out),
                Block::Table(t) => {
                    for r in &t.rows {
                        for c in &r.cells {
                            blocks(&mut c.blocks.iter(), out);
                        }
                    }
                }
                Block::Paragraph(p) => {
                    for o in &p.objects {
                        if let InlineObject::Opaque { xml, .. } = o {
                            scan(&xml.xml, out);
                        }
                    }
                    for m in &p.markers {
                        if let MarkerKind::Opaque(op) = &m.kind {
                            scan(&op.xml, out);
                        }
                    }
                }
            }
        }
    }
    let mut out = HashSet::new();
    blocks(&mut doc.body.blocks.iter().map(|b| &**b), &mut out);
    for hf in &doc.headers_footers {
        blocks(&mut hf.story.blocks.iter().map(|b| &**b), &mut out);
    }
    for n in doc.footnotes.iter().chain(doc.endnotes.iter()) {
        blocks(&mut n.story.blocks.iter().map(|b| &**b), &mut out);
    }
    out
}

/// Footnote and endnote ids referenced anywhere in the document: reference marks in the
/// stories, and `w:footnoteReference` / `w:endnoteReference` inside verbatim XML (a
/// note referenced from a text box).
fn referenced_note_ids(doc: &Document) -> (HashSet<i32>, HashSet<i32>) {
    fn scan(xml: &str, refs: &mut (HashSet<i32>, HashSet<i32>)) {
        for (needle, foot) in [("footnoteReference", true), ("endnoteReference", false)] {
            let mut rest = xml;
            while let Some(i) = rest.find(needle) {
                rest = &rest[i + needle.len()..];
                let tag = &rest[..rest.find('>').unwrap_or(rest.len())];
                if let Some(j) = tag.find("id=") {
                    let v = tag[j + 3..].trim_start_matches(['"', '\'']);
                    let end = v.find(['"', '\'']).unwrap_or(v.len());
                    if let Ok(id) = v[..end].trim().parse::<i32>() {
                        if foot {
                            refs.0.insert(id);
                        } else {
                            refs.1.insert(id);
                        }
                    }
                }
            }
        }
    }
    fn blocks(bs: &mut dyn Iterator<Item = &Block>, refs: &mut (HashSet<i32>, HashSet<i32>)) {
        for b in bs {
            match b {
                Block::Opaque(op) => scan(&op.xml, refs),
                Block::Table(t) => {
                    for r in &t.rows {
                        for c in &r.cells {
                            blocks(&mut c.blocks.iter(), refs);
                        }
                    }
                }
                Block::Paragraph(p) => {
                    for o in &p.objects {
                        match o {
                            InlineObject::FootnoteRef(id) => {
                                refs.0.insert(id.0);
                            }
                            InlineObject::EndnoteRef(id) => {
                                refs.1.insert(id.0);
                            }
                            InlineObject::Opaque { xml, .. } => scan(&xml.xml, refs),
                            _ => {}
                        }
                    }
                    for m in &p.markers {
                        if let MarkerKind::Opaque(op) = &m.kind {
                            scan(&op.xml, refs);
                        }
                    }
                }
            }
        }
    }
    let mut refs = (HashSet::new(), HashSet::new());
    blocks(&mut doc.body.blocks.iter().map(|b| &**b), &mut refs);
    for hf in &doc.headers_footers {
        blocks(&mut hf.story.blocks.iter().map(|b| &**b), &mut refs);
    }
    for n in doc.footnotes.iter().chain(doc.endnotes.iter()) {
        blocks(&mut n.story.blocks.iter().map(|b| &**b), &mut refs);
    }
    refs
}

/// docPr ids used in verbatim XML anywhere in the document.
fn opaque_docpr_ids(doc: &Document) -> Vec<u64> {
    fn scan(op: &OpaqueXml, out: &mut Vec<u64>) {
        if !op.xml.contains("docPr") {
            return;
        }
        let _ = dom::with_fragment(op, |d, _| {
            fn walk(e: &dom::Element<'_>, out: &mut Vec<u64>) {
                if e.is(NsId::WP, "docPr")
                    && let Some(v) = e
                        .attr(NsId::NONE, "id")
                        .and_then(|v| v.trim().parse::<u64>().ok())
                {
                    out.push(v);
                }
                for c in e.elems() {
                    walk(c, out);
                }
            }
            walk(&d.root, out);
        });
    }
    let mut out = Vec::new();
    fn blocks(bs: &mut dyn Iterator<Item = &Block>, out: &mut Vec<u64>) {
        for b in bs {
            match b {
                Block::Opaque(op) => scan(op, out),
                Block::Table(t) => {
                    for r in &t.rows {
                        for c in &r.cells {
                            blocks(&mut c.blocks.iter(), out);
                        }
                    }
                }
                Block::Paragraph(p) => {
                    for o in &p.objects {
                        if let InlineObject::Opaque { xml, .. } = o {
                            scan(xml, out);
                        }
                    }
                    for m in &p.markers {
                        if let MarkerKind::Opaque(op) = &m.kind {
                            scan(op, out);
                        }
                    }
                }
            }
        }
    }
    blocks(&mut doc.body.blocks.iter().map(|b| &**b), &mut out);
    for hf in &doc.headers_footers {
        blocks(&mut hf.story.blocks.iter().map(|b| &**b), &mut out);
    }
    for n in doc.footnotes.iter().chain(doc.endnotes.iter()) {
        blocks(&mut n.story.blocks.iter().map(|b| &**b), &mut out);
    }
    if let Some(bg) = &doc.package.background {
        scan(bg, &mut out);
    }
    out
}

/// Revision elements whose `w:id` must be unique in the document.
const REVISION_ELEMENTS: &[&str] = &[
    "ins",
    "del",
    "moveFrom",
    "moveTo",
    "rPrChange",
    "pPrChange",
    "sectPrChange",
    "tblPrChange",
    "tblPrExChange",
    "trPrChange",
    "tcPrChange",
    "tblGridChange",
    "numberingChange",
    "cellIns",
    "cellDel",
    "cellMerge",
];

/// Other ids a pasted copy of kept markup repeats, made unique across `parts` (in
/// order; the first occurrence keeps its id): content-control ids (`w:sdtPr/w:id`),
/// editing-permission ranges (`w:permStart`/`w:permEnd`, renumbered in pairs) and VML
/// shape ids (`o:spid`, and a shape `id` of the `_x0000_` form). A renamed shape's
/// references in the same `w:object` / `w:pict` (`o:OLEObject/@ShapeID`,
/// `w:control/@w:shapeid`) follow it, so a copied OLE object points at its own shape.
fn dedupe_markup_ids(parts: &mut [&mut String]) {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kind {
        Sdt,
        PermStart,
        PermEnd,
        Spid,
        ShapeId,
        /// `o:OLEObject/@ShapeID`, `w:control/@w:shapeid`.
        ShapeRef,
    }
    struct Hit {
        part: usize,
        range: std::ops::Range<usize>,
        kind: Kind,
        value: String,
        /// Index of the hit for the same element's `o:spid` (shape ids follow it).
        element: usize,
        /// Index of the enclosing `w:object` / `w:pict` (0 = none).
        container: usize,
    }
    let mut hits: Vec<Hit> = Vec::new();
    let mut element = 0usize;
    for (pi, xml) in parts.iter().enumerate() {
        if !xml.contains("<w:sdtPr")
            && !xml.contains("<w:perm")
            && !xml.contains("spid")
            && !xml.contains("_x0000_")
        {
            continue;
        }
        let Ok(d) = dom::parse(xml) else { continue };
        fn range_of(v: &str, src: &str) -> Option<std::ops::Range<usize>> {
            let start = (v.as_ptr() as usize).wrapping_sub(src.as_ptr() as usize);
            (start <= src.len() && start + v.len() <= src.len()).then(|| start..start + v.len())
        }
        fn walk(
            e: &dom::Element<'_>,
            in_sdt_pr: bool,
            container: usize,
            src: &str,
            pi: usize,
            element: &mut usize,
            hits: &mut Vec<Hit>,
        ) {
            *element += 1;
            let container = if e.is(NsId::W, "object") || e.is(NsId::W, "pict") {
                *element
            } else {
                container
            };
            let mut push = |a: &dom::Attr<'_>, kind: Kind| {
                let std::borrow::Cow::Borrowed(v) = &a.value else {
                    return;
                };
                if let Some(range) = range_of(v, src) {
                    hits.push(Hit {
                        part: pi,
                        range,
                        kind,
                        value: v.trim().to_owned(),
                        element: *element,
                        container,
                    });
                }
            };
            if e.ns == NsId::W {
                let kind = match e.local() {
                    "id" if in_sdt_pr => Some((Kind::Sdt, "val")),
                    "permStart" => Some((Kind::PermStart, "id")),
                    "permEnd" => Some((Kind::PermEnd, "id")),
                    "control" => Some((Kind::ShapeRef, "shapeid")),
                    _ => None,
                };
                if let Some((kind, attr)) = kind
                    && let Some(a) = e
                        .attrs
                        .iter()
                        .find(|a| a.ns == NsId::W && a.local() == attr)
                {
                    push(a, kind);
                }
            }
            if e.ns == NsId::V || e.ns == NsId::O {
                for a in &e.attrs {
                    if a.ns == NsId::O && a.local() == "spid" {
                        push(a, Kind::Spid);
                    } else if e.is(NsId::O, "OLEObject")
                        && a.ns == NsId::NONE
                        && a.local() == "ShapeID"
                    {
                        push(a, Kind::ShapeRef);
                    } else if a.ns == NsId::NONE
                        && a.local() == "id"
                        && e.ns == NsId::V
                        && e.local() != "shapetype"
                        && a.value.starts_with("_x0000_")
                    {
                        push(a, Kind::ShapeId);
                    }
                }
            }
            let sdt_pr = e.is(NsId::W, "sdtPr");
            for c in e.elems() {
                walk(c, sdt_pr, container, src, pi, element, hits);
            }
        }
        walk(&d.root, false, 0, d.src, pi, &mut element, &mut hits);
    }
    if hits.is_empty() {
        return;
    }
    let mut edits: Vec<(usize, std::ops::Range<usize>, String)> = Vec::new();
    // Content controls: signed 32-bit ids.
    {
        let ids: Vec<i64> = hits
            .iter()
            .filter(|h| h.kind == Kind::Sdt)
            .filter_map(|h| h.value.parse().ok())
            .collect();
        let mut pool = IdPool::new(1, i64::from(i32::MAX), 1, ids.iter().copied());
        let mut seen: HashSet<i64> = HashSet::new();
        for h in hits.iter().filter(|h| h.kind == Kind::Sdt) {
            let Ok(id) = h.value.parse::<i64>() else {
                continue;
            };
            pool.claim(id);
            if !seen.insert(id) {
                edits.push((h.part, h.range.clone(), pool.fresh().to_string()));
            }
        }
    }
    // Permission ranges: the n-th start with an id pairs with the n-th end with it.
    {
        let ids: Vec<i64> = hits
            .iter()
            .filter(|h| matches!(h.kind, Kind::PermStart | Kind::PermEnd))
            .filter_map(|h| h.value.parse().ok())
            .collect();
        let mut pool = IdPool::new(0, MAX_MARKUP_ID, 1, ids.iter().copied());
        for &id in &ids {
            pool.claim(id);
        }
        let mut starts: std::collections::HashMap<i64, Vec<i64>> = Default::default();
        let mut ends: std::collections::HashMap<i64, usize> = Default::default();
        for h in hits
            .iter()
            .filter(|h| matches!(h.kind, Kind::PermStart | Kind::PermEnd))
        {
            let Ok(id) = h.value.parse::<i64>() else {
                continue;
            };
            if h.kind == Kind::PermStart {
                let list = starts.entry(id).or_default();
                let new = if list.is_empty() { id } else { pool.fresh() };
                list.push(new);
                if new != id {
                    edits.push((h.part, h.range.clone(), new.to_string()));
                }
            } else {
                let n = ends.entry(id).or_insert(0);
                if let Some(&new) = starts.get(&id).and_then(|l| l.get(*n))
                    && new != id
                {
                    edits.push((h.part, h.range.clone(), new.to_string()));
                }
                *n += 1;
            }
        }
    }
    // VML shapes: `_x0000_s1026`-style ids.
    {
        let number = |v: &str| {
            v.strip_prefix("_x0000_")
                .map(|r| r.trim_start_matches(|c: char| c.is_ascii_alphabetic()))
                .and_then(|n| n.parse::<i64>().ok())
        };
        let mut next = hits
            .iter()
            .filter(|h| matches!(h.kind, Kind::Spid | Kind::ShapeId))
            .filter_map(|h| number(&h.value))
            .max()
            .unwrap_or(1024)
            + 1;
        // A new id of the same kind (`s` shapes, `i` inline pictures...).
        let renamed_like = |old: &str, n: i64| {
            let kind = old
                .strip_prefix("_x0000_")
                .and_then(|r| r.chars().next())
                .filter(char::is_ascii_alphabetic)
                .unwrap_or('s');
            format!("_x0000_{kind}{n}")
        };
        let mut seen: HashSet<String> = HashSet::new();
        // Element -> (old spid, new spid) for the shape id that repeats it.
        let mut renamed: std::collections::HashMap<usize, (String, String)> = Default::default();
        for h in hits.iter().filter(|h| h.kind == Kind::Spid) {
            if !seen.insert(h.value.clone()) {
                let new = renamed_like(&h.value, next);
                next += 1;
                edits.push((h.part, h.range.clone(), new.clone()));
                renamed.insert(h.element, (h.value.clone(), new));
            }
        }
        let mut shape_seen: HashSet<String> = HashSet::new();
        // (container, old shape id) -> new shape id, for the references that follow it.
        let mut shape_renamed: std::collections::HashMap<(usize, String), String> =
            Default::default();
        for h in hits.iter().filter(|h| h.kind == Kind::ShapeId) {
            let new = match renamed.get(&h.element) {
                Some((old, new)) if *old == h.value => Some(new.clone()),
                _ => (!shape_seen.insert(h.value.clone()) && !renamed.contains_key(&h.element))
                    .then(|| {
                        next += 1;
                        renamed_like(&h.value, next - 1)
                    }),
            };
            if let Some(new) = new {
                edits.push((h.part, h.range.clone(), new.clone()));
                if h.container != 0 {
                    shape_renamed.insert((h.container, h.value.clone()), new);
                }
            }
        }
        for h in hits.iter().filter(|h| h.kind == Kind::ShapeRef) {
            if let Some(new) = shape_renamed.get(&(h.container, h.value.clone())) {
                edits.push((h.part, h.range.clone(), new.clone()));
            }
        }
    }
    edits.sort_by_key(|(p, r, _)| (*p, std::cmp::Reverse(r.start)));
    for (p, r, v) in edits {
        if let Some(xml) = parts.get_mut(p)
            && r.end <= xml.len()
        {
            xml.replace_range(r, &v);
        }
    }
}

/// Give every revision element a unique `w:id` across `parts` (in order): the first
/// element keeps an id, later repeats get ids above every id in use.
fn dedupe_revision_ids(parts: &mut [&mut String]) {
    struct Hit {
        part: usize,
        range: std::ops::Range<usize>,
        id: i64,
    }
    let mut hits: Vec<Hit> = Vec::new();
    for (pi, xml) in parts.iter().enumerate() {
        if !xml.contains("Change ")
            && !xml.contains("<w:cell")
            && !xml.contains("<w:ins ")
            && !xml.contains("<w:del ")
            && !xml.contains("<w:move")
        {
            continue;
        }
        let Ok(d) = dom::parse(xml) else { continue };
        fn walk(e: &dom::Element<'_>, src: &str, pi: usize, hits: &mut Vec<Hit>) {
            if e.ns == NsId::W && REVISION_ELEMENTS.contains(&e.local()) {
                for a in &e.attrs {
                    if a.ns != NsId::W || a.local() != "id" {
                        continue;
                    }
                    let std::borrow::Cow::Borrowed(v) = &a.value else {
                        continue;
                    };
                    let Ok(id) = v.trim().parse::<i64>() else {
                        continue;
                    };
                    let start = (v.as_ptr() as usize).wrapping_sub(src.as_ptr() as usize);
                    if start <= src.len() && start + v.len() <= src.len() {
                        hits.push(Hit {
                            part: pi,
                            range: start..start + v.len(),
                            id,
                        });
                    }
                }
            }
            for c in e.elems() {
                walk(c, src, pi, hits);
            }
        }
        walk(&d.root, d.src, pi, &mut hits);
    }
    let mut seen: HashSet<i64> = HashSet::new();
    let mut pool = IdPool::new(0, MAX_MARKUP_ID, 1, hits.iter().map(|h| h.id));
    for h in &hits {
        pool.claim(h.id);
    }
    let mut edits: Vec<(usize, std::ops::Range<usize>, String)> = Vec::new();
    for h in &hits {
        if !seen.insert(h.id) {
            edits.push((h.part, h.range.clone(), pool.fresh().to_string()));
        }
    }
    edits.sort_by_key(|(p, r, _)| (*p, std::cmp::Reverse(r.start)));
    for (p, r, v) in edits {
        if let Some(xml) = parts.get_mut(p)
            && r.end <= xml.len()
        {
            xml.replace_range(r, &v);
        }
    }
}

/// Write a .docx package.
pub(crate) fn write_docx(doc: &Document) -> Result<Vec<u8>, DocxError> {
    // --- names that are taken ---------------------------------------------------------
    let mut reserved: HashSet<String> = HashSet::new();
    const FIXED: &[&str] = &[
        "[Content_Types].xml",
        "_rels/.rels",
        "docProps/core.xml",
        "docProps/app.xml",
        "word/document.xml",
        "word/styles.xml",
        "word/numbering.xml",
        "word/settings.xml",
        "word/webSettings.xml",
        "word/fontTable.xml",
        "word/theme/theme1.xml",
        "word/footnotes.xml",
        "word/endnotes.xml",
    ];
    for f in FIXED {
        reserved.insert(f.to_ascii_lowercase());
        reserved.insert(opc::rels_name(f).to_ascii_lowercase());
    }
    for p in &doc.package.parts {
        reserved.insert(p.name.to_ascii_lowercase());
        reserved.insert(opc::rels_name(&p.name).to_ascii_lowercase());
    }
    let mut hf_names = Vec::new();
    for hf in &doc.headers_footers {
        let base = match hf.kind {
            HfType::Header => "header",
            HfType::Footer => "footer",
        };
        let keep = hf.part_name.as_deref().filter(|n| {
            safe_part_name(n)
                && n.starts_with("word/")
                && !n[5..].contains('/')
                && !reserved.contains(&n.to_ascii_lowercase())
        });
        let name = match keep {
            Some(n) => n.to_owned(),
            None => (1..)
                .map(|i| format!("word/{base}{i}.xml"))
                .find(|n| !reserved.contains(&n.to_ascii_lowercase()))
                .unwrap_or_default(),
        };
        reserved.insert(name.to_ascii_lowercase());
        reserved.insert(opc::rels_name(&name).to_ascii_lowercase());
        hf_names.push(name);
    }

    // --- id allocators -----------------------------------------------------------------
    // Pictures in comment bodies share the id space; fresh ids start above theirs.
    let docpr_ids: Vec<u64> = opaque_docpr_ids(doc)
        .into_iter()
        .chain(
            crate::package::comment_docpr_ids(doc)
                .into_iter()
                .filter_map(|i| u64::try_from(i).ok()),
        )
        .collect();
    let mut rev_ids: Vec<i64> = Vec::new();
    let mut bookmark_ids: Vec<i64> = Vec::new();
    let mut anchored_comments: HashSet<i64> = HashSet::new();
    for_each_paragraph(doc, &mut |p| {
        for m in &p.markers {
            match &m.kind {
                MarkerKind::CommentStart { id }
                | MarkerKind::CommentEnd { id }
                | MarkerKind::CommentRef { id } => {
                    anchored_comments.insert(*id);
                }
                MarkerKind::BookmarkStart { id, .. } | MarkerKind::BookmarkEnd { id } => {
                    bookmark_ids.push(*id)
                }
                MarkerKind::Opaque(op) if op.xml.contains("bookmark") => {
                    if let Some(id) = crate::xml::fragment_attrs(op)
                        .iter()
                        .find(|(k, _)| k.ends_with(":id") || k == "id")
                        .and_then(|(_, v)| v.trim().parse::<i64>().ok())
                    {
                        bookmark_ids.push(id);
                    }
                }
                _ => {}
            }
        }
        rev_ids.extend(p.spans.iter().filter_map(|s| s.rev.as_ref()?.id));
        rev_ids.extend(p.mark_rev.as_ref().and_then(|r| r.id));
    });
    let mut sh = Shared {
        doc,
        empty_props: Arc::new(RunProps::default()),
        rpr_cache: HashMap::new(),
        reserved,
        image_names: HashMap::new(),
        images_written: Vec::new(),
        docpr: IdPool::new(
            1,
            MAX_DOCPR_ID,
            1,
            docpr_ids.iter().filter_map(|i| i64::try_from(*i).ok()),
        ),
        revs: IdPool::new(0, MAX_MARKUP_ID, 1, rev_ids),
        para_ids: HashSet::new(),
        bookmarks: IdPool::new(0, MAX_MARKUP_ID, 0, bookmark_ids),
        hf_names,
        comment_ids: comment_ids(doc),
    };

    // Comments whose text was deleted are not written (nor their extension entries).
    anchored_comments.extend(opaque_comment_ids(doc));
    let pruned: HashMap<String, Vec<u8>> =
        crate::package::pruned_comment_parts(doc, &anchored_comments)
            .into_iter()
            .map(|(n, b)| (n.to_ascii_lowercase(), b))
            .collect();

    let mut zip = ZipOut::new();
    let mut overrides: Vec<(String, String)> = Vec::new();
    let mut written: HashSet<String> = HashSet::new();
    let add_part = |zip: &mut ZipOut,
                    written: &mut HashSet<String>,
                    name: &str,
                    data: &[u8]|
     -> Result<(), DocxError> {
        if written.insert(name.to_ascii_lowercase()) {
            zip.add(name, data)?;
        }
        Ok(())
    };

    // --- the main document ----------------------------------------------------------------
    let main = "word/document.xml";
    let mut part = PartOut::new(main, &ns::DOC_ROOT, doc.package.doc_rels.clone());
    part.ns.seed(&doc.package.document_root_attrs);
    let write_numbering = parts::has_numbering(&doc.numbering);
    part.rels.add(ns::REL_STYLES, "styles.xml", false);
    if write_numbering {
        part.rels.add(ns::REL_NUMBERING, "numbering.xml", false);
    }
    part.rels.add(ns::REL_SETTINGS, "settings.xml", false);
    part.rels
        .add(ns::REL_WEB_SETTINGS, "webSettings.xml", false);
    part.rels.add(ns::REL_FONT_TABLE, "fontTable.xml", false);
    part.rels.add(ns::REL_THEME, "theme/theme1.xml", false);
    if !doc.footnotes.is_empty() {
        part.rels.add(ns::REL_FOOTNOTES, "footnotes.xml", false);
    }
    if !doc.endnotes.is_empty() {
        part.rels.add(ns::REL_ENDNOTES, "endnotes.xml", false);
    }
    for (i, hf) in doc.headers_footers.iter().enumerate() {
        let ty = match hf.kind {
            HfType::Header => ns::REL_HEADER,
            HfType::Footer => ns::REL_FOOTER,
        };
        let target = opc::relative_target(main, &sh.hf_names[i]);
        part.rels.add(ty, &target, false);
    }
    let mut body = String::new();
    {
        let blocks: Vec<&Block> = doc.body.blocks.iter().map(|b| &**b).collect();
        let mut sw = story::StoryWriter::new(&mut sh, &mut part, None);
        sw.story(&blocks, &mut body);
        let sect = sw.sect_string(&doc.final_section);
        body.push_str(&sect);
    }
    let mut prefix = String::new();
    if let Some(bg) = &doc.package.background {
        part.ns.emit(&mut prefix, bg);
    }
    let mut doc_xml = String::with_capacity(body.len() + 4096);
    doc_xml.push_str(crate::xml::DECL);
    doc_xml.push_str(&part.ns.root_start("w:document"));
    doc_xml.push_str(&prefix);
    doc_xml.push_str("<w:body>");
    doc_xml.push_str(&body);
    doc_xml.push_str("</w:body></w:document>");
    let main_ct = doc
        .package
        .raw_parts
        .get(conv::RAW_MAIN_CONTENT_TYPE)
        .and_then(|b| std::str::from_utf8(b).ok())
        .filter(|t| ns::MAIN_CONTENT_TYPES.contains(t))
        .unwrap_or(ns::CT_DOCUMENT_MAIN)
        .to_owned();

    // --- headers and footers -----------------------------------------------------------------
    let mut hf_out: Vec<(String, String, Vec<Relationship>, &'static str)> = Vec::new();
    for (i, hf) in doc.headers_footers.iter().enumerate() {
        let name = sh.hf_names[i].clone();
        let src = hf.part_name.clone().unwrap_or_else(|| name.clone());
        let preserved = kept_rels(doc, &src, &src, &name);
        let mut hp = PartOut::new(&name, &ns::HDR_ROOT, preserved);
        hp.ns.seed(&hf.root_attrs);
        let mut b = String::new();
        {
            let blocks: Vec<&Block> = hf.story.blocks.iter().map(|b| &**b).collect();
            let mut sw = story::StoryWriter::new(&mut sh, &mut hp, None);
            sw.story(&blocks, &mut b);
        }
        let (root, ct) = match hf.kind {
            HfType::Header => ("w:hdr", ns::CT_HEADER),
            HfType::Footer => ("w:ftr", ns::CT_FOOTER),
        };
        let mut xml = String::new();
        xml.push_str(crate::xml::DECL);
        xml.push_str(&hp.ns.root_start(root));
        xml.push_str(&b);
        xml.push_str("</");
        xml.push_str(root);
        xml.push('>');
        hf_out.push((name, xml, hp.rels.list, ct));
    }

    // --- footnotes and endnotes ----------------------------------------------------------------
    let note_refs = referenced_note_ids(doc);
    let mut notes_out: Vec<(String, String, Vec<Relationship>, &'static str)> = Vec::new();
    for (notes, kind, name, root, tag, ct) in [
        (
            &doc.footnotes,
            NoteKind::Footnote,
            "word/footnotes.xml",
            "w:footnotes",
            "w:footnote",
            ns::CT_FOOTNOTES,
        ),
        (
            &doc.endnotes,
            NoteKind::Endnote,
            "word/endnotes.xml",
            "w:endnotes",
            "w:endnote",
            ns::CT_ENDNOTES,
        ),
    ] {
        if notes.is_empty() {
            continue;
        }
        let preserved = kept_rels(doc, name, name, name);
        let mut np = PartOut::new(name, &ns::DOC_ROOT, preserved);
        let mut b = String::new();
        let used = match kind {
            NoteKind::Footnote => &note_refs.0,
            NoteKind::Endnote => &note_refs.1,
        };
        // A note whose reference was deleted goes with it (Word deletes the note with its
        // reference mark); separators and continuation notices always stay.
        for n in notes
            .iter()
            .filter(|n| n.special.is_some() || used.contains(&n.id.0))
        {
            let mut x = crate::xml::X::new();
            x.open(tag)
                .ao("w:type", n.special.as_deref())
                .an("w:id", n.id.0)
                .gt();
            b.push_str(&x.s);
            let blocks: Vec<&Block> = n.story.blocks.iter().map(|b| &**b).collect();
            let mut sw = story::StoryWriter::new(&mut sh, &mut np, Some(kind));
            sw.story(&blocks, &mut b);
            b.push_str("</");
            b.push_str(tag);
            b.push('>');
        }
        let mut xml = String::new();
        xml.push_str(crate::xml::DECL);
        xml.push_str(&np.ns.root_start(root));
        xml.push_str(&b);
        xml.push_str("</");
        xml.push_str(root);
        xml.push('>');
        notes_out.push((name.to_owned(), xml, np.rels.list, ct));
    }

    // --- picture ids in the comments part ----------------------------------------------------
    // After the stories have claimed theirs: a copied comment repeats its picture's id.
    let mut pruned = pruned;
    if let Some(name) = crate::package::comments_part_name(doc) {
        let key = name.to_ascii_lowercase();
        let bytes: Option<Vec<u8>> = match pruned.get(&key) {
            Some(b) => Some(b.clone()),
            None => doc
                .package
                .parts
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case(&name))
                .map(|p| p.data.to_vec()),
        };
        if let Some(b) = bytes
            && let Ok(text) = dom::decode_part(&b)
            && let Some(new) = crate::package::renumber_docpr(&text, &mut |id| {
                if u64::try_from(id).is_ok_and(|u| sh.claim_docpr(u)) {
                    id
                } else {
                    i64::try_from(sh.fresh_docpr()).unwrap_or(id)
                }
            })
        {
            pruned.insert(key, new.into_bytes());
        }
    }

    // --- revision ids unique across the story parts --------------------------------------
    // Verbatim property XML (w:rPrChange, w:pPrChange, w:sectPrChange, row and cell
    // revisions) keeps the ids it was read with; copies of it (paste) repeat them.
    {
        let mut xmls: Vec<&mut String> = vec![&mut doc_xml];
        xmls.extend(hf_out.iter_mut().map(|h| &mut h.1));
        xmls.extend(notes_out.iter_mut().map(|n| &mut n.1));
        dedupe_revision_ids(&mut xmls);
        dedupe_markup_ids(&mut xmls);
    }

    // --- other owned parts -------------------------------------------------------------------
    let styles_xml = parts::write_styles(&doc.styles);
    let numbering_xml = write_numbering.then(|| parts::write_numbering(&doc.numbering));
    let settings_xml = parts::write_settings(&doc.settings, body.as_bytes());
    let (theme_xml, theme_keep_rels) = parts::theme_bytes(&doc.theme);
    let font_table = doc
        .package
        .raw_parts
        .get(conv::RAW_FONT_TABLE)
        .map(|b| b.to_vec());
    let web_settings = doc
        .package
        .raw_parts
        .get(conv::RAW_WEB_SETTINGS)
        .map(|b| b.to_vec());
    let core_xml = parts::write_core(
        &doc.core,
        doc.package.raw_parts.get(conv::RAW_CORE).map(|b| &b[..]),
    );
    let app_xml = parts::write_app(doc);

    // --- package relationships -----------------------------------------------------------------
    let mut pkg = RelsOut::new(kept_rels(doc, conv::PACKAGE_RELS_KEY, "", ""));
    pkg.add(ns::REL_OFFICE_DOCUMENT, main, false);
    pkg.add(ns::REL_CORE_PROPERTIES, "docProps/core.xml", false);
    pkg.add(ns::REL_EXTENDED_PROPERTIES, "docProps/app.xml", false);

    // --- content types ---------------------------------------------------------------------------
    let mut defaults: Vec<(String, String)> = vec![
        ("rels".into(), ns::CT_RELS.into()),
        ("xml".into(), ns::CT_XML.into()),
    ];
    for (e, t) in &doc.package.content_type_defaults {
        if !defaults.iter().any(|(d, _)| d == e) {
            defaults.push((e.clone(), t.clone()));
        }
    }
    let mut image_overrides: Vec<(String, String)> = Vec::new();
    for (_, name) in &sh.images_written {
        let ext = opc::extension(name);
        if defaults.iter().any(|(d, _)| *d == ext) {
            continue;
        }
        match ns::image_content_type(&ext) {
            Some(t) => defaults.push((ext, t.to_owned())),
            None => image_overrides.push((name.clone(), "application/octet-stream".to_owned())),
        }
    }
    let default_of = |name: &str| {
        let ext = opc::extension(name);
        defaults
            .iter()
            .find(|(d, _)| *d == ext)
            .map(|(_, t)| t.clone())
    };
    overrides.push((main.to_owned(), main_ct));
    overrides.push(("word/styles.xml".into(), ns::CT_STYLES.into()));
    if numbering_xml.is_some() {
        overrides.push(("word/numbering.xml".into(), ns::CT_NUMBERING.into()));
    }
    overrides.push(("word/settings.xml".into(), ns::CT_SETTINGS.into()));
    overrides.push(("word/webSettings.xml".into(), ns::CT_WEB_SETTINGS.into()));
    for (name, _, _, ct) in hf_out.iter().chain(notes_out.iter()) {
        overrides.push((name.clone(), (*ct).to_owned()));
    }
    overrides.push(("word/fontTable.xml".into(), ns::CT_FONT_TABLE.into()));
    overrides.push(("word/theme/theme1.xml".into(), ns::CT_THEME.into()));
    overrides.push(("docProps/core.xml".into(), ns::CT_CORE.into()));
    overrides.push(("docProps/app.xml".into(), ns::CT_APP.into()));
    overrides.extend(image_overrides);
    let owned_names: HashSet<String> = overrides
        .iter()
        .map(|(n, _)| n.to_ascii_lowercase())
        .collect();
    for p in &doc.package.parts {
        if owned_names.contains(&p.name.to_ascii_lowercase()) || !safe_part_name(&p.name) {
            continue;
        }
        if default_of(&p.name).as_deref() != Some(p.content_type.as_str()) {
            overrides.push((p.name.clone(), p.content_type.clone()));
        }
    }

    // --- zip ---------------------------------------------------------------------------------------
    add_part(
        &mut zip,
        &mut written,
        "[Content_Types].xml",
        opc::write_content_types(&defaults, &overrides).as_bytes(),
    )?;
    add_part(
        &mut zip,
        &mut written,
        "_rels/.rels",
        opc::write_rels(&pkg.list).as_bytes(),
    )?;
    add_part(
        &mut zip,
        &mut written,
        "docProps/core.xml",
        core_xml.as_bytes(),
    )?;
    add_part(
        &mut zip,
        &mut written,
        "docProps/app.xml",
        app_xml.as_bytes(),
    )?;
    add_part(&mut zip, &mut written, main, doc_xml.as_bytes())?;
    add_part(
        &mut zip,
        &mut written,
        &opc::rels_name(main),
        opc::write_rels(&part.rels.list).as_bytes(),
    )?;
    let owned_with_kept_rels = |zip: &mut ZipOut,
                                written: &mut HashSet<String>,
                                name: &str,
                                data: &[u8],
                                keep: bool|
     -> Result<(), DocxError> {
        add_part(zip, written, name, data)?;
        if keep && let Some(r) = doc.package.part_rels.get(name) {
            add_part(zip, written, &opc::rels_name(name), r)?;
        }
        Ok(())
    };
    owned_with_kept_rels(
        &mut zip,
        &mut written,
        "word/styles.xml",
        styles_xml.as_bytes(),
        true,
    )?;
    if let Some(n) = &numbering_xml {
        owned_with_kept_rels(
            &mut zip,
            &mut written,
            "word/numbering.xml",
            n.as_bytes(),
            true,
        )?;
    }
    owned_with_kept_rels(
        &mut zip,
        &mut written,
        "word/settings.xml",
        settings_xml.as_bytes(),
        true,
    )?;
    match &web_settings {
        Some(b) => owned_with_kept_rels(&mut zip, &mut written, "word/webSettings.xml", b, true)?,
        None => owned_with_kept_rels(
            &mut zip,
            &mut written,
            "word/webSettings.xml",
            parts::default_web_settings().as_bytes(),
            false,
        )?,
    }
    match &font_table {
        Some(b) => owned_with_kept_rels(&mut zip, &mut written, "word/fontTable.xml", b, true)?,
        None => owned_with_kept_rels(
            &mut zip,
            &mut written,
            "word/fontTable.xml",
            parts::default_font_table().as_bytes(),
            false,
        )?,
    }
    owned_with_kept_rels(
        &mut zip,
        &mut written,
        "word/theme/theme1.xml",
        &theme_xml,
        theme_keep_rels,
    )?;
    for (name, xml, rels, _) in hf_out.iter().chain(notes_out.iter()) {
        add_part(&mut zip, &mut written, name, xml.as_bytes())?;
        if !rels.is_empty() {
            add_part(
                &mut zip,
                &mut written,
                &opc::rels_name(name),
                opc::write_rels(rels).as_bytes(),
            )?;
        }
    }
    for (id, name) in &sh.images_written {
        if let Some(img) = doc.images.get(ImageId(*id)) {
            add_part(&mut zip, &mut written, name, &img.bytes)?;
        }
    }
    for p in &doc.package.parts {
        if owned_names.contains(&p.name.to_ascii_lowercase()) || !safe_part_name(&p.name) {
            continue;
        }
        let data = pruned
            .get(&p.name.to_ascii_lowercase())
            .map_or(&p.data[..], Vec::as_slice);
        add_part(&mut zip, &mut written, &p.name, data)?;
        if let Some(r) = doc.package.part_rels.get(&p.name) {
            add_part(&mut zip, &mut written, &opc::rels_name(&p.name), r)?;
        }
    }
    zip.finish()
}
