//! Document content: stories, blocks, paragraphs, spans, inline objects, tables.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use crate::numbering::Numbering;
use crate::opaque::OpaqueXml;
use crate::props::*;
use crate::style::StyleSheet;
use crate::units::{Emu, Twips};

// ---------------------------------------------------------------------------
// Special characters stored in `Paragraph::text`
// ---------------------------------------------------------------------------

/// `w:tab`.
pub const CH_TAB: char = '\t';
/// `w:br` (textWrapping) and `w:cr`: manual line break (Shift+Enter).
pub const CH_LINE_BREAK: char = '\u{000B}';
/// `w:br w:type="page"` (Ctrl+Enter).
pub const CH_PAGE_BREAK: char = '\u{000C}';
/// `w:br w:type="column"` (Ctrl+Shift+Enter).
pub const CH_COLUMN_BREAK: char = '\u{000E}';
/// An inline object (image, field, note reference, opaque inline). The k-th
/// `CH_OBJECT` in a paragraph corresponds to `Paragraph::objects[k]`.
pub const CH_OBJECT: char = '\u{FFFC}';
/// `w:noBreakHyphen`.
pub const CH_NB_HYPHEN: char = '\u{2011}';
/// `w:softHyphen`.
pub const CH_SOFT_HYPHEN: char = '\u{00AD}';

// ---------------------------------------------------------------------------
// Ids
// ---------------------------------------------------------------------------

/// Index into `ImageStore::images`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ImageId(pub u32);

/// Footnote/endnote id as written in the file (`w:id`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NoteId(pub i32);

// ---------------------------------------------------------------------------
// Spans (character formatting runs)
// ---------------------------------------------------------------------------

/// `w:hyperlink` (or a HYPERLINK field converted on read).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Hyperlink {
    /// External target URL (`r:id` relationship target with TargetMode="External").
    pub url: Option<String>,
    /// Internal bookmark target (`w:anchor`).
    pub anchor: Option<String>,
    pub tooltip: Option<String>,
    pub history: bool,
    /// Other attributes (`w:tgtFrame`, `w:docLocation`), verbatim pairs.
    pub extra_attrs: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RevisionKind {
    /// `w:ins` / `w:moveTo`: shown as normal text.
    Insert,
    /// `w:del` / `w:moveFrom`: hidden in our "Simple Markup / final" view.
    Delete,
}

/// A tracked change carried on text so it survives editing (accept/reject is P1).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Revision {
    pub kind: RevisionKind,
    pub id: Option<i64>,
    pub author: Option<String>,
    pub date: Option<String>,
    /// True for moveFrom/moveTo.
    pub is_move: bool,
}

/// The encoding a plain-text file's [`RawBytes`] were read in: they are only ever written
/// back into a file in that same encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RawEncoding {
    /// UTF-8 (with or without a byte-order mark): an invalid byte sequence.
    Utf8,
    /// UTF-16 little-endian: an unpaired surrogate code unit.
    Utf16Le,
    /// UTF-16 big-endian: an unpaired surrogate code unit.
    Utf16Be,
    /// UTF-32 little-endian: a code unit that is not a character (above U+10FFFF, or a
    /// surrogate).
    Utf32Le,
    /// UTF-32 big-endian: a code unit that is not a character.
    Utf32Be,
}

impl RawEncoding {
    /// The name the docx carriage and the AutoRecover records use.
    pub fn key(self) -> &'static str {
        match self {
            RawEncoding::Utf8 => "utf-8",
            RawEncoding::Utf16Le => "utf-16le",
            RawEncoding::Utf16Be => "utf-16be",
            RawEncoding::Utf32Le => "utf-32le",
            RawEncoding::Utf32Be => "utf-32be",
        }
    }

    /// [`RawEncoding::key`] backwards.
    pub fn from_key(s: &str) -> Option<Self> {
        [
            Self::Utf8,
            Self::Utf16Le,
            Self::Utf16Be,
            Self::Utf32Le,
            Self::Utf32Be,
        ]
        .into_iter()
        .find(|e| e.key() == s)
    }

    /// Whether `bytes` are what one U+FFFD of a file in this encoding can stand for:
    /// exactly one sequence its decoder can't read. In UTF-8 that is one maximal invalid
    /// subpart (1 to 3 bytes that no valid character starts or continues: "\xE9", a
    /// cut-off "\xE2\x82"; never a valid character, never two separate bytes); in
    /// UTF-16 one unpaired surrogate code unit; in UTF-32 one code unit that is no
    /// character. Bytes that could be read as text (an ASCII letter, a line end, "é")
    /// never are.
    pub fn is_undecodable(self, bytes: &[u8]) -> bool {
        match self {
            RawEncoding::Utf8 => {
                if bytes.is_empty() || bytes.len() > 3 {
                    return false;
                }
                let mut chunks = bytes.utf8_chunks();
                matches!(
                    (chunks.next(), chunks.next()),
                    (Some(c), None) if c.valid().is_empty() && c.invalid() == bytes
                )
            }
            RawEncoding::Utf16Le | RawEncoding::Utf16Be => {
                let Ok(b) = <[u8; 2]>::try_from(bytes) else {
                    return false;
                };
                let u = if self == RawEncoding::Utf16Le {
                    u16::from_le_bytes(b)
                } else {
                    u16::from_be_bytes(b)
                };
                (0xD800..=0xDFFF).contains(&u)
            }
            RawEncoding::Utf32Le | RawEncoding::Utf32Be => {
                let Ok(b) = <[u8; 4]>::try_from(bytes) else {
                    return false;
                };
                let u = if self == RawEncoding::Utf32Le {
                    u32::from_le_bytes(b)
                } else {
                    u32::from_be_bytes(b)
                };
                char::from_u32(u).is_none()
            }
        }
    }
}

/// The bytes one U+FFFD of a document opened from a plain-text file stands for: bytes
/// the file's encoding could not read (an invalid UTF-8 sequence, an unpaired UTF-16
/// surrogate). It is carried by the U+FFFD's own [`Span`], so whatever moves, copies or
/// restores the character (cut and paste, splitting and joining paragraphs, Undo) moves
/// its bytes with it, and deleting the character drops them. Text typed or pasted from
/// outside never has one. A plain-text save writes `bytes` in place of the U+FFFD when
/// the file is in `encoding`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RawBytes {
    /// Identity of the byte sequence in the file it was read from (unique per window
    /// and file), so a save can tell which of the file's sequences are gone.
    pub id: u64,
    pub bytes: Vec<u8>,
    pub encoding: RawEncoding,
}

/// The line end that ended a paragraph's line in the plain-text file it was read from
/// (a file that mixes them keeps each line's own).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextLineEnd {
    Lf,
    CrLf,
    Cr,
}

impl TextLineEnd {
    pub fn as_str(self) -> &'static str {
        match self {
            TextLineEnd::Lf => "\n",
            TextLineEnd::CrLf => "\r\n",
            TextLineEnd::Cr => "\r",
        }
    }
}

/// A run of text sharing the same formatting, link and revision.
///
/// Spans are contiguous and cover `Paragraph::text` exactly (sum of `len` == text.len()).
/// `len` is in bytes and always ends on a char boundary.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Span {
    pub len: u32,
    pub props: Arc<RunProps>,
    pub link: Option<Arc<Hyperlink>>,
    pub rev: Option<Arc<Revision>>,
    /// The bytes of a plain-text file this span's one character, a U+FFFD, stands for
    /// (see [`RawBytes`]). Not formatting: formatting commands leave it alone, and new
    /// spans (typing, pasted text) never get it. [`Paragraph::normalize`] drops it from a
    /// span that is not exactly one U+FFFD and never merges such a span with another.
    pub raw: Option<Arc<RawBytes>>,
}

impl Span {
    pub fn new(len: u32, props: RunProps) -> Self {
        Self {
            len,
            props: Arc::new(props),
            link: None,
            rev: None,
            raw: None,
        }
    }

    /// Same formatting/link/revision (so the two can merge). A span holding a
    /// character's [`RawBytes`] never merges with another.
    pub fn same_attrs(&self, other: &Span) -> bool {
        (Arc::ptr_eq(&self.props, &other.props) || self.props == other.props)
            && self.link == other.link
            && self.rev == other.rev
            && self.raw.is_none()
            && other.raw.is_none()
    }
}

/// The text of a span holding [`RawBytes`]: exactly one U+FFFD.
pub const RAW_CHAR: &str = "\u{FFFD}";

// ---------------------------------------------------------------------------
// Inline objects and markers
// ---------------------------------------------------------------------------

/// Fields the paginator evaluates. Everything else keeps its cached result as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FieldKind {
    Page,
    NumPages,
    SectionPages,
}

/// An inline image (`w:drawing/wp:inline` with a picture).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct InlineImage {
    pub image: ImageId,
    /// Displayed size (`wp:extent`), EMU.
    pub cx: Emu,
    pub cy: Emu,
    /// `wp:docPr` name/descr (alt text).
    pub name: String,
    pub descr: Option<String>,
    /// Source XML of the whole `w:drawing` when it carried effects we do not model
    /// (crop, rotation, effects). The writer regenerates standard XML when `None`.
    pub original: Option<OpaqueXml>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum InlineObject {
    Image(InlineImage),
    /// PAGE / NUMPAGES / SECTIONPAGES. `instr` is the verbatim field code
    /// (e.g. " PAGE   \\* MERGEFORMAT "), `cached` the last result in the file,
    /// `simple` true when it came from `w:fldSimple`.
    Field {
        kind: FieldKind,
        instr: String,
        cached: String,
        simple: bool,
    },
    FootnoteRef(NoteId),
    EndnoteRef(NoteId),
    /// `w:footnoteRef` / `w:endnoteRef` inside a note's own text (the number at its start).
    NoteNumber,
    /// `w:sym` (Symbol/Wingdings character).
    Symbol {
        font: String,
        code: u16,
    },
    /// Anything else that occupies a position in a run: floating drawings
    /// (`wp:anchor`), `w:object`, `mc:AlternateContent`, `w:pict`, ink, charts...
    /// `fallback_image` is shown inline at `size` when we could find a picture.
    /// `drawing` is what the reader understood of a DrawingML graphic (derived from `xml`,
    /// never written; it does not take part in equality or hashing).
    Opaque {
        xml: OpaqueXml,
        fallback_image: Option<(ImageId, Emu, Emu)>,
        anchored: bool,
        drawing: crate::drawing::DrawingSlot,
    },
}

/// Zero-width things anchored at a text offset. Several markers may share an offset;
/// their order in `Paragraph::markers` is their order in the file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum MarkerKind {
    BookmarkStart {
        id: i64,
        name: String,
    },
    BookmarkEnd {
        id: i64,
    },
    CommentStart {
        id: i64,
    },
    CommentEnd {
        id: i64,
    },
    /// `w:commentReference` run (the comment anchor).
    CommentRef {
        id: i64,
    },
    /// Complex field whose result we keep as ordinary text:
    /// begin (with the full instruction), separate, end.
    FieldBegin {
        instr: String,
        extra: Option<OpaqueXml>,
    },
    FieldSeparate,
    FieldEnd,
    /// Other zero-width elements (permStart/End, customXml boundaries...), verbatim.
    Opaque(OpaqueXml),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Marker {
    /// Byte offset into `Paragraph::text` (0..=text.len()).
    pub offset: u32,
    pub kind: MarkerKind,
}

// ---------------------------------------------------------------------------
// Paragraph
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Paragraph {
    pub props: ParaProps,
    /// Formatting of the paragraph mark (`w:pPr/w:rPr`). Also used for typing in an
    /// empty paragraph and for the list label.
    pub mark: Arc<RunProps>,
    /// Revision on the paragraph mark (inserted/deleted paragraph).
    pub mark_rev: Option<Arc<Revision>>,
    /// Text including the special `CH_*` characters.
    pub text: String,
    /// Formatting runs covering `text` exactly.
    pub spans: Vec<Span>,
    /// One entry per `CH_OBJECT` in `text`, in order.
    pub objects: Vec<InlineObject>,
    pub markers: Vec<Marker>,
    /// Paragraph identity attributes (`w14:paraId`, `w14:textId`, rsids), round-trip only.
    pub attrs: Vec<(String, String)>,
    /// The line end that ended this paragraph's line in the plain-text file it was read
    /// from, when the file mixes line ends (a save writes it back). It belongs to the
    /// paragraph mark: splitting a paragraph (Enter) gives both halves this one, and
    /// joining two keeps the second one's (the line end between them is the one deleted).
    /// Not formatting, and not written to .docx files the user saves.
    pub line_end: Option<TextLineEnd>,
}

impl Default for Paragraph {
    fn default() -> Self {
        Self::new(ParaProps::default())
    }
}

impl Paragraph {
    pub fn new(props: ParaProps) -> Self {
        Self {
            props,
            mark: Arc::new(RunProps::default()),
            mark_rev: None,
            text: String::new(),
            spans: Vec::new(),
            objects: Vec::new(),
            markers: Vec::new(),
            attrs: Vec::new(),
            line_end: None,
        }
    }

    /// A paragraph with one span of plain text (no special characters expected).
    pub fn with_text(props: ParaProps, text: &str, run: RunProps) -> Self {
        let mut p = Self::new(props);
        if !text.is_empty() {
            p.text.push_str(text);
            p.spans.push(Span::new(text.len() as u32, run));
        }
        p
    }

    pub fn len(&self) -> u32 {
        self.text.len() as u32
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Spans with their byte ranges.
    pub fn spans_with_ranges(&self) -> impl Iterator<Item = (Range<u32>, &Span)> {
        let mut start = 0u32;
        self.spans.iter().map(move |s| {
            let r = start..start + s.len;
            start += s.len;
            (r, s)
        })
    }

    /// Index of the span containing byte `offset`. At a boundary returns the span that
    /// *starts* there; at `len()` returns the last span. `None` for an empty paragraph.
    pub fn span_index_at(&self, offset: u32) -> Option<usize> {
        let mut start = 0u32;
        for (i, s) in self.spans.iter().enumerate() {
            if offset < start + s.len {
                return Some(i);
            }
            start += s.len;
        }
        if self.spans.is_empty() {
            None
        } else {
            Some(self.spans.len() - 1)
        }
    }

    /// Formatting that typing at `offset` would inherit: the character *before* the
    /// caret, or the first character at offset 0, or the paragraph mark when empty.
    pub fn props_for_insert(&self, offset: u32) -> Arc<RunProps> {
        if self.spans.is_empty() {
            return self.mark.clone();
        }
        let idx = if offset == 0 {
            0
        } else {
            self.span_index_at(offset - 1).unwrap_or(0)
        };
        self.spans[idx].props.clone()
    }

    /// Give the U+FFFD at byte `offset` the bytes it stands for (see [`RawBytes`]), in a
    /// span of its own. False (and nothing changed) when there is no U+FFFD there.
    pub fn set_raw(&mut self, offset: u32, raw: Arc<RawBytes>) -> bool {
        self.set_raws(vec![(offset, raw)]) == 1
    }

    /// [`Paragraph::set_raw`] for many U+FFFDs at once, in one pass over the spans (a
    /// line of a text file can hold thousands of them). Offsets that are not a U+FFFD
    /// are left out. Returns how many were set.
    pub fn set_raws(&mut self, mut raws: Vec<(u32, Arc<RawBytes>)>) -> usize {
        raws.retain(|(o, _)| {
            let at = *o as usize;
            self.text.get(at..at + RAW_CHAR.len()) == Some(RAW_CHAR)
        });
        if raws.is_empty() {
            return 0;
        }
        raws.sort_by_key(|(o, _)| *o);
        raws.dedup_by_key(|(o, _)| *o);
        let n = raws.len();
        let mut todo = raws.into_iter().peekable();
        let mut out: Vec<Span> = Vec::with_capacity(self.spans.len() + 2 * n);
        let mut start = 0usize;
        for s in std::mem::take(&mut self.spans) {
            let end = start + s.len as usize;
            let mut pos = start;
            while let Some((o, _)) = todo.peek() {
                let at = *o as usize;
                if at >= end {
                    break;
                }
                let (_, raw) = todo.next().expect("peeked");
                if at > pos {
                    out.push(Span {
                        len: (at - pos) as u32,
                        ..s.clone()
                    });
                }
                out.push(Span {
                    len: RAW_CHAR.len() as u32,
                    raw: Some(raw),
                    ..s.clone()
                });
                pos = at + RAW_CHAR.len();
            }
            if pos == start {
                out.push(s);
            } else if end > pos {
                out.push(Span {
                    len: (end - pos) as u32,
                    ..s
                });
            }
            start = end;
        }
        self.spans = out;
        self.normalize();
        n
    }

    /// The [`RawBytes`] of the U+FFFDs of this paragraph that have them, by offset.
    pub fn raw_chars(&self) -> impl Iterator<Item = (u32, &Arc<RawBytes>)> {
        self.spans_with_ranges()
            .filter_map(|(r, s)| s.raw.as_ref().map(|b| (r.start, b)))
    }

    /// Forget what this paragraph keeps of the plain-text file it came from (its line
    /// end and the bytes of its U+FFFDs), as a .docx save does. True if it had any.
    pub fn strip_text_file_identity(&mut self) -> bool {
        let had = self.line_end.take().is_some() | self.spans.iter().any(|s| s.raw.is_some());
        if had {
            for s in &mut self.spans {
                s.raw = None;
            }
            self.normalize();
        }
        had
    }

    /// Index into `objects` for the `CH_OBJECT` at byte `offset`, if there is one.
    pub fn object_index_at(&self, offset: u32) -> Option<usize> {
        let off = offset as usize;
        if self.text.get(off..)?.starts_with(CH_OBJECT) {
            Some(self.text[..off].matches(CH_OBJECT).count())
        } else {
            None
        }
    }

    /// Text without special characters (objects removed, breaks as '\n', tabs kept).
    pub fn plain_text(&self) -> String {
        self.text
            .chars()
            .filter_map(|c| match c {
                CH_OBJECT => None,
                CH_LINE_BREAK | CH_PAGE_BREAK | CH_COLUMN_BREAK => Some('\n'),
                CH_SOFT_HYPHEN => None,
                CH_NB_HYPHEN => Some('-'),
                c => Some(c),
            })
            .collect()
    }

    /// Merge adjacent spans with identical attributes and drop empty spans. A span's
    /// [`RawBytes`] stay only while the span is exactly one U+FFFD.
    pub fn normalize(&mut self) {
        let mut out: Vec<Span> = Vec::with_capacity(self.spans.len());
        let mut pos = 0usize;
        for mut s in std::mem::take(&mut self.spans) {
            let start = pos;
            pos += s.len as usize;
            if s.len == 0 {
                continue;
            }
            if s.raw.is_some() && self.text.get(start..pos) != Some(RAW_CHAR) {
                s.raw = None;
            }
            if let Some(last) = out.last_mut()
                && last.same_attrs(&s)
            {
                last.len += s.len;
                continue;
            }
            out.push(s);
        }
        self.spans = out;
        debug_assert_eq!(
            self.spans.iter().map(|s| s.len as usize).sum::<usize>(),
            self.text.len()
        );
    }

    /// Check invariants (used by tests and debug assertions in every crate).
    pub fn check(&self) -> Result<(), String> {
        let total: usize = self.spans.iter().map(|s| s.len as usize).sum();
        if total != self.text.len() {
            return Err(format!(
                "spans cover {total} bytes, text is {}",
                self.text.len()
            ));
        }
        let mut pos = 0usize;
        for s in &self.spans {
            let start = pos;
            pos += s.len as usize;
            if !self.text.is_char_boundary(pos) {
                return Err(format!("span boundary {pos} is not a char boundary"));
            }
            if s.raw.is_some() && self.text.get(start..pos) != Some(RAW_CHAR) {
                return Err(format!(
                    "raw bytes on {start}..{pos}, which is not one U+FFFD"
                ));
            }
        }
        let objs = self.text.matches(CH_OBJECT).count();
        if objs != self.objects.len() {
            return Err(format!(
                "{objs} object chars but {} objects",
                self.objects.len()
            ));
        }
        for m in &self.markers {
            if m.offset as usize > self.text.len() || !self.text.is_char_boundary(m.offset as usize)
            {
                return Err(format!("marker at bad offset {}", m.offset));
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Cell {
    pub props: CellProps,
    /// Never empty in a valid document: every cell ends with a paragraph.
    pub blocks: Vec<Block>,
}

impl Cell {
    pub fn empty() -> Self {
        Self {
            props: CellProps::default(),
            blocks: vec![Block::Paragraph(Paragraph::default())],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Row {
    pub props: RowProps,
    pub cells: Vec<Cell>,
    /// `w:tblPrEx` and row identity attributes, verbatim.
    pub extra: Vec<OpaqueXml>,
    pub attrs: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Table {
    pub props: TableProps,
    /// `w:tblGrid/w:gridCol` widths (twips).
    pub grid: Vec<Twips>,
    pub rows: Vec<Row>,
}

// ---------------------------------------------------------------------------
// Blocks and stories
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Block {
    Paragraph(Paragraph),
    Table(Table),
    /// Block-level content we do not model (e.g. `w:altChunk`, unknown elements).
    /// Content controls (`w:sdt`) and `w:customXml` are read *through*; their wrapper
    /// is kept as `OpaqueBlock` boundaries only if the reader chooses to.
    Opaque(OpaqueXml),
}

impl Block {
    pub fn as_paragraph(&self) -> Option<&Paragraph> {
        match self {
            Block::Paragraph(p) => Some(p),
            _ => None,
        }
    }

    pub fn as_paragraph_mut(&mut self) -> Option<&mut Paragraph> {
        match self {
            Block::Paragraph(p) => Some(p),
            _ => None,
        }
    }

    pub fn as_table(&self) -> Option<&Table> {
        match self {
            Block::Table(t) => Some(t),
            _ => None,
        }
    }
}

/// A flow of blocks: the body, one header/footer, or one note.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Story {
    pub blocks: Vec<Arc<Block>>,
}

impl Story {
    pub fn from_blocks(blocks: Vec<Block>) -> Self {
        Self {
            blocks: blocks.into_iter().map(Arc::new).collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HfType {
    Header,
    Footer,
}

/// One header or footer part.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HeaderFooter {
    pub kind: HfType,
    pub story: Story,
    /// Original part name (e.g. "word/header1.xml") when loaded; writer may rename.
    pub part_name: Option<String>,
    /// Root attributes / namespace declarations of the source part, for round trip.
    pub root_attrs: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoteKind {
    Footnote,
    Endnote,
}

/// A footnote or endnote. Separator notes (`w:type="separator"` etc.) are kept with
/// `special` set and are not shown as user notes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Note {
    pub id: NoteId,
    pub kind: NoteKind,
    pub special: Option<String>,
    pub story: Story,
}

// ---------------------------------------------------------------------------
// Images, settings, theme, package
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ImageEntry {
    pub bytes: Arc<[u8]>,
    /// Lower-case extension without dot: "png", "jpeg", "gif", "bmp", "emf", "svg"...
    pub ext: String,
    /// Part name it was read from (e.g. "word/media/image1.png").
    pub part_name: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ImageStore {
    pub images: Vec<ImageEntry>,
}

impl ImageStore {
    pub fn add(&mut self, bytes: Arc<[u8]>, ext: &str) -> ImageId {
        self.images.push(ImageEntry {
            bytes,
            ext: ext.to_ascii_lowercase(),
            part_name: None,
        });
        ImageId(self.images.len() as u32 - 1)
    }

    pub fn get(&self, id: ImageId) -> Option<&ImageEntry> {
        self.images.get(id.0 as usize)
    }

    /// The id of an image with these exact bytes and extension, adding one when there is
    /// none (pasting a picture the document already has shares its media part).
    pub fn find_or_add(&mut self, bytes: Arc<[u8]>, ext: &str) -> ImageId {
        let ext_l = ext.to_ascii_lowercase();
        if let Some(i) = self
            .images
            .iter()
            .position(|e| e.ext == ext_l && e.bytes.len() == bytes.len() && e.bytes == bytes)
        {
            return ImageId(i as u32);
        }
        self.add(bytes, ext)
    }
}

/// The parts of `settings.xml` we act on; the rest is kept verbatim.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Settings {
    pub default_tab_stop: Twips,
    /// `w:compatSetting compatibilityMode` (15 = Word 2013+).
    pub compat_mode: u32,
    pub even_and_odd_headers: bool,
    pub mirror_margins: bool,
    pub track_revisions: bool,
    /// `w:compat/w:doNotUseHTMLParagraphAutoSpacing` (changes the spacing-collapse rule).
    pub do_not_use_html_paragraph_auto_spacing: bool,
    /// `w:compat/w:doNotExpandShiftReturn`.
    pub do_not_expand_shift_return: bool,
    /// `w:zoom w:percent`.
    pub zoom_percent: Option<u32>,
    /// Remaining children of `w:settings` (rsids, mathPr, docVars, ...), verbatim.
    pub extra: Vec<OpaqueXml>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            default_tab_stop: 720,
            compat_mode: 15,
            even_and_odd_headers: false,
            mirror_margins: false,
            track_revisions: false,
            do_not_use_html_paragraph_auto_spacing: false,
            do_not_expand_shift_return: false,
            zoom_percent: Some(100),
            extra: Vec::new(),
        }
    }
}

/// The parts of the theme we use for resolution. The original `theme1.xml` bytes are
/// written back unchanged when present.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Theme {
    pub major_latin: String,
    pub minor_latin: String,
    pub major_east_asia: String,
    pub minor_east_asia: String,
    pub major_cs: String,
    pub minor_cs: String,
    /// dk1, lt1, dk2, lt2, accent1..6, hlink, folHlink (0xRRGGBB).
    pub colors: [u32; 12],
    pub raw: Option<Arc<[u8]>>,
}

impl Default for Theme {
    /// The Office 2023+ theme (Aptos), as captured from Word in research/word-web-observed.md.
    fn default() -> Self {
        Self {
            major_latin: "Aptos Display".into(),
            minor_latin: "Aptos".into(),
            major_east_asia: String::new(),
            minor_east_asia: String::new(),
            major_cs: String::new(),
            minor_cs: String::new(),
            colors: [
                0x000000, 0xFFFFFF, 0x0E2841, 0xE8E8E8, 0x156082, 0xE97132, 0x196B24, 0x0F9ED5,
                0xA02B93, 0x4EA72E, 0x467886, 0x96607D,
            ],
            raw: None,
        }
    }
}

/// `docProps/core.xml` (+ a few `app.xml` values).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CoreProps {
    pub title: Option<String>,
    pub subject: Option<String>,
    pub creator: Option<String>,
    pub keywords: Option<String>,
    pub description: Option<String>,
    pub last_modified_by: Option<String>,
    pub revision: Option<String>,
    /// W3CDTF strings, e.g. "2026-10-21T08:00:00Z".
    pub created: Option<String>,
    pub modified: Option<String>,
    pub category: Option<String>,
    pub company: Option<String>,
    /// `app.xml` `TotalTime`: minutes the document has been edited (open in a window
    /// that is in use), over all its sessions.
    pub total_time: Option<u64>,
}

/// A package part we do not interpret, copied through on save.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PassthroughPart {
    /// Part name without leading slash, e.g. "word/comments.xml".
    pub name: String,
    pub content_type: String,
    pub data: Arc<[u8]>,
}

/// A relationship (from document.xml.rels or a header/footer rels) kept as-is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Relationship {
    pub id: String,
    pub rel_type: String,
    pub target: String,
    pub external: bool,
}

/// Everything about the source package the docx crate needs to write it back
/// faithfully. Owned and interpreted by `aw-docx`; other crates ignore it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Package {
    pub parts: Vec<PassthroughPart>,
    /// Relationships of word/document.xml that point at passthrough parts or external
    /// targets referenced from opaque XML (keep their ids).
    pub doc_rels: Vec<Relationship>,
    /// Per-part relationship files for passthrough parts: part name -> raw .rels bytes.
    pub part_rels: BTreeMap<String, Arc<[u8]>>,
    /// Root element attributes (namespace declarations, mc:Ignorable) of document.xml.
    pub document_root_attrs: Vec<(String, String)>,
    /// `w:body`-level attributes and the `w:background` element, verbatim.
    pub background: Option<OpaqueXml>,
    /// Extra `[Content_Types].xml` Default entries (extension -> content type).
    pub content_type_defaults: Vec<(String, String)>,
    /// Raw parts we regenerate only partially (fontTable.xml, webSettings.xml, app.xml).
    pub raw_parts: BTreeMap<String, Arc<[u8]>>,
}

// ---------------------------------------------------------------------------
// Document
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    pub body: Story,
    /// Properties of the last section (`w:body/w:sectPr`).
    pub final_section: SectionProps,
    pub headers_footers: Vec<HeaderFooter>,
    pub footnotes: Vec<Note>,
    pub endnotes: Vec<Note>,
    pub styles: Arc<StyleSheet>,
    pub numbering: Arc<Numbering>,
    pub settings: Arc<Settings>,
    pub theme: Arc<Theme>,
    pub images: Arc<ImageStore>,
    pub core: Arc<CoreProps>,
    pub package: Arc<Package>,
}

/// A block holds a paragraph's own line end or a U+FFFD's [`RawBytes`].
fn block_has_text_file_identity(b: &Block) -> bool {
    match b {
        Block::Paragraph(p) => p.line_end.is_some() || p.spans.iter().any(|s| s.raw.is_some()),
        Block::Table(t) => t.rows.iter().any(|r| {
            r.cells
                .iter()
                .any(|c| c.blocks.iter().any(block_has_text_file_identity))
        }),
        Block::Opaque(_) => false,
    }
}

impl Document {
    pub fn header_footer(&self, id: HfId) -> Option<&HeaderFooter> {
        self.headers_footers.get(id.0 as usize)
    }

    /// Sections in order: `(index of last top-level block of the section, props)`.
    /// The final section ends at the last block.
    pub fn sections(&self) -> Vec<(usize, &SectionProps)> {
        let mut out = Vec::new();
        for (i, b) in self.body.blocks.iter().enumerate() {
            if let Block::Paragraph(p) = &**b
                && let Some(s) = &p.props.section
            {
                out.push((i, &**s));
            }
        }
        out.push((
            self.body.blocks.len().saturating_sub(1),
            &self.final_section,
        ));
        out
    }

    /// Every story: the body, headers and footers, footnotes and endnotes.
    pub fn stories_mut(&mut self) -> impl Iterator<Item = &mut Story> {
        std::iter::once(&mut self.body)
            .chain(self.headers_footers.iter_mut().map(|h| &mut h.story))
            .chain(self.footnotes.iter_mut().map(|n| &mut n.story))
            .chain(self.endnotes.iter_mut().map(|n| &mut n.story))
    }

    /// Every story, read-only ([`Document::stories_mut`]).
    pub fn stories(&self) -> impl Iterator<Item = &Story> {
        std::iter::once(&self.body)
            .chain(self.headers_footers.iter().map(|h| &h.story))
            .chain(self.footnotes.iter().map(|n| &n.story))
            .chain(self.endnotes.iter().map(|n| &n.story))
    }

    /// The document keeps something of the plain-text file it was read from: a
    /// paragraph's own line end or the bytes of a U+FFFD ([`RawBytes`]).
    pub fn has_text_file_identity(&self) -> bool {
        self.stories()
            .any(|st| st.blocks.iter().any(|b| block_has_text_file_identity(b)))
    }

    /// Forget what the document keeps of the plain-text file it was read from (see
    /// [`Document::has_text_file_identity`]), as a .docx save does: Word writes a U+FFFD
    /// as U+FFFD. Paragraphs that keep nothing are not copied.
    pub fn strip_text_file_identity(&mut self) {
        fn strip(b: &mut Block) {
            match b {
                Block::Paragraph(p) => {
                    p.strip_text_file_identity();
                }
                Block::Table(t) => {
                    for r in &mut t.rows {
                        for c in &mut r.cells {
                            c.blocks.iter_mut().for_each(strip);
                        }
                    }
                }
                Block::Opaque(_) => {}
            }
        }
        for st in self.stories_mut() {
            for b in &mut st.blocks {
                if block_has_text_file_identity(b) {
                    strip(Arc::make_mut(b));
                }
            }
        }
    }

    /// Plain text of the main story, paragraphs separated by '\n' (tables: cells by '\t').
    pub fn plain_text(&self) -> String {
        fn walk(blocks: &mut dyn Iterator<Item = &Block>, out: &mut String) {
            for b in blocks {
                match b {
                    Block::Paragraph(p) => {
                        out.push_str(&p.plain_text());
                        out.push('\n');
                    }
                    Block::Table(t) => {
                        for r in &t.rows {
                            for (ci, c) in r.cells.iter().enumerate() {
                                if ci > 0 {
                                    out.push('\t');
                                }
                                let mut s = String::new();
                                walk(&mut c.blocks.iter(), &mut s);
                                out.push_str(s.trim_end_matches('\n'));
                            }
                            out.push('\n');
                        }
                    }
                    Block::Opaque(_) => {}
                }
            }
        }
        let mut out = String::new();
        walk(&mut self.body.blocks.iter().map(|b| &**b), &mut out);
        out
    }
}
