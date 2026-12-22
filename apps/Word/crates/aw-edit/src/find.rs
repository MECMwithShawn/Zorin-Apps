//! Find and Replace (research/editing-behaviours.md §13).
//!
//! Matching runs over each paragraph's flat text (across runs and fields, never across
//! paragraph marks). Special codes: `^t` tab, `^l` manual line break, `^m` manual page
//! break, `^^` a caret; in replacements also `^&` (the found text) and `^p` (paragraph
//! break). `^p` in a search never matches (searches do not cross paragraphs).

use std::ops::Range;

use aw_model::{BlockPath, CH_LINE_BREAK, CH_PAGE_BREAK, DocPos, Selection, StoryId};

use crate::units::is_word_char;
use crate::{Editor, FindHit, FindOptions};

/// Expand special codes in a search string; `None` when it can never match.
fn parse_query(q: &str) -> Option<String> {
    let mut out = String::new();
    let mut it = q.chars().peekable();
    while let Some(c) = it.next() {
        if c != '^' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('t') => out.push('\t'),
            Some('l') => out.push(CH_LINE_BREAK),
            Some('m') => out.push(CH_PAGE_BREAK),
            Some('^') => out.push('^'),
            Some('p') => return None,
            Some(other) => {
                out.push('^');
                out.push(other);
            }
            None => out.push('^'),
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Expand special codes in a replacement (`^&` = the matched text, `^p` = '\n').
fn parse_replacement(r: &str, found: &str) -> String {
    parse_replacement_pieces(r, found, 0)
        .into_iter()
        .map(|p| p.text)
        .collect()
}

/// A piece of a replacement: typed text, or text of the paragraph being searched (the
/// match for `^&`, a group for `\1`..`\9`) that starts at byte `from` of it. A U+FFFD
/// copied from the paragraph stays the character it was there, with the bytes of a text
/// file it stands for ([`aw_model::RawBytes`]); a typed one never has any.
#[derive(Clone, Debug, PartialEq)]
struct Piece {
    text: String,
    from: Option<u32>,
}

impl Piece {
    fn typed(out: &mut Vec<Piece>, c: char) {
        match out.last_mut() {
            Some(p) if p.from.is_none() => p.text.push(c),
            _ => out.push(Piece {
                text: c.to_string(),
                from: None,
            }),
        }
    }
}

/// [`parse_replacement`] as pieces: `^&` is `found`, which starts at byte `found_at`.
fn parse_replacement_pieces(r: &str, found: &str, found_at: u32) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    let mut it = r.chars();
    while let Some(c) = it.next() {
        if c != '^' {
            Piece::typed(&mut out, c);
            continue;
        }
        match it.next() {
            Some('t') => Piece::typed(&mut out, '\t'),
            Some('l') => Piece::typed(&mut out, CH_LINE_BREAK),
            Some('m') => Piece::typed(&mut out, CH_PAGE_BREAK),
            Some('p') => Piece::typed(&mut out, '\n'),
            Some('&') => out.push(Piece {
                text: found.to_owned(),
                from: Some(found_at),
            }),
            Some('^') => Piece::typed(&mut out, '^'),
            Some(other) => {
                Piece::typed(&mut out, '^');
                Piece::typed(&mut out, other);
            }
            None => Piece::typed(&mut out, '^'),
        }
    }
    out
}

/// Wildcard groups (`\1`..`\9` of `text`, the paragraph) in the typed pieces.
fn expand_group_pieces(
    pieces: Vec<Piece>,
    text: &str,
    groups: &[Option<Range<u32>>],
) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    for p in pieces {
        if p.from.is_some() {
            out.push(p);
            continue;
        }
        let mut it = p.text.chars();
        while let Some(c) = it.next() {
            if c != '\\' {
                Piece::typed(&mut out, c);
                continue;
            }
            match it.next() {
                Some(d @ '1'..='9') => {
                    let k = d as usize - '1' as usize;
                    if let Some(Some(r)) = groups.get(k)
                        && let Some(g) = text.get(r.start as usize..r.end as usize)
                    {
                        out.push(Piece {
                            text: g.to_owned(),
                            from: Some(r.start),
                        });
                    }
                }
                Some(other) => Piece::typed(&mut out, other),
                None => Piece::typed(&mut out, '\\'),
            }
        }
    }
    out
}

/// Punctuation for "Ignore punctuation characters".
fn is_punctuation(c: char) -> bool {
    c.is_ascii_punctuation()
        || matches!(
            c,
            '\u{A1}' | '\u{A7}' | '\u{AB}' | '\u{B6}' | '\u{B7}' | '\u{BB}' | '\u{BF}'
                | '\u{2010}'..='\u{2027}'
                | '\u{2030}'..='\u{205E}'
                | '\u{3001}'..='\u{3003}'
                | '\u{FF01}'..='\u{FF0F}'
        )
}

/// White space for "Ignore white-space characters" (spaces, tabs, line breaks; not page
/// or column breaks).
fn is_white_space(c: char) -> bool {
    c.is_whitespace() && c != CH_PAGE_BREAK
}

/// Non-overlapping matches of `query` (already parsed) in `text`.
pub(crate) fn search_text(text: &str, query: &str, opts: &FindOptions) -> Vec<Range<u32>> {
    if query.is_empty() {
        return Vec::new();
    }
    if opts.use_wildcards {
        return crate::wildcard::Pattern::parse(query)
            .map(|p| p.find_all(text))
            .unwrap_or_default();
    }
    let wordish = |c: Option<char>| c.is_some_and(|c| is_word_char(c) || c == '_');
    let accept = |s: usize, e: usize| {
        let before = wordish(text[..s].chars().next_back());
        let after = wordish(text[e..].chars().next());
        !((opts.whole_word && (before || after))
            || (opts.match_prefix && before)
            || (opts.match_suffix && after))
    };
    let skip = |c: char| {
        (opts.ignore_punctuation && is_punctuation(c))
            || (opts.ignore_white_space && is_white_space(c))
    };
    // The searched form of the text (case folded, skipped characters left out), with a
    // map from its bytes to the original characters.
    let fold = |s: &str, origin: Option<&mut Vec<usize>>| -> String {
        let mut out = String::with_capacity(s.len());
        let mut origin = origin;
        for (i, c) in s.char_indices() {
            if skip(c) {
                continue;
            }
            let before = out.len();
            if opts.match_case {
                out.push(c);
            } else {
                out.extend(c.to_lowercase());
            }
            if let Some(o) = origin.as_deref_mut() {
                o.extend(std::iter::repeat_n(i, out.len() - before));
            }
        }
        out
    };
    let mut out = Vec::new();
    let fq = fold(query, None);
    if fq.is_empty() {
        return out;
    }
    let mut origin: Vec<usize> = Vec::with_capacity(text.len());
    let folded = fold(text, Some(&mut origin));
    let mut from = 0usize;
    while let Some(rel) = folded[from..].find(&fq) {
        let fs = from + rel;
        let fe = fs + fq.len();
        let s = origin[fs];
        let last = origin[fe - 1];
        let e = last + text[last..].chars().next().map_or(0, char::len_utf8);
        // Only matches that start and end on original character edges.
        let starts_clean = fs == 0 || origin[fs - 1] != s;
        let ends_clean = fe == folded.len() || origin[fe] != last;
        if starts_clean && ends_clean && accept(s, e) {
            out.push(s as u32..e as u32);
        }
        from = fe.max(fs + 1);
        while from < folded.len() && !folded.is_char_boundary(from) {
            from += 1;
        }
    }
    out
}

/// Word's case adaptation: a lower-case query found as ALL CAPS or Capitalised gives
/// the replacement the same pattern.
fn adapt_case(found: &str, query: &str, with: &str, opts: &FindOptions) -> String {
    if opts.match_case
        || opts.use_wildcards
        || query.chars().any(char::is_uppercase)
        || !found.chars().any(char::is_alphabetic)
    {
        return with.to_owned();
    }
    let letters: Vec<char> = found.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() > 1 && letters.iter().all(|c| c.is_uppercase()) {
        return with.to_uppercase();
    }
    if letters.first().is_some_and(|c| c.is_uppercase()) {
        let mut c = with.chars();
        return match c.next() {
            Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            None => String::new(),
        };
    }
    with.to_owned()
}

/// Text of an XML text node (`&amp;` etc. and character references decoded); `None`
/// for markup we would not write back faithfully.
fn xml_unescape(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';')?;
        let ent = &rest[1..end];
        let c = match ent {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let n = if let Some(h) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                    u32::from_str_radix(h, 16).ok()?
                } else {
                    ent.strip_prefix('#')?.parse().ok()?
                };
                char::from_u32(n)?
            }
        };
        out.push(c);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

/// Replace All inside the text boxes of one verbatim drawing (`w:txbxContent`, which
/// the editor keeps as XML): matches within one `w:t` are replaced, as Word's Replace
/// All covers text boxes. Hidden runs are skipped unless `show_hidden`; deleted text is
/// `w:delText` and never matched. Returns the new XML and the number of replacements,
/// counting a text box once (the `mc:Fallback` copy is kept in step but not counted).
fn replace_in_text_boxes(
    xml: &str,
    q: &str,
    query: &str,
    with: &str,
    opts: &FindOptions,
    show_hidden: bool,
) -> Option<(String, usize)> {
    if !xml.contains("txbxContent") || !xml.contains("<w:t") {
        return None;
    }
    // Byte ranges of text-box content and of fallback copies.
    let regions = |open: &str, close: &str| -> Vec<Range<usize>> {
        let mut out = Vec::new();
        let mut from = 0;
        while let Some(i) = xml[from..].find(open) {
            let start = from + i;
            let Some(j) = xml[start..].find(close) else {
                break;
            };
            let end = start + j + close.len();
            out.push(start..end);
            from = end;
        }
        out
    };
    let boxes = regions("<w:txbxContent", "</w:txbxContent>");
    let fallbacks = regions("<mc:Fallback", "</mc:Fallback>");
    // Moved-from text (`w:moveFrom`, not `w:moveFromRangeStart/End`) is `w:t` like any
    // other, but the final view does not show it, so Replace All leaves it alone, as it
    // does in the main text.
    let moved_from: Vec<Range<usize>> = ["<w:moveFrom>", "<w:moveFrom "]
        .into_iter()
        .flat_map(|open| regions(open, "</w:moveFrom>"))
        .collect();
    let mut out = String::with_capacity(xml.len());
    let mut copied = 0usize;
    let mut count = 0usize;
    let mut from = 0usize;
    while let Some(i) = xml[from..].find("<w:t") {
        let tag_start = from + i;
        let after = &xml[tag_start + 4..];
        // `<w:t>` or `<w:t ...>`, not `<w:tab/>`, `<w:tbl>`, `<w:txbxContent>`...
        if !(after.starts_with('>') || after.starts_with(' ')) {
            from = tag_start + 4;
            continue;
        }
        let Some(gt) = xml[tag_start..].find('>') else {
            break;
        };
        let text_start = tag_start + gt + 1;
        if xml[tag_start..text_start].ends_with("/>") {
            from = text_start;
            continue;
        }
        let Some(close) = xml[text_start..].find("</w:t>") else {
            break;
        };
        let text_end = text_start + close;
        from = text_end + 6;
        if !boxes.iter().any(|r| r.contains(&tag_start))
            || moved_from.iter().any(|r| r.contains(&tag_start))
        {
            continue;
        }
        // The run's own properties: hidden text is not searched.
        let run_start = xml[..tag_start]
            .rfind("<w:r>")
            .max(xml[..tag_start].rfind("<w:r "));
        if !show_hidden && run_start.is_some_and(|r| xml[r..tag_start].contains("<w:vanish")) {
            continue;
        }
        let Some(text) = xml_unescape(&xml[text_start..text_end]) else {
            continue;
        };
        let hits = search_text(&text, q, opts);
        if hits.is_empty() {
            continue;
        }
        let groups = if opts.use_wildcards {
            crate::wildcard::Pattern::parse(q)
                .map(|pat| pat.find_with_groups(&text))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut new_text = String::with_capacity(text.len());
        let mut last = 0usize;
        let mut done = 0usize;
        for r in &hits {
            let (a, b) = (r.start as usize, r.end as usize);
            let found = &text[a..b];
            let expanded = if opts.use_wildcards {
                let g = groups
                    .iter()
                    .find(|(gr, _)| gr == r)
                    .map(|(_, g)| g.clone())
                    .unwrap_or_default();
                crate::wildcard::expand_replacement(&parse_replacement(with, found), &text, &g)
            } else {
                parse_replacement(with, found)
            };
            let replacement = adapt_case(found, query, &expanded, opts);
            let replacement = crate::edit::sanitize_inserted(&replacement);
            // Only text a `w:t` can hold (a paragraph or line break would need new runs).
            if replacement
                .chars()
                .any(|c| c.is_control() || c == aw_model::CH_OBJECT)
            {
                continue;
            }
            new_text.push_str(&text[last..a]);
            new_text.push_str(&replacement);
            last = b;
            done += 1;
        }
        if done == 0 {
            continue;
        }
        new_text.push_str(&text[last..]);
        let mut tag = xml[tag_start..text_start].to_owned();
        if !tag.contains("xml:space")
            && (new_text.starts_with(char::is_whitespace)
                || new_text.ends_with(char::is_whitespace))
        {
            tag = "<w:t xml:space=\"preserve\">".to_owned();
        }
        out.push_str(&xml[copied..tag_start]);
        out.push_str(&tag);
        out.push_str(&xml_escape(&new_text));
        copied = text_end;
        if !fallbacks.iter().any(|r| r.contains(&tag_start)) {
            count += done;
        }
    }
    if copied == 0 {
        return None;
    }
    out.push_str(&xml[copied..]);
    Some((out, count))
}

/// Move `pos` the way the text around it moved when `hit` was replaced by text ending at
/// `end` (in a later paragraph of the same container when the replacement holds
/// paragraph marks): a position after the match follows it into the paragraph the
/// replacement ends in, one inside the match goes to its end, and later paragraphs of
/// the container (and everything in them) move down by the paragraphs added.
fn follow_replacement(pos: &mut DocPos, hit: &FindHit, end: &DocPos) {
    if pos.story != hit.story || end.story != hit.story {
        return;
    }
    let depth = hit.path.0.len().saturating_sub(1);
    let same_container = end.path.0.len() == hit.path.0.len()
        && end.path.0[..depth] == hit.path.0[..depth]
        && end.path.0.get(depth) >= hit.path.0.get(depth);
    if pos.path == hit.path {
        if pos.offset >= hit.range.end {
            let moved = i64::from(pos.offset) + i64::from(end.offset) - i64::from(hit.range.end);
            pos.offset = u32::try_from(moved.max(0)).unwrap_or(0);
            if same_container {
                pos.path = end.path.clone();
            }
        } else if pos.offset > hit.range.start {
            if end.path == hit.path {
                pos.offset = pos.offset.min(end.offset);
            } else if same_container {
                pos.path = end.path.clone();
                pos.offset = end.offset;
            }
        }
        return;
    }
    if !same_container || depth >= pos.path.0.len() || pos.path.0[..depth] != hit.path.0[..depth] {
        return;
    }
    let added = end.path.0[depth].saturating_sub(hit.path.0[depth]);
    if added > 0 && pos.path.0[depth] > hit.path.0[depth] {
        pos.path.0[depth] = pos.path.0[depth].saturating_add(added);
    }
}

impl Editor {
    /// Stories searched, in order.
    fn search_stories(&self, opts: &FindOptions) -> Vec<StoryId> {
        let mut out = vec![StoryId::Body];
        if opts.all_stories {
            out.extend(
                (0..self.doc.headers_footers.len())
                    .map(|i| StoryId::HeaderFooter(aw_model::HfId(i as u32))),
            );
            out.extend(
                self.doc
                    .footnotes
                    .iter()
                    .filter(|n| n.special.is_none())
                    .map(|n| StoryId::Footnote(n.id)),
            );
            out.extend(
                self.doc
                    .endnotes
                    .iter()
                    .filter(|n| n.special.is_none())
                    .map(|n| StoryId::Endnote(n.id)),
            );
        } else if self.sel.focus.story != StoryId::Body {
            out = vec![self.sel.focus.story];
        }
        out
    }

    pub(crate) fn find_all_impl(&self, query: &str, opts: &FindOptions) -> Vec<FindHit> {
        let Some(q) = parse_query(query) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for story in self.search_stories(opts) {
            let Some(st) = self.doc.story(story) else {
                continue;
            };
            for path in st.paragraph_paths() {
                let Some(p) = st.paragraph(&path) else {
                    continue;
                };
                let hits = search_text(&p.text, &q, opts);
                if hits.is_empty() {
                    continue;
                }
                // Like Word in its usual view: text that is not shown (tracked deletions
                // and moved-from text, hidden text unless hidden text is displayed) is
                // neither found nor replaced.
                let skipped = self.hidden_ranges(story, &path);
                for range in hits {
                    if skipped
                        .iter()
                        .any(|h| h.start < range.end && range.start < h.end)
                    {
                        continue;
                    }
                    out.push(FindHit {
                        story,
                        path: path.clone(),
                        range,
                    });
                }
            }
        }
        out
    }

    fn select_hit(&mut self, hit: &FindHit) {
        if hit.story != self.sel.focus.story {
            self.enter_story_impl(hit.story);
        }
        self.caret_moved();
        self.st.goal_x = None;
        self.sel = Selection {
            anchor: DocPos::new(hit.story, hit.path.clone(), hit.range.start),
            focus: DocPos::new(hit.story, hit.path.clone(), hit.range.end),
            affinity: Default::default(),
            cells: None,
        };
        self.st.find_sel = Some(self.sel.clone());
    }

    pub(crate) fn find_next_impl(
        &mut self,
        query: &str,
        opts: &FindOptions,
        backwards: bool,
    ) -> Option<FindHit> {
        self.sanitize_selection();
        let hits = self.find_all_impl(query, opts);
        if hits.is_empty() {
            return None;
        }
        let (s, e) = self.range();
        let key = |story: StoryId, path: &BlockPath, off: u32| (story, path.clone(), off);
        let hit = if backwards {
            let limit = key(s.story, &s.path, s.offset);
            hits.iter()
                .rev()
                .find(|h| key(h.story, &h.path, h.range.end) <= limit)
                .or_else(|| hits.last())
                .cloned()
        } else {
            let limit = key(e.story, &e.path, e.offset);
            hits.iter()
                .find(|h| key(h.story, &h.path, h.range.start) >= limit)
                .or_else(|| hits.first())
                .cloned()
        }?;
        self.select_hit(&hit);
        Some(hit)
    }

    /// Does the selection exactly cover a match of `query`?
    fn selection_matches(&self, query: &str, opts: &FindOptions) -> Option<FindHit> {
        if self.sel.is_caret() || self.sel.cells.is_some() {
            return None;
        }
        let (s, e) = self.range();
        if s.path != e.path {
            return None;
        }
        let q = parse_query(query)?;
        let p = self.para_at(&s)?;
        search_text(&p.text, &q, opts)
            .into_iter()
            .find(|r| r.start == s.offset && r.end == e.offset)
            .map(|range| FindHit {
                story: s.story,
                path: s.path.clone(),
                range,
            })
    }

    /// Replace one hit's text (no record). Returns the end of the replacement.
    ///
    /// A U+FFFD of the match that the replacement copies (`^&`, a wildcard group, in
    /// whatever order) stays that very character, with the bytes of a text file it
    /// stands for: they go where the character goes, never to another U+FFFD.
    fn replace_hit(
        &mut self,
        hit: &FindHit,
        query: &str,
        with: &str,
        opts: &FindOptions,
    ) -> DocPos {
        let start = DocPos::new(hit.story, hit.path.clone(), hit.range.start);
        let found = self
            .para_at(&start)
            .and_then(|p| p.text.get(hit.range.start as usize..hit.range.end as usize))
            .unwrap_or("")
            .to_owned();
        let pieces = parse_replacement_pieces(with, &found, hit.range.start);
        let pieces = if opts.use_wildcards {
            // Groups (\1..\9) of this match, found again where it is.
            let groups = self
                .para_at(&start)
                .and_then(|p| {
                    let pat = crate::wildcard::Pattern::parse(&parse_query(query)?)?;
                    pat.find_with_groups(&p.text)
                        .into_iter()
                        .find(|(r, _)| *r == hit.range)
                        .map(|(_, g)| (p.text.clone(), g))
                })
                .unwrap_or_default();
            expand_group_pieces(pieces, &groups.0, &groups.1)
        } else {
            pieces
        };
        // What each U+FFFD of the replacement stands for, in order: the bytes of the
        // character it was copied from, none for a typed one.
        let raw_at: std::collections::HashMap<u32, std::sync::Arc<aw_model::RawBytes>> = self
            .para_at(&start)
            .map(|p| {
                p.raw_chars()
                    .filter(|(o, _)| hit.range.contains(o))
                    .map(|(o, r)| (o, r.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let mut expanded = String::new();
        let mut marks: Vec<Option<std::sync::Arc<aw_model::RawBytes>>> = Vec::new();
        for p in &pieces {
            // A copied piece is the paragraph's own text: its characters stay (also the
            // C1 controls a text file's bytes can be), but for objects, which text can't
            // copy (they become U+FFFD).
            let text = if p.from.is_some() {
                crate::edit::sanitize_document_text(&p.text)
            } else {
                crate::edit::sanitize_inserted(&p.text)
            };
            match p.from {
                Some(from) if text == p.text => {
                    for (o, _) in text.match_indices('\u{FFFD}') {
                        marks.push(raw_at.get(&(from + o as u32)).cloned());
                    }
                }
                _ => marks.extend(text.matches('\u{FFFD}').map(|_| None)),
            }
            expanded.push_str(&text);
        }
        let replacement = adapt_case(&found, query, &expanded, opts);
        if replacement.matches('\u{FFFD}').count() != marks.len() {
            marks.clear();
        }
        let attrs = {
            let p = self.para_at(&start);
            p.and_then(|p| {
                p.span_index_at(hit.range.start)
                    .and_then(|i| p.spans.get(i))
            })
            .map(crate::ops::SpanAttrs::of)
            .unwrap_or_else(|| self.typing_attrs(&start))
        };
        if !replacement.contains('\n') {
            // One-line replacement: bookmarks and fields around the match keep around
            // the new text.
            let end = match self.para_mut(hit.story, &hit.path) {
                Some(p) => {
                    let end = crate::ops::replace_text(
                        p,
                        hit.range.start,
                        hit.range.end,
                        &replacement,
                        &attrs,
                    );
                    let set: Vec<(u32, std::sync::Arc<aw_model::RawBytes>)> = replacement
                        .match_indices('\u{FFFD}')
                        .zip(&marks)
                        .filter_map(|((o, _), r)| {
                            r.clone().map(|r| (hit.range.start + o as u32, r))
                        })
                        .collect();
                    p.set_raws(set);
                    end
                }
                None => hit.range.start,
            };
            return start.with_offset(end);
        }
        if let Some(p) = self.para_mut(hit.story, &hit.path) {
            crate::ops::delete_text(p, hit.range.start, hit.range.end);
        }
        let from = self.clamp_pos(&start);
        let end = self.insert_plain(&start, &replacement, &attrs);
        self.mark_inserted(&from, &end, &marks, None);
        end
    }

    pub(crate) fn replace_next_impl(
        &mut self,
        query: &str,
        with: &str,
        opts: &FindOptions,
    ) -> Option<FindHit> {
        self.sanitize_selection();
        if let Some(hit) = self.selection_matches(query, opts) {
            let (q, w, o) = (query.to_owned(), with.to_owned(), opts.clone());
            self.command("Replace", |ed| {
                let end = ed.replace_hit(&hit, &q, &w, &o);
                ed.sel = Selection::caret(end);
            });
        }
        self.find_next_impl(query, opts, false)
    }

    /// Replace All's edits inside text boxes: (story, paragraph, object index, number
    /// of replacements, new XML) for each drawing whose text box text matches.
    #[allow(clippy::type_complexity)]
    fn text_box_replacements(
        &self,
        query: &str,
        with: &str,
        opts: &FindOptions,
    ) -> Vec<(StoryId, BlockPath, usize, usize, String)> {
        let Some(q) = parse_query(query) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for story in self.search_stories(opts) {
            let Some(st) = self.doc.story(story) else {
                continue;
            };
            for path in st.paragraph_paths() {
                let Some(p) = st.paragraph(&path) else {
                    continue;
                };
                for (k, o) in p.objects.iter().enumerate() {
                    if let aw_model::InlineObject::Opaque { xml, .. } = o
                        && let Some((new, n)) = replace_in_text_boxes(
                            &xml.xml,
                            &q,
                            query,
                            with,
                            opts,
                            self.options.show_hidden_text,
                        )
                    {
                        out.push((story, path.clone(), k, n, new));
                    }
                }
            }
        }
        out
    }

    pub(crate) fn replace_all_impl(
        &mut self,
        query: &str,
        with: &str,
        opts: &FindOptions,
    ) -> crate::ReplaceAllReport {
        self.sanitize_selection();
        // A selection limits Replace All when the user made it: not one Find Next made,
        // and not one that is itself a match (the selected word Find what was filled
        // with, which the user means to replace everywhere).
        let user_selection = self.st.find_sel.as_ref() != Some(&self.sel)
            && self.selection_matches(query, opts).is_none();
        // Selected table cells limit it too (to the text in those cells).
        let limited = !self.sel.is_caret() && user_selection;
        // The same Replace All again right after a limited one: the rest of the document
        // (Word asks "Do you want to search the remainder of the document?").
        let rest = self.st.replace_rest.take();
        let remainder = limited
            && rest.as_ref().is_some_and(|r| {
                r.sel == self.sel
                    && r.query == query
                    && r.with == with
                    && r.opts == *opts
                    && r.revision == self.st.revision
            });
        let in_selection = limited && !remainder;
        // Word's Replace All goes through the whole document: the main text, then the
        // headers, footers, footnotes and endnotes (unless a selection limits it).
        let mut all = opts.clone();
        all.all_stories = true;
        let mut hits = self.find_all_impl(query, &all);
        // Text boxes (kept as verbatim drawing XML), which a selection never covers.
        let mut boxes = self.text_box_replacements(query, with, &all);
        let mut remaining = 0;
        if limited {
            let (s, e) = self.range();
            // (story, table, (row, cell) of each selected cell)
            let cells = self.sel.cells.as_ref().map(|c| {
                let set: std::collections::HashSet<(usize, usize)> = self
                    .doc
                    .story(c.story)
                    .map(|st| crate::caret::cells_in_range(st, c))
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                (c.story, c.table.0.clone(), set)
            });
            let inside = |h: &FindHit| match &cells {
                Some((story, table, set)) => {
                    let p = &h.path.0;
                    h.story == *story
                        && p.len() > table.len() + 2
                        && p.starts_with(table)
                        && set.contains(&(p[table.len()] as usize, p[table.len() + 1] as usize))
                }
                None => {
                    h.story == s.story
                        && (h.path.clone(), h.range.start) >= (s.path.clone(), s.offset)
                        && (h.path.clone(), h.range.end) <= (e.path.clone(), e.offset)
                }
            };
            if remainder {
                hits.retain(|h| !inside(h));
            } else {
                let before = hits.len();
                hits.retain(inside);
                remaining = before - hits.len() + boxes.iter().map(|b| b.3).sum::<usize>();
                boxes.clear();
            }
        }
        let n = hits.len() + boxes.iter().map(|b| b.3).sum::<usize>();
        let report = crate::ReplaceAllReport {
            replaced: n,
            in_selection,
            remaining,
            remainder,
        };
        if n > 0 {
            self.replace_all_edit(query, with, opts, hits, boxes);
        }
        if in_selection && remaining > 0 {
            self.st.replace_rest = Some(crate::core::ReplaceRest {
                sel: self.sel.clone(),
                query: query.to_owned(),
                with: with.to_owned(),
                opts: opts.clone(),
                revision: self.st.revision,
            });
        }
        report
    }

    /// Replace All's one undo step: `boxes` and `hits` (in document order) replaced.
    #[allow(clippy::type_complexity)]
    fn replace_all_edit(
        &mut self,
        query: &str,
        with: &str,
        opts: &FindOptions,
        hits: Vec<FindHit>,
        boxes: Vec<(StoryId, BlockPath, usize, usize, String)>,
    ) {
        let (q, w, o) = (query.to_owned(), with.to_owned(), opts.clone());
        let mut sel = self.sel.clone();
        self.command("Replace All", |ed| {
            for (story, path, k, _, xml) in &boxes {
                if let Some(p) = ed.para_mut(*story, path)
                    && let Some(aw_model::InlineObject::Opaque { xml: op, .. }) =
                        p.objects.get_mut(*k)
                {
                    op.xml = xml.clone();
                }
            }
            for hit in hits.iter().rev() {
                let end = ed.replace_hit(hit, &q, &w, &o);
                // The selection follows the edits: a selected match covers its
                // replacement afterwards (Word), and later text keeps its place, also
                // when the replacement added paragraphs (^p) before it.
                for pos in [&mut sel.anchor, &mut sel.focus] {
                    follow_replacement(pos, hit, &end);
                }
            }
            ed.sel = sel;
            ed.sel = ed.clamped_sel();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(match_case: bool, whole_word: bool) -> FindOptions {
        FindOptions {
            match_case,
            whole_word,
            ..FindOptions::default()
        }
    }

    #[test]
    fn prefix_suffix_punctuation_and_white_space() {
        let t = "concat cat scatter cats";
        let o = |f: &dyn Fn(&mut FindOptions)| {
            let mut o = FindOptions::default();
            f(&mut o);
            o
        };
        let hits = |q: &str, o: &FindOptions, t: &str| -> Vec<String> {
            search_text(t, q, o)
                .into_iter()
                .map(|r| t[r.start as usize..r.end as usize].to_owned())
                .collect()
        };
        assert_eq!(search_text(t, "cat", &opts(false, false)).len(), 4);
        // Match prefix: "cat" and the start of "cats".
        assert_eq!(
            search_text(t, "cat", &o(&|o| o.match_prefix = true)),
            vec![7..10, 19..22]
        );
        // Match suffix: "concat" and "cat".
        assert_eq!(
            search_text(t, "cat", &o(&|o| o.match_suffix = true)),
            vec![3..6, 7..10]
        );
        let both = o(&|o| {
            o.match_prefix = true;
            o.match_suffix = true;
        });
        assert_eq!(search_text(t, "cat", &both), vec![7..10]);
        // Ignore punctuation: in the text and in the query; the hit keeps inner marks.
        let p = o(&|o| o.ignore_punctuation = true);
        assert_eq!(hits("cats dogs", &p, "My cats, dogs."), ["cats, dogs"]);
        assert_eq!(hits("dont", &p, "I don't know"), ["don't"]);
        assert_eq!(hits("cats, dogs!", &p, "cats dogs"), ["cats dogs"]);
        assert!(hits("cats dogs", &FindOptions::default(), "cats, dogs").is_empty());
        // Ignore white space.
        let w = o(&|o| o.ignore_white_space = true);
        assert_eq!(hits("icecream", &w, "an ice  cream cone"), ["ice  cream"]);
        assert_eq!(hits("ice cream", &w, "icecream"), ["icecream"]);
        assert_eq!(hits("a b", &w, "a\tb"), ["a\tb"]);
        // Wildcards.
        let wc = o(&|o| o.use_wildcards = true);
        assert_eq!(hits("<c?t>", &wc, t), ["cat"]);
        assert_eq!(
            hits("(c", &wc, t),
            Vec::<String>::new(),
            "an invalid pattern"
        );
    }

    #[test]
    fn case_folding_and_words() {
        let t = "The cat Concatenates CAT.";
        assert_eq!(
            search_text(t, "cat", &opts(false, false)),
            vec![4..7, 11..14, 21..24]
        );
        assert_eq!(
            search_text(t, "cat", &opts(true, false)),
            vec![4..7, 11..14]
        );
        assert_eq!(
            search_text(t, "cat", &opts(false, true)),
            vec![4..7, 21..24]
        );
        assert!(search_text(t, "", &opts(false, false)).is_empty());
        assert_eq!(
            search_text("aaaa", "aa", &opts(false, false)),
            vec![0..2, 2..4]
        );
        // Non-ASCII folding keeps byte offsets of the original text.
        assert_eq!(
            search_text("ÄBC äbc", "äbc", &opts(false, false)),
            vec![0..4, 5..9]
        );
        assert_eq!(
            search_text("İx", "i", &opts(false, false)),
            Vec::<Range<u32>>::new()
        );
    }

    #[test]
    fn special_codes() {
        assert_eq!(parse_query("a^tb"), Some("a\tb".into()));
        assert_eq!(parse_query("^p"), None);
        assert_eq!(parse_query("^^x"), Some("^x".into()));
        assert_eq!(parse_replacement("[^&]^p", "hit"), "[hit]\n");
    }

    #[test]
    fn case_adaptation() {
        let o = opts(false, false);
        assert_eq!(adapt_case("CAT", "cat", "dog", &o), "DOG");
        assert_eq!(adapt_case("Cat", "cat", "dog", &o), "Dog");
        assert_eq!(adapt_case("cat", "cat", "dog", &o), "dog");
        assert_eq!(adapt_case("CAT", "Cat", "dog", &o), "dog");
    }
}
