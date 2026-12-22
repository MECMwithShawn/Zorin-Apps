//! What a document keeps of the plain-text file it was read from (the bytes behind each
//! U+FFFD, [`aw_model::RawBytes`], and each paragraph's own line end) travels through
//! the .docx packages Axentra Word writes for itself: the clipboard fragment of a copy,
//! and AutoRecover snapshots. It is written as attributes in a private namespace that
//! the part root lists in `mc:Ignorable` (so Word and other readers skip them), on the
//! property elements themselves, which no reader keeps attributes of (an older Axentra
//! Word that pastes such a fragment drops them instead of writing them into the user's
//! file), and taken back out of the model on read:
//!
//! * `<w:rPr axw:raw="E9" axw:enc="utf-8" axw:id="12" axw:mac="…">` on the run holding
//!   the U+FFFD;
//! * `<w:pPr axw:eol="crlf" axw:mac="…">` on the paragraph.
//!
//! Only what Axentra Word itself wrote is taken back: each value carries a keyed hash
//! (`axw:mac`, SipHash-2-4 under a per-user key the app sets with
//! [`set_text_identity_key`]), so a .docx from anywhere else (or a web page's clipboard
//! HTML pretending to be ours) gives none, and the bytes must be exactly one sequence
//! the encoding can't read ([`RawEncoding::is_undecodable`]): never text, never a line
//! end. A .docx the user saves never has them (the app strips them first, as Word writes
//! a U+FFFD as U+FFFD).

use std::sync::{Arc, Mutex};

use aw_model::{
    Block, Document, OpaqueXml, Paragraph, RawBytes, RawEncoding, RunProps, Span, TextLineEnd,
};

use crate::dom::Element;
use crate::ns::{self, NsId};

/// The private namespace.
pub(crate) const PREFIX: &str = "axw";

/// Where the read-back elements sit among their siblings: after every known one.
const AFTER: &str = "axw:last";

/// `after` of the attributes written on the property element itself (a supplement for
/// the empty path: see write/props.rs `supplement_attrs`).
const OWN_ATTRS: &str = "@";

// ---------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------

/// The keys this process accepts: every one set ([`set_text_identity_key`]) and, before
/// any is, one of its own. The last one signs what is written.
static KEYS: Mutex<Vec<[u8; 16]>> = Mutex::new(Vec::new());

/// 16 bytes nobody can guess (the kernel's random source; the process's hasher seeds
/// when it can't be read).
pub fn random_key() -> [u8; 16] {
    use std::io::Read as _;
    let mut key = [0u8; 16];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut key))
        .is_ok()
    {
        return key;
    }
    use std::hash::{BuildHasher as _, Hasher as _};
    for (i, half) in key.chunks_mut(8).enumerate() {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i as u64);
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        h.write_u32(std::process::id());
        half.copy_from_slice(&h.finish().to_le_bytes());
    }
    key
}

/// Sign what this process writes with `key` from now on, and accept it (keys set
/// before stay accepted, so a copy made before still pastes). Every Axentra Word window
/// of a user sets the same one (the app keeps it in the user's data folder), so a copy
/// pastes, and an AutoRecover snapshot opens, in another window with what it kept.
pub fn set_text_identity_key(key: [u8; 16]) {
    let mut keys = KEYS.lock().unwrap_or_else(|e| e.into_inner());
    keys.retain(|k| *k != key);
    keys.push(key);
}

fn with_keys<R>(f: impl FnOnce(&[[u8; 16]]) -> R) -> R {
    let mut keys = KEYS.lock().unwrap_or_else(|e| e.into_inner());
    if keys.is_empty() {
        keys.push(random_key());
    }
    f(&keys)
}

/// SipHash-2-4 of `m` under `k` (Aumasson and Bernstein's keyed hash, a MAC for short
/// messages).
fn siphash24(k: &[u8; 16], m: &[u8]) -> u64 {
    let k0 = u64::from_le_bytes(k[..8].try_into().expect("8 bytes"));
    let k1 = u64::from_le_bytes(k[8..].try_into().expect("8 bytes"));
    let mut v = [
        0x736f_6d65_7073_6575 ^ k0,
        0x646f_7261_6e64_6f6d ^ k1,
        0x6c79_6765_6e65_7261 ^ k0,
        0x7465_6462_7974_6573 ^ k1,
    ];
    fn round(v: &mut [u64; 4]) {
        v[0] = v[0].wrapping_add(v[1]);
        v[1] = v[1].rotate_left(13) ^ v[0];
        v[0] = v[0].rotate_left(32);
        v[2] = v[2].wrapping_add(v[3]);
        v[3] = v[3].rotate_left(16) ^ v[2];
        v[0] = v[0].wrapping_add(v[3]);
        v[3] = v[3].rotate_left(21) ^ v[0];
        v[2] = v[2].wrapping_add(v[1]);
        v[1] = v[1].rotate_left(17) ^ v[2];
        v[2] = v[2].rotate_left(32);
    }
    let (words, rest) = m.as_chunks::<8>();
    for w in words {
        let w = u64::from_le_bytes(*w);
        v[3] ^= w;
        round(&mut v);
        round(&mut v);
        v[0] ^= w;
    }
    let mut last = [0u8; 8];
    last[..rest.len()].copy_from_slice(rest);
    last[7] = m.len() as u8;
    let b = u64::from_le_bytes(last);
    v[3] ^= b;
    round(&mut v);
    round(&mut v);
    v[0] ^= b;
    v[2] ^= 0xff;
    for _ in 0..4 {
        round(&mut v);
    }
    v[0] ^ v[1] ^ v[2] ^ v[3]
}

/// The `axw:mac` of a value: under the key in use.
fn mac(msg: &str) -> String {
    with_keys(|keys| {
        format!(
            "{:016x}",
            siphash24(keys.last().expect("a key"), msg.as_bytes())
        )
    })
}

/// Whether `mac` is ours for `msg` (under any key this process accepts).
fn mac_ok(msg: &str, mac: Option<&str>) -> bool {
    let Some(mac) = mac.and_then(|m| u64::from_str_radix(m, 16).ok()) else {
        return false;
    };
    with_keys(|keys| keys.iter().any(|k| siphash24(k, msg.as_bytes()) == mac))
}

fn raw_message(hex: &str, enc: &str, id: &str) -> String {
    format!("raw\0{hex}\0{enc}\0{id}")
}

fn eol_message(v: &str) -> String {
    format!("eol\0{v}")
}

// ---------------------------------------------------------------------------
// Markup
// ---------------------------------------------------------------------------

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || s.is_empty() {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

fn line_end_key(e: TextLineEnd) -> &'static str {
    match e {
        TextLineEnd::Lf => "lf",
        TextLineEnd::CrLf => "crlf",
        TextLineEnd::Cr => "cr",
    }
}

fn line_end_of(s: &str) -> Option<TextLineEnd> {
    match s {
        "lf" => Some(TextLineEnd::Lf),
        "crlf" => Some(TextLineEnd::CrLf),
        "cr" => Some(TextLineEnd::Cr),
        _ => None,
    }
}

fn esc(v: &str) -> String {
    let mut out = String::new();
    crate::xml::esc_attr_into(&mut out, v);
    out
}

/// An element of ours with `attrs` (name, value), named `local`.
fn element(local: &str, attrs: &[(&str, &str)], after: &str) -> OpaqueXml {
    let mut xml = format!("<{PREFIX}:{local}");
    for (k, v) in attrs {
        xml.push_str(&format!(" {PREFIX}:{k}=\"{}\"", esc(v)));
    }
    xml.push_str("/>");
    OpaqueXml {
        xml,
        ns: vec![(PREFIX.to_owned(), ns::AXW.to_owned())],
        after: Some(after.to_owned()),
        rel_ids: Vec::new(),
    }
}

/// The attributes `w:rPr` gets for a U+FFFD's bytes (written as supplement attributes
/// of the element itself).
fn raw_attrs(r: &RawBytes) -> OpaqueXml {
    let (b, e, id) = (hex(&r.bytes), r.encoding.key(), r.id.to_string());
    let m = mac(&raw_message(&b, e, &id));
    element(
        "own",
        &[("raw", &b), ("enc", e), ("id", &id), ("mac", &m)],
        OWN_ATTRS,
    )
}

/// The attributes `w:pPr` gets for a paragraph's own line end.
fn eol_attrs(e: TextLineEnd) -> OpaqueXml {
    let v = line_end_key(e);
    element(
        "own",
        &[("eol", v), ("mac", &mac(&eol_message(v)))],
        OWN_ATTRS,
    )
}

/// What a run's `w:rPr` says a U+FFFD stands for, as the element [`extract`] reads.
pub(crate) fn raw_of_rpr(el: &Element<'_>) -> Option<OpaqueXml> {
    let b = el.attr(NsId::AXW, "raw")?;
    let get = |k: &str| el.attr(NsId::AXW, k).unwrap_or("");
    Some(element(
        "raw",
        &[
            ("b", b),
            ("e", get("enc")),
            ("id", get("id")),
            ("k", get("mac")),
        ],
        AFTER,
    ))
}

/// What a paragraph's `w:pPr` says its line end is, as the element [`extract`] reads.
pub(crate) fn eol_of_ppr(el: &Element<'_>) -> Option<OpaqueXml> {
    let v = el.attr(NsId::AXW, "eol")?;
    let k = el.attr(NsId::AXW, "mac").unwrap_or("");
    Some(element("eol", &[("v", v), ("k", k)], AFTER))
}

/// The value of attribute `name` (with our prefix) in one of our elements.
fn attr<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {PREFIX}:{name}=\"");
    let at = xml.find(&key)? + key.len();
    let len = xml[at..].find('"')?;
    Some(&xml[at..at + len])
}

/// One of our elements named `local` (`raw`, `eol`).
fn is_ours(op: &OpaqueXml, local: &str) -> bool {
    op.xml.starts_with(&format!("<{PREFIX}:{local} "))
        && op.ns.iter().any(|(p, u)| p == PREFIX && u == ns::AXW)
}

/// Any element or attribute set of ours (also one left by a damaged or foreign file).
fn is_any_ours(op: &OpaqueXml) -> bool {
    op.xml.starts_with(&format!("<{PREFIX}:"))
        && op.ns.iter().any(|(p, u)| p == PREFIX && u == ns::AXW)
}

/// The bytes a read-back `raw` element gives, when Axentra Word wrote it and they are
/// what a U+FFFD can stand for.
fn parse_raw(op: &OpaqueXml) -> Option<RawBytes> {
    let (b, e, id) = (
        attr(&op.xml, "b")?,
        attr(&op.xml, "e")?,
        attr(&op.xml, "id")?,
    );
    if !mac_ok(&raw_message(b, e, id), attr(&op.xml, "k")) {
        return None;
    }
    let raw = RawBytes {
        id: id.parse().ok()?,
        bytes: unhex(b)?,
        encoding: RawEncoding::from_key(e)?,
    };
    raw.encoding.is_undecodable(&raw.bytes).then_some(raw)
}

/// The line end a read-back `eol` element gives, when Axentra Word wrote it.
fn parse_eol(op: &OpaqueXml) -> Option<TextLineEnd> {
    let v = attr(&op.xml, "v")?;
    mac_ok(&eol_message(v), attr(&op.xml, "k"))
        .then(|| line_end_of(v))
        .flatten()
}

fn for_each_paragraph(doc: &mut Document, f: &mut dyn FnMut(&mut Paragraph)) {
    fn walk(b: &mut Block, f: &mut dyn FnMut(&mut Paragraph)) {
        match b {
            Block::Paragraph(p) => f(p),
            Block::Table(t) => {
                for r in &mut t.rows {
                    for c in &mut r.cells {
                        for b in &mut c.blocks {
                            walk(b, f);
                        }
                    }
                }
            }
            Block::Opaque(_) => {}
        }
    }
    for st in doc.stories_mut() {
        for b in &mut st.blocks {
            walk(Arc::make_mut(b), f);
        }
    }
}

/// The document as it is written: each paragraph's line end and each U+FFFD's bytes as
/// our attributes on its `w:pPr` / its run's `w:rPr`.
pub(crate) fn embed(doc: &Document) -> Document {
    let mut out = doc.clone();
    for_each_paragraph(&mut out, &mut |p| {
        if let Some(e) = p.line_end.take() {
            p.props.extra.push(eol_attrs(e));
        }
        for s in &mut p.spans {
            if let Some(r) = s.raw.take() {
                let mut props: RunProps = (*s.props).clone();
                props.extra.push(raw_attrs(&r));
                s.props = Arc::new(props);
            }
        }
    });
    debug_assert!(!out.has_text_file_identity());
    out
}

/// Take our markup back out of a document just read: paragraphs get their line ends,
/// U+FFFDs their bytes (only what Axentra Word wrote, and only bytes a U+FFFD can stand
/// for), and the properties are as they were before [`embed`]. Markup of ours that
/// fails the checks is dropped, so nothing of it is kept or written again.
pub(crate) fn extract(doc: &mut Document) {
    for_each_paragraph(doc, &mut |p| {
        if p.props.extra.iter().any(is_any_ours) {
            p.line_end = p
                .props
                .extra
                .iter()
                .filter(|x| is_ours(x, "eol"))
                .find_map(parse_eol);
            p.props.extra.retain(|x| !is_any_ours(x));
        }
        if p.mark.extra.iter().any(is_any_ours) {
            let mut mark: RunProps = (*p.mark).clone();
            mark.extra.retain(|x| !is_any_ours(x));
            p.mark = Arc::new(mark);
        }
        if !p
            .spans
            .iter()
            .any(|s| s.props.extra.iter().any(is_any_ours))
        {
            return;
        }
        let mut spans: Vec<Span> = Vec::with_capacity(p.spans.len());
        let mut pos = 0usize;
        for s in std::mem::take(&mut p.spans) {
            let start = pos;
            pos += s.len as usize;
            if !s.props.extra.iter().any(is_any_ours) {
                spans.push(s);
                continue;
            }
            let raw = s
                .props
                .extra
                .iter()
                .filter(|x| is_ours(x, "raw"))
                .find_map(parse_raw)
                .map(Arc::new);
            let mut props: RunProps = (*s.props).clone();
            props.extra.retain(|x| !is_any_ours(x));
            let props = Arc::new(props);
            let Some(raw) = raw else {
                spans.push(Span { props, ..s });
                continue;
            };
            // One span per character: each U+FFFD of the run stands for these bytes.
            let text = p.text.get(start..pos).unwrap_or("");
            for c in text.chars() {
                spans.push(Span {
                    len: c.len_utf8() as u32,
                    props: props.clone(),
                    raw: (c == '\u{FFFD}').then(|| raw.clone()),
                    ..s.clone()
                });
            }
            if text.is_empty() && s.len > 0 {
                spans.push(Span {
                    props: props.clone(),
                    raw: None,
                    ..s
                });
            }
        }
        p.spans = spans;
        p.normalize();
    });
    // The namespace declaration and mc:Ignorable entry the parts were read with.
    let clean = |attrs: &mut Vec<(String, String)>| {
        let decl = format!("xmlns:{PREFIX}");
        if !attrs.iter().any(|(k, _)| *k == decl) {
            return;
        }
        attrs.retain(|(k, _)| *k != decl);
        for (k, v) in attrs.iter_mut() {
            if k == "mc:Ignorable" {
                *v = v
                    .split_whitespace()
                    .filter(|p| *p != PREFIX)
                    .collect::<Vec<_>>()
                    .join(" ");
            }
        }
        attrs.retain(|(k, v)| k != "mc:Ignorable" || !v.is_empty());
    };
    clean(&mut Arc::make_mut(&mut doc.package).document_root_attrs);
    for h in &mut doc.headers_footers {
        clean(&mut h.root_attrs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aw_model::{ParaProps, Paragraph};

    fn document_xml(bytes: &[u8]) -> String {
        let parts = crate::opc::read_zip(bytes).unwrap();
        String::from_utf8(parts.get("word/document.xml").unwrap().to_vec()).unwrap()
    }

    fn raw(id: u64, bytes: &[u8]) -> Arc<RawBytes> {
        Arc::new(RawBytes {
            id,
            bytes: bytes.to_vec(),
            encoding: RawEncoding::Utf8,
        })
    }

    /// A document as a text file's: two U+FFFDs with their bytes (one bold), a table
    /// cell's U+FFFD, each paragraph's own line end.
    fn text_file_doc() -> Document {
        let mut doc = crate::import_plain_text("a\u{FFFD}b \u{FFFD}\u{FFFD}\nplain\n");
        let p = doc.body.blocks[0].clone();
        let mut p = (*p).clone();
        if let Block::Paragraph(p) = &mut p {
            assert!(p.set_raw(1, raw(7, &[0xE9])));
            assert!(p.set_raw(6, raw(8, &[0xE2, 0x82])));
            assert!(p.set_raw(9, raw(8, &[0xE2, 0x82])));
            let bold = Arc::new(RunProps {
                bold: Some(true),
                ..RunProps::default()
            });
            p.spans[1].props = bold;
            p.line_end = Some(TextLineEnd::CrLf);
        }
        doc.body.blocks[0] = Arc::new(p);
        if let Some(Block::Paragraph(p)) = doc.body.blocks.get_mut(1).map(Arc::make_mut) {
            p.line_end = Some(TextLineEnd::Cr);
        }
        doc
    }

    /// `doc` with `op` added to the properties of the first span of its first paragraph.
    fn with_run_markup(text: &str, op: OpaqueXml) -> Document {
        let mut doc = crate::import_plain_text(text);
        if let Some(Block::Paragraph(p)) = doc.body.blocks.get_mut(0).map(Arc::make_mut) {
            let mut props = RunProps::default();
            props.extra.push(op);
            p.spans[0].props = Arc::new(props);
        }
        doc
    }

    #[test]
    fn a_text_files_bytes_and_line_ends_travel_through_our_docx() {
        let doc = text_file_doc();
        assert!(doc.has_text_file_identity());
        let bytes = crate::write_docx(&doc).unwrap();
        let (back, _) = crate::read_docx(&bytes).unwrap();
        assert_eq!(
            back.body, doc.body,
            "every span, byte and line end as it was"
        );
        assert_eq!(
            back.package.document_root_attrs,
            doc.package.document_root_attrs
        );
        // The private markup is declared ignorable, so Word skips it.
        let xml = document_xml(&bytes);
        assert!(xml.contains(&format!("xmlns:axw=\"{}\"", ns::AXW)), "{xml}");
        let ign = xml.split("mc:Ignorable=\"").nth(1).unwrap();
        let ign = &ign[..ign.find('"').unwrap()];
        assert!(ign.split(' ').any(|p| p == "axw"), "{ign}");
        // As attributes of the property elements, which no reader keeps (an older
        // Axentra Word drops them), and never as elements, which it would keep and
        // write into the user's file.
        // (Other tests may change the signing key meanwhile: the hash is checked by
        // reading back, above.)
        let rpr = r#"<w:rPr axw:raw="E9" axw:enc="utf-8" axw:id="7" axw:mac=""#;
        let at = xml.find(rpr).expect(&xml) + rpr.len();
        assert!(xml[at + 16..].starts_with(r#""><w:b/></w:rPr>"#), "{xml}");
        let ppr = r#"<w:pPr axw:eol="crlf" axw:mac=""#;
        let at = xml.find(ppr).expect(&xml) + ppr.len();
        assert!(xml[at..at + 16].bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(&xml[at + 16..at + 19], r#""/>"#, "{xml}");
        assert!(!xml.contains("<axw:"), "{xml}");
        // Written again from what was read: the same (but for the hashes, should
        // another test have set a new key meanwhile).
        let unsigned = |x: String| {
            let mut out = String::new();
            for (i, piece) in x.split("axw:mac=\"").enumerate() {
                out.push_str(if i == 0 { piece } else { &piece[16..] });
            }
            out
        };
        assert_eq!(
            unsigned(document_xml(&crate::write_docx(&back).unwrap())),
            unsigned(xml.clone())
        );
        // Without it, a document says nothing of the kind.
        let mut plain = doc.clone();
        plain.strip_text_file_identity();
        assert!(!plain.has_text_file_identity());
        let xml = document_xml(&crate::write_docx(&plain).unwrap());
        assert!(!xml.contains("axw"), "{xml}");
        assert_eq!(plain.body.blocks.len(), 2);
    }

    #[test]
    fn markup_that_does_not_fit_its_character_is_dropped() {
        // Ours, on a run that is not one U+FFFD (an edited file) gives nothing: no byte
        // is ever written for another character.
        let doc = with_run_markup("xy\n", raw_attrs(&raw(1, &[0xE9])));
        let (back, _) = crate::read_docx(&crate::write_docx(&doc).unwrap()).unwrap();
        assert!(!back.has_text_file_identity());
        let p = back.body.blocks[0].as_paragraph().unwrap();
        assert_eq!(p.text, "xy");
        assert!(p.spans.iter().all(|s| s.props.extra.is_empty()));
        let _ = Paragraph::new(ParaProps::default());
    }

    #[test]
    fn markup_axentra_word_did_not_write_gives_nothing() {
        let read = |doc: &Document| {
            let bytes = crate::write_docx(doc).unwrap();
            let (back, _) = crate::read_docx(&bytes).unwrap();
            (back, document_xml(&bytes))
        };
        let clean = |back: &Document| {
            assert!(!back.has_text_file_identity());
            let p = back.body.blocks[0].as_paragraph().unwrap();
            assert_eq!(p.text, "\u{FFFD}");
            assert!(p.spans.iter().all(|s| s.props.extra.is_empty()), "{p:?}");
            // Nothing of ours is kept to be written again.
            let again = document_xml(&crate::write_docx(back).unwrap());
            assert!(!again.contains("axw"), "{again}");
        };
        // A crafted file: the hidden bytes of a line of text and a command, in the
        // element form any file can carry (no keyed hash), behind one visible U+FFFD.
        let injected = "0A494E4A4543544544204C494E450A726D202D7266207E0A";
        let doc = with_run_markup(
            "\u{FFFD}\n",
            element(
                "raw",
                &[("b", injected), ("e", "utf-8"), ("id", "1")],
                AFTER,
            ),
        );
        let (back, xml) = read(&doc);
        assert!(xml.contains("<axw:raw"), "{xml}");
        clean(&back);
        // The attribute form with a hash under a key this user's windows never had (a
        // web page's clipboard HTML, a file made elsewhere).
        let other = [7u8; 16];
        let forged = format!(
            "{:016x}",
            siphash24(&other, raw_message("E9", "utf-8", "1").as_bytes())
        );
        let doc = with_run_markup(
            "\u{FFFD}\n",
            element(
                "own",
                &[
                    ("raw", "E9"),
                    ("enc", "utf-8"),
                    ("id", "1"),
                    ("mac", &forged),
                ],
                OWN_ATTRS,
            ),
        );
        clean(&read(&doc).0);
        // Ours, but bytes a U+FFFD can't stand for: text, a line end, two sequences,
        // half a UTF-16 unit.
        for (bytes, enc) in [
            (&b"\nINJECTED LINE\n"[..], RawEncoding::Utf8),
            (b"A", RawEncoding::Utf8),
            (b"\xC3\xA9", RawEncoding::Utf8),
            (b"\xFF\xFE", RawEncoding::Utf8),
            (b"A", RawEncoding::Utf16Le),
            (b"A\x00", RawEncoding::Utf16Le),
        ] {
            let r = RawBytes {
                id: 1,
                bytes: bytes.to_vec(),
                encoding: enc,
            };
            clean(&read(&with_run_markup("\u{FFFD}\n", raw_attrs(&r))).0);
        }
        // A line end without our hash.
        let mut doc = crate::import_plain_text("x\n");
        if let Some(Block::Paragraph(p)) = doc.body.blocks.get_mut(0).map(Arc::make_mut) {
            p.props
                .extra
                .push(element("own", &[("eol", "cr"), ("mac", "0")], OWN_ATTRS));
        }
        let (back, _) = read(&doc);
        assert!(!back.has_text_file_identity());
        assert!(
            back.body.blocks[0]
                .as_paragraph()
                .unwrap()
                .props
                .extra
                .is_empty()
        );
    }

    #[test]
    fn a_key_set_later_still_accepts_what_was_signed_before() {
        let doc = text_file_doc();
        let before = crate::write_docx(&doc).unwrap();
        set_text_identity_key([0x5A; 16]);
        let after = crate::write_docx(&doc).unwrap();
        for bytes in [before, after] {
            let (back, _) = crate::read_docx(&bytes).unwrap();
            assert_eq!(back.body, doc.body);
        }
    }

    #[test]
    fn siphash_matches_the_reference_vectors() {
        let k: [u8; 16] = std::array::from_fn(|i| i as u8);
        assert_eq!(siphash24(&k, b""), 0x726f_db47_dd0e_0e31);
        let m: Vec<u8> = (0..15).collect();
        assert_eq!(siphash24(&k, &m), 0xa129_ca61_49be_45e5);
        let m: Vec<u8> = (0..8).collect();
        assert_eq!(siphash24(&k, &m), 0x93f5_f579_9a93_2462);
        assert_ne!(random_key(), random_key());
    }

    #[test]
    fn hex_round_trip() {
        assert_eq!(hex(&[0xE9, 0x00, 0xD8]), "E900D8");
        assert_eq!(unhex("E900D8"), Some(vec![0xE9, 0x00, 0xD8]));
        assert_eq!(unhex("E9F"), None);
        assert_eq!(unhex("ZZ"), None);
        assert_eq!(unhex(""), None);
    }
}
