//! Read-only queries: the ribbon's view of the selection, and word counts.

use std::collections::{HashMap, HashSet};

use aw_layout::LayoutDoc;
use aw_model::{
    BlockPath, CH_COLUMN_BREAK, CH_LINE_BREAK, CH_OBJECT, CH_PAGE_BREAK, CH_SOFT_HYPHEN, Highlight,
    InlineObject, Paragraph, ResolvedRun, StoryId, UnderlineStyle, VertAlign,
};

use crate::lists::kind_of;
use crate::{Counts, Editor, SelectionFormat};

/// `Some(v)` when every item equals `v`, else `None` (mixed or empty).
fn uniform<T: PartialEq + Clone>(mut it: impl Iterator<Item = T>) -> Option<T> {
    let first = it.next()?;
    for x in it {
        if x != first {
            return None;
        }
    }
    Some(first)
}

/// Characters that are not counted as characters (objects, breaks, soft hyphens).
fn is_uncounted(c: char) -> bool {
    matches!(
        c,
        CH_OBJECT | CH_LINE_BREAK | CH_PAGE_BREAK | CH_COLUMN_BREAK | CH_SOFT_HYPHEN
    )
}

/// Word-style counts of one piece of visible text.
#[derive(Default)]
struct TextCounts {
    words: usize,
    with_spaces: usize,
    no_spaces: usize,
}

/// Words are whitespace-delimited tokens (breaks and objects separate them too); a
/// token made only of dashes is not a word ([DESIGN], close to Word's count).
fn count_text(text: &str) -> TextCounts {
    let mut c = TextCounts::default();
    let mut in_token = false;
    let mut token_has_word = false;
    for ch in text.chars() {
        let sep = ch.is_whitespace() || is_uncounted(ch);
        if !is_uncounted(ch) {
            c.with_spaces += 1;
            if !ch.is_whitespace() {
                c.no_spaces += 1;
            }
        }
        if sep {
            if in_token && token_has_word {
                c.words += 1;
            }
            in_token = false;
            token_has_word = false;
        } else {
            in_token = true;
            if !matches!(ch, '\u{2013}' | '\u{2014}') {
                token_has_word = true;
            }
        }
    }
    if in_token && token_has_word {
        c.words += 1;
    }
    c
}

impl Editor {
    /// Visible text of `start..end` of a paragraph (hidden text and deleted revisions
    /// removed).
    fn visible_text(
        &self,
        story: StoryId,
        path: &aw_model::BlockPath,
        start: u32,
        end: u32,
    ) -> String {
        let Some(p) = self.doc.paragraph(story, path) else {
            return String::new();
        };
        let hidden = self.hidden_ranges(story, path);
        let mut out = String::new();
        // Hidden ranges are sorted: walk them alongside the characters.
        let mut h = 0usize;
        for (i, ch) in p.text.char_indices() {
            let i = i as u32;
            if i < start {
                continue;
            }
            if i >= end {
                break;
            }
            while h < hidden.len() && hidden[h].end <= i {
                h += 1;
            }
            if hidden.get(h).is_some_and(|r| r.start <= i) {
                continue;
            }
            out.push(ch);
        }
        out
    }

    /// Resolved formatting of the selected text (the caret's typing format when
    /// collapsed).
    fn selection_runs(&self) -> Vec<ResolvedRun> {
        let story = self.sel.focus.story;
        if self.sel.is_caret() {
            let ctx = self.ctx_at(story, &self.sel.focus.path);
            return vec![ctx.resolve(&self.doc, &self.caret_props())];
        }
        let mut out = Vec::new();
        // Only distinct (paragraph style, table style, run properties) need resolving:
        // the ribbon state is "all equal or mixed", so duplicates change nothing, and a
        // large selection repeats the same few formats many times.
        let mut seen: HashSet<(Option<String>, Option<String>, &aw_model::RunProps)> =
            HashSet::new();
        let st = self.story_of(story);
        for (path, s, e) in self.selected_ranges() {
            let ctx = self.ctx_at(story, &path);
            let Some(p) = st.paragraph(&path) else {
                continue;
            };
            for (r, span) in p.spans_with_ranges() {
                if r.end > s
                    && r.start < e
                    && seen.insert((
                        ctx.para_style.clone(),
                        ctx.table_style.clone(),
                        &*span.props,
                    ))
                {
                    out.push(ctx.resolve(&self.doc, &span.props));
                }
            }
        }
        if out.is_empty() {
            let ctx = self.ctx_at(story, &self.sel.focus.path);
            if let Some(p) = self.para_at(&self.sel.focus) {
                out.push(ctx.resolve(&self.doc, &p.mark));
            }
        }
        out
    }

    pub(crate) fn selection_format_impl(&self) -> SelectionFormat {
        let story = self.sel.focus.story;
        let runs = self.selection_runs();
        let mut f = SelectionFormat {
            font: uniform(runs.iter().map(|r| r.font_ascii.clone())),
            size: uniform(runs.iter().map(|r| r.size_pt())),
            bold: uniform(runs.iter().map(|r| r.bold)),
            italic: uniform(runs.iter().map(|r| r.italic)),
            underline: uniform(runs.iter().map(|r| r.underline != UnderlineStyle::None)),
            strike: uniform(runs.iter().map(|r| r.strike)),
            subscript: uniform(runs.iter().map(|r| r.vert_align == VertAlign::Subscript)),
            superscript: uniform(runs.iter().map(|r| r.vert_align == VertAlign::Superscript)),
            color: uniform(runs.iter().map(|r| r.color)).flatten(),
            highlight: uniform(runs.iter().map(|r| r.highlight.unwrap_or(Highlight::None))),
            double_underline: uniform(runs.iter().map(|r| r.underline == UnderlineStyle::Double)),
            double_strike: uniform(runs.iter().map(|r| r.dstrike)),
            small_caps: uniform(runs.iter().map(|r| r.small_caps)),
            all_caps: uniform(runs.iter().map(|r| r.caps)),
            hidden: uniform(runs.iter().map(|r| r.hidden)),
            painter_armed: self.st.painter.is_some(),
            ..SelectionFormat::default()
        };
        let paras = self.selected_paragraphs();
        let st = self.story_of(story);
        let resolved: Vec<_> = paras
            .iter()
            .filter_map(|path| {
                let p = st.paragraph(path)?;
                let ts = self.table_style_at(story, path);
                Some((path.clone(), self.doc.resolve_para(&p.props, ts.as_deref())))
            })
            .collect();
        f.style_id = uniform(resolved.iter().map(|(_, r)| r.style.clone()));
        f.style_name = f
            .style_id
            .as_deref()
            .map(|id| self.doc.paragraph_style_name(id));
        f.jc = uniform(resolved.iter().map(|(_, r)| r.jc));
        f.line_spacing = uniform(resolved.iter().map(|(_, r)| (r.line, r.line_rule)));
        f.list = uniform(resolved.iter().map(|(path, _)| {
            self.list_numbering(story, path)
                .and_then(|n| kind_of(&self.doc.numbering, n))
        }))
        .flatten();
        f.in_table = self.sel.focus.path.table_path().is_some() || self.sel.cells.is_some();
        f.in_header_footer = matches!(story, StoryId::HeaderFooter(_));
        f.has_link = if self.sel.is_caret() {
            self.link_range_at(&self.sel.focus).is_some()
        } else {
            self.selected_ranges().iter().any(|(path, s, e)| {
                st.paragraph(path).is_some_and(|p| {
                    p.spans_with_ranges()
                        .any(|(r, sp)| sp.link.is_some() && r.end > *s && r.start < *e)
                })
            })
        };
        let (s, e) = self.range();
        f.image_selected = s.path == e.path
            && e.offset == s.offset + CH_OBJECT.len_utf8() as u32
            && self.para_at(&s).is_some_and(|p| {
                p.object_index_at(s.offset)
                    .and_then(|i| p.objects.get(i))
                    .is_some_and(|o| {
                        matches!(
                            o,
                            InlineObject::Image(_)
                                | InlineObject::Opaque {
                                    fallback_image: Some(_),
                                    ..
                                }
                        )
                    })
            });
        f
    }

    pub(crate) fn counts_impl(&self, layout: Option<&LayoutDoc>, selection_only: bool) -> Counts {
        let mut counts = Counts::default();
        let only_sel = selection_only && !self.sel.is_caret();
        let add = |text: &str, counts: &mut Counts| {
            let c = count_text(text);
            counts.words += c.words;
            counts.chars_with_spaces += c.with_spaces;
            counts.chars_no_spaces += c.no_spaces;
            if c.no_spaces > 0 {
                counts.paragraphs += 1;
            }
        };
        let mut body_ranges = Vec::new();
        if only_sel {
            let story = self.sel.focus.story;
            for (path, s, e) in self.selected_ranges() {
                let t = self.visible_text(story, &path, s, e);
                add(&t, &mut counts);
                body_ranges.push((story, path, s, e));
            }
        } else {
            let mut stories = vec![StoryId::Body];
            stories.extend(
                self.doc
                    .footnotes
                    .iter()
                    .filter(|n| n.special.is_none())
                    .map(|n| StoryId::Footnote(n.id)),
            );
            stories.extend(
                self.doc
                    .endnotes
                    .iter()
                    .filter(|n| n.special.is_none())
                    .map(|n| StoryId::Endnote(n.id)),
            );
            for story in stories {
                let Some(st) = self.doc.story(story) else {
                    continue;
                };
                for path in st.paragraph_paths() {
                    let len = st.paragraph(&path).map_or(0, Paragraph::len);
                    let t = self.visible_text(story, &path, 0, len);
                    add(&t, &mut counts);
                }
            }
        }
        if let Some(layout) = layout {
            counts.pages = layout.pages.len();
            // Selected range per paragraph, looked up per line (not a scan per line).
            let ranges: HashMap<(StoryId, &BlockPath), (u32, u32)> = body_ranges
                .iter()
                .map(|(story, path, s, e)| ((*story, path), (*s, *e)))
                .collect();
            counts.lines = layout
                .pages
                .iter()
                .flat_map(|p| p.lines.iter())
                .filter(|l| {
                    if only_sel {
                        ranges
                            .get(&(l.story, &l.path))
                            .is_some_and(|&(s, e)| l.end > s && l.start < e.max(s + 1))
                    } else {
                        l.story == StoryId::Body
                    }
                })
                .count();
        }
        counts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counting_rules() {
        let c = count_text("Hello, world. One\ttwo");
        assert_eq!(c.words, 4);
        assert_eq!(c.with_spaces, 21);
        assert_eq!(c.no_spaces, 18);
        assert_eq!(count_text("a \u{2014} b").words, 2);
        assert_eq!(count_text("word\u{2014}word").words, 1);
        assert_eq!(count_text("x\u{FFFC}y").words, 2);
        assert_eq!(count_text("x\u{FFFC}y").with_spaces, 2);
        assert_eq!(count_text("   ").words, 0);
        assert_eq!(count_text("a - b").words, 3);
    }

    #[test]
    fn uniform_values() {
        assert_eq!(uniform([1, 1, 1].into_iter()), Some(1));
        assert_eq!(uniform([1, 2].into_iter()), None);
        assert_eq!(uniform(std::iter::empty::<i32>()), None);
    }
}
