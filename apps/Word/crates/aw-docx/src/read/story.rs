//! Reading story content (body, headers, footers, notes): blocks, paragraphs, runs,
//! fields, hyperlinks, revisions, tables, drawings and read-through wrappers.

use std::collections::HashSet;
use std::sync::Arc;

use aw_model::*;

use super::props::{self, field_kind, int, num};
use super::{Ctx, PartState};
use crate::conv;
use crate::dom::{Dom, Element};
use crate::ns::{self, NsId};
use crate::opc;

/// Formatting context inherited from containers (`w:hyperlink`, `w:ins`, ...).
#[derive(Clone, Default, PartialEq)]
struct RunCtx {
    link: Option<Arc<Hyperlink>>,
    rev: Option<Arc<Revision>>,
}

/// A PAGE / NUMPAGES / SECTIONPAGES field whose result is still being collected; it
/// becomes an `InlineObject::Field` if the result is plain text in one paragraph.
struct Candidate {
    kind: FieldKind,
    serial: u64,
    props: Option<Arc<RunProps>>,
    cached: String,
}

/// One open complex field.
struct Frame {
    instr: String,
    extra: Option<OpaqueXml>,
    in_result: bool,
    /// Inside another field's instruction: everything is collected as text.
    nested: bool,
    candidate: Option<Candidate>,
    begin_props: Arc<RunProps>,
    begin_ctx: RunCtx,
    begin_serial: u64,
    /// Result text of a nested field.
    cached: String,
    /// Source offset of the begin `w:fldChar` (identifies it for a re-read).
    begin_at: usize,
}

/// Reads one story. Field state and pending block-level markers are per story.
pub(crate) struct StoryReader<'c, 'p> {
    pub ctx: &'c mut Ctx<'p>,
    pub part: &'c mut PartState,
    fields: Vec<Frame>,
    pending: Vec<MarkerKind>,
    serial: u64,
    /// Begin `w:fldChar`s (source offsets) of fields that are never closed in their
    /// story. They are ignored, so their instruction cannot swallow the rest of the
    /// story's text.
    skip_begins: HashSet<usize>,
}

fn text_of(el: &Element<'_>) -> String {
    let raw = el.text();
    let s: &str = if el.preserves_space() {
        &raw
    } else {
        raw.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r'))
    };
    clean_text(s)
}

/// Map characters that would collide with the model's special characters or are not
/// representable.
pub(crate) fn clean_text(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\n' | '\r' => Some(' '),
            '\t' => Some('\t'),
            CH_OBJECT => Some('\u{FFFD}'),
            c if (c as u32) < 0x20 => None,
            c => Some(c),
        })
        .collect()
}

fn has_visible_content(el: &Element<'_>) -> bool {
    el.find(&|e: &Element<'_>| {
        (e.ns == NsId::W
            && matches!(
                e.local(),
                "t" | "drawing" | "pict" | "object" | "sym" | "tab" | "br"
            ))
            || e.ns == NsId::M
            || e.ns == NsId::V
    })
    .is_some()
}

impl<'c, 'p> StoryReader<'c, 'p> {
    pub fn new(ctx: &'c mut Ctx<'p>, part: &'c mut PartState) -> Self {
        Self {
            ctx,
            part,
            fields: Vec::new(),
            pending: Vec::new(),
            serial: 0,
            skip_begins: HashSet::new(),
        }
    }

    /// Reset per-story state (between notes of one part).
    pub fn reset(&mut self) {
        self.fields.clear();
        self.pending.clear();
    }

    /// Read the block content of a story container (`w:body`, `w:hdr`, `w:footnote`...).
    /// Returns the blocks and, for the body, the final `w:sectPr`.
    pub fn story(&mut self, d: &Dom<'_>, el: &Element<'_>) -> (Vec<Block>, Option<SectionProps>) {
        const UNCLOSED: &str = "A field in the document is not closed; its field code was ignored.";
        self.skip_begins.clear();
        // A field that is never closed would keep everything after its begin as field
        // instruction. Read again ignoring such begins (their result, if any, stays
        // ordinary text). Stack matching means only the outermost fields can stay
        // open, so one more pass suffices; the bound is a safety net.
        let mut attempt = 0;
        loop {
            attempt += 1;
            self.fields.clear();
            self.pending.clear();
            let mut out = Vec::new();
            let mut sect = None;
            self.blocks(d, el, &mut out, Some(&mut sect));
            let open: Vec<usize> = self
                .fields
                .drain(..)
                .map(|f| f.begin_at)
                .filter(|b| !self.skip_begins.contains(b))
                .collect();
            if open.is_empty() || attempt >= 4 {
                self.ensure_trailing_paragraph(&mut out);
                self.flush_pending_end(&mut out);
                return (out, sect);
            }
            if !self.ctx.report.warnings.iter().any(|w| w == UNCLOSED) {
                self.ctx.report.warnings.push(UNCLOSED.into());
            }
            self.skip_begins.extend(open);
        }
    }

    /// Cells and stories end with a paragraph (Word requires it and the writer adds
    /// one), so the model gets the same empty paragraph the written file will have.
    fn ensure_trailing_paragraph(&mut self, blocks: &mut Vec<Block>) {
        if !matches!(blocks.last(), Some(Block::Paragraph(_))) {
            let mut p = Paragraph::default();
            for kind in self.pending.drain(..) {
                p.markers.push(Marker { offset: 0, kind });
            }
            blocks.push(Block::Paragraph(p));
        }
    }

    fn flush_pending_end(&mut self, out: &mut [Block]) {
        if self.pending.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending);
        if let Some(p) = last_paragraph_mut(out) {
            let off = p.text.len() as u32;
            p.markers
                .extend(pending.into_iter().map(|kind| Marker { offset: off, kind }));
        }
    }

    fn capture(&mut self, d: &Dom<'_>, el: &Element<'_>, after: Option<String>) -> OpaqueXml {
        let op = d.opaque(el, after);
        self.part.keep_rels(&op.rel_ids);
        op
    }

    fn register_rels(&mut self, op: &OpaqueXml) {
        self.part.keep_rels(&op.rel_ids);
    }

    /// Keep the relationships that verbatim children of a property container refer
    /// to (e.g. `w:printerSettings` in a `w:sectPr`).
    fn register_extras(&mut self, extras: &[OpaqueXml]) {
        for op in extras {
            self.part.keep_rels(&op.rel_ids);
        }
    }

    // -----------------------------------------------------------------------
    // Blocks
    // -----------------------------------------------------------------------

    fn blocks(
        &mut self,
        d: &Dom<'_>,
        el: &Element<'_>,
        out: &mut Vec<Block>,
        mut sect: Option<&mut Option<SectionProps>>,
    ) {
        for c in el.elems() {
            self.block_one(d, c, out, sect.as_deref_mut());
        }
    }

    fn block_one(
        &mut self,
        d: &Dom<'_>,
        c: &Element<'_>,
        out: &mut Vec<Block>,
        sect: Option<&mut Option<SectionProps>>,
    ) {
        let name = d.canon(c);
        match name.as_str() {
            "w:p" => {
                let p = self.paragraph(d, c);
                out.push(Block::Paragraph(p));
            }
            "w:tbl" => {
                let t = self.table(d, c);
                out.push(Block::Table(t));
            }
            "w:sectPr" if sect.is_some() => {
                let s = self.sect(d, c);
                if let Some(slot) = sect {
                    *slot = Some(s);
                }
            }
            "w:sdt" => {
                let props: Vec<&Element<'_>> = c
                    .elems()
                    .filter(|e| e.is(NsId::W, "sdtPr") || e.is(NsId::W, "sdtEndPr"))
                    .collect();
                let content = c.child(NsId::W, "sdtContent");
                self.block_wrapper(d, c, &props, content, out);
            }
            "w:customXml" => {
                let props: Vec<&Element<'_>> =
                    c.elems().filter(|e| e.is(NsId::W, "customXmlPr")).collect();
                self.block_wrapper(d, c, &props, Some(c), out);
            }
            "w:proofErr" | "w:customXmlPr" | "w:sdtPr" | "w:sdtEndPr" => {}
            "w:bookmarkStart"
            | "w:commentRangeStart"
            | "w:permStart"
            | "w:moveFromRangeStart"
            | "w:moveToRangeStart"
            | "w:customXmlInsRangeStart"
            | "w:customXmlDelRangeStart"
            | "w:customXmlMoveFromRangeStart"
            | "w:customXmlMoveToRangeStart" => {
                let k = self.marker_kind(d, c);
                self.pending.push(k);
            }
            "w:bookmarkEnd"
            | "w:commentRangeEnd"
            | "w:permEnd"
            | "w:moveFromRangeEnd"
            | "w:moveToRangeEnd"
            | "w:customXmlInsRangeEnd"
            | "w:customXmlDelRangeEnd"
            | "w:customXmlMoveFromRangeEnd"
            | "w:customXmlMoveToRangeEnd" => {
                let k = self.marker_kind(d, c);
                match out.last_mut() {
                    Some(Block::Paragraph(p)) if self.pending.is_empty() => {
                        let off = p.text.len() as u32;
                        p.markers.push(Marker {
                            offset: off,
                            kind: k,
                        });
                    }
                    _ => self.pending.push(k),
                }
            }
            _ => {
                self.ctx.report.has_unsupported_objects = true;
                let op = self.capture(d, c, None);
                out.push(Block::Opaque(op));
            }
        }
    }

    fn block_wrapper(
        &mut self,
        d: &Dom<'_>,
        el: &Element<'_>,
        props: &[&Element<'_>],
        content: Option<&Element<'_>>,
        out: &mut Vec<Block>,
    ) {
        let mut inner = Vec::new();
        if let Some(content) = content {
            self.blocks(d, content, &mut inner, None);
        }
        // The wrapper is attached to the first and last paragraph or table it encloses
        // (a table carries it in `TableProps::extra`, see `conv::WRAP_BLOCK`).
        let anchor = |b: &Block| matches!(b, Block::Paragraph(_) | Block::Table(_));
        let first = inner.iter().position(anchor);
        let last = inner.iter().rposition(anchor);
        if let (Some(f), Some(l)) = (first, last) {
            let shell = d.shell(el, props, Some(conv::WRAP_BLOCK.into()));
            self.register_rels(&shell);
            match &mut inner[f] {
                Block::Paragraph(p) => p.markers.insert(
                    0,
                    Marker {
                        offset: 0,
                        kind: MarkerKind::Opaque(shell),
                    },
                ),
                Block::Table(t) => t.props.extra.insert(0, shell),
                Block::Opaque(_) => {}
            }
            match &mut inner[l] {
                Block::Paragraph(p) => {
                    let off = p.text.len() as u32;
                    p.markers.push(Marker {
                        offset: off,
                        kind: MarkerKind::Opaque(wrap_end(conv::WRAP_BLOCK_END)),
                    });
                }
                Block::Table(t) => t.props.extra.push(wrap_end(conv::WRAP_BLOCK_END)),
                Block::Opaque(_) => {}
            }
        }
        out.extend(inner);
    }

    fn marker_kind(&mut self, d: &Dom<'_>, el: &Element<'_>) -> MarkerKind {
        let id = el.wattr("id").and_then(int);
        match (d.canon(el).as_str(), id) {
            ("w:bookmarkStart", Some(id))
                if el.attrs.iter().all(|a| matches!(a.local(), "id" | "name")) =>
            {
                MarkerKind::BookmarkStart {
                    id,
                    name: el.wattr("name").unwrap_or("").to_owned(),
                }
            }
            ("w:bookmarkEnd", Some(id)) if el.attrs.len() == 1 => MarkerKind::BookmarkEnd { id },
            ("w:commentRangeStart", Some(id)) if el.attrs.len() == 1 => {
                self.ctx.report.has_comments = true;
                MarkerKind::CommentStart { id }
            }
            ("w:commentRangeEnd", Some(id)) if el.attrs.len() == 1 => {
                self.ctx.report.has_comments = true;
                MarkerKind::CommentEnd { id }
            }
            _ => MarkerKind::Opaque(self.capture(d, el, None)),
        }
    }

    pub fn sect(&mut self, d: &Dom<'_>, el: &Element<'_>) -> SectionProps {
        let part = &mut *self.part;
        let ctx = &mut *self.ctx;
        let s = props::read_sect(d, el, &mut |t, rid| hf_lookup(ctx, part, t, rid));
        self.register_extras(&s.extra);
        s
    }

    // -----------------------------------------------------------------------
    // Paragraphs
    // -----------------------------------------------------------------------

    pub fn paragraph(&mut self, d: &Dom<'_>, el: &Element<'_>) -> Paragraph {
        self.serial += 1;
        let mut p = Paragraph {
            attrs: canon_attrs(d, el),
            ..Paragraph::default()
        };
        for kind in self.pending.drain(..) {
            p.markers.push(Marker { offset: 0, kind });
        }
        if let Some(ppr) = el.child(NsId::W, "pPr") {
            let part = &mut *self.part;
            let ctx = &mut *self.ctx;
            let (pp, ex) = props::read_ppr(d, ppr, &mut |d, s| {
                props::read_sect(d, s, &mut |t, rid| hf_lookup(ctx, part, t, rid))
            });
            self.register_extras(&pp.extra);
            if let Some(sp) = &pp.section {
                self.register_extras(&sp.extra);
            }
            p.props = pp;
            if let Some(m) = ex.mark {
                self.register_extras(&m.extra);
                p.mark = self.ctx.intern(m);
            }
            if let Some(r) = ex.mark_rev {
                self.ctx.report.has_tracked_changes = true;
                p.mark_rev = Some(Arc::new(r));
            }
        }
        let rc = RunCtx::default();
        self.inline_children(d, el, &mut p, &rc);
        self.flush_candidate(&mut p);
        p.normalize();
        p
    }

    fn inline_children(&mut self, d: &Dom<'_>, el: &Element<'_>, p: &mut Paragraph, rc: &RunCtx) {
        for c in el.elems() {
            let name = d.canon(c);
            match name.as_str() {
                "w:pPr" => {}
                "w:r" => self.run(d, c, p, rc),
                "w:hyperlink" => self.hyperlink(d, c, p, rc),
                "w:ins" | "w:del" | "w:moveTo" | "w:moveFrom" => {
                    if let Some((kind, is_move)) = props::revision_kind(&name) {
                        self.ctx.report.has_tracked_changes = true;
                        let rc2 = RunCtx {
                            link: rc.link.clone(),
                            rev: Some(Arc::new(props::revision(c, kind, is_move))),
                        };
                        self.inline_children(d, c, p, &rc2);
                    }
                }
                "w:fldSimple" => self.fld_simple(d, c, p, rc),
                "w:sdt" => {
                    let shell_props: Vec<&Element<'_>> = c
                        .elems()
                        .filter(|e| e.is(NsId::W, "sdtPr") || e.is(NsId::W, "sdtEndPr"))
                        .collect();
                    self.inline_wrapper(d, c, &shell_props, c.child(NsId::W, "sdtContent"), p, rc);
                }
                "w:customXml" => {
                    let sp: Vec<&Element<'_>> =
                        c.elems().filter(|e| e.is(NsId::W, "customXmlPr")).collect();
                    self.inline_wrapper(d, c, &sp, Some(c), p, rc);
                }
                "w:smartTag" => {
                    let sp: Vec<&Element<'_>> =
                        c.elems().filter(|e| e.is(NsId::W, "smartTagPr")).collect();
                    self.inline_wrapper(d, c, &sp, Some(c), p, rc);
                }
                "w:dir" | "w:bdo" => self.inline_wrapper(d, c, &[], Some(c), p, rc),
                "w:proofErr" | "w:customXmlPr" | "w:smartTagPr" | "w:sdtPr" | "w:sdtEndPr" => {}
                "w:bookmarkStart"
                | "w:bookmarkEnd"
                | "w:commentRangeStart"
                | "w:commentRangeEnd"
                | "w:permStart"
                | "w:permEnd"
                | "w:moveFromRangeStart"
                | "w:moveFromRangeEnd"
                | "w:moveToRangeStart"
                | "w:moveToRangeEnd"
                | "w:customXmlInsRangeStart"
                | "w:customXmlInsRangeEnd"
                | "w:customXmlDelRangeStart"
                | "w:customXmlDelRangeEnd"
                | "w:customXmlMoveFromRangeStart"
                | "w:customXmlMoveFromRangeEnd"
                | "w:customXmlMoveToRangeStart"
                | "w:customXmlMoveToRangeEnd" => {
                    let k = self.marker_kind(d, c);
                    self.marker(p, k);
                }
                _ => {
                    if matches!(
                        name.as_str(),
                        "m:oMath" | "m:oMathPara" | "mc:AlternateContent" | "w:subDoc"
                    ) || has_visible_content(c)
                    {
                        self.opaque_object(d, c, p, &self.ctx.empty_props(), rc, true);
                    } else {
                        let op = self.capture(d, c, None);
                        self.marker(p, MarkerKind::Opaque(op));
                    }
                }
            }
        }
    }

    fn inline_wrapper(
        &mut self,
        d: &Dom<'_>,
        el: &Element<'_>,
        shell_props: &[&Element<'_>],
        content: Option<&Element<'_>>,
        p: &mut Paragraph,
        rc: &RunCtx,
    ) {
        if self.in_instruction() {
            if let Some(c) = content {
                self.inline_children(d, c, p, rc);
            }
            return;
        }
        let shell = d.shell(el, shell_props, Some(conv::WRAP_INLINE.into()));
        self.register_rels(&shell);
        self.marker(p, MarkerKind::Opaque(shell));
        if let Some(c) = content {
            self.inline_children(d, c, p, rc);
        }
        self.marker(p, MarkerKind::Opaque(wrap_end(conv::WRAP_END)));
    }

    fn hyperlink(&mut self, d: &Dom<'_>, el: &Element<'_>, p: &mut Paragraph, rc: &RunCtx) {
        let mut link = Hyperlink::default();
        if let Some(id) = el.attr(NsId::R, "id")
            && let Some(rel) = self.part.rel(id)
        {
            link.url = Some(rel.target.clone());
        }
        link.anchor = el.wattr("anchor").map(str::to_owned);
        link.tooltip = el.wattr("tooltip").map(str::to_owned);
        link.history = el
            .wattr("history")
            .and_then(props::on_off_str)
            .unwrap_or(false);
        let mut decls = Vec::new();
        for a in &el.attrs {
            let k = d.canon_attr(a, &mut decls);
            if matches!(k.as_str(), "r:id" | "w:anchor" | "w:tooltip" | "w:history") {
                continue;
            }
            link.extra_attrs.push((k, a.value.to_string()));
        }
        for (pfx, u) in decls {
            link.extra_attrs.push((format!("xmlns:{pfx}"), u));
        }
        let rc2 = RunCtx {
            link: Some(Arc::new(link)),
            rev: rc.rev.clone(),
        };
        self.inline_children(d, el, p, &rc2);
    }

    // -----------------------------------------------------------------------
    // Runs
    // -----------------------------------------------------------------------

    fn run(&mut self, d: &Dom<'_>, r: &Element<'_>, p: &mut Paragraph, rc: &RunCtx) {
        let props = match r.child(NsId::W, "rPr") {
            Some(rpr) => {
                let (rp, _) = props::read_rpr(d, rpr, false);
                self.register_extras(&rp.extra);
                self.ctx.intern(rp)
            }
            None => self.ctx.empty_props(),
        };
        for c in r.elems() {
            let name = d.canon(c);
            match name.as_str() {
                "w:rPr" | "w:lastRenderedPageBreak" => {}
                "w:t" | "w:delText" => {
                    let t = text_of(c);
                    self.text(p, &t, &props, rc, true);
                }
                "w:instrText" | "w:delInstrText" => {
                    let t = clean_text(&c.text());
                    self.instr_text(&t);
                }
                "w:tab" => self.text(p, "\t", &props, rc, false),
                "w:br" => {
                    let ch = match c.wattr("type") {
                        Some("page") => "\u{000C}",
                        Some("column") => "\u{000E}",
                        _ => "\u{000B}",
                    };
                    if c.wattr("clear").is_some_and(|v| v != "none") {
                        self.opaque_object(d, c, p, &props, rc, false);
                    } else {
                        self.text(p, ch, &props, rc, false);
                    }
                }
                "w:cr" => self.text(p, "\u{000B}", &props, rc, false),
                "w:noBreakHyphen" => self.text(p, "\u{2011}", &props, rc, false),
                "w:softHyphen" => self.text(p, "\u{00AD}", &props, rc, false),
                "w:sym" => {
                    let font = c.wattr("font");
                    let code = c
                        .wattr("char")
                        .and_then(|h| u16::from_str_radix(h.trim(), 16).ok());
                    match (font, code) {
                        (Some(f), Some(code)) if c.attrs.len() == 2 => self.object(
                            p,
                            InlineObject::Symbol {
                                font: f.to_owned(),
                                code,
                            },
                            &props,
                            rc,
                        ),
                        _ => self.opaque_object(d, c, p, &props, rc, false),
                    }
                }
                "w:fldChar" => match c.wattr("fldCharType") {
                    Some("begin") => self.fld_begin(d, c, p, &props, rc),
                    Some("separate") => self.fld_separate(p),
                    Some("end") => self.fld_end(p),
                    _ => {}
                },
                "w:drawing" => self.drawing(d, c, p, &props, rc),
                "w:footnoteReference" | "w:endnoteReference" => {
                    let id = c.wattr("id").and_then(num::<i32>);
                    match id {
                        Some(id) if c.attrs.len() == 1 => {
                            let obj = if name == "w:footnoteReference" {
                                InlineObject::FootnoteRef(NoteId(id))
                            } else {
                                InlineObject::EndnoteRef(NoteId(id))
                            };
                            self.object(p, obj, &props, rc);
                        }
                        _ => self.opaque_object(d, c, p, &props, rc, false),
                    }
                }
                "w:footnoteRef" | "w:endnoteRef" => {
                    self.object(p, InlineObject::NoteNumber, &props, rc)
                }
                "w:commentReference" => match c.wattr("id").and_then(int) {
                    Some(id) if c.attrs.len() == 1 => {
                        self.ctx.report.has_comments = true;
                        self.marker(p, MarkerKind::CommentRef { id });
                    }
                    _ => self.opaque_object(d, c, p, &props, rc, false),
                },
                _ => self.opaque_object(d, c, p, &props, rc, false),
            }
        }
    }

    /// Where content goes while fields are open.
    fn in_instruction(&self) -> bool {
        self.fields.last().is_some_and(|f| !f.in_result || f.nested)
    }

    fn text(
        &mut self,
        p: &mut Paragraph,
        s: &str,
        props: &Arc<RunProps>,
        rc: &RunCtx,
        plain: bool,
    ) {
        if s.is_empty() {
            return;
        }
        if let Some(top) = self.fields.last_mut() {
            if !top.in_result {
                top.instr.push_str(s);
                return;
            }
            if top.nested {
                top.cached.push_str(s);
                return;
            }
            if let Some(c) = top.candidate.as_mut() {
                let same_props = c
                    .props
                    .as_ref()
                    .is_none_or(|cp| Arc::ptr_eq(cp, props) || **cp == **props);
                if plain && same_props && top.begin_ctx == *rc {
                    c.props.get_or_insert_with(|| props.clone());
                    c.cached.push_str(s);
                    return;
                }
                self.flush_candidate(p);
            }
        }
        push_text(p, s, props, rc);
    }

    fn instr_text(&mut self, s: &str) {
        if let Some(top) = self.fields.last_mut() {
            if !top.in_result {
                top.instr.push_str(s);
            } else if top.nested {
                top.cached.push_str(s);
            }
        }
    }

    fn object(&mut self, p: &mut Paragraph, obj: InlineObject, props: &Arc<RunProps>, rc: &RunCtx) {
        if self.in_instruction() {
            return;
        }
        if self.fields.last().is_some_and(|f| f.candidate.is_some()) {
            self.flush_candidate(p);
        }
        push_text(p, "\u{FFFC}", props, rc);
        p.objects.push(obj);
    }

    fn marker(&mut self, p: &mut Paragraph, kind: MarkerKind) {
        if self.fields.last().is_some_and(|f| f.candidate.is_some()) {
            self.flush_candidate(p);
        }
        p.markers.push(Marker {
            offset: p.text.len() as u32,
            kind,
        });
    }

    // -----------------------------------------------------------------------
    // Fields
    // -----------------------------------------------------------------------

    fn fld_begin(
        &mut self,
        d: &Dom<'_>,
        el: &Element<'_>,
        p: &mut Paragraph,
        props: &Arc<RunProps>,
        rc: &RunCtx,
    ) {
        if self.skip_begins.contains(&el.range.start) {
            return;
        }
        if self.fields.last().is_some_and(|f| f.candidate.is_some()) {
            self.flush_candidate(p);
        }
        let nested = self.in_instruction();
        let plain =
            el.attrs.iter().all(|a| a.local() == "fldCharType") && el.elems().next().is_none();
        let extra = if plain || nested {
            None
        } else {
            Some(self.capture(d, el, None))
        };
        self.fields.push(Frame {
            instr: String::new(),
            extra,
            in_result: false,
            nested,
            candidate: None,
            begin_props: props.clone(),
            begin_ctx: rc.clone(),
            begin_serial: self.serial,
            cached: String::new(),
            begin_at: el.range.start,
        });
    }

    fn fld_separate(&mut self, p: &mut Paragraph) {
        let serial = self.serial;
        let Some(top) = self.fields.last_mut() else {
            return;
        };
        if top.in_result {
            return;
        }
        top.in_result = true;
        if top.nested {
            return;
        }
        match field_kind(&top.instr) {
            Some(kind) if top.extra.is_none() && top.begin_serial == serial => {
                top.candidate = Some(Candidate {
                    kind,
                    serial,
                    props: None,
                    cached: String::new(),
                });
            }
            _ => {
                let instr = top.instr.clone();
                let extra = top.extra.clone();
                p.markers.push(Marker {
                    offset: p.text.len() as u32,
                    kind: MarkerKind::FieldBegin { instr, extra },
                });
                p.markers.push(Marker {
                    offset: p.text.len() as u32,
                    kind: MarkerKind::FieldSeparate,
                });
            }
        }
    }

    fn fld_end(&mut self, p: &mut Paragraph) {
        let Some(top) = self.fields.pop() else { return };
        if top.nested {
            let enc = format!(
                "{}{}{}{}{}",
                conv::INSTR_OPEN,
                top.instr,
                conv::INSTR_SEP,
                top.cached,
                conv::INSTR_CLOSE
            );
            if let Some(parent) = self.fields.last_mut() {
                if parent.in_result {
                    parent.cached.push_str(&enc)
                } else {
                    parent.instr.push_str(&enc)
                }
            }
            return;
        }
        if !top.in_result {
            match field_kind(&top.instr) {
                Some(kind) if top.extra.is_none() && top.begin_serial == self.serial => {
                    let obj = InlineObject::Field {
                        kind,
                        instr: top.instr,
                        cached: String::new(),
                        simple: false,
                    };
                    push_text(p, "\u{FFFC}", &top.begin_props, &top.begin_ctx);
                    p.objects.push(obj);
                }
                _ => {
                    let off = p.text.len() as u32;
                    p.markers.push(Marker {
                        offset: off,
                        kind: MarkerKind::FieldBegin {
                            instr: top.instr,
                            extra: top.extra,
                        },
                    });
                    p.markers.push(Marker {
                        offset: off,
                        kind: MarkerKind::FieldEnd,
                    });
                }
            }
            return;
        }
        if let Some(c) = top.candidate
            && c.serial == self.serial
        {
            let props = c.props.unwrap_or_else(|| top.begin_props.clone());
            let obj = InlineObject::Field {
                kind: c.kind,
                instr: top.instr,
                cached: c.cached,
                simple: false,
            };
            push_text(p, "\u{FFFC}", &props, &top.begin_ctx);
            p.objects.push(obj);
            return;
        }
        p.markers.push(Marker {
            offset: p.text.len() as u32,
            kind: MarkerKind::FieldEnd,
        });
    }

    /// Give up on turning the innermost field into an object: emit its begin and
    /// separate markers and its collected result as ordinary text.
    fn flush_candidate(&mut self, p: &mut Paragraph) {
        let Some(top) = self.fields.last_mut() else {
            return;
        };
        let Some(c) = top.candidate.take() else {
            return;
        };
        let off = p.text.len() as u32;
        p.markers.push(Marker {
            offset: off,
            kind: MarkerKind::FieldBegin {
                instr: top.instr.clone(),
                extra: None,
            },
        });
        p.markers.push(Marker {
            offset: off,
            kind: MarkerKind::FieldSeparate,
        });
        if !c.cached.is_empty() {
            let props = c.props.unwrap_or_else(|| top.begin_props.clone());
            let ctx = top.begin_ctx.clone();
            push_text(p, &c.cached, &props, &ctx);
        }
    }

    fn fld_simple(&mut self, d: &Dom<'_>, el: &Element<'_>, p: &mut Paragraph, rc: &RunCtx) {
        let instr = el.wattr("instr").unwrap_or("").to_owned();
        if self.in_instruction() {
            let result = clean_text(&el.deep_text());
            let enc = format!(
                "{}{}{}{}{}",
                conv::INSTR_OPEN,
                instr,
                conv::INSTR_SEP,
                result,
                conv::INSTR_CLOSE
            );
            if let Some(top) = self.fields.last_mut() {
                if top.in_result {
                    top.cached.push_str(&enc)
                } else {
                    top.instr.push_str(&enc)
                }
            }
            return;
        }
        if self.fields.last().is_some_and(|f| f.candidate.is_some()) {
            self.flush_candidate(p);
        }
        let extra_attrs: Vec<(String, String)> = {
            let mut decls = Vec::new();
            el.attrs
                .iter()
                .filter(|a| a.local() != "instr")
                .map(|a| (d.canon_attr(a, &mut decls), a.value.to_string()))
                .collect()
        };
        let runs: Vec<&Element<'_>> = el.elems().collect();
        let simple_runs = runs.iter().all(|r| {
            r.is(NsId::W, "r")
                && r.elems().all(|c| {
                    c.is(NsId::W, "rPr")
                        || c.is(NsId::W, "t")
                        || c.is(NsId::W, "lastRenderedPageBreak")
                })
        });
        if let (Some(kind), true, true) = (field_kind(&instr), extra_attrs.is_empty(), simple_runs)
        {
            let props = match runs.first().and_then(|r| r.child(NsId::W, "rPr")) {
                Some(rpr) => {
                    let (rp, _) = props::read_rpr(d, rpr, false);
                    self.ctx.intern(rp)
                }
                None => self.ctx.empty_props(),
            };
            let cached: String = runs
                .iter()
                .flat_map(|r| r.elems().filter(|c| c.is(NsId::W, "t")).map(text_of))
                .collect();
            push_text(p, "\u{FFFC}", &props, rc);
            p.objects.push(InlineObject::Field {
                kind,
                instr,
                cached,
                simple: true,
            });
            return;
        }
        let extra = if extra_attrs.is_empty() {
            None
        } else {
            let mut attrs = vec![("w:fldCharType".to_owned(), "begin".to_owned())];
            attrs.extend(extra_attrs);
            let op = props::make_supplement("w:fldChar", &attrs, &[], "");
            Some(OpaqueXml { after: None, ..op })
        };
        let off = p.text.len() as u32;
        p.markers.push(Marker {
            offset: off,
            kind: MarkerKind::FieldBegin { instr, extra },
        });
        p.markers.push(Marker {
            offset: off,
            kind: MarkerKind::FieldSeparate,
        });
        self.inline_children(d, el, p, rc);
        if self.fields.last().is_some_and(|f| f.candidate.is_some()) {
            self.flush_candidate(p);
        }
        p.markers.push(Marker {
            offset: p.text.len() as u32,
            kind: MarkerKind::FieldEnd,
        });
    }

    // -----------------------------------------------------------------------
    // Drawings and opaque inline content
    // -----------------------------------------------------------------------

    fn drawing(
        &mut self,
        d: &Dom<'_>,
        el: &Element<'_>,
        p: &mut Paragraph,
        props: &Arc<RunProps>,
        rc: &RunCtx,
    ) {
        if self.in_instruction() {
            return;
        }
        if let Some(img) = self.inline_image(d, el) {
            self.object(p, InlineObject::Image(img), props, rc);
            return;
        }
        self.opaque_object(d, el, p, props, rc, false);
    }

    fn inline_image(&mut self, d: &Dom<'_>, el: &Element<'_>) -> Option<InlineImage> {
        let mut drawing_children = el.elems();
        let inline = drawing_children.next()?;
        if !inline.is(NsId::WP, "inline") || drawing_children.next().is_some() {
            return None;
        }
        let extent = inline.child(NsId::WP, "extent")?;
        let cx: Emu = extent.attr(NsId::NONE, "cx").and_then(int)?;
        let cy: Emu = extent.attr(NsId::NONE, "cy").and_then(int)?;
        let graphic_data = inline
            .child(NsId::A, "graphic")?
            .child(NsId::A, "graphicData")?;
        if graphic_data.attr(NsId::NONE, "uri") != Some(ns::PICTURE_URI) {
            return None;
        }
        let pic = graphic_data.child(NsId::PIC, "pic")?;
        let blip = pic.child(NsId::PIC, "blipFill")?.child(NsId::A, "blip")?;
        let rid = blip.attr(NsId::R, "embed")?;
        let rel = self.part.rel(rid)?;
        if rel.external {
            return None;
        }
        let target = opc::resolve_target(&self.part.name, &rel.target);
        let image = self.ctx.image(&target)?;
        self.ctx
            .inline_image_parts
            .insert(target.to_ascii_lowercase());
        let docpr = inline.child(NsId::WP, "docPr");
        let name = docpr
            .and_then(|e| e.attr(NsId::NONE, "name"))
            .unwrap_or("")
            .to_owned();
        let descr = docpr
            .and_then(|e| e.attr(NsId::NONE, "descr"))
            .map(str::to_owned);
        let original = if is_plain_picture(inline, cx, cy) {
            None
        } else {
            let mut op = d.opaque(el, None);
            let rid_owned = rid.to_owned();
            let mut blip_done = false;
            op.xml = crate::xml::rewrite_tags(&op, |_, e| {
                if e.is(NsId::A, "blip")
                    && !blip_done
                    && e.attr(NsId::R, "embed") == Some(rid_owned.as_str())
                {
                    blip_done = true;
                    return Some(
                        e.attrs
                            .iter()
                            .map(|a| {
                                let v = if a.ns == NsId::R && a.local() == "embed" {
                                    conv::IMAGE_EMBED_PLACEHOLDER.to_owned()
                                } else {
                                    a.value.to_string()
                                };
                                (a.qname.to_string(), v)
                            })
                            .collect(),
                    );
                }
                if e.is(NsId::WP, "docPr") {
                    return Some(
                        e.attrs
                            .iter()
                            .map(|a| {
                                let v = if a.ns == NsId::NONE && a.local() == "id" {
                                    conv::DOCPR_ID_PLACEHOLDER.to_owned()
                                } else {
                                    a.value.to_string()
                                };
                                (a.qname.to_string(), v)
                            })
                            .collect(),
                    );
                }
                None
            });
            // The picture's own relationship is regenerated by the writer; keep it only
            // when something else in the drawing refers to it too.
            if rel_refs(el, &rid_owned) <= 1 {
                op.rel_ids.retain(|r| *r != rid_owned);
            }
            self.register_rels(&op);
            Some(op)
        };
        Some(InlineImage {
            image,
            cx,
            cy,
            name,
            descr,
            original,
        })
    }

    fn opaque_object(
        &mut self,
        d: &Dom<'_>,
        el: &Element<'_>,
        p: &mut Paragraph,
        props: &Arc<RunProps>,
        rc: &RunCtx,
        para_level: bool,
    ) {
        if self.in_instruction() {
            return;
        }
        let structural = el.ns == NsId::W
            && matches!(
                el.local(),
                "separator" | "continuationSeparator" | "annotationRef" | "br" | "ptab" | "pgNum"
            );
        let drawing = if structural {
            None
        } else {
            let (part, ctx) = (&*self.part, &mut *self.ctx);
            let mut images = |rid: &str| {
                let rel = part.rel(rid)?;
                if rel.external {
                    return None;
                }
                ctx.image(&opc::resolve_target(&part.name, &rel.target))
            };
            super::drawing::read_drawing(el, &mut images)
        };
        // Drawings we can draw completely are not "objects that can't be shown".
        if !structural && !drawing.as_ref().is_some_and(|d| d.complete) {
            self.ctx.report.has_unsupported_objects = true;
        }
        let mut op = self.capture(d, el, None);
        if para_level {
            op.after = Some(conv::PARA_LEVEL.to_owned());
        }
        let fallback = self.fallback_image(el);
        let anchored = el
            .find(&|e: &Element<'_>| e.is(NsId::WP, "anchor"))
            .is_some()
            || el
                .find(&|e: &Element<'_>| {
                    e.ns == NsId::V
                        && e.attr(NsId::NONE, "style")
                            .is_some_and(|s| s.replace(' ', "").contains("position:absolute"))
                })
                .is_some();
        self.object(
            p,
            InlineObject::Opaque {
                xml: op,
                fallback_image: fallback,
                anchored,
                drawing: aw_model::DrawingSlot(drawing.map(std::sync::Arc::new)),
            },
            props,
            rc,
        );
    }

    /// A picture to show in place of an opaque object: the first blip or VML image.
    fn fallback_image(&mut self, el: &Element<'_>) -> Option<(ImageId, Emu, Emu)> {
        let pic = el.find(&|e: &Element<'_>| {
            (e.is(NsId::A, "blip") && e.attr(NsId::R, "embed").is_some())
                || (e.is(NsId::V, "imagedata") && e.attr(NsId::R, "id").is_some())
        })?;
        let rid = pic
            .attr(NsId::R, "embed")
            .or_else(|| pic.attr(NsId::R, "id"))?;
        let rel = self.part.rel(rid)?;
        if rel.external {
            return None;
        }
        let target = opc::resolve_target(&self.part.name, &rel.target);
        let id = self.ctx.image(&target)?;
        let (cx, cy) = el
            .find(&|e: &Element<'_>| e.is(NsId::WP, "extent"))
            .and_then(|e| {
                Some((
                    e.attr(NsId::NONE, "cx").and_then(int)?,
                    e.attr(NsId::NONE, "cy").and_then(int)?,
                ))
            })
            .or_else(|| {
                el.find(&|e: &Element<'_>| {
                    e.ns == NsId::V
                        && e.attr(NsId::NONE, "style")
                            .is_some_and(|s| s.contains("width"))
                })
                .and_then(|e| vml_size(e.attr(NsId::NONE, "style")?))
            })
            .unwrap_or((914_400, 914_400));
        Some((id, cx, cy))
    }

    // -----------------------------------------------------------------------
    // Tables
    // -----------------------------------------------------------------------

    fn table(&mut self, d: &Dom<'_>, el: &Element<'_>) -> Table {
        let props = el
            .child(NsId::W, "tblPr")
            .map(|x| props::read_tblpr(d, x))
            .unwrap_or_default();
        self.register_extras(&props.extra);
        let mut props = props;
        let mut grid = Vec::new();
        if let Some(g) = el.child(NsId::W, "tblGrid") {
            let mut kept: Vec<&Element<'_>> = Vec::new();
            for c in g.elems() {
                if c.is(NsId::W, "gridCol") {
                    grid.push(c.wattr("w").and_then(num).unwrap_or(0));
                } else {
                    kept.push(c);
                }
            }
            // `w:tblGridChange` (a tracked grid change) and other grid children: a child
            // supplement of the regenerated `w:tblGrid` (see `read::props`).
            if !kept.is_empty() {
                let op = d.opaque_many(&kept, Some(format!("{}w:tblGrid/", props::SUPPLEMENT)));
                self.register_rels(&op);
                props.extra.push(op);
            }
        }
        let mut rows = Vec::new();
        self.rows(d, el, &mut rows);
        Table { props, grid, rows }
    }

    fn rows(&mut self, d: &Dom<'_>, el: &Element<'_>, rows: &mut Vec<Row>) {
        for c in el.elems() {
            match d.canon(c).as_str() {
                "w:tr" => rows.push(self.row(d, c)),
                "w:sdt" => {
                    let props: Vec<&Element<'_>> = c
                        .elems()
                        .filter(|e| e.is(NsId::W, "sdtPr") || e.is(NsId::W, "sdtEndPr"))
                        .collect();
                    let mut inner = Vec::new();
                    if let Some(content) = c.child(NsId::W, "sdtContent") {
                        self.rows(d, content, &mut inner);
                    }
                    self.wrap_rows(d, c, &props, &mut inner);
                    rows.extend(inner);
                }
                "w:customXml" => {
                    let props: Vec<&Element<'_>> =
                        c.elems().filter(|e| e.is(NsId::W, "customXmlPr")).collect();
                    let mut inner = Vec::new();
                    self.rows(d, c, &mut inner);
                    self.wrap_rows(d, c, &props, &mut inner);
                    rows.extend(inner);
                }
                n if RANGE_MARKERS.contains(&n) => {
                    // Range markup between rows or cells moves into the next paragraph.
                    let k = self.marker_kind(d, c);
                    self.pending.push(k);
                }
                _ => {}
            }
        }
    }

    /// Keep a row-level wrapper (content control, custom XML) on the first and last
    /// row it encloses (see `conv::WRAP_ROW`).
    fn wrap_rows(
        &mut self,
        d: &Dom<'_>,
        el: &Element<'_>,
        props: &[&Element<'_>],
        rows: &mut [Row],
    ) {
        if rows.is_empty() {
            return;
        }
        let shell = d.shell(el, props, Some(conv::WRAP_ROW.into()));
        self.register_rels(&shell);
        if let Some(first) = rows.first_mut() {
            first.extra.insert(0, shell);
        }
        if let Some(last) = rows.last_mut() {
            last.extra.push(wrap_end(conv::WRAP_ROW_END));
        }
    }

    /// Keep a cell-level wrapper on the first and last cell it encloses (see
    /// `conv::WRAP_CELL`).
    fn wrap_cells(
        &mut self,
        d: &Dom<'_>,
        el: &Element<'_>,
        props: &[&Element<'_>],
        cells: &mut [Cell],
    ) {
        if cells.is_empty() {
            return;
        }
        let shell = d.shell(el, props, Some(conv::WRAP_CELL.into()));
        self.register_rels(&shell);
        if let Some(first) = cells.first_mut() {
            first.props.extra.insert(0, shell);
        }
        if let Some(last) = cells.last_mut() {
            last.props.extra.push(wrap_end(conv::WRAP_CELL_END));
        }
    }

    fn row(&mut self, d: &Dom<'_>, el: &Element<'_>) -> Row {
        let mut row = Row {
            props: RowProps::default(),
            cells: Vec::new(),
            extra: Vec::new(),
            attrs: canon_attrs(d, el),
        };
        let mut merges: Vec<Option<props::HMerge>> = Vec::new();
        self.cells(d, el, &mut row, &mut merges);
        // Legacy hMerge -> gridSpan.
        if merges.iter().any(Option::is_some) {
            let mut cells: Vec<Cell> = Vec::new();
            for (cell, m) in std::mem::take(&mut row.cells).into_iter().zip(merges) {
                match (m, cells.last_mut()) {
                    (Some(props::HMerge::Continue), Some(prev)) => {
                        let add = cell.props.grid_span.unwrap_or(1);
                        prev.props.grid_span =
                            Some(prev.props.grid_span.unwrap_or(1).saturating_add(add));
                    }
                    _ => cells.push(cell),
                }
            }
            row.cells = cells;
        }
        row
    }

    fn cells(
        &mut self,
        d: &Dom<'_>,
        el: &Element<'_>,
        row: &mut Row,
        merges: &mut Vec<Option<props::HMerge>>,
    ) {
        for c in el.elems() {
            match d.canon(c).as_str() {
                "w:trPr" => {
                    row.props = props::read_trpr(d, c);
                    self.register_extras(&row.props.extra);
                }
                "w:tblPrEx" => {
                    let op = self.capture(d, c, None);
                    row.extra.push(op);
                }
                "w:tc" => {
                    let (cell, m) = self.cell(d, c);
                    row.cells.push(cell);
                    merges.push(m);
                }
                "w:sdt" | "w:customXml" => {
                    let is_sdt = c.is(NsId::W, "sdt");
                    let props: Vec<&Element<'_>> = c
                        .elems()
                        .filter(|e| {
                            if is_sdt {
                                e.is(NsId::W, "sdtPr") || e.is(NsId::W, "sdtEndPr")
                            } else {
                                e.is(NsId::W, "customXmlPr")
                            }
                        })
                        .collect();
                    let start = row.cells.len();
                    if is_sdt {
                        if let Some(content) = c.child(NsId::W, "sdtContent") {
                            self.cells(d, content, row, merges);
                        }
                    } else {
                        self.cells(d, c, row, merges);
                    }
                    if let Some(inner) = row.cells.get_mut(start..) {
                        self.wrap_cells(d, c, &props, inner);
                    }
                }
                n if RANGE_MARKERS.contains(&n) => {
                    // Range markup between rows or cells moves into the next paragraph.
                    let k = self.marker_kind(d, c);
                    self.pending.push(k);
                }
                _ => {}
            }
        }
    }

    fn cell(&mut self, d: &Dom<'_>, el: &Element<'_>) -> (Cell, Option<props::HMerge>) {
        let (props, hmerge) = el
            .child(NsId::W, "tcPr")
            .map(|x| props::read_tcpr(d, x))
            .unwrap_or_default();
        self.register_extras(&props.extra);
        let mut blocks = Vec::new();
        for c in el.elems() {
            if !c.is(NsId::W, "tcPr") {
                self.block_one(d, c, &mut blocks, None);
            }
        }
        self.ensure_trailing_paragraph(&mut blocks);
        (Cell { props, blocks }, hmerge)
    }
}

/// Zero-width range markup (`EG_RangeMarkupElements`): kept as markers wherever it
/// appears.
const RANGE_MARKERS: &[&str] = &[
    "w:bookmarkStart",
    "w:bookmarkEnd",
    "w:commentRangeStart",
    "w:commentRangeEnd",
    "w:permStart",
    "w:permEnd",
    "w:moveFromRangeStart",
    "w:moveFromRangeEnd",
    "w:moveToRangeStart",
    "w:moveToRangeEnd",
    "w:customXmlInsRangeStart",
    "w:customXmlInsRangeEnd",
    "w:customXmlDelRangeStart",
    "w:customXmlDelRangeEnd",
    "w:customXmlMoveFromRangeStart",
    "w:customXmlMoveFromRangeEnd",
    "w:customXmlMoveToRangeStart",
    "w:customXmlMoveToRangeEnd",
];

fn wrap_end(after: &str) -> OpaqueXml {
    OpaqueXml {
        xml: String::new(),
        ns: Vec::new(),
        after: Some(after.to_owned()),
        rel_ids: Vec::new(),
    }
}

/// Append text to the paragraph, extending the last span when its attributes match.
fn push_text(p: &mut Paragraph, s: &str, props: &Arc<RunProps>, rc: &RunCtx) {
    if s.is_empty() {
        return;
    }
    p.text.push_str(s);
    let len = s.len() as u32;
    if let Some(last) = p.spans.last_mut()
        && Arc::ptr_eq(&last.props, props)
        && last.link == rc.link
        && last.rev == rc.rev
    {
        last.len += len;
        return;
    }
    p.spans.push(Span {
        len,
        props: props.clone(),
        link: rc.link.clone(),
        rev: rc.rev.clone(),
        raw: None,
    });
}

/// Element attributes with canonical prefixes; unknown namespaces get a local
/// declaration pair so the attribute stays bound when written back.
pub(crate) fn canon_attrs(d: &Dom<'_>, el: &Element<'_>) -> Vec<(String, String)> {
    let mut decls = Vec::new();
    let mut out: Vec<(String, String)> = el
        .attrs
        .iter()
        .map(|a| (d.canon_attr(a, &mut decls), a.value.to_string()))
        .collect();
    for (p, u) in decls {
        out.push((format!("xmlns:{p}"), u));
    }
    out
}

/// Header/footer reference: relationship id -> header/footer id (deduplicated by part).
fn hf_lookup(ctx: &mut Ctx<'_>, part: &mut PartState, t: HfType, rid: &str) -> Option<HfId> {
    let rel = part.rel(rid)?;
    let want = match t {
        HfType::Header => ns::REL_HEADER,
        HfType::Footer => ns::REL_FOOTER,
    };
    if rel.rel_type != want || rel.external {
        return None;
    }
    let target = opc::resolve_target(&part.name, &rel.target);
    let id = ctx.header_footer(&target, t)?;
    Some(id)
}

/// The last paragraph of a block list, looking into trailing tables.
pub(crate) fn last_paragraph_mut(blocks: &mut [Block]) -> Option<&mut Paragraph> {
    match blocks.last_mut()? {
        Block::Paragraph(p) => Some(p),
        Block::Table(t) => {
            let row = t.rows.last_mut()?;
            let cell = row.cells.last_mut()?;
            last_paragraph_mut(&mut cell.blocks)
        }
        Block::Opaque(_) => None,
    }
}

/// How many relationship-id attributes (`r:*`, `o:relid`) under `el` name `rid`.
fn rel_refs(el: &Element<'_>, rid: &str) -> usize {
    let own = el
        .attrs
        .iter()
        .filter(|a| {
            (a.ns == NsId::R || (a.ns == NsId::O && a.local() == "relid")) && a.value == rid
        })
        .count();
    own + el.elems().map(|c| rel_refs(c, rid)).sum::<usize>()
}

/// `width:..;height:..` from a VML style, in EMU.
fn vml_size(style: &str) -> Option<(Emu, Emu)> {
    let mut w = None;
    let mut h = None;
    for decl in style.split(';') {
        let Some((k, v)) = decl.split_once(':') else {
            continue;
        };
        let v = v.trim();
        let emu = css_len_emu(v);
        match k.trim() {
            "width" => w = emu,
            "height" => h = emu,
            _ => {}
        }
    }
    Some((w?, h?))
}

fn css_len_emu(v: &str) -> Option<Emu> {
    let units: [(&str, f64); 6] = [
        ("pt", 12_700.0),
        ("in", 914_400.0),
        ("cm", 360_000.0),
        ("mm", 36_000.0),
        ("px", 9_525.0),
        ("pc", 152_400.0),
    ];
    for (u, f) in units {
        if let Some(n) = v.strip_suffix(u) {
            let x: f64 = n.trim().parse().ok()?;
            return Some((x * f).round() as Emu);
        }
    }
    let x: f64 = v.parse().ok()?;
    Some((x * 9_525.0).round() as Emu)
}

/// True when a `wp:inline` picture is exactly what the writer regenerates from the
/// model (so nothing is lost by not keeping its XML).
fn is_plain_picture(inline: &Element<'_>, cx: Emu, cy: Emu) -> bool {
    let attrs_ok = |e: &Element<'_>, allowed: &[&str]| {
        e.attrs
            .iter()
            .all(|a| a.ns == NsId::NONE && allowed.contains(&a.local()))
    };
    let zero_attrs = |e: &Element<'_>| e.attrs.iter().all(|a| a.value == "0");
    for a in &inline.attrs {
        let ok = (a.ns == NsId::NONE
            && matches!(a.local(), "distT" | "distB" | "distL" | "distR")
            && a.value == "0")
            || (a.ns == NsId::WP14 && matches!(a.local(), "anchorId" | "editId"));
        if !ok {
            return false;
        }
    }
    let mut seen_graphic = false;
    for c in inline.elems() {
        let ok = if c.is(NsId::WP, "extent") {
            attrs_ok(c, &["cx", "cy"])
        } else if c.is(NsId::WP, "effectExtent") {
            zero_attrs(c) && attrs_ok(c, &["l", "t", "r", "b"])
        } else if c.is(NsId::WP, "docPr") {
            attrs_ok(c, &["id", "name", "descr"]) && c.children.is_empty()
        } else if c.is(NsId::WP, "cNvGraphicFramePr") {
            c.elems().all(|l| {
                l.is(NsId::A, "graphicFrameLocks")
                    && attrs_ok(l, &["noChangeAspect"])
                    && l.children.is_empty()
            }) && c.attrs.is_empty()
        } else if c.is(NsId::A, "graphic") {
            seen_graphic = true;
            plain_graphic(c, cx, cy)
        } else {
            false
        };
        if !ok {
            return false;
        }
    }
    seen_graphic
}

fn plain_graphic(g: &Element<'_>, cx: Emu, cy: Emu) -> bool {
    let only = |e: &Element<'_>, n: usize| e.elems().count() == n;
    let Some(gd) = g.child(NsId::A, "graphicData") else {
        return false;
    };
    if !only(g, 1) || !only(gd, 1) || !g.attrs.is_empty() {
        return false;
    }
    let Some(pic) = gd.child(NsId::PIC, "pic") else {
        return false;
    };
    if !pic.attrs.is_empty() {
        return false;
    }
    let mut ok_parts = 0;
    for c in pic.elems() {
        let ok = if c.is(NsId::PIC, "nvPicPr") {
            c.elems().all(|e| {
                (e.is(NsId::PIC, "cNvPr")
                    && e.attrs.iter().all(|a| {
                        a.ns == NsId::NONE && matches!(a.local(), "id" | "name" | "descr")
                    })
                    && e.children.is_empty())
                    || (e.is(NsId::PIC, "cNvPicPr") && e.attrs.is_empty() && e.children.is_empty())
            })
        } else if c.is(NsId::PIC, "blipFill") {
            c.attrs.is_empty()
                && c.elems().all(|e| {
                    (e.is(NsId::A, "blip")
                        && e.attrs
                            .iter()
                            .all(|a| a.ns == NsId::R && a.local() == "embed")
                        && e.children.is_empty())
                        || (e.is(NsId::A, "stretch")
                            && e.elems().all(|f| {
                                f.is(NsId::A, "fillRect")
                                    && f.attrs.is_empty()
                                    && f.children.is_empty()
                            }))
                })
        } else if c.is(NsId::PIC, "spPr") {
            c.attrs.is_empty()
                && c.elems().all(|e| {
                    if e.is(NsId::A, "xfrm") {
                        e.attrs.is_empty()
                            && e.elems().all(|x| {
                                (x.is(NsId::A, "off")
                                    && x.attr(NsId::NONE, "x") == Some("0")
                                    && x.attr(NsId::NONE, "y") == Some("0")
                                    && x.attrs.len() == 2)
                                    || (x.is(NsId::A, "ext")
                                        && x.attr(NsId::NONE, "cx").and_then(int) == Some(cx)
                                        && x.attr(NsId::NONE, "cy").and_then(int) == Some(cy)
                                        && x.attrs.len() == 2)
                            })
                    } else if e.is(NsId::A, "prstGeom") {
                        e.attr(NsId::NONE, "prst") == Some("rect")
                            && e.attrs.len() == 1
                            && e.elems()
                                .all(|a| a.is(NsId::A, "avLst") && a.children.is_empty())
                    } else {
                        false
                    }
                })
        } else {
            false
        };
        if !ok {
            return false;
        }
        ok_parts += 1;
    }
    ok_parts == 3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_text() {
        assert_eq!(clean_text("a\nb\u{FFFC}\u{1}\tc"), "a b\u{FFFD}\tc");
    }

    #[test]
    fn vml_sizes() {
        assert_eq!(
            vml_size("position:absolute;width:72pt;height:36pt"),
            Some((914_400, 457_200))
        );
        assert_eq!(
            vml_size("width:1in;height:2.54cm"),
            Some((914_400, 914_400))
        );
        assert_eq!(vml_size("margin-left:3pt"), None);
    }
}
