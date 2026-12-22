//! Fonts for the chrome (not the document).
//!
//! Word's chrome uses Segoe UI; the suite's answer is **Selawik** (Microsoft's OFL Segoe UI
//! substitute, Latin only) with Noto Sans behind it and egui's bundled fonts last
//! (research/suite-conventions.md §8.5). Files are loaded from the system at start-up; any
//! that are missing are skipped, so the app still starts on a bare system.
//!
//! The Styles gallery previews use the document's theme faces: Aptos when installed, else
//! Zorin's metric-compatible Intos (and Intos Display for headings), else Carlito.
//!
//! Every named family is always defined (falling back to the proportional chain), because
//! egui panics on an unknown `FontFamily::Name`.

use std::sync::Arc;

use eframe::egui::{self, FontData, FontDefinitions, FontFamily, FontId};

use crate::host::PreviewFace;

/// Semibold chrome text (selected tab, dialog titles).
pub const UI_SEMIBOLD: &str = "ui-semibold";
/// Bold chrome text.
pub const UI_BOLD: &str = "ui-bold";
/// Light chrome text (Backstage headings).
pub const UI_LIGHT: &str = "ui-light";
/// Gallery preview faces.
pub const DOC_BODY: &str = "doc-body";
pub const DOC_BODY_BOLD: &str = "doc-body-bold";
pub const DOC_BODY_ITALIC: &str = "doc-body-italic";
pub const DOC_BODY_BOLD_ITALIC: &str = "doc-body-bold-italic";
pub const DOC_HEADING: &str = "doc-heading";

/// One family and the files to try for it, best first.
struct FamilySpec {
    name: &'static str,
    candidates: &'static [&'static str],
}

const UI_REGULAR_FILES: &[&str] = &[
    "/usr/share/fonts/truetype/selawik-zorin-os/selawk.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/truetype/intos-zorin-os/NotoSans-Regular.ttf",
];

const FAMILIES: &[FamilySpec] = &[
    FamilySpec {
        name: UI_SEMIBOLD,
        candidates: &[
            "/usr/share/fonts/truetype/selawik-zorin-os/selawksb.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-SemiBold.ttf",
            "/usr/share/fonts/truetype/intos-zorin-os/NotoSans-SemiBold.ttf",
        ],
    },
    FamilySpec {
        name: UI_BOLD,
        candidates: &[
            "/usr/share/fonts/truetype/selawik-zorin-os/selawkb.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
            "/usr/share/fonts/truetype/intos-zorin-os/NotoSans-Bold.ttf",
        ],
    },
    FamilySpec {
        name: UI_LIGHT,
        candidates: &[
            "/usr/share/fonts/truetype/selawik-zorin-os/selawksl.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Light.ttf",
        ],
    },
    FamilySpec {
        name: DOC_BODY,
        candidates: &[
            "/usr/share/fonts/truetype/intos-zorin-os/Intos-Regular.ttf",
            "/usr/share/fonts/truetype/crosextra/Carlito-Regular.ttf",
        ],
    },
    FamilySpec {
        name: DOC_BODY_BOLD,
        candidates: &[
            "/usr/share/fonts/truetype/intos-zorin-os/Intos-Bold.ttf",
            "/usr/share/fonts/truetype/crosextra/Carlito-Bold.ttf",
        ],
    },
    FamilySpec {
        name: DOC_BODY_ITALIC,
        candidates: &[
            "/usr/share/fonts/truetype/intos-zorin-os/Intos-Italic.ttf",
            "/usr/share/fonts/truetype/crosextra/Carlito-Italic.ttf",
        ],
    },
    FamilySpec {
        name: DOC_BODY_BOLD_ITALIC,
        candidates: &[
            "/usr/share/fonts/truetype/intos-zorin-os/Intos-BoldItalic.ttf",
            "/usr/share/fonts/truetype/crosextra/Carlito-BoldItalic.ttf",
        ],
    },
    FamilySpec {
        name: DOC_HEADING,
        candidates: &[
            "/usr/share/fonts/truetype/intos-zorin-os/IntosDisplay-Regular.ttf",
            "/usr/share/fonts/truetype/crosextra/Carlito-Regular.ttf",
        ],
    },
];

/// Which faces were found (for logs and the smoke report).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FontReport {
    /// `(family, file)` pairs that loaded.
    pub loaded: Vec<(String, String)>,
    /// Families that fell back to the proportional chain.
    pub fallbacks: Vec<String>,
}

fn load_first(candidates: &[&str]) -> Option<(String, Vec<u8>)> {
    candidates.iter().find_map(|path| {
        std::fs::read(path)
            .ok()
            .map(|bytes| ((*path).to_owned(), bytes))
    })
}

/// Build the font definitions: chrome fonts first, egui's bundled fonts as fallbacks.
pub fn definitions() -> (FontDefinitions, FontReport) {
    let mut defs = FontDefinitions::default();
    let mut report = FontReport::default();
    let default_proportional = defs
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();

    let mut proportional = Vec::new();
    if let Some((file, bytes)) = load_first(UI_REGULAR_FILES) {
        defs.font_data
            .insert("ui-regular".into(), Arc::new(FontData::from_owned(bytes)));
        proportional.push("ui-regular".to_owned());
        report.loaded.push(("ui-regular".into(), file));
    } else {
        report.fallbacks.push("ui-regular".into());
    }
    // Noto Sans covers scripts Selawik lacks.
    if !proportional.is_empty()
        && let Some((file, bytes)) =
            load_first(&["/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf"])
        && !report.loaded.iter().any(|(_, f)| *f == file)
    {
        defs.font_data
            .insert("ui-noto".into(), Arc::new(FontData::from_owned(bytes)));
        proportional.push("ui-noto".to_owned());
    }
    // DejaVu Sans covers arrows, maths and symbols (Insert > Symbol, "More documents →").
    if let Some((_, bytes)) = load_first(&["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"]) {
        defs.font_data
            .insert("ui-symbols".into(), Arc::new(FontData::from_owned(bytes)));
        proportional.push("ui-symbols".to_owned());
    }
    proportional.extend(default_proportional.iter().cloned());
    defs.families
        .insert(FontFamily::Proportional, proportional.clone());

    for spec in FAMILIES {
        let mut chain = Vec::new();
        if let Some((file, bytes)) = load_first(spec.candidates) {
            defs.font_data
                .insert(spec.name.to_owned(), Arc::new(FontData::from_owned(bytes)));
            chain.push(spec.name.to_owned());
            report.loaded.push((spec.name.to_owned(), file));
        } else {
            report.fallbacks.push(spec.name.to_owned());
        }
        chain.extend(proportional.iter().cloned());
        defs.families
            .insert(FontFamily::Name(spec.name.into()), chain);
    }
    (defs, report)
}

/// Install the fonts on a context.
pub fn install(ctx: &egui::Context) -> FontReport {
    let (defs, report) = definitions();
    ctx.set_fonts(defs);
    report
}

/// Regular chrome text.
pub fn ui(size: f32) -> FontId {
    FontId::proportional(size)
}

/// Semibold chrome text.
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(UI_SEMIBOLD.into()))
}

/// Bold chrome text.
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(UI_BOLD.into()))
}

/// Light chrome text.
pub fn light(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(UI_LIGHT.into()))
}

/// A document face for gallery previews.
pub fn document(face: PreviewFace, bold: bool, italic: bool, size: f32) -> FontId {
    let name = match (face, bold, italic) {
        (PreviewFace::Headings, false, false) => DOC_HEADING,
        (_, true, true) => DOC_BODY_BOLD_ITALIC,
        (_, true, false) => DOC_BODY_BOLD,
        (_, false, true) => DOC_BODY_ITALIC,
        _ => DOC_BODY,
    };
    FontId::new(size, FontFamily::Name(name.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_named_family_is_defined() {
        let (defs, _) = definitions();
        for name in [
            UI_SEMIBOLD,
            UI_BOLD,
            UI_LIGHT,
            DOC_BODY,
            DOC_BODY_BOLD,
            DOC_BODY_ITALIC,
            DOC_BODY_BOLD_ITALIC,
            DOC_HEADING,
        ] {
            let chain = defs
                .families
                .get(&FontFamily::Name(name.into()))
                .expect(name);
            assert!(!chain.is_empty());
            for font in chain {
                assert!(
                    defs.font_data.contains_key(font),
                    "{name} refers to missing font {font}"
                );
            }
        }
        let proportional = &defs.families[&FontFamily::Proportional];
        assert!(
            proportional
                .iter()
                .any(|f| f.contains("Ubuntu") || f.contains("ui-"))
        );
    }
}
