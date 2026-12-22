//! Writing story content: blocks, paragraphs, runs, fields, hyperlinks, revisions,
//! tables, images and read-through wrappers.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use aw_model::*;

use super::props::{self as wp, revision_attrs, revision_name};
use super::{PartOut, Shared};
use crate::conv;
use crate::ns::{self, NsId};
use crate::opc;
use crate::xml::{self, X};

/// What is open while a paragraph's content is written.
#[derive(Default)]
struct Cur<'a> {
    link: Option<&'a Arc<Hyperlink>>,
    rev: Option<(&'a Arc<Revision>, &'static str)>,
    run: Option<&'a Arc<RunProps>>,
    text: String,
    wraps: Vec<String>,
}

/// Writes the stories of one part.
pub(crate) struct StoryWriter<'s, 'd> {
    pub sh: &'s mut Shared<'d>,
    pub part: &'s mut PartOut,
    pub note_kind: Option<NoteKind>,
    skip: HashSet<usize>,
    seq: usize,
    bookmarks: HashMap<i64, VecDeque<i64>>,
    /// Closing tags of the block-level wrappers (content controls, custom XML) that
    /// are open, innermost last.
    block_wraps: Vec<String>,
    /// How many of `block_wraps` belong to enclosing block lists: a paragraph may only
    /// close wrappers opened in its own block list, so a wrapper end that was moved
    /// into a table cell can never close an element outside the cell.
    block_base: usize,
}

/// Markers in writing order: stable by offset, offsets clamped to the text.
fn sorted_markers(p: &Paragraph) -> Vec<(usize, &MarkerKind)> {
    let len = p.text.len();
    let mut v: Vec<(usize, &MarkerKind)> = p
        .markers
        .iter()
        .map(|m| {
            let mut off = (m.offset as usize).min(len);
            while off < len && !p.text.is_char_boundary(off) {
                off += 1;
            }
            (off, &m.kind)
        })
        .collect();
    v.sort_by_key(|(o, _)| *o);
    v
}

fn wrapper_kind(k: &MarkerKind) -> Option<&str> {
    match k {
        MarkerKind::Opaque(op) => match op.after.as_deref() {
            Some(
                a @ (conv::WRAP_INLINE | conv::WRAP_END | conv::WRAP_BLOCK | conv::WRAP_BLOCK_END),
            ) => Some(a),
            _ => None,
        },
        _ => None,
    }
}

/// True for a wrapper mark kept in an `extra` list (see `conv::WRAP_PREFIX`).
fn is_wrap(op: &OpaqueXml) -> bool {
    op.after
        .as_deref()
        .is_some_and(|a| a.starts_with(conv::WRAP_PREFIX))
}

/// The wrapper marks of one kind in an `extra` list, in order.
fn wraps<'a>(extra: &'a [OpaqueXml], kind: &'a str) -> impl Iterator<Item = &'a OpaqueXml> {
    extra
        .iter()
        .filter(move |o| o.after.as_deref() == Some(kind))
}

/// True for a verbatim `w:footnoteReference` / `w:endnoteReference` whose custom mark
/// follows it (`w:customMarkFollows` on).
fn custom_mark_reference(xml: &str) -> bool {
    let t = xml.trim_start();
    (t.starts_with("<w:footnoteReference") || t.starts_with("<w:endnoteReference"))
        && ["1", "true", "on"].iter().any(|v| {
            t.contains(&format!("w:customMarkFollows=\"{v}\""))
                || t.contains(&format!("w:customMarkFollows='{v}'"))
        })
}

fn needs_preserve(t: &str) -> bool {
    t.starts_with(' ') || t.ends_with(' ') || t.contains("  ")
}

/// A piece of a (possibly nested) field instruction.
enum Piece {
    Text(String),
    Field {
        instr: Vec<Piece>,
        result: Vec<Piece>,
    },
}

fn parse_pieces(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    stops: &[char],
    depth: usize,
) -> (Vec<Piece>, Option<char>) {
    let mut out = Vec::new();
    let mut buf = String::new();
    while let Some(c) = chars.next() {
        if stops.contains(&c) {
            if !buf.is_empty() {
                out.push(Piece::Text(std::mem::take(&mut buf)));
            }
            return (out, Some(c));
        }
        if c == conv::INSTR_OPEN && depth < 32 {
            if !buf.is_empty() {
                out.push(Piece::Text(std::mem::take(&mut buf)));
            }
            let (instr, t) = parse_pieces(chars, &[conv::INSTR_SEP, conv::INSTR_CLOSE], depth + 1);
            let result = if t == Some(conv::INSTR_SEP) {
                parse_pieces(chars, &[conv::INSTR_CLOSE], depth + 1).0
            } else {
                Vec::new()
            };
            out.push(Piece::Field { instr, result });
            continue;
        }
        if c == conv::INSTR_SEP || c == conv::INSTR_CLOSE {
            continue;
        }
        buf.push(c);
    }
    if !buf.is_empty() {
        out.push(Piece::Text(buf));
    }
    (out, None)
}

impl<'s, 'd> StoryWriter<'s, 'd> {
    pub fn new(sh: &'s mut Shared<'d>, part: &'s mut PartOut, note_kind: Option<NoteKind>) -> Self {
        Self {
            sh,
            part,
            note_kind,
            skip: HashSet::new(),
            seq: 0,
            bookmarks: HashMap::new(),
            block_wraps: Vec::new(),
            block_base: 0,
        }
    }

    /// Write one story's blocks. Field markers are balanced first (unmatched ones are
    /// dropped) and the story always ends with a paragraph.
    pub fn story(&mut self, blocks: &[&Block], out: &mut String) {
        self.plan_fields(blocks);
        self.seq = 0;
        self.bookmarks.clear();
        self.blocks(blocks, out, true);
    }

    fn plan_fields(&mut self, blocks: &[&Block]) {
        fn walk(
            blocks: &[&Block],
            seq: &mut usize,
            stack: &mut Vec<(usize, Option<usize>)>,
            skip: &mut HashSet<usize>,
        ) {
            for b in blocks {
                match b {
                    Block::Paragraph(p) => {
                        for (_, k) in sorted_markers(p) {
                            match k {
                                MarkerKind::FieldBegin { .. } => {
                                    *seq += 1;
                                    stack.push((*seq, None));
                                }
                                MarkerKind::FieldSeparate => {
                                    *seq += 1;
                                    match stack.last_mut() {
                                        Some(f) if f.1.is_none() => f.1 = Some(*seq),
                                        _ => {
                                            skip.insert(*seq);
                                        }
                                    }
                                }
                                MarkerKind::FieldEnd => {
                                    *seq += 1;
                                    if stack.pop().is_none() {
                                        skip.insert(*seq);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    Block::Table(t) => {
                        for r in &t.rows {
                            for c in &r.cells {
                                let inner: Vec<&Block> = c.blocks.iter().collect();
                                walk(&inner, seq, stack, skip);
                            }
                        }
                    }
                    Block::Opaque(_) => {}
                }
            }
        }
        self.skip.clear();
        let mut seq = 0;
        let mut stack = Vec::new();
        walk(blocks, &mut seq, &mut stack, &mut self.skip);
        for (b, s) in stack {
            self.skip.insert(b);
            if let Some(s) = s {
                self.skip.insert(s);
            }
        }
    }

    fn blocks(&mut self, blocks: &[&Block], out: &mut String, end_with_p: bool) {
        let base = self.block_wraps.len();
        let outer_base = std::mem::replace(&mut self.block_base, base);
        for b in blocks {
            match b {
                Block::Paragraph(p) => self.paragraph(p, out),
                Block::Table(t) => self.table(t, out),
                Block::Opaque(op) => self.opaque(op, out),
            }
        }
        while self.block_wraps.len() > base {
            if let Some(c) = self.block_wraps.pop() {
                out.push_str(&c);
            }
        }
        self.block_base = outer_base;
        if end_with_p && !matches!(blocks.last(), Some(Block::Paragraph(_))) {
            out.push_str("<w:p/>");
        }
    }

    /// Emit verbatim XML, renumbering duplicate `wp:docPr` ids.
    fn opaque(&mut self, op: &OpaqueXml, out: &mut String) {
        if !op.xml.contains("docPr") {
            self.part.ns.emit(out, op);
            return;
        }
        let sh = &mut *self.sh;
        let mut changed = false;
        let patched = xml::rewrite_tags(op, |_, e| {
            if !e.is(NsId::WP, "docPr") {
                return None;
            }
            let id = e
                .attr(NsId::NONE, "id")
                .and_then(|v| v.trim().parse::<u64>().ok());
            let keep = id.filter(|i| *i > 0 && sh.claim_docpr(*i));
            if keep.is_some() {
                return None;
            }
            let fresh = sh.fresh_docpr();
            changed = true;
            Some(
                e.attrs
                    .iter()
                    .map(|a| {
                        let v = if a.ns == NsId::NONE && a.local() == "id" {
                            fresh.to_string()
                        } else {
                            a.value.to_string()
                        };
                        (a.qname.to_string(), v)
                    })
                    .collect(),
            )
        });
        if changed {
            self.part.ns.emit_str(out, &patched, &op.ns);
        } else {
            self.part.ns.emit(out, op);
        }
    }

    fn open_wrapper(&mut self, op: &OpaqueXml, out: &mut String) -> String {
        let shell = op.xml.as_str();
        let split = shell.rfind("</").unwrap_or(shell.len());
        let (open, close) = shell.split_at(split);
        let is_sdt = xml::opaque_name(op).as_deref() == Some("w:sdt");
        self.part.ns.emit_str(out, open, &op.ns);
        if is_sdt {
            out.push_str("<w:sdtContent>");
            format!("</w:sdtContent>{close}")
        } else {
            close.to_owned()
        }
    }

    // -----------------------------------------------------------------------
    // Paragraphs
    // -----------------------------------------------------------------------

    fn paragraph(&mut self, p: &Paragraph, out: &mut String) {
        let markers = sorted_markers(p);
        for (_, k) in &markers {
            if wrapper_kind(k) == Some(conv::WRAP_BLOCK)
                && let MarkerKind::Opaque(op) = k
            {
                let close = self.open_wrapper(op, out);
                self.block_wraps.push(close);
            }
        }
        let mut x = X::new();
        x.open("w:p");
        for (k, v) in &p.attrs {
            if k == "w14:paraId" && !self.sh.claim_para_id(v) {
                continue;
            }
            if let Some((pfx, _)) = k.split_once(':')
                && pfx != "xmlns"
                && let Some(u) = ns::canonical_uri(pfx)
                && !self.part.ns.register(pfx, u)
            {
                continue;
            }
            x.a(k, v);
        }
        let mut body = String::new();
        let sect = p.props.section.as_ref().map(|s| self.sect_string(s));
        let mark_rev = p
            .mark_rev
            .as_ref()
            .map(|r| (r.as_ref(), self.sh.rev_id(r.id)));
        wp::write_ppr(
            &p.props,
            &p.mark,
            mark_rev,
            sect,
            &mut self.part.ns,
            &mut body,
        );
        let empty = self.sh.empty_props.clone();
        self.content(p, &markers, &empty, &mut body);
        if body.is_empty() {
            x.empty();
            out.push_str(&x.s);
        } else {
            x.gt();
            out.push_str(&x.s);
            out.push_str(&body);
            out.push_str("</w:p>");
        }
        for (_, k) in &markers {
            if wrapper_kind(k) == Some(conv::WRAP_BLOCK_END)
                && self.block_wraps.len() > self.block_base
                && let Some(c) = self.block_wraps.pop()
            {
                out.push_str(&c);
            }
        }
    }

    /// Render a section's `w:sectPr`, adding header/footer relationships.
    pub fn sect_string(&mut self, s: &SectionProps) -> String {
        let mut refs: Vec<(&'static str, String)> = Vec::new();
        let kind_str = |k: HdrFtrKind| match k {
            HdrFtrKind::Default => "default",
            HdrFtrKind::First => "first",
            HdrFtrKind::Even => "even",
        };
        for (list, name, rel) in [
            (&s.headers, "w:headerReference", ns::REL_HEADER),
            (&s.footers, "w:footerReference", ns::REL_FOOTER),
        ] {
            for r in list {
                let Some(part) = self.sh.hf_part(r.id) else {
                    continue;
                };
                let target = opc::relative_target(&self.part.name, &part);
                let rid = self.part.rels.add(rel, &target, false);
                let mut x = X::new();
                x.open(name)
                    .a("w:type", kind_str(r.kind))
                    .a("r:id", &rid)
                    .empty();
                refs.push((name, x.s));
            }
        }
        let mut out = String::new();
        wp::write_sect(s, refs, &mut self.part.ns, &mut out);
        out
    }

    fn content<'a>(
        &mut self,
        p: &'a Paragraph,
        markers: &[(usize, &'a MarkerKind)],
        empty: &'a Arc<RunProps>,
        out: &mut String,
    ) {
        let text = p.text.as_str();
        // Segments covering the whole text on char boundaries.
        let mut segs: Vec<(std::ops::Range<usize>, Option<&'a Span>)> = Vec::new();
        let mut pos = 0usize;
        for s in &p.spans {
            if pos >= text.len() {
                break;
            }
            let mut end = (pos + s.len as usize).min(text.len());
            while end < text.len() && !text.is_char_boundary(end) {
                end += 1;
            }
            if end > pos {
                segs.push((pos..end, Some(s)));
            }
            pos = end;
        }
        if pos < text.len() {
            segs.push((pos..text.len(), None));
        }
        let mut cur: Cur<'a> = Cur::default();
        let mut mi = 0usize;
        let mut obj = 0usize;
        for (range, span) in &segs {
            let seg_text = &text[range.clone()];
            for (i, ch) in seg_text.char_indices() {
                let off = range.start + i;
                while mi < markers.len() && markers[mi].0 <= off {
                    self.marker(markers[mi].1, &mut cur, out);
                    mi += 1;
                }
                let props: &'a Arc<RunProps> = match span {
                    Some(s) => &s.props,
                    None => empty,
                };
                let (link, rev) = match span {
                    Some(s) => (s.link.as_ref(), s.rev.as_ref()),
                    None => (None, None),
                };
                // Fields and paragraph-level objects are not run content: open the
                // hyperlink/revision containers but no run for them.
                let standalone = ch == CH_OBJECT
                    && match p.objects.get(obj) {
                        Some(InlineObject::Field { .. }) => true,
                        Some(InlineObject::Opaque { xml, .. }) => {
                            xml.after.as_deref() == Some(conv::PARA_LEVEL)
                        }
                        _ => false,
                    };
                // Objects written in a run of their own open it themselves, so no empty
                // run is left in front of them.
                let own_run = ch == CH_OBJECT
                    && matches!(
                        p.objects.get(obj),
                        Some(
                            InlineObject::Image(_)
                                | InlineObject::FootnoteRef(_)
                                | InlineObject::EndnoteRef(_)
                                | InlineObject::Opaque { .. }
                        )
                    );
                self.ensure(
                    link,
                    rev,
                    (!standalone && !own_run).then_some(props),
                    &mut cur,
                    out,
                );
                match ch {
                    '\t' => self.run_elem("<w:tab/>", &mut cur, out),
                    CH_LINE_BREAK => self.run_elem("<w:br/>", &mut cur, out),
                    CH_PAGE_BREAK => self.run_elem("<w:br w:type=\"page\"/>", &mut cur, out),
                    CH_COLUMN_BREAK => self.run_elem("<w:br w:type=\"column\"/>", &mut cur, out),
                    CH_NB_HYPHEN => self.run_elem("<w:noBreakHyphen/>", &mut cur, out),
                    CH_SOFT_HYPHEN => self.run_elem("<w:softHyphen/>", &mut cur, out),
                    CH_OBJECT => {
                        if let Some(o) = p.objects.get(obj) {
                            self.object(o, props, &mut cur, out);
                        }
                        obj += 1;
                    }
                    c => cur.text.push(c),
                }
            }
        }
        while mi < markers.len() {
            self.marker(markers[mi].1, &mut cur, out);
            mi += 1;
        }
        self.close_link(&mut cur, out);
        while let Some(c) = cur.wraps.pop() {
            out.push_str(&c);
        }
    }

    fn flush_text(&mut self, cur: &mut Cur<'_>, out: &mut String) {
        if cur.text.is_empty() {
            return;
        }
        let tag = if cur.rev.is_some_and(|(r, _)| r.kind == RevisionKind::Delete) {
            "w:delText"
        } else {
            "w:t"
        };
        let mut x = X::new();
        x.open(tag);
        if needs_preserve(&cur.text) {
            x.a("xml:space", "preserve");
        }
        x.gt().text(&cur.text).end(tag);
        out.push_str(&x.s);
        cur.text.clear();
    }

    fn close_run(&mut self, cur: &mut Cur<'_>, out: &mut String) {
        self.flush_text(cur, out);
        if cur.run.take().is_some() {
            out.push_str("</w:r>");
        }
    }

    fn close_rev(&mut self, cur: &mut Cur<'_>, out: &mut String) {
        self.close_run(cur, out);
        if let Some((_, name)) = cur.rev.take() {
            out.push_str("</");
            out.push_str(name);
            out.push('>');
        }
    }

    fn close_link(&mut self, cur: &mut Cur<'_>, out: &mut String) {
        self.close_rev(cur, out);
        if cur.link.take().is_some() {
            out.push_str("</w:hyperlink>");
        }
    }

    fn rpr_string(&mut self, props: &RunProps) -> String {
        let key = props as *const RunProps as usize;
        if props.extra.is_empty()
            && let Some(s) = self.sh.rpr_cache.get(&key)
        {
            return s.clone();
        }
        let mut s = String::new();
        wp::write_rpr(props, None, &mut self.part.ns, &mut s);
        if props.extra.is_empty() {
            self.sh.rpr_cache.insert(key, s.clone());
        }
        s
    }

    fn open_run<'a>(&mut self, props: &'a Arc<RunProps>, cur: &mut Cur<'a>, out: &mut String) {
        out.push_str("<w:r>");
        let r = self.rpr_string(props);
        out.push_str(&r);
        cur.run = Some(props);
    }

    fn ensure<'a>(
        &mut self,
        link: Option<&'a Arc<Hyperlink>>,
        rev: Option<&'a Arc<Revision>>,
        props: Option<&'a Arc<RunProps>>,
        cur: &mut Cur<'a>,
        out: &mut String,
    ) {
        let same_link = match (cur.link, link) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
            _ => false,
        };
        if !same_link {
            self.close_link(cur, out);
            if let Some(l) = link {
                self.open_link(l, out);
                cur.link = Some(l);
            }
        }
        let same_rev = match (cur.rev, rev) {
            (None, None) => true,
            (Some((a, _)), Some(b)) => Arc::ptr_eq(a, b) || a == b,
            _ => false,
        };
        if !same_rev {
            self.close_rev(cur, out);
            if let Some(r) = rev {
                let name = revision_name(r);
                let id = self.sh.rev_id(r.id);
                let mut x = X::new();
                x.open(name);
                revision_attrs(&mut x, r, id);
                x.gt();
                out.push_str(&x.s);
                cur.rev = Some((r, name));
            }
        }
        match props {
            Some(props) => {
                let same_run = cur.run.is_some_and(|r| Arc::ptr_eq(r, props) || r == props);
                if !same_run {
                    self.close_run(cur, out);
                    self.open_run(props, cur, out);
                }
            }
            None => self.close_run(cur, out),
        }
    }

    fn open_link(&mut self, l: &Hyperlink, out: &mut String) {
        let mut x = X::new();
        x.open("w:hyperlink");
        if let Some(url) = &l.url {
            let rid = self.part.rels.add(ns::REL_HYPERLINK, url, true);
            x.a("r:id", &rid);
        }
        x.ao("w:anchor", l.anchor.as_deref())
            .ao("w:tooltip", l.tooltip.as_deref());
        for (k, v) in &l.extra_attrs {
            if let Some((pfx, _)) = k.split_once(':')
                && pfx != "xmlns"
                && let Some(u) = ns::canonical_uri(pfx)
                && !self.part.ns.register(pfx, u)
            {
                continue;
            }
            x.a(k, v);
        }
        if l.history {
            x.a("w:history", "1");
        }
        x.gt();
        out.push_str(&x.s);
    }

    /// An element inside the current run.
    fn run_elem(&mut self, xml: &str, cur: &mut Cur<'_>, out: &mut String) {
        self.flush_text(cur, out);
        out.push_str(xml);
    }

    fn is_deleted(cur: &Cur<'_>) -> bool {
        cur.rev.is_some_and(|(r, _)| r.kind == RevisionKind::Delete)
    }

    // -----------------------------------------------------------------------
    // Markers
    // -----------------------------------------------------------------------

    fn marker<'a>(&mut self, k: &'a MarkerKind, cur: &mut Cur<'a>, out: &mut String) {
        match k {
            MarkerKind::BookmarkStart { id, name } => {
                self.close_run(cur, out);
                let new = self.bookmark_start(*id);
                let mut x = X::new();
                x.open("w:bookmarkStart")
                    .an("w:id", new)
                    .a("w:name", name)
                    .empty();
                out.push_str(&x.s);
            }
            MarkerKind::BookmarkEnd { id } => {
                self.close_run(cur, out);
                let new = self.bookmark_end(*id);
                let mut x = X::new();
                x.open("w:bookmarkEnd").an("w:id", new).empty();
                out.push_str(&x.s);
            }
            MarkerKind::CommentStart { id }
            | MarkerKind::CommentEnd { id }
            | MarkerKind::CommentRef { id }
                if !self.sh.has_comment(*id) => {}
            MarkerKind::CommentStart { id } => {
                self.close_run(cur, out);
                let mut x = X::new();
                x.open("w:commentRangeStart").an("w:id", *id).empty();
                out.push_str(&x.s);
            }
            MarkerKind::CommentEnd { id } => {
                self.close_run(cur, out);
                let mut x = X::new();
                x.open("w:commentRangeEnd").an("w:id", *id).empty();
                out.push_str(&x.s);
            }
            MarkerKind::CommentRef { id } => {
                self.close_run(cur, out);
                let mut x = X::new();
                x.open("w:r").gt();
                if let Some(style) = self.sh.doc.styles.by_name("annotation reference") {
                    x.open("w:rPr").gt().val("w:rStyle", &style.id).end("w:rPr");
                }
                x.open("w:commentReference")
                    .an("w:id", *id)
                    .empty()
                    .end("w:r");
                out.push_str(&x.s);
            }
            MarkerKind::FieldBegin { instr, extra } => {
                self.seq += 1;
                if self.skip.contains(&self.seq) {
                    return;
                }
                self.close_run(cur, out);
                let del = Self::is_deleted(cur);
                match extra {
                    Some(op) => {
                        out.push_str("<w:r>");
                        self.part.ns.emit(out, op);
                        out.push_str("</w:r>");
                    }
                    None => out.push_str("<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r>"),
                }
                self.instr_runs(instr, "", del, out);
            }
            MarkerKind::FieldSeparate => {
                self.seq += 1;
                if self.skip.contains(&self.seq) {
                    return;
                }
                self.close_run(cur, out);
                out.push_str("<w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>");
            }
            MarkerKind::FieldEnd => {
                self.seq += 1;
                if self.skip.contains(&self.seq) {
                    return;
                }
                self.close_run(cur, out);
                out.push_str("<w:r><w:fldChar w:fldCharType=\"end\"/></w:r>");
            }
            MarkerKind::Opaque(op) => match op.after.as_deref() {
                Some(conv::WRAP_INLINE) => {
                    self.close_link(cur, out);
                    let close = self.open_wrapper(op, out);
                    cur.wraps.push(close);
                }
                Some(conv::WRAP_END) => {
                    self.close_link(cur, out);
                    if let Some(c) = cur.wraps.pop() {
                        out.push_str(&c);
                    }
                }
                Some(conv::WRAP_BLOCK) | Some(conv::WRAP_BLOCK_END) => {}
                _ => {
                    self.close_run(cur, out);
                    match xml::opaque_name(op).as_deref() {
                        // Bookmarks we keep verbatim (table-column bookmarks) share the
                        // id space of modelled ones.
                        Some(n @ ("w:bookmarkStart" | "w:bookmarkEnd")) => {
                            let start = n == "w:bookmarkStart";
                            let renumbered = self.renumber_opaque_bookmark(op, start);
                            self.opaque(&renumbered, out);
                        }
                        _ => self.opaque(op, out),
                    }
                }
            },
        }
    }

    /// Id written for a bookmark start: kept when still free, else a fresh one. Starts
    /// are paired with ends of the same original id in order.
    fn bookmark_start(&mut self, id: i64) -> i64 {
        let new = self.sh.bookmark_id(id);
        self.bookmarks.entry(id).or_default().push_back(new);
        new
    }

    fn bookmark_end(&mut self, id: i64) -> i64 {
        self.bookmarks
            .get_mut(&id)
            .and_then(VecDeque::pop_front)
            .unwrap_or(id)
    }

    fn renumber_opaque_bookmark(&mut self, op: &OpaqueXml, start: bool) -> OpaqueXml {
        let mut changed = false;
        let mut done = false;
        let xml = xml::rewrite_tags(op, |_, e| {
            if done || !(e.is(NsId::W, "bookmarkStart") || e.is(NsId::W, "bookmarkEnd")) {
                return None;
            }
            done = true;
            let old = e.wattr("id").and_then(|v| v.trim().parse::<i64>().ok())?;
            let new = if start {
                self.bookmark_start(old)
            } else {
                self.bookmark_end(old)
            };
            if new == old {
                return None;
            }
            changed = true;
            Some(
                e.attrs
                    .iter()
                    .map(|a| {
                        let v = if a.local() == "id" {
                            new.to_string()
                        } else {
                            a.value.to_string()
                        };
                        (a.qname.to_string(), v)
                    })
                    .collect(),
            )
        });
        if changed {
            OpaqueXml { xml, ..op.clone() }
        } else {
            op.clone()
        }
    }

    /// Runs for a field instruction (nested fields decoded) with `rpr` on each run.
    fn instr_runs(&mut self, instr: &str, rpr: &str, del: bool, out: &mut String) {
        let mut chars = instr.chars().peekable();
        let (pieces, _) = parse_pieces(&mut chars, &[], 0);
        self.pieces(&pieces, rpr, del, true, out);
    }

    fn pieces(&mut self, pieces: &[Piece], rpr: &str, del: bool, instr: bool, out: &mut String) {
        for p in pieces {
            match p {
                Piece::Text(t) => {
                    let tag = match (instr, del) {
                        (true, false) => "w:instrText",
                        (true, true) => "w:delInstrText",
                        (false, false) => "w:t",
                        (false, true) => "w:delText",
                    };
                    let mut x = X::new();
                    x.open("w:r").gt().raw(rpr).open(tag);
                    if instr || needs_preserve(t) {
                        x.a("xml:space", "preserve");
                    }
                    x.gt().text(t).end(tag).end("w:r");
                    out.push_str(&x.s);
                }
                Piece::Field { instr: i, result } => {
                    out.push_str("<w:r>");
                    out.push_str(rpr);
                    out.push_str("<w:fldChar w:fldCharType=\"begin\"/></w:r>");
                    self.pieces(i, rpr, del, true, out);
                    out.push_str("<w:r>");
                    out.push_str(rpr);
                    out.push_str("<w:fldChar w:fldCharType=\"separate\"/></w:r>");
                    self.pieces(result, rpr, del, false, out);
                    out.push_str("<w:r>");
                    out.push_str(rpr);
                    out.push_str("<w:fldChar w:fldCharType=\"end\"/></w:r>");
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Inline objects
    // -----------------------------------------------------------------------

    fn object<'a>(
        &mut self,
        o: &'a InlineObject,
        props: &'a Arc<RunProps>,
        cur: &mut Cur<'a>,
        out: &mut String,
    ) {
        match o {
            InlineObject::Image(img) => {
                // A picture gets a run of its own, as Word writes it.
                self.close_run(cur, out);
                self.open_run(props, cur, out);
                self.image(img, out);
                self.close_run(cur, out);
            }
            InlineObject::Symbol { font, code } => {
                let mut x = X::new();
                x.open("w:sym")
                    .a("w:font", font)
                    .a("w:char", &format!("{code:04X}"))
                    .empty();
                self.run_elem(&x.s, cur, out);
            }
            InlineObject::FootnoteRef(id) => {
                let mut x = X::new();
                x.open("w:footnoteReference").an("w:id", id.0).empty();
                self.own_run(&x.s, props, cur, out);
            }
            InlineObject::EndnoteRef(id) => {
                let mut x = X::new();
                x.open("w:endnoteReference").an("w:id", id.0).empty();
                self.own_run(&x.s, props, cur, out);
            }
            InlineObject::NoteNumber => {
                let tag = if self.note_kind == Some(NoteKind::Endnote) {
                    "<w:endnoteRef/>"
                } else {
                    "<w:footnoteRef/>"
                };
                self.run_elem(tag, cur, out);
            }
            InlineObject::Field {
                kind: _,
                instr,
                cached,
                simple,
            } => {
                self.close_run(cur, out);
                let rpr = self.rpr_string(props);
                let del = Self::is_deleted(cur);
                if *simple && cur.rev.is_none() {
                    let mut x = X::new();
                    x.open("w:fldSimple")
                        .a("w:instr", instr)
                        .gt()
                        .open("w:r")
                        .gt()
                        .raw(&rpr);
                    if !cached.is_empty() {
                        x.open("w:t");
                        if needs_preserve(cached) {
                            x.a("xml:space", "preserve");
                        }
                        x.gt().text(cached).end("w:t");
                    }
                    x.end("w:r").end("w:fldSimple");
                    out.push_str(&x.s);
                } else {
                    // The verbatim children of the run properties (an `w:rPrChange`
                    // with its revision id, effects...) go on one run only, the result
                    // (or the begin run when there is no result): repeating them on
                    // every field run would duplicate their ids.
                    let bare = if props.extra.is_empty() {
                        rpr.clone()
                    } else {
                        let mut b = (**props).clone();
                        b.extra.clear();
                        let mut s = String::new();
                        wp::write_rpr(&b, None, &mut self.part.ns, &mut s);
                        s
                    };
                    let r = |p: &str, s: &str| format!("<w:r>{p}{s}</w:r>");
                    let begin_rpr = if cached.is_empty() { &rpr } else { &bare };
                    out.push_str(&r(begin_rpr, "<w:fldChar w:fldCharType=\"begin\"/>"));
                    self.instr_runs(instr, &bare, del, out);
                    out.push_str(&r(&bare, "<w:fldChar w:fldCharType=\"separate\"/>"));
                    if !cached.is_empty() {
                        let tag = if del { "w:delText" } else { "w:t" };
                        let mut x = X::new();
                        x.open(tag);
                        if needs_preserve(cached) {
                            x.a("xml:space", "preserve");
                        }
                        x.gt().text(cached).end(tag);
                        out.push_str(&r(&rpr, &x.s));
                    }
                    out.push_str(&r(&bare, "<w:fldChar w:fldCharType=\"end\"/>"));
                }
            }
            InlineObject::Opaque { xml, .. } => {
                if xml.after.as_deref() == Some(conv::PARA_LEVEL) {
                    self.close_run(cur, out);
                    self.opaque(xml, out);
                } else if custom_mark_reference(&xml.xml) {
                    // A note reference with its own mark (`w:customMarkFollows`): the
                    // mark is the text that follows in the same run, so the run stays
                    // open for it (in a run of its own, the reference would get an
                    // automatic number and the mark would be plain text after it).
                    self.close_run(cur, out);
                    self.open_run(props, cur, out);
                    self.opaque(xml, out);
                } else {
                    // Run content we keep verbatim (ruby, positional tabs, drawings,
                    // embedded objects) gets a run of its own, as Word writes it, so it
                    // never shares a run with neighbouring text.
                    self.close_run(cur, out);
                    self.open_run(props, cur, out);
                    self.opaque(xml, out);
                    self.close_run(cur, out);
                }
            }
        }
    }

    /// Write `xml` (a note reference) in a run of its own with `props`: Word never puts
    /// a footnote or endnote reference in the same run as text (a reference inside a
    /// deletion would otherwise share a run with `w:delText`).
    fn own_run<'a>(
        &mut self,
        xml: &str,
        props: &'a Arc<RunProps>,
        cur: &mut Cur<'a>,
        out: &mut String,
    ) {
        self.close_run(cur, out);
        self.open_run(props, cur, out);
        out.push_str(xml);
        self.close_run(cur, out);
    }

    fn image(&mut self, img: &InlineImage, out: &mut String) {
        let Some(part) = self.sh.image_part(img.image) else {
            return;
        };
        let target = opc::relative_target(&self.part.name, &part);
        let rid = self.part.rels.add(ns::REL_IMAGE, &target, false);
        let id = self.sh.fresh_docpr();
        if let Some(orig) = &img.original {
            let mut blip_done = false;
            let patched = xml::rewrite_tags(orig, |_, e| {
                let set = |e: &crate::dom::Element<'_>,
                           f: &dyn Fn(&str, &str) -> Option<String>|
                 -> Vec<(String, String)> {
                    e.attrs
                        .iter()
                        .map(|a| {
                            (
                                a.qname.to_string(),
                                f(a.local(), &a.value).unwrap_or_else(|| a.value.to_string()),
                            )
                        })
                        .collect()
                };
                if e.is(NsId::A, "blip")
                    && !blip_done
                    && e.attr(NsId::R, "embed") == Some(conv::IMAGE_EMBED_PLACEHOLDER)
                {
                    blip_done = true;
                    return Some(
                        e.attrs
                            .iter()
                            .map(|a| {
                                let v = if a.ns == NsId::R && a.local() == "embed" {
                                    rid.clone()
                                } else {
                                    a.value.to_string()
                                };
                                (a.qname.to_string(), v)
                            })
                            .collect(),
                    );
                }
                if e.is(NsId::WP, "docPr") {
                    let mut attrs: Vec<(String, String)> = e
                        .attrs
                        .iter()
                        .filter(|a| !(a.ns == NsId::NONE && a.local() == "descr"))
                        .map(|a| {
                            let v = match (a.ns, a.local()) {
                                (NsId::NONE, "id") => id.to_string(),
                                (NsId::NONE, "name") => img.name.clone(),
                                _ => a.value.to_string(),
                            };
                            (a.qname.to_string(), v)
                        })
                        .collect();
                    if let Some(d) = &img.descr {
                        attrs.push(("descr".to_owned(), d.clone()));
                    }
                    return Some(attrs);
                }
                if e.is(NsId::WP, "extent")
                    || (e.is(NsId::A, "ext")
                        && e.attr(NsId::NONE, "cx").is_some()
                        && e.attr(NsId::NONE, "cy").is_some())
                {
                    return Some(set(e, &|l, _| match l {
                        "cx" => Some(img.cx.to_string()),
                        "cy" => Some(img.cy.to_string()),
                        _ => None,
                    }));
                }
                None
            });
            self.part.ns.emit_str(out, &patched, &orig.ns);
            return;
        }
        let mut x = X::new();
        x.open("w:drawing").gt();
        x.open("wp:inline")
            .a("distT", "0")
            .a("distB", "0")
            .a("distL", "0")
            .a("distR", "0")
            .gt();
        x.open("wp:extent")
            .an("cx", img.cx)
            .an("cy", img.cy)
            .empty();
        x.open("wp:effectExtent")
            .a("l", "0")
            .a("t", "0")
            .a("r", "0")
            .a("b", "0")
            .empty();
        x.open("wp:docPr")
            .an("id", id)
            .a("name", &img.name)
            .ao("descr", img.descr.as_deref())
            .empty();
        x.open("wp:cNvGraphicFramePr").gt();
        x.open("a:graphicFrameLocks")
            .a("xmlns:a", ns::A)
            .a("noChangeAspect", "1")
            .empty();
        x.end("wp:cNvGraphicFramePr");
        x.open("a:graphic").a("xmlns:a", ns::A).gt();
        x.open("a:graphicData").a("uri", ns::PICTURE_URI).gt();
        x.open("pic:pic").a("xmlns:pic", ns::PIC).gt();
        x.open("pic:nvPicPr").gt();
        x.open("pic:cNvPr")
            .an("id", id)
            .a("name", &img.name)
            .ao("descr", img.descr.as_deref())
            .empty();
        x.tag("pic:cNvPicPr");
        x.end("pic:nvPicPr");
        x.open("pic:blipFill").gt();
        x.open("a:blip").a("r:embed", &rid).empty();
        x.open("a:stretch").gt().tag("a:fillRect").end("a:stretch");
        x.end("pic:blipFill");
        x.open("pic:spPr").gt();
        x.open("a:xfrm").gt();
        x.open("a:off").a("x", "0").a("y", "0").empty();
        x.open("a:ext").an("cx", img.cx).an("cy", img.cy).empty();
        x.end("a:xfrm");
        x.open("a:prstGeom")
            .a("prst", "rect")
            .gt()
            .tag("a:avLst")
            .end("a:prstGeom");
        x.end("pic:spPr");
        x.end("pic:pic")
            .end("a:graphicData")
            .end("a:graphic")
            .end("wp:inline")
            .end("w:drawing");
        if !self.part.ns.register("wp", ns::WP) {
            out.push_str(&xml::inject_decls(
                &x.s,
                &[("wp".to_owned(), ns::WP.to_owned())],
            ));
        } else {
            out.push_str(&x.s);
        }
    }

    // -----------------------------------------------------------------------
    // Tables
    // -----------------------------------------------------------------------

    fn table(&mut self, t: &Table, out: &mut String) {
        if t.rows.is_empty() {
            // A table needs at least one row; one without rows shows nothing, so it is
            // not written at all (Word reports such a table as unreadable content).
            return;
        }
        // Block wrappers whose content starts with this table.
        for op in wraps(&t.props.extra, conv::WRAP_BLOCK) {
            let close = self.open_wrapper(op, out);
            self.block_wraps.push(close);
        }
        out.push_str("<w:tbl>");
        wp::write_tblpr(&t.props, &mut self.part.ns, out, true);
        let grid = table_grid(t);
        let grid_children: Vec<&OpaqueXml> =
            wp::supplement_children(&t.props.extra, "w:tblGrid").collect();
        if grid.is_empty() && grid_children.is_empty() {
            out.push_str("<w:tblGrid/>");
        } else {
            out.push_str("<w:tblGrid>");
            for w in grid {
                let mut x = X::new();
                x.open("w:gridCol").an("w:w", w).empty();
                out.push_str(&x.s);
            }
            for op in grid_children {
                self.part.ns.emit(out, op);
            }
            out.push_str("</w:tblGrid>");
        }
        let mut row_wraps: Vec<String> = Vec::new();
        for row in &t.rows {
            for op in wraps(&row.extra, conv::WRAP_ROW) {
                let close = self.open_wrapper(op, out);
                row_wraps.push(close);
            }
            let mut x = X::new();
            x.open("w:tr");
            for (k, v) in &row.attrs {
                if k == "w14:paraId" && !self.sh.claim_para_id(v) {
                    continue;
                }
                if let Some((pfx, _)) = k.split_once(':')
                    && pfx != "xmlns"
                    && let Some(u) = ns::canonical_uri(pfx)
                    && !self.part.ns.register(pfx, u)
                {
                    continue;
                }
                x.a(k, v);
            }
            x.gt();
            out.push_str(&x.s);
            for op in row.extra.iter().filter(|o| !is_wrap(o)) {
                self.part.ns.emit(out, op);
            }
            wp::write_trpr(&row.props, &mut self.part.ns, out);
            if row.cells.is_empty() {
                out.push_str("<w:tc><w:p/></w:tc>");
            }
            let mut cell_wraps: Vec<String> = Vec::new();
            for cell in &row.cells {
                for op in wraps(&cell.props.extra, conv::WRAP_CELL) {
                    let close = self.open_wrapper(op, out);
                    cell_wraps.push(close);
                }
                out.push_str("<w:tc>");
                wp::write_tcpr(&cell.props, &mut self.part.ns, out);
                let blocks: Vec<&Block> = cell.blocks.iter().collect();
                self.blocks(&blocks, out, true);
                out.push_str("</w:tc>");
                for _ in wraps(&cell.props.extra, conv::WRAP_CELL_END) {
                    if let Some(c) = cell_wraps.pop() {
                        out.push_str(&c);
                    }
                }
            }
            while let Some(c) = cell_wraps.pop() {
                out.push_str(&c);
            }
            out.push_str("</w:tr>");
            for _ in wraps(&row.extra, conv::WRAP_ROW_END) {
                if let Some(c) = row_wraps.pop() {
                    out.push_str(&c);
                }
            }
        }
        while let Some(c) = row_wraps.pop() {
            out.push_str(&c);
        }
        out.push_str("</w:tbl>");
        for _ in wraps(&t.props.extra, conv::WRAP_BLOCK_END) {
            if self.block_wraps.len() > self.block_base
                && let Some(c) = self.block_wraps.pop()
            {
                out.push_str(&c);
            }
        }
    }
}

/// Grid columns the widest row of a table needs (gridBefore + spans + gridAfter).
fn needed_columns(t: &Table) -> usize {
    t.rows
        .iter()
        .map(|r| {
            r.props.grid_before.unwrap_or(0) as usize
                // A row without cells is written with one empty cell.
                + r.cells.iter().map(|c| c.props.grid_span.unwrap_or(1).max(1) as usize).sum::<usize>().max(1)
                + r.props.grid_after.unwrap_or(0) as usize
        })
        .max()
        .unwrap_or(0)
}

/// A grid for a table without one: as many equal columns as the widest row needs.
fn derive_grid(t: &Table) -> Vec<Twips> {
    let cols = needed_columns(t).min(MAX_GRID_COLUMNS);
    if cols == 0 {
        return Vec::new();
    }
    let w = (9360 / cols as Twips).max(1);
    vec![w; cols]
}

/// The grid to write: the model's, extended when a row needs more columns than it
/// has (e.g. after a cell was added without updating the grid), so that every row's
/// gridBefore + spans + gridAfter fits the grid as the schema requires. Added columns
/// repeat the width of the last column.
fn table_grid(t: &Table) -> Vec<Twips> {
    if t.grid.is_empty() {
        return derive_grid(t);
    }
    let mut grid = t.grid.clone();
    let needed = needed_columns(t).min(MAX_GRID_COLUMNS);
    if grid.len() < needed {
        let w = grid.last().copied().filter(|w| *w > 0).unwrap_or(1440);
        grid.resize(needed, w);
    }
    grid
}

/// Upper bound for derived or extended grids (Word itself allows 63 columns), so
/// absurd `gridSpan` values cannot make the writer produce millions of columns.
const MAX_GRID_COLUMNS: usize = 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_instructions() {
        let s = format!(
            "IF {}MERGEFIELD x{}«x»{} = \"1\"",
            conv::INSTR_OPEN,
            conv::INSTR_SEP,
            conv::INSTR_CLOSE
        );
        let mut chars = s.chars().peekable();
        let (pieces, _) = parse_pieces(&mut chars, &[], 0);
        assert_eq!(pieces.len(), 3);
        assert!(matches!(&pieces[0], Piece::Text(t) if t == "IF "));
        match &pieces[1] {
            Piece::Field { instr, result } => {
                assert!(matches!(&instr[0], Piece::Text(t) if t == "MERGEFIELD x"));
                assert!(matches!(&result[0], Piece::Text(t) if t == "«x»"));
            }
            Piece::Text(_) => panic!("expected a nested field"),
        }
        assert!(matches!(&pieces[2], Piece::Text(t) if t == " = \"1\""));
    }

    #[test]
    fn preserve_rule() {
        assert!(needs_preserve(" a"));
        assert!(needs_preserve("a "));
        assert!(needs_preserve("a  b"));
        assert!(!needs_preserve("a b"));
    }

    #[test]
    fn derives_grid() {
        let t = Table {
            props: TableProps::default(),
            grid: vec![],
            rows: vec![Row {
                props: RowProps::default(),
                cells: vec![Cell::empty(), Cell::empty(), Cell::empty()],
                extra: vec![],
                attrs: vec![],
            }],
        };
        assert_eq!(derive_grid(&t), vec![3120, 3120, 3120]);
    }
}
