//! Size limits for untrusted packages (audit 2026-11-28): a small .docx must not be
//! able to unpack to gigabytes or build an unbounded XML tree, while large but ordinary
//! documents still open.

mod common;

use std::io::{Cursor, Write};

use aw_docx::DocxError;
use common::*;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const MIB: usize = 1024 * 1024;
const MESSAGE: &str = "This document is too large or damaged to open safely";

/// Bytes that don't compress (xorshift64*).
fn noise(n: usize, mut seed: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(n + 8);
    while out.len() < n {
        seed ^= seed >> 12;
        seed ^= seed << 25;
        seed ^= seed >> 27;
        out.extend_from_slice(&seed.wrapping_mul(0x2545_F491_4F6C_DD1D).to_le_bytes());
    }
    out.truncate(n);
    out
}

/// A zip of `entries`; the names `stored` picks are stored rather than deflated.
fn zip_with(entries: &[(String, Vec<u8>)], stored: impl Fn(&str) -> bool) -> Vec<u8> {
    let mut w = ZipWriter::new(Cursor::new(Vec::new()));
    for (n, b) in entries {
        let method = if stored(n) {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        };
        let opts = SimpleFileOptions::default()
            .compression_method(method)
            .large_file(b.len() >= u32::MAX as usize);
        w.start_file(n.as_str(), opts).expect("start");
        w.write_all(b).expect("write");
    }
    w.finish().expect("finish").into_inner()
}

fn too_large(r: Result<(aw_model::Document, aw_docx::ReadReport), DocxError>) -> String {
    match r {
        Err(e @ DocxError::TooLarge(_)) => {
            let text = e.to_string();
            assert!(text.starts_with(MESSAGE), "{text}");
            text
        }
        Err(e) => panic!("expected a size error, got: {e}"),
        Ok(_) => panic!("expected a size error, but the document opened"),
    }
}

/// The sample document plus `copies` parts named word/header1NN.xml, each holding
/// `part` deflated at the best level (compressed once, then copied raw).
fn with_copies(part: &str, copies: usize) -> Vec<u8> {
    let mut once = ZipWriter::new(Cursor::new(Vec::new()));
    let best = SimpleFileOptions::default().compression_level(Some(9));
    once.start_file("p.xml", best).unwrap();
    once.write_all(part.as_bytes()).unwrap();
    let mut src = ZipArchive::new(Cursor::new(once.finish().unwrap().into_inner())).unwrap();
    let mut w = ZipWriter::new(Cursor::new(Vec::new()));
    for (n, b) in unzip(&fixture("minimal-sample.docx")) {
        w.start_file(n.as_str(), SimpleFileOptions::default())
            .unwrap();
        w.write_all(&b).unwrap();
    }
    for i in 0..copies {
        let name = format!("word/header{}.xml", 100 + i);
        w.raw_copy_file_rename(src.by_index(0).unwrap(), name)
            .unwrap();
    }
    w.finish().unwrap().into_inner()
}

#[test]
fn small_parts_cannot_add_up_to_a_memory_bomb() {
    // The audit's case: dozens of 8 MiB parts of `<a/>` (each under the old ratio
    // threshold) compress to well under 1 MB but unpack to hundreds of MB.
    let part = format!("<x >{}</x>", "<a/>".repeat(8 * MIB / 4 - 2));
    assert_eq!(part.len(), 8 * MIB);
    let bytes = with_copies(&part, 40);
    assert!(bytes.len() < 1024 * 1024, "{}", bytes.len());
    let text = too_large(aw_docx::read_docx(&bytes));
    assert!(text.contains("times its packed size"), "{text}");

    // Parts that compress less well (about 140:1, within the ratio limit) still can't
    // add up past the total: 40 x 8 MiB from under 3 MB.
    let block: String = noise(8000, 11)
        .iter()
        .map(|b| (b'a' + b % 26) as char)
        .collect();
    let part = format!("<x>{}</x>", block.repeat(8 * MIB / 8000));
    let bytes = with_copies(&part, 40);
    assert!(bytes.len() < 3 * 1024 * 1024, "{}", bytes.len());
    let text = too_large(aw_docx::read_docx(&bytes));
    assert!(text.contains("in total"), "{text}");
}

#[test]
fn an_xml_part_may_unpack_to_64_mb_and_media_to_more() {
    let entries = unzip(&fixture("minimal-sample.docx"));
    // Stored, so the compression ratio is 1 and only the part size counts.
    let big = noise(64 * MIB + 1, 7);
    let mut xml = entries.clone();
    xml.push(("customXml/item9.xml".to_owned(), big.clone()));
    let text = too_large(aw_docx::read_docx(&zip_with(&xml, |n| {
        n.starts_with("customXml/")
    })));
    assert!(text.contains("customXml/item9.xml"), "{text}");

    let mut media = entries;
    media.push(("word/media/photo9.png".to_owned(), big));
    let bytes = zip_with(&media, |n| n.ends_with(".png"));
    aw_docx::read_docx(&bytes).expect("a 64 MB picture is within the media limit");
}

#[test]
fn an_xml_part_cannot_build_an_unbounded_tree() {
    // 20 MB of attributes, stored: within every zip limit, but more nodes than one part
    // may build. Refused while parsing, before the tree is complete.
    let entries = unzip(&fixture("minimal-sample.docx"));
    let xml = entry_text(&entries, "word/document.xml");
    let attrs = " a=\"\"".repeat(5_000_001);
    let mut e = entries.clone();
    set_entry(
        &mut e,
        "word/document.xml",
        xml.replacen("<w:body>", &format!("<w:body><w:p{attrs}/>"), 1)
            .into_bytes(),
    );
    let text = too_large(aw_docx::read_docx(&zip_with(&e, |n| {
        n == "word/document.xml"
    })));
    assert!(
        text.contains("elements, attributes and text runs"),
        "{text}"
    );
}

#[test]
fn large_ordinary_documents_still_open() {
    // Over 8 MB of varied text in 60,000 paragraphs (well past the 1 MB ratio
    // allowance), three 2 MB custom XML parts and 20 MB of pictures.
    let words = [
        "quarterly",
        "report",
        "the",
        "and",
        "pipeline",
        "customer",
        "of",
        "review",
        "budget",
        "a",
        "migration",
        "to",
        "server",
        "endpoint",
        "in",
        "policy",
    ];
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = || {
        seed ^= seed >> 12;
        seed ^= seed << 25;
        seed ^= seed >> 27;
        seed.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };
    let mut body = String::new();
    let mut plain = String::new();
    for i in 0..60_000u64 {
        body.push_str("<w:p><w:r><w:t xml:space=\"preserve\">");
        body.push_str(&format!("{i} "));
        for _ in 0..(8 + next() % 16) {
            let w = words[(next() % words.len() as u64) as usize];
            body.push_str(w);
            body.push(' ');
            plain.push_str(w);
            plain.push(' ');
        }
        body.push_str("</w:t></w:r></w:p>");
    }
    assert!(body.len() > 8 * MIB, "{}", body.len());
    assert!(plain.len() > 2 * MIB, "{}", plain.len());
    let mut entries = unzip(&fixture("minimal-sample.docx"));
    let xml = entry_text(&entries, "word/document.xml");
    set_entry(
        &mut entries,
        "word/document.xml",
        xml.replacen("<w:body>", &format!("<w:body>{body}"), 1)
            .into_bytes(),
    );
    for i in 0..3 {
        entries.push((
            format!("customXml/item{}.xml", 20 + i),
            format!("<data>{}</data>", &plain[..2 * MIB]).into_bytes(),
        ));
    }
    for i in 0..4 {
        entries.push((format!("word/media/photo{i}.jpeg"), noise(5 * MIB, i + 1)));
    }
    let bytes = zip_with(&entries, |n| n.ends_with(".jpeg"));
    let (doc, _) = aw_docx::read_docx(&bytes).expect("a large ordinary document opens");
    let paragraphs = all_paragraphs(&doc);
    assert!(paragraphs.len() >= 60_000, "{}", paragraphs.len());
}
