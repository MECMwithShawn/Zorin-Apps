//! Package-level helpers for other crates: comment bodies (the clipboard carries them
//! with their anchors), macro-enabled content (Save As .docx drops it), the main part's
//! content type, and the settings Word acts on that the model keeps verbatim
//! (document protection).
//!
//! The model keeps comment anchors as markers and `word/comments.xml` as a passthrough
//! part; these functions read and change that part without touching anything else.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use aw_model::{Document, PassthroughPart, Relationship};

use crate::conv;
use crate::dom::{self, Dom, Element};
use crate::ns::{self, NsId};
use crate::opc;
use crate::xml;

/// Content type of `word/comments.xml`.
pub const CT_COMMENTS: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml";
/// Relationship type of the VBA project part.
pub const REL_VBA_PROJECT: &str =
    "http://schemas.microsoft.com/office/2006/relationships/vbaProject";
/// Content type of the VBA project part.
pub const CT_VBA_PROJECT: &str = "application/vnd.ms-office.vbaProject";

/// One comment (`w:comment`), verbatim, with the namespace declarations it needs
/// from its part's root, so it can move into another comments part unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommentBody {
    pub id: i64,
    pub xml: String,
}

/// Index into `doc.package.parts` of the comments part the document points at.
fn comments_part(doc: &Document) -> Option<usize> {
    let rel = doc
        .package
        .doc_rels
        .iter()
        .find(|r| r.rel_type == ns::REL_COMMENTS && !r.external)?;
    let name = opc::resolve_target("word/document.xml", &rel.target);
    doc.package
        .parts
        .iter()
        .position(|p| p.name.eq_ignore_ascii_case(&name))
}

fn comment_id(e: &Element<'_>) -> Option<i64> {
    e.wattr("id").and_then(|v| v.trim().parse::<i64>().ok())
}

/// Ids of the comments defined in the document's comments part.
pub fn comment_ids(doc: &Document) -> BTreeSet<i64> {
    let Some(i) = comments_part(doc) else {
        return BTreeSet::new();
    };
    let Ok(text) = dom::decode_part(&doc.package.parts[i].data) else {
        return BTreeSet::new();
    };
    let Ok(d) = dom::parse(&text) else {
        return BTreeSet::new();
    };
    d.root
        .elems()
        .filter(|e| e.is(NsId::W, "comment"))
        .filter_map(comment_id)
        .collect()
}

/// The comments with these ids (all comments when `ids` is `None`), in part order.
pub fn comment_bodies(doc: &Document, ids: Option<&BTreeSet<i64>>) -> Vec<CommentBody> {
    let Some(i) = comments_part(doc) else {
        return Vec::new();
    };
    let Ok(text) = dom::decode_part(&doc.package.parts[i].data) else {
        return Vec::new();
    };
    let Ok(d) = dom::parse(&text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in d.root.elems().filter(|e| e.is(NsId::W, "comment")) {
        let Some(id) = comment_id(e) else { continue };
        if ids.is_some_and(|s| !s.contains(&id)) {
            continue;
        }
        let op = d.opaque(e, None);
        out.push(CommentBody {
            id,
            xml: xml::inject_decls(&op.xml, &op.ns),
        });
    }
    out
}

/// Rewrite one start tag: attributes named in `remove` are dropped and `set` replaces
/// (or adds) one attribute value. `tag` is the verbatim `<name ...>` / `<name .../>`.
fn edit_start_tag(tag: &str, remove: &[&str], set: Option<(&str, &str)>) -> String {
    let body = tag.trim_start_matches('<');
    let (inner, close) = if let Some(b) = body.strip_suffix("/>") {
        (b, "/>")
    } else {
        (body.strip_suffix('>').unwrap_or(body), ">")
    };
    let name_end = inner
        .find(|c: char| c.is_whitespace())
        .unwrap_or(inner.len());
    let name = &inner[..name_end];
    let mut rest = &inner[name_end..];
    let mut attrs: Vec<(String, String)> = Vec::new();
    loop {
        rest = rest.trim_start();
        let Some(eq) = rest.find('=') else { break };
        let key = rest[..eq].trim().to_owned();
        let after = rest[eq + 1..].trim_start();
        let Some(q) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            break;
        };
        let Some(end) = after[1..].find(q) else { break };
        let raw = after[1..1 + end].to_owned();
        attrs.push((key, raw));
        rest = &after[end + 2..];
    }
    let mut out = String::with_capacity(tag.len() + 16);
    out.push('<');
    out.push_str(name);
    let mut set_done = false;
    for (k, v) in &attrs {
        if remove.contains(&k.as_str()) {
            continue;
        }
        out.push(' ');
        out.push_str(k);
        out.push_str("=\"");
        match set {
            Some((sk, sv)) if sk == k => {
                xml::esc_attr_into(&mut out, sv);
                set_done = true;
            }
            // Raw values are already escaped; only a `"` inside a single-quoted value
            // needs escaping once it is double-quoted.
            _ => out.push_str(&v.replace('"', "&quot;")),
        }
        out.push('"');
    }
    if let Some((sk, sv)) = set
        && !set_done
    {
        out.push(' ');
        out.push_str(sk);
        out.push_str("=\"");
        xml::esc_attr_into(&mut out, sv);
        out.push('"');
    }
    out.push_str(close);
    out
}

impl CommentBody {
    /// The same comment under another id. A copy (`fresh_paragraph_ids`) also drops the
    /// `w14:paraId`/`w14:textId` of its paragraphs: they must be unique in the document,
    /// and the extended comment parts key the original's state by them.
    pub fn renumbered(&self, id: i64, fresh_paragraph_ids: bool) -> CommentBody {
        let Ok(d) = dom::parse(&self.xml) else {
            return self.clone();
        };
        let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
        let root = &d.root;
        let id_q = root
            .attrs
            .iter()
            .find(|a| (a.ns == NsId::W || a.ns == NsId::NONE) && a.local() == "id")
            .map(|a| a.qname.to_string())
            .unwrap_or_else(|| format!("{}:id", root.prefix()));
        let idv = id.to_string();
        let mut root_remove: Vec<String> = Vec::new();
        if fresh_paragraph_ids {
            root_remove.extend(para_id_attrs(root));
        }
        let rr: Vec<&str> = root_remove.iter().map(String::as_str).collect();
        edits.push((
            root.range.start..root.start_tag_end,
            edit_start_tag(d.raw_start_tag(root), &rr, Some((&id_q, &idv))),
        ));
        if fresh_paragraph_ids {
            fn walk(
                d: &Dom<'_>,
                e: &Element<'_>,
                edits: &mut Vec<(std::ops::Range<usize>, String)>,
            ) {
                for c in e.elems() {
                    let remove = para_id_attrs(c);
                    if !remove.is_empty() {
                        let r: Vec<&str> = remove.iter().map(String::as_str).collect();
                        edits.push((
                            c.range.start..c.start_tag_end,
                            edit_start_tag(d.raw_start_tag(c), &r, None),
                        ));
                    }
                    walk(d, c, edits);
                }
            }
            walk(&d, root, &mut edits);
        }
        edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
        let mut xml = self.xml.clone();
        for (r, s) in edits {
            if r.end <= xml.len() && xml.is_char_boundary(r.start) && xml.is_char_boundary(r.end) {
                xml.replace_range(r, &s);
            }
        }
        CommentBody { id, xml }
    }
}

impl CommentBody {
    /// The same comment under another id, its paragraphs' `w14:paraId`s replaced by
    /// `fresh(old)` (they must be unique in the document; the extended comment parts key
    /// a comment's reply link and done state by its last paragraph's id) and their
    /// `w14:textId`s dropped.
    pub fn renumbered_with_para_ids(
        &self,
        id: i64,
        fresh: &mut dyn FnMut(&str) -> String,
    ) -> CommentBody {
        let renumbered = self.renumbered(id, false);
        let Ok(d) = dom::parse(&renumbered.xml) else {
            return renumbered;
        };
        let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
        fn walk(
            d: &Dom<'_>,
            e: &Element<'_>,
            fresh: &mut dyn FnMut(&str) -> String,
            edits: &mut Vec<(std::ops::Range<usize>, String)>,
        ) {
            let para = e
                .attrs
                .iter()
                .find(|a| a.ns == NsId::W14 && a.local() == "paraId");
            let text: Vec<String> = e
                .attrs
                .iter()
                .filter(|a| a.ns == NsId::W14 && a.local() == "textId")
                .map(|a| a.qname.to_string())
                .collect();
            if para.is_some() || !text.is_empty() {
                let r: Vec<&str> = text.iter().map(String::as_str).collect();
                let new = para.map(|a| (a.qname.to_string(), fresh(&a.value)));
                edits.push((
                    e.range.start..e.start_tag_end,
                    edit_start_tag(
                        d.raw_start_tag(e),
                        &r,
                        new.as_ref().map(|(k, v)| (k.as_str(), v.as_str())),
                    ),
                ));
            }
            for c in e.elems() {
                walk(d, c, fresh, edits);
            }
        }
        for c in d.root.elems() {
            walk(&d, c, fresh, &mut edits);
        }
        edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
        let mut xml = renumbered.xml.clone();
        for (r, s) in edits {
            if r.end <= xml.len() && xml.is_char_boundary(r.start) && xml.is_char_boundary(r.end) {
                xml.replace_range(r, &s);
            }
        }
        CommentBody { id, xml }
    }
}

/// What commentsExtended records about a comment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommentState {
    /// The comment this one replies to.
    pub parent: Option<i64>,
    /// Resolved ("done").
    pub done: bool,
}

/// Each comment's last paragraph id (the key of its commentsExtended entry).
fn comment_last_para_ids(doc: &Document) -> BTreeMap<i64, String> {
    let mut out = BTreeMap::new();
    let Some(ci) = comments_part(doc) else {
        return out;
    };
    let Ok(ct) = dom::decode_part(&doc.package.parts[ci].data) else {
        return out;
    };
    let Ok(cd) = dom::parse(&ct) else {
        return out;
    };
    for e in cd.root.elems().filter(|e| e.is(NsId::W, "comment")) {
        let Some(id) = comment_id(e) else { continue };
        let last = e
            .elems()
            .filter(|p| p.is(NsId::W, "p"))
            .filter_map(|p| {
                p.attrs
                    .iter()
                    .find(|a| a.ns == NsId::W14 && a.local() == "paraId")
                    .map(|a| a.value.to_ascii_uppercase())
            })
            .last();
        if let Some(pid) = last {
            out.insert(id, pid);
        }
    }
    out
}

/// Every `w14:paraId` used in the comments part and in commentsExtended (a new one must
/// differ from all of them).
pub fn comment_para_ids(doc: &Document) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = BTreeSet::new();
    for part in [comments_part(doc), part_by_rel(doc, REL_COMMENTS_EXTENDED)]
        .into_iter()
        .flatten()
    {
        let Ok(t) = dom::decode_part(&doc.package.parts[part].data) else {
            continue;
        };
        let Ok(d) = dom::parse(&t) else { continue };
        fn walk(e: &Element<'_>, out: &mut BTreeSet<String>) {
            for a in &e.attrs {
                if matches!(a.local(), "paraId" | "paraIdParent") {
                    out.insert(a.value.to_ascii_uppercase());
                }
            }
            for c in e.elems() {
                walk(c, out);
            }
        }
        walk(&d.root, &mut out);
    }
    out
}

/// Reply links and done flags of the document's comments (from commentsExtended).
pub fn comment_states(doc: &Document) -> BTreeMap<i64, CommentState> {
    let mut out = BTreeMap::new();
    let Some(xi) = part_by_rel(doc, REL_COMMENTS_EXTENDED) else {
        return out;
    };
    let Ok(xt) = dom::decode_part(&doc.package.parts[xi].data) else {
        return out;
    };
    let Ok(xd) = dom::parse(&xt) else {
        return out;
    };
    let by_para: BTreeMap<String, i64> = comment_last_para_ids(doc)
        .into_iter()
        .map(|(id, p)| (p, id))
        .collect();
    for e in xd.root.elems().filter(|e| e.local() == "commentEx") {
        let Some(&id) = attr_local(e, "paraId").and_then(|p| by_para.get(&p.to_ascii_uppercase()))
        else {
            continue;
        };
        let parent = attr_local(e, "paraIdParent")
            .and_then(|p| by_para.get(&p.to_ascii_uppercase()))
            .copied()
            .filter(|&p| p != id);
        let done = attr_local(e, "done").is_some_and(|v| matches!(v.trim(), "1" | "true" | "on"));
        out.insert(id, CommentState { parent, done });
    }
    out
}

/// Record reply links and done flags for comments of the comments part, in
/// commentsExtended (created, with its relationship, when missing). Comments whose last
/// paragraph has no `w14:paraId`, and parents without one, are left out.
pub fn add_comment_states(doc: &mut Document, states: &BTreeMap<i64, CommentState>) {
    if states.is_empty() {
        return;
    }
    let paras = comment_last_para_ids(doc);
    let mut add = String::new();
    for (id, st) in states {
        let Some(pid) = paras.get(id) else { continue };
        add.push_str("<w15:commentEx w15:paraId=\"");
        add.push_str(pid);
        add.push('"');
        if let Some(parent) = st.parent.and_then(|p| paras.get(&p)) {
            add.push_str(" w15:paraIdParent=\"");
            add.push_str(parent);
            add.push('"');
        }
        add.push_str(if st.done {
            " w15:done=\"1\"/>"
        } else {
            " w15:done=\"0\"/>"
        });
    }
    if add.is_empty() {
        return;
    }
    if let Some(xi) = part_by_rel(doc, REL_COMMENTS_EXTENDED) {
        let Ok(text) = dom::decode_part(&doc.package.parts[xi].data) else {
            return;
        };
        let Ok(d) = dom::parse(&text) else { return };
        let root = &d.root;
        // The root may use another prefix for the w15 namespace: declare ours locally.
        let add = add.replacen(
            "<w15:commentEx ",
            &format!("<w15:commentEx xmlns:w15=\"{}\" ", ns::W15),
            usize::MAX,
        );
        let mut s = String::with_capacity(text.len() + add.len());
        if root.is_empty_tag() {
            let tag = d.raw_start_tag(root);
            s.push_str(&text[..root.range.start]);
            s.push_str(tag.trim_end_matches("/>").trim_end());
            s.push('>');
            s.push_str(&add);
            s.push_str("</");
            s.push_str(&root.qname);
            s.push('>');
            s.push_str(&text[root.range.end..]);
        } else {
            let end_tag = text[..root.range.end].rfind("</").unwrap_or(root.range.end);
            s.push_str(&text[..end_tag]);
            s.push_str(&add);
            s.push_str(&text[end_tag..]);
        }
        let pkg = Arc::make_mut(&mut doc.package);
        pkg.parts[xi].data = Arc::from(s.into_bytes());
        return;
    }
    let taken = |n: &str| {
        doc.package
            .parts
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(n))
    };
    let name = (0..)
        .map(|i| {
            if i == 0 {
                "word/commentsExtended.xml".to_owned()
            } else {
                format!("word/commentsExtended{i}.xml")
            }
        })
        .find(|n| !taken(n))
        .unwrap_or_default();
    let mut text = String::from(xml::DECL);
    text.push_str("<w15:commentsEx xmlns:w15=\"");
    text.push_str(ns::W15);
    text.push_str("\">");
    text.push_str(&add);
    text.push_str("</w15:commentsEx>");
    let rid = fresh_doc_rel_id(doc, "rIdAxCx");
    let pkg = Arc::make_mut(&mut doc.package);
    pkg.parts.push(PassthroughPart {
        name: name.clone(),
        content_type: CT_COMMENTS_EXTENDED.to_owned(),
        data: Arc::from(text.into_bytes()),
    });
    pkg.doc_rels.push(Relationship {
        id: rid,
        rel_type: REL_COMMENTS_EXTENDED.to_owned(),
        target: name.trim_start_matches("word/").to_owned(),
        external: false,
    });
}

/// Content type of commentsExtended.
pub const CT_COMMENTS_EXTENDED: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.commentsExtended+xml";

fn para_id_attrs(e: &Element<'_>) -> Vec<String> {
    e.attrs
        .iter()
        .filter(|a| a.ns == NsId::W14 && matches!(a.local(), "paraId" | "textId"))
        .map(|a| a.qname.to_string())
        .collect()
}

/// A fresh relationship id for document.xml.
fn fresh_doc_rel_id(doc: &Document, stem: &str) -> String {
    (1..)
        .map(|i| format!("{stem}{i}"))
        .find(|id| !doc.package.doc_rels.iter().any(|r| r.id == *id))
        .unwrap_or_else(|| stem.to_owned())
}

/// Add comments to the document's comments part (created when missing). Each body
/// keeps the id it carries; callers renumber first (see [`CommentBody::renumbered`]).
pub fn add_comments(doc: &mut Document, bodies: &[CommentBody]) {
    if bodies.is_empty() {
        return;
    }
    let mut add = String::new();
    for b in bodies {
        add.push_str(&b.xml);
    }
    if let Some(i) = comments_part(doc) {
        let old = doc.package.parts[i].data.clone();
        let Ok(text) = dom::decode_part(&old) else {
            return;
        };
        let new_text = match dom::parse(&text) {
            Ok(d) if d.root.is(NsId::W, "comments") => {
                let root = &d.root;
                let mut s = String::with_capacity(text.len() + add.len());
                if root.is_empty_tag() {
                    let tag = d.raw_start_tag(root);
                    s.push_str(&text[..root.range.start]);
                    s.push_str(tag.trim_end_matches("/>").trim_end());
                    s.push('>');
                    s.push_str(&add);
                    s.push_str("</");
                    s.push_str(&root.qname);
                    s.push('>');
                    s.push_str(&text[root.range.end..]);
                } else {
                    let end_tag = text[..root.range.end].rfind("</").unwrap_or(root.range.end);
                    s.push_str(&text[..end_tag]);
                    s.push_str(&add);
                    s.push_str(&text[end_tag..]);
                }
                s
            }
            _ => return,
        };
        let pkg = Arc::make_mut(&mut doc.package);
        pkg.parts[i].data = Arc::from(new_text.into_bytes());
        return;
    }
    // A new comments part.
    let taken = |n: &str| {
        doc.package
            .parts
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(n))
    };
    let name = (0..)
        .map(|i| {
            if i == 0 {
                "word/comments.xml".to_owned()
            } else {
                format!("word/comments{i}.xml")
            }
        })
        .find(|n| !taken(n))
        .unwrap_or_default();
    let mut text = String::from(xml::DECL);
    text.push_str("<w:comments xmlns:w=\"");
    text.push_str(ns::W);
    text.push_str("\">");
    text.push_str(&add);
    text.push_str("</w:comments>");
    let id = fresh_doc_rel_id(doc, "rIdAxC");
    let pkg = Arc::make_mut(&mut doc.package);
    pkg.parts.push(PassthroughPart {
        name: name.clone(),
        content_type: CT_COMMENTS.to_owned(),
        data: Arc::from(text.into_bytes()),
    });
    pkg.doc_rels.push(Relationship {
        id,
        rel_type: ns::REL_COMMENTS.to_owned(),
        target: name.trim_start_matches("word/").to_owned(),
        external: false,
    });
}

/// Relationship types of the parts that extend comments (keyed by paragraph id).
const REL_COMMENTS_EXTENDED: &str =
    "http://schemas.microsoft.com/office/2011/relationships/commentsExtended";
const REL_COMMENTS_IDS: &str =
    "http://schemas.microsoft.com/office/2016/09/relationships/commentsIds";
const REL_COMMENTS_EXTENSIBLE: &str =
    "http://schemas.microsoft.com/office/2018/08/relationships/commentsExtensible";

/// `text` without the given byte ranges (sorted, disjoint).
fn without_ranges(text: &str, ranges: &[std::ops::Range<usize>]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for r in ranges {
        if r.start < at || r.end > text.len() {
            continue;
        }
        out.push_str(&text[at..r.start]);
        at = r.end;
    }
    out.push_str(&text[at..]);
    out
}

/// The part a document relationship of type `rel_type` points at.
fn part_by_rel(doc: &Document, rel_type: &str) -> Option<usize> {
    let rel = doc
        .package
        .doc_rels
        .iter()
        .find(|r| r.rel_type == rel_type && !r.external)?;
    let name = opc::resolve_target("word/document.xml", &rel.target);
    doc.package
        .parts
        .iter()
        .position(|p| p.name.eq_ignore_ascii_case(&name))
}

fn attr_local<'a>(e: &'a Element<'_>, local: &str) -> Option<&'a str> {
    e.attrs
        .iter()
        .find(|a| a.local() == local)
        .map(|a| &*a.value)
}

/// Replies: comment id -> the id of the comment it answers (`w15:paraIdParent` in
/// commentsExtended, keyed by the `w14:paraId` of a comment's last paragraph).
pub fn comment_parents(doc: &Document) -> BTreeMap<i64, i64> {
    comment_states(doc)
        .into_iter()
        .filter_map(|(id, s)| s.parent.map(|p| (id, p)))
        .collect()
}

/// Comments whose anchors an edit deleted (see [`conv::RAW_DELETED_COMMENTS`]).
pub fn deleted_comments(doc: &Document) -> BTreeSet<i64> {
    doc.package
        .raw_parts
        .get(conv::RAW_DELETED_COMMENTS)
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(|s| s.split(',').filter_map(|v| v.trim().parse().ok()).collect())
        .unwrap_or_default()
}

/// Record which comments lost their anchors to an edit.
pub fn set_deleted_comments(doc: &mut Document, ids: &BTreeSet<i64>) {
    if ids.is_empty()
        && !doc
            .package
            .raw_parts
            .contains_key(conv::RAW_DELETED_COMMENTS)
    {
        return;
    }
    let pkg = Arc::make_mut(&mut doc.package);
    if ids.is_empty() {
        pkg.raw_parts.remove(conv::RAW_DELETED_COMMENTS);
    } else {
        let v: Vec<String> = ids.iter().map(i64::to_string).collect();
        pkg.raw_parts.insert(
            conv::RAW_DELETED_COMMENTS.to_owned(),
            Arc::from(v.join(",").into_bytes()),
        );
    }
}

/// The comments part (and its extension parts) without the comments an edit deleted
/// the anchors of: Word deletes a comment together with the text it was on, so a saved
/// file holds no orphaned comment. Comments that were unanchored in the file as read
/// are left alone. Returns `(part name, new bytes)` for each changed part.
pub(crate) fn pruned_comment_parts(
    doc: &Document,
    anchored: &std::collections::HashSet<i64>,
) -> Vec<(String, Vec<u8>)> {
    let deleted = deleted_comments(doc);
    if deleted.iter().all(|id| anchored.contains(id)) {
        return Vec::new();
    }
    let Some(ci) = comments_part(doc) else {
        return Vec::new();
    };
    let part = &doc.package.parts[ci];
    let Ok(text) = dom::decode_part(&part.data) else {
        return Vec::new();
    };
    let Ok(d) = dom::parse(&text) else {
        return Vec::new();
    };
    let mut ranges = Vec::new();
    let mut para_ids: BTreeSet<String> = BTreeSet::new();
    for e in d.root.elems().filter(|e| e.is(NsId::W, "comment")) {
        let Some(id) = comment_id(e) else { continue };
        if anchored.contains(&id) || !deleted.contains(&id) {
            continue;
        }
        ranges.push(e.range.clone());
        fn walk(e: &Element<'_>, out: &mut BTreeSet<String>) {
            for c in e.elems() {
                if let Some(v) = c
                    .attrs
                    .iter()
                    .find(|a| a.ns == NsId::W14 && a.local() == "paraId")
                {
                    out.insert(v.value.to_ascii_uppercase());
                }
                walk(c, out);
            }
        }
        walk(e, &mut para_ids);
    }
    if ranges.is_empty() {
        return Vec::new();
    }
    let mut out = vec![(
        part.name.clone(),
        without_ranges(&text, &ranges).into_bytes(),
    )];
    // Extension parts: commentsExtended and commentsIds by paragraph id, then
    // commentsExtensible by the durable ids commentsIds gave those paragraphs.
    let mut durable: BTreeSet<String> = BTreeSet::new();
    for (rel, element, key) in [
        (REL_COMMENTS_EXTENDED, "commentEx", "paraId"),
        (REL_COMMENTS_IDS, "commentId", "paraId"),
        (REL_COMMENTS_EXTENSIBLE, "commentExtensible", "durableId"),
    ] {
        let Some(pi) = part_by_rel(doc, rel) else {
            continue;
        };
        let p = &doc.package.parts[pi];
        let Ok(t) = dom::decode_part(&p.data) else {
            continue;
        };
        let Ok(x) = dom::parse(&t) else { continue };
        let mut rs = Vec::new();
        for e in x.root.elems().filter(|e| e.local() == element) {
            let Some(v) = attr_local(e, key).map(str::to_ascii_uppercase) else {
                continue;
            };
            let gone = if key == "paraId" {
                para_ids.contains(&v)
            } else {
                durable.contains(&v)
            };
            if gone {
                if let Some(dv) = attr_local(e, "durableId") {
                    durable.insert(dv.to_ascii_uppercase());
                }
                rs.push(e.range.clone());
            }
        }
        if !rs.is_empty() {
            out.push((p.name.clone(), without_ranges(&t, &rs).into_bytes()));
        }
    }
    out
}

/// `wp:docPr` ids of the pictures inside comment bodies.
pub(crate) fn comment_docpr_ids(doc: &Document) -> Vec<i64> {
    let Some(ci) = comments_part(doc) else {
        return Vec::new();
    };
    let Ok(text) = dom::decode_part(&doc.package.parts[ci].data) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if !text.contains("docPr") {
        return out;
    }
    let Ok(d) = dom::parse(&text) else {
        return out;
    };
    fn walk(e: &Element<'_>, out: &mut Vec<i64>) {
        if e.is(NsId::WP, "docPr")
            && let Some(v) = e.attr(NsId::NONE, "id").and_then(|v| v.trim().parse().ok())
        {
            out.push(v);
        }
        for c in e.elems() {
            walk(c, out);
        }
    }
    walk(&d.root, &mut out);
    out
}

/// `xml` (a comments part) with every `wp:docPr` id passed through `f`; `None` when no
/// id changes. A copied comment repeats its picture's id, which must be unique in the
/// document.
pub(crate) fn renumber_docpr(xml: &str, f: &mut dyn FnMut(i64) -> i64) -> Option<String> {
    if !xml.contains("docPr") {
        return None;
    }
    let d = dom::parse(xml).ok()?;
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    fn walk(
        e: &Element<'_>,
        src: &str,
        f: &mut dyn FnMut(i64) -> i64,
        edits: &mut Vec<(std::ops::Range<usize>, String)>,
    ) {
        if e.is(NsId::WP, "docPr")
            && let Some(a) = e
                .attrs
                .iter()
                .find(|a| a.ns == NsId::NONE && a.local() == "id")
            && let std::borrow::Cow::Borrowed(v) = &a.value
            && let Ok(old) = v.trim().parse::<i64>()
        {
            let new = f(old);
            let start = (v.as_ptr() as usize).wrapping_sub(src.as_ptr() as usize);
            if new != old && start + v.len() <= src.len() {
                edits.push((start..start + v.len(), new.to_string()));
            }
        }
        for c in e.elems() {
            walk(c, src, f, edits);
        }
    }
    walk(&d.root, d.src, f, &mut edits);
    if edits.is_empty() {
        return None;
    }
    let mut out = xml.to_owned();
    for (r, v) in edits.into_iter().rev() {
        out.replace_range(r, &v);
    }
    Some(out)
}

/// The comments part's name, if the document has one.
pub(crate) fn comments_part_name(doc: &Document) -> Option<String> {
    comments_part(doc).map(|i| doc.package.parts[i].name.clone())
}

/// A bookmark kept as verbatim XML (one with `w:colFirst`/`w:colLast`, say):
/// `(is_start, id, name)`.
pub fn opaque_bookmark(op: &aw_model::OpaqueXml) -> Option<(bool, i64, Option<String>)> {
    let t = op.xml.trim_start();
    let start = if t.starts_with("<w:bookmarkStart") {
        true
    } else if t.starts_with("<w:bookmarkEnd") {
        false
    } else {
        return None;
    };
    let attrs = xml::fragment_attrs(op);
    let get = |local: &str| {
        attrs
            .iter()
            .find(|(k, _)| k.rsplit(':').next() == Some(local))
            .map(|(_, v)| v.clone())
    };
    let id = get("id")?.trim().parse().ok()?;
    Some((start, id, get("name")))
}

/// Comment anchors (`w:commentRangeStart`, `w:commentRangeEnd`, `w:commentReference`)
/// inside verbatim XML, such as the text of a text box: their ids, one per anchor.
pub fn opaque_comment_ids(op: &aw_model::OpaqueXml) -> Vec<i64> {
    if !op.xml.contains("comment") {
        return Vec::new();
    }
    dom::with_fragment(op, |d, _| {
        fn walk(e: &Element<'_>, out: &mut Vec<i64>) {
            if e.ns == NsId::W
                && matches!(
                    e.local(),
                    "commentRangeStart" | "commentRangeEnd" | "commentReference"
                )
                && let Some(id) = comment_id(e)
            {
                out.push(id);
            }
            for c in e.elems() {
                walk(c, out);
            }
        }
        let mut out = Vec::new();
        walk(&d.root, &mut out);
        out
    })
    .unwrap_or_default()
}

/// `op` with the ids of its comment anchors mapped through `map` (ids not in it stay);
/// `None` when nothing changes. A pasted copy of a text box gets its comments' new ids.
pub fn remap_opaque_comments(
    op: &aw_model::OpaqueXml,
    map: &BTreeMap<i64, i64>,
) -> Option<aw_model::OpaqueXml> {
    if map.is_empty() || !op.xml.contains("comment") {
        return None;
    }
    let mut changed = false;
    let xml = xml::rewrite_tags(op, |_, e| {
        if e.ns != NsId::W
            || !matches!(
                e.local(),
                "commentRangeStart" | "commentRangeEnd" | "commentReference"
            )
        {
            return None;
        }
        let new = map.get(&comment_id(e)?)?;
        changed = true;
        Some(
            e.attrs
                .iter()
                .map(|a| {
                    let v = if a.ns == NsId::W && a.local() == "id" {
                        new.to_string()
                    } else {
                        a.value.to_string()
                    };
                    (a.qname.to_string(), v)
                })
                .collect(),
        )
    });
    changed.then(|| aw_model::OpaqueXml { xml, ..op.clone() })
}

// ---------------------------------------------------------------------------------------
// Relationships of kept parts
// ---------------------------------------------------------------------------------------

/// The part a relationship of `word/document.xml` with this target points at.
pub fn document_target(target: &str) -> String {
    opc::resolve_target("word/document.xml", target)
}

/// Names of the passthrough parts reachable from `part`'s kept relationships
/// (`Package::part_rels`), following their own kept relationships too.
pub fn related_parts(doc: &Document, part: &str) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = BTreeSet::new();
    let mut todo = vec![part.to_owned()];
    let mut seen: BTreeSet<String> = BTreeSet::new();
    while let Some(name) = todo.pop() {
        if !seen.insert(name.to_ascii_lowercase()) {
            continue;
        }
        let Some(bytes) = doc
            .package
            .part_rels
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&name))
            .map(|(_, v)| v.clone())
        else {
            continue;
        };
        let Ok(list) = opc::parse_rels(&bytes) else {
            continue;
        };
        for r in list.iter().filter(|r| !r.external) {
            let target = opc::resolve_target(&name, &r.target);
            if let Some(p) = doc
                .package
                .parts
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case(&target))
            {
                out.insert(p.name.clone());
                todo.push(p.name.clone());
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------
// Macros and the main part's content type
// ---------------------------------------------------------------------------------------

/// Which kind of WordprocessingML package the main part's content type declares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainKind {
    /// .docx
    Document,
    /// .dotx
    Template,
    /// .docm
    MacroDocument,
    /// .dotm
    MacroTemplate,
}

impl MainKind {
    /// The kind a file extension asks for (`None` for anything that is not a Word
    /// package extension).
    pub fn from_extension(ext: &str) -> Option<MainKind> {
        Some(match ext.to_ascii_lowercase().as_str() {
            "docx" => MainKind::Document,
            "dotx" => MainKind::Template,
            "docm" => MainKind::MacroDocument,
            "dotm" => MainKind::MacroTemplate,
            _ => return None,
        })
    }

    pub fn content_type(self) -> &'static str {
        match self {
            MainKind::Document => ns::CT_DOCUMENT_MAIN,
            MainKind::Template => ns::CT_TEMPLATE_MAIN,
            MainKind::MacroDocument => ns::CT_DOCM_MAIN,
            MainKind::MacroTemplate => ns::CT_DOTM_MAIN,
        }
    }

    /// True for .docm / .dotm.
    pub fn macro_enabled(self) -> bool {
        matches!(self, MainKind::MacroDocument | MainKind::MacroTemplate)
    }
}

/// The kind the document's main part had when it was read (a new document is a .docx).
pub fn main_kind(doc: &Document) -> MainKind {
    let ct = doc
        .package
        .raw_parts
        .get(conv::RAW_MAIN_CONTENT_TYPE)
        .and_then(|b| std::str::from_utf8(b).ok())
        .unwrap_or(ns::CT_DOCUMENT_MAIN);
    match ct {
        t if t == ns::CT_TEMPLATE_MAIN => MainKind::Template,
        t if t == ns::CT_DOCM_MAIN => MainKind::MacroDocument,
        t if t == ns::CT_DOTM_MAIN => MainKind::MacroTemplate,
        _ => MainKind::Document,
    }
}

/// Make the writer declare the main part as `kind`.
pub fn set_main_kind(doc: &mut Document, kind: MainKind) {
    let pkg = Arc::make_mut(&mut doc.package);
    if kind == MainKind::Document {
        pkg.raw_parts.remove(conv::RAW_MAIN_CONTENT_TYPE);
    } else {
        pkg.raw_parts.insert(
            conv::RAW_MAIN_CONTENT_TYPE.to_owned(),
            Arc::from(kind.content_type().as_bytes()),
        );
    }
}

/// True when the package holds a VBA project (macros).
pub fn has_macros(doc: &Document) -> bool {
    doc.package
        .doc_rels
        .iter()
        .any(|r| r.rel_type == REL_VBA_PROJECT)
        || doc
            .package
            .parts
            .iter()
            .any(|p| p.content_type == CT_VBA_PROJECT)
}

/// Remove the VBA project, the parts only it refers to (its `vbaData.xml`) and its
/// relationship, as Word does when a macro-enabled document is saved as a .docx.
/// Returns true when something was removed.
pub fn remove_macros(doc: &mut Document) -> bool {
    if !has_macros(doc) {
        return false;
    }
    let mut doomed: BTreeSet<String> = BTreeSet::new();
    for r in doc
        .package
        .doc_rels
        .iter()
        .filter(|r| r.rel_type == REL_VBA_PROJECT && !r.external)
    {
        doomed.insert(opc::resolve_target("word/document.xml", &r.target).to_ascii_lowercase());
    }
    for p in doc
        .package
        .parts
        .iter()
        .filter(|p| p.content_type == CT_VBA_PROJECT)
    {
        doomed.insert(p.name.to_ascii_lowercase());
    }
    // Parts the VBA project's own relationships point at.
    let mut children: BTreeSet<String> = BTreeSet::new();
    for (name, rels) in &doc.package.part_rels {
        if !doomed.contains(&name.to_ascii_lowercase()) {
            continue;
        }
        if let Ok(list) = opc::parse_rels(rels) {
            for r in list.iter().filter(|r| !r.external) {
                children.insert(opc::resolve_target(name, &r.target).to_ascii_lowercase());
            }
        }
    }
    // Keep a child another kept part still points at.
    let other_targets: BTreeSet<String> = doc
        .package
        .part_rels
        .iter()
        .filter(|(n, _)| !doomed.contains(&n.to_ascii_lowercase()))
        .filter_map(|(n, b)| Some((n, opc::parse_rels(b).ok()?)))
        .flat_map(|(n, list)| {
            list.into_iter()
                .filter(|r| !r.external)
                .map(|r| opc::resolve_target(n, &r.target).to_ascii_lowercase())
                .collect::<Vec<_>>()
        })
        .chain(
            doc.package
                .doc_rels
                .iter()
                .filter(|r| r.rel_type != REL_VBA_PROJECT && !r.external)
                .map(|r| opc::resolve_target("word/document.xml", &r.target).to_ascii_lowercase()),
        )
        .collect();
    doomed.extend(children.into_iter().filter(|c| !other_targets.contains(c)));
    let pkg = Arc::make_mut(&mut doc.package);
    pkg.doc_rels.retain(|r| r.rel_type != REL_VBA_PROJECT);
    pkg.parts
        .retain(|p| !doomed.contains(&p.name.to_ascii_lowercase()));
    pkg.part_rels
        .retain(|n, _| !doomed.contains(&n.to_ascii_lowercase()));
    true
}

// ---------------------------------------------------------------------------------------
// Settings the model keeps verbatim
// ---------------------------------------------------------------------------------------

/// `w:documentProtection` in settings.xml.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Protection {
    /// `w:edit`: "readOnly", "comments", "trackedChanges", "forms" or "none".
    pub edit: String,
    /// `w:enforcement` is on.
    pub enforced: bool,
}

/// The document's editing restriction, if settings.xml declares one.
pub fn document_protection(doc: &Document) -> Option<Protection> {
    let op = doc
        .settings
        .extra
        .iter()
        .find(|x| x.xml.trim_start().starts_with("<w:documentProtection"))?;
    let attrs = xml::fragment_attrs(op);
    let get = |local: &str| {
        attrs
            .iter()
            .find(|(k, _)| k.rsplit(':').next() == Some(local))
            .map(|(_, v)| v.trim().to_owned())
    };
    let enforced = get("enforcement")
        .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "on"));
    Some(Protection {
        edit: get("edit").unwrap_or_else(|| "none".to_owned()),
        enforced,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_tags_are_edited_attribute_by_attribute() {
        assert_eq!(
            edit_start_tag(
                r#"<w:p w14:paraId="1A2B3C4D" w14:textId='77' w:rsidR="00AB">"#,
                &["w14:paraId", "w14:textId"],
                None
            ),
            r#"<w:p w:rsidR="00AB">"#
        );
        assert_eq!(
            edit_start_tag(
                r#"<w:comment w:id="3" w:author="A &amp; B"/>"#,
                &[],
                Some(("w:id", "9"))
            ),
            r#"<w:comment w:id="9" w:author="A &amp; B"/>"#
        );
    }
}
