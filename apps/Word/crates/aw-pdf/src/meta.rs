//! Document information / XMP metadata.

use aw_model::Document;
use krilla::metadata::Metadata;

use crate::{PdfDateTime, PdfOptions};

/// `/Creator` (xmp:CreatorTool): the application that made the document.
pub(crate) const CREATOR: &str = "Axentra Word";
/// `/Producer`: the program that wrote the PDF.
pub(crate) const PRODUCER: &str = concat!(
    "Axentra Word ",
    env!("CARGO_PKG_VERSION"),
    " (krilla 0.8.2)"
);
/// Metadata strings are cut to this many chars (PDF/A limits strings to 32767 bytes).
const MAX_FIELD_CHARS: usize = 4096;

/// The resolved metadata of one export (kept separately for tests).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Info {
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Vec<String>,
    pub language: Option<String>,
    pub date: Option<PdfDateTime>,
}

impl Info {
    pub(crate) fn new(doc: &Document, opts: &PdfOptions) -> Self {
        let core = &doc.core;
        let field = |explicit: &Option<String>, property: &Option<String>| {
            explicit
                .as_ref()
                .or(property.as_ref().filter(|_| !opts.omit_document_properties))
                .map(|s| clean_text(s, MAX_FIELD_CHARS))
                .filter(|s| !s.is_empty())
        };
        let keywords = field(&opts.keywords, &core.keywords)
            .map(|k| {
                k.split([',', ';'])
                    .map(str::trim)
                    .filter(|k| !k.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let language = opts
            .language
            .as_deref()
            .or(doc.styles.default_run.lang.as_deref())
            .and_then(language_tag);
        // PDF/A requires a date; otherwise only an explicit one is written.
        let date = opts.creation_date.or_else(|| {
            opts.pdfa.then(|| {
                [&core.modified, &core.created]
                    .into_iter()
                    .flatten()
                    .find_map(|d| PdfDateTime::parse_w3cdtf(d))
                    .unwrap_or_else(PdfDateTime::now_utc)
            })
        });
        Self {
            title: field(&opts.title, &core.title),
            author: field(&opts.author, &core.creator),
            subject: field(&opts.subject, &core.subject),
            keywords,
            language,
            date,
        }
    }

    pub(crate) fn metadata(&self) -> Metadata {
        let mut m = Metadata::new()
            .creator(CREATOR.into())
            .producer(PRODUCER.into());
        if let Some(title) = &self.title {
            m = m.title(title.clone());
        }
        if let Some(author) = &self.author {
            m = m.authors(vec![author.clone()]);
        }
        if let Some(subject) = &self.subject {
            m = m.description(subject.clone());
        }
        if !self.keywords.is_empty() {
            m = m.keywords(self.keywords.clone());
        }
        if let Some(language) = &self.language {
            m = m.language(language.clone());
        }
        if let Some(date) = self.date {
            m = m.creation_date(date.to_krilla());
        }
        m
    }
}

/// One-line text for metadata, bookmarks and alt text: control characters and Word's
/// special characters become spaces (soft hyphens and object characters are removed),
/// whitespace runs collapse, the ends are trimmed and the result is cut to `max` chars.
pub(crate) fn clean_text(s: &str, max: usize) -> String {
    let mut out = String::with_capacity(s.len().min(max * 4));
    let mut pending_space = false;
    let mut count = 0;
    for ch in s.chars() {
        let ch = match ch {
            '\u{AD}' | '\u{FFFC}' | '\u{200B}' | '\u{FEFF}' | '\u{FFFE}' | '\u{FFFF}' => continue,
            c if c.is_control() || c.is_whitespace() => ' ',
            c if ('\u{E000}'..='\u{F8FF}').contains(&c) => continue,
            c => c,
        };
        if ch == ' ' {
            pending_space = !out.is_empty();
            continue;
        }
        if count >= max {
            break;
        }
        if pending_space {
            if count + 1 >= max {
                break;
            }
            out.push(' ');
            count += 1;
            pending_space = false;
        }
        out.push(ch);
        count += 1;
    }
    out
}

/// A plausible BCP 47 tag ("en-US", "zh-Hant-TW"); `None` for anything else, including
/// Word's "no language" value `x-none`.
fn language_tag(s: &str) -> Option<String> {
    let s = s.trim();
    let valid = !s.is_empty()
        && !s.eq_ignore_ascii_case("x-none")
        && s.len() <= 35
        && s.split('-').all(|part| {
            (1..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
        })
        && s.split('-')
            .next()
            .is_some_and(|p| p.bytes().all(|b| b.is_ascii_alphabetic()));
    valid.then(|| s.to_owned())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use aw_model::CoreProps;

    fn doc_with_core(core: CoreProps) -> Document {
        let mut doc = aw_model::testing::doc_with_paragraphs(&["x"]);
        doc.core = Arc::new(core);
        doc
    }

    fn core() -> CoreProps {
        CoreProps {
            title: Some("Quarterly\treport".into()),
            creator: Some("Avery".into()),
            subject: Some("Finance".into()),
            keywords: Some("alpha; beta ,, gamma".into()),
            created: Some("2026-01-02T03:04:05Z".into()),
            modified: Some("2026-10-20T10:00:00Z".into()),
            ..CoreProps::default()
        }
    }

    #[test]
    fn document_properties_fill_unset_fields() {
        let doc = doc_with_core(core());
        let info = Info::new(&doc, &PdfOptions::default());
        assert_eq!(info.title.as_deref(), Some("Quarterly report"));
        assert_eq!(info.author.as_deref(), Some("Avery"));
        assert_eq!(info.subject.as_deref(), Some("Finance"));
        assert_eq!(info.keywords, vec!["alpha", "beta", "gamma"]);
        assert_eq!(info.date, None, "no date outside PDF/A unless given");

        let opts = PdfOptions {
            title: Some("Override".into()),
            omit_document_properties: true,
            ..PdfOptions::default()
        };
        let info = Info::new(&doc, &opts);
        assert_eq!(info.title.as_deref(), Some("Override"));
        assert_eq!(info.author, None);
        assert!(info.keywords.is_empty());
    }

    #[test]
    fn pdfa_date_falls_back_to_document_dates() {
        let doc = doc_with_core(core());
        let opts = PdfOptions {
            pdfa: true,
            ..PdfOptions::default()
        };
        assert_eq!(
            Info::new(&doc, &opts).date,
            Some(PdfDateTime::new(2026, 10, 20).with_time(10, 0, 0))
        );
        let given = PdfDateTime::new(2025, 5, 6);
        let opts = PdfOptions {
            pdfa: true,
            creation_date: Some(given),
            ..PdfOptions::default()
        };
        assert_eq!(Info::new(&doc, &opts).date, Some(given));
        let doc = doc_with_core(CoreProps {
            modified: Some("garbage".into()),
            created: Some("2024-02-03".into()),
            ..CoreProps::default()
        });
        let opts = PdfOptions {
            pdfa: true,
            ..PdfOptions::default()
        };
        assert_eq!(
            Info::new(&doc, &opts).date,
            Some(PdfDateTime::new(2024, 2, 3))
        );
    }

    #[test]
    fn language_from_options_or_document() {
        let mut doc = doc_with_core(CoreProps::default());
        Arc::make_mut(&mut doc.styles).default_run.lang = Some("en-GB".into());
        assert_eq!(
            Info::new(&doc, &PdfOptions::default()).language.as_deref(),
            Some("en-GB")
        );
        let opts = PdfOptions {
            language: Some("de-DE".into()),
            ..PdfOptions::default()
        };
        assert_eq!(Info::new(&doc, &opts).language.as_deref(), Some("de-DE"));
        Arc::make_mut(&mut doc.styles).default_run.lang = Some("x y".into());
        assert_eq!(Info::new(&doc, &PdfOptions::default()).language, None);
        assert_eq!(language_tag("zh-Hant-TW").as_deref(), Some("zh-Hant-TW"));
        assert_eq!(language_tag("1en"), None);
        assert_eq!(language_tag("x-none"), None);
        assert_eq!(language_tag(" X-NONE "), None);
        assert_eq!(language_tag("en--US"), None);
    }

    #[test]
    fn clean_text_rules() {
        assert_eq!(clean_text("  a\u{B}b\u{C}c\u{AD}d  \n e ", 100), "a b cd e");
        assert_eq!(clean_text("\u{FFFC}Figure\u{F0B7} 1", 100), "Figure 1");
        assert_eq!(clean_text("abcdef", 3), "abc");
        assert_eq!(clean_text("ab cdef", 3), "ab");
        assert_eq!(clean_text("", 3), "");
        assert_eq!(clean_text("é€😀", 2), "é€");
    }
}
