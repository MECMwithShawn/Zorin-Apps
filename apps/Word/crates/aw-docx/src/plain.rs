//! Plain-text import.

use aw_model::template::{Paper, new_blank_document};
use aw_model::*;

/// What a character of a plain-text line becomes in the model: tabs, vertical tab (line
/// break) and form feed (page break) keep their meaning; other controls are dropped
/// and U+FFFC (the object placeholder) becomes U+FFFD.
fn kept_char(c: char) -> Option<char> {
    match c {
        '\t' | CH_LINE_BREAK | CH_PAGE_BREAK => Some(c),
        CH_OBJECT => Some('\u{FFFD}'),
        c if (c as u32) < 0x20 || c == '\u{7F}' => None,
        c => Some(c),
    }
}

fn clean_line(line: &str) -> String {
    line.chars().filter_map(kept_char).collect()
}

/// The characters of `text` that [`import_plain_text`] drops or replaces (NUL and other
/// control characters, U+FFFC), in order; line ends are not among them.
pub(crate) fn unkept_chars(text: &str) -> Vec<char> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    text.chars()
        .filter(|&c| c != '\n' && c != '\r' && kept_char(c) != Some(c))
        .collect()
}

/// Split text into lines (`\n`, `\r\n` or `\r`), dropping one trailing empty line and
/// a byte-order mark at the start.
pub(crate) fn lines(text: &str) -> Vec<String> {
    lines_exact(text.strip_prefix('\u{FEFF}').unwrap_or(text))
}

/// [`lines`], keeping a U+FEFF at the start (text whose byte-order mark was already
/// taken off: a U+FEFF there is a character of the file).
pub(crate) fn lines_exact(text: &str) -> Vec<String> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out: Vec<String> = normalized.split('\n').map(clean_line).collect();
    if out.len() > 1 && out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    out
}

/// Build a document from plain text on the blank template: one Normal paragraph per
/// line, tabs kept.
pub(crate) fn import_plain_text(text: &str) -> Document {
    import_lines(lines(text))
}

/// [`import_plain_text`] of text whose byte-order mark was already taken off.
pub(crate) fn import_plain_text_exact(text: &str) -> Document {
    import_lines(lines_exact(text))
}

fn import_lines(lines: Vec<String>) -> Document {
    let mut doc = new_blank_document(Paper::from_locale());
    let blocks: Vec<Block> = lines
        .iter()
        .map(|l| {
            Block::Paragraph(Paragraph::with_text(
                ParaProps::default(),
                l,
                RunProps::default(),
            ))
        })
        .collect();
    doc.body = Story::from_blocks(blocks);
    doc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_lines() {
        assert_eq!(lines("a\r\nb\rc\n"), vec!["a", "b", "c"]);
        assert_eq!(lines(""), vec![""]);
        assert_eq!(lines("\n"), vec![""]);
        assert_eq!(lines("x\n\n"), vec!["x", ""]);
        assert_eq!(lines("\u{FEFF}t\tab\u{1}\u{FFFC}"), vec!["t\tab\u{FFFD}"]);
        // Text whose byte-order mark is already off keeps a U+FEFF at its start.
        assert_eq!(lines_exact("\u{FEFF}x\n"), vec!["\u{FEFF}x"]);
        assert_eq!(
            import_plain_text_exact("\u{FEFF}x\ny").plain_text(),
            "\u{FEFF}x\ny\n"
        );
        assert_eq!(lines("page\u{C}break"), vec!["page\u{C}break"]);
    }

    #[test]
    fn unkept_characters_are_reported() {
        assert_eq!(
            unkept_chars(
                "\u{FEFF}nul\0here\r\nesc\u{1b} \u{e} \u{FFFC}\t\u{b}\u{c}\u{AD}\u{2011}\u{7f}"
            ),
            vec!['\0', '\u{1b}', '\u{e}', '\u{FFFC}', '\u{7f}']
        );
        assert!(unkept_chars("plain\ttext\r\nonly\n").is_empty());
    }
}
