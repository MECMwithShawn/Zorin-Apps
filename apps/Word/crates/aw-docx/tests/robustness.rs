//! Malformed, hostile and unusual inputs return errors (or degrade gracefully);
//! they never panic.

mod common;

use std::io::{Cursor, Write};

use aw_docx::DocxError;
use common::*;

/// Deterministic pseudo-random numbers (xorshift64*).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn read_no_panic(bytes: &[u8]) -> Result<(), DocxError> {
    match std::panic::catch_unwind(|| aw_docx::read_docx(bytes)) {
        Ok(r) => {
            if let Ok((doc, _)) = &r {
                // Whatever we could read must also be writable.
                let out = std::panic::catch_unwind(|| aw_docx::write_docx(doc))
                    .expect("write_docx panicked");
                out.expect("a document that was read must be writable");
            }
            r.map(|_| ())
        }
        Err(_) => panic!("read_docx panicked"),
    }
}

#[test]
fn non_zip_inputs_are_not_docx() {
    for input in [
        &b""[..],
        b"hello world",
        b"PK",
        b"%PDF-1.7\n",
        &[0u8; 64][..],
    ] {
        assert!(
            matches!(aw_docx::read_docx(input), Err(DocxError::NotDocx(_))),
            "{input:?}"
        );
    }
}

#[test]
fn encrypted_packages_are_detected() {
    // An OLE compound file holding an EncryptedPackage stream (what Word writes for
    // password-protected documents).
    let mut cfb = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    cfb.resize(512, 0);
    for name in ["EncryptionInfo", "EncryptedPackage"] {
        for u in name.encode_utf16() {
            cfb.extend_from_slice(&u.to_le_bytes());
        }
        cfb.extend_from_slice(&[0, 0]);
    }
    assert!(matches!(
        aw_docx::read_docx(&cfb),
        Err(DocxError::Encrypted)
    ));
    // Just the signature also counts.
    assert!(matches!(
        aw_docx::read_docx(&[0xD0, 0xCF, 0x11, 0xE0, 0, 0, 0, 0]),
        Err(DocxError::Encrypted)
    ));
    // A legacy binary .doc is a compound file too, but not an encrypted one.
    let mut doc97 = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    for u in "WordDocument".encode_utf16() {
        doc97.extend_from_slice(&u.to_le_bytes());
    }
    assert!(matches!(
        aw_docx::read_docx(&doc97),
        Err(DocxError::NotDocx(_))
    ));
    let msg = DocxError::Encrypted.to_string();
    assert!(msg.contains("password-protected"));
}

#[test]
fn truncated_packages_never_panic() {
    let bytes = fixture("minimal-sample.docx");
    let mut errors = 0;
    for len in (0..bytes.len())
        .step_by(97)
        .chain([bytes.len() - 1, bytes.len() - 22])
    {
        if read_no_panic(&bytes[..len]).is_err() {
            errors += 1;
        }
    }
    assert!(errors > 0);
}

#[test]
fn corrupted_bytes_never_panic() {
    let bytes = fixture("minimal-sample.docx");
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for _ in 0..400 {
        let mut b = bytes.clone();
        for _ in 0..1 + rng.below(8) {
            let i = rng.below(b.len());
            b[i] = rng.next() as u8;
        }
        let _ = read_no_panic(&b);
    }
}

#[test]
fn damaged_xml_in_a_valid_zip_is_an_error() {
    let entries = unzip(&fixture("minimal-sample.docx"));
    let xml = entry_text(&entries, "word/document.xml");
    let mut rng = Rng(42);
    // Truncated document.xml at many points.
    let mut errs = 0;
    for cut in (40..xml.len()).step_by(211) {
        let mut e = entries.clone();
        set_entry(&mut e, "word/document.xml", xml.as_bytes()[..cut].to_vec());
        if read_no_panic(&rezip(&e)).is_err() {
            errs += 1;
        }
    }
    assert!(errs > 10, "truncated XML must be rejected");
    // Garbled characters (structure characters swapped in) never panic.
    for _ in 0..200 {
        let mut b = xml.clone().into_bytes();
        for _ in 0..1 + rng.below(6) {
            let i = rng.below(b.len());
            let pool = b"<>/&\"'=x \x00\xff";
            b[i] = pool[rng.below(pool.len())];
        }
        let mut e = entries.clone();
        set_entry(&mut e, "word/document.xml", b);
        let _ = read_no_panic(&rezip(&e));
    }
    // The same for styles and numbering, and for the relationships part.
    for part in [
        "word/styles.xml",
        "word/numbering.xml",
        "word/_rels/document.xml.rels",
        "[Content_Types].xml",
        "word/header1.xml",
    ] {
        let mut e = entries.clone();
        let t = entry_text(&e, part);
        set_entry(&mut e, part, t.as_bytes()[..t.len() / 2].to_vec());
        assert!(
            matches!(read_no_panic(&rezip(&e)), Err(DocxError::Xml(_))),
            "{part}"
        );
    }
    // Invalid UTF-8.
    let mut e = entries.clone();
    let mut b = xml.clone().into_bytes();
    b[200] = 0xC3;
    b[201] = 0x28;
    set_entry(&mut e, "word/document.xml", b);
    assert!(matches!(
        aw_docx::read_docx(&rezip(&e)),
        Err(DocxError::Xml(_))
    ));
}

#[test]
fn hostile_xml_is_rejected() {
    let entries = unzip(&fixture("minimal-sample.docx"));
    let xml = entry_text(&entries, "word/document.xml");
    // Entity expansion through a DTD.
    let billion = xml.replacen(
        "<w:document",
        "<!DOCTYPE w:document [<!ENTITY a \"aaaaaaaaaa\"><!ENTITY b \"&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;\">]><w:document",
        1,
    );
    let mut e = entries.clone();
    set_entry(&mut e, "word/document.xml", billion.into_bytes());
    assert!(matches!(
        aw_docx::read_docx(&rezip(&e)),
        Err(DocxError::Xml(_))
    ));
    // Undefined entity.
    let mut e = entries.clone();
    set_entry(
        &mut e,
        "word/document.xml",
        xml.replacen("Axentra Word sample", "&nbsp;", 1)
            .into_bytes(),
    );
    assert!(matches!(
        aw_docx::read_docx(&rezip(&e)),
        Err(DocxError::Xml(_))
    ));
    // Absurd nesting.
    let deep = xml.replacen(
        "<w:body>",
        &format!(
            "<w:body>{}{}",
            "<x:a xmlns:x=\"urn:x\">".repeat(300),
            "</x:a>".repeat(300)
        ),
        1,
    );
    let mut e = entries.clone();
    set_entry(&mut e, "word/document.xml", deep.into_bytes());
    assert!(matches!(
        aw_docx::read_docx(&rezip(&e)),
        Err(DocxError::Xml(_))
    ));
}

#[test]
fn zip_bombs_are_refused() {
    let entries = unzip(&fixture("minimal-sample.docx"));
    let with_zeros = |name: &str| {
        let mut entries = entries.clone();
        // 24 MiB of zeros deflates to a few KiB: far above the allowed ratio.
        entries.push((name.to_owned(), vec![0u8; 24 * 1024 * 1024]));
        let bytes = rezip(&entries);
        assert!(bytes.len() < 1024 * 1024);
        aw_docx::read_docx(&bytes)
    };
    assert!(matches!(
        with_zeros("word/bomb.xml"),
        Err(DocxError::TooLarge(_))
    ));
    // Pictures and other media are kept as they are, never parsed, so the ratio does
    // not apply to them (audit 2026-11-29: a mostly white BMP deflates about as well).
    assert!(with_zeros("word/media/bomb.bin").is_ok());
    // Their own caps do: a media part over 256 MiB is refused before it is unpacked.
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let deflated = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in &entries {
        w.start_file(name.as_str(), deflated).unwrap();
        w.write_all(data).unwrap();
    }
    w.start_file("word/media/bomb.bin", deflated).unwrap();
    let mib = vec![0u8; 1024 * 1024];
    for _ in 0..257 {
        w.write_all(&mib).unwrap();
    }
    let bytes = w.finish().unwrap().into_inner();
    assert!(bytes.len() < 1024 * 1024);
    assert!(matches!(
        aw_docx::read_docx(&bytes),
        Err(DocxError::TooLarge(_))
    ));
}

#[test]
fn structural_problems() {
    let entries = unzip(&fixture("minimal-sample.docx"));
    // No main document part.
    let without: Vec<_> = entries
        .iter()
        .filter(|(n, _)| n != "word/document.xml")
        .cloned()
        .collect();
    assert!(matches!(
        aw_docx::read_docx(&rezip(&without)),
        Err(DocxError::NotDocx(_))
    ));
    // A spreadsheet is not a document.
    let mut sheet = entries.clone();
    let ct = entry_text(&sheet, "[Content_Types].xml").replace(
        "wordprocessingml.document.main+xml",
        "spreadsheetml.sheet.main+xml",
    );
    set_entry(&mut sheet, "[Content_Types].xml", ct.into_bytes());
    assert!(matches!(
        aw_docx::read_docx(&rezip(&sheet)),
        Err(DocxError::NotDocx(_))
    ));
    // A main part that is not w:document.
    let mut other = entries.clone();
    set_entry(
        &mut other,
        "word/document.xml",
        b"<?xml version=\"1.0\"?><root/>".to_vec(),
    );
    assert!(matches!(
        aw_docx::read_docx(&rezip(&other)),
        Err(DocxError::NotDocx(_))
    ));
    // Missing [Content_Types].xml: readable, with a warning.
    let no_ct: Vec<_> = entries
        .iter()
        .filter(|(n, _)| n != "[Content_Types].xml")
        .cloned()
        .collect();
    let (doc, report) = aw_docx::read_docx(&rezip(&no_ct)).unwrap();
    assert!(!report.warnings.is_empty());
    assert!(!doc.body.blocks.is_empty());
    // Dangling relationships (missing header part, missing image part) degrade gracefully.
    let dangling: Vec<_> = entries
        .iter()
        .filter(|(n, _)| n != "word/header1.xml" && n != "word/media/image1.png")
        .cloned()
        .collect();
    let (doc, _) = aw_docx::read_docx(&rezip(&dangling)).unwrap();
    assert!(doc.final_section.headers.is_empty());
    let out = aw_docx::write_docx(&doc).unwrap();
    // The reference to the missing header is dropped (no dangling r:id is written).
    let doc_xml = entry_text(&unzip(&out), "word/document.xml");
    assert!(!doc_xml.contains("headerReference"), "{doc_xml}");
    // The picture whose part is missing stays verbatim with its (dangling)
    // relationship, as in the source.
    round_trip_checked(&out, false);
    // Only the three parts Word minimally needs.
    let minimal = vec![
        (
            "[Content_Types].xml".to_owned(),
            br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#.to_vec(),
        ),
        (
            "_rels/.rels".to_owned(),
            br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.to_vec(),
        ),
        (
            "word/document.xml".to_owned(),
            format!(r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="{W}"><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"#).into_bytes(),
        ),
    ];
    let (doc, _) = aw_docx::read_docx(&rezip(&minimal)).unwrap();
    assert_eq!(top_paragraphs(&doc)[0].text, "Hello");
    let out = aw_docx::write_docx(&doc).unwrap();
    round_trip(&out);
}

#[test]
fn utf16_and_bom_parts_are_read() {
    let mut entries = unzip(&fixture("minimal-sample.docx"));
    let xml = entry_text(&entries, "word/document.xml").replacen(
        "encoding=\"UTF-8\"",
        "encoding=\"UTF-16\"",
        1,
    );
    let mut b = vec![0xFF, 0xFE];
    for u in xml.encode_utf16() {
        b.extend_from_slice(&u.to_le_bytes());
    }
    set_entry(&mut entries, "word/document.xml", b);
    let styles = entry(&entries, "word/styles.xml").to_vec();
    let mut bom = vec![0xEF, 0xBB, 0xBF];
    bom.extend_from_slice(&styles);
    set_entry(&mut entries, "word/styles.xml", bom);
    let (doc, _) = aw_docx::read_docx(&rezip(&entries)).unwrap();
    assert_eq!(top_paragraphs(&doc)[0].text, "Axentra Word sample");
    assert!(doc.styles.get("Heading1").is_some());
}

#[test]
fn duplicate_and_odd_zip_entries() {
    // Backslash names and a directory entry are tolerated.
    let entries = unzip(&fixture("minimal-sample.docx"));
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    w.add_directory("word/", zip::write::SimpleFileOptions::default())
        .unwrap();
    for (n, b) in &entries {
        let name = if n == "word/media/image1.png" {
            "word\\media\\image1.png".to_owned()
        } else {
            n.clone()
        };
        w.start_file(name.as_str(), zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all(b).unwrap();
    }
    let bytes = w.finish().unwrap().into_inner();
    let (doc, _) = aw_docx::read_docx(&bytes).unwrap();
    assert_eq!(doc.images.images.len(), 1);
}

#[test]
fn deeply_nested_tables_fit_a_worker_thread_stack() {
    // 80 levels of nested tables (about 245 XML levels, near the parser's limit), read and
    // written on a thread with the default 2 MiB stack.
    let entries = unzip(&fixture("minimal-sample.docx"));
    let xml = entry_text(&entries, "word/document.xml");
    let levels = 80;
    let nested = format!(
        "{}<w:p><w:r><w:t>deep</w:t></w:r></w:p>{}",
        "<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w=\"100\"/></w:tblGrid><w:tr><w:tc>"
            .repeat(levels),
        "<w:p/></w:tc></w:tr></w:tbl>".repeat(levels)
    );
    let mut e = entries.clone();
    set_entry(
        &mut e,
        "word/document.xml",
        xml.replacen("<w:body>", &format!("<w:body>{nested}"), 1)
            .into_bytes(),
    );
    let bytes = rezip(&e);
    let handle = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            let (doc, _) = aw_docx::read_docx(&bytes).expect("read");
            let out = aw_docx::write_docx(&doc).expect("write");
            let (back, _) = aw_docx::read_docx(&out).expect("read back");
            assert!(doc == back);
        })
        .unwrap();
    handle.join().expect("no stack overflow");
}
