//! A small, namespace-aware XML tree built from quick-xml's `NsReader`.
//!
//! The tree keeps byte ranges into the source text so unknown elements can be captured
//! verbatim (`OpaqueXml`), and records the namespace bindings in scope at every element
//! so a captured fragment knows which declarations it needs. Element and attribute
//! names are resolved by namespace URI; prefixes are only kept for verbatim output.
//!
//! Security: DTDs with an internal subset are rejected, only the five predefined
//! entities and character references are accepted, and nesting depth and the number
//! of nodes built (per part and per document) are bounded.

use std::borrow::Cow;
use std::cell::Cell;
use std::ops::Range;

use aw_model::OpaqueXml;
use quick_xml::XmlVersion;
use quick_xml::events::Event;
use quick_xml::name::{PrefixDeclaration, QName, ResolveResult};
use quick_xml::reader::NsReader;

use crate::DocxError;
use crate::ns::{self, NsId};

/// Maximum element nesting accepted by the parser.
pub(crate) const MAX_DEPTH: usize = 256;

/// Most nodes one parse may build: elements, attributes (namespace declarations
/// included), text runs, and the namespace bindings recorded for each element that
/// declares any. Word writes 14 to 30 bytes of XML per node, so even a 64 MB part
/// (the most `opc` reads) stays under it; a tree node takes about 150 bytes.
pub(crate) const MAX_NODES: usize = 5_000_000;
/// Most nodes all the parses of one document may build together (see [`DocBudget`]).
pub(crate) const MAX_DOC_NODES: usize = 10_000_000;

thread_local! {
    /// Nodes the active [`DocBudget`] still allows (None: no document is being read).
    static DOC_NODES_LEFT: Cell<Option<usize>> = const { Cell::new(None) };
}

/// While alive, the [`parse`] calls on this thread share [`MAX_DOC_NODES`]: each
/// successful parse uses up the nodes it built, so many parts can't add up to more
/// than one document's worth. A guard started inside another one shares the outer
/// budget.
pub(crate) struct DocBudget {
    outermost: bool,
}

impl DocBudget {
    pub(crate) fn start() -> Self {
        let outermost = DOC_NODES_LEFT.with(|left| {
            let start = left.get().is_none();
            if start {
                left.set(Some(MAX_DOC_NODES));
            }
            start
        });
        DocBudget { outermost }
    }
}

impl Drop for DocBudget {
    fn drop(&mut self) {
        if self.outermost {
            DOC_NODES_LEFT.with(|left| left.set(None));
        }
    }
}

/// The node limit of one parse, and which budget it comes from.
#[derive(Clone, Copy, Debug)]
enum NodeLimit {
    Part(usize),
    Document(usize),
}

impl NodeLimit {
    fn max(self) -> usize {
        match self {
            NodeLimit::Part(n) | NodeLimit::Document(n) => n,
        }
    }

    fn exceeded(self) -> DocxError {
        DocxError::TooLarge(match self {
            NodeLimit::Part(n) => {
                format!("an XML part holds more than {n} elements, attributes and text runs")
            }
            NodeLimit::Document(_) => format!(
                "the XML parts hold more than {MAX_DOC_NODES} elements, attributes and text runs"
            ),
        })
    }
}

/// One attribute (namespace declarations are not attributes here).
#[derive(Debug, Clone)]
pub(crate) struct Attr<'a> {
    pub ns: NsId,
    pub qname: Cow<'a, str>,
    local_at: usize,
    pub value: Cow<'a, str>,
}

impl Attr<'_> {
    /// Local part of the name.
    pub fn local(&self) -> &str {
        &self.qname[self.local_at..]
    }

    /// Prefix as written ("" when unprefixed).
    pub fn prefix(&self) -> &str {
        if self.local_at == 0 {
            ""
        } else {
            &self.qname[..self.local_at - 1]
        }
    }
}

/// A child node.
#[derive(Debug, Clone)]
pub(crate) enum Node<'a> {
    Element(Element<'a>),
    Text(Cow<'a, str>),
}

/// An element with resolved namespace, attributes, children and source position.
#[derive(Debug, Clone)]
pub(crate) struct Element<'a> {
    pub ns: NsId,
    pub qname: Cow<'a, str>,
    local_at: usize,
    pub attrs: Vec<Attr<'a>>,
    pub children: Vec<Node<'a>>,
    /// Byte range of the whole element in the source.
    pub range: Range<usize>,
    /// Byte offset just after the start tag's `>` (equals `range.end` for `<x/>`).
    pub start_tag_end: usize,
    /// Index into `Dom::scopes`: bindings in scope at this element (own ones included).
    pub scope: u32,
    /// Namespace declarations made on this element: (prefix, ns); "" is the default.
    pub decls: Vec<(String, NsId)>,
}

impl<'a> Element<'a> {
    /// Local part of the name.
    pub fn local(&self) -> &str {
        &self.qname[self.local_at..]
    }

    /// Prefix as written ("" when unprefixed).
    pub fn prefix(&self) -> &str {
        if self.local_at == 0 {
            ""
        } else {
            &self.qname[..self.local_at - 1]
        }
    }

    /// True when the element is `{ns}local`.
    pub fn is(&self, ns: NsId, local: &str) -> bool {
        self.ns == ns && self.local() == local
    }

    /// Attribute `{ns}local`.
    pub fn attr(&self, ns: NsId, local: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|a| a.ns == ns && a.local() == local)
            .map(|a| &*a.value)
    }

    /// A WordprocessingML attribute (`w:local`), falling back to an unqualified
    /// attribute of the same name as some producers write.
    pub fn wattr(&self, local: &str) -> Option<&str> {
        self.attr(NsId::W, local)
            .or_else(|| self.attr(NsId::NONE, local))
    }

    /// Child elements.
    pub fn elems(&self) -> impl Iterator<Item = &Element<'a>> {
        self.children.iter().filter_map(|n| match n {
            Node::Element(e) => Some(e),
            Node::Text(_) => None,
        })
    }

    /// First child element `{ns}local`.
    pub fn child(&self, ns: NsId, local: &str) -> Option<&Element<'a>> {
        self.elems().find(|e| e.is(ns, local))
    }

    /// Concatenated text of the direct text children.
    pub fn text(&self) -> String {
        let mut s = String::new();
        for n in &self.children {
            if let Node::Text(t) = n {
                s.push_str(t);
            }
        }
        s
    }

    /// Concatenated text of all descendants.
    pub fn deep_text(&self) -> String {
        fn walk(e: &Element<'_>, out: &mut String) {
            for n in &e.children {
                match n {
                    Node::Text(t) => out.push_str(t),
                    Node::Element(c) => walk(c, out),
                }
            }
        }
        let mut s = String::new();
        walk(self, &mut s);
        s
    }

    /// `xml:space="preserve"` on this element.
    pub fn preserves_space(&self) -> bool {
        self.attr(NsId::XML, "space") == Some("preserve")
    }

    /// True when this element was written as `<x/>`.
    pub fn is_empty_tag(&self) -> bool {
        self.start_tag_end == self.range.end
    }

    /// Depth-first search for the first descendant (or self) matching `pred`.
    pub fn find<'s>(&'s self, pred: &dyn Fn(&Element<'a>) -> bool) -> Option<&'s Element<'a>> {
        if pred(self) {
            return Some(self);
        }
        for c in self.elems() {
            if let Some(f) = c.find(pred) {
                return Some(f);
            }
        }
        None
    }
}

/// A parsed XML part.
pub(crate) struct Dom<'a> {
    pub src: &'a str,
    pub root: Element<'a>,
    uris: Vec<String>,
    scopes: Vec<Vec<(String, NsId)>>,
}

impl<'a> Dom<'a> {
    /// The URI of an interned namespace.
    pub fn uri(&self, ns: NsId) -> &str {
        self.uris
            .get(ns.0 as usize)
            .map(String::as_str)
            .unwrap_or("")
    }

    /// The verbatim source of an element.
    pub fn raw(&self, el: &Element<'_>) -> &'a str {
        self.src.get(el.range.clone()).unwrap_or("")
    }

    /// The verbatim start tag of an element.
    pub fn raw_start_tag(&self, el: &Element<'_>) -> &'a str {
        self.src.get(el.range.start..el.start_tag_end).unwrap_or("")
    }

    /// URI bound to `prefix` at `scope`.
    pub fn lookup(&self, scope: u32, prefix: &str) -> Option<&str> {
        let s = self.scopes.get(scope as usize)?;
        s.iter()
            .rev()
            .find(|(p, _)| p == prefix)
            .map(|(_, ns)| self.uri(*ns))
    }

    /// Canonical `prefix:local` name of an element (prefix from [`ns::KNOWN`]); unknown
    /// namespaces give `{uri}local`.
    pub fn canon(&self, el: &Element<'_>) -> String {
        self.canon_name(el.ns, el.local())
    }

    /// Canonical `prefix:local` for a namespace + local name.
    pub fn canon_name(&self, ns: NsId, local: &str) -> String {
        if ns == NsId::NONE {
            return local.to_owned();
        }
        match ns::KNOWN.get(ns.0 as usize) {
            Some((p, _)) => format!("{p}:{local}"),
            None => format!("{{{}}}{local}", self.uri(ns)),
        }
    }

    /// Canonical qualified name for an attribute; `xmlns` declarations for namespaces
    /// without a canonical prefix are pushed to `decls`.
    pub fn canon_attr(&self, a: &Attr<'_>, decls: &mut Vec<(String, String)>) -> String {
        if a.ns == NsId::NONE {
            return a.local().to_owned();
        }
        match ns::KNOWN.get(a.ns.0 as usize) {
            Some((p, _)) => format!("{p}:{}", a.local()),
            None => {
                let uri = self.uri(a.ns).to_owned();
                let prefix = a.prefix().to_owned();
                if !decls.iter().any(|(p, _)| *p == prefix) {
                    decls.push((prefix.clone(), uri));
                }
                format!("{prefix}:{}", a.local())
            }
        }
    }

    /// Capture `el` verbatim, with the namespace declarations it needs from outside and
    /// the relationship ids it references.
    pub fn opaque(&self, el: &Element<'_>, after: Option<String>) -> OpaqueXml {
        let mut needed: Vec<(String, String)> = Vec::new();
        let mut declared: Vec<String> = Vec::new();
        let mut rel_ids: Vec<String> = Vec::new();
        self.collect_needs(el, &mut declared, &mut needed, &mut rel_ids);
        OpaqueXml {
            xml: self.raw(el).to_owned(),
            ns: needed,
            after,
            rel_ids,
        }
    }

    /// Like [`Dom::opaque`] for several sibling elements captured as one fragment.
    pub fn opaque_many(&self, els: &[&Element<'_>], after: Option<String>) -> OpaqueXml {
        let mut needed: Vec<(String, String)> = Vec::new();
        let mut rel_ids: Vec<String> = Vec::new();
        let mut xml = String::new();
        for el in els {
            let mut declared: Vec<String> = Vec::new();
            self.collect_needs(el, &mut declared, &mut needed, &mut rel_ids);
            xml.push_str(self.raw(el));
        }
        OpaqueXml {
            xml,
            ns: needed,
            after,
            rel_ids,
        }
    }

    /// Capture the *shell* of a wrapper element: its start tag, the given property
    /// children, and its end tag, without the wrapped content. Used for content
    /// controls, custom XML and smart tags that are read through.
    pub fn shell(
        &self,
        el: &Element<'_>,
        props: &[&Element<'_>],
        after: Option<String>,
    ) -> OpaqueXml {
        let mut needed: Vec<(String, String)> = Vec::new();
        let mut rel_ids: Vec<String> = Vec::new();
        let mut declared: Vec<String> = el.decls.iter().map(|(p, _)| p.clone()).collect();
        if el.ns != NsId::NONE || !el.prefix().is_empty() {
            self.need(el, el.prefix(), &declared, &mut needed);
        }
        for a in &el.attrs {
            if !a.prefix().is_empty() {
                self.need(el, a.prefix(), &declared, &mut needed);
            }
        }
        for c in props {
            self.collect_needs(c, &mut declared, &mut needed, &mut rel_ids);
        }
        let tag = self.raw_start_tag(el);
        let mut xml = String::with_capacity(tag.len() + 64);
        if el.is_empty_tag() {
            let t = tag.trim_end();
            xml.push_str(t.strip_suffix("/>").unwrap_or(t).trim_end());
            xml.push('>');
        } else {
            xml.push_str(tag);
        }
        for c in props {
            xml.push_str(self.raw(c));
        }
        xml.push_str("</");
        xml.push_str(&el.qname);
        xml.push('>');
        OpaqueXml {
            xml,
            ns: needed,
            after,
            rel_ids,
        }
    }

    fn need(
        &self,
        el: &Element<'_>,
        prefix: &str,
        declared: &[String],
        needed: &mut Vec<(String, String)>,
    ) {
        if prefix == "xml" || prefix == "xmlns" || declared.iter().any(|d| d == prefix) {
            return;
        }
        if needed.iter().any(|(p, _)| p == prefix) {
            return;
        }
        if let Some(uri) = self.lookup(el.scope, prefix) {
            needed.push((prefix.to_owned(), uri.to_owned()));
        }
    }

    fn collect_needs(
        &self,
        el: &Element<'_>,
        declared: &mut Vec<String>,
        needed: &mut Vec<(String, String)>,
        rel_ids: &mut Vec<String>,
    ) {
        let mark = declared.len();
        declared.extend(el.decls.iter().map(|(p, _)| p.clone()));
        if el.ns != NsId::NONE || !el.prefix().is_empty() {
            self.need(el, el.prefix(), declared, needed);
        }
        for a in &el.attrs {
            if !a.prefix().is_empty() {
                self.need(el, a.prefix(), declared, needed);
            }
            let mc_list = a.ns == NsId::MC
                && matches!(
                    a.local(),
                    "Ignorable"
                        | "ProcessContent"
                        | "MustUnderstand"
                        | "PreserveElements"
                        | "PreserveAttributes"
                );
            let requires = a.ns == NsId::NONE && a.local() == "Requires" && el.ns == NsId::MC;
            if mc_list || requires {
                for tok in a.value.split_whitespace() {
                    let p = tok.split(':').next().unwrap_or("");
                    if !p.is_empty() && p != "*" {
                        self.need(el, p, declared, needed);
                    }
                }
            }
            let is_rel = a.ns == NsId::R || (a.ns == NsId::O && a.local() == "relid");
            if is_rel && !a.value.is_empty() && !rel_ids.iter().any(|r| *r == *a.value) {
                rel_ids.push(a.value.to_string());
            }
        }
        for c in el.elems() {
            self.collect_needs(c, declared, needed, rel_ids);
        }
        declared.truncate(mark);
    }
}

/// Re-borrow `s` from `src` when it is a slice of it, so names and values stay zero-copy.
fn rebase<'a>(src: &'a str, s: &str) -> Cow<'a, str> {
    let base = src.as_ptr() as usize;
    let p = s.as_ptr() as usize;
    if p >= base
        && p.saturating_add(s.len()) <= base + src.len()
        && let Some(sub) = src.get(p - base..p - base + s.len())
    {
        return Cow::Borrowed(sub);
    }
    Cow::Owned(s.to_owned())
}

fn local_index(qname: &str) -> usize {
    qname.find(':').map(|i| i + 1).unwrap_or(0)
}

fn xml_err(e: impl std::fmt::Display) -> DocxError {
    DocxError::Xml(e.to_string())
}

struct Interner {
    uris: Vec<String>,
}

impl Interner {
    fn new() -> Self {
        Self {
            uris: ns::KNOWN.iter().map(|(_, u)| (*u).to_owned()).collect(),
        }
    }

    fn intern(&mut self, uri: &str) -> NsId {
        let uri = ns::STRICT_TO_TRANSITIONAL
            .iter()
            .find(|(s, _)| *s == uri)
            .map(|(_, t)| *t)
            .unwrap_or(uri);
        if let Some(i) = self.uris.iter().position(|u| u == uri) {
            return NsId(i as u16);
        }
        if self.uris.len() >= u16::MAX as usize {
            return NsId::NONE;
        }
        self.uris.push(uri.to_owned());
        NsId((self.uris.len() - 1) as u16)
    }
}

/// Strip a UTF-8 BOM, or decode UTF-16 (with BOM) into an owned string.
pub(crate) fn decode_part(bytes: &[u8]) -> Result<Cow<'_, str>, DocxError> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return std::str::from_utf8(rest)
            .map(Cow::Borrowed)
            .map_err(|e| DocxError::Xml(format!("invalid UTF-8: {e}")));
    }
    let utf16 = |le: bool, rest: &[u8]| -> Result<Cow<'_, str>, DocxError> {
        if !rest.len().is_multiple_of(2) {
            return Err(DocxError::Xml("truncated UTF-16 text".into()));
        }
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                if le {
                    u16::from_le_bytes([c[0], c[1]])
                } else {
                    u16::from_be_bytes([c[0], c[1]])
                }
            })
            .collect();
        let s = String::from_utf16(&units)
            .map_err(|e| DocxError::Xml(format!("invalid UTF-16: {e}")))?;
        // Rewrite the declaration's encoding so later consumers are not confused.
        Ok(Cow::Owned(
            s.replacen("encoding=\"UTF-16\"", "encoding=\"UTF-8\"", 1)
                .replacen("encoding=\"utf-16\"", "encoding=\"UTF-8\"", 1),
        ))
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(true, rest);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(false, rest);
    }
    std::str::from_utf8(bytes)
        .map(Cow::Borrowed)
        .map_err(|e| DocxError::Xml(format!("invalid UTF-8: {e}")))
}

/// Parse a complete XML document into a [`Dom`]. Inside a [`DocBudget`] the nodes it
/// builds also count toward the document's budget.
pub(crate) fn parse(src: &str) -> Result<Dom<'_>, DocxError> {
    let doc_left = DOC_NODES_LEFT.with(Cell::get);
    let limit = match doc_left {
        Some(left) if left < MAX_NODES => NodeLimit::Document(left),
        _ => NodeLimit::Part(MAX_NODES),
    };
    let (dom, used) = parse_limited(src, limit)?;
    if let Some(left) = doc_left {
        DOC_NODES_LEFT.with(|l| l.set(Some(left.saturating_sub(used))));
    }
    Ok(dom)
}

/// [`parse`] building at most `limit` nodes; also returns how many it built.
fn parse_limited(src: &str, limit: NodeLimit) -> Result<(Dom<'_>, usize), DocxError> {
    let mut reader = NsReader::from_str(src);
    {
        let cfg = reader.config_mut();
        cfg.trim_text(false);
        cfg.expand_empty_elements = false;
        cfg.check_end_names = true;
    }
    let mut b = Builder {
        src,
        interner: Interner::new(),
        scopes: vec![Vec::new()],
        stack: Vec::new(),
        root: None,
        nodes: 0,
        limit,
    };
    loop {
        let before = reader.buffer_position() as usize;
        match reader.read_event().map_err(xml_err)? {
            Event::Start(e) => {
                let el = b.element(&reader, &e, before)?;
                if b.stack.len() >= MAX_DEPTH {
                    return Err(DocxError::Xml(format!(
                        "elements nested deeper than {MAX_DEPTH} levels"
                    )));
                }
                b.stack.push(el);
            }
            Event::Empty(e) => {
                let el = b.element(&reader, &e, before)?;
                b.attach(el)?;
            }
            Event::End(_) => {
                let mut el = b
                    .stack
                    .pop()
                    .ok_or_else(|| DocxError::Xml("unexpected end tag".into()))?;
                el.range.end = reader.buffer_position() as usize;
                b.attach(el)?;
            }
            Event::Text(t) => {
                let content = match t.xml10_content() {
                    Cow::Borrowed(s) => rebase(src, s),
                    Cow::Owned(s) => Cow::Owned(s),
                };
                b.text(content)?;
            }
            Event::CData(c) => b.text(Cow::Owned(c.xml10_content().into_owned()))?,
            Event::GeneralRef(r) => {
                let s: String = match r.resolve_char_ref().map_err(xml_err)? {
                    Some(c) => c.to_string(),
                    None => match &*r {
                        "amp" => "&".into(),
                        "lt" => "<".into(),
                        "gt" => ">".into(),
                        "quot" => "\"".into(),
                        "apos" => "'".into(),
                        other => return Err(DocxError::Xml(format!("undefined entity &{other};"))),
                    },
                };
                b.text(Cow::Owned(s))?;
            }
            Event::DocType(d) => {
                if d.contains('[') {
                    return Err(DocxError::Xml(
                        "DTD internal subsets are not allowed".into(),
                    ));
                }
            }
            Event::Decl(_) | Event::PI(_) | Event::Comment(_) => {}
            Event::Eof => break,
        }
    }
    if !b.stack.is_empty() {
        return Err(DocxError::Xml(
            "unexpected end of XML (unclosed elements)".into(),
        ));
    }
    let root = b
        .root
        .ok_or_else(|| DocxError::Xml("no root element".into()))?;
    let dom = Dom {
        src,
        root,
        uris: b.interner.uris,
        scopes: b.scopes,
    };
    Ok((dom, b.nodes))
}

struct Builder<'a> {
    src: &'a str,
    interner: Interner,
    scopes: Vec<Vec<(String, NsId)>>,
    stack: Vec<Element<'a>>,
    root: Option<Element<'a>>,
    /// Nodes built so far, never more than `limit`.
    nodes: usize,
    limit: NodeLimit,
}

impl<'a> Builder<'a> {
    /// Count `n` more nodes, or fail when that goes past the limit.
    fn charge(&mut self, n: usize) -> Result<(), DocxError> {
        match self.nodes.checked_add(n) {
            Some(total) if total <= self.limit.max() => {
                self.nodes = total;
                Ok(())
            }
            _ => Err(self.limit.exceeded()),
        }
    }

    fn resolve(&mut self, res: ResolveResult<'_>) -> NsId {
        match res {
            ResolveResult::Bound(n) => self.interner.intern(n.0),
            ResolveResult::Unbound => NsId::NONE,
            ResolveResult::Unknown(p) => self.interner.intern(&format!("urn:axentra:unbound:{p}")),
        }
    }

    fn element(
        &mut self,
        reader: &NsReader<&'a [u8]>,
        e: &quick_xml::events::BytesStart<'a>,
        before: usize,
    ) -> Result<Element<'a>, DocxError> {
        self.charge(1)?;
        let src = self.src;
        let qname = rebase(src, e.name().0);
        let local_at = local_index(&qname);
        let (res, _) = reader.resolver().resolve_element(QName(&qname));
        let ns_id = self.resolve(res);
        let mut attrs = Vec::new();
        let mut decls = Vec::new();
        for a in e.attributes().with_checks(false) {
            self.charge(1)?;
            let a = a.map_err(xml_err)?;
            let key = rebase(src, a.key.0);
            let value = match a
                .normalized_value(XmlVersion::Implicit1_0)
                .map_err(xml_err)?
            {
                Cow::Borrowed(v) => rebase(src, v),
                Cow::Owned(v) => Cow::Owned(v),
            };
            if key == "xmlns" {
                decls.push((String::new(), self.interner.intern(&value)));
                continue;
            }
            if let Some(p) = key.strip_prefix("xmlns:") {
                decls.push((p.to_owned(), self.interner.intern(&value)));
                continue;
            }
            let (res, _) = reader.resolver().resolve_attribute(QName(&key));
            let ans = self.resolve(res);
            let la = local_index(&key);
            attrs.push(Attr {
                ns: ans,
                qname: key,
                local_at: la,
                value,
            });
        }
        let parent_scope = self.stack.last().map(|p| p.scope).unwrap_or(0);
        let scope = if decls.is_empty() {
            parent_scope
        } else {
            let mut s: Vec<(String, NsId)> = Vec::new();
            for (p, n) in reader.resolver().bindings() {
                // Every binding in scope is copied here, so many declaring elements
                // under many declarations would otherwise grow quadratically.
                self.charge(1)?;
                let prefix = match p {
                    PrefixDeclaration::Default => String::new(),
                    PrefixDeclaration::Named(p) => p.to_owned(),
                };
                s.push((prefix, self.interner.intern(n.0)));
            }
            self.scopes.push(s);
            (self.scopes.len() - 1) as u32
        };
        let after = reader.buffer_position() as usize;
        Ok(Element {
            ns: ns_id,
            qname,
            local_at,
            attrs,
            children: Vec::new(),
            range: before..after,
            start_tag_end: after,
            scope,
            decls,
        })
    }

    fn text(&mut self, t: Cow<'a, str>) -> Result<(), DocxError> {
        let new_node = match self.stack.last() {
            Some(top) => !t.is_empty() && !matches!(top.children.last(), Some(Node::Text(_))),
            None => return Ok(()),
        };
        if new_node {
            self.charge(1)?;
        }
        if let Some(top) = self.stack.last_mut() {
            push_text(top, t);
        }
        Ok(())
    }

    fn attach(&mut self, el: Element<'a>) -> Result<(), DocxError> {
        match self.stack.last_mut() {
            Some(parent) => {
                parent.children.push(Node::Element(el));
                Ok(())
            }
            None if self.root.is_none() => {
                self.root = Some(el);
                Ok(())
            }
            None => Err(DocxError::Xml("more than one root element".into())),
        }
    }
}

fn push_text<'a>(el: &mut Element<'a>, t: Cow<'a, str>) {
    if t.is_empty() {
        return;
    }
    if let Some(Node::Text(prev)) = el.children.last_mut() {
        prev.to_mut().push_str(&t);
    } else {
        el.children.push(Node::Text(t));
    }
}

/// Parse an [`OpaqueXml`] fragment by wrapping it in a root that declares its
/// namespaces, and call `f` with the DOM, the wrapper element, and the byte offset of
/// the fragment inside the wrapped text.
pub(crate) fn with_fragment<R>(
    op: &OpaqueXml,
    f: impl FnOnce(&Dom<'_>, usize) -> R,
) -> Result<R, DocxError> {
    let mut wrapped = String::with_capacity(op.xml.len() + 128);
    wrapped.push_str("<aw:fragment xmlns:aw=\"urn:axentra:fragment\"");
    for (p, u) in &op.ns {
        if p.is_empty() {
            wrapped.push_str(" xmlns=\"");
        } else {
            wrapped.push_str(" xmlns:");
            wrapped.push_str(p);
            wrapped.push_str("=\"");
        }
        crate::xml::esc_attr_into(&mut wrapped, u);
        wrapped.push('"');
    }
    wrapped.push('>');
    let offset = wrapped.len();
    wrapped.push_str(&op.xml);
    wrapped.push_str("</aw:fragment>");
    // A fragment is XML already parsed (and counted) once: it doesn't draw from the
    // document's budget again.
    let (dom, _) = parse_limited(&wrapped, NodeLimit::Part(MAX_NODES))?;
    Ok(f(&dom, offset))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:x="urn:x" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body><w:p w:rsidR="00AB"><w:r><w:t xml:space="preserve"> a &amp; b &#x41;</w:t></w:r><x:custom r:id="rId9" x:a="1"><x:inner/></x:custom></w:p></w:body></w:document>"#;

    #[test]
    fn parses_names_by_uri() {
        let dom = parse(SAMPLE).unwrap();
        assert!(dom.root.is(NsId::W, "document"));
        let body = dom.root.child(NsId::W, "body").unwrap();
        let p = body.child(NsId::W, "p").unwrap();
        assert_eq!(p.wattr("rsidR"), Some("00AB"));
        let t = p.child(NsId::W, "r").unwrap().child(NsId::W, "t").unwrap();
        assert!(t.preserves_space());
        assert_eq!(t.text(), " a & b A");
    }

    #[test]
    fn default_namespace_and_other_prefixes_resolve() {
        let src = r#"<document xmlns="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:ns0="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><body><ns0:p/></body></document>"#;
        let dom = parse(src).unwrap();
        assert!(dom.root.is(NsId::W, "document"));
        let body = dom.root.child(NsId::W, "body").unwrap();
        assert!(body.child(NsId::W, "p").is_some());
    }

    #[test]
    fn opaque_capture_is_verbatim_with_needed_namespaces() {
        let dom = parse(SAMPLE).unwrap();
        let p = dom
            .root
            .child(NsId::W, "body")
            .unwrap()
            .child(NsId::W, "p")
            .unwrap();
        let custom = p.elems().nth(1).unwrap();
        let op = dom.opaque(custom, Some("w:r".into()));
        assert_eq!(
            op.xml,
            r#"<x:custom r:id="rId9" x:a="1"><x:inner/></x:custom>"#
        );
        assert_eq!(
            op.ns,
            vec![
                ("x".to_owned(), "urn:x".to_owned()),
                ("r".to_owned(), ns::R.to_owned())
            ]
        );
        assert_eq!(op.rel_ids, vec!["rId9".to_owned()]);
        assert_eq!(dom.canon(custom), "{urn:x}custom");
    }

    #[test]
    fn local_declarations_are_not_needed_from_outside() {
        let src = r#"<root xmlns:a="urn:a"><a:x><b:y xmlns:b="urn:b"/></a:x></root>"#;
        let dom = parse(src).unwrap();
        let x = dom.root.elems().next().unwrap();
        let op = dom.opaque(x, None);
        assert_eq!(op.ns, vec![("a".to_owned(), "urn:a".to_owned())]);
    }

    #[test]
    fn rejects_dtd_subset_and_unknown_entities() {
        assert!(parse("<!DOCTYPE x [<!ENTITY e \"boom\">]><x>&e;</x>").is_err());
        assert!(parse("<x>&nbsp;</x>").is_err());
    }

    #[test]
    fn rejects_malformed() {
        assert!(parse("<a><b></a>").is_err());
        assert!(parse("<a>").is_err());
        assert!(parse("").is_err());
        assert!(parse("<a/><b/>").is_err());
    }

    #[test]
    fn depth_is_bounded() {
        let deep = "<a>".repeat(MAX_DEPTH + 5) + &"</a>".repeat(MAX_DEPTH + 5);
        assert!(parse(&deep).is_err());
    }

    fn too_many(r: Result<(Dom<'_>, usize), DocxError>) -> bool {
        matches!(r, Err(DocxError::TooLarge(_)))
    }

    #[test]
    fn node_count_is_bounded() {
        let part = NodeLimit::Part;
        // 101 elements.
        let many = format!("<r>{}</r>", "<a/>".repeat(100));
        assert_eq!(parse_limited(&many, part(101)).unwrap().1, 101);
        assert!(too_many(parse_limited(&many, part(100))));
        // Attributes count too (refused before they are all built)...
        let attrs: String = (0..100).map(|i| format!(" a{i}=\"\"")).collect();
        let attrs = format!("<r{attrs}/>");
        assert_eq!(parse_limited(&attrs, part(101)).unwrap().1, 101);
        assert!(too_many(parse_limited(&attrs, part(50))));
        // ...and text runs between elements (61 elements, 60 runs; "&amp;" joins its run).
        let text = format!("<r>{}</r>", "x&amp;y<a/>".repeat(60));
        assert_eq!(parse_limited(&text, part(121)).unwrap().1, 121);
        assert!(too_many(parse_limited(&text, part(120))));
        // Each element that declares a namespace records every binding in scope (quick-xml
        // allows 128), so those copies count: 120 declarations on the root and 100
        // declaring children would otherwise pass as about 320 nodes.
        let decls: String = (0..120)
            .map(|i| format!(" xmlns:p{i}=\"urn:p{i}\""))
            .collect();
        let scoped = format!("<r{decls}>{}</r>", "<c xmlns:z=\"urn:z\"/>".repeat(100));
        assert!(too_many(parse_limited(&scoped, part(5_000))));
        assert!(parse_limited(&scoped, part(50_000)).unwrap().1 > 12_000);
        // Without a document budget, `parse` applies the per-part limit.
        assert!(parse(&many).is_ok());
    }

    #[test]
    fn one_document_shares_one_budget() {
        let part = format!("<r>{}</r>", "<a/>".repeat(999));
        {
            let _doc = DocBudget::start();
            DOC_NODES_LEFT.with(|l| l.set(Some(2_500)));
            assert!(parse(&part).is_ok());
            assert!(parse(&part).is_ok());
            assert_eq!(DOC_NODES_LEFT.with(Cell::get), Some(500));
            // A nested guard shares the outer budget and leaves it in place.
            drop(DocBudget::start());
            match parse(&part) {
                Err(DocxError::TooLarge(m)) => assert!(m.contains("XML parts"), "{m}"),
                other => panic!("expected the document budget to run out: {:?}", other.err()),
            }
            // A fragment was parsed (and counted) once already: re-parsing it is free.
            let op = OpaqueXml {
                xml: "<a/><a/>".into(),
                ns: vec![],
                after: None,
                rel_ids: vec![],
            };
            assert_eq!(
                with_fragment(&op, |d, _| d.root.elems().count()).unwrap(),
                2
            );
            assert_eq!(DOC_NODES_LEFT.with(Cell::get), Some(500));
        }
        // The guard ended with the document.
        assert_eq!(DOC_NODES_LEFT.with(Cell::get), None);
        assert!(parse(&part).is_ok());
    }

    #[test]
    fn decodes_bom_and_utf16() {
        let mut b = vec![0xEF, 0xBB, 0xBF];
        b.extend_from_slice(b"<a/>");
        assert_eq!(decode_part(&b).unwrap(), "<a/>");
        let mut u = vec![0xFF, 0xFE];
        for c in "<a/>".encode_utf16() {
            u.extend_from_slice(&c.to_le_bytes());
        }
        assert_eq!(decode_part(&u).unwrap(), "<a/>");
        assert!(decode_part(&[0xFF, 0xFE, 0x00]).is_err());
        assert!(decode_part(&[0xC3]).is_err());
    }

    #[test]
    fn fragment_parsing_uses_declared_ns() {
        let op = OpaqueXml {
            xml: "<w:b/><w14:x w14:v=\"1\"/>".into(),
            ns: vec![("w".into(), ns::W.into()), ("w14".into(), ns::W14.into())],
            after: None,
            rel_ids: vec![],
        };
        let names = with_fragment(&op, |dom, _| {
            dom.root.elems().map(|e| dom.canon(e)).collect::<Vec<_>>()
        })
        .unwrap();
        assert_eq!(names, vec!["w:b".to_owned(), "w14:x".to_owned()]);
    }
}
