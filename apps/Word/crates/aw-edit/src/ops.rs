//! Low-level model mutations that keep the paragraph and container invariants
//! (spans cover the text, one object per `CH_OBJECT`, markers on char boundaries, every
//! story and cell ends with a paragraph).
//!
//! All functions clamp their inputs: malformed offsets and paths degrade to no-ops or to
//! the nearest valid position instead of panicking.

use std::sync::Arc;

use aw_model::{
    Block, BlockPath, CH_OBJECT, Hyperlink, InlineObject, Marker, MarkerKind, Paragraph, Revision,
    RunProps, Span, Story, Table, VMerge,
};

use crate::tree::{BlocksMut, blocks_mut, container_len, container_of, path_in, row_grid};
use crate::units::floor_char;

/// Formatting, link and revision of a span to create.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SpanAttrs {
    pub props: Arc<RunProps>,
    pub link: Option<Arc<Hyperlink>>,
    pub rev: Option<Arc<Revision>>,
}

impl SpanAttrs {
    pub(crate) fn plain(props: Arc<RunProps>) -> Self {
        Self {
            props,
            link: None,
            rev: None,
        }
    }

    /// A new span with these attributes. New text never gets a character's
    /// [`aw_model::RawBytes`] (typing next to a U+FFFD read from a text file).
    pub(crate) fn span(&self, len: u32) -> Span {
        Span {
            len,
            props: self.props.clone(),
            link: self.link.clone(),
            rev: self.rev.clone(),
            raw: None,
        }
    }

    pub(crate) fn of(span: &Span) -> Self {
        Self {
            props: span.props.clone(),
            link: span.link.clone(),
            rev: span.rev.clone(),
        }
    }
}

/// A piece of paragraph content: text with its spans, objects and markers (marker
/// offsets relative to the piece start).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Piece {
    pub text: String,
    pub spans: Vec<Span>,
    pub objects: Vec<InlineObject>,
    pub markers: Vec<Marker>,
}

impl Piece {
    /// Plain text (no `CH_OBJECT`s expected) in one span.
    pub(crate) fn text(text: &str, attrs: &SpanAttrs) -> Self {
        let mut p = Piece::default();
        if !text.is_empty() {
            p.text.push_str(text);
            p.spans.push(attrs.span(text.len() as u32));
        }
        p
    }

    /// One inline object.
    pub(crate) fn object(obj: InlineObject, attrs: &SpanAttrs) -> Self {
        let mut p = Piece::text(&CH_OBJECT.to_string(), attrs);
        p.objects.push(obj);
        p
    }

    pub(crate) fn len(&self) -> u32 {
        self.text.len() as u32
    }

    /// The whole content of a paragraph.
    pub(crate) fn of_paragraph(p: &Paragraph) -> Self {
        Piece {
            text: p.text.clone(),
            spans: p.spans.clone(),
            objects: p.objects.clone(),
            markers: p.markers.clone(),
        }
    }
}

/// Markers that belong with the text that follows them (a split puts them in the second
/// half; end-like markers stay with the text before).
pub(crate) fn marker_leads(kind: &MarkerKind) -> bool {
    match kind {
        MarkerKind::BookmarkStart { .. }
        | MarkerKind::CommentStart { .. }
        | MarkerKind::FieldBegin { .. }
        | MarkerKind::FieldSeparate => true,
        MarkerKind::BookmarkEnd { .. }
        | MarkerKind::CommentEnd { .. }
        | MarkerKind::CommentRef { .. }
        | MarkerKind::FieldEnd => false,
        MarkerKind::Opaque(x) => match x.after.as_deref() {
            Some(a) if a == aw_docx::conv::WRAP_INLINE || a == aw_docx::conv::WRAP_BLOCK => true,
            Some(a) if a == aw_docx::conv::WRAP_END || a == aw_docx::conv::WRAP_BLOCK_END => false,
            _ => {
                let name = x
                    .xml
                    .trim_start()
                    .trim_start_matches('<')
                    .split(|c: char| c.is_whitespace() || c == '/' || c == '>')
                    .next()
                    .unwrap_or("");
                !name.ends_with("End")
            }
        },
    }
}

/// Make a span boundary at `offset`; returns the index of the first span starting at
/// or after it (`spans.len()` at the end).
pub(crate) fn split_span_at(p: &mut Paragraph, offset: u32) -> usize {
    let mut start = 0u32;
    for i in 0..p.spans.len() {
        let len = p.spans[i].len;
        if offset <= start {
            return i;
        }
        if offset < start + len {
            let first = offset - start;
            let mut tail = p.spans[i].clone();
            tail.len = len - first;
            p.spans[i].len = first;
            p.spans.insert(i + 1, tail);
            return i + 1;
        }
        start += len;
    }
    p.spans.len()
}

/// Number of `CH_OBJECT`s before byte `offset`.
fn objects_before(text: &str, offset: usize) -> usize {
    text[..floor_char(text, offset)].matches(CH_OBJECT).count()
}

/// Repair a paragraph whose spans/objects disagree with its text (malformed input):
/// spans are trimmed or extended to cover the text, missing objects become empty
/// opaque objects, extra objects are dropped, markers are clamped.
pub(crate) fn repair(p: &mut Paragraph) {
    if p.check().is_ok() {
        return;
    }
    let len = p.text.len() as u32;
    let mut total = 0u32;
    let mut spans = Vec::new();
    for mut s in std::mem::take(&mut p.spans) {
        if total >= len {
            break;
        }
        s.len = s.len.min(len - total);
        let end = floor_char(&p.text, (total + s.len) as usize) as u32;
        s.len = end.saturating_sub(total);
        total += s.len;
        if s.len > 0 {
            spans.push(s);
        }
    }
    if total < len {
        let props = spans
            .last()
            .map_or_else(|| p.mark.clone(), |s: &Span| s.props.clone());
        spans.push(Span {
            len: len - total,
            props,
            link: None,
            rev: None,
            raw: None,
        });
    }
    p.spans = spans;
    let n = p.text.matches(CH_OBJECT).count();
    p.objects.truncate(n);
    while p.objects.len() < n {
        p.objects.push(InlineObject::Opaque {
            xml: aw_model::OpaqueXml::default(),
            fallback_image: None,
            anchored: false,
            drawing: Default::default(),
        });
    }
    for m in &mut p.markers {
        m.offset = floor_char(&p.text, m.offset as usize) as u32;
    }
    p.normalize();
}

/// Insert a piece at `offset` (clamped to a char boundary). Markers already at `offset`
/// stay before the inserted content.
pub(crate) fn insert_piece(p: &mut Paragraph, offset: u32, piece: Piece) {
    if piece.text.is_empty() && piece.markers.is_empty() {
        return;
    }
    let offset = floor_char(&p.text, offset as usize) as u32;
    let shift = piece.len();
    let idx = split_span_at(p, offset);
    p.spans.splice(idx..idx, piece.spans);
    let oi = objects_before(&p.text, offset as usize).min(p.objects.len());
    p.objects.splice(oi..oi, piece.objects);
    let mpos = p
        .markers
        .iter()
        .position(|m| m.offset > offset)
        .unwrap_or(p.markers.len());
    for m in &mut p.markers {
        if m.offset > offset {
            m.offset += shift;
        }
    }
    let new_markers: Vec<Marker> = piece
        .markers
        .into_iter()
        .map(|m| Marker {
            offset: offset + m.offset.min(shift),
            kind: m.kind,
        })
        .collect();
    p.markers.splice(mpos..mpos, new_markers);
    p.text.insert_str(offset as usize, &piece.text);
    p.normalize();
}

/// Insert plain text with the given attributes; returns the end offset.
pub(crate) fn insert_text(p: &mut Paragraph, offset: u32, text: &str, attrs: &SpanAttrs) -> u32 {
    let offset = floor_char(&p.text, offset as usize) as u32;
    insert_piece(p, offset, Piece::text(text, attrs));
    offset + text.len() as u32
}

/// Replace `start..end` (clamped) with plain text; returns the end of the new text.
/// Markers at `start` stay before the new text and markers at `end` after it (a
/// bookmark or field around the replaced word keeps around its replacement); markers
/// strictly inside move to the end of the new text.
pub(crate) fn replace_text(
    p: &mut Paragraph,
    start: u32,
    end: u32,
    text: &str,
    attrs: &SpanAttrs,
) -> u32 {
    let s = floor_char(&p.text, start as usize) as u32;
    let e = (floor_char(&p.text, end as usize) as u32).max(s);
    // Insert first (markers at `s` stay before it, later ones shift), then delete the
    // old text, which now follows the new text.
    let new_end = insert_text(p, s, text, attrs);
    let shift = new_end - s;
    delete_text(p, new_end, e + shift);
    new_end
}

/// Insert text typed at a caret: like [`insert_text`], except that a complex field
/// starting at `offset` stays after the new text. Text typed just before a field (a
/// DATE, REF or HYPERLINK field at the start of a paragraph, say) must not land in the
/// field's result, which Word replaces when the field updates. Returns the end offset.
pub(crate) fn insert_text_before_fields(
    p: &mut Paragraph,
    offset: u32,
    text: &str,
    attrs: &SpanAttrs,
) -> u32 {
    let offset = floor_char(&p.text, offset as usize) as u32;
    let first_field = p
        .markers
        .iter()
        .position(|m| m.offset == offset && matches!(m.kind, MarkerKind::FieldBegin { .. }));
    let end = insert_text(p, offset, text, attrs);
    if let Some(i) = first_field {
        let shift = end - offset;
        for m in p.markers.iter_mut().skip(i) {
            if m.offset == offset {
                m.offset += shift;
            }
        }
    }
    end
}

/// Remove the markers of fields that lie completely inside `start..=end`.
fn remove_complete_fields(markers: &mut Vec<Marker>, start: u32, end: u32) {
    let mut remove = vec![false; markers.len()];
    for i in 0..markers.len() {
        let m = &markers[i];
        if !matches!(m.kind, MarkerKind::FieldBegin { .. }) || m.offset < start || m.offset > end {
            continue;
        }
        let mut depth = 0i32;
        let mut end_idx = None;
        for (j, mj) in markers.iter().enumerate().skip(i) {
            match mj.kind {
                MarkerKind::FieldBegin { .. } => depth += 1,
                MarkerKind::FieldEnd => {
                    depth -= 1;
                    if depth == 0 {
                        end_idx = Some(j);
                        break;
                    }
                }
                _ => {}
            }
        }
        if let Some(j) = end_idx
            && markers[j].offset <= end
        {
            for (k, flag) in remove.iter_mut().enumerate().take(j + 1).skip(i) {
                if matches!(
                    markers[k].kind,
                    MarkerKind::FieldBegin { .. }
                        | MarkerKind::FieldSeparate
                        | MarkerKind::FieldEnd
                ) {
                    *flag = true;
                }
            }
        }
    }
    let mut it = remove.into_iter();
    markers.retain(|_| !it.next().unwrap_or(false));
}

/// Delete `start..end` (clamped) from a paragraph. Objects in the range are removed,
/// fields wholly inside it are removed, other markers move to `start`.
pub(crate) fn delete_text(p: &mut Paragraph, start: u32, end: u32) {
    let s = floor_char(&p.text, start as usize) as u32;
    let e = floor_char(&p.text, end as usize) as u32;
    if e <= s {
        return;
    }
    let first = split_span_at(p, s);
    let last = split_span_at(p, e);
    p.spans.drain(first..last);
    let o0 = objects_before(&p.text, s as usize);
    let n = p.text[s as usize..e as usize].matches(CH_OBJECT).count();
    let o1 = (o0 + n).min(p.objects.len());
    p.objects.drain(o0.min(o1)..o1);
    remove_complete_fields(&mut p.markers, s, e);
    let d = e - s;
    for m in &mut p.markers {
        if m.offset >= e {
            m.offset -= d;
        } else if m.offset > s {
            m.offset = s;
        }
    }
    p.text.replace_range(s as usize..e as usize, "");
    p.normalize();
}

/// Remove the inline wrappers (content controls, custom XML, smart tags read through)
/// whose start and end marks both lie in `start..end`: a deletion that takes all of a
/// wrapper's content and both of its boundaries takes the wrapper too, instead of
/// leaving an empty one behind. Leading marks at `start` and trailing ones at `end`
/// count as inside (the rule `copy_piece` copies by).
pub(crate) fn drop_inline_wrappers_within(p: &mut Paragraph, start: u32, end: u32) {
    let is = |m: &Marker, kind: &str| matches!(&m.kind, MarkerKind::Opaque(x) if x.after.as_deref() == Some(kind));
    if !p.markers.iter().any(|m| is(m, aw_docx::conv::WRAP_INLINE)) {
        return;
    }
    let len = p.len();
    let inside = |m: &Marker| {
        (m.offset > start && m.offset < end)
            || (m.offset == start && (start == 0 || marker_leads(&m.kind)))
            || (m.offset == end && end != start && (end == len || !marker_leads(&m.kind)))
    };
    let mut stack: Vec<usize> = Vec::new();
    let mut remove = vec![false; p.markers.len()];
    for (i, m) in p.markers.iter().enumerate() {
        if is(m, aw_docx::conv::WRAP_INLINE) {
            stack.push(i);
        } else if is(m, aw_docx::conv::WRAP_END)
            && let Some(open) = stack.pop()
            && inside(&p.markers[open])
            && inside(m)
        {
            remove[open] = true;
            remove[i] = true;
        }
    }
    let mut it = remove.into_iter();
    p.markers.retain(|_| !it.next().unwrap_or(false));
}

/// Copy `start..end` of a paragraph as a piece. Markers strictly inside are copied;
/// at the edges, leading markers at `start` and trailing ones at `end` (all of them at
/// the paragraph start/end).
pub(crate) fn copy_piece(p: &Paragraph, start: u32, end: u32) -> Piece {
    let s = floor_char(&p.text, start as usize) as u32;
    let e = (floor_char(&p.text, end as usize) as u32).max(s);
    let mut out = Piece {
        text: p.text[s as usize..e as usize].to_owned(),
        ..Piece::default()
    };
    for (r, span) in p.spans_with_ranges() {
        let a = r.start.max(s);
        let b = r.end.min(e);
        if b > a {
            let mut sp = span.clone();
            sp.len = b - a;
            out.spans.push(sp);
        }
    }
    let o0 = objects_before(&p.text, s as usize).min(p.objects.len());
    let n = out.text.matches(CH_OBJECT).count();
    out.objects = p.objects[o0..(o0 + n).min(p.objects.len())].to_vec();
    let len = p.len();
    for m in &p.markers {
        let take = (m.offset > s && m.offset < e)
            || (m.offset == s && (s == 0 || marker_leads(&m.kind)))
            || (m.offset == e && e != s && (e == len || !marker_leads(&m.kind)));
        if take {
            out.markers.push(Marker {
                offset: m.offset - s,
                kind: m.kind.clone(),
            });
        }
    }
    out
}

/// Split a paragraph at `at`: `p` keeps the head, the returned paragraph is the tail.
/// The tail keeps the paragraph mark (its run properties, revision and any section
/// break); the head's mark takes the formatting of the character before the split. Both
/// keep the paragraph's line end (a text file's line split with Enter).
pub(crate) fn split_off(p: &mut Paragraph, at: u32) -> Paragraph {
    let at = floor_char(&p.text, at as usize) as u32;
    let idx = split_span_at(p, at);
    let tail_spans = p.spans.split_off(idx);
    let n_obj = objects_before(&p.text, at as usize).min(p.objects.len());
    let tail_objects = p.objects.split_off(n_obj);
    let tail_text = p.text.split_off(at as usize);
    let mut head_m = Vec::new();
    let mut tail_m = Vec::new();
    for m in std::mem::take(&mut p.markers) {
        if m.offset < at || (m.offset == at && !marker_leads(&m.kind)) {
            head_m.push(m);
        } else {
            tail_m.push(Marker {
                offset: m.offset.saturating_sub(at),
                kind: m.kind,
            });
        }
    }
    p.markers = head_m;
    let mut tail_props = p.props.clone();
    tail_props.section = p.props.section.take();
    // Both halves end with the line end the paragraph had (a text file's line).
    let tail = Paragraph {
        props: tail_props,
        mark: p.mark.clone(),
        mark_rev: p.mark_rev.take(),
        text: tail_text,
        spans: tail_spans,
        objects: tail_objects,
        markers: tail_m,
        attrs: Vec::new(),
        line_end: p.line_end,
    };
    if at > 0 {
        p.mark = p.props_for_insert(at);
    }
    p.normalize();
    tail
}

/// Append the content of `tail` to `p` (props of `p` are kept).
pub(crate) fn append(p: &mut Paragraph, tail: &Paragraph) {
    let at = p.len();
    insert_piece(p, at, Piece::of_paragraph(tail));
}

/// Split spans at `start` and `end` and call `f` for every span inside the range.
pub(crate) fn map_spans(p: &mut Paragraph, start: u32, end: u32, mut f: impl FnMut(&mut Span)) {
    let s = floor_char(&p.text, start as usize) as u32;
    let e = floor_char(&p.text, end as usize) as u32;
    if e <= s {
        return;
    }
    let first = split_span_at(p, s);
    let last = split_span_at(p, e);
    for sp in &mut p.spans[first..last] {
        f(sp);
    }
    p.normalize();
}

/// Replace the characters of `start..end` one by one through `map` (case changes),
/// keeping each character's span attributes, objects and markers. `map` gets each
/// char and its byte offset; objects are never passed to it.
pub(crate) fn transform_chars(
    p: &mut Paragraph,
    start: u32,
    end: u32,
    mut map: impl FnMut(usize, char) -> String,
) {
    let s = floor_char(&p.text, start as usize);
    let e = floor_char(&p.text, end as usize);
    if e <= s {
        return;
    }
    // Old offset -> new offset at every char boundary in the range.
    let mut new_text = String::new();
    let mut new_spans: Vec<Span> = Vec::new();
    let mut bounds: Vec<(usize, usize)> = Vec::new();
    let spans: Vec<(std::ops::Range<u32>, Span)> =
        p.spans_with_ranges().map(|(r, s)| (r, s.clone())).collect();
    // Characters are visited in order, so the span holding each one is found by walking
    // forward (linear in characters + spans, not their product).
    let mut si = 0usize;
    for (off, c) in p.text[s..e].char_indices() {
        let abs = s + off;
        bounds.push((abs, s + new_text.len()));
        let mapped = if c == CH_OBJECT {
            c.to_string()
        } else {
            map(abs, c)
        };
        let mapped = if mapped.contains(CH_OBJECT) && c != CH_OBJECT {
            c.to_string()
        } else {
            mapped
        };
        while si < spans.len() && spans[si].0.end as usize <= abs {
            si += 1;
        }
        let span = spans
            .get(si)
            .filter(|(r, _)| (r.start as usize) <= abs)
            .map(|(_, sp)| sp.clone());
        if let Some(mut sp) = span {
            sp.len = mapped.len() as u32;
            // A U+FFFD read from a text file keeps its bytes only while it stays itself.
            if sp.raw.is_some() && mapped.chars().ne([c]) {
                sp.raw = None;
            }
            if let Some(last) = new_spans.last_mut()
                && last.same_attrs(&sp)
            {
                last.len += sp.len;
            } else if sp.len > 0 {
                new_spans.push(sp);
            }
        }
        new_text.push_str(&mapped);
    }
    let first = split_span_at(p, s as u32);
    let last = split_span_at(p, e as u32);
    let covered: u32 = new_spans.iter().map(|sp| sp.len).sum();
    if covered as usize != new_text.len() {
        // Spans did not cover the range (malformed input): keep one span.
        let attrs = p
            .spans
            .get(first)
            .cloned()
            .map_or_else(|| SpanAttrs::plain(p.mark.clone()), |sp| SpanAttrs::of(&sp));
        new_spans = vec![attrs.span(new_text.len() as u32)];
    }
    p.spans.splice(first..last, new_spans);
    let delta = new_text.len() as i64 - (e - s) as i64;
    for m in &mut p.markers {
        let o = m.offset as usize;
        if o >= e {
            m.offset = (o as i64 + delta).max(0) as u32;
        } else if o > s {
            m.offset = bounds
                .binary_search_by_key(&o, |&(old, _)| old)
                .map_or(s, |i| bounds[i].1) as u32;
        }
    }
    p.text.replace_range(s..e, &new_text);
    p.normalize();
}

/// Fix vertical merges after rows were removed or reordered: a continuation with
/// nothing to continue becomes a restart; a restart with nothing below becomes plain.
pub(crate) fn fix_vmerge(t: &mut Table) {
    for r in 0..t.rows.len() {
        let grid = row_grid(&t.rows[r]);
        for (ci, &(start, _)) in grid.iter().enumerate() {
            if t.rows[r].cells[ci].props.v_merge != Some(VMerge::Continue) {
                continue;
            }
            let above_merged = r > 0 && {
                let ag = row_grid(&t.rows[r - 1]);
                ag.iter()
                    .position(|&(s, _)| s == start)
                    .is_some_and(|ai| t.rows[r - 1].cells[ai].props.v_merge.is_some())
            };
            if !above_merged {
                t.rows[r].cells[ci].props.v_merge = Some(VMerge::Restart);
            }
        }
    }
    for r in 0..t.rows.len() {
        let grid = row_grid(&t.rows[r]);
        for (ci, &(start, _)) in grid.iter().enumerate() {
            if t.rows[r].cells[ci].props.v_merge != Some(VMerge::Restart) {
                continue;
            }
            let below_continues = t.rows.get(r + 1).is_some_and(|below| {
                let bg = row_grid(below);
                bg.iter()
                    .position(|&(s, _)| s == start)
                    .is_some_and(|bi| below.cells[bi].props.v_merge == Some(VMerge::Continue))
            });
            if !below_continues {
                t.rows[r].cells[ci].props.v_merge = None;
            }
        }
    }
}

/// Remove rows `start..end` (clamped) and repair vertical merges.
pub(crate) fn delete_rows(t: &mut Table, start: usize, end: usize) {
    let (s, e) = (start.min(t.rows.len()), end.min(t.rows.len()));
    if s < e {
        t.rows.drain(s..e);
        fix_vmerge(t);
    }
}

/// The first paragraph at or after block `i` of a container (descending into tables),
/// else the last paragraph of the container.
pub(crate) fn paragraph_from(story: &Story, prefix: &[u32], i: usize) -> Option<BlockPath> {
    let n = container_len(story, prefix)?;
    for j in i..n {
        let path = path_in(prefix, j);
        match story.block(&path)? {
            Block::Paragraph(_) => return Some(path),
            Block::Table(t) => {
                for (ri, row) in t.rows.iter().enumerate() {
                    for ci in 0..row.cells.len() {
                        if let Some(p) = crate::tree::cell_first_paragraph(story, &path, ri, ci) {
                            return Some(p);
                        }
                    }
                }
            }
            Block::Opaque(_) => {}
        }
    }
    (0..n).rev().find_map(|j| {
        let path = path_in(prefix, j);
        story.paragraph(&path).map(|_| path)
    })
}

/// The section break kept when two paragraphs merge: the later one's, else the earlier
/// one's (Word keeps the break mark). `None` when both carry one (do not merge).
fn merged_section(
    a: &Option<Box<aw_model::SectionProps>>,
    b: &Option<Box<aw_model::SectionProps>>,
) -> Option<Option<Box<aw_model::SectionProps>>> {
    match (a, b) {
        (Some(_), Some(_)) => None,
        (Some(s), None) | (None, Some(s)) => Some(Some(s.clone())),
        (None, None) => Some(None),
    }
}

/// Merge the paragraph after block `i` of `blocks` into paragraph `i` (§5.4): the
/// result keeps the first paragraph's properties and mark, except that an empty first
/// paragraph is simply removed so the second keeps its own. A section break on either
/// side survives on the merged paragraph. Returns the seam offset in the merged
/// paragraph, and whether the first paragraph was dropped; `None` when no merge
/// happened (not two paragraphs, or both end sections).
pub(crate) fn merge_with_next(blocks: &mut BlocksMut<'_>, i: usize) -> Option<(u32, bool)> {
    let first = blocks.get(i)?.as_paragraph()?;
    let second = blocks.get(i + 1)?.as_paragraph()?;
    let section = merged_section(&first.props.section, &second.props.section)?;
    if first.is_empty() && !second.is_empty() {
        let first = blocks.remove(i)?;
        let Block::Paragraph(first) = first else {
            return None;
        };
        let p = blocks.paragraph_mut(i)?;
        p.props.section = section;
        if !first.markers.is_empty() {
            let piece = Piece {
                markers: first.markers,
                ..Piece::default()
            };
            insert_piece(p, 0, piece);
        }
        return Some((0, true));
    }
    let second = match blocks.remove(i + 1)? {
        Block::Paragraph(p) => p,
        other => {
            blocks.insert(i + 1, other);
            return None;
        }
    };
    let p = blocks.paragraph_mut(i)?;
    let seam = p.len();
    append(p, &second);
    p.props.section = section;
    // The line end between the two is the one deleted: the second's ends the text.
    p.line_end = second.line_end;
    Some((seam, false))
}

/// Merge after deleting a range that ends in paragraph `i + 1` and includes paragraph
/// `i`'s mark (§5.3): like [`merge_with_next`], except that the deleted mark takes its
/// section break with it, so the merged paragraph keeps the second paragraph's (Word
/// stores a section's properties in the mark that ends it; deleting that mark merges the
/// section into the following one). A first paragraph left empty is removed and the
/// second keeps all of its own properties.
pub(crate) fn merge_deleting_mark(blocks: &mut BlocksMut<'_>, i: usize) -> Option<(u32, bool)> {
    let first = blocks.get(i)?.as_paragraph()?;
    let second = blocks.get(i + 1)?.as_paragraph()?;
    let section = second.props.section.clone();
    if first.is_empty() && !second.is_empty() {
        let first = blocks.remove(i)?;
        let Block::Paragraph(first) = first else {
            return None;
        };
        let p = blocks.paragraph_mut(i)?;
        if !first.markers.is_empty() {
            let piece = Piece {
                markers: first.markers,
                ..Piece::default()
            };
            insert_piece(p, 0, piece);
        }
        return Some((0, true));
    }
    let second = match blocks.remove(i + 1)? {
        Block::Paragraph(p) => p,
        other => {
            blocks.insert(i + 1, other);
            return None;
        }
    };
    let p = blocks.paragraph_mut(i)?;
    let seam = p.len();
    append(p, &second);
    p.props.section = section;
    // The line end between the two is the one deleted: the second's ends the text.
    p.line_end = second.line_end;
    Some((seam, false))
}

/// Split the paragraph at `path` at offset `at`; returns the path of the new second
/// paragraph.
pub(crate) fn split_paragraph(story: &mut Story, path: &BlockPath, at: u32) -> Option<BlockPath> {
    let prefix = container_of(path).to_vec();
    let i = path.last();
    let mut blocks = blocks_mut(story, &prefix)?;
    let p = blocks.paragraph_mut(i)?;
    let tail = split_off(p, at);
    blocks.insert(i + 1, Block::Paragraph(tail));
    Some(path_in(&prefix, i + 1))
}

/// Make sure the story ends with a paragraph and is never empty.
pub(crate) fn fix_story(story: &mut Story) {
    if let Some(mut b) = blocks_mut(story, &[]) {
        b.ensure_ends_with_paragraph();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aw_model::testing::*;
    use aw_model::{FieldKind, NoteId, ParaProps};

    fn attrs(bold: bool) -> SpanAttrs {
        SpanAttrs::plain(Arc::new(RunProps {
            bold: bold.then_some(true),
            ..RunProps::default()
        }))
    }

    fn marker(offset: u32, kind: MarkerKind) -> Marker {
        Marker { offset, kind }
    }

    #[test]
    fn insert_and_delete_keep_invariants() {
        let mut p = para("Hello world");
        insert_text(&mut p, 5, ",", &attrs(true));
        assert_eq!(p.text, "Hello, world");
        assert_eq!(p.spans.len(), 3);
        p.check().unwrap();
        delete_text(&mut p, 4, 7);
        assert_eq!(p.text, "Hellworld");
        assert_eq!(p.spans.len(), 1);
        p.check().unwrap();
        // Clamped, never panics.
        delete_text(&mut p, 50, 99);
        insert_text(&mut p, 99, "!", &attrs(false));
        assert_eq!(p.text, "Hellworld!");
        p.check().unwrap();
    }

    #[test]
    fn objects_follow_their_characters() {
        let mut p = para("ab");
        let img = InlineObject::FootnoteRef(NoteId(1));
        insert_piece(&mut p, 1, Piece::object(img.clone(), &attrs(false)));
        let f = InlineObject::Field {
            kind: FieldKind::Page,
            instr: " PAGE ".into(),
            cached: "1".into(),
            simple: true,
        };
        insert_piece(&mut p, 0, Piece::object(f.clone(), &attrs(false)));
        assert_eq!(p.objects, vec![f.clone(), img.clone()]);
        p.check().unwrap();
        let tail = split_off(&mut p, 4); // after the first object and 'a'
        assert_eq!(p.objects, vec![f]);
        assert_eq!(tail.objects, vec![img]);
        p.check().unwrap();
        tail.check().unwrap();
        let mut q = p.clone();
        append(&mut q, &tail);
        assert_eq!(q.objects.len(), 2);
        q.check().unwrap();
        let n = q.len();
        delete_text(&mut q, 0, n);
        assert!(q.objects.is_empty());
        q.check().unwrap();
    }

    #[test]
    fn markers_split_by_kind() {
        let mut p = para("abcd");
        p.markers = vec![
            marker(2, MarkerKind::BookmarkEnd { id: 1 }),
            marker(
                2,
                MarkerKind::BookmarkStart {
                    id: 2,
                    name: "b".into(),
                },
            ),
            marker(4, MarkerKind::CommentEnd { id: 3 }),
        ];
        let tail = split_off(&mut p, 2);
        assert_eq!(
            p.markers,
            vec![marker(2, MarkerKind::BookmarkEnd { id: 1 })]
        );
        assert_eq!(
            tail.markers[0],
            marker(
                0,
                MarkerKind::BookmarkStart {
                    id: 2,
                    name: "b".into()
                }
            )
        );
        assert_eq!(tail.markers[1].offset, 2);
    }

    #[test]
    fn deleting_a_whole_field_removes_its_markers() {
        let mut p = para("x12y");
        p.markers = vec![
            marker(
                1,
                MarkerKind::FieldBegin {
                    instr: " DATE ".into(),
                    extra: None,
                },
            ),
            marker(1, MarkerKind::FieldSeparate),
            marker(3, MarkerKind::FieldEnd),
            marker(3, MarkerKind::BookmarkEnd { id: 4 }),
        ];
        let mut q = p.clone();
        delete_text(&mut q, 2, 3); // part of the result: field stays
        assert_eq!(q.markers.len(), 4);
        delete_text(&mut p, 1, 3); // the whole result: field goes
        assert_eq!(
            p.markers,
            vec![marker(1, MarkerKind::BookmarkEnd { id: 4 })]
        );
        p.check().unwrap();
    }

    #[test]
    fn copy_piece_slices_spans() {
        let p = para_with_runs(&[("ab", bold()), ("cd", RunProps::default())]);
        let piece = copy_piece(&p, 1, 3);
        assert_eq!(piece.text, "bc");
        assert_eq!(piece.spans.len(), 2);
        assert_eq!(piece.spans[0].len, 1);
        let empty = copy_piece(&p, 9, 2);
        assert!(empty.text.is_empty());
    }

    #[test]
    fn split_moves_section_to_tail() {
        let mut p = Paragraph::with_text(
            ParaProps {
                section: Some(Box::new(aw_model::SectionProps::letter())),
                ..ParaProps::default()
            },
            "abc",
            bold(),
        );
        let tail = split_off(&mut p, 1);
        assert!(p.props.section.is_none());
        assert!(tail.props.section.is_some());
        assert_eq!(p.mark.bold, Some(true));
    }

    #[test]
    fn merge_rules() {
        let mut doc = doc_with_paragraphs(&["", "Title"]);
        doc = styled(doc, 1, "heading 1");
        let mut b = blocks_mut(&mut doc.body, &[]).unwrap();
        assert_eq!(merge_with_next(&mut b, 0), Some((0, true)));
        assert_eq!(body_paragraph(&doc, 0).text, "Title");
        assert!(body_paragraph(&doc, 0).props.style.is_some());

        let mut doc = doc_with_paragraphs(&["Title", "Body"]);
        doc = styled(doc, 0, "heading 1");
        let mut b = blocks_mut(&mut doc.body, &[]).unwrap();
        assert_eq!(merge_with_next(&mut b, 0), Some((5, false)));
        assert_eq!(body_paragraph(&doc, 0).text, "TitleBody");
        assert_eq!(
            body_paragraph(&doc, 0).props.style.as_deref(),
            Some("Heading1")
        );
    }

    #[test]
    fn transform_keeps_runs_when_length_changes() {
        // U+FB01 (3 bytes) upper-cases to "FI" (2 bytes); ß (2 bytes) to "SS" (2 bytes).
        let mut p = para_with_runs(&[("a\u{FB01}", bold()), ("b ße", RunProps::default())]);
        p.markers = vec![marker(4, MarkerKind::BookmarkEnd { id: 1 })];
        let n = p.len();
        transform_chars(&mut p, 0, n, |_, c| c.to_uppercase().collect());
        assert_eq!(p.text, "AFIB SSE");
        assert_eq!(p.spans[0].len, 3);
        assert_eq!(p.markers[0].offset, 3);
        p.check().unwrap();
    }

    #[test]
    fn repair_fixes_malformed_paragraphs() {
        let mut p = para("abc");
        p.spans[0].len = 99;
        p.text.push(CH_OBJECT);
        p.markers.push(marker(77, MarkerKind::FieldEnd));
        repair(&mut p);
        p.check().unwrap();
        assert_eq!(p.objects.len(), 1);
    }

    #[test]
    fn row_deletion_repairs_vmerge() {
        let mut t = match text_table(&[&["a"], &["b"], &["c"]]) {
            Block::Table(t) => t,
            _ => unreachable!(),
        };
        t.rows[0].cells[0].props.v_merge = Some(VMerge::Restart);
        t.rows[1].cells[0].props.v_merge = Some(VMerge::Continue);
        t.rows[2].cells[0].props.v_merge = Some(VMerge::Continue);
        delete_rows(&mut t, 0, 1);
        assert_eq!(t.rows[0].cells[0].props.v_merge, Some(VMerge::Restart));
        assert_eq!(t.rows[1].cells[0].props.v_merge, Some(VMerge::Continue));
        delete_rows(&mut t, 1, 2);
        assert_eq!(t.rows[0].cells[0].props.v_merge, None);
    }
}
