//! Paragraph helpers: normalize, check, props_for_insert, object_index_at, plain_text.

use std::sync::Arc;

use aw_model::testing::{bold, italic, para, para_with_runs};
use aw_model::*;

fn image_object() -> InlineObject {
    InlineObject::Image(InlineImage {
        image: ImageId(0),
        cx: 914_400,
        cy: 914_400,
        name: "Picture 1".into(),
        descr: None,
        original: None,
    })
}

fn field_object() -> InlineObject {
    InlineObject::Field {
        kind: FieldKind::Page,
        instr: " PAGE ".into(),
        cached: "1".into(),
        simple: true,
    }
}

#[test]
fn normalize_merges_equal_neighbours_and_drops_empty_spans() {
    let mut p = para_with_runs(&[("ab", bold()), ("cd", italic())]);
    // Same formatting in different Arcs, plus an empty span.
    p.spans = vec![
        Span::new(1, bold()),
        Span::new(0, italic()),
        Span::new(1, bold()),
        Span::new(2, italic()),
    ];
    p.normalize();
    assert_eq!(p.spans.len(), 2);
    assert_eq!((p.spans[0].len, p.spans[1].len), (2, 2));
    assert_eq!(*p.spans[0].props, bold());
    p.check().unwrap();
}

#[test]
fn normalize_keeps_spans_with_different_links_or_revisions() {
    let mut p = para("abcd");
    let link = Arc::new(Hyperlink {
        url: Some("https://example.com".into()),
        ..Hyperlink::default()
    });
    p.spans = vec![
        Span::new(2, RunProps::default()),
        Span {
            link: Some(link.clone()),
            ..Span::new(2, RunProps::default())
        },
    ];
    p.normalize();
    assert_eq!(p.spans.len(), 2);
    let rev = Arc::new(Revision {
        kind: RevisionKind::Insert,
        id: Some(1),
        author: None,
        date: None,
        is_move: false,
    });
    p.spans[0].rev = Some(rev);
    p.spans[1].link = None;
    p.normalize();
    assert_eq!(p.spans.len(), 2);
    p.spans[0].rev = None;
    p.normalize();
    assert_eq!(p.spans.len(), 1);
    assert_eq!(p.spans[0].len, 4);
}

#[test]
fn with_text_and_plain_text() {
    let empty = Paragraph::with_text(ParaProps::default(), "", RunProps::default());
    assert!(empty.spans.is_empty() && empty.is_empty());
    empty.check().unwrap();
    let text = format!(
        "a{CH_TAB}b{CH_LINE_BREAK}c{CH_PAGE_BREAK}d{CH_COLUMN_BREAK}e{CH_NB_HYPHEN}f{CH_SOFT_HYPHEN}g"
    );
    let p = para(&text);
    assert_eq!(p.plain_text(), "a\tb\nc\nd\ne-fg");
    assert_eq!(p.len() as usize, text.len());
    p.check().unwrap();
}

#[test]
fn check_reports_broken_invariants() {
    let mut p = para("héllo");
    p.check().unwrap();
    p.spans[0].len -= 1;
    assert!(p.check().unwrap_err().contains("spans cover"));
    let mut p = para("héllo");
    p.spans = vec![
        Span::new(2, RunProps::default()),
        Span::new(4, RunProps::default()),
    ];
    assert!(p.check().unwrap_err().contains("char boundary"));
    let mut p = para(&format!("x{CH_OBJECT}"));
    assert!(p.check().unwrap_err().contains("object"));
    p.objects.push(image_object());
    p.check().unwrap();
    p.markers.push(Marker {
        offset: 99,
        kind: MarkerKind::BookmarkEnd { id: 0 },
    });
    assert!(p.check().unwrap_err().contains("marker"));
    p.markers[0].offset = 2;
    assert!(p.check().is_err(), "inside the 3-byte object character");
    p.markers[0].offset = 4;
    p.check().unwrap();
}

#[test]
fn props_for_insert_follows_the_character_before_the_caret() {
    let mut p = para_with_runs(&[("ab", bold()), ("cd", italic())]);
    assert_eq!(
        *p.props_for_insert(0),
        bold(),
        "offset 0 takes the first character"
    );
    assert_eq!(*p.props_for_insert(1), bold());
    assert_eq!(
        *p.props_for_insert(2),
        bold(),
        "at a boundary: the span before"
    );
    assert_eq!(*p.props_for_insert(3), italic());
    assert_eq!(*p.props_for_insert(4), italic(), "end of paragraph");
    assert_eq!(
        *p.props_for_insert(400),
        italic(),
        "out of range is clamped"
    );
    let empty = Paragraph {
        mark: Arc::new(bold()),
        ..Paragraph::default()
    };
    assert_eq!(
        *empty.props_for_insert(0),
        bold(),
        "empty paragraph: the mark"
    );
    p.mark = Arc::new(RunProps::default());
    assert_eq!(p.span_index_at(0), Some(0));
    assert_eq!(p.span_index_at(2), Some(1));
    assert_eq!(p.span_index_at(4), Some(1));
    assert_eq!(empty.span_index_at(0), None);
}

#[test]
fn object_index_at_counts_objects_before_the_offset() {
    let text = format!("a{CH_OBJECT}bc{CH_OBJECT}é{CH_OBJECT}");
    let mut p = para(&text);
    p.objects = vec![image_object(), field_object(), image_object()];
    p.check().unwrap();
    let offsets: Vec<u32> = text
        .char_indices()
        .filter(|(_, c)| *c == CH_OBJECT)
        .map(|(i, _)| i as u32)
        .collect();
    for (k, off) in offsets.iter().enumerate() {
        assert_eq!(p.object_index_at(*off), Some(k));
    }
    assert_eq!(p.object_index_at(0), None);
    assert_eq!(
        p.object_index_at(offsets[0] + 1),
        None,
        "not a char boundary"
    );
    assert_eq!(p.object_index_at(p.len()), None, "end of paragraph");
    assert_eq!(p.object_index_at(p.len() + 10), None, "out of range");
    assert!(matches!(
        p.objects[p.object_index_at(offsets[1]).unwrap()],
        InlineObject::Field { .. }
    ));
}

#[test]
fn spans_with_ranges() {
    let p = para_with_runs(&[("ab", bold()), ("", italic()), ("cde", italic())]);
    let ranges: Vec<_> = p.spans_with_ranges().map(|(r, _)| r).collect();
    assert_eq!(ranges, vec![0..2, 2..5]);
}

#[test]
fn raw_bytes_stay_on_their_one_character() {
    use aw_model::{RAW_CHAR, RawBytes, RawEncoding};
    let raw = |id: u64| {
        std::sync::Arc::new(RawBytes {
            id,
            bytes: vec![0xE9],
            encoding: RawEncoding::Utf8,
        })
    };
    let mut p = Paragraph::with_text(
        ParaProps::default(),
        "a\u{FFFD}\u{FFFD}b",
        RunProps::default(),
    );
    assert!(!p.set_raw(0, raw(1)), "not a U+FFFD");
    assert!(p.set_raw(1, raw(1)));
    assert!(p.set_raw(4, raw(1)));
    // Two neighbours with the same bytes are still two spans: never merged.
    assert_eq!(p.spans.len(), 4);
    assert_eq!(p.raw_chars().map(|(o, _)| o).collect::<Vec<_>>(), [1, 4]);
    assert!(p.check().is_ok());
    // A span holding bytes that is no longer one U+FFFD loses them on normalize, and
    // `check` says so before.
    p.spans[1].len += 3;
    p.spans[2].len -= 3;
    assert!(p.check().is_err());
    p.spans[2].raw = None;
    p.normalize();
    assert_eq!(p.raw_chars().count(), 0);
    assert!(p.check().is_ok());
    assert_eq!(RAW_CHAR.len(), 3);
    // Stripping what a text file left: line end and bytes.
    let mut q = Paragraph::with_text(ParaProps::default(), "\u{FFFD}", RunProps::default());
    q.set_raw(0, raw(2));
    q.line_end = Some(aw_model::TextLineEnd::CrLf);
    assert!(q.strip_text_file_identity());
    assert!(q.line_end.is_none() && q.raw_chars().count() == 0);
    assert!(!q.strip_text_file_identity());
}

#[test]
fn many_raw_characters_are_set_in_one_pass() {
    use aw_model::{RawBytes, RawEncoding};
    use std::sync::Arc;
    let raw = |id: u64| {
        Arc::new(RawBytes {
            id,
            bytes: vec![0xFF],
            encoding: RawEncoding::Utf8,
        })
    };
    // Mixed formatting, U+FFFDs at span starts, ends and inside, and one offset that is
    // not a U+FFFD.
    let mut p = para_with_runs(&[
        ("\u{FFFD}a\u{FFFD}", bold()),
        ("\u{FFFD}\u{FFFD}", italic()),
        ("b\u{FFFD}", bold()),
    ]);
    let at: Vec<u32> = p
        .text
        .match_indices('\u{FFFD}')
        .map(|(o, _)| o as u32)
        .collect();
    let mut want: Vec<(u32, Arc<RawBytes>)> = at
        .iter()
        .enumerate()
        .map(|(k, o)| (*o, raw(k as u64)))
        .collect();
    want.reverse();
    want.push((3, raw(99)));
    assert_eq!(p.set_raws(want), at.len());
    assert!(p.check().is_ok());
    let got: Vec<(u32, u64)> = p.raw_chars().map(|(o, r)| (o, r.id)).collect();
    assert_eq!(
        got,
        at.iter()
            .enumerate()
            .map(|(k, o)| (*o, k as u64))
            .collect::<Vec<_>>()
    );
    // The formatting of every character is what it was.
    assert!(p.spans_with_ranges().all(|(r, s)| {
        let bold_run = r.end <= 7 || r.start >= 13;
        (s.props.bold == Some(true)) == bold_run
    }));
    // The same result as one at a time.
    let mut q = para_with_runs(&[
        ("\u{FFFD}a\u{FFFD}", bold()),
        ("\u{FFFD}\u{FFFD}", italic()),
        ("b\u{FFFD}", bold()),
    ]);
    for (k, o) in at.iter().enumerate() {
        assert!(q.set_raw(*o, raw(k as u64)));
    }
    assert_eq!(p, q);
}

#[test]
fn setting_raw_characters_takes_linear_time() {
    use aw_model::{RawBytes, RawEncoding};
    use std::sync::Arc;
    // 40,000 U+FFFDs on one line (a file of undecodable bytes): quadratic work here was
    // a 12 s freeze when such a file was opened.
    let n = 40_000usize;
    let text: String = "\u{FFFD}".repeat(n);
    let mut p = Paragraph::with_text(ParaProps::default(), &text, RunProps::default());
    let raws: Vec<(u32, Arc<RawBytes>)> = (0..n)
        .map(|k| {
            (
                (k * 3) as u32,
                Arc::new(RawBytes {
                    id: k as u64,
                    bytes: vec![0xFF],
                    encoding: RawEncoding::Utf8,
                }),
            )
        })
        .collect();
    let t = std::time::Instant::now();
    assert_eq!(p.set_raws(raws), n);
    assert!(
        t.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        t.elapsed()
    );
    assert_eq!(p.spans.len(), n);
    assert!(p.check().is_ok());
}

#[test]
fn only_undecodable_bytes_can_stand_behind_a_replacement_character() {
    use aw_model::RawEncoding::*;
    for ok in [
        &b"\xE9"[..],
        b"\xFF",
        b"\x80",
        b"\xE2\x82",
        b"\xF0\x9F\x98",
        b"\xC0",
    ] {
        assert!(Utf8.is_undecodable(ok), "{ok:?}");
    }
    for bad in [
        &b""[..],
        b"A",
        b"\n",
        b"\xC3\xA9",
        b"\x98\x80",
        b"\xE9A",
        b"\xF0\x9F\x98\x80",
        b"\xFF\xFF\xFF\xFF",
    ] {
        assert!(!Utf8.is_undecodable(bad), "{bad:?}");
    }
    assert!(Utf16Le.is_undecodable(&[0x00, 0xD8]));
    assert!(Utf16Be.is_undecodable(&[0xDC, 0x00]));
    assert!(!Utf16Le.is_undecodable(&[0x41, 0x00]));
    assert!(!Utf16Le.is_undecodable(&[0x00]));
    assert!(!Utf16Le.is_undecodable(&[0x3D, 0xD8, 0x00, 0xDE]));
    assert!(Utf32Le.is_undecodable(&[0x00, 0x00, 0x11, 0x00]));
    assert!(Utf32Be.is_undecodable(&[0x00, 0x00, 0xD8, 0x00]));
    assert!(!Utf32Le.is_undecodable(&[0x41, 0, 0, 0]));
    for e in [Utf8, Utf16Le, Utf16Be, Utf32Le, Utf32Be] {
        assert_eq!(aw_model::RawEncoding::from_key(e.key()), Some(e));
    }
}
