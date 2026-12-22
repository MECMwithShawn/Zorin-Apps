//! Conventions aw-docx uses inside model fields whose meaning the model leaves open.
//! They are documented in docs/CONTRACT-CHANGES.md so other crates can respect them.

/// `InlineObject::Opaque { xml.after == Some(PARA_LEVEL) }`: the element sits directly
/// in the paragraph (e.g. `m:oMath`, a paragraph-level `mc:AlternateContent`), not
/// inside a `w:r`. Any other `after` means run content.
pub const PARA_LEVEL: &str = "w:p";

/// `MarkerKind::Opaque` whose `after` is one of these marks the start/end of a wrapper
/// that is read through (content control `w:sdt`, `w:customXml`, `w:smartTag`,
/// `w:dir`, `w:bdo`). The start marker's `xml` is the wrapper *shell*: start tag,
/// property children (`w:sdtPr`, `w:sdtEndPr`, `w:customXmlPr`, ...) and end tag.
/// Inline wrappers sit inside one paragraph; block wrappers are attached to the first
/// and last paragraph they enclose.
///
/// A block wrapper whose content starts (ends) with a table is kept on that table:
/// an entry of `TableProps::extra` with `after == WRAP_BLOCK` (`WRAP_BLOCK_END`).
pub const WRAP_INLINE: &str = "wrap:inline";
pub const WRAP_BLOCK: &str = "wrap:block";
pub const WRAP_END: &str = "wrap:end";
pub const WRAP_BLOCK_END: &str = "wrap:block-end";

/// Row-level wrappers (a content control or custom XML element around `w:tr`s) are
/// entries of `Row::extra`: the shell with `after == WRAP_ROW` on the first enclosed
/// row, an empty fragment with `after == WRAP_ROW_END` on the last one.
pub const WRAP_ROW: &str = "wrap:row";
pub const WRAP_ROW_END: &str = "wrap:row-end";

/// Cell-level wrappers (around `w:tc`s) are entries of `CellProps::extra` on the
/// first (`WRAP_CELL`, the shell) and last (`WRAP_CELL_END`) enclosed cell.
pub const WRAP_CELL: &str = "wrap:cell";
pub const WRAP_CELL_END: &str = "wrap:cell-end";

/// Prefix shared by every wrapper mark above; such entries in `extra` lists are not
/// property children and are never written inside a property container.
pub const WRAP_PREFIX: &str = "wrap:";

/// A field nested inside another field's *instruction* is kept in the outer
/// `MarkerKind::FieldBegin::instr` as `INSTR_OPEN instr INSTR_SEP result INSTR_CLOSE`
/// (these characters cannot occur in XML 1.0 text, so the encoding is unambiguous).
pub const INSTR_OPEN: char = '\u{1}';
pub const INSTR_SEP: char = '\u{2}';
pub const INSTR_CLOSE: char = '\u{3}';

/// `Package::raw_parts` key holding the main part's content type when it is not the
/// plain .docx one (templates, macro-enabled documents).
pub const RAW_MAIN_CONTENT_TYPE: &str = "aw:main-content-type";
/// `Package::raw_parts` key (never written as a part): ids, comma-separated, of comments
/// whose anchors an edit deleted. The writer leaves such a comment out of the comments
/// part while it stays unanchored (Word deletes a comment with its text); the body stays
/// in the model so Undo, or pasting the cut text, anchors it again.
pub const RAW_DELETED_COMMENTS: &str = "aw:deleted-comments";
/// `Package::raw_parts` key: unknown children of `docProps/core.xml`.
pub const RAW_CORE: &str = "docProps/core.xml";
/// `Package::raw_parts` key: `docProps/app.xml` without statistics (normalised).
pub const RAW_APP: &str = "docProps/app.xml";
/// `Package::raw_parts` keys: verbatim font table and web settings.
pub const RAW_FONT_TABLE: &str = "word/fontTable.xml";
pub const RAW_WEB_SETTINGS: &str = "word/webSettings.xml";
/// `Package::part_rels` key for preserved package-level relationships.
pub const PACKAGE_RELS_KEY: &str = "";

/// Placeholder written into `InlineImage::original` for the picture's `r:embed` and
/// `wp:docPr/@id`; the writer substitutes the real relationship id and a unique id.
pub const IMAGE_EMBED_PLACEHOLDER: &str = "";
pub const DOCPR_ID_PLACEHOLDER: &str = "0";
