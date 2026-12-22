//! Namespace URIs, canonical prefixes, root namespace sets, relationship types and
//! content types used by the reader and the writer.
//!
//! Names are always resolved by namespace URI (never by prefix). The DOM interns every
//! URI into an [`NsId`]; the known namespaces below occupy fixed ids so code can compare
//! integers.

pub(crate) const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub(crate) const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub(crate) const WP: &str =
    "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
pub(crate) const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
pub(crate) const PIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
pub(crate) const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
pub(crate) const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
pub(crate) const W15: &str = "http://schemas.microsoft.com/office/word/2012/wordml";
pub(crate) const WP14: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing";
pub(crate) const V: &str = "urn:schemas-microsoft-com:vml";
pub(crate) const O: &str = "urn:schemas-microsoft-com:office:office";
pub(crate) const W10: &str = "urn:schemas-microsoft-com:office:word";
pub(crate) const M: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
pub(crate) const XML: &str = "http://www.w3.org/XML/1998/namespace";
pub(crate) const CP: &str =
    "http://schemas.openxmlformats.org/package/2006/metadata/core-properties";
pub(crate) const DC: &str = "http://purl.org/dc/elements/1.1/";
pub(crate) const DCTERMS: &str = "http://purl.org/dc/terms/";
pub(crate) const DCMITYPE: &str = "http://purl.org/dc/dcmitype/";
pub(crate) const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";
pub(crate) const EP: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/extended-properties";
pub(crate) const VT: &str = "http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes";
pub(crate) const PKG_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
pub(crate) const CT: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
pub(crate) const W16SE: &str = "http://schemas.microsoft.com/office/word/2015/wordml/symex";
pub(crate) const W16CID: &str = "http://schemas.microsoft.com/office/word/2016/wordml/cid";
pub(crate) const W16: &str = "http://schemas.microsoft.com/office/word/2018/wordml";
pub(crate) const W16CEX: &str = "http://schemas.microsoft.com/office/word/2018/wordml/cex";
pub(crate) const W16SDTDH: &str =
    "http://schemas.microsoft.com/office/word/2020/wordml/sdtdatahash";
pub(crate) const W16SDTFL: &str =
    "http://schemas.microsoft.com/office/word/2024/wordml/sdtformatlock";
pub(crate) const W16DU: &str = "http://schemas.microsoft.com/office/word/2023/wordml/word16du";
pub(crate) const WPC: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingCanvas";
pub(crate) const WPG: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";
pub(crate) const WPI: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingInk";
pub(crate) const WNE: &str = "http://schemas.microsoft.com/office/word/2006/wordml";
pub(crate) const WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
pub(crate) const SL: &str = "http://schemas.openxmlformats.org/schemaLibrary/2006/main";
pub(crate) const CX: &str = "http://schemas.microsoft.com/office/drawing/2014/chartex";
pub(crate) const CX1: &str = "http://schemas.microsoft.com/office/drawing/2015/9/8/chartex";
pub(crate) const CX2: &str = "http://schemas.microsoft.com/office/drawing/2015/10/21/chartex";
pub(crate) const CX3: &str = "http://schemas.microsoft.com/office/drawing/2016/5/9/chartex";
pub(crate) const CX4: &str = "http://schemas.microsoft.com/office/drawing/2016/5/10/chartex";
pub(crate) const CX5: &str = "http://schemas.microsoft.com/office/drawing/2016/5/11/chartex";
pub(crate) const CX6: &str = "http://schemas.microsoft.com/office/drawing/2016/5/12/chartex";
pub(crate) const CX7: &str = "http://schemas.microsoft.com/office/drawing/2016/5/13/chartex";
pub(crate) const CX8: &str = "http://schemas.microsoft.com/office/drawing/2016/5/14/chartex";
pub(crate) const AINK: &str = "http://schemas.microsoft.com/office/drawing/2016/ink";
pub(crate) const AM3D: &str = "http://schemas.microsoft.com/office/drawing/2017/model3d";
pub(crate) const OEL: &str = "http://schemas.microsoft.com/office/2019/extlst";
pub(crate) const A14: &str = "http://schemas.microsoft.com/office/drawing/2010/main";
pub(crate) const PICTURE_URI: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
/// Axentra Word's own markup for what a document keeps of the plain-text file it came
/// from (see `textid`), always listed in `mc:Ignorable`.
pub(crate) const AXW: &str = "urn:axentra:word:textfile:2026";

/// An interned namespace URI. Known namespaces have fixed ids (their index in
/// [`KNOWN`]); the DOM appends unknown URIs after them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct NsId(pub u16);

impl NsId {
    pub const NONE: NsId = NsId(0);
    pub const W: NsId = NsId(1);
    pub const R: NsId = NsId(2);
    pub const WP: NsId = NsId(3);
    pub const A: NsId = NsId(4);
    pub const PIC: NsId = NsId(5);
    pub const MC: NsId = NsId(6);
    pub const W14: NsId = NsId(7);
    pub const WP14: NsId = NsId(9);
    pub const V: NsId = NsId(10);
    pub const O: NsId = NsId(11);
    pub const M: NsId = NsId(13);
    pub const XML: NsId = NsId(14);
    pub const CP: NsId = NsId(15);
    pub const DC: NsId = NsId(16);
    pub const DCTERMS: NsId = NsId(17);
    pub const EP: NsId = NsId(20);
    pub const PKG_REL: NsId = NsId(22);
    pub const CT: NsId = NsId(23);
    pub const AXW: NsId = NsId(50);
}

/// Known namespaces as `(canonical prefix, URI)`; the index is the [`NsId`].
pub(crate) const KNOWN: &[(&str, &str)] = &[
    ("", ""),
    ("w", W),
    ("r", R),
    ("wp", WP),
    ("a", A),
    ("pic", PIC),
    ("mc", MC),
    ("w14", W14),
    ("w15", W15),
    ("wp14", WP14),
    ("v", V),
    ("o", O),
    ("w10", W10),
    ("m", M),
    ("xml", XML),
    ("cp", CP),
    ("dc", DC),
    ("dcterms", DCTERMS),
    ("dcmitype", DCMITYPE),
    ("xsi", XSI),
    ("ep", EP),
    ("vt", VT),
    ("pr", PKG_REL),
    ("ct", CT),
    ("w16se", W16SE),
    ("w16cid", W16CID),
    ("w16", W16),
    ("w16cex", W16CEX),
    ("w16sdtdh", W16SDTDH),
    ("w16sdtfl", W16SDTFL),
    ("w16du", W16DU),
    ("wpc", WPC),
    ("wpg", WPG),
    ("wpi", WPI),
    ("wne", WNE),
    ("wps", WPS),
    ("sl", SL),
    ("cx", CX),
    ("cx1", CX1),
    ("cx2", CX2),
    ("cx3", CX3),
    ("cx4", CX4),
    ("cx5", CX5),
    ("cx6", CX6),
    ("cx7", CX7),
    ("cx8", CX8),
    ("aink", AINK),
    ("am3d", AM3D),
    ("oel", OEL),
    ("a14", A14),
    ("axw", AXW),
];

/// ISO 29500 Strict namespace URIs mapped to their Transitional equivalents on read.
pub(crate) const STRICT_TO_TRANSITIONAL: &[(&str, &str)] = &[
    ("http://purl.oclc.org/ooxml/wordprocessingml/main", W),
    ("http://purl.oclc.org/ooxml/officeDocument/relationships", R),
    (
        "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing",
        WP,
    ),
    ("http://purl.oclc.org/ooxml/drawingml/main", A),
    ("http://purl.oclc.org/ooxml/drawingml/picture", PIC),
    ("http://purl.oclc.org/ooxml/officeDocument/math", M),
    (
        "http://purl.oclc.org/ooxml/officeDocument/extendedProperties",
        EP,
    ),
    (
        "http://purl.oclc.org/ooxml/officeDocument/docPropsVTypes",
        VT,
    ),
];

/// Canonical prefix for a known namespace URI.
pub(crate) fn canonical_prefix(uri: &str) -> Option<&'static str> {
    KNOWN
        .iter()
        .skip(1)
        .find(|(_, u)| *u == uri)
        .map(|(p, _)| *p)
}

/// Canonical URI for a known prefix.
pub(crate) fn canonical_uri(prefix: &str) -> Option<&'static str> {
    KNOWN
        .iter()
        .skip(1)
        .find(|(p, _)| *p == prefix)
        .map(|(_, u)| *u)
}

/// Microsoft extension namespaces Word lists in `mc:Ignorable`. A declaration for one of
/// these that we add to a part root is also added to its `mc:Ignorable` list.
pub(crate) const IGNORABLE_URIS: &[&str] = &[
    W14, W15, W16SE, W16CID, W16, W16CEX, W16SDTDH, W16SDTFL, W16DU, WP14, A14, AXW,
];

/// A part root's namespace declarations plus its `mc:Ignorable` list.
pub(crate) struct RootNs {
    pub decls: &'static [(&'static str, &'static str)],
    pub ignorable: &'static str,
}

/// Story parts (`w:document`, footnotes, endnotes): Word 365's full set, exactly as in
/// research/docx-fixtures/minimal-package/word/document.xml.
pub(crate) const DOC_ROOT: RootNs = RootNs {
    decls: &[
        ("wpc", WPC),
        ("cx", CX),
        ("cx1", CX1),
        ("cx2", CX2),
        ("cx3", CX3),
        ("cx4", CX4),
        ("cx5", CX5),
        ("cx6", CX6),
        ("cx7", CX7),
        ("cx8", CX8),
        ("mc", MC),
        ("aink", AINK),
        ("am3d", AM3D),
        ("o", O),
        ("oel", OEL),
        ("r", R),
        ("m", M),
        ("v", V),
        ("wp14", WP14),
        ("wp", WP),
        ("w10", W10),
        ("w", W),
        ("w14", W14),
        ("w15", W15),
        ("w16cex", W16CEX),
        ("w16cid", W16CID),
        ("w16", W16),
        ("w16du", W16DU),
        ("w16sdtdh", W16SDTDH),
        ("w16sdtfl", W16SDTFL),
        ("w16se", W16SE),
        ("wpg", WPG),
        ("wpi", WPI),
        ("wne", WNE),
        ("wps", WPS),
    ],
    ignorable: "w14 w15 w16se w16cid w16 w16cex w16sdtdh w16sdtfl w16du wp14",
};

/// `w:hdr` / `w:ftr`, as in the fixture's header1.xml.
pub(crate) const HDR_ROOT: RootNs = RootNs {
    decls: &[
        ("mc", MC),
        ("r", R),
        ("wp", WP),
        ("w", W),
        ("w14", W14),
        ("w15", W15),
        ("wp14", WP14),
    ],
    ignorable: "w14 w15 wp14",
};

/// `w:styles`, as in the fixture's styles.xml.
pub(crate) const STYLES_ROOT: RootNs = RootNs {
    decls: &[
        ("mc", MC),
        ("r", R),
        ("w", W),
        ("w14", W14),
        ("w15", W15),
        ("w16cex", W16CEX),
        ("w16cid", W16CID),
        ("w16", W16),
        ("w16du", W16DU),
        ("w16sdtdh", W16SDTDH),
        ("w16sdtfl", W16SDTFL),
        ("w16se", W16SE),
    ],
    ignorable: "w14 w15 w16se w16cid w16 w16cex w16sdtdh w16sdtfl w16du",
};

/// `w:numbering`, as in the fixture's numbering.xml.
pub(crate) const NUMBERING_ROOT: RootNs = RootNs {
    decls: &[
        ("mc", MC),
        ("r", R),
        ("w", W),
        ("w14", W14),
        ("w15", W15),
        ("w16cid", W16CID),
    ],
    ignorable: "w14 w15 w16cid",
};

/// `w:settings`, as in the fixture's settings.xml.
pub(crate) const SETTINGS_ROOT: RootNs = RootNs {
    decls: &[
        ("mc", MC),
        ("o", O),
        ("r", R),
        ("m", M),
        ("v", V),
        ("w10", W10),
        ("w", W),
        ("w14", W14),
        ("w15", W15),
        ("sl", SL),
    ],
    ignorable: "w14 w15",
};

/// `w:fonts` / `w:webSettings`, as in the fixture.
pub(crate) const FONTS_ROOT: RootNs = RootNs {
    decls: &[("mc", MC), ("r", R), ("w", W), ("w14", W14), ("w15", W15)],
    ignorable: "w14 w15",
};

// ---------------------------------------------------------------------------
// Relationship types
// ---------------------------------------------------------------------------

pub(crate) const REL_BASE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
pub(crate) const REL_OFFICE_DOCUMENT: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
pub(crate) const REL_STYLES: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles";
pub(crate) const REL_NUMBERING: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering";
pub(crate) const REL_SETTINGS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings";
pub(crate) const REL_WEB_SETTINGS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/webSettings";
pub(crate) const REL_FONT_TABLE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/fontTable";
pub(crate) const REL_THEME: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme";
pub(crate) const REL_HEADER: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/header";
pub(crate) const REL_FOOTER: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer";
pub(crate) const REL_FOOTNOTES: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes";
pub(crate) const REL_ENDNOTES: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/endnotes";
pub(crate) const REL_IMAGE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";
pub(crate) const REL_HYPERLINK: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink";
pub(crate) const REL_COMMENTS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments";
pub(crate) const REL_EXTENDED_PROPERTIES: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties";
pub(crate) const REL_CORE_PROPERTIES: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties";
pub(crate) const REL_STYLES_WITH_EFFECTS: &str =
    "http://schemas.microsoft.com/office/2007/relationships/stylesWithEffects";
pub(crate) const REL_DIGITAL_SIGNATURE_ORIGIN: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships/digital-signature/origin";

/// Map a Strict relationship type (or a legacy alias) to its Transitional form.
pub(crate) fn normalize_rel_type(t: &str) -> String {
    const STRICT_REL: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships/";
    const STRICT_CORE: &str =
        "http://purl.oclc.org/ooxml/package/relationships/metadata/core-properties";
    if let Some(rest) = t.strip_prefix(STRICT_REL) {
        let rest = if rest == "extendedProperties" {
            "extended-properties"
        } else {
            rest
        };
        return format!("{REL_BASE}{rest}");
    }
    if t == STRICT_CORE
        || t == "http://schemas.openxmlformats.org/officedocument/2006/relationships/metadata/core-properties"
    {
        return REL_CORE_PROPERTIES.to_owned();
    }
    t.to_owned()
}

// ---------------------------------------------------------------------------
// Content types
// ---------------------------------------------------------------------------

pub(crate) const CT_RELS: &str = "application/vnd.openxmlformats-package.relationships+xml";
pub(crate) const CT_XML: &str = "application/xml";
pub(crate) const CT_DOCUMENT_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
pub(crate) const CT_TEMPLATE_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml";
pub(crate) const CT_DOCM_MAIN: &str = "application/vnd.ms-word.document.macroEnabled.main+xml";
pub(crate) const CT_DOTM_MAIN: &str =
    "application/vnd.ms-word.template.macroEnabledTemplate.main+xml";
pub(crate) const CT_STYLES: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml";
pub(crate) const CT_NUMBERING: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml";
pub(crate) const CT_SETTINGS: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml";
pub(crate) const CT_WEB_SETTINGS: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.webSettings+xml";
pub(crate) const CT_FONT_TABLE: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml";
pub(crate) const CT_THEME: &str = "application/vnd.openxmlformats-officedocument.theme+xml";
pub(crate) const CT_HEADER: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml";
pub(crate) const CT_FOOTER: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml";
pub(crate) const CT_FOOTNOTES: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml";
pub(crate) const CT_ENDNOTES: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.endnotes+xml";
pub(crate) const CT_CORE: &str = "application/vnd.openxmlformats-package.core-properties+xml";
pub(crate) const CT_APP: &str =
    "application/vnd.openxmlformats-officedocument.extended-properties+xml";

/// Main-part content types we accept as WordprocessingML.
pub(crate) const MAIN_CONTENT_TYPES: &[&str] = &[
    CT_DOCUMENT_MAIN,
    CT_TEMPLATE_MAIN,
    CT_DOCM_MAIN,
    CT_DOTM_MAIN,
];

/// Content type for an image extension we write (lower case, no dot).
pub(crate) fn image_content_type(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "png" => "image/png",
        "jpeg" | "jpg" | "jpe" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "emf" => "image/x-emf",
        "wmf" => "image/x-wmf",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "wdp" => "image/vnd.ms-photo",
        _ => return None,
    })
}

/// Media types that are already compressed and are stored, not deflated, in the zip.
pub(crate) fn is_precompressed(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "png"
            | "jpeg"
            | "jpg"
            | "jpe"
            | "gif"
            | "webp"
            | "wdp"
            | "mp4"
            | "m4a"
            | "mp3"
            | "zip"
            | "odttf"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_ids_match_table() {
        assert_eq!(KNOWN[NsId::W.0 as usize].1, W);
        assert_eq!(KNOWN[NsId::R.0 as usize].1, R);
        assert_eq!(KNOWN[NsId::MC.0 as usize].1, MC);
        assert_eq!(KNOWN[NsId::XML.0 as usize].1, XML);
        assert_eq!(KNOWN[NsId::CT.0 as usize].1, CT);
        assert_eq!(KNOWN[21].1, VT);
        assert_eq!(KNOWN[NsId::AXW.0 as usize].1, AXW);
    }

    #[test]
    fn canonical_prefixes_are_unique() {
        for (i, (p, _)) in KNOWN.iter().enumerate().skip(1) {
            assert!(
                KNOWN.iter().skip(i + 1).all(|(q, _)| q != p),
                "duplicate prefix {p}"
            );
        }
        assert_eq!(canonical_prefix(W14), Some("w14"));
        assert_eq!(canonical_uri("wp"), Some(WP));
    }

    #[test]
    fn root_sets_declare_every_ignorable_prefix() {
        for root in [
            &DOC_ROOT,
            &HDR_ROOT,
            &STYLES_ROOT,
            &NUMBERING_ROOT,
            &SETTINGS_ROOT,
            &FONTS_ROOT,
        ] {
            for p in root.ignorable.split_whitespace() {
                assert!(root.decls.iter().any(|(d, _)| *d == p), "{p} not declared");
            }
            for (p, u) in root.decls {
                assert_eq!(canonical_uri(p), Some(*u), "{p} is not canonical");
            }
        }
    }

    #[test]
    fn strict_rel_types_normalize() {
        assert_eq!(
            normalize_rel_type("http://purl.oclc.org/ooxml/officeDocument/relationships/styles"),
            REL_STYLES
        );
        assert_eq!(
            normalize_rel_type(
                "http://purl.oclc.org/ooxml/officeDocument/relationships/extendedProperties"
            ),
            REL_EXTENDED_PROPERTIES
        );
        assert_eq!(normalize_rel_type(REL_IMAGE), REL_IMAGE);
    }
}
