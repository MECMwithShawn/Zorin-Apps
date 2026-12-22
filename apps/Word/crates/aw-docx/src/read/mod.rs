//! The reader: a .docx package becomes a [`Document`].
//!
//! Parts are found through relationships by *type*, never by fixed names. Parts we
//! model are parsed; everything else (comments, customXml, glossary, embeddings,
//! macros, ...) is kept byte-for-byte in `Document::package` with its relationships.

mod drawing;
mod parts;
mod props;
mod story;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use aw_model::*;

use crate::conv;
use crate::dom::{self, Dom};
use crate::ns::{self, NsId, RootNs};
use crate::opc::{self, ContentTypes, PartMap, Rel};
use crate::{DocxError, ReadReport};

pub(crate) use parts::{APP_NAME, APP_VERSION, normalize_app};

/// Colours and fonts of a theme part.
pub(crate) fn theme_from(d: &Dom<'_>, raw: &[u8]) -> Theme {
    parts::read_theme(d, raw)
}

/// The paragraph alignment a `w:jc` value maps to.
pub(crate) fn justify_of(v: &str) -> Justify {
    props::justify(v).0
}

/// Relationship bookkeeping for one story part while it is read.
pub(crate) struct PartState {
    pub name: String,
    pub rels: Vec<Rel>,
    /// Index of `rels` by id (the first relationship wins for a duplicated id).
    by_id: HashMap<String, usize>,
    /// Ids referenced from verbatim XML; those relationships are preserved.
    pub opaque_rels: HashSet<String>,
}

impl PartState {
    fn new(name: &str, rels: Vec<Rel>) -> Self {
        let mut by_id = HashMap::with_capacity(rels.len());
        for (i, r) in rels.iter().enumerate() {
            by_id.entry(r.id.clone()).or_insert(i);
        }
        Self {
            name: name.to_owned(),
            rels,
            by_id,
            opaque_rels: HashSet::new(),
        }
    }

    pub fn rel(&self, id: &str) -> Option<&Rel> {
        self.by_id.get(id).and_then(|i| self.rels.get(*i))
    }

    /// Keep the relationships verbatim XML refers to.
    pub fn keep_rels(&mut self, ids: &[String]) {
        for r in ids {
            if !self.opaque_rels.contains(r) {
                self.opaque_rels.insert(r.clone());
            }
        }
    }
}

/// Document-wide reading state.
pub(crate) struct Ctx<'p> {
    parts: &'p PartMap,
    pub report: ReadReport,
    pub images: ImageStore,
    image_ids: HashMap<String, ImageId>,
    /// Image parts (lower-case names) used by modelled `InlineImage`s.
    pub inline_image_parts: HashSet<String>,
    hf: Vec<(String, HfType)>,
    hf_ids: HashMap<String, HfId>,
    rp_cache: HashMap<RunProps, Arc<RunProps>>,
    empty: Arc<RunProps>,
}

impl<'p> Ctx<'p> {
    fn new(parts: &'p PartMap, report: ReadReport) -> Self {
        Self {
            parts,
            report,
            images: ImageStore::default(),
            image_ids: HashMap::new(),
            inline_image_parts: HashSet::new(),
            hf: Vec::new(),
            hf_ids: HashMap::new(),
            rp_cache: HashMap::new(),
            empty: Arc::new(RunProps::default()),
        }
    }

    /// Share identical run properties.
    pub fn intern(&mut self, rp: RunProps) -> Arc<RunProps> {
        if rp.is_empty() {
            return self.empty.clone();
        }
        if let Some(a) = self.rp_cache.get(&rp) {
            return a.clone();
        }
        let a = Arc::new(rp.clone());
        self.rp_cache.insert(rp, a.clone());
        a
    }

    pub fn empty_props(&self) -> Arc<RunProps> {
        self.empty.clone()
    }

    /// The image stored at `part`, added on first use.
    pub fn image(&mut self, part: &str) -> Option<ImageId> {
        let key = part.to_ascii_lowercase();
        if let Some(id) = self.image_ids.get(&key) {
            return Some(*id);
        }
        let bytes = self.parts.get(part)?;
        let name = self.parts.actual_name(part).unwrap_or(part).to_owned();
        let ext = opc::extension(&name);
        self.images.images.push(ImageEntry {
            bytes: Arc::from(bytes),
            ext,
            part_name: Some(name),
        });
        let id = ImageId(self.images.images.len() as u32 - 1);
        self.image_ids.insert(key, id);
        Some(id)
    }

    /// The header/footer id for a part, assigned on first reference.
    pub fn header_footer(&mut self, part: &str, t: HfType) -> Option<HfId> {
        let key = part.to_ascii_lowercase();
        if let Some(id) = self.hf_ids.get(&key) {
            return Some(*id);
        }
        self.parts.get(part)?;
        let name = self.parts.actual_name(part).unwrap_or(part).to_owned();
        let id = HfId(self.hf.len() as u32);
        self.hf.push((name, t));
        self.hf_ids.insert(key, id);
        Some(id)
    }
}

fn part_err(part: &str, e: DocxError) -> DocxError {
    match e {
        DocxError::Xml(m) => DocxError::Xml(format!("{part}: {m}")),
        other => other,
    }
}

fn parse_part_text<'a>(
    parts: &'a PartMap,
    name: &str,
) -> Result<std::borrow::Cow<'a, str>, DocxError> {
    // `xml` holds a part let in as media (by its name) to the XML limits.
    let bytes = parts
        .xml(name)?
        .ok_or_else(|| DocxError::NotDocx(format!("missing part {name}")))?;
    dom::decode_part(bytes).map_err(|e| part_err(name, e))
}

fn rels_of(parts: &PartMap, part: &str) -> Result<Vec<Rel>, DocxError> {
    let rn = opc::rels_name(part);
    match parts.get(&rn) {
        Some(b) => opc::parse_rels(b).map_err(|e| part_err(&rn, e)),
        None => Ok(Vec::new()),
    }
}

/// Root attributes worth keeping: declarations beyond the standard set, extra
/// `mc:Ignorable` prefixes, and other non-namespace attributes.
fn root_extras(d: &Dom<'_>, std: &RootNs) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut declared: Vec<&str> = Vec::new();
    for (p, n) in &d.root.decls {
        if p.is_empty() || std.decls.iter().any(|(q, _)| q == p) {
            continue;
        }
        declared.push(p);
        out.push((format!("xmlns:{p}"), d.uri(*n).to_owned()));
    }
    if let Some(ign) = d.root.attr(NsId::MC, "Ignorable") {
        let std_ign: Vec<&str> = std.ignorable.split_whitespace().collect();
        let extra: Vec<&str> = ign
            .split_whitespace()
            .filter(|p| !std_ign.contains(p) && declared.contains(p))
            .collect();
        if !extra.is_empty() {
            out.push(("mc:Ignorable".to_owned(), extra.join(" ")));
        }
    }
    let mut decls = Vec::new();
    for a in &d.root.attrs {
        if a.ns == NsId::MC || (a.ns == NsId::W && a.local() == "conformance") {
            continue;
        }
        let k = d.canon_attr(a, &mut decls);
        out.push((k, a.value.to_string()));
    }
    out
}

/// Relationship types whose relationships the writer regenerates.
const CONSUMED_DOC_REL_TYPES: &[&str] = &[
    ns::REL_STYLES,
    ns::REL_NUMBERING,
    ns::REL_SETTINGS,
    ns::REL_WEB_SETTINGS,
    ns::REL_FONT_TABLE,
    ns::REL_THEME,
    ns::REL_HEADER,
    ns::REL_FOOTER,
    ns::REL_FOOTNOTES,
    ns::REL_ENDNOTES,
    ns::REL_IMAGE,
    ns::REL_HYPERLINK,
];

/// Story-part relationships to keep: unknown types and anything verbatim XML uses.
fn preserved_story_rels(ps: &PartState) -> Vec<Rel> {
    ps.rels
        .iter()
        .filter(|r| {
            if ps.opaque_rels.contains(&r.id) {
                return true;
            }
            if r.rel_type == ns::REL_STYLES_WITH_EFFECTS {
                return false;
            }
            !CONSUMED_DOC_REL_TYPES.contains(&r.rel_type.as_str())
        })
        .cloned()
        .collect()
}

/// Rebase relationship targets from `from` to `to` and serialise them.
fn rebased_rels(rels: &[Rel], from: &str, to: &str) -> Vec<Relationship> {
    rels.iter()
        .map(|r| {
            let target = if r.external || from == to {
                r.target.clone()
            } else {
                opc::relative_target(to, &opc::resolve_target(from, &r.target))
            };
            Relationship {
                id: r.id.clone(),
                rel_type: r.rel_type.clone(),
                target,
                external: r.external,
            }
        })
        .collect()
}

/// Read a .docx package.
pub(crate) fn read_docx(bytes: &[u8]) -> Result<(Document, ReadReport), DocxError> {
    opc::sniff(bytes)?;
    let parts = opc::read_zip(bytes)?;
    let mut report = ReadReport::default();
    let ct = match parts.get("[Content_Types].xml") {
        Some(b) => ContentTypes::parse(b).map_err(|e| part_err("[Content_Types].xml", e))?,
        None => {
            report
                .warnings
                .push("The package has no [Content_Types].xml; content types were guessed.".into());
            ContentTypes::default()
        }
    };
    let pkg_rels = rels_of(&parts, "")?;
    let main = pkg_rels
        .iter()
        .filter(|r| r.rel_type == ns::REL_OFFICE_DOCUMENT && !r.external)
        .map(|r| opc::resolve_target("", &r.target))
        .find(|n| parts.get(n).is_some())
        .or_else(|| {
            parts
                .get("word/document.xml")
                .map(|_| "word/document.xml".to_owned())
        })
        .ok_or_else(|| DocxError::NotDocx("no main document part".into()))?;
    let main = parts.actual_name(&main).unwrap_or(&main).to_owned();
    let main_ct = ct.lookup(&main).map(str::to_owned);
    if let Some(t) = &main_ct
        && !ns::MAIN_CONTENT_TYPES.contains(&t.as_str())
    {
        if t.contains("spreadsheetml") || t.contains("presentationml") {
            return Err(DocxError::NotDocx(format!("the main part is {t}")));
        }
        report
            .warnings
            .push(format!("Unexpected main part content type {t}."));
    }
    let doc_rels = rels_of(&parts, &main)?;

    let mut owned: HashSet<String> = HashSet::new();
    let own = |owned: &mut HashSet<String>, name: &str| {
        owned.insert(name.to_ascii_lowercase());
        owned.insert(opc::rels_name(name).to_ascii_lowercase());
    };
    owned.insert("[content_types].xml".into());
    owned.insert("_rels/.rels".into());
    own(&mut owned, &main);

    let find = |ty: &str| -> Option<String> {
        doc_rels
            .iter()
            .filter(|r| r.rel_type == ty && !r.external)
            .map(|r| opc::resolve_target(&main, &r.target))
            .find(|n| parts.get(n).is_some())
            .map(|n| parts.actual_name(&n).unwrap_or(&n).to_owned())
    };
    let find_pkg = |ty: &str| -> Option<String> {
        pkg_rels
            .iter()
            .filter(|r| r.rel_type == ty && !r.external)
            .map(|r| opc::resolve_target("", &r.target))
            .find(|n| parts.get(n).is_some())
            .map(|n| parts.actual_name(&n).unwrap_or(&n).to_owned())
    };

    let mut package = Package::default();
    let mut raw_parts: BTreeMap<String, Arc<[u8]>> = BTreeMap::new();
    let mut part_rels: BTreeMap<String, Arc<[u8]>> = BTreeMap::new();
    // Targets of every relationship we keep (lower-case part names).
    let mut keep_targets: HashSet<String> = HashSet::new();

    // Owned non-story parts keep all their relationships (re-targeted to where the
    // writer puts the part).
    let keep_part_rels = |src: &str,
                          written: &str,
                          part_rels: &mut BTreeMap<String, Arc<[u8]>>,
                          keep: &mut HashSet<String>|
     -> Result<(), DocxError> {
        let rels = rels_of(&parts, src)?;
        if rels.is_empty() {
            return Ok(());
        }
        for r in rels.iter().filter(|r| !r.external) {
            keep.insert(opc::resolve_target(src, &r.target).to_ascii_lowercase());
        }
        let model = rebased_rels(&rels, src, written);
        part_rels.insert(
            written.to_owned(),
            Arc::from(opc::write_rels(&model).into_bytes()),
        );
        Ok(())
    };

    // --- styles, numbering, settings, theme, font table, web settings -----------
    let styles = match find(ns::REL_STYLES) {
        Some(n) => {
            own(&mut owned, &n);
            keep_part_rels(&n, "word/styles.xml", &mut part_rels, &mut keep_targets)?;
            let text = parse_part_text(&parts, &n)?;
            let d = dom::parse(&text).map_err(|e| part_err(&n, e))?;
            parts::read_styles(&d)
        }
        None => StyleSheet::default(),
    };
    let numbering = match find(ns::REL_NUMBERING) {
        Some(n) => {
            own(&mut owned, &n);
            keep_part_rels(&n, "word/numbering.xml", &mut part_rels, &mut keep_targets)?;
            let text = parse_part_text(&parts, &n)?;
            let d = dom::parse(&text).map_err(|e| part_err(&n, e))?;
            parts::read_numbering(&d)
        }
        None => Numbering::default(),
    };
    let settings = match find(ns::REL_SETTINGS) {
        Some(n) => {
            own(&mut owned, &n);
            keep_part_rels(&n, "word/settings.xml", &mut part_rels, &mut keep_targets)?;
            let text = parse_part_text(&parts, &n)?;
            let d = dom::parse(&text).map_err(|e| part_err(&n, e))?;
            parts::read_settings(&d)
        }
        None => Settings::default(),
    };
    let theme = match find(ns::REL_THEME) {
        Some(n) => {
            own(&mut owned, &n);
            keep_part_rels(
                &n,
                "word/theme/theme1.xml",
                &mut part_rels,
                &mut keep_targets,
            )?;
            let text = parse_part_text(&parts, &n)?;
            let d = dom::parse(&text).map_err(|e| part_err(&n, e))?;
            parts::read_theme(&d, text.as_bytes())
        }
        None => Theme::default(),
    };
    for (ty, key) in [
        (ns::REL_FONT_TABLE, conv::RAW_FONT_TABLE),
        (ns::REL_WEB_SETTINGS, conv::RAW_WEB_SETTINGS),
    ] {
        if let Some(n) = find(ty) {
            own(&mut owned, &n);
            keep_part_rels(&n, key, &mut part_rels, &mut keep_targets)?;
            let text = parse_part_text(&parts, &n)?;
            dom::parse(&text).map_err(|e| part_err(&n, e))?;
            raw_parts.insert(key.to_owned(), Arc::from(text.as_bytes()));
        }
    }
    for n in doc_rels
        .iter()
        .filter(|r| r.rel_type == ns::REL_STYLES_WITH_EFFECTS && !r.external)
        .map(|r| opc::resolve_target(&main, &r.target))
    {
        own(&mut owned, &n);
    }

    // --- core / app ---------------------------------------------------------------
    let mut core = CoreProps::default();
    if let Some(n) = find_pkg(ns::REL_CORE_PROPERTIES) {
        own(&mut owned, &n);
        let text = parse_part_text(&parts, &n)?;
        let d = dom::parse(&text).map_err(|e| part_err(&n, e))?;
        let (c, shell) = parts::read_core(&d);
        core = c;
        if let Some(s) = shell {
            raw_parts.insert(conv::RAW_CORE.to_owned(), Arc::from(s.into_bytes()));
        }
    }
    if let Some(n) = find_pkg(ns::REL_EXTENDED_PROPERTIES) {
        own(&mut owned, &n);
        let text = parse_part_text(&parts, &n)?;
        let d = dom::parse(&text).map_err(|e| part_err(&n, e))?;
        let (norm, found) = parts::normalize_app(&d, None, None, false);
        core.company = found.company;
        // 0 minutes is what a new document says too.
        core.total_time = found.total_time.filter(|t| *t > 0);
        raw_parts.insert(conv::RAW_APP.to_owned(), Arc::from(norm.into_bytes()));
    }

    // --- the main document ----------------------------------------------------------
    let mut ctx = Ctx::new(&parts, report);
    let text = parse_part_text(&parts, &main)?;
    let d = dom::parse(&text).map_err(|e| part_err(&main, e))?;
    if !d.root.is(NsId::W, "document") {
        return Err(DocxError::NotDocx(format!(
            "{main} is not a WordprocessingML document"
        )));
    }
    if d.root.wattr("conformance") == Some("strict") {
        ctx.report
            .warnings
            .push("This is a Strict Open XML document; it will be saved as Transitional.".into());
    }
    let mut ps = PartState::new(&main, doc_rels.clone());
    let (blocks, final_section) = {
        let mut sr = story::StoryReader::new(&mut ctx, &mut ps);
        match d.root.child(NsId::W, "body") {
            Some(body) => sr.story(&d, body),
            // Every story has at least one paragraph, as the written file will.
            None => (vec![Block::Paragraph(Paragraph::default())], None),
        }
    };
    if let Some(bg) = d.root.child(NsId::W, "background") {
        let op = d.opaque(bg, None);
        ps.keep_rels(&op.rel_ids);
        package.background = Some(op);
    }
    if parts::has_revisions(&d.root) {
        ctx.report.has_tracked_changes = true;
    }
    package.document_root_attrs = root_extras(&d, &ns::DOC_ROOT);
    drop(d);

    // Unreferenced header/footer relationships still become header/footer stories.
    for r in &doc_rels {
        let t = if r.rel_type == ns::REL_HEADER {
            HfType::Header
        } else if r.rel_type == ns::REL_FOOTER {
            HfType::Footer
        } else {
            continue;
        };
        if r.external {
            continue;
        }
        let target = opc::resolve_target(&main, &r.target);
        let _ = ctx.header_footer(&target, t);
    }

    // --- headers and footers ---------------------------------------------------------
    let mut headers_footers = Vec::new();
    let hf_list = ctx.hf.clone();
    for (name, kind) in hf_list {
        own(&mut owned, &name);
        let text = parse_part_text(&parts, &name)?;
        let d = dom::parse(&text).map_err(|e| part_err(&name, e))?;
        let mut hps = PartState::new(&name, rels_of(&parts, &name)?);
        let blocks = {
            let mut sr = story::StoryReader::new(&mut ctx, &mut hps);
            sr.story(&d, &d.root).0
        };
        if parts::has_revisions(&d.root) {
            ctx.report.has_tracked_changes = true;
        }
        let keep = preserved_story_rels(&hps);
        record_story_rels(&name, &keep, &mut part_rels, &mut keep_targets);
        headers_footers.push(HeaderFooter {
            kind,
            story: Story::from_blocks(blocks),
            part_name: Some(name.clone()),
            root_attrs: root_extras(&d, &ns::HDR_ROOT),
        });
    }

    // --- footnotes and endnotes ---------------------------------------------------------
    let notes_of = |ty: &str,
                    kind: NoteKind,
                    written: &str,
                    ctx: &mut Ctx<'_>,
                    owned: &mut HashSet<String>,
                    part_rels: &mut BTreeMap<String, Arc<[u8]>>,
                    keep_targets: &mut HashSet<String>|
     -> Result<Vec<Note>, DocxError> {
        let Some(name) = find(ty) else {
            return Ok(Vec::new());
        };
        own(owned, &name);
        let text = parse_part_text(&parts, &name)?;
        let d = dom::parse(&text).map_err(|e| part_err(&name, e))?;
        let mut nps = PartState::new(&name, rels_of(&parts, &name)?);
        let local = if kind == NoteKind::Footnote {
            "footnote"
        } else {
            "endnote"
        };
        let mut notes = Vec::new();
        {
            let mut sr = story::StoryReader::new(ctx, &mut nps);
            for n in d.root.elems().filter(|e| e.is(NsId::W, local)) {
                let Some(id) = n.wattr("id").and_then(props::num::<i32>) else {
                    continue;
                };
                let special = n
                    .wattr("type")
                    .filter(|t| *t != "normal")
                    .map(str::to_owned);
                sr.reset();
                let blocks = sr.story(&d, n).0;
                notes.push(Note {
                    id: NoteId(id),
                    kind,
                    special,
                    story: Story::from_blocks(blocks),
                });
            }
        }
        if parts::has_revisions(&d.root) {
            ctx.report.has_tracked_changes = true;
        }
        let keep = preserved_story_rels(&nps);
        let model = rebased_rels(&keep, &name, written);
        for r in keep.iter().filter(|r| !r.external) {
            keep_targets.insert(opc::resolve_target(&name, &r.target).to_ascii_lowercase());
        }
        if !model.is_empty() {
            part_rels.insert(
                written.to_owned(),
                Arc::from(opc::write_rels(&model).into_bytes()),
            );
        }
        Ok(notes)
    };
    let footnotes = notes_of(
        ns::REL_FOOTNOTES,
        NoteKind::Footnote,
        "word/footnotes.xml",
        &mut ctx,
        &mut owned,
        &mut part_rels,
        &mut keep_targets,
    )?;
    let endnotes = notes_of(
        ns::REL_ENDNOTES,
        NoteKind::Endnote,
        "word/endnotes.xml",
        &mut ctx,
        &mut owned,
        &mut part_rels,
        &mut keep_targets,
    )?;

    // --- relationships of the document and the package ---------------------------------
    let doc_keep = preserved_story_rels(&ps);
    for r in doc_keep.iter().filter(|r| !r.external) {
        keep_targets.insert(opc::resolve_target(&main, &r.target).to_ascii_lowercase());
    }
    if doc_keep.iter().any(|r| r.rel_type == ns::REL_COMMENTS) {
        ctx.report.has_comments = true;
    }
    package.doc_rels = rebased_rels(&doc_keep, &main, "word/document.xml");
    let mut signed = false;
    let pkg_keep: Vec<Rel> = pkg_rels
        .iter()
        .filter(|r| {
            if r.rel_type == ns::REL_DIGITAL_SIGNATURE_ORIGIN {
                signed = true;
                return false;
            }
            !matches!(
                r.rel_type.as_str(),
                ns::REL_OFFICE_DOCUMENT | ns::REL_CORE_PROPERTIES | ns::REL_EXTENDED_PROPERTIES
            )
        })
        .cloned()
        .collect();
    for r in pkg_keep.iter().filter(|r| !r.external) {
        keep_targets.insert(opc::resolve_target("", &r.target).to_ascii_lowercase());
    }
    if !pkg_keep.is_empty() {
        let model = rebased_rels(&pkg_keep, "", "");
        part_rels.insert(
            conv::PACKAGE_RELS_KEY.to_owned(),
            Arc::from(opc::write_rels(&model).into_bytes()),
        );
    }

    // --- passthrough parts -------------------------------------------------------------
    let is_sig = |n: &str| n.to_ascii_lowercase().starts_with("_xmlsignatures/");
    let mut candidates: Vec<String> = Vec::new();
    for name in parts.names() {
        let lower = name.to_ascii_lowercase();
        if owned.contains(&lower) || is_sig(name) || opc::rels_source(name).is_some() {
            if is_sig(name) {
                signed = true;
            }
            continue;
        }
        candidates.push(name.to_owned());
    }
    // Relationships of passthrough parts keep their targets alive too.
    for name in &candidates {
        if let Some(b) = parts.get(&opc::rels_name(name))
            && let Ok(rels) = opc::parse_rels(b)
        {
            for r in rels.iter().filter(|r| !r.external) {
                keep_targets.insert(opc::resolve_target(name, &r.target).to_ascii_lowercase());
            }
        }
    }
    for name in candidates {
        let lower = name.to_ascii_lowercase();
        if ctx.inline_image_parts.contains(&lower) && !keep_targets.contains(&lower) {
            continue;
        }
        let referenced = keep_targets.contains(&lower);
        let is_media = lower.starts_with("word/media/");
        if is_media && !referenced {
            // An orphaned image nobody points at: Word drops these too.
            continue;
        }
        let content_type = ct.lookup(&name).map(str::to_owned).unwrap_or_else(|| {
            if opc::extension(&name) == "xml" {
                ns::CT_XML.to_owned()
            } else {
                "application/octet-stream".to_owned()
            }
        });
        if content_type == "application/vnd.ms-office.vbaProject" {
            ctx.report.warnings.push(
                "This document contains macros. Axentra Word keeps them but never runs them."
                    .into(),
            );
        }
        if let Some(b) = parts.get(&opc::rels_name(&name)) {
            part_rels.insert(name.clone(), Arc::from(b));
        }
        let data: Arc<[u8]> = Arc::from(parts.get(&name).unwrap_or_default());
        package.parts.push(PassthroughPart {
            name,
            content_type,
            data,
        });
    }
    if signed {
        ctx.report
            .warnings
            .push("This document was digitally signed. The signature is removed when you save, because any change invalidates it.".into());
    }

    // --- content-type defaults, raw parts, report ------------------------------------------
    let image_exts: HashSet<String> = ctx.images.images.iter().map(|i| i.ext.clone()).collect();
    package.content_type_defaults = ct
        .defaults
        .iter()
        .filter(|(e, t)| {
            e != "rels"
                && e != "xml"
                && !(image_exts.contains(e) && ns::image_content_type(e) == Some(t.as_str()))
        })
        .cloned()
        .collect();
    if let Some(t) = &main_ct
        && t != ns::CT_DOCUMENT_MAIN
        && ns::MAIN_CONTENT_TYPES.contains(&t.as_str())
    {
        raw_parts.insert(
            conv::RAW_MAIN_CONTENT_TYPE.to_owned(),
            Arc::from(t.as_bytes()),
        );
    }
    package.raw_parts = raw_parts;
    package.part_rels = part_rels;
    let mut report = ctx.report;
    report.is_compatibility_mode = settings.compat_mode < 15;
    let doc = Document {
        body: Story::from_blocks(blocks),
        final_section: final_section.unwrap_or_else(SectionProps::letter),
        headers_footers,
        footnotes,
        endnotes,
        styles: Arc::new(styles),
        numbering: Arc::new(numbering),
        settings: Arc::new(settings),
        theme: Arc::new(theme),
        images: Arc::new(ctx.images),
        core: Arc::new(core),
        package: Arc::new(package),
    };
    for w in review_warnings(&doc) {
        if !report.warnings.contains(&w) {
            report.warnings.push(w);
        }
    }
    Ok((doc, report))
}

/// Info-bar warnings for review settings Axentra Word keeps but cannot honour: Track
/// Changes turned on, and editing restrictions (Restrict Editing). Edits are saved as
/// ordinary changes, so the user must know before editing.
pub(crate) fn review_warnings(doc: &Document) -> Vec<String> {
    let mut out = Vec::new();
    let protection = crate::package::document_protection(doc).filter(|p| p.enforced);
    let tracked_protection = protection
        .as_ref()
        .is_some_and(|p| p.edit == "trackedChanges");
    if tracked_protection {
        out.push(
            "This document is protected so that changes are tracked, but Axentra Word can't track changes. Your edits are saved untracked; the protection is kept."
                .to_owned(),
        );
    } else if doc.settings.track_revisions {
        out.push(
            "Track Changes is on in this document, but Axentra Word can't track changes yet. Your edits are saved untracked; the setting is kept."
                .to_owned(),
        );
    }
    if let Some(p) = protection.filter(|p| p.edit != "trackedChanges" && p.edit != "none") {
        let what = match p.edit.as_str() {
            "readOnly" => "read-only",
            "comments" => "comments only",
            "forms" => "filling in forms",
            other => other,
        };
        out.push(format!(
            "This document restricts editing ({what}). Axentra Word doesn't enforce the restriction; it is kept when you save."
        ));
    }
    out
}

fn record_story_rels(
    name: &str,
    keep: &[Rel],
    part_rels: &mut BTreeMap<String, Arc<[u8]>>,
    keep_targets: &mut HashSet<String>,
) {
    for r in keep.iter().filter(|r| !r.external) {
        keep_targets.insert(opc::resolve_target(name, &r.target).to_ascii_lowercase());
    }
    if !keep.is_empty() {
        let model = rebased_rels(keep, name, name);
        part_rels.insert(
            name.to_owned(),
            Arc::from(opc::write_rels(&model).into_bytes()),
        );
    }
}
