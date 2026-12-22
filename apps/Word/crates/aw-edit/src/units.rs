//! Text units: grapheme clusters, Word's word units and sentences
//! (research/editing-behaviours.md §1, §2.2, §3.3).
//!
//! Everything works on one paragraph's text and byte offsets. Offsets passed in may be
//! anything (malformed positions exist); results are always on grapheme boundaries and
//! within `0..=text.len()`.

use std::ops::Range;

use aw_model::{CH_COLUMN_BREAK, CH_LINE_BREAK, CH_PAGE_BREAK, CH_TAB};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

/// The largest char boundary `<= offset` (clamped to the text).
pub(crate) fn floor_char(text: &str, offset: usize) -> usize {
    let mut o = offset.min(text.len());
    while o > 0 && !text.is_char_boundary(o) {
        o -= 1;
    }
    o
}

/// True when `offset` is a grapheme cluster boundary of `text`.
pub(crate) fn is_grapheme_boundary(text: &str, offset: usize) -> bool {
    if offset == 0 || offset == text.len() {
        return true;
    }
    if offset > text.len() || !text.is_char_boundary(offset) {
        return false;
    }
    let mut c = GraphemeCursor::new(offset, text.len(), true);
    c.is_boundary(text, 0).unwrap_or(true)
}

/// The grapheme boundary at or before `offset`.
pub(crate) fn floor_grapheme(text: &str, offset: usize) -> usize {
    let o = floor_char(text, offset);
    if is_grapheme_boundary(text, o) {
        o
    } else {
        prev_grapheme(text, o)
    }
}

/// The next grapheme boundary after `offset` (`text.len()` at the end).
pub(crate) fn next_grapheme(text: &str, offset: usize) -> usize {
    let o = floor_char(text, offset);
    if o >= text.len() {
        return text.len();
    }
    let mut c = GraphemeCursor::new(o, text.len(), true);
    match c.next_boundary(text, 0) {
        Ok(Some(n)) if n > o => n,
        _ => text.len(),
    }
}

/// The previous grapheme boundary before `offset` (0 at the start).
pub(crate) fn prev_grapheme(text: &str, offset: usize) -> usize {
    let o = floor_char(text, offset);
    if o == 0 {
        return 0;
    }
    let mut c = GraphemeCursor::new(o, text.len(), true);
    match c.prev_boundary(text, 0) {
        Ok(Some(p)) if p < o => p,
        _ => 0,
    }
}

/// Class of a UAX#29 word-boundary segment (§2.2 step 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SegClass {
    Word,
    Space,
    Tab,
    Punct,
}

/// Whitespace that joins the preceding word unit: spaces including NBSP, but not tabs,
/// line/page/column breaks or other controls.
pub(crate) fn is_space_char(c: char) -> bool {
    c.is_whitespace()
        && !matches!(
            c,
            CH_TAB
                | CH_LINE_BREAK
                | CH_PAGE_BREAK
                | '\n'
                | '\r'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        )
}

/// A character that makes a segment a word (letters, digits, marks inside words).
pub(crate) fn is_word_char(c: char) -> bool {
    c.is_alphanumeric()
}

fn classify(seg: &str) -> SegClass {
    if seg.chars().any(is_word_char) {
        SegClass::Word
    } else if !seg.is_empty() && seg.chars().all(is_space_char) {
        SegClass::Space
    } else if !seg.is_empty() && seg.chars().all(|c| c == CH_TAB) {
        SegClass::Tab
    } else {
        SegClass::Punct
    }
}

/// Word's word units for a paragraph: UAX#29 segments, each followed by its trailing
/// spaces; punctuation, tabs, breaks and objects are units of their own; a leading space
/// run at the paragraph start is a unit (§2.2). The units cover `text` exactly.
pub(crate) fn word_units(text: &str) -> Vec<Range<usize>> {
    let mut units: Vec<Range<usize>> = Vec::new();
    for (i, seg) in text.split_word_bound_indices() {
        let r = i..i + seg.len();
        match classify(seg) {
            SegClass::Space => match units.last_mut() {
                Some(last) => last.end = r.end,
                None => units.push(r),
            },
            SegClass::Tab if seg.chars().count() > 1 => {
                // One unit per tab character.
                let mut start = r.start;
                for c in seg.chars() {
                    units.push(start..start + c.len_utf8());
                    start += c.len_utf8();
                }
            }
            _ => units.push(r),
        }
    }
    units
}

/// The word segment (UAX#29, without trailing spaces) containing the character that
/// starts at `offset`, if that segment is a word.
fn word_segment_at(text: &str, offset: usize) -> Option<Range<usize>> {
    text.split_word_bound_indices()
        .map(|(i, s)| (i..i + s.len(), s))
        .find(|(r, _)| r.start <= offset && offset < r.end)
        .filter(|(_, s)| classify(s) == SegClass::Word)
        .map(|(r, _)| r)
}

/// The word (without trailing spaces) when the caret at `offset` is strictly inside it:
/// word characters on both sides (§4.2). `None` at word edges, in spaces, or when empty.
pub(crate) fn word_around_caret(text: &str, offset: usize) -> Option<Range<usize>> {
    let o = floor_grapheme(text, offset);
    if o == 0 || o >= text.len() {
        return None;
    }
    let before = text[..o].chars().next_back()?;
    let after = text[o..].chars().next()?;
    if !is_word_char(before) || !is_word_char(after) {
        return None;
    }
    let seg = word_segment_at(text, prev_grapheme(text, o))?;
    (seg.start < o && o < seg.end).then_some(seg)
}

/// The word unit containing the character at `offset` (double-click). At the end of a
/// non-empty paragraph, the last unit. `None` for an empty paragraph.
pub(crate) fn unit_at(text: &str, offset: usize) -> Option<Range<usize>> {
    let units = word_units(text);
    let o = floor_grapheme(text, offset);
    units
        .iter()
        .find(|u| u.start <= o && o < u.end)
        .or_else(|| units.last())
        .cloned()
}

/// Ctrl+Right inside one paragraph: the next unit start after `offset`, or the paragraph
/// end when `offset` is in the last unit. `None` when already at the end.
pub(crate) fn next_unit_start(text: &str, offset: usize) -> Option<usize> {
    let o = floor_grapheme(text, offset);
    if o >= text.len() {
        return None;
    }
    let units = word_units(text);
    Some(
        units
            .iter()
            .map(|u| u.start)
            .find(|&s| s > o)
            .unwrap_or(text.len()),
    )
}

/// Ctrl+Left inside one paragraph: the start of the unit containing `offset` when inside
/// it, else the previous unit's start. `None` at the paragraph start.
pub(crate) fn prev_unit_start(text: &str, offset: usize) -> Option<usize> {
    let o = floor_grapheme(text, offset);
    if o == 0 {
        return None;
    }
    let units = word_units(text);
    units
        .iter()
        .map(|u| u.start)
        .rev()
        .find(|&s| s < o)
        .or(Some(0))
}

/// The start of the last unit of a paragraph (Ctrl+Left from the next paragraph).
pub(crate) fn last_unit_start(text: &str) -> usize {
    word_units(text).last().map_or(0, |u| u.start)
}

/// Characters that may follow a sentence terminator before the whitespace (§3.3).
fn is_closer(c: char) -> bool {
    matches!(
        c,
        '"' | '\'' | '\u{201D}' | '\u{2019}' | ')' | ']' | '}' | '\u{BB}'
    )
}

/// A sentence terminator.
pub(crate) fn is_terminator(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '\u{2026}')
}

/// Sentences of a paragraph (§3.3): from a sentence start to just after the terminator,
/// closing quotes/brackets and trailing whitespace. Word's naive rule: any `.`, `!` or `?`
/// followed by whitespace ends a sentence ("Dr." too). Covers `text` exactly.
pub(crate) fn sentence_ranges(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let (_, c) = chars[i];
        if is_terminator(c) {
            let mut j = i + 1;
            while j < chars.len() && (is_terminator(chars[j].1) || is_closer(chars[j].1)) {
                j += 1;
            }
            let ws_start = j;
            while j < chars.len() && (chars[j].1.is_whitespace()) {
                j += 1;
            }
            if j > ws_start || j == chars.len() {
                let end = chars.get(j).map_or(text.len(), |&(b, _)| b);
                if end > start {
                    out.push(start..end);
                }
                start = end;
                i = j;
                continue;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    if start < text.len() || out.is_empty() {
        out.push(start..text.len());
    }
    out
}

/// The sentence containing `offset` (at the end: the last sentence).
pub(crate) fn sentence_at(text: &str, offset: usize) -> Range<usize> {
    let o = floor_grapheme(text, offset);
    let ranges = sentence_ranges(text);
    ranges
        .iter()
        .find(|r| r.start <= o && o < r.end)
        .or_else(|| ranges.last())
        .cloned()
        .unwrap_or(0..0)
}

/// True when a sentence starts at `offset` (paragraph start, or after a terminator,
/// optional closers and whitespace), ignoring opening quotes/brackets at `offset`.
pub(crate) fn is_sentence_start(text: &str, offset: usize) -> bool {
    let before = &text[..floor_char(text, offset)];
    let trimmed = before.trim_end_matches(|c: char| {
        matches!(
            c,
            '"' | '\'' | '\u{201C}' | '\u{2018}' | '(' | '[' | '{' | '\u{AB}'
        )
    });
    if trimmed.trim().is_empty() {
        return true;
    }
    let without_ws = trimmed.trim_end_matches(char::is_whitespace);
    if without_ws.len() == trimmed.len() {
        // No whitespace between the previous text and this word.
        return false;
    }
    let core = without_ws.trim_end_matches(is_closer);
    core.chars().next_back().is_some_and(is_terminator)
}

/// Break characters that end a visual line (End stops before them).
pub(crate) fn is_break_char(c: char) -> bool {
    matches!(c, CH_LINE_BREAK | CH_PAGE_BREAK | CH_COLUMN_BREAK)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn starts(text: &str) -> Vec<usize> {
        word_units(text).iter().map(|u| u.start).collect()
    }

    #[test]
    fn grapheme_steps() {
        let t = "ae\u{301}b"; // a, e + combining acute, b
        assert_eq!(next_grapheme(t, 0), 1);
        assert_eq!(next_grapheme(t, 1), 4);
        assert_eq!(prev_grapheme(t, 4), 1);
        assert!(!is_grapheme_boundary(t, 2));
        assert_eq!(floor_grapheme(t, 2), 1);
        assert_eq!(floor_grapheme(t, 3), 1);
        assert_eq!(floor_grapheme(t, 99), t.len());
        assert_eq!(next_grapheme(t, 99), t.len());
        assert_eq!(prev_grapheme("", 5), 0);
        // Emoji with ZWJ is one cluster.
        let e = "x\u{1F468}\u{200D}\u{1F469}y";
        assert_eq!(next_grapheme(e, 1), e.len() - 1);
    }

    #[test]
    fn units_merge_trailing_spaces() {
        assert_eq!(starts("Hello, world."), vec![0, 5, 7, 12]);
        assert_eq!(starts("Hello  world"), vec![0, 7]);
        assert_eq!(starts("  lead"), vec![0, 2]);
        assert_eq!(starts("well-known"), vec![0, 4, 5]);
        assert_eq!(starts("don't stop"), vec![0, 6]);
        assert_eq!(starts("3.14 pi"), vec![0, 5]);
        assert_eq!(starts("a\t\tb"), vec![0, 1, 2, 3]);
        assert_eq!(starts("a\u{A0}b"), vec![0, 3]);
        assert!(word_units("").is_empty());
        let t = "x\u{FFFC}y";
        assert_eq!(starts(t), vec![0, 1, 4]);
    }

    #[test]
    fn unit_navigation() {
        let t = "Hello, world.";
        assert_eq!(next_unit_start(t, 0), Some(5));
        assert_eq!(next_unit_start(t, 5), Some(7));
        assert_eq!(next_unit_start(t, 7), Some(12));
        assert_eq!(next_unit_start(t, 12), Some(13));
        assert_eq!(next_unit_start(t, 13), None);
        assert_eq!(prev_unit_start("Hello world", 3), Some(0));
        assert_eq!(prev_unit_start("Hello world", 6), Some(0));
        assert_eq!(prev_unit_start("Hello world", 8), Some(6));
        assert_eq!(prev_unit_start("Hello world", 0), None);
        assert_eq!(last_unit_start("Hello world"), 6);
    }

    #[test]
    fn units_at_positions() {
        assert_eq!(unit_at("Hello world", 4), Some(0..6));
        assert_eq!(unit_at("Hello world", 5), Some(0..6));
        assert_eq!(unit_at("Hello world", 11), Some(6..11));
        assert_eq!(unit_at("", 0), None);
        assert_eq!(word_around_caret("plain", 3), Some(0..5));
        assert_eq!(word_around_caret("plain ", 5), None);
        assert_eq!(word_around_caret("plain ", 6), None);
        assert_eq!(word_around_caret("plain", 0), None);
        assert_eq!(word_around_caret("a b", 1), None);
        assert_eq!(word_around_caret("one two", 5), Some(4..7));
    }

    #[test]
    fn sentences() {
        let t = "One. Two three. Four";
        assert_eq!(sentence_ranges(t), vec![0..5, 5..16, 16..20]);
        assert_eq!(sentence_at(t, 10), 5..16);
        assert_eq!(sentence_at(t, 20), 16..20);
        assert_eq!(
            sentence_ranges("Hi! \"Yes.\" No"),
            vec![0..4, 4..11, 11..13]
        );
        assert_eq!(sentence_ranges("3.14 is pi"), vec![0..10]);
        assert_eq!(sentence_ranges(""), vec![0..0]);
        assert_eq!(sentence_ranges("End."), vec![0..4]);
    }

    #[test]
    fn sentence_starts() {
        assert!(is_sentence_start("hello", 0));
        assert!(is_sentence_start("  hello", 2));
        assert!(is_sentence_start("\"hello", 1));
        assert!(is_sentence_start("Done. next", 6));
        assert!(is_sentence_start("Done.\" next", 7));
        assert!(!is_sentence_start("one next", 4));
        assert!(!is_sentence_start("e.g.x", 4));
        assert!(is_sentence_start("Really? yes", 8));
    }
}
