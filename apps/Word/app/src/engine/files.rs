//! Files: open, save, PDF export, printing through CUPS, AutoRecover and Document
//! Recovery (research/GAPS.md §2.6). The functions here are pure or touch only the
//! paths they are given; `EditorHost` wires them to the document.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aw_docx::package::MainKind;
use aw_docx::{DocxError, ReadReport};
use aw_layout::LayoutDoc;
use aw_model::Document;
use serde::{Deserialize, Serialize};

use crate::command::{Orientation, PrintRange, PrintSettings, PrintSides, SaveFormat};
use crate::host::{HostError, SaveCheck};

/// Files larger than this are refused before reading (the zip guards inside aw-docx
/// protect against decompression bombs; this protects against reading huge files).
pub const MAX_OPEN_BYTES: u64 = 512 * 1024 * 1024;
/// Largest picture file accepted by Insert > Pictures.
pub const MAX_PICTURE_BYTES: u64 = 64 * 1024 * 1024;

/// Main-part content type of a Word template (.dotx).
pub const CT_DOTX_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml";

/// How a file is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenKind {
    Docx,
    Text,
}

/// Decide by extension, then by content (a zip is a package; valid text is text).
pub fn open_kind(path: &Path, head: &[u8]) -> Result<OpenKind, HostError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "docx" | "dotx" | "docm" | "dotm" => return Ok(OpenKind::Docx),
        "txt" | "text" | "md" | "csv" | "log" => return Ok(OpenKind::Text),
        _ => {}
    }
    if head.starts_with(b"PK\x03\x04") {
        return Ok(OpenKind::Docx);
    }
    if head.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
        return Err(HostError::Invalid(
            "This is a Word 97-2003 document (.doc) or a password-protected file. Axentra Word opens .docx documents.".into(),
        ));
    }
    if std::str::from_utf8(head).is_ok()
        || head.starts_with(&[0xFF, 0xFE])
        || head.starts_with(&[0xFE, 0xFF])
        || utf16_without_bom(head).is_some()
    {
        return Ok(OpenKind::Text);
    }
    Err(HostError::Invalid(format!(
        "{} isn't a document Axentra Word can open.",
        display_name(path)
    )))
}

/// A file's name for messages.
pub fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// What `read_document` produced.
pub struct Opened {
    pub doc: Document,
    pub report: ReadReport,
    /// How a plain-text file was written (saving it again keeps that).
    pub text_format: Option<TextFormat>,
    /// The file is an empty (zero-byte) .docx/.dotx/.docm/.dotm, as a file manager's
    /// New Document creates: Word opens it as a blank document and saves into it, so
    /// `doc` is a blank document and the host may put its own blank document in.
    pub empty_package: bool,
}

/// The character encoding of a plain-text file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextEncoding {
    #[default]
    Utf8,
    /// UTF-8 with a byte-order mark.
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Windows1252,
    /// UTF-16 without a byte-order mark (found by where its NUL bytes are, as Notepad
    /// finds it), written back without one.
    Utf16LeNoBom,
    Utf16BeNoBom,
    /// UTF-32 with a byte-order mark (`FF FE 00 00`, `00 00 FE FF`), written back so.
    Utf32Le,
    Utf32Be,
}

impl TextEncoding {
    /// UTF-16, and whether little-endian and with a BOM.
    fn utf16(self) -> Option<(bool, bool)> {
        match self {
            TextEncoding::Utf16Le => Some((true, true)),
            TextEncoding::Utf16Be => Some((false, true)),
            TextEncoding::Utf16LeNoBom => Some((true, false)),
            TextEncoding::Utf16BeNoBom => Some((false, false)),
            _ => None,
        }
    }

    /// UTF-32, and whether little-endian.
    fn utf32(self) -> Option<bool> {
        match self {
            TextEncoding::Utf32Le => Some(true),
            TextEncoding::Utf32Be => Some(false),
            _ => None,
        }
    }

    /// Its byte-order mark, if it is written with one.
    fn bom(self) -> &'static [u8] {
        match self {
            TextEncoding::Utf8Bom => &[0xEF, 0xBB, 0xBF],
            TextEncoding::Utf16Le => &[0xFF, 0xFE],
            TextEncoding::Utf16Be => &[0xFE, 0xFF],
            TextEncoding::Utf32Le => &[0xFF, 0xFE, 0x00, 0x00],
            TextEncoding::Utf32Be => &[0x00, 0x00, 0xFE, 0xFF],
            _ => &[],
        }
    }

    /// Bytes after the last whole code unit are kept (UTF-16 and UTF-32).
    fn has_units(self) -> bool {
        self.utf16().is_some() || self.utf32().is_some()
    }
}

/// Line ends of a plain-text file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineEnd {
    #[default]
    Lf,
    CrLf,
    Cr,
}

/// How a plain-text file is written. Word saves a text file again in the encoding it
/// was opened with; the line ends and the final line end are kept too.
///
/// What only the bytes can say lives in the document itself, with the characters it
/// belongs to: each U+FFFD standing for bytes that are not text in the encoding holds
/// them ([`aw_model::RawBytes`] on its span), and in a file that mixes line ends each
/// paragraph holds its own ([`aw_model::Paragraph::line_end`]). So moving, copying,
/// splitting, joining and undoing text carries them along, and a save writes each where
/// its character is; nothing is matched up by comparing texts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextFormat {
    pub encoding: TextEncoding,
    /// The line end most of the file's lines use (see [`dominant_line_end`]): the one a
    /// new line gets, and every line's when the file does not mix them.
    pub line_end: LineEnd,
    /// The text ends with a line end.
    pub final_newline: bool,
    /// Control and special characters the file had, written back as themselves.
    pub specials: TextSpecials,
    /// The file mixes line ends: each paragraph's own is written back.
    pub mixed: bool,
    /// The byte sequences the file holds for U+FFFD characters (as last read or saved):
    /// `(RawBytes::id, length)`, one per U+FFFD. A save that no longer has one of them
    /// says so ([`raw_dropped_message`]).
    pub raw: Arc<Vec<(u64, u32)>>,
    /// Bytes after the last whole UTF-16 code unit (an odd last byte), written back.
    pub trailing: Vec<u8>,
    /// What the text-format record of an earlier version (0.1.0-1, 0.1.0-2) kept of the
    /// file beside its AutoRecover snapshot, whose .docx holds no text-file identity:
    /// [`restore_legacy_text_memory`] puts it into the recovered document. `None`
    /// everywhere else.
    pub legacy: Option<Arc<LegacyTextMemory>>,
}

/// A text file's text as an earlier version (0.1.0-1, 0.1.0-2) last read or saved it
/// (lines separated by '\n', ending as the file ends), with what only the bytes say,
/// kept in its text-format record (`"memory"`) beside its AutoRecover snapshots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyTextMemory {
    pub text: String,
    /// One letter per '\n' of `text` (`n` LF, `c` CRLF, `r` CR), when the file mixed
    /// line ends.
    pub ends: Option<String>,
    /// For each U+FFFD of `text`, in order: the bytes it stood for, or `None` for a
    /// U+FFFD the file really held.
    pub raw: Vec<Option<Vec<u8>>>,
}

impl LineEnd {
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnd::Lf => "\n",
            LineEnd::CrLf => "\r\n",
            LineEnd::Cr => "\r",
        }
    }

    /// The model's form of this line end (what a paragraph keeps).
    pub fn to_model(self) -> aw_model::TextLineEnd {
        match self {
            LineEnd::Lf => aw_model::TextLineEnd::Lf,
            LineEnd::CrLf => aw_model::TextLineEnd::CrLf,
            LineEnd::Cr => aw_model::TextLineEnd::Cr,
        }
    }

    /// [`LineEnd::to_model`] backwards.
    pub fn of_model(e: aw_model::TextLineEnd) -> Self {
        match e {
            aw_model::TextLineEnd::Lf => LineEnd::Lf,
            aw_model::TextLineEnd::CrLf => LineEnd::CrLf,
            aw_model::TextLineEnd::Cr => LineEnd::Cr,
        }
    }
}

/// The bytes of a text file that are not text in its encoding (an invalid byte in a
/// UTF-8 file, an unpaired surrogate or an odd last byte in a UTF-16 file), as the
/// decoder found them. Each shows as U+FFFD, and the document keeps its bytes with that
/// character ([`text_document`]), so saving writes them back where it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Undecodable {
    /// For each U+FFFD of the decoded text (and each U+FFFC, which a document holds as
    /// U+FFFD), in order: the bytes it stands for, or `None` for a character the file
    /// really holds.
    pub replaced: Vec<Option<Vec<u8>>>,
    /// Bytes after the last whole UTF-16 code unit.
    pub trailing: Vec<u8>,
}

impl Undecodable {
    /// Number of bytes that are not text.
    pub fn byte_count(&self) -> usize {
        self.replaced.iter().flatten().map(Vec::len).sum::<usize>() + self.trailing.len()
    }
}

/// Characters a plain-text file holds that a document reads as something else (a form
/// feed becomes a page break, a vertical tab a line break): a file that had them gets
/// them back on save instead of line ends, so saving changes no byte the user did not
/// edit. Word's own Plain Text writes breaks as line ends, which a new text file does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextSpecials {
    pub form_feed: bool,
    pub vertical_tab: bool,
    pub soft_hyphen: bool,
    pub non_breaking_hyphen: bool,
}

impl TextSpecials {
    /// The special characters `text` (a decoded file) contains.
    pub fn of(text: &str) -> Self {
        Self {
            form_feed: text.contains(aw_model::CH_PAGE_BREAK),
            vertical_tab: text.contains(aw_model::CH_LINE_BREAK),
            soft_hyphen: text.contains(aw_model::CH_SOFT_HYPHEN),
            non_breaking_hyphen: text.contains(aw_model::CH_NB_HYPHEN),
        }
    }

    /// The plain-text export options that write these characters back.
    pub fn export_options(&self) -> aw_edit::PlainTextOptions {
        aw_edit::PlainTextOptions {
            page_breaks_as_form_feeds: self.form_feed,
            line_breaks_as_vertical_tabs: self.vertical_tab,
            keep_soft_hyphens: self.soft_hyphen,
            keep_non_breaking_hyphens: self.non_breaking_hyphen,
            show_hidden: false,
        }
    }
}

impl Default for TextFormat {
    /// A new text file: UTF-8, LF, ending with a line end.
    fn default() -> Self {
        Self {
            encoding: TextEncoding::Utf8,
            line_end: LineEnd::Lf,
            final_newline: true,
            specials: TextSpecials::default(),
            mixed: false,
            raw: Arc::default(),
            trailing: Vec::new(),
            legacy: None,
        }
    }
}

impl TextFormat {
    /// Bytes of the file that are not text and are written back (for the info bar).
    pub fn undecodable_bytes(&self) -> usize {
        self.raw.iter().map(|(_, n)| *n as usize).sum::<usize>() + self.trailing.len()
    }

    /// The lines of the file mix line ends (each keeps its own on save).
    pub fn mixed_line_ends(&self) -> bool {
        self.mixed
    }

    /// The encoding the file's [`aw_model::RawBytes`] are in, `None` for one that has
    /// none (every byte of Windows-1252 is a character).
    pub fn raw_encoding(&self) -> Option<aw_model::RawEncoding> {
        raw_encoding_of(self.encoding)
    }
}

/// The [`aw_model::RawEncoding`] of bytes that are not text in a file in `e`.
pub fn raw_encoding_of(e: TextEncoding) -> Option<aw_model::RawEncoding> {
    match e {
        TextEncoding::Utf8 | TextEncoding::Utf8Bom => Some(aw_model::RawEncoding::Utf8),
        TextEncoding::Utf16Le | TextEncoding::Utf16LeNoBom => Some(aw_model::RawEncoding::Utf16Le),
        TextEncoding::Utf16Be | TextEncoding::Utf16BeNoBom => Some(aw_model::RawEncoding::Utf16Be),
        TextEncoding::Utf32Le => Some(aw_model::RawEncoding::Utf32Le),
        TextEncoding::Utf32Be => Some(aw_model::RawEncoding::Utf32Be),
        TextEncoding::Windows1252 => None,
    }
}

/// A new [`aw_model::RawBytes::id`]: unique in this process, and apart from other
/// processes' (whose ids come back with AutoRecover snapshots and pasted copies).
fn next_raw_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    (u64::from(std::process::id()) << 40) | (NEXT.fetch_add(1, Ordering::Relaxed) & ((1 << 40) - 1))
}

/// A text file's bytes read as text ([`decode_text_exact`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedText {
    pub text: String,
    pub encoding: TextEncoding,
    /// What could not be read as text (shown as U+FFFD), when anything.
    pub undecodable: Option<Arc<Undecodable>>,
}

/// The format of a plain-text file's bytes (as [`decode_text`] reads them).
pub fn detect_text_format(bytes: &[u8]) -> TextFormat {
    text_format_of(&decode_text_exact(bytes))
}

/// Each line end of a decoded text, in order.
fn line_ends_of(text: &str) -> Vec<LineEnd> {
    let mut ends: Vec<LineEnd> = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' if chars.peek() == Some(&'\n') => {
                chars.next();
                ends.push(LineEnd::CrLf);
            }
            '\r' => ends.push(LineEnd::Cr),
            '\n' => ends.push(LineEnd::Lf),
            _ => {}
        }
    }
    ends
}

/// The format a decoded text file is saved in again (its byte sequences that are not
/// text are only known with its document: [`text_document`]). Its byte-order mark is
/// already off ([`decode_text_exact`]): a U+FEFF at the start of the text is a character
/// of the file (a doubled BOM), kept as such.
pub fn text_format_of(d: &DecodedText) -> TextFormat {
    let text = d.text.as_str();
    let ends = line_ends_of(text);
    TextFormat {
        encoding: d.encoding,
        line_end: dominant_line_end(text),
        final_newline: text.ends_with('\n') || text.ends_with('\r'),
        specials: TextSpecials::of(text),
        mixed: ends.iter().skip(1).any(|e| *e != ends[0]),
        raw: Arc::default(),
        trailing: d
            .undecodable
            .as_deref()
            .map(|u| u.trailing.clone())
            .unwrap_or_default(),
        legacy: None,
    }
}

/// The document of a decoded text file (one paragraph per line, as aw-docx's plain-text
/// import makes it) and its format. Each U+FFFD that stands for bytes that are not text
/// holds them ([`aw_model::RawBytes`]), and in a file that mixes line ends each
/// paragraph holds its line's own.
pub fn text_document(d: &DecodedText) -> (Document, TextFormat) {
    let mut doc = aw_docx::import_plain_text_exact(&d.text);
    let mut fmt = text_format_of(d);
    let ends = line_ends_of(&d.text);
    let replaced: &[Option<Vec<u8>>] = d.undecodable.as_deref().map_or(&[], |u| &u.replaced);
    let marks: usize = doc
        .body
        .blocks
        .iter()
        .filter_map(|b| b.as_paragraph())
        .map(|p| p.text.matches('\u{FFFD}').count())
        .sum();
    // The k-th U+FFFD of the document is the k-th of the decoded text (the import keeps
    // every one, and makes U+FFFC one too, as `replaced` counts it).
    let raw_enc = raw_encoding_of(d.encoding);
    let replaced = if marks == replaced.len() {
        replaced
    } else {
        &[]
    };
    let mut k = 0usize;
    let mut kept: Vec<(u64, u32)> = Vec::new();
    for (i, b) in doc.body.blocks.iter_mut().enumerate() {
        let Some(p) = Arc::make_mut(b).as_paragraph_mut() else {
            continue;
        };
        if fmt.mixed {
            p.line_end = ends.get(i).map(|e| e.to_model());
        }
        // All of a line's U+FFFDs in one pass (a line can hold thousands).
        let mut set: Vec<(u32, Arc<aw_model::RawBytes>)> = Vec::new();
        for (o, _) in p.text.match_indices('\u{FFFD}') {
            if let (Some(Some(bytes)), Some(encoding)) = (replaced.get(k), raw_enc) {
                let raw = aw_model::RawBytes {
                    id: next_raw_id(),
                    bytes: bytes.clone(),
                    encoding,
                };
                kept.push((raw.id, raw.bytes.len() as u32));
                set.push((o as u32, Arc::new(raw)));
            }
            k += 1;
        }
        p.set_raws(set);
    }
    fmt.raw = Arc::new(kept);
    (doc, fmt)
}

/// The line end most of `ends` are ([`dominant_line_end`]'s rule), `None` for none.
fn dominant_of(ends: &[LineEnd]) -> Option<LineEnd> {
    let count = |e: LineEnd| ends.iter().filter(|x| **x == e).count();
    [LineEnd::Lf, LineEnd::CrLf, LineEnd::Cr]
        .into_iter()
        .map(|e| (count(e), e))
        .filter(|(n, _)| *n > 0)
        .fold(None::<(usize, LineEnd)>, |best, (n, e)| match best {
            Some((m, _)) if m >= n => best,
            _ => Some((n, e)),
        })
        .map(|(_, e)| e)
}

/// The line end most lines of `text` use, as Notepad keeps a file's line ends: one stray
/// CR (a progress line in a log) or one CRLF never turns a whole LF file into a CR or
/// CRLF file. Only a line end the text uses can win; a tie goes to LF, the Linux
/// convention, when the text has LF line ends, and otherwise to CRLF over CR. Text
/// without line ends is LF.
pub fn dominant_line_end(text: &str) -> LineEnd {
    let (mut lf, mut crlf, mut cr) = (0usize, 0usize, 0usize);
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\r' if b.get(i + 1) == Some(&b'\n') => {
                crlf += 1;
                i += 1;
            }
            b'\r' => cr += 1,
            b'\n' => lf += 1,
            _ => {}
        }
        i += 1;
    }
    // Highest count first; equal counts in the order LF, CRLF, CR.
    [(lf, LineEnd::Lf), (crlf, LineEnd::CrLf), (cr, LineEnd::Cr)]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .fold(None::<(usize, LineEnd)>, |best, (n, e)| match best {
            Some((m, _)) if m >= n => best,
            _ => Some((n, e)),
        })
        .map_or(LineEnd::Lf, |(_, e)| e)
}

/// The info-bar line for a text file with characters a document can't hold (NUL and
/// other control characters, U+FFFC), so they are not lost on save without a word.
pub fn unkept_chars_message(unkept: &[char]) -> Option<String> {
    if unkept.is_empty() {
        return None;
    }
    let mut names: Vec<String> = Vec::new();
    for &c in unkept {
        let name = match c {
            '\0' => "NUL".to_owned(),
            '\u{1b}' => "ESC".to_owned(),
            '\u{7f}' => "DEL".to_owned(),
            c => format!("U+{:04X}", c as u32),
        };
        if !names.contains(&name) {
            names.push(name);
        }
        if names.len() == 3 {
            break;
        }
    }
    let n = unkept.len();
    let (count, they) = if n == 1 {
        ("1 character".to_owned(), "It is")
    } else {
        (format!("{n} characters"), "They are")
    };
    Some(format!(
        "This text file contains {count} Axentra Word can't keep ({}). {they} left out or replaced if you save the file.",
        names.join(", ")
    ))
}

/// What a save does with characters the file's encoding can't hold (a Windows-1252
/// file): Word asks before such a save (File Conversion), see [`cp1252_unencodable`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unencodable {
    /// Save the file as Unicode (UTF-8, with a BOM so it is read back right): nothing is
    /// lost.
    #[default]
    SaveAsUtf8,
    /// Keep the encoding: each character it can't hold is written as "?".
    Substitute,
}

/// Plain text (lines separated by '\n', as `Document::plain_text` gives it) written in
/// `fmt`. A character Windows-1252 cannot hold makes the file UTF-8 (with a BOM, so it is
/// read back right) instead of losing it. Text alone has no bytes behind its U+FFFDs and
/// no line ends of its own: see [`encode_marked`].
pub fn encode_text(text: &str, fmt: &TextFormat) -> Vec<u8> {
    encode_text_as(text, fmt).0
}

/// [`encode_text`], and the encoding the bytes are in: `fmt.encoding`, or UTF-8 with a
/// BOM when the text has characters Windows-1252 cannot hold.
pub fn encode_text_as(text: &str, fmt: &TextFormat) -> (Vec<u8>, TextEncoding) {
    let e = encode_text_with(text, fmt, Unencodable::SaveAsUtf8);
    (e.bytes, e.encoding)
}

/// What [`encode_marked`] wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodedText {
    pub bytes: Vec<u8>,
    pub encoding: TextEncoding,
    /// The file's format after this save (the next save starts from it).
    pub format: TextFormat,
    /// Bytes the file had for U+FFFDs that are no longer in the text (deleted or retyped).
    pub raw_dropped: usize,
    /// U+FFFDs holding bytes that could not be written as they were (they came from a
    /// file in another encoding), so they were written as U+FFFD (or "?").
    pub raw_unwritten: usize,
    /// Characters written as "?" ([`Unencodable::Substitute`]).
    pub substituted: usize,
    /// The file just written does not open again as the text it was written from (its
    /// encoding is no longer recognisable, or bytes that are not text now stand next to
    /// each other and read as a character): what to tell the user
    /// ([`reopen_differs_message`]).
    pub reopens_differently: Option<String>,
}

/// [`encode_text_as`], with what to do about characters Windows-1252 can't hold.
pub fn encode_text_with(text: &str, fmt: &TextFormat, unencodable: Unencodable) -> EncodedText {
    let marked = aw_edit::MarkedPlainText {
        text: text.to_owned(),
        raw: vec![None; text.matches('\u{FFFD}').count()],
        ends: vec![None; text.matches('\n').count()],
    };
    encode_marked(&marked, fmt, unencodable)
}

/// Write a document's plain text (as [`aw_edit::document_plain_text_marked`] gives it)
/// in `fmt`: each U+FFFD that holds the bytes it stands for is written as those bytes
/// (only into a file of the encoding they were read in: never anywhere else), every other
/// one as U+FFFD (or "?"); each line end is the paragraph's own in a file that mixes
/// them, else the file's.
pub fn encode_marked(
    m: &aw_edit::MarkedPlainText,
    fmt: &TextFormat,
    unencodable: Unencodable,
) -> EncodedText {
    let mut text = m.text.clone();
    let mut ends = m.ends.clone();
    if fmt.final_newline {
        if !text.ends_with('\n') {
            text.push('\n');
            ends.push(None);
        }
    } else if text.ends_with('\n') {
        text.pop();
        ends.pop();
    }
    let encoding = match fmt.encoding {
        TextEncoding::Windows1252
            if unencodable == Unencodable::SaveAsUtf8
                && text.chars().any(|c| cp1252_byte(c).is_none()) =>
        {
            TextEncoding::Utf8Bom
        }
        e => e,
    };
    let raw_enc = raw_encoding_of(encoding);
    let mut out: Vec<u8> = Vec::with_capacity(text.len() + 4);
    out.extend_from_slice(encoding.bom());
    let mut substituted = 0usize;
    let mut put = |out: &mut Vec<u8>, c: char| match encoding {
        TextEncoding::Utf8 | TextEncoding::Utf8Bom => {
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }
        TextEncoding::Windows1252 => out.push(cp1252_byte(c).unwrap_or_else(|| {
            substituted += 1;
            b'?'
        })),
        TextEncoding::Utf32Le => out.extend_from_slice(&(c as u32).to_le_bytes()),
        TextEncoding::Utf32Be => out.extend_from_slice(&(c as u32).to_be_bytes()),
        e => {
            let (le, _) = e.utf16().expect("a UTF-16 encoding");
            let mut buf = [0u16; 2];
            for u in c.encode_utf16(&mut buf) {
                out.extend_from_slice(&if le { u.to_le_bytes() } else { u.to_be_bytes() });
            }
        }
    };
    let (mut nl, mut mk) = (0usize, 0usize);
    let mut written_ends: Vec<LineEnd> = Vec::new();
    let mut written_raw: Vec<(u64, u32)> = Vec::new();
    let mut raw_unwritten = 0usize;
    // Whether the line being written has any character yet.
    let mut line_empty = true;
    for c in text.chars() {
        match c {
            '\n' => {
                let own = ends.get(nl).copied().flatten().map(LineEnd::of_model);
                let mut end = match own {
                    Some(e) if fmt.mixed => e,
                    _ => fmt.line_end,
                };
                // An empty line ending in LF after a line ending in CR would make the
                // two one CRLF (one line less, and the first one CRLF): it ends as
                // the line before it does.
                if end == LineEnd::Lf && line_empty && written_ends.last() == Some(&LineEnd::Cr) {
                    end = LineEnd::Cr;
                }
                for c in end.as_str().chars() {
                    put(&mut out, c);
                }
                written_ends.push(end);
                nl += 1;
                line_empty = true;
                continue;
            }
            '\u{FFFD}' => {
                match m.raw.get(mk).cloned().flatten() {
                    // The bytes this very character was read from, back where it is
                    // (only bytes that one U+FFFD of this encoding can stand for).
                    Some(r)
                        if Some(r.encoding) == raw_enc && r.encoding.is_undecodable(&r.bytes) =>
                    {
                        out.extend_from_slice(&r.bytes);
                        written_raw.push((r.id, r.bytes.len() as u32));
                    }
                    // Bytes of another encoding are never written into this file.
                    Some(_) => {
                        raw_unwritten += 1;
                        put(&mut out, c);
                    }
                    None => put(&mut out, c),
                }
                mk += 1;
            }
            c => put(&mut out, c),
        }
        line_empty = false;
    }
    if encoding.has_units() {
        out.extend_from_slice(&fmt.trailing);
    }
    // Byte sequences the file had that this save did not write (each counted once).
    let written: std::collections::HashSet<u64> = written_raw.iter().map(|(id, _)| *id).collect();
    let mut gone: std::collections::HashMap<u64, u32> = std::collections::HashMap::new();
    for (id, n) in fmt.raw.iter() {
        if !written.contains(id) {
            gone.insert(*id, *n);
        }
    }
    let raw_dropped = gone.values().map(|n| *n as usize).sum();
    let format = TextFormat {
        encoding,
        // A file that mixes line ends keeps each paragraph's own from now on (an Undo
        // can bring back a line that ended otherwise); a new line gets the one most of
        // its lines have now.
        line_end: if fmt.mixed {
            dominant_of(&written_ends).unwrap_or(fmt.line_end)
        } else {
            fmt.line_end
        },
        final_newline: fmt.final_newline,
        specials: fmt.specials,
        mixed: fmt.mixed,
        raw: Arc::new(written_raw),
        trailing: fmt.trailing.clone(),
        legacy: None,
    };
    // The text the file holds now, as it reads (a character Windows-1252 can't hold was
    // written as "?", and the note about that says so).
    let written: std::borrow::Cow<'_, str> = if encoding == TextEncoding::Windows1252 {
        text.chars()
            .map(|c| {
                if c == '\n' || cp1252_byte(c).is_some() {
                    c
                } else {
                    '?'
                }
            })
            .collect::<String>()
            .into()
    } else {
        text.as_str().into()
    };
    let reopens_differently = reopen_differs_message(&out, &written, encoding);
    EncodedText {
        bytes: out,
        encoding,
        format,
        raw_dropped,
        raw_unwritten,
        substituted,
        reopens_differently,
    }
}

/// What to tell the user when `bytes`, just written in `encoding` from `text` (lines
/// separated by '\n'), do not open again as that text: Open would read them in another
/// encoding (a UTF-8 file whose last valid multi-byte character was deleted, BOM-less
/// UTF-16 left without Latin text, a Windows-1252 file whose letters now look like
/// UTF-8), or bytes that are not text, now next to each other, read as a character
/// (a stray "\xC3" before a stray "\xA9" is "é"). `None` when the file opens as written.
pub fn reopen_differs_message(bytes: &[u8], text: &str, encoding: TextEncoding) -> Option<String> {
    let back = decode_text_exact(bytes);
    // As a document holds it: one '\n' per line end, U+FFFC as U+FFFD (the trailing
    // bytes of a UTF-16 or UTF-32 file are kept apart from the text).
    let lines = |t: &str| -> String {
        t.replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\u{FFFC}', "\u{FFFD}")
    };
    let (now, then) = (lines(text), lines(&back.text));
    if now == then {
        return None;
    }
    let read = back.encoding;
    let family = |e: TextEncoding| (raw_encoding_of(e), e == TextEncoding::Windows1252);
    if family(read) != family(encoding) {
        return Some(format!(
            "When reopened, this file will read as {} text, not {}.",
            encoding_name(read),
            encoding_name(encoding)
        ));
    }
    let (n, line) = now
        .split('\n')
        .zip(then.split('\n'))
        .enumerate()
        .find(|(_, (a, b))| a != b)
        .map(|(i, (_, b))| (i + 1, b))
        .unwrap_or((
            now.matches('\n').count().min(then.matches('\n').count()) + 1,
            "",
        ));
    let mut snippet: String = line.chars().take(40).collect();
    if line.chars().count() > 40 {
        snippet.push('\u{2026}');
    }
    let joined = now
        .split('\n')
        .nth(n - 1)
        .is_some_and(|l| l.contains('\u{FFFD}'))
        && raw_encoding_of(encoding).is_some();
    Some(if joined {
        format!(
            "When reopened, line {n} of this file will read as \"{snippet}\": bytes that aren't valid {} text are now next to each other.",
            encoding_name(encoding)
        )
    } else {
        format!("When reopened, line {n} of this file will read as \"{snippet}\".")
    })
}

/// The characters of `text` Windows-1252 cannot hold (the first few, for a message).
pub fn cp1252_unencodable(text: &str, max: usize) -> Vec<char> {
    let mut out: Vec<char> = Vec::new();
    for c in text.chars() {
        if cp1252_byte(c).is_none() && !out.contains(&c) {
            out.push(c);
            if out.len() == max {
                break;
            }
        }
    }
    out
}

/// Word's name for an encoding (File Conversion).
pub fn encoding_name(e: TextEncoding) -> &'static str {
    match e {
        TextEncoding::Utf8 | TextEncoding::Utf8Bom => "Unicode (UTF-8)",
        TextEncoding::Utf16Le | TextEncoding::Utf16LeNoBom => "Unicode",
        TextEncoding::Utf16Be | TextEncoding::Utf16BeNoBom => "Unicode (Big-Endian)",
        TextEncoding::Utf32Le => "Unicode (UTF-32)",
        TextEncoding::Utf32Be => "Unicode (UTF-32 Big-Endian)",
        TextEncoding::Windows1252 => "Western European (Windows)",
    }
}

/// The info-bar line after a save had to change a Windows-1252 file to UTF-8 (Word asks
/// in its File Conversion dialog before it saves characters an encoding can't hold).
pub fn encoding_changed_message(chars: &[char]) -> String {
    let list: String = chars
        .iter()
        .map(|c| c.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "This file is now saved as {}, because {} can't hold some of its characters ({list}). Other programs may need to be told the file is UTF-8.",
        encoding_name(TextEncoding::Utf8Bom),
        encoding_name(TextEncoding::Windows1252),
    )
}

/// The question Word asks (File Conversion) before saving `name`, a Windows-1252 file,
/// with characters that encoding can't hold (`chars`, the first few): Yes saves the file
/// as Unicode (UTF-8), No keeps the encoding and writes those characters as "?".
pub fn encoding_question(name: &str, chars: &[char]) -> (String, String) {
    let list: String = if chars.is_empty() {
        String::new()
    } else {
        let l: Vec<String> = chars.iter().map(|c| c.to_string()).collect();
        format!(" ({})", l.join(" "))
    };
    (
        "File Conversion".to_owned(),
        format!(
            "{name} is saved as {win} text, which can't hold some of the characters in it{list}.\n\n\
             Yes: save it as {utf8} instead, which keeps every character. Other programs may need to be told the file is UTF-8.\n\
             No: keep {win}; those characters are saved as \"?\".",
            win = encoding_name(TextEncoding::Windows1252),
            utf8 = encoding_name(TextEncoding::Utf8Bom),
        ),
    )
}

/// The Windows-1252 byte of a character ([`cp1252`] backwards).
fn cp1252_byte(c: char) -> Option<u8> {
    let n = c as u32;
    if n < 0x80 || (0xA0..=0xFF).contains(&n) {
        return Some(n as u8);
    }
    (0x80u8..=0x9F).find(|&b| cp1252(b) == c)
}

/// Decode text the way Notepad-style editors do: BOMs honoured, UTF-16 without a BOM
/// found by its NUL bytes, a file that is not UTF-8 read as UTF-8 when enough of its
/// non-ASCII text is, and as Windows-1252 otherwise. See [`decode_text_exact`].
pub fn decode_text(bytes: &[u8]) -> String {
    decode_text_exact(bytes).text
}

/// [`decode_text`], with the encoding found and the bytes that are not text in it (each
/// invalid sequence shows as U+FFFD; [`encode_text_as`] writes it back). A file with
/// invalid UTF-8 is still UTF-8 when it has valid multi-byte UTF-8 characters and not
/// many more invalid sequences ("café" with a stray byte, a UTF-8 file with a few Latin-1
/// lines pasted in): reading it as Windows-1252 would show "cafÃ©", and save that once
/// the file becomes UTF-8. A Latin-1 file ("caf\xe9") has no valid multi-byte sequence,
/// so it is read as Windows-1252, where every byte is a character.
pub fn decode_text_exact(bytes: &[u8]) -> DecodedText {
    // UTF-32's marks first: `FF FE 00 00` also starts like UTF-16 little-endian.
    for encoding in [TextEncoding::Utf32Le, TextEncoding::Utf32Be] {
        if let Some(rest) = bytes.strip_prefix(encoding.bom()) {
            let (text, undecodable) = utf32_lossy(rest, encoding == TextEncoding::Utf32Le);
            return DecodedText {
                text,
                encoding,
                undecodable,
            };
        }
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let (text, undecodable) = utf8_lossy(rest);
        return DecodedText {
            text,
            encoding: TextEncoding::Utf8Bom,
            undecodable,
        };
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let (text, undecodable) = utf16_lossy(rest, true);
        return DecodedText {
            text,
            encoding: TextEncoding::Utf16Le,
            undecodable,
        };
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let (text, undecodable) = utf16_lossy(rest, false);
        return DecodedText {
            text,
            encoding: TextEncoding::Utf16Be,
            undecodable,
        };
    }
    if let Some(le) = utf16_without_bom(bytes) {
        let (text, undecodable) = utf16_lossy(bytes, le);
        return DecodedText {
            text,
            encoding: if le {
                TextEncoding::Utf16LeNoBom
            } else {
                TextEncoding::Utf16BeNoBom
            },
            undecodable,
        };
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return DecodedText {
            text: s.to_owned(),
            encoding: TextEncoding::Utf8,
            undecodable: None,
        };
    }
    if mostly_utf8(bytes) {
        let (text, undecodable) = utf8_lossy(bytes);
        return DecodedText {
            text,
            encoding: TextEncoding::Utf8,
            undecodable,
        };
    }
    // Windows-1252 for the common Latin-1 range; C1 controls map to themselves.
    DecodedText {
        text: bytes.iter().map(|&b| cp1252(b)).collect(),
        encoding: TextEncoding::Windows1252,
        undecodable: None,
    }
}

/// UTF-16 without a byte-order mark, as Notepad recognises it: text of mostly Latin
/// characters has a NUL in every other byte (the high byte of each code unit), on the
/// odd bytes for little-endian and the even ones for big-endian, and almost never on the
/// others. NUL code units (padding) are left out of that count, and so is a unit whose
/// one NUL byte touches such padding: ASCII padded with NULs ("ok\n" and a NUL block,
/// fixed-width records) and UTF-32 have NULs there that say nothing about UTF-16. An
/// unpaired surrogate (`00 D8` little-endian) is not a NUL on the wrong side. The code
/// units must also read as text: a few control characters (ESC of a coloured log, a
/// stray NUL) or unpaired surrogates are fine, but not one in ten. Returns whether it is
/// little-endian.
fn utf16_without_bom(bytes: &[u8]) -> Option<bool> {
    let sample = &bytes[..bytes.len().min(16 * 1024) & !1];
    let (pairs, _) = sample.as_chunks::<2>();
    let n = pairs.iter().filter(|c| **c != [0, 0]).count();
    // Mostly text, not mostly NUL padding.
    if n < 2 || n * 4 < pairs.len() {
        return None;
    }
    let nul = |i: usize| pairs.get(i) == Some(&[0, 0]);
    let by_padding = |i: usize| (i > 0 && nul(i - 1)) || nul(i + 1);
    let surrogate = |b: u8| (0xD8..=0xDF).contains(&b);
    let (mut even, mut odd, mut even_le, mut odd_be) = (0usize, 0usize, 0usize, 0usize);
    for (i, c) in pairs.iter().enumerate() {
        match *c {
            [0, 0] => {}
            [0, hi] => {
                if !by_padding(i) {
                    even += 1;
                }
                // Read as little-endian, `00 D8` is an unpaired surrogate, not a NUL.
                if !surrogate(hi) {
                    even_le += 1;
                }
            }
            [lo, 0] => {
                if !by_padding(i) {
                    odd += 1;
                }
                if !surrogate(lo) {
                    odd_be += 1;
                }
            }
            _ => {}
        }
    }
    let mostly = |k: usize| k * 10 >= n * 4;
    let rarely = |k: usize| k * 20 <= n;
    let le = match (
        mostly(odd) && rarely(even_le),
        mostly(even) && rarely(odd_be),
    ) {
        (true, false) => true,
        (false, true) => false,
        _ => return None,
    };
    let code = pairs.iter().map(|c| {
        if le {
            u16::from_le_bytes(*c)
        } else {
            u16::from_be_bytes(*c)
        }
    });
    let decoded: Vec<Result<char, _>> = char::decode_utf16(code).collect();
    let last = decoded.len();
    let controls = decoded
        .iter()
        .filter(|r| {
            matches!(r, Ok(c) if *c != '\0'
                && c.is_control()
                && !matches!(c, '\t' | '\n' | '\r' | '\u{B}' | '\u{C}'))
        })
        .count();
    let lone = decoded
        .iter()
        .enumerate()
        .filter(|(i, r)| match r {
            // A pair cut by the end of the sample is fine.
            Err(e) => !(i + 1 == last && (0xD800..0xDC00).contains(&e.unpaired_surrogate())),
            Ok(_) => false,
        })
        .count();
    (controls * 10 < n && lone * 5 <= n && (controls + lone) * 4 < n).then_some(le)
}

/// Invalid UTF-8 that is still UTF-8: at least one valid multi-byte character of the
/// kinds UTF-8 text has, and at most three invalid sequences for each of them ("café"
/// with a stray byte, a UTF-8 file with a few Latin-1 lines pasted in).
///
/// In Windows-1252 text an accented letter before a smart quote, "…" or a no-break space
/// can form a valid UTF-8 character: "ß“" is U+07D3 (an NKo letter), "é" + no-break
/// space + "»" is U+983B (a CJK character). Such characters don't count
/// ([`likely_utf8_char`]), so "„Grüß“ für Jörg" and "« Un café »" stay Windows-1252.
fn mostly_utf8(bytes: &[u8]) -> bool {
    let (mut multi, mut invalid) = (0usize, 0usize);
    for chunk in bytes.utf8_chunks() {
        let mut prev = None;
        for c in chunk.valid().chars() {
            if c.len_utf8() > 1 && likely_utf8_char(c, prev) {
                multi += 1;
            }
            prev = Some(c);
        }
        invalid += usize::from(!chunk.invalid().is_empty());
    }
    multi > 0 && multi * 3 >= invalid
}

/// A character (after `prev`) UTF-8 text is likely to hold, unlike the ones a
/// Windows-1252 accented letter and the symbol after it make by accident
/// ([`mostly_utf8`]): not a C1 control, not Latin Extended-B or IPA (but Romanian ș ț),
/// not Syriac to NKo, and not a letter of a non-Latin script right after a Latin letter
/// (the accented letter was in a Latin word: "Gru" + "ß“", "caf" + "é »").
fn likely_utf8_char(c: char, prev: Option<char>) -> bool {
    let rare = matches!(c as u32,
        0x80..=0x9F | 0x0180..=0x0217 | 0x021C..=0x02AF | 0x0700..=0x07FF);
    let mixed_word =
        (c as u32) >= 0x0370 && c.is_alphabetic() && prev.is_some_and(|p| p.is_ascii_alphabetic());
    !rare && !mixed_word
}

/// UTF-8 with each invalid sequence read as U+FFFD, remembering its bytes.
fn utf8_lossy(bytes: &[u8]) -> (String, Option<Arc<Undecodable>>) {
    let mut text = String::with_capacity(bytes.len());
    let mut replaced = Vec::new();
    let mut any = false;
    for chunk in bytes.utf8_chunks() {
        let valid = chunk.valid();
        // U+FFFC becomes U+FFFD in the document: it is one of those U+FFFDs too.
        replaced.extend(valid.matches(['\u{FFFD}', '\u{FFFC}']).map(|_| None));
        text.push_str(valid);
        if !chunk.invalid().is_empty() {
            text.push('\u{FFFD}');
            replaced.push(Some(chunk.invalid().to_vec()));
            any = true;
        }
    }
    let undecodable = any.then(|| {
        Arc::new(Undecodable {
            replaced,
            trailing: Vec::new(),
        })
    });
    (text, undecodable)
}

/// UTF-16 with each unpaired surrogate read as U+FFFD, remembering its bytes, and an odd
/// last byte remembered.
fn utf16_lossy(rest: &[u8], le: bool) -> (String, Option<Arc<Undecodable>>) {
    let (units, tail) = rest.as_chunks::<2>();
    let units = units.iter().map(|c| {
        if le {
            u16::from_le_bytes(*c)
        } else {
            u16::from_be_bytes(*c)
        }
    });
    let mut text = String::with_capacity(rest.len() / 2);
    let mut replaced = Vec::new();
    let mut any = !tail.is_empty();
    for r in char::decode_utf16(units) {
        match r {
            Ok(c) => {
                if c == '\u{FFFD}' || c == '\u{FFFC}' {
                    replaced.push(None);
                }
                text.push(c);
            }
            Err(e) => {
                let u = e.unpaired_surrogate();
                text.push('\u{FFFD}');
                replaced.push(Some(
                    if le { u.to_le_bytes() } else { u.to_be_bytes() }.to_vec(),
                ));
                any = true;
            }
        }
    }
    let undecodable = any.then(|| {
        Arc::new(Undecodable {
            replaced,
            trailing: tail.to_vec(),
        })
    });
    (text, undecodable)
}

/// UTF-32 with each code unit that is no character read as U+FFFD, remembering its
/// bytes, and the bytes after the last whole unit remembered.
fn utf32_lossy(rest: &[u8], le: bool) -> (String, Option<Arc<Undecodable>>) {
    let (units, tail) = rest.as_chunks::<4>();
    let mut text = String::with_capacity(rest.len() / 4);
    let mut replaced = Vec::new();
    let mut any = !tail.is_empty();
    for u in units {
        let v = if le {
            u32::from_le_bytes(*u)
        } else {
            u32::from_be_bytes(*u)
        };
        match char::from_u32(v) {
            Some(c) => {
                if c == '\u{FFFD}' || c == '\u{FFFC}' {
                    replaced.push(None);
                }
                text.push(c);
            }
            None => {
                text.push('\u{FFFD}');
                replaced.push(Some(u.to_vec()));
                any = true;
            }
        }
    }
    let undecodable = any.then(|| {
        Arc::new(Undecodable {
            replaced,
            trailing: tail.to_vec(),
        })
    });
    (text, undecodable)
}

/// The info-bar line for a text file in `encoding` with `bytes` bytes that are not text
/// in it, `shown` as U+FFFD characters (`marks` of them), or `None` when it has none.
/// Starts with [`UNDECODABLE_INFO_START`].
pub fn undecodable_message(
    bytes: usize,
    marks: usize,
    shown: bool,
    encoding: TextEncoding,
) -> Option<String> {
    if bytes == 0 {
        return None;
    }
    let enc = encoding_name(encoding);
    let (count, it) = if bytes == 1 {
        ("1 byte that isn't".to_owned(), "it")
    } else {
        (format!("{bytes} bytes that aren't"), "them")
    };
    let marks = if marks == 1 {
        "that \u{FFFD} is left as it is"
    } else {
        "those \u{FFFD} characters are left as they are"
    };
    Some(if shown {
        format!(
            "{UNDECODABLE_INFO_START}{count} valid {enc} text, shown as \u{FFFD}. Saving writes {it} back unchanged as long as {marks}."
        )
    } else {
        format!(
            "{UNDECODABLE_INFO_START}{count} valid {enc} text. Saving writes {it} back unchanged."
        )
    })
}

/// The status line after a save of a text file whose U+FFFD characters standing for
/// `bytes` bytes that are not text in `encoding` were deleted or retyped: those bytes
/// are not in the file any more (Undo and saving again writes them back).
pub fn raw_dropped_message(bytes: usize, encoding: TextEncoding) -> String {
    let enc = encoding_name(encoding);
    if bytes == 1 {
        format!(
            "1 byte that wasn't valid {enc} text is no longer in the file: the \u{FFFD} that stood for it was deleted or changed. To put it back, undo that change and save again."
        )
    } else {
        format!(
            "{bytes} bytes that weren't valid {enc} text are no longer in the file: the \u{FFFD} characters that stood for them were deleted or changed. To put them back, undo those changes and save again."
        )
    }
}

/// How the info-bar line about bytes that are not text starts ([`undecodable_message`]).
pub const UNDECODABLE_INFO_START: &str = "This text file has ";

/// The [`undecodable_message`] for a text file saved in `fmt` (after a save: the bytes
/// still written back).
pub fn undecodable_message_of(fmt: &TextFormat) -> Option<String> {
    let marks = fmt.raw.len();
    undecodable_message(fmt.undecodable_bytes(), marks, marks > 0, fmt.encoding)
}

/// How the line of [`raw_unwritten_message`] starts.
pub const RAW_UNWRITTEN_INFO_START: &str = "NOT SAVED AS READ: ";

/// The status line (and info-bar line) after a save of a text file in `encoding` that
/// had `chars` U+FFFD characters standing for bytes it could not write as they were:
/// they were read from a file in another encoding (pasted from another window), and such
/// bytes are never written into this one, so each was saved as U+FFFD ("?" in a Windows
/// file) instead. Starts with [`RAW_UNWRITTEN_INFO_START`].
pub fn raw_unwritten_message(chars: usize, encoding: TextEncoding) -> String {
    let enc = encoding_name(encoding);
    let as_what = if encoding == TextEncoding::Windows1252 {
        "\"?\""
    } else {
        "\u{FFFD}"
    };
    let (what, it) = if chars == 1 {
        ("1 \u{FFFD} stands".to_owned(), "It was")
    } else {
        (format!("{chars} \u{FFFD} characters stand"), "They were")
    };
    format!(
        "{RAW_UNWRITTEN_INFO_START}{what} for bytes read from a text file in another encoding, which can't be written into this {enc} file as they were. {it} saved as {as_what}, so those bytes are not in the file."
    )
}

/// The info-bar lines for how a text file was read: bytes that are not text in its
/// encoding, and a file read as Windows-1252 (Word asks which encoding to use in its File
/// Conversion dialog; the file is saved in the encoding it was read in).
pub fn decoding_messages(d: &DecodedText) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(u) = d.undecodable.as_deref() {
        let marks = u.replaced.iter().flatten().count();
        out.extend(undecodable_message(
            u.byte_count(),
            marks,
            marks > 0,
            d.encoding,
        ));
    }
    if d.encoding == TextEncoding::Windows1252 {
        out.push(format!(
            "This text file isn't {} text. Axentra Word opened it as {} text and saves it that way.",
            encoding_name(TextEncoding::Utf8),
            encoding_name(TextEncoding::Windows1252)
        ));
    }
    out
}

fn cp1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž',
        '\u{8F}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}',
        'ž', 'Ÿ',
    ];
    match b {
        0x80..=0x9F => HIGH[(b - 0x80) as usize],
        _ => b as char,
    }
}

/// Read a .docx/.dotx/.txt file.
pub fn read_document(path: &Path) -> Result<Opened, HostError> {
    let meta = std::fs::metadata(path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            HostError::Io(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} was not found.", display_name(path)),
            ))
        } else {
            HostError::Io(e)
        }
    })?;
    if meta.is_dir() {
        return Err(HostError::Invalid(format!(
            "{} is a folder, not a document.",
            display_name(path)
        )));
    }
    if meta.len() > MAX_OPEN_BYTES {
        return Err(HostError::Invalid(format!(
            "{} is too large to open ({} MB).",
            display_name(path),
            meta.len() / (1024 * 1024)
        )));
    }
    let bytes = std::fs::read(path)?;
    read_document_bytes(path, &bytes)
}

/// [`read_document`] for `bytes` read from `path` (or from the copy of an interrupted
/// save of it): `path` decides by its extension how they are read.
pub fn read_document_bytes(path: &Path, bytes: &[u8]) -> Result<Opened, HostError> {
    let head = &bytes[..bytes.len().min(512)];
    match open_kind(path, head)? {
        OpenKind::Docx if bytes.is_empty() => Ok(Opened {
            doc: aw_model::template::new_blank_document(aw_model::template::Paper::from_locale()),
            report: ReadReport::default(),
            text_format: None,
            empty_package: true,
        }),
        OpenKind::Docx => {
            let (doc, report) = aw_docx::read_docx(bytes).map_err(docx_error)?;
            Ok(Opened {
                doc,
                report,
                text_format: None,
                empty_package: false,
            })
        }
        OpenKind::Text => {
            let decoded = decode_text_exact(bytes);
            let mut report = ReadReport::default();
            report.warnings.extend(decoding_messages(&decoded));
            report
                .warnings
                .extend(unkept_chars_message(&aw_docx::plain_text_unkept_chars(
                    &decoded.text,
                )));
            let (doc, fmt) = text_document(&decoded);
            Ok(Opened {
                doc,
                report,
                text_format: Some(fmt),
                empty_package: false,
            })
        }
    }
}

fn docx_error(e: DocxError) -> HostError {
    match e {
        DocxError::Io(e) => HostError::Io(e),
        other => HostError::Invalid(other.to_string()),
    }
}

/// The info-bar lines Word shows after opening a file like this one.
pub fn report_messages(report: &ReadReport) -> Vec<String> {
    let mut out = Vec::new();
    if report.is_compatibility_mode {
        out.push("COMPATIBILITY MODE: This document was created in an earlier version of Word. It is saved in the current format.".to_owned());
    }
    if report.has_tracked_changes {
        out.push("This document has tracked changes. Axentra Word shows them as final; edits are not tracked.".to_owned());
    }
    if report.has_comments {
        out.push(
            "This document has comments. Axentra Word keeps them but doesn't show them yet."
                .to_owned(),
        );
    }
    if report.has_unsupported_objects {
        out.push(
            "Some objects in this document can't be shown yet. They are kept when you save."
                .to_owned(),
        );
    }
    for w in &report.warnings {
        if !out.contains(w) {
            out.push(w.clone());
        }
    }
    // Word shows the macro (security) warning on top, and what happens to edits right
    // after it, so they stay visible when the bar shows only the first messages.
    out.sort_by_key(|m| message_rank(m));
    out
}

/// Info-bar order: macros, then how edits are saved (Track Changes, restrictions), then
/// the rest in the order found.
fn message_rank(m: &str) -> u8 {
    if m.contains("contains macros") {
        0
    } else if m.starts_with("Track Changes is on")
        || m.starts_with("This document restricts editing")
    {
        1
    } else {
        2
    }
}

/// The current time as W3CDTF (`2026-10-21T08:00:00Z`), as core.xml stores it.
pub fn w3cdtf_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    w3cdtf(secs)
}

/// A Unix time as W3CDTF in UTC.
pub fn w3cdtf(secs: i64) -> String {
    let d = aw_pdf::PdfDateTime::from_unix_seconds(secs);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        d.year, d.month, d.day, d.hour, d.minute, d.second
    )
}

/// The document as it is written: core properties stamped (modified, last modified
/// by, created when missing, revision + 1) and the main content type for the format.
/// Shorthand for [`prepare_save`] by format alone, for an existing document.
pub fn prepare_for_save(doc: &Document, format: SaveFormat, user: &str, now: &str) -> Document {
    let target = SaveTarget {
        kind: kind_for(None, format),
        new_document: false,
    };
    prepare_save(doc, &target, user, now, None).doc
}

/// What a save writes besides the content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveTarget {
    /// The package kind (.docx/.dotx/.docm/.dotm) the file name asks for.
    pub kind: MainKind,
    /// A document never saved before (it gets the user as its author).
    pub new_document: bool,
}

/// The package kind a save to `path` in `format` writes: a .docm/.dotm name keeps a
/// macro-enabled package (Ctrl+S on an opened .docm), anything else is a .docx or .dotx.
pub fn kind_for(path: Option<&Path>, format: SaveFormat) -> MainKind {
    let by_ext = path
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .and_then(MainKind::from_extension);
    match (format, by_ext) {
        (SaveFormat::Dotx, Some(MainKind::MacroTemplate)) => MainKind::MacroTemplate,
        (SaveFormat::Dotx, _) => MainKind::Template,
        (_, Some(k)) => k,
        _ => MainKind::Document,
    }
}

/// A document ready to write, and what preparing it changed.
pub struct Prepared {
    pub doc: Document,
    /// The VBA project was left out (a macro-enabled document saved as .docx/.dotx).
    pub macros_removed: bool,
}

/// The document as it is written to a target: core properties stamped (modified, last
/// modified by, created when missing, revision + 1; the author only for a new
/// document, as Word never rewrites another person's authorship), the main part's
/// content type for the target kind, macros only in a macro-enabled package, and the
/// cached results of PAGE/NUMPAGES/SECTIONPAGES fields updated from `layout`.
pub fn prepare_save(
    doc: &Document,
    target: &SaveTarget,
    user: &str,
    now: &str,
    layout: Option<&LayoutDoc>,
) -> Prepared {
    let mut out = doc.clone();
    let core = Arc::make_mut(&mut out.core);
    core.modified = Some(now.to_owned());
    if core.created.is_none() {
        core.created = Some(now.to_owned());
    }
    if !user.trim().is_empty() {
        core.last_modified_by = Some(user.trim().to_owned());
        if target.new_document && core.creator.as_deref().is_none_or(|c| c.trim().is_empty()) {
            core.creator = Some(user.trim().to_owned());
        }
    }
    let rev = core
        .revision
        .as_deref()
        .and_then(|r| r.trim().parse::<u64>().ok())
        .unwrap_or(0);
    core.revision = Some(rev.saturating_add(1).to_string());
    // A template or macro-enabled source saved as .docx becomes a plain document; a
    // .docm stays macro-enabled (its VBA project and the content type agree).
    aw_docx::package::set_main_kind(&mut out, target.kind);
    let macros_removed = !target.kind.macro_enabled() && aw_docx::package::remove_macros(&mut out);
    if let Some(layout) = layout {
        update_page_fields(&mut out, layout);
    }
    Prepared {
        doc: out,
        macros_removed,
    }
}

/// True when the document holds a field the paginator computes (PAGE, NUMPAGES,
/// SECTIONPAGES) anywhere, so a save should refresh their cached results.
pub fn has_page_fields(doc: &Document) -> bool {
    let mut found = false;
    for_each_story(doc, &mut |_, _, p| {
        found |= p
            .objects
            .iter()
            .any(|o| matches!(o, aw_model::InlineObject::Field { .. }));
    });
    found
}

fn for_each_story(
    doc: &Document,
    f: &mut dyn FnMut(aw_model::StoryId, &aw_model::BlockPath, &aw_model::Paragraph),
) {
    let mut stories = vec![aw_model::StoryId::Body];
    stories.extend(
        (0..doc.headers_footers.len())
            .map(|i| aw_model::StoryId::HeaderFooter(aw_model::HfId(i as u32))),
    );
    stories.extend(
        doc.footnotes
            .iter()
            .map(|n| aw_model::StoryId::Footnote(n.id)),
    );
    stories.extend(
        doc.endnotes
            .iter()
            .map(|n| aw_model::StoryId::Endnote(n.id)),
    );
    for s in stories {
        let Some(st) = doc.story(s) else { continue };
        for path in st.paragraph_paths() {
            if let Some(p) = st.paragraph(&path) {
                f(s, &path, p);
            }
        }
    }
}

/// Store what PAGE, NUMPAGES and SECTIONPAGES show as their cached results, so file
/// previewers and indexers that read cached results see the right numbers: each field
/// takes its values from the first page that shows its paragraph (a header's fields
/// from the first page using that header).
pub fn update_page_fields(doc: &mut Document, layout: &LayoutDoc) {
    use aw_model::{FieldKind, InlineObject};
    if layout.pages.is_empty() || !has_page_fields(doc) {
        return;
    }
    let total = layout.pages.len() as u32;
    let mut per_section: std::collections::HashMap<usize, u32> = std::collections::HashMap::new();
    for p in &layout.pages {
        *per_section.entry(p.section).or_insert(0) += 1;
    }
    let sections: Vec<aw_model::SectionProps> =
        doc.sections().into_iter().map(|(_, s)| s.clone()).collect();
    // First page each paragraph appears on.
    let mut first: std::collections::HashMap<(aw_model::StoryId, aw_model::BlockPath), usize> =
        std::collections::HashMap::new();
    for (i, page) in layout.pages.iter().enumerate() {
        for l in &page.lines {
            first.entry((l.story, l.path.clone())).or_insert(i);
        }
    }
    // (story, paragraph, [(object index, new cached result)])
    type Update = (aw_model::StoryId, aw_model::BlockPath, Vec<(usize, String)>);
    let mut updates: Vec<Update> = Vec::new();
    for_each_story(doc, &mut |story, path, p| {
        let Some(&pi) = first.get(&(story, path.clone())) else {
            return;
        };
        let page = &layout.pages[pi];
        let fmt = sections
            .get(page.section)
            .and_then(|s| s.page_numbering.fmt.clone());
        let mut changes = Vec::new();
        for (k, o) in p.objects.iter().enumerate() {
            if let InlineObject::Field {
                kind,
                instr,
                cached,
                ..
            } = o
            {
                let value = match kind {
                    FieldKind::Page => {
                        aw_model::format_field_number(page.number.max(1), instr, fmt.as_deref())
                    }
                    FieldKind::NumPages => aw_model::format_field_number(total, instr, None),
                    FieldKind::SectionPages => aw_model::format_field_number(
                        per_section.get(&page.section).copied().unwrap_or(1),
                        instr,
                        None,
                    ),
                };
                if *cached != value {
                    changes.push((k, value));
                }
            }
        }
        if !changes.is_empty() {
            updates.push((story, path.clone(), changes));
        }
    });
    for (story, path, changes) in updates {
        if let Some(p) = doc.paragraph_mut(story, &path) {
            for (k, value) in changes {
                if let Some(InlineObject::Field { cached, .. }) = p.objects.get_mut(k) {
                    *cached = value;
                }
            }
        }
    }
}

/// What to ask before saving `doc` to `path` in `format` (Word's format warnings).
pub fn save_check(doc: &Document, path: &Path, format: SaveFormat) -> Option<SaveCheck> {
    save_check_as(doc, path, format, None)
}

/// [`save_check`] for a document opened from a text file written in `text`.
pub fn save_check_as(
    doc: &Document,
    path: &Path,
    format: SaveFormat,
    text: Option<&TextFormat>,
) -> Option<SaveCheck> {
    match format {
        SaveFormat::Txt => {
            let specials = text.map(|t| t.specials).unwrap_or_default();
            plain_text_loses_content_as(doc, &specials).then_some(SaveCheck::PlainTextLosesContent)
        }
        SaveFormat::Docx | SaveFormat::Dotx => (!kind_for(Some(path), format).macro_enabled()
            && aw_docx::package::has_macros(doc))
        .then_some(SaveCheck::MacrosNotSaved),
        SaveFormat::Pdf => None,
    }
}

/// True when saving `doc` as plain text would lose something a plain-text file can't
/// hold (Word asks before it saves such a document as text): formatting, styles,
/// pictures, tables, fields, links, bookmarks, comments, headers and footers, notes,
/// page setup. A document whose text alone reproduces it saves without asking.
pub fn plain_text_loses_content(doc: &Document) -> bool {
    plain_text_loses_content_as(doc, &TextSpecials::default())
}

/// [`plain_text_loses_content`] for a file that writes `specials` back as themselves
/// (a page break of a text file with form feeds is not lost).
pub fn plain_text_loses_content_as(doc: &Document, specials: &TextSpecials) -> bool {
    use aw_model::Block;
    let back = aw_docx::import_plain_text_exact(&plain_text_of(doc, specials));
    let norm = |b: &Block| -> Option<Block> {
        match b {
            Block::Paragraph(p) => {
                let mut p = p.clone();
                p.attrs.clear();
                // What the paragraph keeps of the text file (its line end, the bytes of
                // its U+FFFDs) is written back by a text save, not lost.
                p.strip_text_file_identity();
                p.normalize();
                Some(Block::Paragraph(p))
            }
            _ => None,
        }
    };
    let blocks =
        |d: &Document| -> Option<Vec<Block>> { d.body.blocks.iter().map(|b| norm(b)).collect() };
    let (Some(a), Some(b)) = (blocks(doc), blocks(&back)) else {
        return true;
    };
    let empty_story = |s: &aw_model::Story| {
        s.blocks.iter().all(|b| {
            b.as_paragraph()
                .is_some_and(|p| p.is_empty() && p.objects.is_empty())
        })
    };
    a != b
        || !doc.headers_footers.iter().all(|h| empty_story(&h.story))
        || doc
            .footnotes
            .iter()
            .chain(doc.endnotes.iter())
            .any(|n| n.special.is_none())
        || doc.final_section != back.final_section
        || *doc.styles != *back.styles
        || *doc.numbering != *back.numbering
}

/// The text Save As Plain Text writes for `doc` (line ends '\n'): what the final view
/// shows, by the text clipboard's rules (no tracked deletions, moved-from or hidden
/// text; list numbers as text), with `specials` written back as themselves.
pub fn plain_text_of(doc: &Document, specials: &TextSpecials) -> String {
    aw_edit::document_plain_text(doc, &specials.export_options())
}

/// Bytes of the document in `format` (not PDF: that needs a layout). Plain text is
/// UTF-8 with LF line ends. A .docx keeps what the document holds of the text file it
/// came from (AutoRecover snapshots: Document Recovery gives it back); a .docx the user
/// saves ([`encode_report_with`]) does not.
pub fn encode(doc: &Document, format: SaveFormat) -> Result<Vec<u8>, HostError> {
    match format {
        SaveFormat::Docx | SaveFormat::Dotx => aw_docx::write_docx(doc).map_err(docx_error),
        _ => encode_as(doc, format, None),
    }
}

/// [`encode`], with plain text written in `text` (the format the file was opened in).
pub fn encode_as(
    doc: &Document,
    format: SaveFormat,
    text: Option<&TextFormat>,
) -> Result<Vec<u8>, HostError> {
    encode_report(doc, format, text).map(|e| e.bytes)
}

/// What [`encode_report`] wrote.
pub struct Encoded {
    pub bytes: Vec<u8>,
    /// Plain text whose encoding had to change (a Windows-1252 file now holding
    /// characters Windows-1252 can't): the new encoding, and the first such characters.
    pub encoding_changed: Option<(TextEncoding, Vec<char>)>,
    /// Plain text: the format the file is in now (the next save writes the same, and
    /// starts from the line ends and bytes this one wrote).
    pub text_format: Option<TextFormat>,
    /// Plain text: bytes the file had for U+FFFD characters that are no longer there
    /// (deleted or retyped), so the file no longer has them.
    pub raw_dropped: usize,
    /// Plain text: U+FFFD characters whose bytes could not be written as they were
    /// ([`raw_unwritten_message`]).
    pub raw_unwritten: usize,
    /// Plain text: characters written as "?" (kept in Windows-1252 as asked).
    pub substituted: usize,
    /// Plain text: the file would not open again as what it was written from
    /// ([`reopen_differs_message`]).
    pub reopens_differently: Option<String>,
}

/// [`encode_as`], saying when a plain-text file had to change its encoding. Characters
/// Windows-1252 can't hold make the file UTF-8; [`encode_report_with`] says otherwise.
pub fn encode_report(
    doc: &Document,
    format: SaveFormat,
    text: Option<&TextFormat>,
) -> Result<Encoded, HostError> {
    encode_report_with(doc, format, text, Unencodable::SaveAsUtf8)
}

/// [`encode_report`], with what to do about characters the text file's encoding can't
/// hold (the user's answer to the File Conversion question).
pub fn encode_report_with(
    doc: &Document,
    format: SaveFormat,
    text: Option<&TextFormat>,
    unencodable: Unencodable,
) -> Result<Encoded, HostError> {
    match format {
        SaveFormat::Docx | SaveFormat::Dotx => {
            // Word writes a U+FFFD as U+FFFD: what the document keeps of a text file it
            // came from is not part of a Word document.
            let bytes = if doc.has_text_file_identity() {
                let mut plain = doc.clone();
                plain.strip_text_file_identity();
                aw_docx::write_docx(&plain)
            } else {
                aw_docx::write_docx(doc)
            }
            .map_err(docx_error)?;
            Ok(Encoded {
                bytes,
                encoding_changed: None,
                text_format: None,
                raw_dropped: 0,
                raw_unwritten: 0,
                substituted: 0,
                reopens_differently: None,
            })
        }
        SaveFormat::Txt => {
            let fmt = text.cloned().unwrap_or_default();
            let marked = aw_edit::document_plain_text_marked(doc, &fmt.specials.export_options());
            let e = encode_marked(&marked, &fmt, unencodable);
            let encoding_changed = (e.encoding != fmt.encoding)
                .then(|| (e.encoding, cp1252_unencodable(&marked.text, 5)));
            Ok(Encoded {
                bytes: e.bytes,
                encoding_changed,
                text_format: Some(e.format),
                raw_dropped: e.raw_dropped,
                raw_unwritten: e.raw_unwritten,
                substituted: e.substituted,
                reopens_differently: e.reopens_differently,
            })
        }
        SaveFormat::Pdf => Err(HostError::Unsupported(
            "PDF is written with Export > Create PDF.".into(),
        )),
    }
}

/// The characters (the first few) of `doc` that a save as plain text in `fmt` can't
/// write in its encoding (a Windows-1252 file): Word asks before such a save.
pub fn text_unencodable(doc: &Document, fmt: &TextFormat) -> Vec<char> {
    if fmt.encoding != TextEncoding::Windows1252 {
        return Vec::new();
    }
    cp1252_unencodable(&plain_text_of(doc, &fmt.specials), 5)
}

/// Write `bytes` to `path` atomically (temporary file, fsync, rename). A symbolic link is
/// saved through to its target. A read-only file is never replaced: the rename would
/// only need a writable folder and would ignore the file's own write protection.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), HostError> {
    if path.is_dir() {
        return Err(HostError::Invalid(format!(
            "{} is a folder.",
            path.display()
        )));
    }
    if crate::paths::is_read_only_file(path) {
        return Err(HostError::Invalid(read_only_message(path)));
    }
    crate::paths::write_document_atomic(path, bytes).map_err(|e| write_error(path, e))
}

/// A failed write in Word's words: the folder that refused it and what to do, instead
/// of the bare system error ("Permission denied (os error 13)").
pub fn write_error(path: &Path, e: io::Error) -> HostError {
    let target = crate::paths::resolve_symlinks(path);
    let folder = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| ".".to_owned());
    let elsewhere = "To keep your changes, save the document in a different folder with Save As.";
    let msg = match e.raw_os_error() {
        Some(libc::EACCES | libc::EPERM) => {
            format!("You don't have permission to save in this location ({folder}). {elsewhere}")
        }
        Some(libc::EROFS) => {
            format!("The folder {folder} is on a disk that can't be written to. {elsewhere}")
        }
        Some(libc::ENOSPC | libc::EDQUOT) => format!(
            "There isn't enough disk space to save {} in {folder}. Free some space, or save the document in a different location.",
            display_name(path)
        ),
        Some(libc::ENOENT) => format!("The folder {folder} doesn't exist. {elsewhere}"),
        Some(libc::ENAMETOOLONG) => format!(
            "The file name {} is too long. Save the document with a shorter name with Save As.",
            display_name(path)
        ),
        _ => return HostError::Io(e),
    };
    HostError::Invalid(msg)
}

/// What Word says about saving over a read-only file.
pub fn read_only_message(path: &Path) -> String {
    format!(
        "{} is read-only. To keep your changes, save the document with a new name or in a different location.",
        display_name(path)
    )
}

/// The info-bar line of a document opened from a read-only file.
pub const READ_ONLY_INFO: &str = "READ-ONLY: This file is read-only. To keep your changes, save the document with a new name or in a different location.";

/// The info-bar line of a document whose last save was cut off (see
/// [`crate::paths::interrupted_save`]): the version being saved is opened instead.
pub const INTERRUPTED_SAVE_INFO: &str = "SAVE INTERRUPTED: Axentra Word stopped while it was saving this document, so the file itself may be incomplete. This is the version that was being saved. Save it to finish saving, or close without saving to leave the file as it is.";

/// The info-bar line of the copy of an interrupted save of `path` whose file has changed
/// since that save began (it was half written, or saved again later): the copy opens as
/// a separate document, and only Save As writes it.
pub fn interrupted_save_changed_info(path: &Path) -> String {
    let folder = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .map(|d| format!(" in {}", d.display()))
        .unwrap_or_default();
    format!(
        "SAVE INTERRUPTED: Axentra Word stopped while it was saving {name}, and the file has changed since then, so it is left as it is. This is the version that was being saved, opened as a separate document. To keep it, save it with Save As (to replace {name}, choose that file{folder}); to discard it, close it without saving.",
        name = display_name(path)
    )
}

/// The info-bar line of an unsaved document opened from the AutoRecover folder.
pub const RECOVERED_UNSAVED_INFO: &str = "RECOVERED UNSAVED FILE: This is a recovered file that is temporarily stored on your computer and deleted after a few days. Save it to keep it.";

/// True when `path` is a file directly inside the AutoRecover folder `dir` (snapshots and
/// the copies kept of documents closed without saving, which are deleted after
/// [`KEEP_UNSAVED_DAYS`]). Symbolic links and `..` are resolved before comparing.
pub fn in_autorecover_dir(path: &Path, dir: Option<&Path>) -> bool {
    let Some(dir) = dir else {
        return false;
    };
    let canon = |p: &Path| std::fs::canonicalize(p).ok();
    let parent = crate::paths::resolve_symlinks(path).parent().and_then(|p| {
        canon(if p.as_os_str().is_empty() {
            Path::new(".")
        } else {
            p
        })
    });
    parent.is_some() && parent == canon(dir)
}

/// Why a document may not be saved to `path` (the AutoRecover folder: its files are
/// temporary and deleted after a few days), if it may not.
pub fn save_refusal(path: &Path, autorecover_dir: Option<&Path>) -> Option<String> {
    in_autorecover_dir(path, autorecover_dir).then(|| {
        "The AutoRecover folder only holds temporary copies, which are deleted after a few days. Save the document in another folder.".to_owned()
    })
}

// ---------------------------------------------------------------------------------------
// Page ranges
// ---------------------------------------------------------------------------------------

/// Parse Word's Pages box ("1-3, 5, p1s2, p1s2-p3s2") into 1-based absolute page
/// ranges, validated against the layout. Sections count from 1 like Word's `sN`.
pub fn parse_page_ranges(spec: &str, layout: &LayoutDoc) -> Result<Vec<(u32, u32)>, String> {
    let pages = layout.pages.len() as u32;
    let page_of = |tok: &str| -> Result<u32, String> {
        let tok = tok.trim();
        let lower = tok.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix('p') {
            // pNsM: page N of section M (the page's displayed number within the section).
            let (n, s) = rest
                .split_once('s')
                .ok_or_else(|| format!("\"{tok}\" is not a valid page."))?;
            let n: u32 = n
                .parse()
                .map_err(|_| format!("\"{tok}\" is not a valid page."))?;
            let s: usize = s
                .parse()
                .map_err(|_| format!("\"{tok}\" is not a valid page."))?;
            layout
                .pages
                .iter()
                .position(|p| p.section + 1 == s && p.number == n)
                .map(|i| i as u32 + 1)
                .ok_or_else(|| format!("Page {n} of section {s} doesn't exist."))
        } else {
            let n: u32 = lower
                .parse()
                .map_err(|_| format!("\"{tok}\" is not a valid page number."))?;
            if n == 0 || n > pages {
                return Err(format!(
                    "The document has {pages} page{}; page {n} doesn't exist.",
                    if pages == 1 { "" } else { "s" }
                ));
            }
            Ok(n)
        }
    };
    let mut out = Vec::new();
    for part in spec.split([',', ';']) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (
                page_of(a)?,
                if b.trim().is_empty() {
                    pages
                } else {
                    page_of(b)?
                },
            ),
            None => {
                let p = page_of(part)?;
                (p, p)
            }
        };
        out.push((a.min(b), a.max(b)));
    }
    if out.is_empty() {
        return Err(
            "Enter page numbers and/or page ranges separated by commas, for example 1,3,5-12."
                .into(),
        );
    }
    Ok(out)
}

/// `1-3,5` for `lp -o page-ranges=`.
pub fn ranges_to_cups(ranges: &[(u32, u32)]) -> String {
    ranges
        .iter()
        .map(|&(a, b)| {
            if a == b {
                a.to_string()
            } else {
                format!("{a}-{b}")
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// The 0-based inclusive range aw-pdf exports for a print/export range. Several ranges
/// export their envelope (aw-pdf writes one range).
pub fn pdf_pages(
    range: &PrintRange,
    layout: &LayoutDoc,
    caret_page: usize,
    selection_pages: (usize, usize),
) -> Result<Option<(usize, usize)>, String> {
    Ok(match range {
        PrintRange::All => None,
        PrintRange::CurrentPage => Some((caret_page, caret_page)),
        PrintRange::Selection => Some(selection_pages),
        PrintRange::Custom(spec) => {
            let r = parse_page_ranges(spec, layout)?;
            let lo = r.iter().map(|x| x.0).min().unwrap_or(1);
            let hi = r.iter().map(|x| x.1).max().unwrap_or(1);
            Some((lo as usize - 1, hi as usize - 1))
        }
    })
}

// ---------------------------------------------------------------------------------------
// Printing
// ---------------------------------------------------------------------------------------

/// The spool file for print job `n` of this process.
pub fn print_file_path(runtime_dir: &Path, n: u32) -> PathBuf {
    runtime_dir.join(format!("print-{}-{n}.pdf", std::process::id()))
}

/// Arguments for `lp` (explicit argument vector, never a shell). `ranges` are 1-based
/// pages of the spooled PDF; `None` prints every page.
pub fn lp_args(
    settings: &PrintSettings,
    file: &Path,
    title: &str,
    ranges: Option<&[(u32, u32)]>,
) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::new();
    if let Some(dest) = settings.printer.as_deref().filter(|d| !d.trim().is_empty()) {
        a.push("-d".into());
        a.push(dest.trim().into());
    }
    let copies = settings.copies.clamp(1, 999);
    a.push("-n".into());
    a.push(copies.to_string().into());
    if let Some(r) = ranges.filter(|r| !r.is_empty()) {
        a.push("-o".into());
        a.push(format!("page-ranges={}", ranges_to_cups(r)).into());
    }
    let sides = match settings.sides {
        PrintSides::OneSided => "one-sided",
        PrintSides::BothSidesLongEdge => "two-sided-long-edge",
        PrintSides::BothSidesShortEdge => "two-sided-short-edge",
    };
    a.push("-o".into());
    a.push(format!("sides={sides}").into());
    if copies > 1 {
        a.push("-o".into());
        a.push(format!("collate={}", settings.collated).into());
    }
    if matches!(settings.pages_per_sheet, 2 | 4 | 6 | 9 | 16) {
        a.push("-o".into());
        a.push(format!("number-up={}", settings.pages_per_sheet).into());
    }
    if settings.orientation == Orientation::Landscape {
        a.push("-o".into());
        a.push("orientation-requested=4".into());
    }
    let title: String = title
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    if !title.is_empty() {
        a.push("-t".into());
        a.push(title.into());
    }
    // `--` so a file name can never be read as an option.
    a.push("--".into());
    a.push(file.as_os_str().to_owned());
    a
}

/// Run `lp` with `args`, waiting at most `timeout`.
pub fn run_lp(args: &[OsString], timeout: Duration) -> Result<(), HostError> {
    let mut child = Command::new("lp")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                HostError::Unsupported(
                    "Printing needs CUPS (the lp command), which is not installed. Use File > Export > Create PDF instead.".into(),
                )
            } else {
                HostError::Io(e)
            }
        })?;
    let t = Instant::now();
    loop {
        match child.try_wait()? {
            Some(status) => {
                if status.success() {
                    return Ok(());
                }
                let mut err = String::new();
                if let Some(mut s) = child.stderr.take() {
                    use std::io::Read as _;
                    let _ = s.read_to_string(&mut err);
                }
                return Err(HostError::Invalid(format!(
                    "The printer didn't accept the document: {}",
                    err.trim()
                )));
            }
            None if t.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(HostError::Invalid(PRINT_SYSTEM_NOT_ANSWERING.into()));
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// The message when there is nowhere to print.
pub const NO_PRINTERS: &str = "No printers are installed. Add a printer in Settings > Printers, or use File > Export > Create PDF to save a PDF instead.";

/// The message when the print system (CUPS) does not answer in time.
pub const PRINT_SYSTEM_NOT_ANSWERING: &str = "The print system did not answer. Check that CUPS is running and the print server can be reached, or use File > Export > Create PDF to save a PDF instead.";

// ---------------------------------------------------------------------------------------
// AutoRecover and Document Recovery
// ---------------------------------------------------------------------------------------

/// The sidecar written next to each AutoRecover snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecoverMeta {
    pub original_path: Option<PathBuf>,
    pub saved_at: String,
    pub pid: u32,
    pub title: String,
}

/// A snapshot left by a window that is gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoverItem {
    pub docx: PathBuf,
    pub json: PathBuf,
    pub meta: RecoverMeta,
}

/// A unique id for this window's snapshots (time, pid and a counter; no uuid crate).
pub fn session_id() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!(
        "{:x}-{:x}-{:x}",
        nanos,
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

/// `<dir>/<id>.docx` and `<dir>/<id>.json`.
pub fn autorecover_paths(dir: &Path, id: &str) -> (PathBuf, PathBuf) {
    (
        dir.join(format!("{id}.docx")),
        dir.join(format!("{id}.json")),
    )
}

/// Which run of a process wrote a sidecar: the boot it ran in and its start time, so a
/// pid that now belongs to another process (after a reboot, or reused) is not taken for
/// the window that wrote the snapshot. Stored beside [`RecoverMeta`]'s fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessStamp {
    /// `/proc/sys/kernel/random/boot_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot_id: Option<String>,
    /// The process's start time (`/proc/<pid>/stat` field 22, clock ticks after boot).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid_start: Option<u64>,
}

impl ProcessStamp {
    /// The stamp of the running process `pid` (this boot).
    pub fn of(pid: u32) -> Self {
        Self {
            boot_id: boot_id(),
            pid_start: process_start(pid),
        }
    }
}

/// This boot's id.
pub fn boot_id() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// When process `pid` started (clock ticks after boot), if it exists.
pub fn process_start(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name (field 2) may hold spaces and parentheses: count after the last
    // ')'. The fields there start at field 3 (state); the start time is field 22.
    stat.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()
}

/// When process `pid` started, as a wall-clock time (the boot time from `/proc/stat` plus
/// its start in clock ticks), if it exists.
pub fn process_started_at(pid: u32) -> Option<SystemTime> {
    let ticks = process_start(pid)?;
    let stat = std::fs::read_to_string("/proc/stat").ok()?;
    let boot: u64 = stat
        .lines()
        .find_map(|l| l.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()?;
    // SAFETY: sysconf only reads a configuration value.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let hz = u64::try_from(hz).ok().filter(|h| *h > 0)?;
    let ms = ticks.checked_mul(1000)? / hz;
    Some(UNIX_EPOCH + Duration::from_secs(boot) + Duration::from_millis(ms))
}

#[derive(Serialize)]
struct SidecarOut<'a> {
    #[serde(flatten)]
    meta: &'a RecoverMeta,
    #[serde(flatten)]
    stamp: ProcessStamp,
}

#[derive(Deserialize)]
struct SidecarIn {
    #[serde(flatten)]
    meta: RecoverMeta,
    #[serde(flatten)]
    stamp: ProcessStamp,
}

/// A sidecar's JSON: `meta` and the stamp of the process it names.
fn sidecar_json(meta: &RecoverMeta) -> io::Result<Vec<u8>> {
    let out = SidecarOut {
        meta,
        stamp: ProcessStamp::of(meta.pid),
    };
    serde_json::to_vec_pretty(&out).map_err(io::Error::other)
}

/// Read a sidecar (at most 64 KiB).
fn read_sidecar(json: &Path) -> Option<SidecarIn> {
    let bytes = std::fs::read(json).ok().filter(|b| b.len() <= 64 * 1024)?;
    serde_json::from_slice::<SidecarIn>(&bytes).ok()
}

/// Write one snapshot (the .docx first, then the sidecar that makes it recoverable). A
/// snapshot replacing one this process wrote keeps the file the document came from
/// when the window no longer knows it (a recovered document is unsaved, but Document
/// Recovery still names its file after a second crash).
pub fn write_autorecover(
    dir: &Path,
    id: &str,
    docx: &[u8],
    meta: &RecoverMeta,
) -> io::Result<(PathBuf, PathBuf)> {
    crate::paths::ensure_dir(dir)?;
    let (d, j) = autorecover_paths(dir, id);
    let mut meta = meta.clone();
    // Only from this very process: the same pid in another boot, or another process
    // that got it later, is someone else.
    if meta.original_path.is_none()
        && let Some(prev) = read_sidecar(&j)
        && prev.meta.pid == meta.pid
        && (prev.stamp == ProcessStamp::default() || prev.stamp == ProcessStamp::of(meta.pid))
    {
        meta.original_path = prev.meta.original_path;
    }
    crate::paths::write_atomic(&d, docx)?;
    crate::paths::write_atomic(&j, &sidecar_json(&meta)?)?;
    Ok((d, j))
}

/// Rewrite a snapshot's sidecar (a window taking a recovered snapshot over records its
/// own process, so the snapshot is not offered while it runs).
pub fn adopt_autorecover(json: &Path, meta: &RecoverMeta) -> io::Result<()> {
    crate::paths::write_atomic(json, &sidecar_json(meta)?)
}

/// Where the text format of a window's document is kept beside its AutoRecover
/// snapshots (`<dir>/<id>.textformat`): a snapshot is a .docx, so a document opened from
/// a text file would otherwise come back from Document Recovery as UTF-8 with LF line
/// ends, and be saved over its file that way.
pub fn text_record_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.textformat"))
}

/// The file beside the AutoRecover folder that holds this user's key for what a text
/// file's characters stand for ([`text_identity_key`]).
pub const TEXT_IDENTITY_KEY: &str = "text-identity.key";

/// The key every Axentra Word window of this user signs what a document keeps of a text
/// file with (each U+FFFD's bytes, each line's own line end) when it writes it into its
/// own packages: a copy on the clipboard, an AutoRecover snapshot. A copy pastes, and a
/// snapshot opens, in another window with what it kept, while a .docx or a clipboard
/// copy made anywhere else can't hand a save bytes it never read (see aw-docx's
/// `read_docx`). Kept in [`TEXT_IDENTITY_KEY`] in the folder of `autorecover_dir`
/// (readable by this user only), made the first time: written whole under a temporary
/// name and then linked into place, so windows starting together all end up with the
/// same one and none ever reads half a key.
pub fn text_identity_key(autorecover_dir: &Path) -> io::Result<[u8; 16]> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let dir = autorecover_dir.parent().unwrap_or(autorecover_dir);
    let path = dir.join(TEXT_IDENTITY_KEY);
    let read = |p: &Path| -> io::Result<Option<[u8; 16]>> {
        match std::fs::read(p) {
            Ok(b) => Ok(<[u8; 16]>::try_from(b.as_slice()).ok()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    };
    let present = path.exists();
    if let Some(k) = read(&path)? {
        return Ok(k);
    }
    crate::paths::ensure_dir(dir)?;
    let key = aw_docx::random_key();
    if present {
        // Damaged (not 16 bytes): a new one, in place.
        crate::paths::write_atomic(&path, &key)?;
        return Ok(key);
    }
    let tmp = dir.join(format!(".{TEXT_IDENTITY_KEY}.{}.tmp", std::process::id()));
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(&key)?;
        f.sync_all()?;
    }
    let linked = std::fs::hard_link(&tmp, &path);
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(key),
        // Another window made it first: that one.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            read(&path)?.ok_or_else(|| io::Error::other("the key file is damaged"))
        }
        Err(e) => Err(e),
    }
}

/// Sign with this user's [`text_identity_key`] from now on (a window that can't read
/// or make it keeps its own: its copies then paste without the bytes behind their
/// U+FFFDs in other windows).
pub fn use_text_identity_key(autorecover_dir: &Path) {
    match text_identity_key(autorecover_dir) {
        Ok(k) => aw_docx::set_text_identity_key(k),
        Err(e) => log::warn!(
            "text file key in {}: {e}",
            autorecover_dir
                .parent()
                .unwrap_or(autorecover_dir)
                .display()
        ),
    }
}

/// A text file's format as kept beside its window's AutoRecover snapshots. What only
/// the bytes say (each U+FFFD's bytes, each line's own line end) is in the snapshot
/// itself, with the characters it belongs to (see aw-docx's `read_docx`).
#[derive(Serialize, Deserialize)]
struct TextRecord {
    encoding: String,
    line_end: String,
    final_newline: bool,
    specials: [bool; 4],
    #[serde(default)]
    trailing: Vec<u8>,
    /// The file mixes line ends.
    #[serde(default)]
    mixed: bool,
    /// `TextFormat::raw`: `[id, length]` of each byte sequence the file holds.
    #[serde(default)]
    raw: Vec<(u64, u32)>,
    /// Earlier versions (0.1.0-1, 0.1.0-2) kept the text with its line ends and the
    /// bytes of its U+FFFDs here, not in the snapshot (`TextFormat::legacy`). Written
    /// back only while a recovered window has not put it into its document yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    memory: Option<LegacyMemoryRecord>,
    /// The window that keeps it (a record whose window is gone and that has no
    /// snapshot is removed by [`find_recoverable`]).
    #[serde(default)]
    pid: u32,
    #[serde(default, flatten)]
    stamp: ProcessStamp,
}

/// [`LegacyTextMemory`] as a record holds it.
#[derive(Serialize, Deserialize)]
struct LegacyMemoryRecord {
    #[serde(default)]
    text: Option<String>,
    /// One letter per line end when they were mixed.
    #[serde(default)]
    ends: Option<String>,
    #[serde(default)]
    raw: Vec<Option<Vec<u8>>>,
}

fn encoding_key(e: TextEncoding) -> &'static str {
    match e {
        TextEncoding::Utf8 => "utf-8",
        TextEncoding::Utf8Bom => "utf-8-bom",
        TextEncoding::Utf16Le => "utf-16le-bom",
        TextEncoding::Utf16Be => "utf-16be-bom",
        TextEncoding::Utf16LeNoBom => "utf-16le",
        TextEncoding::Utf16BeNoBom => "utf-16be",
        TextEncoding::Utf32Le => "utf-32le-bom",
        TextEncoding::Utf32Be => "utf-32be-bom",
        TextEncoding::Windows1252 => "windows-1252",
    }
}

fn line_end_key(e: LineEnd) -> char {
    match e {
        LineEnd::Lf => 'n',
        LineEnd::Cr => 'r',
        LineEnd::CrLf => 'c',
    }
}

fn line_end_of(c: char) -> Option<LineEnd> {
    match c {
        'n' => Some(LineEnd::Lf),
        'r' => Some(LineEnd::Cr),
        'c' => Some(LineEnd::CrLf),
        _ => None,
    }
}

/// Keep `fmt` as the text format of the window whose AutoRecover id is `id`.
pub fn write_text_record(dir: &Path, id: &str, fmt: &TextFormat) -> io::Result<PathBuf> {
    crate::paths::ensure_dir(dir)?;
    let s = fmt.specials;
    let record = TextRecord {
        encoding: encoding_key(fmt.encoding).to_owned(),
        line_end: line_end_key(fmt.line_end).to_string(),
        final_newline: fmt.final_newline,
        specials: [
            s.form_feed,
            s.vertical_tab,
            s.soft_hyphen,
            s.non_breaking_hyphen,
        ],
        trailing: fmt.trailing.clone(),
        mixed: fmt.mixed,
        raw: fmt.raw.as_ref().clone(),
        memory: fmt.legacy.as_deref().map(|m| LegacyMemoryRecord {
            text: Some(m.text.clone()),
            ends: m.ends.clone(),
            raw: m.raw.clone(),
        }),
        pid: std::process::id(),
        stamp: ProcessStamp::of(std::process::id()),
    };
    let path = text_record_path(dir, id);
    crate::paths::write_atomic(
        &path,
        &serde_json::to_vec(&record).map_err(io::Error::other)?,
    )?;
    Ok(path)
}

/// The text format kept for AutoRecover id `id` ([`write_text_record`]).
pub fn read_text_record(dir: &Path, id: &str) -> Option<TextFormat> {
    let bytes = std::fs::read(text_record_path(dir, id))
        .ok()
        .filter(|b| b.len() <= 64 * 1024 * 1024)?;
    let r: TextRecord = serde_json::from_slice(&bytes).ok()?;
    let encoding = [
        TextEncoding::Utf8,
        TextEncoding::Utf8Bom,
        TextEncoding::Utf16Le,
        TextEncoding::Utf16Be,
        TextEncoding::Utf16LeNoBom,
        TextEncoding::Utf16BeNoBom,
        TextEncoding::Utf32Le,
        TextEncoding::Utf32Be,
        TextEncoding::Windows1252,
    ]
    .into_iter()
    .find(|e| encoding_key(*e) == r.encoding)?;
    let line_end = r.line_end.chars().next().and_then(line_end_of)?;
    let legacy_mixed = r
        .memory
        .as_ref()
        .and_then(|m| m.ends.as_deref())
        .is_some_and(|e| e.chars().skip(1).any(|c| !e.starts_with(c)));
    // An earlier version's text and bytes, for the recovered document (one that kept
    // nothing a save needs is left out).
    let legacy = r
        .memory
        .filter(|m| m.ends.is_some() || m.raw.iter().any(Option::is_some))
        .map(|m| {
            Arc::new(LegacyTextMemory {
                text: m.text.unwrap_or_default(),
                ends: m.ends,
                raw: m.raw,
            })
        });
    let [form_feed, vertical_tab, soft_hyphen, non_breaking_hyphen] = r.specials;
    Some(TextFormat {
        encoding,
        line_end,
        final_newline: r.final_newline,
        specials: TextSpecials {
            form_feed,
            vertical_tab,
            soft_hyphen,
            non_breaking_hyphen,
        },
        mixed: r.mixed || legacy_mixed,
        raw: Arc::new(r.raw),
        trailing: r.trailing,
        legacy,
    })
}

/// Put what an earlier version's text-format record kept ([`TextFormat::legacy`]) into
/// the document Document Recovery read from that version's snapshot. Such a snapshot is
/// a .docx without the bytes behind its U+FFFDs or each line's own line end; its record
/// has the text as that version last read or saved it, with them. The snapshot's text is
/// walked against that text the way that version's own save paired them (unchanged
/// lines, lines moved elsewhere, and the characters an edited line still shares with
/// what it was keep their marks; a U+FFFD typed later has none), so the recovered
/// document saves what that version would have saved.
///
/// Returns the info-bar line when some of the bytes could not be put back (the record
/// does not fit its own text, or a U+FFFD is no longer in the recovered text) or, in a
/// file that mixed line ends, the lines' own line ends could not: the save that writes
/// U+FFFD and the file's main line end for them is not silent then.
pub fn restore_legacy_text_memory(doc: &mut Document, fmt: &mut TextFormat) -> Option<String> {
    let m = fmt.legacy.take()?;
    let total: usize = m.raw.iter().flatten().map(Vec::len).sum();
    let ends: Option<Vec<LineEnd>> = match m.ends.as_deref() {
        Some(e) => e.chars().map(line_end_of).collect::<Option<Vec<_>>>(),
        None => None,
    };
    let fits = m.ends.is_none() == ends.is_none()
        && ends
            .as_ref()
            .is_none_or(|e| e.len() == m.text.matches('\n').count())
        && m.raw.len() == m.text.matches('\u{FFFD}').count();
    if doc.has_text_file_identity() {
        // A snapshot that holds it itself (written by this version): that is the truth.
        return None;
    }
    if !fits {
        return legacy_unplaced_message(total, fmt.mixed, fmt);
    }
    // The recovered text as that version's save read it (its document's plain text, a
    // '\n' after each line), with where each U+FFFD and each line end is in the document.
    let opts = fmt.specials.export_options();
    let mut new = String::new();
    let mut marks: Vec<(usize, u32)> = Vec::new();
    let mut ends_at: Vec<Option<usize>> = Vec::new();
    for (bi, b) in doc.body.blocks.iter().enumerate() {
        // A table's text was never a line of the file: nothing of it is paired.
        let Some(p) = b.as_paragraph() else {
            continue;
        };
        for (o, c) in p.text.char_indices() {
            use aw_model::{
                CH_COLUMN_BREAK, CH_LINE_BREAK, CH_NB_HYPHEN, CH_OBJECT, CH_PAGE_BREAK,
                CH_SOFT_HYPHEN,
            };
            match c {
                '\u{FFFD}' => {
                    marks.push((bi, o as u32));
                    new.push(c);
                }
                CH_OBJECT => {}
                CH_PAGE_BREAK if opts.page_breaks_as_form_feeds => new.push(c),
                CH_LINE_BREAK if opts.line_breaks_as_vertical_tabs => new.push(c),
                CH_LINE_BREAK | CH_PAGE_BREAK | CH_COLUMN_BREAK => {
                    new.push('\n');
                    ends_at.push(None);
                }
                CH_SOFT_HYPHEN if !opts.keep_soft_hyphens => {}
                CH_NB_HYPHEN if !opts.keep_non_breaking_hyphens => new.push('-'),
                c => new.push(c),
            }
        }
        new.push('\n');
        ends_at.push(Some(bi));
    }
    if !fmt.final_newline && new.ends_with('\n') {
        new.pop();
        ends_at.pop();
    }
    let (end_map, mark_map) = legacy_marks::map_marks(&m.text, &new, ends.is_some());
    let enc = fmt.raw_encoding();
    let mut placed = vec![false; m.raw.len()];
    let mut kept: Vec<(u64, u32)> = fmt.raw.as_ref().clone();
    let mut per_block: std::collections::BTreeMap<usize, Vec<(u32, Arc<aw_model::RawBytes>)>> =
        std::collections::BTreeMap::new();
    for (j, k) in mark_map.iter().enumerate() {
        let Some(k) = *k else {
            continue;
        };
        let Some(bytes) = m.raw[k].as_ref() else {
            // A U+FFFD the file really held: one it still is.
            placed[k] = true;
            continue;
        };
        // Only bytes one U+FFFD of this file's encoding can stand for (what a save
        // writes back).
        let Some(encoding) = enc.filter(|e| e.is_undecodable(bytes)) else {
            continue;
        };
        placed[k] = true;
        let raw = aw_model::RawBytes {
            id: next_raw_id(),
            bytes: bytes.clone(),
            encoding,
        };
        kept.push((raw.id, raw.bytes.len() as u32));
        let (bi, o) = marks[j];
        per_block.entry(bi).or_default().push((o, Arc::new(raw)));
    }
    if fmt.mixed
        && let Some(ends) = &ends
    {
        for (j, k) in end_map.iter().enumerate() {
            if let (Some(k), Some(Some(bi))) = (k, ends_at.get(j))
                && let Some(p) = Arc::make_mut(&mut doc.body.blocks[*bi]).as_paragraph_mut()
            {
                p.line_end = Some(ends[*k].to_model());
            }
        }
    }
    for (bi, set) in per_block {
        if let Some(p) = Arc::make_mut(&mut doc.body.blocks[bi]).as_paragraph_mut() {
            p.set_raws(set);
        }
    }
    fmt.raw = Arc::new(kept);
    let unplaced: usize = m
        .raw
        .iter()
        .zip(&placed)
        .filter(|(_, p)| !**p)
        .filter_map(|(r, _)| r.as_ref().map(Vec::len))
        .sum();
    legacy_unplaced_message(unplaced, false, fmt)
}

/// How the line of [`legacy_unplaced_message`] starts (it goes with the RECOVERED line
/// when the document is saved).
pub const LEGACY_UNPLACED_INFO_START: &str = "RECOVERED TEXT FILE: ";

/// The info-bar line after Document Recovery of an earlier version's snapshot of a text
/// file in `fmt` ([`restore_legacy_text_memory`]) that could not put back `bytes` bytes
/// that are not text in it, nor (with `ends_lost`) its lines' own line ends: what saving
/// writes instead. `None` when it lost nothing.
pub fn legacy_unplaced_message(bytes: usize, ends_lost: bool, fmt: &TextFormat) -> Option<String> {
    if bytes == 0 && !ends_lost {
        return None;
    }
    let mut out = format!(
        "{LEGACY_UNPLACED_INFO_START}This copy was saved by an earlier version of Axentra Word."
    );
    if bytes > 0 {
        let enc = encoding_name(fmt.encoding);
        let (count, it) = if bytes == 1 {
            ("1 byte that wasn't".to_owned(), "it")
        } else {
            (format!("{bytes} bytes that weren't"), "them")
        };
        out.push_str(&format!(
            " {count} valid {enc} text couldn't be matched to the recovered text. Saving writes \u{FFFD} for {it}."
        ));
    }
    if ends_lost {
        let end = match fmt.line_end {
            LineEnd::CrLf => "CR/LF",
            LineEnd::Cr => "CR only",
            LineEnd::Lf => "LF only",
        };
        out.push_str(&format!(
            " Each line's own line end couldn't be recovered. Saving ends every line with {end}."
        ));
    }
    Some(out)
}

/// The text pairing of 0.1.0-1 and 0.1.0-2, whose snapshots kept the bytes of a text
/// file beside the document rather than in it: [`restore_legacy_text_memory`] walks a
/// recovered snapshot's text against the text such a record kept with this, exactly as
/// those versions' saves did.
mod legacy_marks {
    /// Largest table the line alignment fills; larger changes pair lines by their unchanged
    /// start and end only.
    const ALIGN_CELLS: usize = 4_000_000;

    fn line_hash(line: &str) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        line.hash(&mut h);
        h.finish()
    }

    /// The (old, new) indices of lines that are the same in both, in order: the common start
    /// and end, and a longest common subsequence between them.
    fn equal_line_pairs(old: &[&str], new: &[&str]) -> Vec<(usize, usize)> {
        let pre = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        let room = old.len().min(new.len()) - pre;
        let suf = old
            .iter()
            .rev()
            .zip(new.iter().rev())
            .take(room)
            .take_while(|(a, b)| a == b)
            .count();
        let mut out: Vec<(usize, usize)> = (0..pre).map(|i| (i, i)).collect();
        let a = &old[pre..old.len() - suf];
        let b = &new[pre..new.len() - suf];
        if (a.len() + 1).saturating_mul(b.len() + 1) <= ALIGN_CELLS {
            let ha: Vec<u64> = a.iter().map(|l| line_hash(l)).collect();
            let hb: Vec<u64> = b.iter().map(|l| line_hash(l)).collect();
            out.extend(
                lcs_pairs(&ha, &hb)
                    .into_iter()
                    .filter(|&(i, j)| a[i] == b[j])
                    .map(|(i, j)| (pre + i, pre + j)),
            );
        }
        out.extend((0..suf).map(|t| (old.len() - suf + t, new.len() - suf + t)));
        out
    }

    /// The (old, new) index pairs of a longest common subsequence.
    fn lcs_pairs(a: &[u64], b: &[u64]) -> Vec<(usize, usize)> {
        let w = b.len() + 1;
        let mut l = vec![0u32; (a.len() + 1) * w];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                l[i * w + j] = if a[i] == b[j] {
                    l[(i + 1) * w + j + 1] + 1
                } else {
                    l[(i + 1) * w + j].max(l[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j, mut out) = (0, 0, Vec::new());
        while i < a.len() && j < b.len() {
            if a[i] == b[j] {
                out.push((i, j));
                i += 1;
                j += 1;
            } else if l[(i + 1) * w + j] >= l[i * w + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
        out
    }

    /// Largest table one character alignment fills (the middle of an edited line or stretch
    /// that has marks on both sides); a longer middle hands out its marks in order.
    const CHAR_ALIGN_CELLS: usize = 1_000_000;

    /// Largest number of (old, new) pairs of edited lines compared to find lines that were
    /// moved and edited ([`map_marks`]), and of character table cells spent comparing them.
    const MOVED_EDITED_PAIRS: usize = 10_000;
    const MOVED_EDITED_CELLS: usize = 8_000_000;

    /// A line end or U+FFFD of a text, by its index among those of its kind.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Mark {
        End(usize),
        Fffd(usize),
    }

    /// Some lines of a text, character by character, with the mark each character is.
    type MarkedChars = Vec<(char, Option<Mark>)>;

    /// The marks of a new text given so far, and the old marks they were given.
    struct MarkMap {
        ends: Vec<Option<usize>>,
        marks: Vec<Option<usize>>,
        old_ends: Vec<bool>,
        old_marks: Vec<bool>,
    }

    impl MarkMap {
        /// New mark `new` is old mark `old` (when both are free and of one kind).
        fn link(&mut self, old: Mark, new: Mark) {
            match (old, new) {
                (Mark::End(o), Mark::End(n)) if self.ends[n].is_none() && !self.old_ends[o] => {
                    self.ends[n] = Some(o);
                    self.old_ends[o] = true;
                }
                (Mark::Fffd(o), Mark::Fffd(n)) if self.marks[n].is_none() && !self.old_marks[o] => {
                    self.marks[n] = Some(o);
                    self.old_marks[o] = true;
                }
                _ => {}
            }
        }

        fn new_free(&self, m: Mark) -> bool {
            match m {
                Mark::End(n) => self.ends[n].is_none(),
                Mark::Fffd(n) => self.marks[n].is_none(),
            }
        }

        fn old_free(&self, m: Mark) -> bool {
            match m {
                Mark::End(o) => !self.old_ends[o],
                Mark::Fffd(o) => !self.old_marks[o],
            }
        }
    }

    /// Lengths of the common start and end of `a` and `b` (not overlapping).
    fn common_ends<T: PartialEq>(a: &[T], b: &[T]) -> (usize, usize) {
        let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        let room = a.len().min(b.len()) - pre;
        let suf = a
            .iter()
            .rev()
            .zip(b.iter().rev())
            .take(room)
            .take_while(|(x, y)| x == y)
            .count();
        (pre, suf)
    }

    /// Align an old and a new piece of text character by character and link their marks:
    /// the common start and end, then a longest common subsequence of the rest (when it has
    /// marks on both sides and is not too long). Marks the alignment leaves over (moved
    /// within the piece, or a middle too long to align) are handed out in order when as
    /// many of a kind are left on both sides.
    fn align_chars(a: &MarkedChars, b: &MarkedChars, map: &mut MarkMap) {
        let ca: Vec<char> = a.iter().map(|c| c.0).collect();
        let cb: Vec<char> = b.iter().map(|c| c.0).collect();
        let (pre, suf) = common_ends(&ca, &cb);
        let link = |x: &(char, Option<Mark>), y: &(char, Option<Mark>), map: &mut MarkMap| {
            if let (Some(o), Some(n)) = (x.1, y.1) {
                map.link(o, n);
            }
        };
        for k in 0..pre {
            link(&a[k], &b[k], map);
        }
        for t in 1..=suf {
            link(&a[a.len() - t], &b[b.len() - t], map);
        }
        let am = &a[pre..a.len() - suf];
        let bm = &b[pre..b.len() - suf];
        if !am.iter().any(|c| c.1.is_some()) || !bm.iter().any(|c| c.1.is_some()) {
            return;
        }
        if (am.len() + 1).saturating_mul(bm.len() + 1) <= CHAR_ALIGN_CELLS {
            let ha: Vec<u64> = am.iter().map(|c| u64::from(c.0)).collect();
            let hb: Vec<u64> = bm.iter().map(|c| u64::from(c.0)).collect();
            for (i, j) in lcs_pairs(&ha, &hb) {
                link(&am[i], &bm[j], map);
            }
        }
        for end in [true, false] {
            let kind = |m: &Mark| matches!(m, Mark::End(_)) == end;
            let olds: Vec<Mark> = am
                .iter()
                .filter_map(|c| c.1)
                .filter(|m| kind(m) && map.old_free(*m))
                .collect();
            let news: Vec<Mark> = bm
                .iter()
                .filter_map(|c| c.1)
                .filter(|m| kind(m) && map.new_free(*m))
                .collect();
            if olds.len() == news.len() {
                for (o, n) in olds.into_iter().zip(news) {
                    map.link(o, n);
                }
            }
        }
    }

    /// How much of two lines is the same (common start, end, and the longest common
    /// subsequence of the rest while `budget` lasts), in characters.
    fn line_similarity(a: &[char], b: &[char], budget: &mut usize) -> usize {
        let (pre, suf) = common_ends(a, b);
        let (am, bm) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
        let cells = (am.len() + 1).saturating_mul(bm.len() + 1);
        let middle = if !am.is_empty() && !bm.is_empty() && cells <= *budget {
            *budget -= cells;
            let ha: Vec<u64> = am.iter().map(|&c| u64::from(c)).collect();
            let hb: Vec<u64> = bm.iter().map(|&c| u64::from(c)).collect();
            lcs_pairs(&ha, &hb).len()
        } else {
            0
        };
        pre + suf + middle
    }

    /// For the line ends ('\n') and the U+FFFDs of `new`, the ones of `old` they are, by
    /// where they are in the text, not by how many come before:
    ///
    /// * lines that are unchanged, in place or moved elsewhere (the same text), keep theirs;
    /// * the edited lines between two unchanged ones are aligned with what was there,
    ///   character by character (line by line when the count of lines stayed), so a mark
    ///   between, before or after edits keeps its place, and joined or split lines keep the
    ///   line end that ended their text;
    /// * an edited line with nothing left to pair with where it is (it was also moved past
    ///   unchanged lines) is paired with the most similar such line elsewhere.
    ///
    /// Each old mark is given at most once; marks of new or retyped text get `None`. Line
    /// ends are only followed into moved and edited lines when `ends` (the file mixes them).
    pub(super) fn map_marks(old: &str, new: &str, ends: bool) -> (Vec<Option<usize>>, Vec<Option<usize>>) {
        const MARK: char = '\u{FFFD}';
        let ol: Vec<&str> = old.split('\n').collect();
        let nl: Vec<&str> = new.split('\n').collect();
        // Index of the first U+FFFD of each line.
        let firsts = |lines: &[&str]| -> Vec<usize> {
            let mut at = 0;
            lines
                .iter()
                .map(|l| {
                    let f = at;
                    at += l.matches(MARK).count();
                    f
                })
                .collect()
        };
        let (of, nf) = (firsts(&ol), firsts(&nl));
        let mut map = MarkMap {
            ends: vec![None; nl.len() - 1],
            marks: vec![None; new.matches(MARK).count()],
            old_ends: vec![false; ol.len() - 1],
            old_marks: vec![false; old.matches(MARK).count()],
        };
        let mut used_old = vec![false; ol.len()];
        let mut used_new = vec![false; nl.len()];
        let pair = |i: usize, j: usize, map: &mut MarkMap| {
            if i + 1 < ol.len() && j + 1 < nl.len() {
                map.link(Mark::End(i), Mark::End(j));
            }
            for k in 0..nl[j].matches(MARK).count() {
                map.link(Mark::Fffd(of[i] + k), Mark::Fffd(nf[j] + k));
            }
        };
        let pairs = equal_line_pairs(&ol, &nl);
        for &(i, j) in &pairs {
            pair(i, j, &mut map);
            used_old[i] = true;
            used_new[j] = true;
        }
        // Lines moved elsewhere (cut and pasted): the same text, not in order.
        let mut spare: std::collections::HashMap<&str, std::collections::VecDeque<usize>> =
            std::collections::HashMap::new();
        for (i, l) in ol.iter().enumerate() {
            if !used_old[i] && !l.is_empty() {
                spare.entry(l).or_default().push_back(i);
            }
        }
        for j in 0..nl.len() {
            if used_new[j] || nl[j].is_empty() {
                continue;
            }
            if let Some(i) = spare.get_mut(nl[j]).and_then(|q| q.pop_front()) {
                pair(i, j, &mut map);
                used_old[i] = true;
                used_new[j] = true;
            }
        }
        let chars = |lines: &[&str], ls: &[usize], firsts: &[usize]| -> MarkedChars {
            let mut out: MarkedChars = Vec::new();
            for &l in ls {
                let mut k = firsts[l];
                for c in lines[l].chars() {
                    if c == MARK {
                        out.push((c, Some(Mark::Fffd(k))));
                        k += 1;
                    } else {
                        out.push((c, None));
                    }
                }
                if l + 1 < lines.len() {
                    out.push(('\n', Some(Mark::End(l))));
                }
            }
            out
        };
        // The stretches of edited lines between unchanged lines (in order).
        let mut orphans_old: Vec<usize> = Vec::new();
        let mut orphans_new: Vec<usize> = Vec::new();
        let mut bounds: Vec<(usize, usize)> = pairs;
        bounds.push((ol.len(), nl.len()));
        let mut prev = (0usize, 0usize);
        for (i, j) in bounds {
            let a: Vec<usize> = (prev.0..i).filter(|&l| !used_old[l]).collect();
            let b: Vec<usize> = (prev.1..j).filter(|&l| !used_new[l]).collect();
            prev = (i + 1, j + 1);
            match (a.is_empty(), b.is_empty()) {
                (true, true) => {}
                (false, true) => orphans_old.extend(a),
                (true, false) => orphans_new.extend(b),
                _ if a.len() == b.len() => {
                    for (&x, &y) in a.iter().zip(&b) {
                        align_chars(&chars(&ol, &[x], &of), &chars(&nl, &[y], &nf), &mut map);
                    }
                }
                _ => align_chars(&chars(&ol, &a, &of), &chars(&nl, &b, &nf), &mut map),
            }
        }
        // Lines moved past unchanged lines and edited too: each new one with the most
        // similar old one (at least half the same), among those holding marks to give.
        let wanted = |lines: &[&str], l: usize| {
            !lines[l].is_empty() && (lines[l].contains(MARK) || (ends && l + 1 < lines.len()))
        };
        orphans_old.retain(|&l| wanted(&ol, l));
        orphans_new.retain(|&l| wanted(&nl, l));
        if orphans_old.is_empty()
            || orphans_new.is_empty()
            || orphans_old.len().saturating_mul(orphans_new.len()) > MOVED_EDITED_PAIRS
        {
            return (map.ends, map.marks);
        }
        let text_of = |l: &str| -> Vec<char> { l.chars().collect() };
        let olds: Vec<Vec<char>> = orphans_old.iter().map(|&l| text_of(ol[l])).collect();
        let news: Vec<Vec<char>> = orphans_new.iter().map(|&l| text_of(nl[l])).collect();
        let mut budget = MOVED_EDITED_CELLS;
        let mut candidates: Vec<(usize, usize, usize)> = Vec::new();
        for (x, a) in olds.iter().enumerate() {
            for (y, b) in news.iter().enumerate() {
                let same = line_similarity(a, b, &mut budget);
                if same > 0 && same * 2 >= a.len().max(b.len()) {
                    candidates.push((same, x, y));
                }
            }
        }
        // Most similar first; equal ones in text order.
        candidates.sort_by(|p, q| q.0.cmp(&p.0).then(p.1.cmp(&q.1)).then(p.2.cmp(&q.2)));
        let mut taken_old = vec![false; olds.len()];
        let mut taken_new = vec![false; news.len()];
        for (_, x, y) in candidates {
            if taken_old[x] || taken_new[y] {
                continue;
            }
            taken_old[x] = true;
            taken_new[y] = true;
            align_chars(
                &chars(&ol, &[orphans_old[x]], &of),
                &chars(&nl, &[orphans_new[y]], &nf),
                &mut map,
            );
        }
        (map.ends, map.marks)
    }
}

/// Delete a snapshot pair (missing files are fine), and the text format kept with it.
pub fn remove_autorecover(docx: &Path, json: &Path) {
    let record = json.with_extension("textformat");
    for p in [json, docx, record.as_path()] {
        if let Err(e) = std::fs::remove_file(p)
            && e.kind() != io::ErrorKind::NotFound
        {
            log::warn!("could not remove {}: {e}", p.display());
        }
    }
}

/// Word deletes the copies it keeps of documents closed without saving after 4 days.
pub const KEEP_UNSAVED_DAYS: u64 = 4;

/// Marks the file name of a copy kept by [`keep_unsaved_autorecover`].
const UNSAVED_TAG: &str = " (Unsaved ";

/// The document was closed without saving and "Keep the last AutoRecovered version if
/// I close without saving" is on: keep its last snapshot as
/// `<title> (Unsaved <date time>).docx` in the AutoRecover folder (File > Info >
/// Manage Document > Recover Unsaved Documents opens it). The sidecar goes, so the
/// copy is not offered as a crashed window's document. Kept copies older than
/// [`KEEP_UNSAVED_DAYS`] are deleted. Returns the kept file.
pub fn keep_unsaved_autorecover(docx: &Path, json: &Path) -> Option<PathBuf> {
    let dir = docx.parent()?.to_path_buf();
    prune_unsaved(&dir, Duration::from_secs(KEEP_UNSAVED_DAYS * 86_400));
    if !docx.is_file() {
        remove_autorecover(docx, json);
        return None;
    }
    let title = std::fs::read(json)
        .ok()
        .filter(|b| b.len() <= 64 * 1024)
        .and_then(|b| serde_json::from_slice::<RecoverMeta>(&b).ok())
        .map(|m| m.title)
        .unwrap_or_default();
    let title: String = title
        .chars()
        .map(|c| if c == '/' || c.is_control() { '_' } else { c })
        .collect();
    let title = title.trim().trim_start_matches('.');
    let title = if title.is_empty() { "Document" } else { title };
    // The name must stay within NAME_MAX (255 bytes) with the date added.
    let mut cut = title.len().min(200);
    while !title.is_char_boundary(cut) {
        cut -= 1;
    }
    let title = title[..cut].trim_end();
    let (y, mo, d, h, mi) = super::commands::local_now();
    let stamp = format!("{y:04}-{mo:02}-{d:02} {h:02}.{mi:02}");
    let kept = (1..1000)
        .map(|n| {
            let extra = if n == 1 {
                String::new()
            } else {
                format!(" {n}")
            };
            dir.join(format!("{title}{UNSAVED_TAG}{stamp}{extra}).docx"))
        })
        .find(|p| !p.exists())?;
    match std::fs::rename(docx, &kept) {
        Ok(()) => {
            remove_autorecover(docx, json);
            Some(kept)
        }
        Err(e) => {
            log::warn!("could not keep {}: {e}", docx.display());
            remove_autorecover(docx, json);
            None
        }
    }
}

/// Delete kept unsaved copies in `dir` older than `max_age`.
fn prune_unsaved(dir: &Path, max_age: Duration) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in rd.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.contains(UNSAVED_TAG) || !name.ends_with(").docx") {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > max_age);
        if old && let Err(e) = std::fs::remove_file(entry.path()) {
            log::warn!("could not remove {}: {e}", entry.path().display());
        }
    }
}

/// Whether a process with this pid exists.
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    // SAFETY: kill with signal 0 only checks for existence and permission.
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    r == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Whether the window that wrote a sidecar still runs: its pid exists, in the same boot,
/// and was started when the sidecar says (a pid reused after a reboot or by another
/// program is not the window). A sidecar without a stamp (older versions) goes by the
/// pid alone.
pub fn sidecar_owner_alive(pid: u32, stamp: &ProcessStamp) -> bool {
    if !pid_alive(pid) {
        return false;
    }
    if let (Some(then), Some(now)) = (stamp.boot_id.as_deref(), boot_id())
        && then != now
    {
        return false;
    }
    if let (Some(then), Some(now)) = (stamp.pid_start, process_start(pid))
        && then != now
    {
        return false;
    }
    true
}

/// [`sidecar_owner_alive`] for a record written at `written`. One without a stamp
/// (written by 0.1.0 and other older versions) names its window by pid alone: that pid
/// is still the window only while it is Axentra Word ([`is_word_process`]), started
/// before the record was written (pid 1 after a reboot, or a pid another program got
/// since, is not).
pub fn writer_alive(pid: u32, stamp: &ProcessStamp, written: SystemTime) -> bool {
    if !pid_alive(pid) {
        return false;
    }
    if stamp.boot_id.is_some() || stamp.pid_start.is_some() {
        return sidecar_owner_alive(pid, stamp);
    }
    is_word_process(pid)
        && process_started_at(pid).is_none_or(|start| start <= written + Duration::from_secs(2))
}

/// The names an Axentra Word process has in `/proc/<pid>/comm`: the binary's, and the
/// menu's command (`/usr/bin/axentra-word`, a symbolic link, gives the process the
/// link's name).
const WORD_COMMS: &[&str] = &["AxentraWord", "axentra-word"];

/// The program file a process runs, as `/proc/<pid>/exe` names it (without the
/// " (deleted)" a replaced binary shows: a window still running after an upgrade).
fn process_exe(pid: u32) -> Option<PathBuf> {
    let link = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let s = link.as_os_str().to_string_lossy();
    Some(match s.strip_suffix(" (deleted)") {
        Some(t) => PathBuf::from(t),
        None => link,
    })
}

/// Whether process `pid` is Axentra Word: it runs the program file this process runs
/// (whatever name it was started under: the menu's symbolic link, New Window's
/// `current_exe`, an upgraded binary), or its command name is one Word has
/// ([`WORD_COMMS`]) or this process's own. Unknown (nothing readable) counts as Word,
/// so a snapshot of a window that may still run is never offered elsewhere.
pub fn is_word_process(pid: u32) -> bool {
    let me = std::process::id();
    is_program(pid, process_exe(me).as_deref(), process_comm(me).as_deref())
}

/// `/proc/<pid>/comm`, without its line end.
fn process_comm(pid: u32) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .ok()
        .map(|c| c.trim_end_matches('\n').to_owned())
}

/// [`is_word_process`] for Word's program file `exe` and command name `comm`.
fn is_program(pid: u32, exe: Option<&Path>, comm: Option<&str>) -> bool {
    if let (Some(a), Some(b)) = (process_exe(pid), exe)
        && a == b
    {
        return true;
    }
    match process_comm(pid) {
        Some(c) => WORD_COMMS.contains(&c.as_str()) || comm == Some(c.as_str()),
        None => process_exe(pid).is_none(),
    }
}

/// Snapshots in `dir` whose window is gone (crashed or killed): offered for recovery.
pub fn find_recoverable(dir: &Path) -> Vec<RecoverItem> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let json = entry.path();
        if json.extension().and_then(|e| e.to_str()) == Some("textformat") {
            prune_text_record(&json);
            continue;
        }
        if json.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(SidecarIn { meta, stamp }) = read_sidecar(&json) else {
            continue;
        };
        let docx = json.with_extension("docx");
        let written = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(UNIX_EPOCH);
        // This window's own snapshots are skipped the same way: its process is alive.
        if !docx.is_file() || writer_alive(meta.pid, &stamp, written) {
            continue;
        }
        out.push(RecoverItem { docx, json, meta });
    }
    out.sort_by(|a, b| b.meta.saved_at.cmp(&a.meta.saved_at));
    out
}

/// Remove a text-format record ([`write_text_record`]) that has no snapshot and whose
/// window is gone (it crashed before writing one).
fn prune_text_record(path: &Path) {
    if path.with_extension("json").exists() {
        return;
    }
    let owner = std::fs::read(path)
        .ok()
        .filter(|b| b.len() <= 64 * 1024 * 1024)
        .and_then(|b| serde_json::from_slice::<TextRecord>(&b).ok())
        .map(|r| (r.pid, r.stamp));
    if owner.is_some_and(|(pid, stamp)| !sidecar_owner_alive(pid, &stamp))
        && let Err(e) = std::fs::remove_file(path)
    {
        log::warn!("could not remove {}: {e}", path.display());
    }
}

// ---------------------------------------------------------------------------------------
// Pictures
// ---------------------------------------------------------------------------------------

/// A picture file ready for `Editor::insert_image`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub bytes: Vec<u8>,
    /// "png", "jpeg", "gif", "bmp", "webp".
    pub ext: String,
    /// Pixel size.
    pub px: (u32, u32),
    pub name: String,
}

/// Read and identify a picture (by content, not by extension).
pub fn read_picture(path: &Path) -> Result<Picture, HostError> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_PICTURE_BYTES {
        return Err(HostError::Invalid(format!(
            "{} is too large to insert.",
            display_name(path)
        )));
    }
    let bytes = std::fs::read(path)?;
    let mut pic = picture_from_bytes(bytes).ok_or_else(|| {
        HostError::Invalid(format!(
            "{} isn't a picture Axentra Word can insert (PNG, JPEG, GIF, BMP or WebP).",
            display_name(path)
        ))
    })?;
    pic.name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(pic)
}

/// Identify picture bytes; `None` when they are not a supported picture.
pub fn picture_from_bytes(bytes: Vec<u8>) -> Option<Picture> {
    let format = image::guess_format(&bytes).ok()?;
    let ext = match format {
        image::ImageFormat::Png => "png",
        image::ImageFormat::Jpeg => "jpeg",
        image::ImageFormat::Gif => "gif",
        image::ImageFormat::Bmp => "bmp",
        image::ImageFormat::WebP => "webp",
        _ => return None,
    };
    let px = image::ImageReader::new(io::Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    (px.0 > 0 && px.1 > 0).then(|| Picture {
        bytes,
        ext: ext.to_owned(),
        px,
        name: String::new(),
    })
}

/// Display size of a picture in points: 96 px per inch, scaled down (keeping the aspect
/// ratio) to fit `max_w` × `max_h`.
pub fn fit_picture(px: (u32, u32), max_w: f32, max_h: f32) -> (f32, f32) {
    let (mut w, mut h) = (px.0.max(1) as f32 * 0.75, px.1.max(1) as f32 * 0.75);
    let max_w = if max_w.is_finite() && max_w > 1.0 {
        max_w
    } else {
        468.0
    };
    let max_h = if max_h.is_finite() && max_h > 1.0 {
        max_h
    } else {
        648.0
    };
    let k = (max_w / w).min(max_h / h).min(1.0);
    w *= k;
    h *= k;
    (w.max(1.0), h.max(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_dir;

    #[test]
    fn open_kind_by_extension_and_content() {
        assert_eq!(open_kind(Path::new("a.docx"), b"").unwrap(), OpenKind::Docx);
        assert_eq!(open_kind(Path::new("a.DOTX"), b"").unwrap(), OpenKind::Docx);
        assert_eq!(
            open_kind(Path::new("a.txt"), b"\xff").unwrap(),
            OpenKind::Text
        );
        assert_eq!(
            open_kind(Path::new("noext"), b"PK\x03\x04..").unwrap(),
            OpenKind::Docx
        );
        assert_eq!(
            open_kind(Path::new("noext"), b"hello").unwrap(),
            OpenKind::Text
        );
        assert!(open_kind(Path::new("x.doc"), &[0xD0, 0xCF, 0x11, 0xE0, 1]).is_err());
        assert!(open_kind(Path::new("bin"), &[0x00, 0xC3, 0x28]).is_err());
    }

    #[test]
    fn text_decoding() {
        assert_eq!(decode_text(b"\xEF\xBB\xBFhi"), "hi");
        assert_eq!(decode_text(&[0xFF, 0xFE, b'h', 0, b'i', 0]), "hi");
        assert_eq!(decode_text(&[0xFE, 0xFF, 0, b'h', 0, b'i']), "hi");
        assert_eq!(decode_text(b"caf\xe9 \x93q\x94"), "café “q”");
        assert_eq!(decode_text("ünïcode".as_bytes()), "ünïcode");
        // Mostly UTF-8 with one bad byte: UTF-8, the bad byte shown as U+FFFD.
        let d = decode_text_exact(b"caf\xc3\xa9 ok\nbad\xff byte\n");
        assert_eq!(d.text, "café ok\nbad\u{FFFD} byte\n");
        assert_eq!(d.encoding, TextEncoding::Utf8);
        let u = d.undecodable.as_deref().unwrap();
        assert_eq!(u.replaced, vec![Some(vec![0xFF])]);
        assert_eq!(u.byte_count(), 1);
        // A Latin-1 file has no valid multi-byte sequence: Windows-1252.
        let d = decode_text_exact(b"na\xefve caf\xe9\n");
        assert_eq!(
            (d.text.as_str(), d.encoding),
            ("naïve café\n", TextEncoding::Windows1252)
        );
        assert!(d.undecodable.is_none());
        // A UTF-8 file with a few Latin-1 bytes (one valid UTF-8 character, two bad
        // bytes) is UTF-8: read as Windows-1252, its "é" would show (and be saved) as
        // "Ã©". Many more bad bytes than UTF-8 characters: Windows-1252.
        let d = decode_text_exact(b"caf\xc3\xa9 utf8 line\nlatin1 caf\xe9\nmore na\xefve\n");
        assert_eq!(d.encoding, TextEncoding::Utf8);
        assert_eq!(
            d.text,
            "café utf8 line\nlatin1 caf\u{FFFD}\nmore na\u{FFFD}ve\n"
        );
        assert_eq!(
            decode_text_exact(b"\xc3\xa9 \xe9 \xe8 \xe0 \xf9\n").encoding,
            TextEncoding::Windows1252
        );
        // Windows-1252 text whose accented letter and the quote, dots or no-break space
        // after it happen to be valid UTF-8 is still Windows-1252.
        for latin in [
            &b"\x84Gru\xdf\x93 f\xfcr J\xf6rg\r\n"[..],
            b"Gru\xdf\x93 f\xfcr\r\n",
            b"\xab\xa0Un caf\xe9\xa0\xbb\n",
            b"CAF\xc9\x85 na\xefve\n",
        ] {
            assert_eq!(
                decode_text_exact(latin).encoding,
                TextEncoding::Windows1252,
                "{latin:?}"
            );
        }
        assert_eq!(
            decode_text(b"\x84Gru\xdf\x93 f\xfcr J\xf6rg\r\n"),
            "\u{201e}Gru\u{df}\u{201c} f\u{fc}r J\u{f6}rg\r\n"
        );
        // Real UTF-8 in other scripts with a stray byte stays UTF-8.
        for utf8 in [
            "\u{41f}\u{440}\u{438}\u{432}\u{435}\u{442} \u{43c}\u{438}\u{440} \u{ff}",
            "\u{4f60}\u{597d} \u{ff}",
            "Dvo\u{159}\u{e1}k \u{ff}",
            "\u{219}i \u{21b}ar\u{103} \u{ff}",
        ] {
            let bytes: Vec<u8> = utf8
                .replace('\u{ff}', "")
                .bytes()
                .chain([0xFF, b'\n'])
                .collect();
            assert_eq!(
                decode_text_exact(&bytes).encoding,
                TextEncoding::Utf8,
                "{utf8}"
            );
        }
        // UTF-16 without a BOM, by its NUL bytes.
        let d = decode_text_exact(b"a\0b\0\n\0c\0d\0\n\0");
        assert_eq!(
            (d.text.as_str(), d.encoding),
            ("ab\ncd\n", TextEncoding::Utf16LeNoBom)
        );
        let d = decode_text_exact(b"\0a\0b\0\n\x00\xe9");
        assert_eq!(
            (d.text.as_str(), d.encoding),
            ("ab\n\u{e9}", TextEncoding::Utf16BeNoBom)
        );
        // With a few control characters (a coloured log), and NUL padding at the end.
        let log: Vec<u8> = "Build log\n\u{1b}[32mOK\u{1b}[0m step one\nstep two\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .chain([0; 24])
            .collect();
        assert_eq!(decode_text_exact(&log).encoding, TextEncoding::Utf16LeNoBom);
        let be: Vec<u8> = "Build log\n\u{1b}[32mOK\u{1b}[0m\n"
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect();
        assert_eq!(decode_text_exact(&be).encoding, TextEncoding::Utf16BeNoBom);
        // ASCII is not taken for UTF-16, nor is a binary-looking file.
        assert_eq!(decode_text_exact(b"abcd\n").encoding, TextEncoding::Utf8);
        // Nor ASCII padded with NULs (a short log ending in a NUL block, fixed-width
        // records), nor UTF-32: their NULs touch NUL padding, which says nothing.
        let nul_padded: [&[u8]; 4] = [
            b"ok\n\0\0\0\0\0\0",
            b"abc\0\0\0\0\0def\0\0\0\0\0ghi\0\0\0\0\0jkl\0\0\0\0\0\n",
            b"Jos\0\0\0\0\0\0\0\0\0\0\0\0\0Ann\0\0\0\0\0\0\0\0\0\0\0\0\0Bob\0\0\0\0\0\0\0\0\0\0\0\0\0",
            b"a\0\0\0b\0\0\0c\0\0\0\n\0\0\0d\0\0\0e\0\0\0\n\0\0\0",
        ];
        for b in nul_padded {
            let d = decode_text_exact(b);
            assert_eq!(d.encoding, TextEncoding::Utf8, "{b:?}");
            assert!(
                !d.text.chars().any(|c| ('\u{3000}'..).contains(&c)),
                "{b:?}"
            );
        }
        // A short UTF-16LE file with one unpaired surrogate is still UTF-16LE, and is
        // saved as it was with text added.
        let u: Vec<u8> = "ab\ncd\nef\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let lone = [&u[..4], &[0x00, 0xD8], &u[4..]].concat();
        let d = decode_text_exact(&lone);
        assert_eq!(d.encoding, TextEncoding::Utf16LeNoBom);
        assert_eq!(d.text, "ab\u{FFFD}\ncd\nef\n");
        let (out, _) = edit_text_file(&lone, "gh");
        let want = [
            &u[..4],
            &[0x00, 0xD8],
            &u[4..u.len() - 2],
            &"gh\n"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<u8>>(),
        ]
        .concat();
        assert_eq!(out, want);
        // Big-endian likewise.
        let ube: Vec<u8> = "ab\ncd\nef\n"
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect();
        let lone_be = [&ube[..4], &[0xD8, 0x00], &ube[4..]].concat();
        assert_eq!(
            decode_text_exact(&lone_be).encoding,
            TextEncoding::Utf16BeNoBom
        );
        assert_ne!(
            decode_text_exact(b"a\0\x01\0\x02\0\x03\0").encoding,
            TextEncoding::Utf16LeNoBom
        );
        // A real U+FFFD in the file is told apart from one standing for a bad byte.
        let d = decode_text_exact(b"\xef\xbf\xbd \xff \xc3\xa9");
        assert_eq!(
            d.undecodable.as_deref().unwrap().replaced,
            vec![None, Some(vec![0xFF])]
        );
        // UTF-16: an unpaired surrogate and an odd last byte are remembered.
        let d = decode_text_exact(&[0xFF, 0xFE, b'a', 0, 0x00, 0xD8, b'b', 0, b'c']);
        assert_eq!(d.text, "a\u{FFFD}b");
        let u = d.undecodable.as_deref().unwrap();
        assert_eq!(u.replaced, vec![Some(vec![0x00, 0xD8])]);
        assert_eq!(u.trailing, vec![b'c']);
    }

    /// A text file opened the way the window opens it, in an editor (AutoCorrect and
    /// smart cut and paste off, so edits are exactly the ones a test makes).
    pub(super) struct TextDoc {
        pub ed: aw_edit::Editor,
        pub fmt: TextFormat,
    }

    impl TextDoc {
        pub fn open(bytes: &[u8]) -> Self {
            let o = read_document_bytes(Path::new("/x/t.txt"), bytes).unwrap();
            let mut ed = aw_edit::Editor::new(o.doc);
            ed.autocorrect = aw_edit::AutoCorrectOptions::none();
            ed.options.smart_cut_paste = false;
            Self {
                ed,
                fmt: o.text_format.unwrap(),
            }
        }

        pub fn lines(&self) -> usize {
            self.ed.doc.body.blocks.len()
        }

        pub fn line(&self, i: usize) -> &aw_model::Paragraph {
            self.ed.doc.body.blocks[i].as_paragraph().unwrap()
        }

        /// Line `i` at byte `offset` (`usize::MAX`: its end).
        pub fn pos(&self, i: usize, offset: usize) -> aw_model::DocPos {
            let len = self.line(i).text.len();
            aw_model::DocPos::new(
                aw_model::StoryId::Body,
                aw_model::BlockPath::top(i),
                offset.min(len) as u32,
            )
        }

        /// Line `i` where `needle` starts in it.
        pub fn at(&self, i: usize, needle: &str) -> aw_model::DocPos {
            let o = self.line(i).text.find(needle).expect(needle);
            self.pos(i, o)
        }

        pub fn select(&mut self, a: aw_model::DocPos, b: aw_model::DocPos) {
            self.ed.sel = aw_model::Selection {
                anchor: a,
                focus: b,
                ..aw_model::Selection::caret(self.pos(0, 0))
            };
        }

        pub fn type_at(&mut self, p: aw_model::DocPos, s: &str) {
            self.ed.sel = aw_model::Selection::caret(p);
            self.ed.type_text(s);
        }

        /// Delete `a..b`.
        pub fn delete(&mut self, a: aw_model::DocPos, b: aw_model::DocPos) {
            self.select(a, b);
            self.ed.delete(aw_edit::DeleteKind::Forward);
        }

        /// Enter at `p`.
        pub fn enter(&mut self, p: aw_model::DocPos) {
            self.ed.sel = aw_model::Selection::caret(p);
            self.ed.insert_break(aw_edit::BreakKind::Paragraph);
        }

        /// Delete at the end of line `i`: it and the next line become one.
        pub fn join(&mut self, i: usize) {
            self.ed.sel = aw_model::Selection::caret(self.pos(i, usize::MAX));
            self.ed.delete(aw_edit::DeleteKind::Forward);
        }

        /// Replace All, case-sensitive, in the whole document.
        pub fn replace_all(&mut self, what: &str, with: &str) -> usize {
            self.replace_all_with(what, with, false)
        }

        /// [`TextDoc::replace_all`], with or without wildcards.
        pub fn replace_all_with(&mut self, what: &str, with: &str, wildcards: bool) -> usize {
            self.ed.sel = aw_model::Selection::caret(self.pos(0, 0));
            let opts = aw_edit::FindOptions {
                match_case: true,
                use_wildcards: wildcards,
                ..aw_edit::FindOptions::default()
            };
            self.ed.replace_all(what, with, &opts)
        }

        /// The fragment of lines `from..to` with their line ends, cut (or copied), and
        /// through its .docx form as the system clipboard carries it.
        pub fn take_lines(&mut self, from: usize, to: usize, cut: bool) -> aw_edit::Fragment {
            self.select(self.pos(from, 0), self.pos(to, 0));
            let frag = if cut { self.ed.cut() } else { self.ed.copy() }.unwrap();
            aw_edit::Fragment::from_docx_bytes(&frag.to_docx_bytes().unwrap()).unwrap()
        }

        /// Paste `frag` at the start of line `i`.
        pub fn paste_at(&mut self, frag: &aw_edit::Fragment, p: aw_model::DocPos) {
            self.ed.sel = aw_model::Selection::caret(p);
            self.ed.paste(frag, aw_edit::PasteMode::KeepSource);
        }

        /// Move line `from` (with its line end) before line `before` of what is left.
        pub fn move_line(&mut self, from: usize, before: usize) {
            let frag = self.take_lines(from, from + 1, true);
            let p = self.pos(before, 0);
            self.paste_at(&frag, p);
        }

        pub fn save(&mut self) -> Encoded {
            let e = encode_report(&self.ed.doc, SaveFormat::Txt, Some(&self.fmt)).unwrap();
            self.fmt = e.text_format.clone().unwrap();
            e
        }
    }

    /// Open `bytes` as a text file, type `typed` at the end of the last line, save.
    fn edit_text_file(bytes: &[u8], typed: &str) -> (Vec<u8>, Encoded) {
        let mut t = TextDoc::open(bytes);
        let last = (0..t.lines())
            .rev()
            .find(|&i| !t.line(i).text.is_empty())
            .unwrap_or(0);
        if !typed.is_empty() {
            t.type_at(t.pos(last, usize::MAX), typed);
        }
        let e = t.save();
        (e.bytes.clone(), e)
    }

    #[test]
    fn saving_a_text_file_changes_only_what_was_edited() {
        // Mostly UTF-8 with one bad byte, an arrow typed on the last line: line 1's "é"
        // stays C3 A9 and the bad byte stays FF (no Windows-1252 double encoding).
        let (out, e) = edit_text_file(b"caf\xc3\xa9 ok\nbad\xff byte\nlast\n", "\u{2192}");
        assert_eq!(out, b"caf\xc3\xa9 ok\nbad\xff byte\nlast\xe2\x86\x92\n");
        assert!(e.encoding_changed.is_none());
        // UTF-8 with a BOM and one bad byte on an untouched line.
        let (out, _) = edit_text_file(b"\xef\xbb\xbfcaf\xe9 x\nlast\n", "!");
        assert_eq!(out, b"\xef\xbb\xbfcaf\xe9 x\nlast!\n");
        // UTF-16 LE with an odd last byte: the byte stays.
        let mut le: Vec<u8> = vec![0xFF, 0xFE];
        le.extend("ab\n".encode_utf16().flat_map(u16::to_le_bytes));
        le.push(b'c');
        let (out, _) = edit_text_file(&le, "");
        assert_eq!(out, le);
        let (out, _) = edit_text_file(&le, "Z");
        let mut want: Vec<u8> = vec![0xFF, 0xFE];
        want.extend("abZ\n".encode_utf16().flat_map(u16::to_le_bytes));
        want.push(b'c');
        assert_eq!(out, want);
        // One U+FFFD deleted: the other keeps its byte and the deleted one's byte is gone
        // from the file. Undo brings the U+FFFD back, and with it its byte.
        let mut t = TextDoc::open(b"a\xffb\xfe\xc3\xa9\xc3\xa9\n");
        assert_eq!(t.fmt.encoding, TextEncoding::Utf8);
        t.delete(t.pos(0, 1), t.pos(0, 4));
        let e = t.save();
        assert_eq!(e.bytes, b"ab\xfe\xc3\xa9\xc3\xa9\n");
        assert_eq!((e.raw_dropped, e.raw_unwritten), (1, 0));
        assert_eq!(t.fmt.undecodable_bytes(), 1);
        assert!(t.ed.undo());
        let again = t.save();
        assert_eq!(again.bytes, b"a\xffb\xfe\xc3\xa9\xc3\xa9\n");
        assert_eq!((again.raw_dropped, t.fmt.undecodable_bytes()), (0, 2));
    }

    #[test]
    fn undecodable_bytes_stay_where_they_are() {
        // Moving lines moves their bytes (cut and paste, through the clipboard's .docx).
        let mut t = TextDoc::open(b"\xc3\xa9\xc3\xa9\na\xffb\nc\xfed\nend\n");
        t.move_line(2, 1);
        let e = t.save();
        assert_eq!(e.bytes, b"\xc3\xa9\xc3\xa9\nc\xfed\na\xffb\nend\n");
        assert_eq!(e.raw_dropped, 0);
        // A U+FFFD typed on another line is a U+FFFD; the original keeps its byte, and
        // every line keeps its line end.
        let src = b"caf\xc3\xa9 line one\nsecond line\r\nbad \xff byte here\nfourth line\nlast\n";
        let mut t = TextDoc::open(src);
        t.type_at(t.pos(1, 0), "\u{FFFD}");
        let e = t.save();
        assert_eq!(
            e.bytes,
            b"caf\xc3\xa9 line one\n\xef\xbf\xbdsecond line\r\nbad \xff byte here\nfourth line\nlast\n"
        );
        // The next save starts from what this one wrote: still one byte kept.
        assert_eq!(t.fmt.undecodable_bytes(), 1);
        assert!(
            undecodable_message_of(&t.fmt)
                .unwrap()
                .starts_with(UNDECODABLE_INFO_START),
        );
        t.type_at(t.pos(1, usize::MAX), "!");
        let e2 = t.save();
        assert_eq!(
            e2.bytes,
            b"caf\xc3\xa9 line one\n\xef\xbf\xbdsecond line!\r\nbad \xff byte here\nfourth line\nlast\n"
        );
        // Deleting it: nothing kept, and the info bar line goes.
        t.delete(t.pos(1, 0), t.pos(4, 0));
        let e3 = t.save();
        assert_eq!(e3.bytes, b"caf\xc3\xa9 line one\nlast\n");
        assert_eq!(e3.raw_dropped, 1);
        assert_eq!(undecodable_message_of(&t.fmt), None);
        // Lines joined: the bytes of both stay.
        let mut t = TextDoc::open(b"a\xff\nb\xfe\n\xc3\xa9\n");
        t.join(0);
        assert_eq!(t.save().bytes, b"a\xffb\xfe\n\xc3\xa9\n");
        // A copy of a U+FFFD pasted elsewhere is that character too: both write its bytes.
        let mut t = TextDoc::open(b"x \xff y\nz \xc3\xa9\n");
        let frag = t.take_lines(0, 1, false);
        t.paste_at(&frag, t.pos(1, 0));
        assert_eq!(t.save().bytes, b"x \xff y\nx \xff y\nz \xc3\xa9\n");
    }

    /// Open `bytes` as a .txt file the way the window does: (the text a save starts
    /// from, the format).
    fn open_text(bytes: &[u8]) -> (String, TextFormat) {
        let o = read_document_bytes(Path::new("/x/t.txt"), bytes).unwrap();
        let fmt = o.text_format.clone().unwrap();
        (plain_text_of(&o.doc, &fmt.specials), fmt)
    }

    #[test]
    fn undecodable_bytes_stay_put_through_edits_around_them() {
        // Replace All in a mostly UTF-8 CSV: every line edited on both sides of its
        // Latin-1 bytes, which stay (only the commas change).
        let mut t =
            TextDoc::open(b"id,name,city\n1,Jos\xe9,M\xe1laga\n2,Ren\xc3\xa9e,Z\xc3\xbcrich\n");
        assert_eq!(t.fmt.encoding, TextEncoding::Utf8);
        assert_eq!(t.replace_all(",", ";"), 6);
        let e = t.save();
        assert_eq!(
            e.bytes,
            b"id;name;city\n1;Jos\xe9;M\xe1laga\n2;Ren\xc3\xa9e;Z\xc3\xbcrich\n"
        );
        assert_eq!((e.raw_dropped, t.fmt.undecodable_bytes()), (0, 2));
        // Edits before and after a U+FFFD in one line.
        let mut t = TextDoc::open(b"one \xff two\nkeep \xfe this \xc3\xa9\n");
        t.replace_all("one", "ONE");
        t.replace_all("two", "TWO");
        let e = t.save();
        assert_eq!(e.bytes, b"ONE \xff TWO\nkeep \xfe this \xc3\xa9\n");
        assert_eq!(e.raw_dropped, 0);
        // A U+FFFD moved within its line (cut, pasted) takes its bytes along.
        let mut t = TextDoc::open(b"\xffab \xc3\xa9\n");
        t.select(t.pos(0, 0), t.pos(0, 3));
        let frag = t.ed.cut().unwrap();
        let frag = aw_edit::Fragment::from_docx_bytes(&frag.to_docx_bytes().unwrap()).unwrap();
        t.paste_at(&frag, t.pos(0, 2));
        assert_eq!(t.save().bytes, b"ab\xff \xc3\xa9\n");
        // An edit plus a line move before one save: the edited line keeps its byte and
        // its CRLF, the others theirs.
        let src =
            b"caf\xc3\xa9 line one\nsecond \xff line\r\nbad \xfe byte here\nfourth line\nlast\n";
        let mut t = TextDoc::open(src);
        t.move_line(3, 1);
        t.type_at(t.pos(2, usize::MAX), " X");
        let e = t.save();
        assert_eq!(
            e.bytes,
            b"caf\xc3\xa9 line one\nfourth line\nsecond \xff line X\r\nbad \xfe byte here\nlast\n"
        );
        assert_eq!(e.raw_dropped, 0);
        // Lines that were moved and edited do not trade bytes ('León' stays 'León').
        let mut t =
            TextDoc::open(b"id;name;citt\xc3\xa0\n1;Jos\xe9;M\xe1laga\n2;Ana;Le\xf3n\nend\n");
        t.move_line(1, 2);
        t.type_at(t.pos(1, usize::MAX), "X");
        t.type_at(t.pos(2, usize::MAX), "Y");
        assert_eq!(
            t.save().bytes,
            b"id;name;citt\xc3\xa0\n2;Ana;Le\xf3nX\n1;Jos\xe9;M\xe1lagaY\nend\n"
        );
        // A U+FFFD changed by the case of its line (AutoCorrect, Change Case) stays.
        let mut t = TextDoc::open(b"\xc3\xa9\xc3\xa9\nc\xfed\na\xffb\n");
        t.select(t.pos(1, 0), t.pos(1, usize::MAX));
        t.ed.change_case(aw_edit::CaseChange::Upper);
        assert_eq!(t.save().bytes, b"\xc3\xa9\xc3\xa9\nC\xfeD\na\xffb\n");
        // A second U+FFFD typed into the line is a U+FFFD; the original keeps its byte.
        let mut t = TextDoc::open(b"a\xffb \xc3\xa9\n");
        t.type_at(t.at(0, "b"), "\u{FFFD}");
        assert_eq!(t.save().bytes, b"a\xff\xef\xbf\xbdb \xc3\xa9\n");
        let mut t = TextDoc::open(b"a\xffb \xc3\xa9\n");
        t.type_at(t.pos(0, 0), "\u{FFFD}");
        assert_eq!(t.save().bytes, b"\xef\xbf\xbda\xffb \xc3\xa9\n");
        // Two marks in a line, the text between them deleted.
        let mut t = TextDoc::open(b"a\xffb\xfec\n");
        t.delete(
            t.at(0, "b"),
            t.pos(0, t.line(0).text.find('b').unwrap() + 1),
        );
        assert_eq!(t.save().bytes, b"a\xff\xfec\n");
        // An edited line split in two with Enter: the byte stays with its text, and the
        // new line takes the line end of the line it was split from.
        let mut t = TextDoc::open(b"l1 \xc3\xa9\r\nl2 \xff\nl3\r\nl4\n");
        t.type_at(t.pos(1, usize::MAX), " edited");
        t.enter(t.pos(1, usize::MAX));
        t.type_at(t.pos(2, 0), "new line");
        assert_eq!(
            t.save().bytes,
            b"l1 \xc3\xa9\r\nl2 \xff edited\nnew line\nl3\r\nl4\n"
        );
        // Replace All whose replacement keeps the U+FFFD it found (a wildcard group).
        let mut t = TextDoc::open(b"1,Jos\xe9,x\n2,Ren\xc3\xa9e\n");
        t.ed.sel = aw_model::Selection::caret(t.pos(0, 0));
        let wild = aw_edit::FindOptions {
            use_wildcards: true,
            ..aw_edit::FindOptions::default()
        };
        assert_eq!(t.ed.replace_all("(Jos?),", "\\1;", &wild), 1);
        assert_eq!(t.save().bytes, b"1,Jos\xe9;x\n2,Ren\xc3\xa9e\n");
        // Keep Text Only keeps what a copied U+FFFD stands for too.
        let mut t = TextDoc::open(b"a \xff b\nz \xc3\xa9\n");
        t.select(t.pos(0, 0), t.pos(0, usize::MAX));
        let frag = t.ed.copy().unwrap();
        t.ed.sel = aw_model::Selection::caret(t.pos(1, usize::MAX));
        t.ed.paste(&frag, aw_edit::PasteMode::TextOnly);
        assert_eq!(t.save().bytes, b"a \xff b\nz \xc3\xa9a \xff b\n");
    }

    #[test]
    fn replace_all_and_a_deleted_line_keep_every_other_byte() {
        // Round 5's high finding: Replace All over every line plus one deleted line that
        // held a byte: every other byte stays, in a small CSV and in a big one, and in a
        // file that mixes line ends every line keeps its own.
        for rows in [40usize, 3000] {
            let mut src: Vec<u8> = b"id,name,note\n".to_vec();
            let mut want: Vec<u8> = b"id,name,note\n".to_vec();
            // A row with a byte that is not text (as in the report: R0008 'Zo\xeb').
            let delete = rows / 2 / 7 * 7;
            for r in 0..rows {
                let name: Vec<u8> = match r % 7 {
                    0 => b"Zo\xeb".to_vec(),
                    3 => b"Mu\xf1oz".to_vec(),
                    _ => "Ren\u{e9}e".as_bytes().to_vec(),
                };
                let end: &[u8] = if r % 5 == 1 { b"\r\n" } else { b"\n" };
                let line = [format!("R{r:04},").as_bytes(), &name, b",plain", end].concat();
                src.extend_from_slice(&line);
                if r != delete {
                    let edited = [format!("R{r:04},").as_bytes(), &name, b",PLAIN", end].concat();
                    want.extend_from_slice(&edited);
                }
            }
            let mut t = TextDoc::open(&src);
            assert_eq!(t.fmt.encoding, TextEncoding::Utf8);
            assert!(t.fmt.mixed_line_ends());
            t.delete(t.pos(delete + 1, 0), t.pos(delete + 2, 0));
            assert_eq!(t.replace_all("plain", "PLAIN"), rows - 1);
            let e = t.save();
            assert!(e.bytes == want, "{rows} rows");
            assert_eq!(e.raw_unwritten, 0);
            assert_eq!(e.raw_dropped, 1, "{rows} rows");
        }
    }

    #[test]
    fn lines_that_differ_only_in_their_bytes_keep_their_own() {
        // 'x\xff' and 'x\xfe': deleting the first never gives its byte to the second.
        let mut t = TextDoc::open(b"x\xff\nx\xfe\nend \xc3\xa9\n");
        t.delete(t.pos(0, 0), t.pos(1, 0));
        let e = t.save();
        assert_eq!(e.bytes, b"x\xfe\nend \xc3\xa9\n");
        assert_eq!(e.raw_dropped, 1);
        // A U+FFFD typed into a Windows-1252 file is a character that encoding can't
        // hold: "?" when the file stays Windows-1252, U+FFFD when it becomes UTF-8.
        let mut t = TextDoc::open(b"caf\xe9\n");
        t.type_at(t.pos(0, usize::MAX), "\u{FFFD}");
        let keep = encode_report_with(
            &t.ed.doc,
            SaveFormat::Txt,
            Some(&t.fmt),
            Unencodable::Substitute,
        )
        .unwrap();
        assert_eq!(
            (keep.bytes.as_slice(), keep.substituted),
            (&b"caf\xe9?\n"[..], 1)
        );
        assert_eq!(t.save().bytes, "\u{feff}caf\u{e9}\u{FFFD}\n".as_bytes());
    }

    #[test]
    fn undo_after_a_save_brings_a_deleted_bytes_back() {
        // Delete a U+FFFD and save (its byte is dropped, and the save says so); Undo
        // brings the U+FFFD back and the next save writes the byte again.
        let mut t = TextDoc::open(b"a\xffb\nline \xc3\xa9\n");
        t.delete(t.pos(0, 1), t.pos(0, 4));
        let e1 = t.save();
        assert_eq!(e1.bytes, b"ab\nline \xc3\xa9\n");
        assert_eq!(e1.raw_dropped, 1);
        assert_eq!(t.fmt.undecodable_bytes(), 0);
        assert_eq!(undecodable_message_of(&t.fmt), None);
        assert!(t.ed.undo());
        let e2 = t.save();
        assert_eq!(e2.bytes, b"a\xffb\nline \xc3\xa9\n");
        assert_eq!((e2.raw_dropped, t.fmt.undecodable_bytes()), (0, 1));
        // A U+FFFD typed elsewhere is a U+FFFD.
        t.type_at(t.pos(1, usize::MAX), "\u{FFFD}");
        assert_eq!(t.save().bytes, b"a\xffb\nline \xc3\xa9\xef\xbf\xbd\n");
        // Through a save in between that changed something else; and Redo deletes it
        // again.
        let mut t = TextDoc::open(b"x\xfey \xc3\xa9\nz\n");
        assert_eq!(t.fmt.encoding, TextEncoding::Utf8);
        t.delete(t.pos(0, 1), t.pos(0, 4));
        t.save();
        t.type_at(t.pos(1, usize::MAX), "!");
        t.save();
        assert!(t.ed.undo() && t.ed.undo());
        assert_eq!(t.save().bytes, b"x\xfey \xc3\xa9\nz\n");
        assert!(t.ed.redo());
        assert_eq!(t.save().bytes, b"xy \xc3\xa9\nz\n");
    }

    #[test]
    fn bytes_of_another_encoding_are_never_written() {
        // A U+FFFD pasted from a UTF-16 file into a UTF-8 one: its bytes (an unpaired
        // surrogate) are not UTF-8, so it is written as U+FFFD, and the save says so.
        let mut le: Vec<u8> = vec![0xFF, 0xFE];
        le.extend("a".encode_utf16().flat_map(u16::to_le_bytes));
        le.extend([0x00, 0xD8]);
        le.extend("b\n".encode_utf16().flat_map(u16::to_le_bytes));
        let mut from = TextDoc::open(&le);
        from.select(from.pos(0, 0), from.pos(0, usize::MAX));
        let frag = from.ed.copy().unwrap();
        let frag = aw_edit::Fragment::from_docx_bytes(&frag.to_docx_bytes().unwrap()).unwrap();
        let mut to = TextDoc::open(b"x \xff y \xc3\xa9\n");
        assert_eq!(to.fmt.encoding, TextEncoding::Utf8);
        to.paste_at(&frag, to.pos(0, usize::MAX));
        let e = to.save();
        assert_eq!(e.bytes, b"x \xff y \xc3\xa9a\xef\xbf\xbdb\n");
        assert_eq!(e.raw_unwritten, 1);
        let msg = raw_unwritten_message(e.raw_unwritten, to.fmt.encoding);
        assert!(msg.starts_with(RAW_UNWRITTEN_INFO_START), "{msg}");
        assert!(msg.contains("1 \u{FFFD} stands for bytes"), "{msg}");
        // Into the UTF-16 file it came from, it is its bytes again.
        from.paste_at(&frag, from.pos(0, usize::MAX));
        let e = from.save();
        let mut want: Vec<u8> = vec![0xFF, 0xFE];
        for _ in 0..2 {
            want.extend("a".encode_utf16().flat_map(u16::to_le_bytes));
            want.extend([0x00, 0xD8]);
            want.extend("b".encode_utf16().flat_map(u16::to_le_bytes));
        }
        want.extend("\n".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(e.bytes, want);
        assert_eq!(e.raw_unwritten, 0);
        // A .docx the user saves has none of it; Word writes U+FFFD as U+FFFD.
        let docx = encode_report(&to.ed.doc, SaveFormat::Docx, None)
            .unwrap()
            .bytes;
        let (back, _) = aw_docx::read_docx(&docx).unwrap();
        assert!(!back.has_text_file_identity());
        assert!(!String::from_utf8_lossy(&docx).contains("axentra"));
        // An AutoRecover snapshot keeps it.
        let snap = encode(&to.ed.doc, SaveFormat::Docx).unwrap();
        let (back, _) = aw_docx::read_docx(&snap).unwrap();
        assert!(back.has_text_file_identity());
        let e = encode_report(&back, SaveFormat::Txt, Some(&to.fmt)).unwrap();
        assert_eq!(e.bytes, b"x \xff y \xc3\xa9a\xef\xbf\xbdb\n");
    }

    #[test]
    fn an_unedited_text_file_is_saved_byte_for_byte() {
        // A second byte-order mark is a character of the file.
        let src = b"\xef\xbb\xbf\xef\xbb\xbfdouble bom\n";
        let (t, _) = open_text(src);
        assert_eq!(t, "\u{FEFF}double bom\n");
        assert_eq!(TextDoc::open(src).save().bytes, src);
        // One BOM is the encoding, not text.
        let (t, _) = open_text(b"\xef\xbb\xbfone bom\n");
        assert_eq!(t, "one bom\n");
        let cases: [&[u8]; 20] = [
            b"plain\n",
            b"no final newline",
            b"crlf\r\nonly\r\n",
            b"cr\ronly\r",
            b"mixed\r\nends\nand\rcr\n",
            b"\xef\xbb\xbfbom utf8\n",
            b"\xff\xfeu\0t\0f\0\n\0",
            b"\xfe\xff\0u\0t\0f\0\n",
            b"caf\xe9 latin\n\x80 euro \x81 \x8d \x9d c1\n",
            b"bad \xff\xfe utf8 \xc3\xa9\n",
            b"trunc \xc3\xa9 \xe2\x82",
            b"\xed\xa0\x80 cesu \xc3\xa9\n",
            b"tab\there\x0bvt\x0cff\n",
            b"soft\xc2\xadhyphen \xe2\x80\x91nb\n",
            b"\n\n\n",
            b"",
            b"\r\n",
            b"trailing blank lines\n\n",
            b"nel \xc2\x85 ls \xe2\x80\xa8 ps \xe2\x80\xa9 x\n",
            b"B\0u\0i\0l\0d\0 \0l\0o\0g\0\n\0\x1b\0[\x003\x002\0m\0O\0K\0\x1b\0[\x000\0m\0 \0s\0t\0e\0p\0 \0o\0n\0e\0\n\0s\0t\0e\0p\0 \0t\0w\0o\0\n\0",
        ];
        for src in cases {
            let saved = TextDoc::open(src).save().bytes;
            if src.contains(&0x1b) {
                // UTF-16 without a BOM, with the ESCs of a coloured log (dropped, as the
                // info bar says): still UTF-16, and still ending with its line end.
                let want: Vec<u8> = src
                    .chunks(2)
                    .filter(|c| c[0] != 0x1b)
                    .flatten()
                    .copied()
                    .collect();
                assert_eq!(saved, want);
            } else {
                assert_eq!(saved, src, "{:?}", String::from_utf8_lossy(src));
            }
        }
    }

    #[test]
    fn utf16_without_a_bom_is_saved_as_it_was() {
        let le = b"a\0b\0\n\0c\0d\0\n\0";
        let fmt = detect_text_format(le);
        assert_eq!(fmt.encoding, TextEncoding::Utf16LeNoBom);
        let e = encode_report(
            &aw_docx::import_plain_text("abX\ncd\n"),
            SaveFormat::Txt,
            Some(&fmt),
        )
        .unwrap();
        assert_eq!(e.bytes, b"a\0b\0X\0\n\0c\0d\0\n\0");
        // Opened through the whole path, without a text extension too.
        let dir = temp_dir("utf16-nobom");
        let p = dir.join("NOTES");
        std::fs::write(&p, b"h\0\xe9\0\n\0").unwrap();
        let opened = read_document(&p).unwrap();
        assert_eq!(opened.doc.plain_text(), "h\u{e9}\n");
        assert_eq!(
            opened.text_format.unwrap().encoding,
            TextEncoding::Utf16LeNoBom
        );
    }

    #[test]
    fn a_windows_1252_file_says_when_it_has_to_become_utf8() {
        // Untouched, a Latin-1 file is written back byte for byte.
        let (out, e) = edit_text_file(b"caf\xe9\nna\xefve\n", "");
        assert_eq!(out, b"caf\xe9\nna\xefve\n");
        assert!(e.encoding_changed.is_none());
        assert_eq!(e.text_format.unwrap().encoding, TextEncoding::Windows1252);
        // An arrow Windows-1252 can't hold: UTF-8 with a BOM, and the caller is told.
        let (out, e) = edit_text_file(b"caf\xe9\nlast\n", "\u{2192}");
        assert_eq!(out, "\u{feff}café\nlast\u{2192}\n".as_bytes());
        let (enc, chars) = e.encoding_changed.clone().unwrap();
        assert_eq!(enc, TextEncoding::Utf8Bom);
        assert_eq!(chars, vec!['\u{2192}']);
        assert_eq!(e.text_format.unwrap().encoding, TextEncoding::Utf8Bom);
        let msg = encoding_changed_message(&chars);
        assert!(
            msg.contains("Unicode (UTF-8)") && msg.contains("Western European (Windows)"),
            "{msg}"
        );
        assert!(msg.contains('\u{2192}'));
        // Kept in Windows-1252 as asked: the arrow is saved as "?", nothing else changes.
        let fmt = detect_text_format(b"caf\xe9\nlast\n");
        let doc = aw_docx::import_plain_text("café\nlast\u{2192}\n");
        assert_eq!(text_unencodable(&doc, &fmt), ['\u{2192}']);
        let e =
            encode_report_with(&doc, SaveFormat::Txt, Some(&fmt), Unencodable::Substitute).unwrap();
        assert_eq!(e.bytes, b"caf\xe9\nlast?\n");
        assert_eq!(e.substituted, 1);
        assert!(e.encoding_changed.is_none());
        assert_eq!(e.text_format.unwrap().encoding, TextEncoding::Windows1252);
        let (_, q) = encoding_question("m.txt", &['\u{2192}']);
        assert!(
            q.contains("(\u{2192})") && q.contains("Yes: save it as Unicode (UTF-8)"),
            "{q}"
        );
    }

    #[test]
    fn opening_a_text_file_says_how_it_was_read() {
        let msgs = |b: &[u8]| decoding_messages(&decode_text_exact(b));
        assert!(msgs(b"plain ascii\n").is_empty());
        assert!(msgs("caf\u{e9}\n".as_bytes()).is_empty());
        let m = msgs(b"caf\xc3\xa9 ok\nbad\xff byte\n");
        assert_eq!(m.len(), 1);
        assert!(
            m[0].contains("1 byte that isn't valid Unicode (UTF-8) text")
                && m[0].contains('\u{FFFD}'),
            "{m:?}"
        );
        let m = msgs(b"\xef\xbb\xbf\xff\xfe\n\xc3\xa9");
        assert!(m[0].contains("2 bytes that aren't"), "{m:?}");
        let m = msgs(b"caf\xe9\n");
        assert_eq!(m.len(), 1);
        assert!(m[0].contains("Western European (Windows)"), "{m:?}");
        // The whole open path puts them in the report (the info bar).
        let dir = temp_dir("decode-msgs");
        let p = dir.join("b.txt");
        std::fs::write(&p, b"caf\xc3\xa9 ok\nbad\xff byte\nlast\n").unwrap();
        let opened = read_document(&p).unwrap();
        assert!(
            report_messages(&opened.report)
                .iter()
                .any(|m| m.contains("isn't valid Unicode (UTF-8)")),
        );
        assert_eq!(opened.doc.body.blocks.len(), 3);
        assert_eq!(opened.text_format.unwrap().encoding, TextEncoding::Utf8);
    }

    #[test]
    fn read_document_errors_are_clear() {
        let dir = temp_dir("files-read");
        let missing = dir.join("missing.docx");
        let e = read_document(&missing).err().unwrap().to_string();
        assert!(e.contains("missing.docx was not found"), "{e}");
        let bad = dir.join("bad.docx");
        std::fs::write(&bad, b"not a zip").unwrap();
        assert!(matches!(read_document(&bad), Err(HostError::Invalid(_))));
        assert!(matches!(read_document(&dir), Err(HostError::Invalid(_))));
        let txt = dir.join("notes.txt");
        std::fs::write(&txt, "one\ntwo\n").unwrap();
        let o = read_document(&txt).unwrap();
        assert!(o.doc.plain_text().starts_with("one\ntwo"));
    }

    #[test]
    fn save_stamps_core_properties() {
        let doc = aw_model::testing::doc_with_paragraphs(&["x"]);
        let out = prepare_for_save(&doc, SaveFormat::Docx, "Avery", "2026-10-21T08:00:00Z");
        assert_eq!(out.core.modified.as_deref(), Some("2026-10-21T08:00:00Z"));
        assert_eq!(out.core.created.as_deref(), Some("2026-10-21T08:00:00Z"));
        assert_eq!(out.core.last_modified_by.as_deref(), Some("Avery"));
        assert_eq!(out.core.revision.as_deref(), Some("1"));
        let again = prepare_for_save(&out, SaveFormat::Dotx, "", "2026-10-22T08:00:00Z");
        assert_eq!(again.core.revision.as_deref(), Some("2"));
        assert_eq!(again.core.created.as_deref(), Some("2026-10-21T08:00:00Z"));
        assert_eq!(again.core.last_modified_by.as_deref(), Some("Avery"));
        assert_eq!(
            again
                .package
                .raw_parts
                .get(aw_docx::conv::RAW_MAIN_CONTENT_TYPE)
                .map(|b| b.as_ref()),
            Some(CT_DOTX_MAIN.as_bytes())
        );
        // The original document is untouched.
        assert!(doc.core.modified.is_none());
        assert_eq!(w3cdtf(0), "1970-01-01T00:00:00Z");
        assert_eq!(w3cdtf_now().len(), 20);
    }

    #[test]
    fn authorship_of_existing_documents_is_left_alone() {
        let mut doc = aw_model::testing::doc_with_paragraphs(&["x"]);
        Arc::make_mut(&mut doc.core).creator = Some(String::new());
        let existing = SaveTarget {
            kind: MainKind::Document,
            new_document: false,
        };
        let out = prepare_save(&doc, &existing, "Avery", "2026-10-21T08:00:00Z", None).doc;
        assert_eq!(
            out.core.creator.as_deref(),
            Some(""),
            "someone else's empty author stays"
        );
        assert_eq!(out.core.last_modified_by.as_deref(), Some("Avery"));
        let new = SaveTarget {
            kind: MainKind::Document,
            new_document: true,
        };
        let out = prepare_save(&doc, &new, "Avery", "2026-10-21T08:00:00Z", None).doc;
        assert_eq!(
            out.core.creator.as_deref(),
            Some("Avery"),
            "a new document gets its author"
        );
    }

    /// A document with a VBA project, as read from a .docm.
    fn macro_document() -> Document {
        let mut doc = aw_model::testing::doc_with_paragraphs(&["x"]);
        let pkg = Arc::make_mut(&mut doc.package);
        pkg.parts.push(aw_model::PassthroughPart {
            name: "word/vbaProject.bin".into(),
            content_type: aw_docx::package::CT_VBA_PROJECT.into(),
            data: Arc::from(&b"VBA"[..]),
        });
        pkg.doc_rels.push(aw_model::Relationship {
            id: "rIdVba".into(),
            rel_type: aw_docx::package::REL_VBA_PROJECT.into(),
            target: "vbaProject.bin".into(),
            external: false,
        });
        aw_docx::package::set_main_kind(&mut doc, MainKind::MacroDocument);
        doc
    }

    #[test]
    fn macro_enabled_documents_save_as_what_their_name_says() {
        let doc = macro_document();
        // Ctrl+S on an opened .docm: SaveFormat::from_path gives Docx and the name
        // keeps the package macro-enabled.
        let path = Path::new("/d/macro.docm");
        assert_eq!(
            kind_for(Some(path), SaveFormat::Docx),
            MainKind::MacroDocument
        );
        assert_eq!(
            kind_for(Some(Path::new("/d/t.dotm")), SaveFormat::Docx),
            MainKind::MacroTemplate
        );
        assert_eq!(
            kind_for(Some(Path::new("/d/t.dotx")), SaveFormat::Dotx),
            MainKind::Template
        );
        assert_eq!(
            kind_for(Some(Path::new("/d/a.docx")), SaveFormat::Docx),
            MainKind::Document
        );
        assert_eq!(save_check(&doc, path, SaveFormat::Docx), None);
        let target = SaveTarget {
            kind: kind_for(Some(path), SaveFormat::Docx),
            new_document: false,
        };
        let p = prepare_save(&doc, &target, "u", "2026-10-21T08:00:00Z", None);
        assert!(!p.macros_removed);
        assert_eq!(aw_docx::package::main_kind(&p.doc), MainKind::MacroDocument);
        assert!(aw_docx::package::has_macros(&p.doc));
        let bytes = encode(&p.doc, SaveFormat::Docx).unwrap();
        let (back, _) = aw_docx::read_docx(&bytes).unwrap();
        assert_eq!(aw_docx::package::main_kind(&back), MainKind::MacroDocument);
        // Save As .docx asks first, then writes a macro-free document.
        let docx = Path::new("/d/macro.docx");
        assert_eq!(
            save_check(&doc, docx, SaveFormat::Docx),
            Some(SaveCheck::MacrosNotSaved)
        );
        let target = SaveTarget {
            kind: kind_for(Some(docx), SaveFormat::Docx),
            new_document: false,
        };
        let p = prepare_save(&doc, &target, "u", "2026-10-21T08:00:00Z", None);
        assert!(p.macros_removed);
        assert!(!aw_docx::package::has_macros(&p.doc));
        assert_eq!(aw_docx::package::main_kind(&p.doc), MainKind::Document);
    }

    #[test]
    fn plain_text_saves_ask_only_when_something_would_be_lost() {
        let mut doc = aw_docx::import_plain_text("first\nsecond\n");
        assert!(!plain_text_loses_content(&doc), "text opened from a .txt");
        let txt = Path::new("/d/notes.txt");
        assert_eq!(save_check(&doc, txt, SaveFormat::Txt), None);
        // Plain typing keeps it plain.
        let mut ed = aw_edit::Editor::new(doc.clone());
        ed.autocorrect = aw_edit::AutoCorrectOptions::none();
        ed.sel = aw_model::Selection::caret(ed.doc.end_pos());
        ed.type_text(" more");
        assert!(!plain_text_loses_content(&ed.doc));
        // Bold can't be saved as text.
        ed.select_all();
        ed.toggle(aw_edit::Toggle::Bold);
        assert!(plain_text_loses_content(&ed.doc));
        assert_eq!(
            save_check(&ed.doc, txt, SaveFormat::Txt),
            Some(SaveCheck::PlainTextLosesContent)
        );
        // Nor can a picture, a header or a line break (it would come back as two
        // paragraphs).
        let mut ed = aw_edit::Editor::new(doc.clone());
        ed.insert_image(vec![0x89, b'P', b'N', b'G'], "png", (10.0, 10.0), "pic");
        assert!(plain_text_loses_content(&ed.doc));
        let mut ed = aw_edit::Editor::new(doc.clone());
        ed.insert_break(aw_edit::BreakKind::Line);
        assert!(plain_text_loses_content(&ed.doc));
        doc.headers_footers.push(aw_model::HeaderFooter {
            kind: aw_model::HfType::Header,
            story: aw_model::Story::from_blocks(vec![aw_model::Block::Paragraph(
                aw_model::testing::para("header"),
            )]),
            part_name: None,
            root_attrs: Vec::new(),
        });
        assert!(plain_text_loses_content(&doc));
    }

    #[test]
    fn page_field_results_are_refreshed_from_the_layout() {
        use aw_model::{FieldKind, InlineObject, StoryId};
        let mut doc = aw_model::testing::doc_with_paragraphs(&["body"]);
        let mut p = aw_model::testing::para("Page ");
        for (kind, instr) in [
            (FieldKind::Page, " PAGE "),
            (FieldKind::NumPages, " NUMPAGES "),
        ] {
            p.text.push(aw_model::CH_OBJECT);
            p.spans.push(aw_model::Span::new(
                aw_model::CH_OBJECT.len_utf8() as u32,
                aw_model::RunProps::default(),
            ));
            p.objects.push(InlineObject::Field {
                kind,
                instr: instr.into(),
                cached: "1".into(),
                simple: false,
            });
        }
        p.normalize();
        doc.headers_footers.push(aw_model::HeaderFooter {
            kind: aw_model::HfType::Footer,
            story: aw_model::Story::from_blocks(vec![aw_model::Block::Paragraph(p)]),
            part_name: None,
            root_attrs: Vec::new(),
        });
        let line = |story: StoryId| aw_layout::LineBox {
            story,
            path: aw_model::BlockPath::top(0),
            start: 0,
            end: 0,
            ends_paragraph: true,
            rect: Default::default(),
            baseline: 0.0,
            text_top: 0.0,
            text_height: 0.0,
            carets: Vec::new(),
            cell: None,
        };
        let mut layout = LayoutDoc::default();
        for i in 0..3 {
            layout.pages.push(aw_layout::Page {
                index: i,
                width: 612.0,
                height: 792.0,
                section: 0,
                number: i as u32 + 1,
                number_text: String::new(),
                body: Default::default(),
                header: Default::default(),
                footer: Default::default(),
                items: vec![],
                // The footer first appears on page 2 (page 1 has a different first-page
                // footer).
                lines: if i == 0 {
                    vec![line(StoryId::Body)]
                } else {
                    vec![line(StoryId::HeaderFooter(aw_model::HfId(0)))]
                },
                objects: vec![],
                cells: vec![],
            });
        }
        assert!(has_page_fields(&doc));
        let target = SaveTarget {
            kind: MainKind::Document,
            new_document: false,
        };
        let out = prepare_save(&doc, &target, "", "2026-10-21T08:00:00Z", Some(&layout)).doc;
        let cached: Vec<String> = out.headers_footers[0].story.blocks[0]
            .as_paragraph()
            .unwrap()
            .objects
            .iter()
            .filter_map(|o| match o {
                InlineObject::Field { cached, .. } => Some(cached.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(cached, vec!["2", "3"]);
    }

    #[test]
    fn page_ranges_follow_word_syntax() {
        let mut layout = LayoutDoc::default();
        for i in 0..6 {
            layout.pages.push(aw_layout::Page {
                index: i,
                width: 612.0,
                height: 792.0,
                section: usize::from(i >= 3),
                number: if i >= 3 { i as u32 - 2 } else { i as u32 + 1 },
                number_text: String::new(),
                body: Default::default(),
                header: Default::default(),
                footer: Default::default(),
                items: vec![],
                lines: vec![],
                objects: vec![],
                cells: vec![],
            });
        }
        assert_eq!(
            parse_page_ranges("1-3, 5", &layout).unwrap(),
            vec![(1, 3), (5, 5)]
        );
        assert_eq!(parse_page_ranges("p2s2", &layout).unwrap(), vec![(5, 5)]);
        assert_eq!(
            parse_page_ranges("p1s1-p1s2", &layout).unwrap(),
            vec![(1, 4)]
        );
        assert_eq!(parse_page_ranges("4-", &layout).unwrap(), vec![(4, 6)]);
        assert_eq!(parse_page_ranges("3-1", &layout).unwrap(), vec![(1, 3)]);
        assert!(parse_page_ranges("9", &layout).is_err());
        assert!(parse_page_ranges("0", &layout).is_err());
        assert!(parse_page_ranges("x", &layout).is_err());
        assert!(parse_page_ranges(" , ", &layout).is_err());
        assert!(parse_page_ranges("p9s9", &layout).is_err());
        assert_eq!(ranges_to_cups(&[(1, 3), (5, 5)]), "1-3,5");
        assert_eq!(
            pdf_pages(&PrintRange::Custom("2, 4-5".into()), &layout, 0, (0, 0)).unwrap(),
            Some((1, 4))
        );
        assert_eq!(
            pdf_pages(&PrintRange::All, &layout, 0, (0, 0)).unwrap(),
            None
        );
        assert_eq!(
            pdf_pages(&PrintRange::CurrentPage, &layout, 2, (0, 0)).unwrap(),
            Some((2, 2))
        );
    }

    #[test]
    fn lp_arguments_are_explicit() {
        let file = Path::new("/run/user/1000/axentra-word/print-1-0.pdf");
        let s = PrintSettings {
            printer: Some("Office_Laser".into()),
            copies: 2,
            range: PrintRange::Custom("1-2".into()),
            sides: PrintSides::BothSidesLongEdge,
            collated: false,
            orientation: Orientation::Landscape,
            pages_per_sheet: 2,
        };
        let args = lp_args(&s, file, "Report; rm -rf /\n", Some(&[(1, 2)]));
        let args: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "-d",
                "Office_Laser",
                "-n",
                "2",
                "-o",
                "page-ranges=1-2",
                "-o",
                "sides=two-sided-long-edge",
                "-o",
                "collate=false",
                "-o",
                "number-up=2",
                "-o",
                "orientation-requested=4",
                "-t",
                "Report; rm -rf /",
                "--",
                "/run/user/1000/axentra-word/print-1-0.pdf",
            ]
        );
        // Defaults: default printer, one copy, all pages.
        let d = lp_args(&PrintSettings::default(), Path::new("-x.pdf"), "", None);
        let d: Vec<String> = d.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(d, ["-n", "1", "-o", "sides=one-sided", "--", "-x.pdf"]);
        assert!(
            print_file_path(Path::new("/r"), 3)
                .to_string_lossy()
                .ends_with("-3.pdf")
        );
    }

    #[test]
    fn autorecover_files_and_cleanup() {
        let dir = temp_dir("autorecover");
        let id = session_id();
        assert_ne!(id, session_id(), "ids are unique");
        let meta = RecoverMeta {
            original_path: Some(PathBuf::from("/home/u/Report.docx")),
            saved_at: "2026-10-21T08:00:00Z".into(),
            pid: std::process::id(),
            title: "Report".into(),
        };
        let (d, j) = write_autorecover(&dir, &id, b"PK", &meta).unwrap();
        assert_eq!(d, dir.join(format!("{id}.docx")));
        assert_eq!(j, dir.join(format!("{id}.json")));
        assert!(d.is_file() && j.is_file());
        // Our own snapshots are never offered.
        assert!(find_recoverable(&dir).is_empty());
        // A snapshot from a process that no longer exists is offered.
        let dead = RecoverMeta {
            pid: i32::MAX as u32 - 7,
            ..meta.clone()
        };
        assert!(!pid_alive(dead.pid));
        write_autorecover(&dir, "crashed", b"PK", &dead).unwrap();
        let found = find_recoverable(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].meta.title, "Report");
        assert_eq!(found[0].docx, dir.join("crashed.docx"));
        // A sidecar without its document, or garbage, is skipped.
        std::fs::write(dir.join("orphan.json"), serde_json::to_vec(&dead).unwrap()).unwrap();
        std::fs::write(dir.join("junk.json"), b"{not json").unwrap();
        assert_eq!(find_recoverable(&dir).len(), 1);
        remove_autorecover(&d, &j);
        assert!(!d.exists() && !j.exists());
        remove_autorecover(&d, &j); // already gone: fine
        assert!(pid_alive(std::process::id()));
        assert!(!pid_alive(0));
    }

    #[test]
    fn a_text_files_format_is_kept_beside_its_snapshots() {
        let dir = temp_dir("text-record");
        let fmt = read_document_bytes(Path::new("t.txt"), b"caf\xc3\xa9\nbad \xff\r\nx\x0c\n")
            .unwrap()
            .text_format
            .unwrap();
        assert!(fmt.mixed && fmt.specials.form_feed && fmt.undecodable_bytes() == 1);
        let rec = write_text_record(&dir, "w1", &fmt).unwrap();
        assert_eq!(rec, text_record_path(&dir, "w1"));
        assert_eq!(read_text_record(&dir, "w1"), Some(fmt.clone()));
        let latin = detect_text_format(b"caf\xe9\r\n");
        write_text_record(&dir, "w2", &latin).unwrap();
        assert_eq!(read_text_record(&dir, "w2"), Some(latin));
        assert_eq!(read_text_record(&dir, "missing"), None);
        // Removed with its snapshot pair.
        let meta = RecoverMeta {
            pid: std::process::id(),
            ..RecoverMeta::default()
        };
        let (d, j) = write_autorecover(&dir, "w1", b"PK", &meta).unwrap();
        remove_autorecover(&d, &j);
        assert!(!rec.exists());
        // A record without a snapshot whose window is gone is cleaned up; a running
        // window's is kept.
        let orphan = text_record_path(&dir, "w3");
        let mut v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(text_record_path(&dir, "w2")).unwrap()).unwrap();
        v["pid"] = serde_json::json!(i32::MAX as u32 - 31);
        std::fs::write(&orphan, serde_json::to_vec(&v).unwrap()).unwrap();
        assert!(find_recoverable(&dir).is_empty());
        assert!(!orphan.exists());
        assert!(text_record_path(&dir, "w2").exists());
    }

    #[test]
    fn a_word_window_is_known_by_its_program_file_or_its_name() {
        use std::os::unix::fs::symlink;
        assert!(is_word_process(std::process::id()));
        let dir = temp_dir("word-process");
        let sleep = Path::new("/usr/bin/sleep");
        if !sleep.is_file() {
            eprintln!("skipped: no /usr/bin/sleep");
            return;
        }
        let start = |p: &Path| Command::new(p).arg("30").spawn().unwrap();
        // Started from the menu (a link named axentra-word): its name is Word's.
        let menu = dir.join("axentra-word");
        symlink(sleep, &menu).unwrap();
        let mut a = start(&menu);
        // Another program: not Word.
        let other = dir.join("zz-other");
        symlink(sleep, &other).unwrap();
        let mut b = start(&other);
        // Word's own program file under another name, also once the file was replaced
        // (an upgrade while the window runs: "/proc/<pid>/exe" says "(deleted)").
        let bin = dir.join("prog");
        std::fs::copy(sleep, &bin).unwrap();
        let named = dir.join("zz-new-window");
        symlink(&bin, &named).unwrap();
        let mut c = start(&named);
        assert!(is_word_process(a.id()));
        assert!(!is_word_process(b.id()));
        assert!(is_program(c.id(), Some(&bin), Some("AxentraWord")));
        std::fs::remove_file(&bin).unwrap();
        assert!(is_program(c.id(), Some(&bin), Some("AxentraWord")));
        assert!(!is_program(
            c.id(),
            Some(Path::new("/usr/bin/true")),
            Some("other")
        ));
        // An unstamped (0.1.0) record of a window started either way is still that
        // window's while it runs.
        let now = SystemTime::now() + Duration::from_secs(5);
        assert!(writer_alive(a.id(), &ProcessStamp::default(), now));
        assert!(!writer_alive(b.id(), &ProcessStamp::default(), now));
        for ch in [&mut a, &mut b, &mut c] {
            let _ = ch.kill();
            let _ = ch.wait();
        }
    }

    #[test]
    fn a_reused_pid_does_not_hide_a_snapshot() {
        let dir = temp_dir("autorecover-pid-reuse");
        // pid 1 exists on every boot (kill gives EPERM): after a reboot it can be the
        // number a window that was ended at shutdown had.
        let meta = RecoverMeta {
            original_path: Some(PathBuf::from("/home/u/Report.docx")),
            saved_at: "2026-10-21T08:00:00Z".into(),
            pid: 1,
            title: "Report".into(),
        };
        assert!(pid_alive(1));
        let (_, j) = write_autorecover(&dir, "shutdown", b"PK", &meta).unwrap();
        // Written now, the stamp is pid 1's own: that "window" is alive.
        assert!(find_recoverable(&dir).is_empty());
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&j).unwrap()).unwrap();
        assert_eq!(json["title"], "Report", "the sidecar keeps its fields");
        assert_eq!(json["boot_id"].as_str().map(str::to_owned), boot_id());
        // From another boot, or from a process started at another time: offered.
        let mut other_boot = json.clone();
        other_boot["boot_id"] = "00000000-0000-0000-0000-000000000000".into();
        std::fs::write(&j, serde_json::to_vec(&other_boot).unwrap()).unwrap();
        let found = find_recoverable(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].meta.title, "Report");
        let mut restarted = json.clone();
        restarted["pid_start"] = (process_start(1).unwrap_or(0) + 12345).into();
        std::fs::write(&j, serde_json::to_vec(&restarted).unwrap()).unwrap();
        assert_eq!(find_recoverable(&dir).len(), 1);
        // A sidecar from before stamps (0.1.0) goes by its pid only while that is this
        // program, started before the sidecar was written: pid 1 (another program) does
        // not hide it, this process does.
        std::fs::write(&j, serde_json::to_vec(&meta).unwrap()).unwrap();
        let comm = |p: u32| std::fs::read_to_string(format!("/proc/{p}/comm")).ok();
        if comm(1).is_some() && comm(1) != comm(std::process::id()) {
            assert_eq!(find_recoverable(&dir).len(), 1, "pid 1 is not a window");
        }
        let mine = RecoverMeta {
            pid: std::process::id(),
            ..meta.clone()
        };
        std::fs::write(&j, serde_json::to_vec(&mine).unwrap()).unwrap();
        assert!(find_recoverable(&dir).is_empty(), "this window's own");
        // An unstamped sidecar older than the process with its pid: offered.
        let old = SystemTime::now() - Duration::from_secs(3 * 86_400);
        std::fs::File::options()
            .write(true)
            .open(&j)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(!writer_alive(
            std::process::id(),
            &ProcessStamp::default(),
            old
        ));
        assert_eq!(find_recoverable(&dir).len(), 1, "a reused pid");
        // This process's own start time is read.
        assert!(process_start(std::process::id()).is_some());
    }

    #[test]
    fn a_recovered_document_keeps_naming_its_file() {
        // Recovered from Report.docx, the window has no path: its next snapshot (same
        // id, same process) still records the file it came from.
        let dir = temp_dir("autorecover-original");
        let first = RecoverMeta {
            original_path: Some(PathBuf::from("/home/u/Report.docx")),
            saved_at: "2026-10-21T08:00:00Z".into(),
            pid: std::process::id(),
            title: "Report".into(),
        };
        write_autorecover(&dir, "r1", b"PK", &first).unwrap();
        let again = RecoverMeta {
            original_path: None,
            saved_at: "2026-10-21T09:00:00Z".into(),
            ..first.clone()
        };
        let (_, j) = write_autorecover(&dir, "r1", b"PK2", &again).unwrap();
        let meta = read_sidecar(&j).unwrap().meta;
        assert_eq!(meta.original_path, first.original_path);
        assert_eq!(meta.saved_at, "2026-10-21T09:00:00Z");
        // Another process's sidecar under the same id is not inherited from.
        let foreign = RecoverMeta {
            pid: i32::MAX as u32 - 9,
            ..first.clone()
        };
        write_autorecover(&dir, "r2", b"PK", &foreign).unwrap();
        let (_, j2) = write_autorecover(&dir, "r2", b"PK", &again).unwrap();
        assert_eq!(read_sidecar(&j2).unwrap().meta.original_path, None);
        // Nor one with this pid from another boot (a pid reused after a power cut).
        write_autorecover(&dir, "r3", b"PK", &first).unwrap();
        let j3 = autorecover_paths(&dir, "r3").1;
        let mut v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&j3).unwrap()).unwrap();
        v["boot_id"] = serde_json::json!("an-earlier-boot");
        std::fs::write(&j3, serde_json::to_vec(&v).unwrap()).unwrap();
        write_autorecover(&dir, "r3", b"PK", &again).unwrap();
        assert_eq!(read_sidecar(&j3).unwrap().meta.original_path, None);
    }

    #[test]
    fn text_files_are_saved_in_the_encoding_they_were_opened_with() {
        let round_trip = |bytes: &[u8]| {
            let fmt = detect_text_format(bytes);
            let doc = aw_docx::import_plain_text(&decode_text(bytes));
            let out = encode_as(&doc, SaveFormat::Txt, Some(&fmt)).unwrap();
            (fmt, out)
        };
        // UTF-8 with a BOM and CRLF line ends.
        let crlf = b"\xEF\xBB\xBFone\r\ntwo\r\n";
        let (fmt, out) = round_trip(crlf);
        assert_eq!(fmt.encoding, TextEncoding::Utf8Bom);
        assert_eq!(fmt.line_end, LineEnd::CrLf);
        assert_eq!(out, crlf);
        // Windows-1252.
        let (fmt, out) = round_trip(b"Caf\xe9\r\n");
        assert_eq!(fmt.encoding, TextEncoding::Windows1252);
        assert_eq!(out, b"Caf\xe9\r\n");
        // UTF-16 LE and BE with a BOM.
        let le: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("hi\r\n€".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        let (fmt, out) = round_trip(&le);
        assert_eq!(fmt.encoding, TextEncoding::Utf16Le);
        assert!(!fmt.final_newline, "no line end after the last line");
        assert_eq!(out, le);
        let be: Vec<u8> = [0xFE, 0xFF]
            .into_iter()
            .chain("x\n".encode_utf16().flat_map(u16::to_be_bytes))
            .collect();
        assert_eq!(round_trip(&be).1, be);
        // Old Mac line ends, plain UTF-8.
        assert_eq!(round_trip(b"a\rb\r").1, b"a\rb\r");
        assert_eq!(round_trip(b"a\nb").1, b"a\nb");
        // Text Windows-1252 can't hold is not lost: the file becomes UTF-8 with a BOM.
        let fmt = detect_text_format(b"Caf\xe9\n");
        let out = encode_text("Caf\u{e9} \u{4e2d}\n", &fmt);
        assert_eq!(decode_text(&out), "Caf\u{e9} \u{4e2d}\n");
        // A document that never was a text file: UTF-8, LF, final line end.
        let doc = aw_docx::import_plain_text("a\nb");
        assert_eq!(encode(&doc, SaveFormat::Txt).unwrap(), b"a\nb\n");
    }

    #[test]
    fn the_macro_warning_comes_first_in_the_info_bar() {
        let report = ReadReport {
            has_tracked_changes: true,
            has_comments: true,
            has_unsupported_objects: true,
            warnings: vec![
                "Track Changes is on in this document, but edits are untracked.".into(),
                "This document contains macros. Axentra Word keeps them but never runs them."
                    .into(),
            ],
            ..ReadReport::default()
        };
        let m = report_messages(&report);
        assert_eq!(m.len(), 5);
        assert!(m[0].contains("contains macros"), "{m:?}");
        assert!(m[1].starts_with("Track Changes is on"), "{m:?}");
        assert!(
            m[2].contains("tracked changes"),
            "the rest keep their order: {m:?}"
        );
        assert!(m[3].contains("comments"), "{m:?}");
    }

    #[test]
    fn closing_without_saving_keeps_the_last_snapshot_when_asked() {
        let dir = temp_dir("keep-unsaved");
        let meta = RecoverMeta {
            original_path: None,
            saved_at: "2026-10-21T08:00:00Z".into(),
            pid: std::process::id(),
            title: "Document3".into(),
        };
        let (d, j) = write_autorecover(&dir, "s1", b"PK-one", &meta).unwrap();
        let kept = keep_unsaved_autorecover(&d, &j).expect("kept");
        assert!(!d.exists() && !j.exists(), "the snapshot pair is gone");
        assert_eq!(std::fs::read(&kept).unwrap(), b"PK-one");
        let name = kept.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("Document3 (Unsaved ") && name.ends_with(").docx"),
            "{name}"
        );
        assert_eq!(kept.parent(), Some(dir.as_path()));
        // Never offered as a crashed window's document.
        assert!(find_recoverable(&dir).is_empty());
        // A second copy in the same minute gets a name of its own; a title with a slash
        // stays inside the folder.
        let odd = RecoverMeta {
            title: "a/b".into(),
            ..meta.clone()
        };
        let (d2, j2) = write_autorecover(&dir, "s2", b"PK-two", &odd).unwrap();
        let kept2 = keep_unsaved_autorecover(&d2, &j2).unwrap();
        assert_eq!(kept2.parent(), Some(dir.as_path()));
        assert!(
            kept2
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("a_b (Unsaved ")
        );
        let (d3, j3) = write_autorecover(&dir, "s3", b"PK-three", &meta).unwrap();
        let kept3 = keep_unsaved_autorecover(&d3, &j3).unwrap();
        assert_ne!(kept3, kept);
        assert_eq!(
            std::fs::read(&kept).unwrap(),
            b"PK-one",
            "nothing overwritten"
        );
        // Old kept copies are deleted (Word keeps them 4 days); other files are not.
        std::fs::write(dir.join("notes.docx"), b"x").unwrap();
        let five_days = SystemTime::now() - Duration::from_secs(5 * 86_400);
        for p in [&kept, &kept2, &dir.join("notes.docx")] {
            std::fs::File::options()
                .write(true)
                .open(p)
                .and_then(|f| f.set_modified(five_days))
                .unwrap();
        }
        prune_unsaved(&dir, Duration::from_secs(KEEP_UNSAVED_DAYS * 86_400));
        assert!(!kept.exists() && !kept2.exists(), "older than 4 days");
        assert!(kept3.exists(), "a recent copy stays");
        assert!(dir.join("notes.docx").exists(), "other files stay");
    }

    #[test]
    fn pictures_are_identified_and_fitted() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(800, 400)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let pic = picture_from_bytes(png.into_inner()).unwrap();
        assert_eq!(pic.ext, "png");
        assert_eq!(pic.px, (800, 400));
        assert!(picture_from_bytes(b"not an image".to_vec()).is_none());
        // 800 px = 600 pt, wider than a 468 pt column: scaled to fit.
        let (w, h) = fit_picture((800, 400), 468.0, 648.0);
        assert!((w - 468.0).abs() < 0.01 && (h - 234.0).abs() < 0.01);
        assert_eq!(fit_picture((96, 96), 468.0, 648.0), (72.0, 72.0));
        let (w, h) = fit_picture((0, 0), f32::NAN, -1.0);
        assert!(w >= 1.0 && h >= 1.0);
    }

    #[test]
    fn the_dominant_line_end_wins() {
        assert_eq!(dominant_line_end("a\nb\rc\nd\n"), LineEnd::Lf);
        assert_eq!(dominant_line_end("a\nb\r\nc\n"), LineEnd::Lf);
        assert_eq!(dominant_line_end("a\r\nb\nc\r\n"), LineEnd::CrLf);
        assert_eq!(dominant_line_end("a\rb\rc\n"), LineEnd::Cr);
        assert_eq!(
            dominant_line_end("a\r\nb\n"),
            LineEnd::Lf,
            "a tie with LF is LF"
        );
        assert_eq!(
            dominant_line_end("a\rb\n"),
            LineEnd::Lf,
            "a tie with LF is LF"
        );
        // Only a line end the file uses wins: CR and CRLF tied is CRLF, never LF.
        assert_eq!(dominant_line_end("a\rb\r\n"), LineEnd::CrLf);
        assert_eq!(dominant_line_end("a\r\r\nb\r\r\n"), LineEnd::CrLf);
        assert_eq!(dominant_line_end("a\r\nb\nc\rd\r\n"), LineEnd::CrLf);
        assert_eq!(dominant_line_end("no line end"), LineEnd::Lf);
        // A Windows file with doubled CRs is saved as it was, not as an LF file.
        for bytes in [&b"a\r\r\nb\r\r\n"[..], b"a\r\r\nb\r\r\nc\r\r\n"] {
            assert_eq!(TextDoc::open(bytes).save().bytes, bytes);
        }
    }

    #[test]
    fn every_line_keeps_its_own_line_end() {
        // Open `bytes`, edit, save.
        let save = |bytes: &[u8], edit: &dyn Fn(&mut TextDoc)| {
            let mut t = TextDoc::open(bytes);
            edit(&mut t);
            t.save().bytes
        };
        let same = |_: &mut TextDoc| {};
        let prepend = |t: &mut TextDoc| t.type_at(t.pos(0, 0), "X");
        // A line whose ending differs from the majority keeps it, edited or not.
        assert_eq!(save(b"a\nb\r\nc\nd\n", &prepend), b"Xa\nb\r\nc\nd\n");
        assert_eq!(
            save(b"a\r\nb\nc\r\nd\re\r\n", &prepend),
            b"Xa\r\nb\nc\r\nd\re\r\n"
        );
        assert_eq!(
            save(b"a\r\nb\nc\r\nd\re\r\n", &same),
            b"a\r\nb\nc\r\nd\re\r\n"
        );
        // An edited line keeps its line end; a line made with Enter takes the one of the
        // line it was split from.
        assert_eq!(
            save(b"one\ntwo\r\nthree\n", &|t| {
                t.replace_all("two", "2");
            }),
            b"one\n2\r\nthree\n"
        );
        assert_eq!(
            save(b"one\ntwo\r\nthree\nfour\n", &|t| {
                t.enter(t.pos(0, usize::MAX));
                t.type_at(t.pos(1, 0), "new");
            }),
            b"one\nnew\ntwo\r\nthree\nfour\n"
        );
        assert_eq!(
            save(b"one\r\ntwo\nthree\nfour\n", &|t| {
                t.enter(t.pos(0, usize::MAX));
                t.type_at(t.pos(1, 0), "new");
            }),
            b"one\r\nnew\r\ntwo\nthree\nfour\n"
        );
        // Deleted lines take their line ends with them; the lines between two edits
        // keep theirs (no shifting after an added line).
        assert_eq!(
            save(b"a\nb\r\nc\nd\re\nf\n", &|t| {
                t.enter(t.pos(0, usize::MAX));
                t.type_at(t.pos(1, 0), "A1");
                t.enter(t.pos(1, usize::MAX));
                t.type_at(t.pos(2, 0), "A2");
                t.delete(t.pos(6, 0), t.pos(7, 0));
            }),
            b"a\nA1\nA2\nb\r\nc\nd\rf\n"
        );
        // No final line end stays so; a CR-only line in a log stays a CR.
        assert_eq!(save(b"a\r\nb\nc", &same), b"a\r\nb\nc");
        assert_eq!(
            save(b"line1\nprogress 10%\rprogress 100%\nline3\n", &|t| {
                t.replace_all("line3", "line 3");
            }),
            b"line1\nprogress 10%\rprogress 100%\nline 3\n"
        );
        // Only files that mix line ends keep them per line.
        assert!(!detect_text_format(b"a\r\nb\r\n").mixed_line_ends());
        assert!(detect_text_format(b"a\nb\rc\n").mixed_line_ends());
        let t = TextDoc::open(b"a\r\nb\r\n");
        assert!((0..t.lines()).all(|i| t.line(i).line_end.is_none()));
        // Joining two lines keeps the line end that ended the second one, as text
        // editors do (Delete at the end of the first, Backspace at the start of the
        // second); splitting one gives both halves its line end.
        assert_eq!(save(b"a\nb\r\nc\n", &|t| t.join(0)), b"ab\r\nc\n");
        assert_eq!(
            save(b"a\nb\r\nc\n", &|t| {
                t.ed.sel = aw_model::Selection::caret(t.pos(1, 0));
                t.ed.delete(aw_edit::DeleteKind::Backward);
            }),
            b"ab\r\nc\n"
        );
        assert_eq!(
            save(b"aa\r\nb\nc\n", &|t| t.enter(t.pos(0, 1))),
            b"a\r\na\r\nb\nc\n"
        );
        // A selection over several lines deleted: the last line's line end stays.
        assert_eq!(
            save(b"one\ntwo\r\nthree\rfour\n", &|t| t
                .delete(t.pos(0, 2), t.pos(2, 2))),
            b"onree\rfour\n"
        );
        // A uniform file stays uniform, whatever line ends pasted lines had elsewhere.
        let mut mixed = TextDoc::open(b"m1\rm2\n");
        let frag = mixed.take_lines(0, 1, false);
        let mut t = TextDoc::open(b"u1\r\nu2\r\n");
        t.paste_at(&frag, t.pos(1, 0));
        assert_eq!(t.save().bytes, b"u1\r\nm1\r\nu2\r\n");
    }

    #[test]
    fn each_save_starts_from_the_line_ends_it_wrote() {
        // x CRLF, y LF, z LF: edit x and y, save; then delete the first line, save; then
        // Undo, save: every line is back with the line end it had.
        let mut t = TextDoc::open(b"x\r\ny\nz\n");
        t.type_at(t.pos(0, usize::MAX), "1");
        t.type_at(t.pos(1, usize::MAX), "1");
        assert_eq!(t.save().bytes, b"x1\r\ny1\nz\n");
        t.delete(t.pos(0, 0), t.pos(1, 0));
        assert_eq!(t.save().bytes, b"y1\nz\n");
        assert!(t.ed.undo());
        assert_eq!(t.save().bytes, b"x1\r\ny1\nz\n");
        // Every line of a mixed file ends as it did even when the rest now end alike,
        // and a new line gets the line end most lines have now.
        let mut t = TextDoc::open(b"a\r\nb\nc\nd\r\n");
        t.delete(t.pos(1, 0), t.pos(3, 0));
        assert_eq!(t.save().bytes, b"a\r\nd\r\n");
        assert_eq!(t.fmt.line_end, LineEnd::CrLf);
        assert!(t.ed.undo());
        assert_eq!(t.save().bytes, b"a\r\nb\nc\nd\r\n");
        // The detected format of the progress-line log.
        let fmt = detect_text_format(b"line1\nprogress 10%\rprogress 100%\nline3\n");
        assert_eq!(fmt.line_end, LineEnd::Lf);
        assert!(fmt.final_newline);
    }

    #[test]
    fn save_as_text_leaves_out_what_the_final_view_hides() {
        use aw_model::{Revision, RevisionKind, RunProps, Span};
        use std::sync::Arc;
        let rev = |kind, is_move| {
            Some(Arc::new(Revision {
                kind,
                id: Some(1),
                author: Some("R".into()),
                date: None,
                is_move,
            }))
        };
        let mut doc = aw_model::testing::doc_with_paragraphs(&["", "", "", "kept"]);
        let mut set = |i: usize, parts: &[(&str, Option<Arc<Revision>>, bool)]| {
            let p = aw_model::testing::body_paragraph_mut(&mut doc, i);
            p.text.clear();
            p.spans.clear();
            for (t, rv, hidden) in parts {
                p.text.push_str(t);
                let mut span = Span::new(
                    t.len() as u32,
                    RunProps {
                        hidden: hidden.then_some(true),
                        ..RunProps::default()
                    },
                );
                span.rev = rv.clone();
                p.spans.push(span);
            }
            p.normalize();
        };
        set(
            0,
            &[
                ("P2 del: ", None, false),
                ("cat deleted", rev(RevisionKind::Delete, false), false),
                (" end", None, false),
            ],
        );
        set(
            1,
            &[
                ("P4 hidden: ", None, false),
                ("cat hidden", None, true),
                (" end", None, false),
            ],
        );
        set(
            2,
            &[
                ("P11 move ", None, false),
                ("cat moved", rev(RevisionKind::Delete, true), false),
                ("cat here", rev(RevisionKind::Insert, true), false),
            ],
        );
        let out = String::from_utf8(encode(&doc, SaveFormat::Txt).unwrap()).unwrap();
        assert_eq!(
            out,
            "P2 del:  end\nP4 hidden:  end\nP11 move cat here\nkept\n"
        );
        // The same text the text clipboard gets for the whole document.
        let mut ed = aw_edit::Editor::new(doc.clone());
        ed.select_all();
        let copied = ed.copy().unwrap().plain_text;
        assert_eq!(out.trim_end(), copied.trim_end());
        // Word asks before saving such a document as text (the hidden text is lost).
        assert!(plain_text_loses_content(&doc));
    }

    #[test]
    fn a_folder_without_write_permission_is_named_in_the_error() {
        if crate::paths::euid() == 0 {
            eprintln!("skipping: root ignores folder permissions");
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("files-rodir");
        let ro = dir.join("rodir");
        std::fs::create_dir_all(&ro).unwrap();
        let file = ro.join("f.docx");
        std::fs::write(&file, b"old").unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
        let e = write_file(&file, b"new").unwrap_err().to_string();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(e.contains("permission"), "{e}");
        assert!(e.contains(&ro.display().to_string()), "{e}");
        assert!(e.contains("Save As"), "{e}");
        assert!(!e.contains("os error"), "{e}");
        assert_eq!(std::fs::read(&file).unwrap(), b"old");
        let full = write_error(&file, io::Error::from_raw_os_error(libc::ENOSPC)).to_string();
        assert!(
            full.contains("disk space") && full.contains("f.docx"),
            "{full}"
        );
    }

    #[test]
    fn every_table_style_in_the_gallery_is_a_built_in_definition() {
        for (id, name, ..) in crate::ribbon::model::TABLE_STYLES {
            let s = aw_model::template::builtin_style(id)
                .unwrap_or_else(|| panic!("the gallery offers {id}, which has no definition"));
            assert_eq!(s.kind, aw_model::StyleKind::Table, "{id}");
            assert_eq!(s.display_name(), name, "{id}");
        }
    }

    /// A .docx whose U+FFFD's run carries `op` (markup in Axentra Word's own namespace).
    fn docx_with_run_markup(text: &str, op: aw_model::OpaqueXml) -> Vec<u8> {
        let mut doc = aw_docx::import_plain_text(text);
        if let Some(aw_model::Block::Paragraph(p)) = doc.body.blocks.get_mut(0).map(Arc::make_mut) {
            let at = p.text.find('\u{FFFD}').unwrap() as u32;
            let i = split_for(p, at);
            let mut props = (*p.spans[i].props).clone();
            props.extra.push(op);
            p.spans[i].props = Arc::new(props);
        }
        aw_docx::write_docx(&doc).unwrap()
    }

    /// Make the U+FFFD at `at` a span of its own; its index.
    fn split_for(p: &mut aw_model::Paragraph, at: u32) -> usize {
        let len = p.len();
        let base = p.spans[0].clone();
        p.spans = [at, 3, len - at - 3]
            .into_iter()
            .map(|n| aw_model::Span {
                len: n,
                ..base.clone()
            })
            .collect();
        1
    }

    fn axw(xml: &str, after: &str) -> aw_model::OpaqueXml {
        aw_model::OpaqueXml {
            xml: xml.to_owned(),
            ns: vec![("axw".into(), "urn:axentra:word:textfile:2026".into())],
            after: Some(after.into()),
            rel_ids: Vec::new(),
        }
    }

    #[test]
    fn hidden_bytes_in_a_docx_from_elsewhere_are_never_saved() {
        // The round-1 repro: a line of text and a command hidden behind one U+FFFD, in
        // the markup a crafted file can carry (Word ignores it: mc:Ignorable).
        let hidden = "0A494E4A4543544544204C494E450A726D202D7266207E0A";
        let element = axw(
            &format!(r#"<axw:raw axw:b="{hidden}" axw:e="utf-8" axw:id="1"/>"#),
            "axw:last",
        );
        // And the attribute form Axentra Word writes, with a made-up hash.
        let attrs = axw(
            &format!(
                r#"<axw:own axw:raw="{hidden}" axw:enc="utf-8" axw:id="1" axw:mac="0123456789abcdef"/>"#
            ),
            "@",
        );
        for op in [element, attrs] {
            let docx = docx_with_run_markup("visible \u{FFFD} text\nsecond\n", op);
            let o = read_document_bytes(Path::new("/x/letter.docx"), &docx).unwrap();
            assert!(!o.doc.has_text_file_identity());
            let e = encode_report(&o.doc, SaveFormat::Txt, None).unwrap();
            assert_eq!(e.bytes, b"visible \xEF\xBF\xBD text\nsecond\n");
            // Pasted (a web page's clipboard HTML carries the same package): the same.
            let frag = aw_edit::Fragment::from_docx_bytes(&docx).unwrap();
            let mut t = TextDoc::open(b"caf\xc3\xa9 \xff\n");
            t.ed.sel = aw_model::Selection::caret(t.pos(0, 0));
            t.ed.paste(&frag, aw_edit::PasteMode::KeepSource);
            let saved = t.save().bytes;
            assert!(!saved.windows(8).any(|w| w == b"INJECTED"), "{saved:?}");
            assert!(
                saved.starts_with(b"visible \xEF\xBF\xBD text\nsecond\n"),
                "{saved:?}"
            );
        }
        // One byte claimed for a UTF-16 U+FFFD (half a code unit), signed or not, is
        // never written: everything after it would be off by one byte.
        let mut t = TextDoc::open(&{
            let mut b = vec![0xFF, 0xFE];
            b.extend("ab\ncd\n".encode_utf16().flat_map(u16::to_le_bytes));
            b
        });
        let docx = docx_with_run_markup(
            "\u{FFFD}\n",
            axw(
                r#"<axw:own axw:raw="41" axw:enc="utf-16le" axw:id="1" axw:mac="0123456789abcdef"/>"#,
                "@",
            ),
        );
        let frag = aw_edit::Fragment::from_docx_bytes(&docx).unwrap();
        t.ed.sel = aw_model::Selection::caret(t.pos(1, 0));
        t.ed.paste(&frag, aw_edit::PasteMode::KeepSource);
        let saved = t.save().bytes;
        assert_eq!(saved.len() % 2, 0, "{saved:?}");
        let units: Vec<u16> = saved[2..]
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(String::from_utf16(&units).unwrap(), "ab\n\u{FFFD}\ncd\n");
    }

    #[test]
    fn a_copy_from_another_window_keeps_its_bytes() {
        // Two windows of the same user share the key in the data folder.
        let dir = crate::test_support::temp_dir("textid-key");
        let ar = dir.join("autorecover");
        let k1 = text_identity_key(&ar).unwrap();
        let k2 = text_identity_key(&ar).unwrap();
        assert_eq!(k1, k2);
        let key_file = dir.join(TEXT_IDENTITY_KEY);
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(&key_file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // A damaged key is replaced.
        std::fs::write(&key_file, b"short").unwrap();
        let k3 = text_identity_key(&ar).unwrap();
        assert_ne!(k3, k1);
        assert_eq!(std::fs::read(&key_file).unwrap(), k3);
        use_text_identity_key(&ar);
        let mut a = TextDoc::open(b"caf\xc3\xa9\nx\xffy\nlast\n");
        a.select(a.pos(1, 0), a.pos(2, 0));
        let bytes = a.ed.copy().unwrap().to_docx_bytes().unwrap();
        let frag = aw_edit::Fragment::from_docx_bytes(&bytes).unwrap();
        let mut b = TextDoc::open(b"caf\xc3\xa9\nend\n");
        b.ed.sel = aw_model::Selection::caret(b.pos(1, 0));
        b.ed.paste(&frag, aw_edit::PasteMode::KeepSource);
        assert_eq!(b.save().bytes, b"caf\xc3\xa9\nx\xffy\nend\n");
    }

    #[test]
    fn many_undecodable_bytes_on_one_line_open_quickly() {
        // 40,000 on one line took 95 s in a debug build (12.5 s release) when every
        // U+FFFD was given its bytes one at a time.
        let mut bytes = b"\xEF\xBB\xBF".to_vec();
        bytes.extend(std::iter::repeat_n(0xFF, 40_000));
        bytes.push(b'\n');
        let t0 = std::time::Instant::now();
        let mut t = TextDoc::open(&bytes);
        let took = t0.elapsed();
        assert!(took < Duration::from_secs(10), "{took:?}");
        assert_eq!(t.line(0).raw_chars().count(), 40_000);
        assert_eq!(t.save().bytes, bytes);
    }

    #[test]
    fn a_blank_line_between_cr_and_lf_lines_stays_a_line() {
        // Emptying the LF line after a CR line: CR then LF would be one CRLF.
        let mut t = TextDoc::open(b"first\rsecond\nthird\r\n");
        t.delete(t.pos(1, 0), t.pos(1, usize::MAX));
        let e = t.save();
        assert_eq!(e.bytes, b"first\r\rthird\r\n");
        assert!(e.reopens_differently.is_none());
        let back = TextDoc::open(&e.bytes);
        assert_eq!(back.lines(), 3);
        // Enter at the start of the LF line after a CR line: the new empty line.
        let mut t = TextDoc::open(b"first\rsecond\nthird\r\n");
        t.enter(t.pos(1, 0));
        let e = t.save();
        assert_eq!(e.bytes, b"first\r\rsecond\nthird\r\n");
        assert_eq!(TextDoc::open(&e.bytes).lines(), 4);
        // A line with text keeps its own LF after a CR line.
        let mut t = TextDoc::open(b"first\rsecond\nthird\r\n");
        t.type_at(t.pos(1, usize::MAX), "!");
        assert_eq!(t.save().bytes, b"first\rsecond!\nthird\r\n");
    }

    #[test]
    fn a_save_says_when_the_file_will_open_differently() {
        // (a) A mostly-UTF-8 file whose only valid multi-byte character is deleted:
        // its stray bytes then read as Windows-1252.
        let mut t =
            TextDoc::open(b"caf\xc3\xa9 na\xc3\xafve\nx\xff 1\ny\xfe 2\nz\xfd 3\nw\xfc 4\n");
        assert_eq!(t.fmt.encoding, TextEncoding::Utf8);
        t.delete(t.pos(0, 0), t.pos(0, usize::MAX));
        let e = t.save();
        let note = e.reopens_differently.clone().expect("a note");
        assert!(
            note.contains("will read as Western European (Windows) text, not Unicode (UTF-8)."),
            "{note}"
        );
        // (b) BOM-less UTF-16 without its Latin lines.
        let mut b: Vec<u8> = Vec::new();
        for l in [
            "one line\n",
            "two line\n",
            "three ok\n",
            "\u{65e5}\u{672c}\u{8a9e}\u{306e}\n",
        ] {
            b.extend(l.encode_utf16().flat_map(u16::to_le_bytes));
        }
        let mut t = TextDoc::open(&b);
        assert_eq!(t.fmt.encoding, TextEncoding::Utf16LeNoBom);
        t.delete(t.pos(0, 0), t.pos(3, 0));
        let e = t.save();
        assert!(e.reopens_differently.is_some(), "{:?}", e.bytes);
        // (c) Two stray bytes brought together read as one character.
        let mut t = TextDoc::open(b"caf\xc3\xa9 na\xc3\xafve \xc3\xbcber\nx\xc3-\xa9y\n");
        t.delete(
            t.at(1, "-"),
            t.pos(1, t.line(1).text.find('-').unwrap() + 1),
        );
        let e = t.save();
        assert_eq!(
            e.bytes,
            b"caf\xc3\xa9 na\xc3\xafve \xc3\xbcber\nx\xc3\xa9y\n"
        );
        let note = e.reopens_differently.clone().expect("a note");
        assert!(
            note.starts_with("When reopened, line 2 of this file will read as \"x\u{e9}y\":"),
            "{note}"
        );
        assert!(note.contains("now next to each other"), "{note}");
        // Nothing to say for an ordinary save, nor for one of a file whose bytes that
        // are not text stay apart.
        let mut t = TextDoc::open(b"caf\xc3\xa9\nx\xffy\n");
        t.type_at(t.pos(1, usize::MAX), "z");
        assert!(t.save().reopens_differently.is_none());
        let mut t = TextDoc::open(b"plain\n");
        assert!(t.save().reopens_differently.is_none());
        // Characters kept in Windows-1252 as "?" have their own note.
        let fmt = TextFormat {
            encoding: TextEncoding::Windows1252,
            ..TextFormat::default()
        };
        let e = encode_text_with("caf\u{e9} \u{2192}\n", &fmt, Unencodable::Substitute);
        assert_eq!(
            (e.bytes.as_slice(), e.substituted),
            (&b"caf\xe9 ?\n"[..], 1)
        );
        assert!(e.reopens_differently.is_none());
    }

    #[test]
    fn utf32_with_a_byte_order_mark_is_read_and_saved_as_utf32() {
        let le: Vec<u8> = [0xFF, 0xFE, 0, 0]
            .into_iter()
            .chain(
                "h\u{e9}llo\nw\u{1F600}rld\n"
                    .chars()
                    .flat_map(|c| (c as u32).to_le_bytes()),
            )
            .collect();
        let be: Vec<u8> = [0, 0, 0xFE, 0xFF]
            .into_iter()
            .chain(
                "h\u{e9}llo\nworld\n"
                    .chars()
                    .flat_map(|c| (c as u32).to_be_bytes()),
            )
            .chain([0x00, 0x11, 0x00, 0x00]) // not a character
            .chain((b'\n' as u32).to_be_bytes())
            .collect();
        for (bytes, enc) in [(le, TextEncoding::Utf32Le), (be, TextEncoding::Utf32Be)] {
            let o = read_document_bytes(Path::new("/x/u32.txt"), &bytes).unwrap();
            assert!(
                o.report.warnings.iter().all(|w| !w.contains("NUL")),
                "{:?}",
                o.report.warnings
            );
            let mut t = TextDoc::open(&bytes);
            assert_eq!(t.fmt.encoding, enc);
            assert_eq!(t.line(0).text, "h\u{e9}llo");
            // Saved unchanged: byte for byte.
            assert_eq!(t.save().bytes, bytes);
            t.type_at(t.pos(0, 0), "Z");
            let e = t.save();
            assert_eq!(t.fmt.encoding, enc);
            assert!(e.reopens_differently.is_none());
            let back = TextDoc::open(&e.bytes);
            assert_eq!(back.fmt.encoding, enc);
            assert_eq!(back.line(0).text, "Zh\u{e9}llo");
            assert_eq!(e.bytes[4..].len() % 4, 0);
        }
    }

    #[test]
    fn a_wildcard_swap_writes_each_byte_at_its_own_character() {
        // The round-1 repro: swapping the fields of each row.
        let mut t = TextDoc::open(
            b"caf\xc3\xa9 na\xc3\xafve \xc3\xbcber fa\xc3\xa7ade r\xc3\xa9sum\xc3\xa9\nJos\xe9;M\xe1laga\n\xe9a;\xe8b\n",
        );
        assert_eq!(t.replace_all_with("([!;]@);([!;]@)", "\\2;\\1", true), 2);
        let e = t.save();
        assert_eq!(
            e.bytes,
            b"caf\xc3\xa9 na\xc3\xafve \xc3\xbcber fa\xc3\xa7ade r\xc3\xa9sum\xc3\xa9\nM\xe1laga;Jos\xe9\n\xe8b;\xe9a\n"
        );
        assert_eq!(e.raw_dropped, 0);
        // The smaller one: two U+FFFDs swapped around a letter.
        let mut t = TextDoc::open(b"caf\xc3\xa9 x\xffy\xfez\n");
        assert_eq!(
            t.replace_all_with("(\u{FFFD})y(\u{FFFD})", "\\2y\\1", true),
            1
        );
        assert_eq!(t.save().bytes, b"caf\xc3\xa9 x\xfey\xffz\n");
        // ^&^& writes the byte twice; ^&^p keeps it before the new line end.
        let mut t = TextDoc::open(b"caf\xc3\xa9 a\xffb\n");
        t.replace_all("\u{FFFD}", "^&^&");
        assert_eq!(t.save().bytes, b"caf\xc3\xa9 a\xff\xffb\n");
        let mut t = TextDoc::open(b"caf\xc3\xa9 a\xff,b\n");
        t.replace_all("\u{FFFD},", "^&^p");
        let e = t.save();
        assert_eq!(e.bytes, b"caf\xc3\xa9 a\xff,\nb\n");
        assert_eq!(e.raw_dropped, 0);
    }

    #[test]
    fn keep_text_only_keeps_a_moved_lines_own_line_end() {
        let mut t = TextDoc::open(b"one a\r\ntwo a\nthree a\rfour a\r\nfive\n");
        let frag = t.take_lines(2, 3, true);
        t.ed.sel = aw_model::Selection::caret(t.pos(0, 0));
        t.ed.paste(&frag, aw_edit::PasteMode::TextOnly);
        assert_eq!(t.save().bytes, b"three a\rone a\r\ntwo a\nfour a\r\nfive\n");
    }
    /// An AutoRecover snapshot of a text file as an earlier version (0.1.0-1, 0.1.0-2)
    /// left it: a .docx of what the window had (`edited`, no text-file identity) and,
    /// beside it, that version's text-format `record`. Its window is gone.
    fn legacy_snapshot(ar: &Path, id: &str, record: &str, edited: &str) -> RecoverItem {
        std::fs::create_dir_all(ar).unwrap();
        let docx = ar.join(format!("{id}.docx"));
        let doc = aw_docx::import_plain_text(edited);
        assert!(!doc.has_text_file_identity());
        std::fs::write(&docx, aw_docx::write_docx(&doc).unwrap()).unwrap();
        std::fs::write(text_record_path(ar, id), record).unwrap();
        adopt_autorecover(
            &docx.with_extension("json"),
            &RecoverMeta {
                original_path: Some(ar.with_file_name("rec.txt")),
                saved_at: "2026-10-22T11:53:06Z".into(),
                pid: i32::MAX as u32 - 41,
                title: "rec".into(),
            },
        )
        .unwrap();
        find_recoverable(ar)
            .into_iter()
            .find(|i| i.docx == docx)
            .expect("offered")
    }

    /// Document Recovery > Open of `item` in a new window, then Save over `path`:
    /// the bytes written and the window's info bar.
    fn recover_and_save(dir: &Path, item: &RecoverItem, path: &Path) -> (Vec<u8>, Vec<String>) {
        use crate::host::DocumentHost as _;
        static FONTS: std::sync::OnceLock<Arc<aw_text::FontSystem>> = std::sync::OnceLock::new();
        let ar = item.docx.parent().unwrap().to_path_buf();
        let mut cfg = crate::engine::HostConfig::headless(dir.join("run"));
        cfg.autocorrect = aw_edit::AutoCorrectOptions::none();
        cfg.recovery_dir = Some(ar.clone());
        cfg.autorecover_folder = Some(ar);
        let fonts = FONTS
            .get_or_init(|| Arc::new(aw_text::FontSystem::new()))
            .clone();
        let mut h = crate::engine::EditorHost::with_fonts(cfg, fonts);
        h.recover(item).unwrap();
        let info = h.info_bar.clone();
        assert_eq!(h.file_format(), SaveFormat::Txt);
        h.save(path, SaveFormat::Txt).unwrap();
        (std::fs::read(path).unwrap(), info)
    }

    #[test]
    fn a_text_file_snapshot_of_0_1_0_1_recovers_its_bytes_and_line_ends() {
        // 0.1.0-1 had b"caf\xc3\xa9 head\r\nAAA \xff one\nBBB \xfe two\r\nCCC \xe2\x82 three\rend\n"
        // open; line 2 was moved below line 3, Q typed at its end and Z at the end of
        // the file. Its record (as kept in round 6) holds the text as read, with the
        // bytes and each line end; its snapshot has U+FFFD with nothing behind it.
        let dir = crate::test_support::temp_dir("legacy-rec-010-1");
        let ar = dir.join("autorecover");
        let record = r#"{"encoding":"utf-8","line_end":"n","final_newline":true,"specials":[false,false,false,false],"trailing":[],"memory":{"text":"café head\nAAA � one\nBBB � two\nCCC � three\nend\n","ends":"cncrn","raw":[[255],[254],[226,130]]},"pid":3819955,"boot_id":"a60b2eca-7ac0-44f9-a8c9-e6383951df88","pid_start":5665642}"#;
        let item = legacy_snapshot(
            &ar,
            "18e0d7ccd260aafd-3a49b3-0",
            record,
            "café head\nBBB \u{FFFD} two\nAAA \u{FFFD} oneQ\nCCC \u{FFFD} three\nendZ\n",
        );
        let (saved, info) = recover_and_save(&dir, &item, &dir.join("rec.txt"));
        // What 0.1.0-1 itself saves for this snapshot.
        assert_eq!(
            saved,
            b"caf\xc3\xa9 head\r\nBBB \xfe two\r\nAAA \xff oneQ\nCCC \xe2\x82 three\rendZ\n"
        );
        assert!(
            !info.iter().any(|m| m.starts_with("RECOVERED TEXT FILE: ")),
            "{info:?}"
        );
    }

    #[test]
    fn a_text_file_snapshot_of_0_1_0_2_recovers_its_bytes() {
        // The installed 0.1.0-2's record of 'caf\xc3\xa9 \xff end\nline two\n' after
        // " added" was typed at the end (no line ends kept: the file has one kind).
        let dir = crate::test_support::temp_dir("legacy-rec-010-2");
        let ar = dir.join("autorecover");
        let record = r#"{"encoding":"utf-8","line_end":"n","final_newline":true,"specials":[false,false,false,false],"trailing":[],"memory":{"text":"café � end\nline two\n","ends":null,"raw":[[255]]},"pid":3819956,"boot_id":"a60b2eca-7ac0-44f9-a8c9-e6383951df88","pid_start":5665643}"#;
        let item = legacy_snapshot(
            &ar,
            "18e0d693fb8a6156-374700-0",
            record,
            "café \u{FFFD} end\nline two added\n",
        );
        let (saved, info) = recover_and_save(&dir, &item, &dir.join("t.txt"));
        assert_eq!(saved, b"caf\xc3\xa9 \xff end\nline two added\n");
        assert!(
            !info.iter().any(|m| m.starts_with("RECOVERED TEXT FILE: ")),
            "{info:?}"
        );
    }

    #[test]
    fn a_legacy_text_snapshot_that_does_not_match_its_record_says_so() {
        let dir = crate::test_support::temp_dir("legacy-rec-mismatch");
        let ar = dir.join("autorecover");
        // The U+FFFD was deleted before the snapshot: its byte has nowhere to go.
        let record = r#"{"encoding":"utf-8","line_end":"n","final_newline":true,"specials":[false,false,false,false],"trailing":[],"memory":{"text":"café � end\nline two\n","ends":null,"raw":[[255]]},"pid":3819957}"#;
        let item = legacy_snapshot(&ar, "legacy-a", record, "café  end\nline two\n");
        let (saved, info) = recover_and_save(&dir, &item, &dir.join("a.txt"));
        assert_eq!(saved, b"caf\xc3\xa9  end\nline two\n");
        let line = info
            .iter()
            .find(|m| m.starts_with("RECOVERED TEXT FILE: "))
            .unwrap_or_else(|| panic!("no note: {info:?}"));
        assert!(line.contains("1 byte that wasn't valid"), "{line}");
        // A record that does not fit its own text (two byte sequences, one U+FFFD) is
        // not used at all, and the lines' own line ends are lost with it.
        let ar = dir.join("autorecover2");
        let record = r#"{"encoding":"utf-8","line_end":"c","final_newline":true,"specials":[false,false,false,false],"trailing":[],"memory":{"text":"x � y\nz\n","ends":"cn","raw":[[255],[254]]},"pid":3819958}"#;
        let item = legacy_snapshot(&ar, "legacy-b", record, "x \u{FFFD} y\nz\n");
        let (saved, info) = recover_and_save(&dir, &item, &dir.join("b.txt"));
        assert_eq!(saved, b"x \xef\xbf\xbd y\r\nz\r\n");
        let line = info
            .iter()
            .find(|m| m.starts_with("RECOVERED TEXT FILE: "))
            .unwrap_or_else(|| panic!("no note: {info:?}"));
        assert!(line.contains("2 bytes that weren't valid"), "{line}");
        assert!(line.contains("CR/LF"), "{line}");
    }

}

#[cfg(test)]
#[path = "files_props.rs"]
mod props;
