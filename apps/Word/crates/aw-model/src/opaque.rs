//! Verbatim XML kept for lossless round-trip of content the model does not understand.

/// A verbatim XML fragment the model does not interpret.
///
/// The reader stores unknown elements (and `mc:AlternateContent`) here; the writer
/// re-emits them unchanged at the same place.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct OpaqueXml {
    /// One or more complete elements exactly as they appeared in the source part,
    /// e.g. `<w14:shadow w14:blurRad="0"/>`. Never includes the parent element.
    pub xml: String,
    /// Namespace declarations `(prefix, uri)` that were in scope at the source and are
    /// used by the fragment. The writer guarantees they are declared on the part root.
    pub ns: Vec<(String, String)>,
    /// Local name (with prefix, e.g. `"w:ind"`) of the closest preceding sibling the
    /// model *does* understand, so schema-ordered parents (pPr, sectPr, tblPr, ...)
    /// can be rebuilt in order. `None` means it came before every known sibling.
    pub after: Option<String>,
    /// Relationship ids (`r:id`, `r:embed`, ...) referenced inside the fragment, so the
    /// writer can keep those relationships alive.
    pub rel_ids: Vec<String>,
}

impl OpaqueXml {
    pub fn new(xml: impl Into<String>) -> Self {
        Self {
            xml: xml.into(),
            ..Self::default()
        }
    }
}
