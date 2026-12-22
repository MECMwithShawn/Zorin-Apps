//! XML output helpers: escaping, a tiny element builder, namespace bookkeeping for
//! verbatim fragments, and start-tag rewriting inside fragments.

use aw_model::OpaqueXml;

use crate::dom::{self, Dom, Element};
use crate::ns::{self, RootNs};

/// The XML declaration every part we generate starts with (Word writes CRLF after it).
pub(crate) const DECL: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n";

/// True for characters XML 1.0 allows in content.
pub(crate) fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}')
}

/// Append `s` escaped for element content, dropping XML-illegal characters.
pub(crate) fn esc_text_into(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#13;"),
            c if is_xml_char(c) => out.push(c),
            _ => {}
        }
    }
}

/// Append `s` escaped for a double-quoted attribute value, dropping illegal characters.
/// Tabs and line breaks are written as character references so attribute-value
/// normalisation does not turn them into spaces.
pub(crate) fn esc_attr_into(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c if is_xml_char(c) => out.push(c),
            _ => {}
        }
    }
}

/// A string-backed element builder. Callers are responsible for well-formedness;
/// the helpers keep it hard to get wrong (an attribute repeated on one start tag, e.g.
/// from a model edit, is written once, since a duplicate would make the part
/// ill-formed).
#[derive(Default)]
pub(crate) struct X {
    pub s: String,
    /// Where the start tag being written begins in `s`.
    tag_start: usize,
}

impl X {
    pub fn new() -> Self {
        Self::default()
    }

    /// `<q`
    pub fn open(&mut self, q: &str) -> &mut Self {
        self.tag_start = self.s.len();
        self.s.push('<');
        self.s.push_str(q);
        self
    }

    /// True when the current start tag already has attribute `k`. Values are escaped
    /// (no literal `"`), so ` k="` can only match an attribute boundary.
    fn has_attr(&self, k: &str) -> bool {
        let tag = self.s.get(self.tag_start..).unwrap_or("");
        tag.match_indices(k)
            .any(|(i, _)| tag[..i].ends_with(' ') && tag[i + k.len()..].starts_with("=\""))
    }

    /// ` k="v"`
    pub fn a(&mut self, k: &str, v: &str) -> &mut Self {
        if self.has_attr(k) {
            return self;
        }
        self.s.push(' ');
        self.s.push_str(k);
        self.s.push_str("=\"");
        esc_attr_into(&mut self.s, v);
        self.s.push('"');
        self
    }

    /// ` k="v"` when `v` is `Some`.
    pub fn ao(&mut self, k: &str, v: Option<&str>) -> &mut Self {
        if let Some(v) = v {
            self.a(k, v);
        }
        self
    }

    /// ` k="n"` for a number.
    pub fn an(&mut self, k: &str, v: impl std::fmt::Display) -> &mut Self {
        self.a(k, &v.to_string())
    }

    /// `>`
    pub fn gt(&mut self) -> &mut Self {
        self.s.push('>');
        self
    }

    /// `/>`
    pub fn empty(&mut self) -> &mut Self {
        self.s.push_str("/>");
        self
    }

    /// `</q>`
    pub fn end(&mut self, q: &str) -> &mut Self {
        self.s.push_str("</");
        self.s.push_str(q);
        self.s.push('>');
        self
    }

    /// Escaped text content.
    pub fn text(&mut self, t: &str) -> &mut Self {
        esc_text_into(&mut self.s, t);
        self
    }

    /// Raw, already well-formed XML.
    pub fn raw(&mut self, r: &str) -> &mut Self {
        self.s.push_str(r);
        self
    }

    /// `<q w:val="v"/>`
    pub fn val(&mut self, q: &str, v: &str) -> &mut Self {
        self.open(q).a("w:val", v).empty()
    }

    /// `<q/>`
    pub fn tag(&mut self, q: &str) -> &mut Self {
        self.open(q).empty()
    }
}

/// Namespace bookkeeping for one part: the standard root set, declarations added for
/// fragments, and prefixes to add to `mc:Ignorable`.
pub(crate) struct NsTracker {
    root: &'static RootNs,
    extra: Vec<(String, String)>,
    extra_ignorable: Vec<String>,
    other_attrs: Vec<(String, String)>,
}

impl NsTracker {
    pub fn new(root: &'static RootNs) -> Self {
        Self {
            root,
            extra: Vec::new(),
            extra_ignorable: Vec::new(),
            other_attrs: Vec::new(),
        }
    }

    /// Seed from root attributes kept from the source part (see `read::root_extras`):
    /// `xmlns:p` declarations, an `mc:Ignorable` addition list and other attributes.
    pub fn seed(&mut self, attrs: &[(String, String)]) {
        for (k, v) in attrs {
            if let Some(p) = k.strip_prefix("xmlns:") {
                self.declare(p, v, false);
            } else if k == "xmlns" {
                self.declare("", v, false);
            } else if k == "mc:Ignorable" {
                for p in v.split_whitespace() {
                    if !self.extra_ignorable.iter().any(|q| q == p) {
                        self.extra_ignorable.push(p.to_owned());
                    }
                }
            } else if !self.other_attrs.iter().any(|(q, _)| q == k) {
                self.other_attrs.push((k.clone(), v.clone()));
            }
        }
    }

    fn standard(&self, prefix: &str) -> Option<&'static str> {
        self.root
            .decls
            .iter()
            .find(|(p, _)| *p == prefix)
            .map(|(_, u)| *u)
    }

    /// Try to declare `prefix` -> `uri` on the root. Returns false on a conflict (the
    /// prefix is already bound to another URI), in which case the caller declares it
    /// locally.
    fn declare(&mut self, prefix: &str, uri: &str, auto_ignorable: bool) -> bool {
        if let Some(u) = self.standard(prefix) {
            return u == uri;
        }
        if let Some((_, u)) = self.extra.iter().find(|(p, _)| p == prefix) {
            return u == uri;
        }
        self.extra.push((prefix.to_owned(), uri.to_owned()));
        if auto_ignorable
            && !prefix.is_empty()
            && ns::IGNORABLE_URIS.contains(&uri)
            && !self.is_ignorable(prefix)
        {
            self.extra_ignorable.push(prefix.to_owned());
        }
        true
    }

    /// Declare `prefix` on the root for a supplement or generated attribute. Returns
    /// false on a conflict, in which case the caller declares it locally.
    pub fn register(&mut self, prefix: &str, uri: &str) -> bool {
        self.declare(prefix, uri, true)
    }

    fn is_ignorable(&self, prefix: &str) -> bool {
        self.root.ignorable.split_whitespace().any(|p| p == prefix)
            || self.extra_ignorable.iter().any(|p| p == prefix)
    }

    /// Append an opaque fragment verbatim, registering the declarations it needs on the
    /// root, or declaring them locally when they conflict with the root.
    pub fn emit(&mut self, out: &mut String, op: &OpaqueXml) {
        let mut local: Vec<(String, String)> = Vec::new();
        for (p, u) in &op.ns {
            if !self.declare(p, u, true) {
                local.push((p.clone(), u.clone()));
            }
        }
        if local.is_empty() {
            out.push_str(&op.xml);
        } else {
            out.push_str(&inject_decls(&op.xml, &local));
        }
    }

    /// Register the namespaces of a fragment without emitting it (used when the
    /// fragment text is produced by a rewrite helper that already handles conflicts).
    pub fn emit_str(&mut self, out: &mut String, xml: &str, ns: &[(String, String)]) {
        let op = OpaqueXml {
            xml: xml.to_owned(),
            ns: ns.to_vec(),
            after: None,
            rel_ids: Vec::new(),
        };
        self.emit(out, &op);
    }

    /// The root start tag: `<qname decls... mc:Ignorable="..." other...>`.
    pub fn root_start(&self, qname: &str) -> String {
        let mut x = X::new();
        x.open(qname);
        for (p, u) in self.root.decls {
            x.a(&format!("xmlns:{p}"), u);
        }
        for (p, u) in &self.extra {
            if p.is_empty() {
                x.a("xmlns", u);
            } else {
                x.a(&format!("xmlns:{p}"), u);
            }
        }
        let declared = |p: &str| {
            self.root.decls.iter().any(|(d, _)| *d == p) || self.extra.iter().any(|(d, _)| d == p)
        };
        let has_mc = declared("mc");
        let mut ign: Vec<&str> = self.root.ignorable.split_whitespace().collect();
        for p in &self.extra_ignorable {
            if declared(p) && !ign.contains(&p.as_str()) {
                ign.push(p);
            }
        }
        if has_mc && !ign.is_empty() {
            x.a("mc:Ignorable", &ign.join(" "));
        }
        for (k, v) in &self.other_attrs {
            let prefix = k.split_once(':').map(|(p, _)| p);
            if prefix.is_none_or(|p| declared(p) || p == "xml") {
                x.a(k, v);
            }
        }
        x.gt();
        x.s
    }
}

/// Insert namespace declarations into every top-level start tag of `xml`.
pub(crate) fn inject_decls(xml: &str, decls: &[(String, String)]) -> String {
    let mut decl_text = String::new();
    for (p, u) in decls {
        if p.is_empty() {
            decl_text.push_str(" xmlns=\"");
        } else {
            decl_text.push_str(" xmlns:");
            decl_text.push_str(p);
            decl_text.push_str("=\"");
        }
        esc_attr_into(&mut decl_text, u);
        decl_text.push('"');
    }
    let mut out = String::with_capacity(xml.len() + decl_text.len() * 2);
    let mut depth: i32 = 0;
    let mut rest = xml;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        rest = &rest[lt..];
        let tag_end = find_tag_end(rest).unwrap_or(rest.len());
        let tag = &rest[..tag_end];
        let is_end = tag.starts_with("</");
        let is_special = tag.starts_with("<?") || tag.starts_with("<!");
        let self_closing = tag.ends_with("/>");
        if !is_end && !is_special && depth == 0 {
            let name_end = tag[1..]
                .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
                .map(|i| i + 1)
                .unwrap_or(tag.len());
            out.push_str(&tag[..name_end]);
            out.push_str(&decl_text);
            out.push_str(&tag[name_end..]);
        } else {
            out.push_str(tag);
        }
        if is_end {
            depth -= 1;
        } else if !is_special && !self_closing {
            depth += 1;
        }
        rest = &rest[tag_end..];
    }
    out.push_str(rest);
    out
}

/// Length of the markup construct at the start of `s` (which starts with `<`),
/// honouring quoted attribute values, comments, CDATA and processing instructions.
fn find_tag_end(s: &str) -> Option<usize> {
    if s.starts_with("<!--") {
        return s.find("-->").map(|i| i + 3);
    }
    if s.starts_with("<![CDATA[") {
        return s.find("]]>").map(|i| i + 3);
    }
    if s.starts_with("<?") {
        return s.find("?>").map(|i| i + 2);
    }
    let mut quote: Option<char> = None;
    for (i, c) in s.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return Some(i + 1),
            None => {}
        }
    }
    None
}

/// Canonical `prefix:local` name of a fragment's first element, resolving its prefix
/// through the fragment's own declarations or `op.ns`.
pub(crate) fn opaque_name(op: &OpaqueXml) -> Option<String> {
    let s = op.xml.trim_start();
    let s = s.strip_prefix('<')?;
    let end = s.find(|c: char| c.is_whitespace() || c == '/' || c == '>')?;
    let qname = &s[..end];
    let (prefix, local) = match qname.split_once(':') {
        Some((p, l)) => (p, l),
        None => ("", qname),
    };
    let t = op.xml.trim_start();
    let tag = t.get(..find_tag_end(t).unwrap_or(t.len())).unwrap_or("");
    let decl_key = if prefix.is_empty() {
        "xmlns=\"".to_owned()
    } else {
        format!("xmlns:{prefix}=\"")
    };
    let uri: Option<String> = tag
        .find(&decl_key)
        .and_then(|i| {
            let v = &tag[i + decl_key.len()..];
            v.find('"').map(|j| v[..j].to_owned())
        })
        .or_else(|| {
            op.ns
                .iter()
                .find(|(p, _)| p == prefix)
                .map(|(_, u)| u.clone())
        });
    match uri {
        Some(u) => match ns::canonical_prefix(&u) {
            Some(cp) => Some(format!("{cp}:{local}")),
            None => Some(format!("{{{u}}}{local}")),
        },
        None => Some(qname.to_owned()),
    }
}

/// Rewrite start tags inside a fragment. `f` is called for every element (with the
/// fragment's DOM) and returns the full new attribute list `(qname, value)` for the
/// elements it wants to change. Namespace declarations on rewritten tags are kept.
/// Returns the new fragment text, or the original text when nothing changed or the
/// fragment cannot be parsed.
/// Callback for [`rewrite_tags`]: the new attribute list for an element, or `None`.
type TagRewrite<'f> = dyn FnMut(&Dom<'_>, &Element<'_>) -> Option<Vec<(String, String)>> + 'f;

pub(crate) fn rewrite_tags(
    op: &OpaqueXml,
    mut f: impl FnMut(&Dom<'_>, &Element<'_>) -> Option<Vec<(String, String)>>,
) -> String {
    let res = dom::with_fragment(op, |d, offset| {
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        fn walk(
            d: &Dom<'_>,
            el: &Element<'_>,
            f: &mut TagRewrite<'_>,
            edits: &mut Vec<(usize, usize, String)>,
        ) {
            if let Some(attrs) = f(d, el) {
                let mut x = X::new();
                x.open(&el.qname);
                for (p, n) in &el.decls {
                    let k = if p.is_empty() {
                        "xmlns".to_owned()
                    } else {
                        format!("xmlns:{p}")
                    };
                    x.a(&k, d.uri(*n));
                }
                for (k, v) in &attrs {
                    x.a(k, v);
                }
                if el.is_empty_tag() {
                    x.empty();
                } else {
                    x.gt();
                }
                edits.push((el.range.start, el.start_tag_end, x.s));
            }
            for c in el.elems() {
                walk(d, c, f, edits);
            }
        }
        for c in d.root.elems() {
            walk(d, c, &mut f, &mut edits);
        }
        if edits.is_empty() {
            return None;
        }
        let src = d.src;
        let end = src.len() - "</aw:fragment>".len();
        let mut out = String::with_capacity(op.xml.len() + 64);
        let mut pos = offset;
        for (s, e, t) in edits {
            out.push_str(&src[pos..s]);
            out.push_str(&t);
            pos = e;
        }
        out.push_str(&src[pos..end]);
        Some(out)
    });
    match res {
        Ok(Some(s)) => s,
        _ => op.xml.clone(),
    }
}

/// The attributes `(qname, value)` of a fragment's first element, values unescaped.
pub(crate) fn fragment_attrs(op: &OpaqueXml) -> Vec<(String, String)> {
    dom::with_fragment(op, |d, _| {
        d.root
            .elems()
            .next()
            .map(|e| {
                e.attrs
                    .iter()
                    .map(|a| (a.qname.to_string(), a.value.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_and_strips_illegal_chars() {
        let mut s = String::new();
        esc_text_into(&mut s, "a<b>&c\u{1}\u{FFFF}\u{B}");
        assert_eq!(s, "a&lt;b&gt;&amp;c");
        let mut a = String::new();
        esc_attr_into(&mut a, "\"x\"\t\n");
        assert_eq!(a, "&quot;x&quot;&#9;&#10;");
    }

    #[test]
    fn builder_writes_elements() {
        let mut x = X::new();
        x.open("w:p")
            .gt()
            .val("w:pStyle", "Title")
            .open("w:r")
            .gt()
            .open("w:t")
            .gt()
            .text("a&b")
            .end("w:t")
            .end("w:r")
            .end("w:p");
        assert_eq!(
            x.s,
            "<w:p><w:pStyle w:val=\"Title\"/><w:r><w:t>a&amp;b</w:t></w:r></w:p>"
        );
    }

    #[test]
    fn repeated_attributes_are_written_once() {
        let mut x = X::new();
        x.open("w:p")
            .a("w14:paraId", "1")
            .a("w:val", "a")
            .a("val", "b")
            .a("w:valX", "c")
            .a("w14:paraId", "2")
            .gt()
            .open("w:r")
            .a("w14:paraId", "3")
            .empty();
        assert_eq!(
            x.s,
            r#"<w:p w14:paraId="1" w:val="a" val="b" w:valX="c"><w:r w14:paraId="3"/>"#
        );
        // A value that looks like an attribute does not count.
        let mut y = X::new();
        y.open("a").a("k", " j=\"x").a("j", "1").empty();
        assert_eq!(y.s, r#"<a k=" j=&quot;x" j="1"/>"#);
    }

    #[test]
    fn injects_declarations_into_top_level_tags_only() {
        let xml = r#"<a:x k="1>2"><a:y/></a:x><a:z/>"#;
        let out = inject_decls(xml, &[("a".into(), "urn:a".into())]);
        assert_eq!(
            out,
            r#"<a:x xmlns:a="urn:a" k="1>2"><a:y/></a:x><a:z xmlns:a="urn:a"/>"#
        );
    }

    #[test]
    fn tracker_declares_and_resolves_conflicts() {
        let mut t = NsTracker::new(&ns::HDR_ROOT);
        let mut out = String::new();
        t.emit(
            &mut out,
            &OpaqueXml {
                xml: "<x:a/>".into(),
                ns: vec![("x".into(), "urn:x".into())],
                after: None,
                rel_ids: vec![],
            },
        );
        t.emit(
            &mut out,
            &OpaqueXml {
                xml: "<x:b/>".into(),
                ns: vec![("x".into(), "urn:other".into())],
                after: None,
                rel_ids: vec![],
            },
        );
        t.emit(
            &mut out,
            &OpaqueXml {
                xml: "<w16du:c/>".into(),
                ns: vec![("w16du".into(), ns::W16DU.into())],
                after: None,
                rel_ids: vec![],
            },
        );
        assert_eq!(out, r#"<x:a/><x:b xmlns:x="urn:other"/><w16du:c/>"#);
        let root = t.root_start("w:hdr");
        assert!(root.contains(r#"xmlns:x="urn:x""#));
        assert!(root.contains(&format!(r#"xmlns:w16du="{}""#, ns::W16DU)));
        assert!(root.contains(r#"mc:Ignorable="w14 w15 wp14 w16du""#));
    }

    #[test]
    fn opaque_name_resolves_prefix() {
        let op = OpaqueXml {
            xml: "<q:frame q:v=\"1\"/>".into(),
            ns: vec![("q".into(), ns::W.into())],
            after: None,
            rel_ids: vec![],
        };
        assert_eq!(opaque_name(&op).as_deref(), Some("w:frame"));
        let op = OpaqueXml {
            xml: "<z:k xmlns:z=\"urn:z\"/>".into(),
            ns: vec![],
            after: None,
            rel_ids: vec![],
        };
        assert_eq!(opaque_name(&op).as_deref(), Some("{urn:z}k"));
    }

    #[test]
    fn rewrites_selected_start_tags() {
        let op = OpaqueXml {
            xml: r#"<w:drawing><wp:docPr id="5" name="P &amp; Q"/><a:blip xmlns:a="urn:a" r:embed="rId1"></a:blip></w:drawing>"#.into(),
            ns: vec![("w".into(), ns::W.into()), ("wp".into(), ns::WP.into()), ("r".into(), ns::R.into())],
            after: None,
            rel_ids: vec![],
        };
        let out = rewrite_tags(&op, |d, e| {
            if e.is(crate::ns::NsId::WP, "docPr") {
                Some(
                    e.attrs
                        .iter()
                        .map(|a| {
                            (
                                a.qname.to_string(),
                                if a.local() == "id" {
                                    "9".into()
                                } else {
                                    a.value.to_string()
                                },
                            )
                        })
                        .collect(),
                )
            } else if d.uri(e.ns) == "urn:a" {
                Some(vec![("r:embed".into(), "rIdAx1".into())])
            } else {
                None
            }
        });
        assert_eq!(
            out,
            r#"<w:drawing><wp:docPr id="9" name="P &amp; Q"/><a:blip xmlns:a="urn:a" r:embed="rIdAx1"></a:blip></w:drawing>"#
        );
    }
}
