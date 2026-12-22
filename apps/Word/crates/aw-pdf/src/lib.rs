//! PDF export from `aw_layout::LayoutDoc` with subset-embedded fonts (krilla).
//!
//! CONTRACT (implemented by the pdf agent; signatures fixed — add, don't change):
//! one rendering path shared with the screen: every `Item` of every page is drawn at its
//! layout position; glyphs via krilla `draw_glyphs` with text ranges so text is selectable
//! and searchable; hyperlinks become link annotations; headings become the PDF outline;
//! document properties become PDF metadata; optional PDF/A-2b.
//!
//! Implementation notes:
//! * Coordinates: layout points, page origin top-left, y down. krilla uses the same space
//!   and converts to PDF's y-up user space itself, so items are passed through unchanged.
//! * Fonts: one krilla `Font` per font file + collection index (several `FaceId`s that only
//!   differ in synthetic bold/italic share it), subset and embedded as CID TrueType/CFF with
//!   a ToUnicode map built from `PlacedGlyph::text_start..text_end`. Synthetic bold is fill +
//!   stroke ([`aw_text::SYNTHETIC_BOLD_STROKE_EM`]), synthetic italic a shear about the
//!   baseline ([`aw_text::SYNTHETIC_ITALIC_SKEW`]), exactly as on screen.
//! * `Item::Mark` is screen-only and never drawn (that includes `ObjectPlaceholder`).
//! * Drawings: `Item::Path` becomes a PDF path (lines, quadratic and cubic curves) filled
//!   with its fill rule and/or stroked with its width, caps, joins and dashes, with
//!   opacity; `Item::Picture` is the image drawn in `rect` under a clip path of `clip`
//!   (cropped pictures).
//! * Images: PNG/JPEG/GIF/WebP are embedded as-is (JPEG stays DCT), BMP is decoded and
//!   embedded as RGB(A); EMF/WMF/SVG/TIFF and undecodable data become a grey placeholder box.
//!   A font whose licence forbids embedding (`fsType` Restricted License) is drawn as
//!   outlines, as Word's default "Bitmap text when fonts may not be embedded" does.
//! * Robustness: malformed layout values (NaN, out-of-range glyph ids or text ranges,
//!   zero-sized boxes, runs under 0.1 pt) are clamped or skipped. A font krilla cannot
//!   embed is drawn as outlines instead, and an image krilla cannot decode is re-encoded
//!   or replaced by the placeholder, so bad resources never fail the whole export. A
//!   krilla panic is returned as an error.

mod date;
mod fonts;
mod images;
mod links;
mod meta;
mod outline;
mod paint;
mod render;

use aw_layout::LayoutDoc;
use aw_model::Document;
use aw_text::FontSystem;

pub use date::PdfDateTime;

/// Options of File > Export > Create PDF (Word's "Options..." dialog).
///
/// Metadata fields left `None` are taken from the document's properties (`Document::core`)
/// unless [`PdfOptions::omit_document_properties`] is set.
#[derive(Clone, Debug, Default)]
pub struct PdfOptions {
    /// PDF/A-2b ("ISO 19005-1 compliant" checkbox in Word's Export options).
    pub pdfa: bool,
    /// Create bookmarks from headings.
    pub bookmarks: bool,
    /// 0-based inclusive page range; None = all pages.
    pub pages: Option<(usize, usize)>,
    /// Title; `None` = the document's Title property.
    pub title: Option<String>,
    /// Author; `None` = the document's Author (`dc:creator`) property.
    pub author: Option<String>,
    /// Subject; `None` = the document's Subject property.
    pub subject: Option<String>,
    /// Keywords separated by `,` or `;`; `None` = the document's Keywords property.
    pub keywords: Option<String>,
    /// Document language (BCP 47, e.g. "en-US") written as the catalog `/Lang`; `None` =
    /// the document's default language (`w:docDefaults` `w:lang`).
    pub language: Option<String>,
    /// Creation (and modification) date of the PDF, normally "now" as supplied by the
    /// caller. `None` omits the dates, except in PDF/A mode, which requires one: then the
    /// document's modified/created property is used, else the current UTC time.
    pub creation_date: Option<PdfDateTime>,
    /// Word's "Document properties" option unchecked: do not copy title/author/subject/
    /// keywords from the document. Values set explicitly above are still written.
    pub omit_document_properties: bool,
}

/// Why an export failed (invalid page range, or a PDF/A rule the content cannot meet).
#[derive(Debug)]
pub struct PdfError(pub String);

impl std::fmt::Display for PdfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PDF export failed: {}", self.0)
    }
}

impl std::error::Error for PdfError {}

/// Export the laid-out document as PDF bytes.
///
/// `layout` must have been produced from `doc` (images are looked up in `doc.images`,
/// internal hyperlinks in its bookmarks) with `fonts` (glyph ids refer to its faces).
/// Fails only for an invalid page range or when PDF/A validation cannot be satisfied;
/// malformed content is clamped, skipped or replaced instead.
pub fn export_pdf(
    layout: &LayoutDoc,
    doc: &Document,
    fonts: &FontSystem,
    opts: &PdfOptions,
) -> Result<Vec<u8>, PdfError> {
    render::export(layout, doc, fonts, opts)
}
