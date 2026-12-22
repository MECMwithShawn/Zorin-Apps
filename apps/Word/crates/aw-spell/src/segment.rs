//! Splitting paragraph text into the pieces the checker looks at.
//!
//! Text is first cut into *chunks* at whitespace, control characters (tab, line, page and
//! column breaks) and the inline-object placeholder U+FFFC. A chunk that looks like an
//! Internet address, an e-mail address or a file path is skipped whole. Other chunks are
//! split into words with Unicode word boundaries (UAX #29), which keeps apostrophes between
//! letters inside the word ("don't", "O'Brien", "rock'n'roll") and leaves surrounding
//! quotes, brackets and punctuation outside it.

use std::ops::Range;

/// A run of non-separator text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Chunk<'a> {
    /// Byte offset of the chunk in the paragraph.
    pub start: usize,
    pub text: &'a str,
}

/// True for characters that end a chunk.
pub(crate) fn is_separator(c: char) -> bool {
    c.is_whitespace() || c.is_control() || c == '\u{FFFC}'
}

/// Iterator over the chunks of a paragraph.
pub(crate) fn chunks(text: &str) -> impl Iterator<Item = Chunk<'_>> {
    let mut pos = 0;
    std::iter::from_fn(move || {
        let rest = &text[pos..];
        let skip = rest.find(|c: char| !is_separator(c))?;
        let start = pos + skip;
        let len = text[start..]
            .find(is_separator)
            .unwrap_or(text.len() - start);
        pos = start + len;
        Some(Chunk {
            start,
            text: &text[start..start + len],
        })
    })
}

/// Opening quotes and brackets stripped from the front of a chunk before address detection.
fn is_leading_punctuation(c: char) -> bool {
    matches!(
        c,
        '"' | '\''
            | '`'
            | '('
            | '['
            | '{'
            | '<'
            | '\u{00AB}'
            | '\u{2039}'
            | '\u{2018}'
            | '\u{2019}'
            | '\u{201A}'
            | '\u{201C}'
            | '\u{201D}'
            | '\u{201E}'
    )
}

/// Closing quotes, brackets and sentence punctuation stripped from the end of a chunk.
fn is_trailing_punctuation(c: char) -> bool {
    matches!(
        c,
        '"' | '\''
            | '`'
            | ')'
            | ']'
            | '}'
            | '>'
            | '.'
            | ','
            | ';'
            | ':'
            | '!'
            | '?'
            | '\u{00BB}'
            | '\u{203A}'
            | '\u{2019}'
            | '\u{201D}'
            | '\u{2026}'
    )
}

/// The chunk without surrounding quotes, brackets and trailing sentence punctuation.
pub(crate) fn trim_punctuation(chunk: &str) -> &str {
    chunk
        .trim_start_matches(is_leading_punctuation)
        .trim_end_matches(is_trailing_punctuation)
}

/// File extensions that make a bare "name.ext" a file name rather than a typo.
const FILE_EXTENSIONS: &[&str] = &[
    "7z", "apk", "avi", "bak", "bash", "bib", "bin", "bmp", "bz2", "c", "cfg", "conf", "cpp",
    "crt", "css", "csv", "dart", "dat", "db", "deb", "desktop", "dll", "dmg", "doc", "docm",
    "docx", "dot", "dotx", "eml", "epub", "exe", "flac", "gif", "go", "gz", "h", "hpp", "htm",
    "html", "ico", "ics", "ini", "ipynb", "iso", "jar", "java", "jpeg", "jpg", "js", "json", "jsx",
    "key", "kt", "less", "lock", "log", "lua", "md", "mkv", "mov", "mp3", "mp4", "msg", "odp",
    "ods", "odt", "ogg", "otf", "pdf", "pem", "php", "pl", "png", "ppt", "pptx", "py", "rar", "rb",
    "rpm", "rs", "rtf", "scss", "sh", "so", "sql", "sqlite", "svg", "swift", "tar", "tex", "tgz",
    "tif", "tiff", "tmp", "toml", "ts", "tsv", "tsx", "ttf", "txt", "vcf", "vue", "war", "wav",
    "webp", "woff", "woff2", "xls", "xlsx", "xml", "xz", "yaml", "yml", "zip", "zsh",
];

/// Top-level domains that make a bare "name.tld" a host name.
const DOMAINS: &[&str] = &[
    "ai", "app", "au", "biz", "ca", "ch", "cn", "co", "com", "de", "dev", "edu", "es", "eu", "fr",
    "gov", "info", "io", "it", "jp", "me", "mil", "net", "nl", "org", "ru", "tv", "uk", "us",
];

/// True for Internet addresses, e-mail addresses and file paths (Word's "Ignore Internet and
/// file addresses"). `s` is a chunk after [`trim_punctuation`].
pub(crate) fn is_address(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let bytes = s.as_bytes();

    // scheme://… (http, https, ftp, file, ssh, …) and a few scheme-only forms.
    if let Some(idx) = s.find("://") {
        let scheme = &s[..idx];
        if scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        {
            return true;
        }
    }
    if starts_with_ignore_case(s, "www.")
        || starts_with_ignore_case(s, "mailto:")
        || starts_with_ignore_case(s, "file:")
        || starts_with_ignore_case(s, "urn:")
    {
        return true;
    }

    // name@host.tld
    if let Some((local, domain)) = s.rsplit_once('@')
        && !local.is_empty()
        && domain.len() >= 3
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
    {
        return true;
    }

    // Paths: /abs, ~/x, ./x, ../x, \\server\share, C:\x, C:/x, anything with a backslash.
    if (bytes[0] == b'/' && s.len() > 1)
        || s.starts_with("~/")
        || s.starts_with("./")
        || s.starts_with("../")
        || s.contains('\\')
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'/' || bytes[2] == b'\\'))
    {
        return true;
    }
    if s.contains('/') {
        // "src/main.rs", "usr/share/doc" — but not "and/or".
        if s.matches('/').count() >= 2 {
            return true;
        }
        if let Some(last) = s.rsplit('/').next()
            && has_known_suffix(last)
        {
            return true;
        }
        return false;
    }

    // Bare "README.md", "archive.tar.gz", "example.com".
    has_known_suffix(s)
}

/// True for "name.ext" where ext is a known file extension or top-level domain and the name
/// has at least two characters (so "e.g" and "i.e" stay abbreviations).
fn has_known_suffix(s: &str) -> bool {
    let Some((name, ext)) = s.rsplit_once('.') else {
        return false;
    };
    name.chars().count() >= 2
        && name
            .chars()
            .last()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
        && (FILE_EXTENSIONS.contains(&ext) || DOMAINS.contains(&ext))
}

fn starts_with_ignore_case(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// True for a UAX #29 segment that is a word (contains a letter or digit).
pub(crate) fn is_word(segment: &str) -> bool {
    segment.chars().any(char::is_alphanumeric)
}

/// True for the hyphens that join compound words.
pub(crate) fn is_hyphen(segment: &str) -> bool {
    matches!(segment, "-" | "\u{2010}" | "\u{2011}")
}

/// True for a segment that may continue the word before it once more is typed: an
/// apostrophe ("isn'" before "isn't") or a hyphen ("e-" before "e-mail").
pub(crate) fn is_joiner(segment: &str) -> bool {
    is_hyphen(segment) || matches!(segment, "'" | "\u{2019}")
}

/// Scripts written without spaces between words. Their UAX #29 segments are single
/// characters or arbitrary runs, so a Hunspell word list cannot judge them.
pub(crate) fn is_spaceless_script(c: char) -> bool {
    matches!(
        c as u32,
        0x0E00..=0x0EFF      // Thai, Lao
        | 0x1000..=0x109F    // Myanmar
        | 0x1780..=0x17FF    // Khmer
        | 0x19E0..=0x19FF    // Khmer symbols
        | 0x2E80..=0x2FDF    // CJK radicals
        | 0x3040..=0x30FF    // Hiragana, Katakana
        | 0x3100..=0x312F    // Bopomofo
        | 0x31A0..=0x31FF    // Bopomofo ext., Katakana ext.
        | 0x3400..=0x4DBF    // CJK ext. A
        | 0x4E00..=0x9FFF    // CJK unified ideographs
        | 0xF900..=0xFAFF    // CJK compatibility ideographs
        | 0xFF66..=0xFF9D    // Half-width Katakana
        | 0x20000..=0x3FFFF  // CJK ext. B and later
    )
}

/// True when the caret (a byte offset) is inside `range` or at either end of it.
pub(crate) fn touches(caret: Option<usize>, range: &Range<usize>) -> bool {
    caret.is_some_and(|c| range.start <= c && c <= range.end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk_texts(text: &str) -> Vec<(usize, &str)> {
        chunks(text).map(|c| (c.start, c.text)).collect()
    }

    #[test]
    fn chunking() {
        assert_eq!(chunk_texts(""), vec![]);
        assert_eq!(chunk_texts("   "), vec![]);
        assert_eq!(chunk_texts("one"), vec![(0, "one")]);
        assert_eq!(
            chunk_texts("  one two\tthree"),
            vec![(2, "one"), (6, "two"), (10, "three")]
        );
        assert_eq!(
            chunk_texts("a\u{B}b\u{C}c\u{E}d\u{FFFC}e"),
            vec![(0, "a"), (2, "b"), (4, "c"), (6, "d"), (10, "e")]
        );
        assert_eq!(chunk_texts("café über"), vec![(0, "café"), (6, "über")]);
        assert_eq!(chunk_texts("x\u{3000}y"), vec![(0, "x"), (4, "y")]);
    }

    #[test]
    fn trimming() {
        assert_eq!(trim_punctuation("(http://x.org/a)."), "http://x.org/a");
        assert_eq!(trim_punctuation("“www.example.com”,"), "www.example.com");
        assert_eq!(trim_punctuation("<me@example.org>"), "me@example.org");
        assert_eq!(trim_punctuation("./run.sh"), "./run.sh");
        assert_eq!(trim_punctuation("../up"), "../up");
        assert_eq!(trim_punctuation("\"\""), "");
    }

    #[test]
    fn addresses() {
        for yes in [
            "http://example.com",
            "https://example.com/path?q=1",
            "HTTP://EXAMPLE.COM",
            "ftp://files.example.org",
            "file:///home/u/x.docx",
            "git+ssh://host/repo",
            "www.example.com",
            "WWW.Example.com",
            "mailto:someone@example.com",
            "someone@example.com",
            "first.last+tag@sub.example.co.uk",
            "/usr/share/hunspell",
            "~/Documents",
            "./build.sh",
            "../README.md",
            "\\\\server\\share",
            "C:\\Users\\avery",
            "D:/data",
            "src/main.rs",
            "usr/share/doc",
            "README.md",
            "archive.tar.gz",
            "example.com",
            "Cargo.toml",
        ] {
            assert!(is_address(yes), "{yes} should be an address");
        }
        for no in [
            "", "hello", "and/or", "km/h", "e.g", "i.e", "U.S", "Ph.D", "end.Then", "end.then",
            "@handle", "user@", "/", "don't", "x.co",
        ] {
            assert!(!is_address(no), "{no} should not be an address");
        }
    }

    #[test]
    fn word_and_script_classes() {
        assert!(is_word("hello"));
        assert!(is_word("1999"));
        assert!(is_word("don't"));
        assert!(!is_word("-"));
        assert!(!is_word("'"));
        assert!(!is_word("😀"));
        assert!(!is_word(" "));
        assert!(is_hyphen("-"));
        assert!(is_hyphen("\u{2011}"));
        assert!(!is_hyphen("\u{2014}"));
        assert!(is_spaceless_script('漢'));
        assert!(is_spaceless_script('ひ'));
        assert!(is_spaceless_script('ไ'));
        assert!(!is_spaceless_script('a'));
        assert!(!is_spaceless_script('한'));
    }

    #[test]
    fn caret_touching() {
        let r = 4..7;
        assert!(!touches(None, &r));
        assert!(!touches(Some(3), &r));
        assert!(touches(Some(4), &r));
        assert!(touches(Some(5), &r));
        assert!(touches(Some(7), &r));
        assert!(!touches(Some(8), &r));
    }
}
