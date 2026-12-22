//! DOCX (OOXML WordprocessingML, transitional, as Word 365 writes it) reader and writer.
//!
//! CONTRACT (implemented by the docx agent; signatures are fixed — add, don't change).
//! See research/docx-format.md (the full spec), GAPS.md §2.3 and research/docx-fixtures/.
//!
//! * [`read_docx`] opens a package: zip with size and ratio guards, parts found through
//!   relationships by type, namespace-aware parsing (names resolved by URI), every
//!   modelled element mapped into [`aw_model`], and everything else kept verbatim
//!   (`OpaqueXml` at block, inline, marker and property level; unknown package parts in
//!   `Document::package`).
//! * [`write_docx`] writes a deterministic package in Word 365's form: Word's namespace
//!   sets and `mc:Ignorable`, schema child order, `compatibilityMode` 15, unique
//!   docPr/bookmark/revision ids, passthrough parts and relationships preserved.
//! * [`import_plain_text`] / [`export_plain_text`] convert plain text.
//!
//! Conventions this crate uses inside open-ended model fields are listed in [`conv`]
//! and in docs/CONTRACT-CHANGES.md.

use aw_model::Document;

pub mod conv;
mod dom;
mod ns;
mod opc;
pub mod package;
mod plain;
mod read;
mod schema;
mod textid;
mod write;
mod xml;

pub use textid::{random_key, set_text_identity_key};

#[derive(Debug)]
pub enum DocxError {
    /// Not a zip / not a WordprocessingML package.
    NotDocx(String),
    /// Password-protected (encrypted OLE container) or DRM.
    Encrypted,
    /// Zip bomb guard (size, ratio or entry count) or XML node limit tripped.
    TooLarge(String),
    Xml(String),
    Io(std::io::Error),
}

impl std::fmt::Display for DocxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DocxError::NotDocx(s) => write!(f, "This file isn't a Word document ({s})."),
            DocxError::Encrypted => write!(
                f,
                "This document is password-protected. Axentra Word can't open encrypted documents yet."
            ),
            DocxError::TooLarge(s) => write!(
                f,
                "This document is too large or damaged to open safely ({s})."
            ),
            DocxError::Xml(s) => write!(f, "The document is damaged ({s})."),
            DocxError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for DocxError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DocxError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for DocxError {
    fn from(e: std::io::Error) -> Self {
        DocxError::Io(e)
    }
}

/// Things the user should know after opening (shown in an info bar).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReadReport {
    pub has_tracked_changes: bool,
    pub has_comments: bool,
    pub has_unsupported_objects: bool,
    pub is_compatibility_mode: bool,
    pub warnings: Vec<String>,
}

/// Read a .docx/.dotx package. A table whose `w:tblStyle` names a style the file does
/// not define (an id Axentra Word 0.1.0 wrote, or a built-in style left out of
/// styles.xml) is repaired as it is read, the way [`write_docx`] would repair it: the
/// built-in style's definition is added, any other reference is left out (also inside
/// text boxes and comments). So the open document shows, prints and exports what a
/// save writes, and opening alone changes nothing that needs saving.
///
/// What a document kept of the plain-text file it was read from (each U+FFFD's bytes,
/// each paragraph's own line end) comes back as it was written by [`write_docx`] (a
/// clipboard copy, an AutoRecover snapshot): only when Axentra Word signed it with a key
/// this process accepts ([`set_text_identity_key`]), and only bytes a U+FFFD can stand
/// for. Such markup in any other package is dropped.
pub fn read_docx(bytes: &[u8]) -> Result<(Document, ReadReport), DocxError> {
    let _nodes = dom::DocBudget::start();
    let (mut doc, report) = read::read_docx(bytes)?;
    doc.repair_table_style_refs();
    textid::extract(&mut doc);
    Ok((doc, report))
}

/// Write a .docx package. Deterministic for a given document (stable ids, part order).
/// A table whose `w:tblStyle` names a style the document does not define is never
/// written that way (a document built or pasted together after it was read): a
/// built-in table style's definition is added to styles.xml, any other reference is
/// left out (Word, and LibreOffice, would show Normal Table anyway).
///
/// What the document keeps of a plain-text file it was read from
/// ([`Document::has_text_file_identity`]) is written in a private namespace that
/// `mc:Ignorable` lists, for [`read_docx`] to give back (a .docx the user saves should
/// first be stripped of it: [`Document::strip_text_file_identity`]).
pub fn write_docx(doc: &Document) -> Result<Vec<u8>, DocxError> {
    if doc.has_text_file_identity() {
        return write_docx(&textid::embed(doc));
    }
    if doc.has_dangling_table_styles() {
        let mut fixed = doc.clone();
        fixed.repair_table_style_refs();
        return write::write_docx(&fixed);
    }
    write::write_docx(doc)
}

/// Build a document from plain text (one paragraph per line) on the blank template.
pub fn import_plain_text(text: &str) -> Document {
    plain::import_plain_text(text)
}

/// [`import_plain_text`] for text whose byte-order mark was already taken off (a decoded
/// text file): a U+FEFF at its start is a character of the file and is kept.
pub fn import_plain_text_exact(text: &str) -> Document {
    plain::import_plain_text_exact(text)
}

/// The characters of `text` that [`import_plain_text`] cannot keep (NUL and the other
/// control characters a document has no place for, and U+FFFC, which becomes U+FFFD),
/// in order, so the user can be told before they are lost on save.
pub fn plain_text_unkept_chars(text: &str) -> Vec<char> {
    plain::unkept_chars(text)
}

/// Plain-text export (paragraphs as lines, tables tab-separated).
pub fn export_plain_text(doc: &Document) -> String {
    doc.plain_text()
}
