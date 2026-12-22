//! Comment and bookmark anchors across a range that is deleted, cut or copied (Word's
//! rules): a comment whose every anchor (range start, range end, reference mark) lies in
//! the range belongs to that text. It travels with a copy or cut and is removed by a
//! deletion. One that only partly lies in the range stays in the document: its anchors
//! inside the range collapse to the deletion point instead of disappearing.

use std::collections::{BTreeMap, BTreeSet};

use aw_model::{
    Block, BlockPath, CH_OBJECT, DocPos, InlineObject, Marker, MarkerKind, Paragraph, Story,
};

use crate::ops::marker_leads;

/// The comment id a marker belongs to.
pub(crate) fn comment_id(k: &MarkerKind) -> Option<i64> {
    match k {
        MarkerKind::CommentStart { id }
        | MarkerKind::CommentEnd { id }
        | MarkerKind::CommentRef { id } => Some(*id),
        _ => None,
    }
}

fn bookmark_id(k: &MarkerKind) -> Option<i64> {
    match k {
        MarkerKind::BookmarkStart { id, .. } | MarkerKind::BookmarkEnd { id } => Some(*id),
        // Bookmarks kept verbatim (column bookmarks) share the id space.
        MarkerKind::Opaque(op) => aw_docx::package::opaque_bookmark(op).map(|(_, id, _)| id),
        _ => None,
    }
}

/// Comment ids anchored inside the verbatim objects (text boxes, shapes) of `p` that
/// sit in `s..e`, one per anchor.
pub(crate) fn object_comment_ids(p: &Paragraph, s: u32, e: u32) -> Vec<i64> {
    if !p
        .objects
        .iter()
        .any(|o| matches!(o, InlineObject::Opaque { xml, .. } if xml.xml.contains("comment")))
    {
        return Vec::new();
    }
    p.text
        .match_indices(CH_OBJECT)
        .map(|(o, _)| o as u32)
        .zip(p.objects.iter())
        .filter(|(o, _)| *o >= s && *o < e)
        .filter_map(|(_, obj)| match obj {
            InlineObject::Opaque { xml, .. } => Some(aw_docx::package::opaque_comment_ids(xml)),
            _ => None,
        })
        .flatten()
        .collect()
}

/// Does a marker at `m.offset` belong to `s..e` of a paragraph of length `len`? Leading
/// markers at `s` and trailing ones at `e` do (all of them at the paragraph's start and
/// end); this is the rule [`crate::ops::copy_piece`] copies by.
pub(crate) fn in_portion(m: &Marker, s: u32, e: u32, len: u32) -> bool {
    (m.offset > s && m.offset < e)
        || (m.offset == s && (s == 0 || marker_leads(&m.kind)))
        || (m.offset == e && e != s && (e == len || !marker_leads(&m.kind)))
}

/// The part of every paragraph of `story` that lies in `start..end` (same story,
/// ordered): `(path, from, to)` in document order. The paragraph the range ends at
/// offset 0 of is not part of it.
pub(crate) fn portions(story: &Story, start: &DocPos, end: &DocPos) -> Vec<(BlockPath, u32, u32)> {
    let mut out = Vec::new();
    if start.path == end.path {
        if let Some(p) = story.paragraph(&start.path) {
            let s = start.offset.min(p.len());
            let e = end.offset.min(p.len()).max(s);
            out.push((start.path.clone(), s, e));
        }
        return out;
    }
    // Only the top-level blocks the range touches are walked.
    let first = start.path.0.first().copied().unwrap_or(0) as usize;
    let last = end.path.0.first().copied().unwrap_or(0) as usize;
    let mut paths = Vec::new();
    for i in first..=last.min(story.blocks.len().saturating_sub(1)) {
        block_paths(&story.blocks[i], vec![i as u32], &mut paths);
    }
    for path in paths {
        if path < start.path || path > end.path {
            continue;
        }
        let Some(p) = story.paragraph(&path) else {
            continue;
        };
        let len = p.len();
        if path == start.path {
            out.push((path, start.offset.min(len), len));
        } else if path == end.path {
            if end.offset > 0 {
                out.push((path, 0, end.offset.min(len)));
            }
        } else {
            out.push((path, 0, len));
        }
    }
    out
}

/// Paragraph paths inside one block (itself, or the paragraphs of a table's cells).
fn block_paths(b: &Block, prefix: Vec<u32>, out: &mut Vec<BlockPath>) {
    match b {
        Block::Paragraph(_) => out.push(BlockPath(prefix)),
        Block::Table(t) => {
            for (ri, r) in t.rows.iter().enumerate() {
                for (ci, c) in r.cells.iter().enumerate() {
                    for (bi, cb) in c.blocks.iter().enumerate() {
                        let mut p = prefix.clone();
                        p.extend([ri as u32, ci as u32, bi as u32]);
                        block_paths(cb, p, out);
                    }
                }
            }
        }
        Block::Opaque(_) => {}
    }
}

/// What a range holds of the story's comments and bookmarks.
#[derive(Debug, Default)]
pub(crate) struct RangeAnchors {
    /// Comments every anchor of which lies in the range.
    pub contained_comments: BTreeSet<i64>,
    /// Comments with at least one anchor in the range.
    pub touched_comments: BTreeSet<i64>,
    /// Bookmarks with both ends in the range.
    pub contained_bookmarks: BTreeSet<i64>,
}

fn count_story(
    story: &Story,
    f: &dyn Fn(&MarkerKind) -> Option<i64>,
    objects: bool,
) -> BTreeMap<i64, usize> {
    fn walk(
        blocks: &mut dyn Iterator<Item = &Block>,
        f: &dyn Fn(&MarkerKind) -> Option<i64>,
        objects: bool,
        out: &mut BTreeMap<i64, usize>,
    ) {
        for b in blocks {
            match b {
                Block::Paragraph(p) => {
                    for m in &p.markers {
                        if let Some(id) = f(&m.kind) {
                            *out.entry(id).or_insert(0) += 1;
                        }
                    }
                    if objects {
                        for id in object_comment_ids(p, 0, p.len()) {
                            *out.entry(id).or_insert(0) += 1;
                        }
                    }
                }
                Block::Table(t) => {
                    for r in &t.rows {
                        for c in &r.cells {
                            walk(&mut c.blocks.iter(), f, objects, out);
                        }
                    }
                }
                Block::Opaque(_) => {}
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(&mut story.blocks.iter().map(|b| &**b), f, objects, &mut out);
    out
}

/// Analyse `start..end` of `story`.
pub(crate) fn range_anchors(story: &Story, start: &DocPos, end: &DocPos) -> RangeAnchors {
    let mut in_comments: BTreeMap<i64, usize> = BTreeMap::new();
    let mut in_bookmarks: BTreeMap<i64, usize> = BTreeMap::new();
    for (path, s, e) in portions(story, start, end) {
        let Some(p) = story.paragraph(&path) else {
            continue;
        };
        let len = p.len();
        for m in p.markers.iter().filter(|m| in_portion(m, s, e, len)) {
            if let Some(id) = comment_id(&m.kind) {
                *in_comments.entry(id).or_insert(0) += 1;
            } else if let Some(id) = bookmark_id(&m.kind) {
                *in_bookmarks.entry(id).or_insert(0) += 1;
            }
        }
        // Comments in a text box travel and go with it.
        for id in object_comment_ids(p, s, e) {
            *in_comments.entry(id).or_insert(0) += 1;
        }
    }
    let mut out = RangeAnchors::default();
    if in_comments.is_empty() && in_bookmarks.is_empty() {
        return out;
    }
    if !in_comments.is_empty() {
        let all = count_story(story, &comment_id, true);
        for (id, n) in &in_comments {
            out.touched_comments.insert(*id);
            if all.get(id) == Some(n) {
                out.contained_comments.insert(*id);
            }
        }
    }
    if !in_bookmarks.is_empty() {
        let all = count_story(story, &bookmark_id, false);
        for (id, n) in &in_bookmarks {
            if all.get(id) == Some(n) && *n >= 2 {
                out.contained_bookmarks.insert(*id);
            }
        }
    }
    out
}

/// Markers in the range that must survive a deletion of it although their paragraph
/// goes: anchors of comments and bookmarks that reach outside the range. `keep_paths`
/// are the paragraphs the deletion trims rather than removes (their markers collapse
/// to the deletion point on their own).
pub(crate) fn orphaned_markers(
    story: &Story,
    start: &DocPos,
    end: &DocPos,
    anchors: &RangeAnchors,
    keep_paths: &[&BlockPath],
) -> Vec<MarkerKind> {
    let mut out = Vec::new();
    for (path, s, e) in portions(story, start, end) {
        if keep_paths.contains(&&path) {
            continue;
        }
        let Some(p) = story.paragraph(&path) else {
            continue;
        };
        let len = p.len();
        for m in p.markers.iter().filter(|m| in_portion(m, s, e, len)) {
            let keep = match (comment_id(&m.kind), bookmark_id(&m.kind)) {
                (Some(id), _) => !anchors.contained_comments.contains(&id),
                (_, Some(id)) => !anchors.contained_bookmarks.contains(&id),
                _ => false,
            };
            if keep {
                out.push(m.kind.clone());
            }
        }
    }
    out
}

/// Remove every anchor of the given comments from a story.
pub(crate) fn remove_comments(story: &mut Story, ids: &BTreeSet<i64>) {
    if ids.is_empty() {
        return;
    }
    let paths = story.paragraph_paths();
    for path in paths {
        let has = story.paragraph(&path).is_some_and(|p| {
            p.markers
                .iter()
                .any(|m| comment_id(&m.kind).is_some_and(|id| ids.contains(&id)))
        });
        if has && let Some(p) = story.paragraph_mut(&path) {
            p.markers
                .retain(|m| comment_id(&m.kind).is_none_or(|id| !ids.contains(&id)));
        }
    }
}

/// Remove both ends of the given bookmarks from a story.
pub(crate) fn remove_bookmarks(story: &mut Story, ids: &BTreeSet<i64>) {
    if ids.is_empty() {
        return;
    }
    for path in story.paragraph_paths() {
        let has = story.paragraph(&path).is_some_and(|p| {
            p.markers
                .iter()
                .any(|m| bookmark_id(&m.kind).is_some_and(|id| ids.contains(&id)))
        });
        if has && let Some(p) = story.paragraph_mut(&path) {
            p.markers
                .retain(|m| bookmark_id(&m.kind).is_none_or(|id| !ids.contains(&id)));
        }
    }
}

/// Keep only the comment anchors of `keep` in copied blocks (a copy carries the comments
/// it wholly contains; anchors of the others would be dangling halves).
pub(crate) fn retain_comments(blocks: &mut [Block], keep: &BTreeSet<i64>) {
    fn para(p: &mut Paragraph, keep: &BTreeSet<i64>) {
        p.markers
            .retain(|m| comment_id(&m.kind).is_none_or(|id| keep.contains(&id)));
    }
    for b in blocks {
        match b {
            Block::Paragraph(p) => para(p, keep),
            Block::Table(t) => {
                for r in &mut t.rows {
                    for c in &mut r.cells {
                        retain_comments(&mut c.blocks, keep);
                    }
                }
            }
            Block::Opaque(_) => {}
        }
    }
}

/// Comment ids anchored anywhere in a list of blocks.
pub(crate) fn comments_in_blocks<'a>(
    blocks: impl Iterator<Item = &'a Block>,
    out: &mut BTreeSet<i64>,
) {
    for b in blocks {
        match b {
            Block::Paragraph(p) => {
                out.extend(p.markers.iter().filter_map(|m| comment_id(&m.kind)));
                out.extend(object_comment_ids(p, 0, p.len()));
            }
            Block::Table(t) => {
                for r in &t.rows {
                    for c in &r.cells {
                        comments_in_blocks(c.blocks.iter(), out);
                    }
                }
            }
            Block::Opaque(_) => {}
        }
    }
}

/// Comment ids anchored anywhere in a document (every story).
pub(crate) fn anchored_comments(doc: &aw_model::Document) -> BTreeSet<i64> {
    let mut out = BTreeSet::new();
    comments_in_blocks(doc.body.blocks.iter().map(|b| &**b), &mut out);
    for hf in &doc.headers_footers {
        comments_in_blocks(hf.story.blocks.iter().map(|b| &**b), &mut out);
    }
    for n in doc.footnotes.iter().chain(doc.endnotes.iter()) {
        comments_in_blocks(n.story.blocks.iter().map(|b| &**b), &mut out);
    }
    out
}

/// Rewrite comment ids in blocks (`None` in the map removes the anchor).
pub(crate) fn remap_comments(blocks: &mut [Block], map: &BTreeMap<i64, Option<i64>>) {
    if map.is_empty() {
        return;
    }
    for b in blocks {
        match b {
            Block::Paragraph(p) => {
                p.markers.retain(|m| {
                    comment_id(&m.kind).is_none_or(|id| !matches!(map.get(&id), Some(None)))
                });
                for m in &mut p.markers {
                    if let MarkerKind::CommentStart { id }
                    | MarkerKind::CommentEnd { id }
                    | MarkerKind::CommentRef { id } = &mut m.kind
                        && let Some(Some(n)) = map.get(id)
                    {
                        *id = *n;
                    }
                }
                let renames: BTreeMap<i64, i64> = map
                    .iter()
                    .filter_map(|(&k, v)| v.map(|n| (k, n)))
                    .filter(|(k, n)| k != n)
                    .collect();
                if !renames.is_empty() {
                    for o in &mut p.objects {
                        if let InlineObject::Opaque { xml, .. } = o
                            && let Some(new) =
                                aw_docx::package::remap_opaque_comments(xml, &renames)
                        {
                            *xml = new;
                        }
                    }
                }
            }
            Block::Table(t) => {
                for r in &mut t.rows {
                    for c in &mut r.cells {
                        remap_comments(&mut c.blocks, map);
                    }
                }
            }
            Block::Opaque(_) => {}
        }
    }
}
